//! Structured selector grammar for narrowing a Protocol graph.
//!
//! Extends plain case-insensitive substring search in [`crate::filter::FilterState::query`]
//! with graph-traversal and qualified selectors while keeping plain queries
//! backward compatible:
//!
//! - **Plain substring** (no whitespace, `,`, `+`, `@`, `:`, or `*`): falls back
//!   to substring matching across labels, steps, groups, tags, operators,
//!   stages, and kinds.
//! - **Graph traversal**: `+name` (upstream), `name+` (downstream), `+name+`
//!   (both), `N+name` / `name+M` / `N+name+M` (depth-bounded hops), and `@name`
//!   (node, all downstream descendants, and every upstream ancestor of those
//!   descendants).
//! - **Qualifiers**: `op:<name>` (operator steps, including marked edges and
//!   validation shields), `step:<name>`, `stage:<name>`, `group:<name>`,
//!   `tag:<name>`, `kind:<name>`, and `status:<state>`.
//! - **Wildcards and set algebra**: `*` glob matching inside atoms,
//!   comma-separated intersection (`a,b`), and whitespace-separated union
//!   (`a b`).
//!
//! Uses `BTreeMap` and `BTreeSet` so evaluation and error reporting stay
//! deterministic.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::collapse::FoldedGraph;
use crate::contract_graph::SeamStatus;
use crate::filter::FilterSignals;
use crate::graph::{AssetGraph, AssetId, AssetKind, SeamKind, StepId};

/// Hop depth bound for `+` upstream/downstream graph traversal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HopBound {
    /// Traverse all reachable ancestors or descendants.
    Unbounded,
    /// Traverse at most `n` edges from the seed set (`0` keeps seeds only).
    Depth(usize),
}

/// Execution status matched by `status:<state>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFilter {
    /// Step finished cleanly (`ok` or `pass`).
    Ok,
    /// Step failed (`failed`, `fail`, or `error`).
    Failed,
    /// Step is running (`running`).
    Running,
    /// Step was skipped (`skipped`).
    Skipped,
    /// Step has not run (`not_run`, `not-run`, or `unrun`).
    NotRun,
}

impl StatusFilter {
    fn matches(self, status: SeamStatus) -> bool {
        match self {
            Self::Ok => status == SeamStatus::Ok,
            Self::Failed => status == SeamStatus::Failed,
            Self::Running => status == SeamStatus::Running,
            Self::Skipped => status == SeamStatus::Skipped,
            Self::NotRun => status == SeamStatus::NotRun,
        }
    }
}

/// Atomic predicate inside a [`SelectorClause`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectorAtom {
    /// Bare asset label, file basename/stem, or step name (exact or `*` glob).
    Name(String),
    /// Operator selector (`op:<name>` or `op:<name>@<version>`).
    Op(String),
    /// Explicit step name selector (`step:<name>`).
    Step(String),
    /// Resolved stage selector (`stage:<name>`).
    Stage(String),
    /// Authored group selector (`group:<name>`).
    Group(String),
    /// Step tag selector (`tag:<name>`).
    Tag(String),
    /// Derived kind badge selector (`kind:<name>`).
    Kind(String),
    /// Step execution status selector (`status:<state>`).
    Status {
        /// Parsed status filter.
        filter: StatusFilter,
        /// Lowercased user token for unresolved diagnostics.
        raw: String,
    },
}

/// One comma-separated clause inside a selector union term.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectorClause {
    /// Original trimmed text of this clause for diagnostics.
    pub raw: String,
    /// `@expr`: seed, all downstream descendants, and all upstream ancestors of
    /// those descendants.
    pub at: bool,
    /// Optional leading `+` or `N+` upstream traversal.
    pub upstream: Option<HopBound>,
    /// Optional trailing `+` or `+M` downstream traversal.
    pub downstream: Option<HopBound>,
    /// The underlying match target.
    pub atom: SelectorAtom,
}

impl SelectorClause {
    /// Whether this clause performs graph traversal beyond its direct seed set.
    #[must_use]
    pub const fn has_traversal(&self) -> bool {
        self.at || self.upstream.is_some() || self.downstream.is_some()
    }
}

/// Parsed form of [`crate::filter::FilterState::query`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryExpr {
    /// Plain single-token substring query with no selector operators.
    Substring(String),
    /// Structured selector: union of space-separated terms, each an
    /// intersection of comma-separated clauses.
    Selector(Vec<Vec<SelectorClause>>),
}

/// Why a graph filter selector could not be resolved cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectorIssue {
    /// The selector text has a syntax error (dangling `+`, unknown prefix,
    /// invalid status value, empty comma side, or overflowing hop depth).
    Invalid {
        /// Plain-English explanation for the filter bar notice.
        message: String,
    },
    /// The selector parsed cleanly, but one or more terms matched nothing in
    /// the current Protocol (or an intersection produced no matches).
    Unresolved {
        /// Offending selector terms or query strings in input order.
        terms: Vec<String>,
        /// Plain-English explanation for the filter bar notice.
        message: String,
    },
}

impl SelectorIssue {
    /// Plain-English message describing the selector problem.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Invalid { message } | Self::Unresolved { message, .. } => message,
        }
    }
}

/// Result of evaluating a structured selector against the evaluation graph.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SelectorEval {
    /// Matched asset nodes in the evaluation graph.
    pub nodes: BTreeSet<AssetId>,
    /// Matched steps in the evaluation graph (including nodeless steps).
    pub steps: BTreeSet<StepId>,
    /// Steps matched as marked edges (via `op:`, `step:`, or direct step name)
    /// whose routed edges stay full ink even when upstream endpoints dim.
    pub edge_steps: BTreeSet<StepId>,
    /// Full-graph asset ids whose `finetype_validate` gate shield matched,
    /// keeping the shielded edge full ink.
    pub shield_targets: BTreeSet<AssetId>,
    /// Optional syntax or unresolvable-selector diagnostic.
    pub issue: Option<SelectorIssue>,
}

/// Outcome of evaluating `FilterState::query` when non-empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QueryOutcome {
    /// Plain single-token substring query.
    Substring(String),
    /// Structured selector evaluation result.
    Selector(SelectorEval),
    /// Selector failed to parse.
    Invalid(SelectorIssue),
}

/// Parse `raw` as either a plain substring query or a structured selector.
///
/// # Errors
/// Returns [`SelectorIssue::Invalid`] when `raw` uses selector syntax that is
/// malformed (such as a dangling `+`, an unknown `prefix:`, or an invalid
/// `status:` state).
pub fn parse_query(raw: &str) -> Result<QueryExpr, SelectorIssue> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(QueryExpr::Substring(String::new()));
    }
    let uses_selector_syntax = trimmed
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, ',' | '+' | '@' | ':' | '*'));
    if !uses_selector_syntax {
        return Ok(QueryExpr::Substring(trimmed.to_ascii_lowercase()));
    }

    let mut union_terms = Vec::new();
    for term in trimmed.split_whitespace() {
        let mut clauses = Vec::new();
        for piece in term.split(',') {
            if piece.is_empty() {
                return Err(SelectorIssue::Invalid {
                    message: "Put a selector on each side of \",\".".to_string(),
                });
            }
            clauses.push(parse_clause(piece)?);
        }
        union_terms.push(clauses);
    }
    Ok(QueryExpr::Selector(union_terms))
}

fn parse_clause(raw: &str) -> Result<SelectorClause, SelectorIssue> {
    let mut rest = raw;
    let mut at = false;
    let mut upstream = None;
    let mut downstream = None;

    if let Some(after_at) = rest.strip_prefix('@') {
        if after_at.is_empty() {
            return Err(SelectorIssue::Invalid {
                message: "Selector \"@\" needs a step or table name.".to_string(),
            });
        }
        if after_at.starts_with('@') {
            return Err(SelectorIssue::Invalid {
                message: format!("Unexpected \"@\" in \"{raw}\"."),
            });
        }
        if after_at.starts_with('+')
            || after_at.ends_with('+')
            || leading_digits_plus(after_at).is_some()
            || trailing_plus_digits(after_at).is_some()
            || after_at.contains('+')
        {
            return Err(SelectorIssue::Invalid {
                message: format!("Cannot combine \"@\" with \"+\" in \"{raw}\"."),
            });
        }
        at = true;
        rest = after_at;
    } else {
        if let Some(after_plus) = rest.strip_prefix('+') {
            if after_plus.is_empty() {
                return Err(SelectorIssue::Invalid {
                    message: format!("Selector \"{raw}\" needs a step or table name."),
                });
            }
            if after_plus.starts_with('+') {
                return Err(SelectorIssue::Invalid {
                    message: format!(
                        "Unexpected \"+\" in \"{raw}\". Put \"+\" before or after a name, or \"N+\" for hops."
                    ),
                });
            }
            upstream = Some(HopBound::Unbounded);
            rest = after_plus;
        } else if let Some((digits, after_plus)) = leading_digits_plus(rest) {
            let depth = digits
                .parse::<usize>()
                .map_err(|_| SelectorIssue::Invalid {
                    message: format!("Hop count in \"{raw}\" is too large."),
                })?;
            if after_plus.is_empty() {
                return Err(SelectorIssue::Invalid {
                    message: format!("Selector \"{raw}\" needs a step or table name."),
                });
            }
            if after_plus.starts_with('+') {
                return Err(SelectorIssue::Invalid {
                    message: format!(
                        "Unexpected \"+\" in \"{raw}\". Put \"+\" before or after a name, or \"N+\" for hops."
                    ),
                });
            }
            upstream = Some(HopBound::Depth(depth));
            rest = after_plus;
        }

        if let Some(before_plus) = rest.strip_suffix('+') {
            if before_plus.is_empty() {
                return Err(SelectorIssue::Invalid {
                    message: format!("Selector \"{raw}\" needs a step or table name."),
                });
            }
            downstream = Some(HopBound::Unbounded);
            rest = before_plus;
        } else if let Some((before_plus, digits)) = trailing_plus_digits(rest) {
            let depth = digits
                .parse::<usize>()
                .map_err(|_| SelectorIssue::Invalid {
                    message: format!("Hop count in \"{raw}\" is too large."),
                })?;
            downstream = Some(HopBound::Depth(depth));
            rest = before_plus;
        }

        if rest.contains('+') {
            return Err(SelectorIssue::Invalid {
                message: format!(
                    "Unexpected \"+\" in \"{raw}\". Put \"+\" before or after a name, or \"+N\" for hops."
                ),
            });
        }
    }

    if rest.is_empty() {
        return Err(SelectorIssue::Invalid {
            message: format!("Selector \"{raw}\" needs a step or table name."),
        });
    }
    if !at && rest.starts_with('@') {
        return Err(SelectorIssue::Invalid {
            message: format!("Cannot combine \"@\" with \"+\" in \"{raw}\"."),
        });
    }

    let atom = parse_atom(rest)?;
    Ok(SelectorClause {
        raw: raw.to_string(),
        at,
        upstream,
        downstream,
        atom,
    })
}

fn leading_digits_plus(s: &str) -> Option<(&str, &str)> {
    let (prefix, suffix) = s.split_once('+')?;
    if !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit()) {
        Some((prefix, suffix))
    } else {
        None
    }
}

fn trailing_plus_digits(s: &str) -> Option<(&str, &str)> {
    let (prefix, suffix) = s.rsplit_once('+')?;
    if !prefix.is_empty() && !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
        Some((prefix, suffix))
    } else {
        None
    }
}

fn parse_atom(rest: &str) -> Result<SelectorAtom, SelectorIssue> {
    if let Some((prefix, value)) = rest.split_once(':') {
        let lower_prefix = prefix.to_ascii_lowercase();
        if lower_prefix.is_empty() {
            return Err(SelectorIssue::Invalid {
                message: format!(
                    "Selector \"{rest}\" is missing a prefix before \":\". Use op:, step:, stage:, group:, tag:, kind:, or status:."
                ),
            });
        }
        let valid_prefix = matches!(
            lower_prefix.as_str(),
            "op" | "step" | "stage" | "group" | "tag" | "kind" | "status"
        );
        if !valid_prefix {
            return Err(SelectorIssue::Invalid {
                message: format!(
                    "Unknown selector \"{prefix}:\". Use op:, step:, stage:, group:, tag:, kind:, or status:."
                ),
            });
        }
        if value.is_empty() {
            return Err(SelectorIssue::Invalid {
                message: format!("Selector \"{prefix}:\" needs a value after \":\"."),
            });
        }
        let lower_val = value.to_ascii_lowercase();
        return match lower_prefix.as_str() {
            "op" => Ok(SelectorAtom::Op(lower_val)),
            "step" => Ok(SelectorAtom::Step(lower_val)),
            "stage" => Ok(SelectorAtom::Stage(lower_val)),
            "group" => Ok(SelectorAtom::Group(lower_val)),
            "tag" => Ok(SelectorAtom::Tag(lower_val)),
            "kind" => Ok(SelectorAtom::Kind(lower_val)),
            "status" => {
                let filter = match lower_val.as_str() {
                    "ok" | "pass" => StatusFilter::Ok,
                    "failed" | "fail" | "error" => StatusFilter::Failed,
                    "running" => StatusFilter::Running,
                    "skipped" => StatusFilter::Skipped,
                    "not_run" | "not-run" | "unrun" => StatusFilter::NotRun,
                    _ => {
                        return Err(SelectorIssue::Invalid {
                            message: format!(
                                "Unknown status \"{value}\". Use ok, failed, running, skipped, or not_run."
                            ),
                        });
                    }
                };
                Ok(SelectorAtom::Status {
                    filter,
                    raw: lower_val,
                })
            }
            _ => unreachable!("validated above"),
        };
    }

    Ok(SelectorAtom::Name(rest.to_ascii_lowercase()))
}

fn clauses_match_synthetic_step(
    clauses: &[SelectorClause],
    step_lower: &str,
    stage_lower: &str,
) -> bool {
    clauses.iter().all(|clause| {
        if clause.has_traversal() {
            return false;
        }
        match &clause.atom {
            SelectorAtom::Name(pat) | SelectorAtom::Step(pat) => glob_match(pat, step_lower),
            SelectorAtom::Stage(pat) => glob_match(pat, stage_lower),
            SelectorAtom::Op(_)
            | SelectorAtom::Group(_)
            | SelectorAtom::Tag(_)
            | SelectorAtom::Kind(_)
            | SelectorAtom::Status { .. } => false,
        }
    })
}

/// Match a synthetic Spine step row (such as the synthetic `model` step on a
/// multi-source Protocol) against `raw_query`, using the same parser and
/// matching rules as [`parse_query`].
///
/// Plain single-token queries keep case-insensitive substring matching against
/// `step_name` and `stage_label`. Structured selectors match when any union
/// term has its comma-separated clauses matching `step_name` (via bare name or
/// `step:`) or `stage_label` (via `stage:`) without graph traversal; malformed
/// selectors, traversals, and unrelated qualifiers return `false`
/// (`matches_synthetic_step_handles_substring_and_structured_selectors`).
#[must_use]
pub fn matches_synthetic_step(raw_query: &str, step_name: &str, stage_label: &str) -> bool {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let step_lower = step_name.to_ascii_lowercase();
    let stage_lower = stage_label.to_ascii_lowercase();
    match parse_query(trimmed) {
        Err(_) => false,
        Ok(QueryExpr::Substring(q)) => step_lower.contains(&q) || stage_lower.contains(&q),
        Ok(QueryExpr::Selector(union_terms)) => union_terms
            .iter()
            .any(|clauses| clauses_match_synthetic_step(clauses, &step_lower, &stage_lower)),
    }
}

/// Reconcile a [`SelectorIssue`] produced against the graph alone when a
/// Protocol also carries a synthetic Spine step (such as `model` on a
/// multi-source Protocol).
///
/// Syntax errors ([`SelectorIssue::Invalid`]) are returned unchanged. An
/// [`SelectorIssue::Unresolved`] term is cleared only when its enclosing union
/// term in `raw_query` satisfies the same structured matching rules as
/// [`matches_synthetic_step`], keeping genuine missing terms (such as
/// `+missing+` in `model +missing+` or bare `mod` in `mod orders`) and empty
/// intersections (such as `stage:model,stage:shape`) reported
/// (`reconcile_synthetic_step_issue_clears_matched_terms_and_keeps_errors`).
#[must_use]
pub fn reconcile_synthetic_step_issue(
    raw_query: &str,
    issue: Option<SelectorIssue>,
    step_name: &str,
    stage_label: &str,
) -> Option<SelectorIssue> {
    let issue = issue?;
    let SelectorIssue::Unresolved { terms, message } = issue else {
        return Some(issue);
    };
    let trimmed = raw_query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let step_lower = step_name.to_ascii_lowercase();
    let stage_lower = stage_label.to_ascii_lowercase();
    let parsed = parse_query(trimmed).ok()?;
    let matched_union_clauses: BTreeSet<String> = match parsed {
        QueryExpr::Substring(q) => {
            if step_lower.contains(&q) || stage_lower.contains(&q) {
                return None;
            }
            BTreeSet::new()
        }
        QueryExpr::Selector(union_terms) => {
            let mut matched = BTreeSet::new();
            for clauses in &union_terms {
                if clauses_match_synthetic_step(clauses, &step_lower, &stage_lower) {
                    if clauses.len() > 1 {
                        let joined = clauses
                            .iter()
                            .map(|c| c.raw.as_str())
                            .collect::<Vec<_>>()
                            .join(",");
                        matched.insert(joined);
                    }
                    for clause in clauses {
                        matched.insert(clause.raw.clone());
                    }
                }
            }
            matched
        }
    };
    let remaining: Vec<String> = terms
        .iter()
        .filter(|term| !matched_union_clauses.contains(term.as_str()))
        .cloned()
        .collect();
    if remaining.is_empty() {
        return None;
    }
    if remaining.len() == terms.len() {
        return Some(SelectorIssue::Unresolved { terms, message });
    }
    let next_message = if remaining.len() == 1 {
        let only = &remaining[0];
        if !only.contains(',') && !only.chars().any(char::is_whitespace) {
            parse_clause(only)
                .map(|clause| unresolved_clause_message(&clause))
                .unwrap_or_else(|_| format!("Nothing matches \"{only}\"."))
        } else {
            format!("Nothing matches \"{only}\".")
        }
    } else {
        let joined = remaining
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(", ");
        format!("Unresolved selectors: {joined}.")
    };
    Some(SelectorIssue::Unresolved {
        terms: remaining,
        message: next_message,
    })
}

/// ASCII case-insensitive wildcard matcher supporting `*` (0 or more chars).
/// Iterative two-pointer algorithm: deterministic and `O(n*m)` worst case with
/// no recursion or exponential backtracking.
#[must_use]
pub(crate) fn glob_match(pattern_lower: &str, text_lower: &str) -> bool {
    let pat: Vec<char> = pattern_lower.chars().collect();
    let txt: Vec<char> = text_lower.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t < txt.len() {
        if p < pat.len() && pat[p] == txt[t] {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star_idx = Some(p);
            match_idx = t;
            p += 1;
        } else if let Some(si) = star_idx {
            p = si + 1;
            match_idx += 1;
            t = match_idx;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

/// Whether an `op:` pattern (`<name>` or `<name>@<version>`, lower-case) names
/// the operator `name` at `version`.
///
/// A manifest pins a major version (`splink@1`) while arc's reading carries the
/// full one (`1.0.0`), so a version also matches when it is the leading whole
/// components of the operator's: `1` and `1.0` match `1.0.0`, and `1` does not
/// match `10.0.0`.
fn operator_matches(pattern_lower: &str, name: &str, version: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let Some((name_pat, version_pat)) = pattern_lower.split_once('@') else {
        return glob_match(pattern_lower, &name);
    };
    let version = version.to_ascii_lowercase();
    glob_match(name_pat, &name)
        && (glob_match(version_pat, &version)
            || version
                .strip_prefix(version_pat)
                .is_some_and(|rest| rest.starts_with('.')))
}

/// Evaluate `raw_query` against `eval_graph`, `folded`, and `signals`.
#[must_use]
pub(crate) fn evaluate_query(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    signals: &FilterSignals<'_>,
    raw_query: &str,
) -> QueryOutcome {
    let parsed = match parse_query(raw_query) {
        Ok(expr) => expr,
        Err(issue) => return QueryOutcome::Invalid(issue),
    };
    let union_terms = match parsed {
        QueryExpr::Substring(s) => return QueryOutcome::Substring(s),
        QueryExpr::Selector(terms) => terms,
    };

    let adj = Adjacency::build(eval_graph);
    let mut out = SelectorEval::default();
    let mut unresolved: Vec<(String, String)> = Vec::new();

    for clauses in &union_terms {
        let mut term_set: Option<ClauseMatch> = None;
        let mut clause_failed = false;

        for clause in clauses {
            let evaluated = evaluate_clause(eval_graph, folded, signals, &adj, clause);
            if evaluated.is_empty() {
                clause_failed = true;
                unresolved.push((clause.raw.clone(), unresolved_clause_message(clause)));
            }
            term_set = Some(match term_set {
                None => evaluated,
                Some(acc) => acc.intersect(&evaluated, eval_graph),
            });
        }

        if let Some(matched) = term_set {
            if !clause_failed && matched.is_empty() {
                let raw_term = clauses
                    .iter()
                    .map(|c| c.raw.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                let msg = format!("Nothing matches \"{raw_term}\".");
                unresolved.push((raw_term, msg));
            } else {
                out.nodes.extend(matched.nodes);
                out.steps.extend(matched.steps);
                out.edge_steps.extend(matched.edge_steps);
                out.shield_targets.extend(matched.shield_targets);
            }
        }
    }

    if !unresolved.is_empty() {
        let message = if unresolved.len() == 1 {
            unresolved[0].1.clone()
        } else {
            let joined = unresolved
                .iter()
                .map(|(t, _)| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Unresolved selectors: {joined}.")
        };
        let terms = unresolved.into_iter().map(|(t, _)| t).collect();
        out.issue = Some(SelectorIssue::Unresolved { terms, message });
    }

    QueryOutcome::Selector(out)
}

fn unresolved_clause_message(clause: &SelectorClause) -> String {
    match &clause.atom {
        SelectorAtom::Name(pat) => format!("No step or table matches \"{pat}\"."),
        SelectorAtom::Op(pat) => format!("No operator matches \"op:{pat}\"."),
        SelectorAtom::Step(pat) => format!("No step matches \"step:{pat}\"."),
        SelectorAtom::Stage(pat) => format!("No stage matches \"stage:{pat}\"."),
        SelectorAtom::Group(pat) => format!("No group matches \"group:{pat}\"."),
        SelectorAtom::Tag(pat) => format!("No step carries tag \"{pat}\"."),
        SelectorAtom::Kind(pat) => format!("No step or table matches \"kind:{pat}\"."),
        SelectorAtom::Status { raw, .. } => format!("No step has status \"{raw}\"."),
    }
}

struct Adjacency {
    upstream: BTreeMap<AssetId, BTreeSet<AssetId>>,
    downstream: BTreeMap<AssetId, BTreeSet<AssetId>>,
}

impl Adjacency {
    fn build(graph: &AssetGraph) -> Self {
        let mut upstream: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
        let mut downstream: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
        for edge in &graph.edges {
            if edge.from == edge.to
                || !graph.nodes.contains_key(&edge.from)
                || !graph.nodes.contains_key(&edge.to)
            {
                continue;
            }
            upstream
                .entry(edge.to.clone())
                .or_default()
                .insert(edge.from.clone());
            downstream
                .entry(edge.from.clone())
                .or_default()
                .insert(edge.to.clone());
        }
        Self {
            upstream,
            downstream,
        }
    }

    fn bfs_bounded(
        seeds: &BTreeSet<AssetId>,
        adj: &BTreeMap<AssetId, BTreeSet<AssetId>>,
        bound: HopBound,
    ) -> BTreeSet<AssetId> {
        let mut visited = BTreeSet::new();
        let mut queue: VecDeque<(AssetId, usize)> = VecDeque::new();
        for seed in seeds {
            if visited.insert(seed.clone()) {
                queue.push_back((seed.clone(), 0));
            }
        }
        let max_depth = match bound {
            HopBound::Unbounded => usize::MAX,
            HopBound::Depth(d) => d,
        };
        while let Some((curr, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            if let Some(nexts) = adj.get(&curr) {
                for next in nexts {
                    if visited.insert(next.clone()) {
                        queue.push_back((next.clone(), depth + 1));
                    }
                }
            }
        }
        visited
    }
}

#[derive(Default)]
struct ClauseMatch {
    nodes: BTreeSet<AssetId>,
    steps: BTreeSet<StepId>,
    edge_steps: BTreeSet<StepId>,
    shield_targets: BTreeSet<AssetId>,
}

impl ClauseMatch {
    fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.steps.is_empty()
    }

    fn intersect(&self, other: &Self, eval_graph: &AssetGraph) -> Self {
        let nodes: BTreeSet<AssetId> = self.nodes.intersection(&other.nodes).cloned().collect();
        let mut steps: BTreeSet<StepId> = self.steps.intersection(&other.steps).cloned().collect();
        // Retain a step after intersection only when it is nodeless or at least
        // one of its produced nodes survived in `nodes`, preventing phantom
        // matches when two clauses hit different outputs of one multi-output step.
        steps.retain(|step_id| {
            let produced = step_produced_nodes(eval_graph, step_id);
            produced.is_empty() || produced.iter().any(|nid| nodes.contains(nid))
        });

        let mut edge_steps = BTreeSet::new();
        for s in &self.edge_steps {
            if steps.contains(s) {
                edge_steps.insert(s.clone());
            }
        }
        for s in &other.edge_steps {
            if steps.contains(s) {
                edge_steps.insert(s.clone());
            }
        }

        let mut shield_targets = BTreeSet::new();
        for t in self.shield_targets.union(&other.shield_targets) {
            let guarded_by_surviving = eval_graph.seams.iter().any(|(step_id, seam)| {
                seam.gate && seam.gate_target.as_ref() == Some(t) && steps.contains(step_id)
            });
            if guarded_by_surviving {
                shield_targets.insert(t.clone());
            }
        }
        Self {
            nodes,
            steps,
            edge_steps,
            shield_targets,
        }
    }
}

fn step_produced_nodes(eval_graph: &AssetGraph, step_id: &str) -> BTreeSet<AssetId> {
    let mut produced = BTreeSet::new();
    for (id, node) in &eval_graph.nodes {
        if node.step.as_deref() == Some(step_id)
            || eval_graph.earliest_producer(id) == Some(step_id)
        {
            produced.insert(id.clone());
        }
    }
    produced
}

/// Resolve the target asset node(s) of a nodeless step in priority order:
/// explicit `gate_target`, attached plumbing drawer anchor, or the distinct
/// `edge.to` target(s) mutated by `via == Some(step_id)` edges.
pub(crate) fn nodeless_step_targets(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    step_id: &str,
) -> BTreeSet<AssetId> {
    let mut targets = BTreeSet::new();
    let Some(seam) = eval_graph.seams.get(step_id) else {
        return targets;
    };
    if let Some(target) = seam
        .gate_target
        .as_ref()
        .filter(|id| eval_graph.nodes.contains_key(*id))
    {
        targets.insert(target.clone());
        return targets;
    }
    if let Some(anchor) = folded
        .classification
        .step_to_drawer_anchor
        .get(step_id)
        .filter(|id| eval_graph.nodes.contains_key(*id))
    {
        targets.insert(anchor.clone());
        return targets;
    }
    for edge in &eval_graph.edges {
        if edge.via.as_deref() == Some(step_id) && eval_graph.nodes.contains_key(&edge.to) {
            targets.insert(edge.to.clone());
        }
    }
    targets
}

fn add_matched_step(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    step_id: &str,
    mark_as_edge: bool,
    out: &mut ClauseMatch,
    traversal_seeds: &mut BTreeSet<AssetId>,
) {
    out.steps.insert(step_id.to_string());
    if mark_as_edge {
        out.edge_steps.insert(step_id.to_string());
    }
    if let Some(seam) = eval_graph.seams.get(step_id) {
        if seam.gate {
            if let Some(target) = &seam.gate_target {
                if eval_graph.nodes.contains_key(target) {
                    out.shield_targets.insert(target.clone());
                }
            }
        }
    }
    let produced = step_produced_nodes(eval_graph, step_id);
    if !produced.is_empty() {
        traversal_seeds.extend(produced.iter().cloned());
        out.nodes.extend(produced);
    } else {
        traversal_seeds.extend(nodeless_step_targets(eval_graph, folded, step_id));
    }
}

fn record_producing_steps_for_nodes(
    eval_graph: &AssetGraph,
    nodes: &BTreeSet<AssetId>,
    steps: &mut BTreeSet<StepId>,
) {
    for id in nodes {
        if let Some(node) = eval_graph.nodes.get(id) {
            if let Some(s) = &node.step {
                steps.insert(s.clone());
            }
        }
        if let Some(s) = eval_graph.earliest_producer(id) {
            steps.insert(s.to_string());
        }
    }
}

fn record_steps_for_traversed_nodes(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    nodes: &BTreeSet<AssetId>,
    steps: &mut BTreeSet<StepId>,
) {
    record_producing_steps_for_nodes(eval_graph, nodes, steps);
    for (step_id, seam) in &eval_graph.seams {
        let produced_any = eval_graph.nodes.iter().any(|(id, node)| {
            node.step.as_deref() == Some(step_id.as_str())
                || eval_graph.earliest_producer(id) == Some(step_id.as_str())
        });
        if produced_any {
            continue;
        }
        let attached = seam.gate_target.as_ref().is_some_and(|t| nodes.contains(t))
            || folded
                .classification
                .step_to_drawer_anchor
                .get(step_id)
                .is_some_and(|a| nodes.contains(a))
            || eval_graph
                .edges
                .iter()
                .any(|e| e.via.as_deref() == Some(step_id.as_str()) && nodes.contains(&e.to));
        if attached {
            steps.insert(step_id.clone());
        }
    }
}

fn evaluate_clause(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    signals: &FilterSignals<'_>,
    adj: &Adjacency,
    clause: &SelectorClause,
) -> ClauseMatch {
    let mut matched = ClauseMatch::default();
    let mut seeds: BTreeSet<AssetId> = BTreeSet::new();

    match &clause.atom {
        SelectorAtom::Op(pat) => {
            for (step_id, seam) in &eval_graph.seams {
                let SeamKind::Op { name, version } = &seam.kind else {
                    continue;
                };
                if operator_matches(pat, name, version) {
                    add_matched_step(eval_graph, folded, step_id, true, &mut matched, &mut seeds);
                }
            }
        }
        SelectorAtom::Step(pat) => {
            for step_id in eval_graph.seams.keys() {
                if glob_match(pat, &step_id.to_ascii_lowercase()) {
                    add_matched_step(eval_graph, folded, step_id, true, &mut matched, &mut seeds);
                }
            }
        }
        SelectorAtom::Stage(pat) => {
            for id in eval_graph.nodes.keys() {
                if folded
                    .classification
                    .node_stages
                    .get(id)
                    .is_some_and(|s| glob_match(pat, &s.display_label().to_ascii_lowercase()))
                {
                    matched.nodes.insert(id.clone());
                    seeds.insert(id.clone());
                }
            }
            for (step_id, seam) in &eval_graph.seams {
                if folded
                    .classification
                    .step_stages
                    .get(step_id)
                    .is_some_and(|s| glob_match(pat, &s.display_label().to_ascii_lowercase()))
                {
                    matched.steps.insert(step_id.clone());
                    if seam.gate {
                        if let Some(target) = &seam.gate_target {
                            if eval_graph.nodes.contains_key(target) {
                                matched.shield_targets.insert(target.clone());
                            }
                        }
                    }
                    if step_produced_nodes(eval_graph, step_id).is_empty() {
                        seeds.extend(nodeless_step_targets(eval_graph, folded, step_id));
                    }
                }
            }
        }
        SelectorAtom::Group(pat) => {
            for (id, node) in &eval_graph.nodes {
                if node
                    .group
                    .as_deref()
                    .is_some_and(|g| glob_match(pat, &g.to_ascii_lowercase()))
                {
                    matched.nodes.insert(id.clone());
                    seeds.insert(id.clone());
                }
            }
            for (step_id, seam) in &eval_graph.seams {
                if seam
                    .group
                    .as_deref()
                    .is_some_and(|g| glob_match(pat, &g.to_ascii_lowercase()))
                {
                    add_matched_step(eval_graph, folded, step_id, false, &mut matched, &mut seeds);
                }
            }
        }
        SelectorAtom::Tag(pat) => {
            for (step_id, seam) in &eval_graph.seams {
                if seam
                    .tags
                    .iter()
                    .any(|t| glob_match(pat, &t.to_ascii_lowercase()))
                {
                    add_matched_step(eval_graph, folded, step_id, false, &mut matched, &mut seeds);
                }
            }
        }
        SelectorAtom::Kind(pat) => {
            for (id, node) in &eval_graph.nodes {
                let node_has = folded.classification.node_kinds.get(id).is_some_and(|ks| {
                    ks.iter()
                        .any(|k| glob_match(pat, &k.label().to_ascii_lowercase()))
                });
                let step_has = node
                    .step
                    .as_deref()
                    .and_then(|s| folded.classification.step_kinds.get(s))
                    .is_some_and(|ks| {
                        ks.iter()
                            .any(|k| glob_match(pat, &k.label().to_ascii_lowercase()))
                    })
                    || eval_graph
                        .earliest_producer(id)
                        .and_then(|s| folded.classification.step_kinds.get(s))
                        .is_some_and(|ks| {
                            ks.iter()
                                .any(|k| glob_match(pat, &k.label().to_ascii_lowercase()))
                        });
                if node_has || step_has {
                    matched.nodes.insert(id.clone());
                    seeds.insert(id.clone());
                }
            }
            for step_id in eval_graph.seams.keys() {
                if folded
                    .classification
                    .step_kinds
                    .get(step_id)
                    .is_some_and(|ks| {
                        ks.iter()
                            .any(|k| glob_match(pat, &k.label().to_ascii_lowercase()))
                    })
                {
                    add_matched_step(eval_graph, folded, step_id, false, &mut matched, &mut seeds);
                }
            }
        }
        SelectorAtom::Status { filter, .. } => {
            for step_id in eval_graph.seams.keys() {
                let st = signals
                    .statuses
                    .get(step_id)
                    .copied()
                    .unwrap_or(SeamStatus::NotRun);
                if filter.matches(st) {
                    add_matched_step(eval_graph, folded, step_id, false, &mut matched, &mut seeds);
                }
            }
        }
        SelectorAtom::Name(pat) => {
            if pat.contains('*') {
                for (id, node) in &eval_graph.nodes {
                    let label_lower = node.label.to_ascii_lowercase();
                    let base_matches = label_lower
                        .rsplit_once('/')
                        .is_some_and(|(_, base)| glob_match(pat, base));
                    if glob_match(pat, &label_lower) || base_matches {
                        matched.nodes.insert(id.clone());
                        seeds.insert(id.clone());
                    }
                }
                for step_id in eval_graph.seams.keys() {
                    if glob_match(pat, &step_id.to_ascii_lowercase()) {
                        add_matched_step(
                            eval_graph,
                            folded,
                            step_id,
                            true,
                            &mut matched,
                            &mut seeds,
                        );
                    }
                }
            } else {
                // Tier 1: exact node label, exact path basename, or exact step name.
                for (id, node) in &eval_graph.nodes {
                    let exact_label = node.label.eq_ignore_ascii_case(pat);
                    let exact_base = node
                        .label
                        .rsplit_once('/')
                        .is_some_and(|(_, base)| base.eq_ignore_ascii_case(pat));
                    if exact_label || exact_base {
                        matched.nodes.insert(id.clone());
                        seeds.insert(id.clone());
                    }
                }
                for step_id in eval_graph.seams.keys() {
                    if step_id.eq_ignore_ascii_case(pat) {
                        add_matched_step(
                            eval_graph,
                            folded,
                            step_id,
                            true,
                            &mut matched,
                            &mut seeds,
                        );
                    }
                }
                // Tier 2: exact file/dataset stem fallback when Tier 1 found nothing.
                if matched.is_empty() {
                    for (id, node) in &eval_graph.nodes {
                        if !matches!(node.kind, AssetKind::File | AssetKind::Dataset) {
                            continue;
                        }
                        let base = node
                            .label
                            .rsplit_once('/')
                            .map_or(node.label.as_str(), |(_, b)| b);
                        if let Some((stem, _)) = base.rsplit_once('.') {
                            if stem.eq_ignore_ascii_case(pat) {
                                matched.nodes.insert(id.clone());
                                seeds.insert(id.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    // Only node-predicate atoms derive producing steps from `matched.nodes`
    // before traversal; step-predicate atoms (`Op`, `Step`, `Tag`, `Status`)
    // already hold the exact seams that matched the atom and must not pull in
    // unrelated nodeless gates or sibling steps sharing an output node.
    let is_step_predicate = matches!(
        clause.atom,
        SelectorAtom::Op(_)
            | SelectorAtom::Step(_)
            | SelectorAtom::Tag(_)
            | SelectorAtom::Status { .. }
    );
    if !is_step_predicate && !matched.nodes.is_empty() {
        record_producing_steps_for_nodes(eval_graph, &matched.nodes, &mut matched.steps);
    }

    if clause.has_traversal() && !seeds.is_empty() {
        let expanded = if clause.at {
            let down = Adjacency::bfs_bounded(&seeds, &adj.downstream, HopBound::Unbounded);
            Adjacency::bfs_bounded(&down, &adj.upstream, HopBound::Unbounded)
        } else {
            let mut acc = seeds.clone();
            if let Some(up) = clause.upstream {
                acc.extend(Adjacency::bfs_bounded(&seeds, &adj.upstream, up));
            }
            if let Some(down) = clause.downstream {
                acc.extend(Adjacency::bfs_bounded(&seeds, &adj.downstream, down));
            }
            acc
        };
        matched.nodes = expanded;
        record_steps_for_traversed_nodes(eval_graph, folded, &matched.nodes, &mut matched.steps);
    }

    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_plain_substring_leaves_single_word_untouched() {
        assert_eq!(
            parse_query("gleif"),
            Ok(QueryExpr::Substring("gleif".to_string()))
        );
        assert_eq!(
            parse_query("  build/edgar.parquet  "),
            Ok(QueryExpr::Substring("build/edgar.parquet".to_string()))
        );
        assert_eq!(parse_query("   "), Ok(QueryExpr::Substring(String::new())));
    }

    #[test]
    fn parse_graph_operators_depths_at_qualifiers_and_set_algebra() {
        let parsed = parse_query("+crosswalk_edges+").expect("parse +name+");
        assert_eq!(
            parsed,
            QueryExpr::Selector(vec![vec![SelectorClause {
                raw: "+crosswalk_edges+".to_string(),
                at: false,
                upstream: Some(HopBound::Unbounded),
                downstream: Some(HopBound::Unbounded),
                atom: SelectorAtom::Name("crosswalk_edges".to_string()),
            }]])
        );

        let depth = parse_query("1+orders+2").expect("parse depth bounds");
        assert_eq!(
            depth,
            QueryExpr::Selector(vec![vec![SelectorClause {
                raw: "1+orders+2".to_string(),
                at: false,
                upstream: Some(HopBound::Depth(1)),
                downstream: Some(HopBound::Depth(2)),
                atom: SelectorAtom::Name("orders".to_string()),
            }]])
        );

        let at_op = parse_query("@op:http_fetch@1").expect("parse @op:name@version");
        assert_eq!(
            at_op,
            QueryExpr::Selector(vec![vec![SelectorClause {
                raw: "@op:http_fetch@1".to_string(),
                at: true,
                upstream: None,
                downstream: None,
                atom: SelectorAtom::Op("http_fetch@1".to_string()),
            }]])
        );

        let combo = parse_query("+crosswalk_edges+,stage:shape op:finetype_validate")
            .expect("parse intersection + union");
        let QueryExpr::Selector(terms) = combo else {
            panic!("expected Selector");
        };
        assert_eq!(terms.len(), 2);
        assert_eq!(terms[0].len(), 2);
        assert_eq!(terms[1].len(), 1);
        assert_eq!(terms[0][1].atom, SelectorAtom::Stage("shape".to_string()));
        assert_eq!(
            terms[1][0].atom,
            SelectorAtom::Op("finetype_validate".to_string())
        );
    }

    #[test]
    fn parse_rejects_malformed_selectors_with_plain_messages() {
        for bad in [
            "+",
            "@",
            "1+",
            "++orders",
            "orders++",
            "@+orders",
            "@orders+",
            "@@orders",
            "+@orders",
            "1+@orders",
            "+@orders+",
            "foo+bar",
            "orders,",
            ",orders",
            "orders,,customers",
            "op:",
            ":orders",
            "unknown:foo",
            "status:banana",
            "999999999999999999999999999+orders",
        ] {
            let err = parse_query(bad).expect_err(&format!("expected error for {bad:?}"));
            assert!(
                matches!(err, SelectorIssue::Invalid { .. }),
                "expected Invalid for {bad:?}, got {err:?}"
            );
            assert!(!err.message().is_empty());
        }
    }

    #[test]
    fn glob_match_handles_wildcards_without_backtracking() {
        assert!(glob_match("http_*", "http_fetch"));
        assert!(glob_match("*ncen*", "fetch_ncen_2026q2"));
        assert!(glob_match("a*b*c", "axxxbyyyc"));
        assert!(!glob_match("a*b*c", "axxxbyyy"));
        assert!(glob_match("*", ""));
        assert!(glob_match("exact", "exact"));
        assert!(!glob_match("exact", "exact_extra"));
    }

    #[test]
    fn operator_versions_match_by_whole_leading_components() {
        assert!(operator_matches("splink@1", "splink", "1"));
        assert!(operator_matches("splink@1", "splink", "1.2.3"));
        assert!(operator_matches("splink@1.2", "splink", "1.2.3"));
        assert!(operator_matches("splink@10", "splink", "10.0.0"));
        assert!(!operator_matches("splink@1", "splink", "10.0.0"));
        assert!(!operator_matches("splink@1.2", "splink", "1.20.0"));
        assert!(!operator_matches("splink@2", "splink", "1.0.0"));
        assert!(!operator_matches("http_fetch@1", "splink", "1.0.0"));
    }

    #[test]
    fn matches_synthetic_step_handles_substring_and_structured_selectors() {
        assert!(matches_synthetic_step("", "model", "Model"));
        assert!(matches_synthetic_step("mod", "model", "Model"));
        assert!(matches_synthetic_step("stage:model", "model", "Model"));
        assert!(matches_synthetic_step("step:model", "model", "Model"));
        assert!(matches_synthetic_step("model*", "model", "Model"));
        assert!(matches_synthetic_step("model orders", "model", "Model"));
        assert!(matches_synthetic_step(
            "stage:model,step:model",
            "model",
            "Model"
        ));
        assert!(!matches_synthetic_step("+model", "model", "Model"));
        assert!(!matches_synthetic_step("stage:shape", "model", "Model"));
        assert!(!matches_synthetic_step("op:splink", "model", "Model"));
        assert!(!matches_synthetic_step("unknown:foo", "model", "Model"));
    }

    #[test]
    fn reconcile_synthetic_step_issue_clears_matched_terms_and_keeps_errors() {
        // Exact single-term match clears unresolved issue.
        let stage_issue = Some(SelectorIssue::Unresolved {
            terms: vec!["stage:model".to_string()],
            message: "No stage matches \"stage:model\".".to_string(),
        });
        assert_eq!(
            reconcile_synthetic_step_issue("stage:model", stage_issue, "model", "Model"),
            None
        );

        // Partial union clears matched `model` term and keeps genuinely missing `+missing+`.
        let union_issue = Some(SelectorIssue::Unresolved {
            terms: vec!["model".to_string(), "+missing+".to_string()],
            message: "Unresolved selectors: \"model\", \"+missing+\".".to_string(),
        });
        assert_eq!(
            reconcile_synthetic_step_issue("model +missing+", union_issue, "model", "Model"),
            Some(SelectorIssue::Unresolved {
                terms: vec!["+missing+".to_string()],
                message: "No step or table matches \"missing\".".to_string(),
            })
        );

        // Partial union with a bare unresolved token (`missing` in `model missing`)
        // formats with `unresolved_clause_message`, not `Nothing matches`.
        let bare_union_issue = Some(SelectorIssue::Unresolved {
            terms: vec!["model".to_string(), "missing".to_string()],
            message: "Unresolved selectors: \"model\", \"missing\".".to_string(),
        });
        assert_eq!(
            reconcile_synthetic_step_issue("model missing", bare_union_issue, "model", "Model"),
            Some(SelectorIssue::Unresolved {
                terms: vec!["missing".to_string()],
                message: "No step or table matches \"missing\".".to_string(),
            })
        );

        // A bare substring token inside a union (`mod` in `mod orders`) does
        // NOT match `model` under selector-mode exact/glob matching and keeps
        // its unresolved warning, while `model orders` and `mod* orders` clear it.
        let sub_union_issue = Some(SelectorIssue::Unresolved {
            terms: vec!["mod".to_string()],
            message: "No step or table matches \"mod\".".to_string(),
        });
        assert_eq!(
            reconcile_synthetic_step_issue("mod orders", sub_union_issue.clone(), "model", "Model"),
            sub_union_issue
        );
        let exact_union_issue = Some(SelectorIssue::Unresolved {
            terms: vec!["model".to_string()],
            message: "No step or table matches \"model\".".to_string(),
        });
        assert_eq!(
            reconcile_synthetic_step_issue("model orders", exact_union_issue, "model", "Model"),
            None
        );
        let glob_union_issue = Some(SelectorIssue::Unresolved {
            terms: vec!["mod*".to_string()],
            message: "No step or table matches \"mod*\".".to_string(),
        });
        assert_eq!(
            reconcile_synthetic_step_issue("mod* orders", glob_union_issue, "model", "Model"),
            None
        );

        // Empty intersection (`a,b`) keeps `Nothing matches` formatting when left alone.
        let empty_inter_union = Some(SelectorIssue::Unresolved {
            terms: vec!["model".to_string(), "a,b".to_string()],
            message: "Unresolved selectors: \"model\", \"a,b\".".to_string(),
        });
        assert_eq!(
            reconcile_synthetic_step_issue("model a,b", empty_inter_union, "model", "Model"),
            Some(SelectorIssue::Unresolved {
                terms: vec!["a,b".to_string()],
                message: "Nothing matches \"a,b\".".to_string(),
            })
        );

        // Empty intersection (`stage:model,stage:shape`) is NOT cleared.
        let inter_issue = Some(SelectorIssue::Unresolved {
            terms: vec!["stage:model".to_string()],
            message: "No stage matches \"stage:model\".".to_string(),
        });
        assert!(matches!(
            reconcile_synthetic_step_issue(
                "stage:model,stage:shape",
                inter_issue,
                "model",
                "Model"
            ),
            Some(SelectorIssue::Unresolved { .. })
        ));

        // Syntax errors pass through untouched.
        let syntax_issue = Some(SelectorIssue::Invalid {
            message: "Unknown selector \"unknown:\".".to_string(),
        });
        assert_eq!(
            reconcile_synthetic_step_issue("unknown:foo", syntax_issue.clone(), "model", "Model"),
            syntax_issue
        );
    }
}

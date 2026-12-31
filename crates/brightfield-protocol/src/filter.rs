//! Non-destructive graph filtering and lineage traversal over the uncollapsed graph.
//!
//! Filtering evaluates search queries, stage/kind quick chips, warning signals,
//! and upstream/downstream lineage over the full uncollapsed [`AssetGraph`],
//! then projects matched nodes onto the currently visible [`FoldedGraph`] so
//! collapsed tiles stay undimmed and show accurate hidden match counts.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::collapse::FoldedGraph;
use crate::contract_graph::SeamStatus;
use crate::graph::{AssetGraph, AssetId, AssetKind, SeamKind, StepId};
use crate::selector::{
    evaluate_query, nodeless_step_targets, QueryOutcome, SelectorEval, SelectorIssue,
};
use crate::stage::{KindBadge, ResolvedStage};

/// Direction of lineage traversal from [`FilterState::lineage_anchor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineageDirection {
    /// Upstream ancestors feeding the anchor (inclusive).
    Upstream,
    /// Downstream descendants fed by the anchor (inclusive).
    Downstream,
    /// Both upstream ancestors and downstream descendants (inclusive).
    Both,
}

/// Active quick-chip, search, and lineage filter criteria.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterState {
    /// Plain substring query or structured graph selector (`+name+`, `N+name`,
    /// `@name`, `op:<name>`, `step:`, `stage:`, `group:`, `tag:`, `kind:`,
    /// `status:`, `*` wildcards, space union, comma intersection).
    pub query: String,
    /// Optional resolved stage filter chip.
    pub stage: Option<ResolvedStage>,
    /// Optional derived kind badge filter chip.
    pub kind: Option<KindBadge>,
    /// When `true`, keep only degraded, failed, warning, or quarantine-bearing nodes.
    pub warnings_only: bool,
    /// Optional anchor node id for lineage focus.
    pub lineage_anchor: Option<AssetId>,
    /// Traversal direction from `lineage_anchor` (defaults to [`LineageDirection::Both`]).
    pub lineage_dir: Option<LineageDirection>,
    /// Uncollapsed member nodes captured when `lineage_anchor` was set (such as
    /// the full-graph nodes behind a collapsed `StageTile`, `GroupTile`, or
    /// `Family` tile), keeping lineage focus alive across fold/unfold changes.
    pub lineage_seed_nodes: BTreeSet<AssetId>,
}

/// External run-health signals consumed by [`evaluate_filter`].
#[derive(Debug, Clone, Copy)]
pub struct FilterSignals<'a> {
    /// Execution status per step.
    pub statuses: &'a BTreeMap<StepId, SeamStatus>,
    /// Quarantine row counts keyed by asset id.
    pub quarantine_rows: &'a BTreeMap<AssetId, u64>,
    /// Steps carrying a warning about the whole step or a failed check, which
    /// match with everything they make.
    pub warning_steps: &'a BTreeSet<StepId>,
    /// Steps carrying a warning about one table or statement, with the nodes
    /// it is about. Those nodes match by their own issue, and the step's other
    /// nodes do not.
    pub one_item_warnings: &'a BTreeMap<StepId, BTreeSet<AssetId>>,
}

impl FilterSignals<'_> {
    /// The nodes `step`'s warnings are about, when it is warned and no warning
    /// is about the whole step.
    #[must_use]
    pub fn only_one_item_warnings(&self, step: &str) -> Option<&BTreeSet<AssetId>> {
        self.one_item_warnings
            .get(step)
            .filter(|_| !step_has_warning(step, self))
    }
}

/// Result of evaluating a [`FilterState`] against the full and folded graphs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterMatches {
    /// `true` when at least one filter criterion is active.
    pub active: bool,
    /// Matched node ids in the uncollapsed graph.
    pub matched_full_nodes: BTreeSet<AssetId>,
    /// Visible node and tile ids in the folded graph that should remain undimmed.
    pub visible_matches: BTreeSet<AssetId>,
    /// Number of matched full nodes hidden inside each collapsed visible tile or drawer anchor.
    pub hidden_match_counts: BTreeMap<AssetId, usize>,
    /// Pure lineage BFS node set when `FilterState::lineage_anchor` is active,
    /// kept apart from `matched_full_nodes` so nodeless step filtering checks
    /// lineage independently of query/kind predicates.
    pub lineage_nodes: Option<BTreeSet<AssetId>>,
    /// Steps matched by a structured selector query (when `query` uses selector
    /// grammar), kept so [`step_matches_filter`] stays aligned with Graph
    /// matches without re-parsing the selector per row.
    pub selector_matched_steps: Option<BTreeSet<StepId>>,
    /// Nodes matched by a structured selector query (prior to Stage/Kind/Warnings
    /// chip intersection), kept so `one_item_warnings` checks stay aligned
    /// between `evaluate_filter` and [`step_matches_filter`].
    pub selector_matched_nodes: Option<BTreeSet<AssetId>>,
    /// Node-producing steps matched as marked edges (such as `op:<name>`,
    /// `step:<name>`, or a direct step name selector) whose incoming routed
    /// edges into a matched output node stay full ink even when upstream
    /// endpoints dim.
    pub matched_edge_steps: BTreeSet<StepId>,
    /// Nodeless steps matched as marked edges whose incoming routed edges into
    /// a matched target stay full ink.
    pub matched_nodeless_edge_steps: BTreeSet<StepId>,
    /// Visible target node ids whose validation shield edge matched (such as
    /// `op:finetype_validate`), keeping that shielded edge full ink.
    pub matched_shield_targets: BTreeSet<AssetId>,
    /// Syntax error or unresolvable-selector diagnostic for the filter bar.
    pub selector_issue: Option<SelectorIssue>,
}

impl FilterMatches {
    /// Whether a visible routed edge should be dimmed under this filter.
    ///
    /// Edges remain full ink when the filter is inactive, when both visible
    /// endpoints match, when a matched operator or step edge feeds a matched
    /// visible target (`matched_edge_steps` or `matched_nodeless_edge_steps`),
    /// or when a validation shield on the edge matched
    /// (`matched_shield_targets`).
    #[must_use]
    pub fn is_edge_dimmed(
        &self,
        from: &AssetId,
        to: &AssetId,
        vias: &[StepId],
        shield: bool,
    ) -> bool {
        if !self.active {
            return false;
        }
        if self.visible_matches.contains(from) && self.visible_matches.contains(to) {
            return false;
        }
        if self.visible_matches.contains(to)
            && vias.iter().any(|s| {
                self.matched_edge_steps.contains(s) || self.matched_nodeless_edge_steps.contains(s)
            })
        {
            return false;
        }
        if shield && self.matched_shield_targets.contains(to) {
            return false;
        }
        true
    }
}

pub(crate) fn bfs_directed(
    seeds: &BTreeSet<AssetId>,
    adj: &BTreeMap<AssetId, BTreeSet<AssetId>>,
) -> BTreeSet<AssetId> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    for seed in seeds {
        if visited.insert(seed.clone()) {
            queue.push_back(seed.clone());
        }
    }
    while let Some(curr) = queue.pop_front() {
        if let Some(nexts) = adj.get(&curr) {
            for next in nexts {
                if visited.insert(next.clone()) {
                    queue.push_back(next.clone());
                }
            }
        }
    }
    visited
}

fn compute_lineage_set(
    graph_full: &AssetGraph,
    folded: &FoldedGraph,
    anchor: &AssetId,
    seed_nodes: &BTreeSet<AssetId>,
    dir: LineageDirection,
) -> BTreeSet<AssetId> {
    let mut seeds = BTreeSet::new();
    if !seed_nodes.is_empty() {
        for id in seed_nodes {
            if graph_full.nodes.contains_key(id) {
                seeds.insert(id.clone());
            }
        }
    }
    if seeds.is_empty() {
        if graph_full.nodes.contains_key(anchor) {
            seeds.insert(anchor.clone());
        } else {
            for (full_id, vis_id) in &folded.full_to_visible {
                if vis_id == anchor && graph_full.nodes.contains_key(full_id) {
                    seeds.insert(full_id.clone());
                }
            }
        }
    }
    if seeds.is_empty() {
        return seeds;
    }

    let mut upstream: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
    let mut downstream: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
    for edge in &graph_full.edges {
        if edge.from == edge.to
            || !graph_full.nodes.contains_key(&edge.from)
            || !graph_full.nodes.contains_key(&edge.to)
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

    match dir {
        LineageDirection::Upstream => bfs_directed(&seeds, &upstream),
        LineageDirection::Downstream => bfs_directed(&seeds, &downstream),
        LineageDirection::Both => {
            let mut out = bfs_directed(&seeds, &upstream);
            out.extend(bfs_directed(&seeds, &downstream));
            out
        }
    }
}

fn step_has_warning(step: &str, signals: &FilterSignals<'_>) -> bool {
    signals.statuses.get(step) == Some(&SeamStatus::Failed) || signals.warning_steps.contains(step)
}

fn step_matches_query(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    step: &str,
    query: &str,
) -> bool {
    if step.to_ascii_lowercase().contains(query) {
        return true;
    }
    if folded
        .classification
        .step_stages
        .get(step)
        .is_some_and(|s| s.display_label().to_ascii_lowercase().contains(query))
    {
        return true;
    }
    if folded
        .classification
        .step_kinds
        .get(step)
        .is_some_and(|ks| {
            ks.iter()
                .any(|k| k.label().to_ascii_lowercase().contains(query))
        })
    {
        return true;
    }
    let Some(seam) = eval_graph.seams.get(step) else {
        return false;
    };
    if seam
        .group
        .as_deref()
        .is_some_and(|g| g.to_ascii_lowercase().contains(query))
    {
        return true;
    }
    if seam
        .tags
        .iter()
        .any(|t| t.to_ascii_lowercase().contains(query))
    {
        return true;
    }
    if let SeamKind::Op { name, .. } = &seam.kind {
        if name.to_ascii_lowercase().contains(query) {
            return true;
        }
    }
    false
}

fn matches_query(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    node_id: &AssetId,
    query: &str,
) -> bool {
    let Some(node) = eval_graph.nodes.get(node_id) else {
        return false;
    };
    if node.label.to_ascii_lowercase().contains(query) {
        return true;
    }
    if folded
        .classification
        .node_stages
        .get(node_id)
        .is_some_and(|s| s.display_label().to_ascii_lowercase().contains(query))
    {
        return true;
    }
    if folded
        .classification
        .node_kinds
        .get(node_id)
        .is_some_and(|ks| {
            ks.iter()
                .any(|k| k.label().to_ascii_lowercase().contains(query))
        })
    {
        return true;
    }
    if node
        .step
        .as_deref()
        .is_some_and(|s| step_matches_query(eval_graph, folded, s, query))
    {
        return true;
    }
    eval_graph
        .earliest_producer(node_id)
        .is_some_and(|s| step_matches_query(eval_graph, folded, s, query))
}

/// Evaluate `filter` over the uncollapsed `graph_full` (including any CTE nodes
/// expanded in `folded`) and project matches onto `folded`'s visible nodes and
/// collapsed tiles.
#[must_use]
pub fn evaluate_filter(
    graph_full: &AssetGraph,
    folded: &FoldedGraph,
    signals: &FilterSignals<'_>,
    filter: &FilterState,
) -> FilterMatches {
    let raw_query = filter.query.trim();
    let has_query = !raw_query.is_empty();
    let has_lineage = filter.lineage_anchor.is_some();
    let active = has_query
        || filter.stage.is_some()
        || filter.kind.is_some()
        || filter.warnings_only
        || has_lineage;

    if !active {
        return FilterMatches::default();
    }

    let eval_graph = folded.cte_working_graph.as_ref().unwrap_or(graph_full);

    let lineage_set = filter.lineage_anchor.as_ref().map(|anchor| {
        compute_lineage_set(
            eval_graph,
            folded,
            anchor,
            &filter.lineage_seed_nodes,
            filter.lineage_dir.unwrap_or(LineageDirection::Both),
        )
    });

    let query_outcome = has_query.then(|| evaluate_query(eval_graph, folded, signals, raw_query));
    if let Some(QueryOutcome::Invalid(issue)) = query_outcome {
        return FilterMatches {
            active: true,
            lineage_nodes: lineage_set,
            selector_matched_steps: Some(BTreeSet::new()),
            selector_matched_nodes: Some(BTreeSet::new()),
            selector_issue: Some(issue),
            ..FilterMatches::default()
        };
    }

    let query_selector: Option<&SelectorEval> = match &query_outcome {
        Some(QueryOutcome::Selector(sel)) => Some(sel),
        _ => None,
    };
    let substring_needle: &str = match &query_outcome {
        Some(QueryOutcome::Substring(s)) => s.as_str(),
        _ => "",
    };

    // Evaluate nodeless steps (checks, measures, validation gates, and other
    // write-nothing operators) against active predicates together and project
    // matches onto their target/anchor node in `visible_matches` and
    // `hidden_match_counts`, keeping `matched_full_nodes` to asset nodes only
    // (`step_matches_filter_covers_nodeless_drawer_gates_and_checks_across_predicates`).
    let mut steps_with_nodes: BTreeSet<&str> = BTreeSet::new();
    for (id, node) in &eval_graph.nodes {
        if let Some(step) = node.step.as_deref() {
            steps_with_nodes.insert(step);
        }
        if let Some(step) = eval_graph.earliest_producer(id) {
            steps_with_nodes.insert(step);
        }
    }

    let mut substring_matched_any = false;
    let mut matched_full_nodes = BTreeSet::new();
    for (id, node) in &eval_graph.nodes {
        if let Some(sel) = query_selector {
            if !sel.nodes.contains(id) {
                continue;
            }
        } else if has_query {
            if matches_query(eval_graph, folded, id, substring_needle) {
                substring_matched_any = true;
            } else {
                continue;
            }
        }
        if let Some(ref set) = lineage_set {
            if !set.contains(id) {
                continue;
            }
        }
        if let Some(ref target_stage) = filter.stage {
            if folded.classification.node_stages.get(id) != Some(target_stage) {
                continue;
            }
        }
        if let Some(target_kind) = filter.kind {
            let node_has_kind = folded
                .classification
                .node_kinds
                .get(id)
                .is_some_and(|ks| ks.contains(&target_kind));
            let step_has_kind = node
                .step
                .as_deref()
                .and_then(|s| folded.classification.step_kinds.get(s))
                .is_some_and(|ks| ks.contains(&target_kind))
                || eval_graph
                    .earliest_producer(id)
                    .and_then(|s| folded.classification.step_kinds.get(s))
                    .is_some_and(|ks| ks.contains(&target_kind));
            if !node_has_kind && !step_has_kind {
                continue;
            }
        }
        if filter.warnings_only {
            let step_warn = node
                .step
                .as_deref()
                .is_some_and(|s| step_has_warning(s, signals))
                || eval_graph
                    .earliest_producer(id)
                    .is_some_and(|s| step_has_warning(s, signals));
            let quarantine_warn = signals
                .quarantine_rows
                .get(id)
                .is_some_and(|&rows| rows > 0);
            let is_warn = node.issue.is_some() || step_warn || quarantine_warn;
            if !is_warn {
                continue;
            }
        }
        matched_full_nodes.insert(id.clone());
    }

    let mut visible_matches = BTreeSet::new();
    let mut hidden_match_counts: BTreeMap<AssetId, usize> = BTreeMap::new();
    for full_id in &matched_full_nodes {
        let visible_id = folded.full_to_visible.get(full_id).unwrap_or(full_id);
        if folded.graph.nodes.contains_key(visible_id) {
            visible_matches.insert(visible_id.clone());
            if visible_id != full_id {
                *hidden_match_counts.entry(visible_id.clone()).or_insert(0) += 1;
            }
        }
    }

    let mut matched_edge_steps: BTreeSet<StepId> = BTreeSet::new();
    let mut matched_nodeless_edge_steps: BTreeSet<StepId> = BTreeSet::new();
    let mut matched_shield_targets: BTreeSet<AssetId> = BTreeSet::new();
    let mut matched_nodeless_steps: BTreeSet<StepId> = BTreeSet::new();

    for step_id in eval_graph.seams.keys() {
        if has_query
            && query_selector.is_none()
            && !substring_matched_any
            && step_matches_query(eval_graph, folded, step_id, substring_needle)
        {
            substring_matched_any = true;
        }
        let nodeless = !steps_with_nodes.contains(step_id.as_str());
        if !nodeless && !filter.warnings_only {
            continue;
        }
        if !step_itself_matches(
            eval_graph,
            folded,
            signals,
            filter,
            StepQueryMatch {
                substring: substring_needle,
                selector_steps: query_selector.map(|s| &s.steps),
                selector_nodes: query_selector.map(|s| &s.nodes),
            },
            lineage_set.as_ref(),
            step_id,
        ) {
            continue;
        }
        if filter.warnings_only {
            // The collapsed tile holding a warned step shows its badge, even
            // when the warned table is drawn somewhere else.
            visible_matches.extend(collapsed_tile_of(folded, step_id).cloned());
        }
        // A warning about one item is not about what the step reads.
        if !nodeless || (filter.warnings_only && signals.only_one_item_warnings(step_id).is_some())
        {
            continue;
        }
        matched_nodeless_steps.insert(step_id.clone());
        let mut counted_visible: BTreeSet<AssetId> = BTreeSet::new();
        for target_id in nodeless_step_targets(eval_graph, folded, step_id) {
            if let Some(ref set) = lineage_set {
                if !set.contains(&target_id) {
                    continue;
                }
            }
            let visible_id = folded.full_to_visible.get(&target_id).unwrap_or(&target_id);
            if folded.graph.nodes.contains_key(visible_id)
                && counted_visible.insert(visible_id.clone())
            {
                visible_matches.insert(visible_id.clone());
                *hidden_match_counts.entry(visible_id.clone()).or_insert(0) += 1;
            }
        }
    }

    if let Some(sel) = query_selector {
        for step_id in &sel.edge_steps {
            if steps_with_nodes.contains(step_id.as_str()) {
                let keeps_step = eval_graph.nodes.iter().any(|(id, node)| {
                    (node.step.as_deref() == Some(step_id.as_str())
                        || eval_graph.earliest_producer(id) == Some(step_id.as_str()))
                        && matched_full_nodes.contains(id)
                });
                if keeps_step {
                    matched_edge_steps.insert(step_id.clone());
                }
            } else if matched_nodeless_steps.contains(step_id) {
                matched_nodeless_edge_steps.insert(step_id.clone());
            }
        }
        for target_id in &sel.shield_targets {
            let guard_matched = eval_graph.seams.iter().any(|(step_id, seam)| {
                seam.gate
                    && seam.gate_target.as_ref() == Some(target_id)
                    && matched_nodeless_steps.contains(step_id)
            });
            if guard_matched {
                let visible_id = folded.full_to_visible.get(target_id).unwrap_or(target_id);
                if folded.graph.nodes.contains_key(visible_id) {
                    matched_shield_targets.insert(visible_id.clone());
                }
            }
        }
    }

    let selector_issue = if let Some(sel) = query_selector {
        sel.issue.clone()
    } else if has_query && !substring_matched_any {
        Some(SelectorIssue::Unresolved {
            terms: vec![raw_query.to_string()],
            message: format!("No step or table matches \"{raw_query}\"."),
        })
    } else {
        None
    };

    FilterMatches {
        active: true,
        matched_full_nodes,
        visible_matches,
        hidden_match_counts,
        lineage_nodes: lineage_set,
        selector_matched_steps: query_selector.map(|s| s.steps.clone()),
        selector_matched_nodes: query_selector.map(|s| s.nodes.clone()),
        matched_edge_steps,
        matched_nodeless_edge_steps,
        matched_shield_targets,
        selector_issue,
    }
}

/// The collapsed stage, group or family tile, or the closed plumbing drawer's
/// anchor, that `step_id` is folded into.
fn collapsed_tile_of<'a>(folded: &'a FoldedGraph, step_id: &str) -> Option<&'a AssetId> {
    let visible = folded.step_to_visible.get(step_id)?;
    let node = folded.graph.nodes.get(visible)?;
    let is_tile = matches!(
        node.kind,
        AssetKind::StageTile | AssetKind::GroupTile | AssetKind::Family
    );
    // An open drawer's steps have rows and cards of their own.
    let is_anchor = node.plumbing_drawer.is_some()
        && folded.classification.step_to_drawer_anchor.get(step_id) == Some(visible);
    (is_tile || is_anchor).then_some(visible)
}

/// Whether `step_id` matches the active `filter`, sharing the same predicate
/// rules as [`evaluate_filter`] so Graph and Spine dimming stay aligned
/// (`step_matches_filter_covers_nodeless_drawer_gates_and_checks_across_predicates`).
///
/// Steps that produce nodes in the evaluation graph defer to
/// `matches.matched_full_nodes`, unless the `Warnings` filter is on and the step
/// has a warning about one item, which may be a node another step makes. Those
/// steps, and nodeless steps (such as publish-gate operators
/// or standalone SQL checks/measures), evaluate lineage against
/// `matches.lineage_nodes`, warnings via `step_has_warning`, stage, kind, and
/// query directly.
#[must_use]
pub fn step_matches_filter(
    graph_full: &AssetGraph,
    folded: &FoldedGraph,
    signals: &FilterSignals<'_>,
    filter: &FilterState,
    matches: &FilterMatches,
    step_id: &str,
) -> bool {
    if !matches.active {
        return true;
    }
    let eval_graph = folded.cte_working_graph.as_ref().unwrap_or(graph_full);

    let mut produced_any = false;
    for (nid, node) in &eval_graph.nodes {
        if node.step.as_deref() == Some(step_id)
            || eval_graph.earliest_producer(nid) == Some(step_id)
        {
            produced_any = true;
            if matches.matched_full_nodes.contains(nid) {
                return true;
            }
        }
    }
    let warned_itself = filter.warnings_only && signals.one_item_warnings.contains_key(step_id);
    if produced_any && !warned_itself {
        return false;
    }

    let query = filter.query.trim().to_ascii_lowercase();
    let query_match = StepQueryMatch {
        substring: if matches.selector_matched_steps.is_some() {
            ""
        } else {
            query.as_str()
        },
        selector_steps: matches.selector_matched_steps.as_ref(),
        selector_nodes: matches.selector_matched_nodes.as_ref(),
    };
    step_itself_matches(
        eval_graph,
        folded,
        signals,
        filter,
        query_match,
        matches.lineage_nodes.as_ref(),
        step_id,
    )
}

#[derive(Clone, Copy)]
struct StepQueryMatch<'a> {
    substring: &'a str,
    selector_steps: Option<&'a BTreeSet<StepId>>,
    selector_nodes: Option<&'a BTreeSet<AssetId>>,
}

/// Whether the step meets every active predicate by its own name, stage, kinds,
/// warnings and place in the graph, whatever its nodes match.
fn step_itself_matches(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    signals: &FilterSignals<'_>,
    filter: &FilterState,
    query: StepQueryMatch<'_>,
    lineage_nodes: Option<&BTreeSet<AssetId>>,
    step_id: &str,
) -> bool {
    let warned_items = signals
        .one_item_warnings
        .get(step_id)
        .filter(|_| filter.warnings_only);

    if let Some(lineage) = lineage_nodes {
        let mut made = eval_graph
            .nodes
            .iter()
            .filter(|(id, node)| {
                node.step.as_deref() == Some(step_id)
                    || eval_graph.earliest_producer(id) == Some(step_id)
            })
            .map(|(id, _)| id)
            .peekable();
        // A step is in the lineage by what it makes, changes or checks, not by
        // a table it only reads.
        let in_lineage = warned_items.is_some_and(|items| !items.is_disjoint(lineage))
            || if made.peek().is_some() {
                made.any(|id| lineage.contains(id))
            } else {
                folded
                    .classification
                    .step_to_drawer_anchor
                    .get(step_id)
                    .is_some_and(|anchor| lineage.contains(anchor))
                    || eval_graph
                        .seams
                        .get(step_id)
                        .and_then(|seam| seam.gate_target.as_ref())
                        .is_some_and(|target| lineage.contains(target))
                    || eval_graph.edges.iter().any(|edge| {
                        edge.via.as_deref() == Some(step_id) && lineage.contains(&edge.to)
                    })
            };
        if !in_lineage {
            return false;
        }
    }

    if filter.warnings_only && warned_items.is_none() && !step_has_warning(step_id, signals) {
        return false;
    }

    if let Some(ref target_stage) = filter.stage {
        if folded.classification.step_stages.get(step_id) != Some(target_stage) {
            return false;
        }
    }

    if let Some(target_kind) = filter.kind {
        let has_kind = folded
            .classification
            .step_kinds
            .get(step_id)
            .is_some_and(|ks| ks.contains(&target_kind));
        if !has_kind {
            return false;
        }
    }

    if let Some(sel_steps) = query.selector_steps {
        let matched_by_selector = sel_steps.contains(step_id)
            || warned_items.is_some_and(|items| {
                query
                    .selector_nodes
                    .is_some_and(|nodes| !items.is_disjoint(nodes))
            });
        if !matched_by_selector {
            return false;
        }
    } else if !query.substring.is_empty()
        && !step_matches_query(eval_graph, folded, step_id, query.substring)
        && !warned_items.is_some_and(|items| {
            items
                .iter()
                .any(|id| matches_query(eval_graph, folded, id, query.substring))
        })
    {
        return false;
    }

    true
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    use crate::collapse::{fold_graph, FoldState};
    use crate::contract_graph::SeamStatus;
    use crate::cte::manifest_sql;
    use crate::filter::{evaluate_filter, FilterSignals, FilterState, LineageDirection};
    use crate::graph::{build_graph, load_model_sources};
    use crate::manifest::parse_manifest_str;
    use crate::stage::{ClassificationInput, KindBadge, ResolvedStage};

    fn edgar_gleif_fixture() -> (crate::AssetGraph, BTreeMap<String, String>) {
        let dir =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/protocol/edgar_gleif");
        let yaml = std::fs::read_to_string(dir.join("arcform.yaml")).expect("edgar_gleif manifest");
        let manifest = parse_manifest_str(&yaml).expect("parse edgar_gleif");
        let sources = load_model_sources(&manifest, &dir);
        let graph = build_graph(&manifest, &sources);
        (graph, manifest_sql(&sources))
    }

    #[test]
    fn filter_lineage_traverses_uncollapsed_graph_and_counts_hidden_matches() {
        let (full, sql) = edgar_gleif_fixture();
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);

        let acquire_tile = folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Acquire)
            .expect("Acquire band")
            .id
            .clone();
        let shape_tile = folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Shape)
            .expect("Shape band")
            .id
            .clone();
        let sink = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();

        let statuses = BTreeMap::new();
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &BTreeMap::new(),
        };

        let filter = FilterState {
            query: "ncen".to_string(),
            stage: None,
            kind: None,
            warnings_only: false,
            lineage_anchor: Some(sink.clone()),
            lineage_dir: Some(LineageDirection::Upstream),
            lineage_seed_nodes: BTreeSet::new(),
        };
        let matches = evaluate_filter(&full, &folded, &signals, &filter);
        assert!(matches.active);
        assert!(
            matches.visible_matches.contains(&acquire_tile),
            "Acquire StageTile must stay undimmed when hidden ncen nodes match"
        );
        let acquire_hidden = matches
            .hidden_match_counts
            .get(&acquire_tile)
            .copied()
            .unwrap_or(0);
        let shape_hidden = matches
            .hidden_match_counts
            .get(&shape_tile)
            .copied()
            .unwrap_or(0);
        assert_eq!(
            acquire_hidden, 12,
            "12 hidden ncen fetch/extract nodes inside collapsed Acquire tile"
        );
        assert_eq!(
            shape_hidden, 2,
            "2 hidden ncen tables (ncen_registrant, ncen_series) inside collapsed Shape tile"
        );
        assert_eq!(
            acquire_hidden + shape_hidden,
            matches.matched_full_nodes.len()
        );
        assert!(matches.visible_matches.contains(&shape_tile));
        assert!(!matches.visible_matches.contains(&sink));
        assert!(!matches
            .visible_matches
            .contains("file.edgar_gleif.build/resolved.parquet"));
        assert!(!matches
            .visible_matches
            .contains("asset.edgar_gleif.crosswalk_edges"));

        // Downstream from `resolve` excludes Acquire/Shape tiles and reaches the terminal sink.
        let downstream = evaluate_filter(
            &full,
            &folded,
            &signals,
            &FilterState {
                lineage_anchor: Some("file.edgar_gleif.build/resolved.parquet".to_string()),
                lineage_dir: Some(LineageDirection::Downstream),
                ..FilterState::default()
            },
        );
        assert!(downstream.active);
        assert!(downstream.visible_matches.contains(&sink));
        assert!(downstream
            .visible_matches
            .contains("asset.edgar_gleif.crosswalk_edges"));
        assert!(!downstream.visible_matches.contains(&acquire_tile));
        assert!(!downstream.visible_matches.contains(&shape_tile));

        // Empty filter is inactive.
        let inactive = evaluate_filter(&full, &folded, &signals, &FilterState::default());
        assert!(!inactive.active);
        assert!(inactive.visible_matches.is_empty());

        // Stage + kind chip filter works across collapsed tiles.
        let kind_filter = FilterState {
            stage: Some(ResolvedStage::Model),
            kind: Some(KindBadge::Splink),
            ..FilterState::default()
        };
        let kind_matches = evaluate_filter(&full, &folded, &signals, &kind_filter);
        assert!(kind_matches.active);
        assert!(kind_matches
            .visible_matches
            .contains("file.edgar_gleif.build/resolved.parquet"));
        assert!(!kind_matches.visible_matches.contains(&acquire_tile));
    }

    #[test]
    fn filter_warnings_only_matches_failed_and_quarantine_anchors() {
        let yaml = r"
name: warn_demo
steps:
  - name: load_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/load_orders.sql
  - name: silver_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/silver_orders.sql
  - name: failed_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/failed_orders.sql
  - name: load_customers
    group: ingest/customers
    tags: [plumbing]
    sql: models/load_customers.sql
  - name: silver_customers
    group: ingest/customers
    tags: [plumbing]
    sql: models/silver_customers.sql
  - name: failed_customers
    group: ingest/customers
    tags: [plumbing]
    sql: models/failed_customers.sql
  - name: step_fail
    stage: shape
    sql: models/step_fail.sql
  - name: step_warn
    stage: shape
    sql: models/step_warn.sql
  - name: step_ok
    stage: publish
    sql: models/step_ok.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw_sources = BTreeMap::new();
        raw_sources.insert(
            "load_orders".to_string(),
            Ok("CREATE TABLE raw_orders AS SELECT * FROM read_csv('data/orders.csv');".to_string()),
        );
        raw_sources.insert(
            "silver_orders".to_string(),
            Ok("CREATE TABLE orders AS SELECT * FROM raw_orders;".to_string()),
        );
        raw_sources.insert(
            "failed_orders".to_string(),
            Ok("CREATE TABLE orders__failed AS SELECT * FROM raw_orders WHERE false;".to_string()),
        );
        raw_sources.insert(
            "load_customers".to_string(),
            Ok(
                "CREATE TABLE raw_customers AS SELECT * FROM read_csv('data/customers.csv');"
                    .to_string(),
            ),
        );
        raw_sources.insert(
            "silver_customers".to_string(),
            Ok("CREATE TABLE customers AS SELECT * FROM raw_customers;".to_string()),
        );
        raw_sources.insert(
            "failed_customers".to_string(),
            Ok(
                "CREATE TABLE customers__failed AS SELECT * FROM raw_customers WHERE false;"
                    .to_string(),
            ),
        );
        raw_sources.insert(
            "step_fail".to_string(),
            Ok("CREATE TABLE bad_summary AS SELECT * FROM orders;".to_string()),
        );
        raw_sources.insert(
            "step_warn".to_string(),
            Ok("CREATE TABLE warn_summary AS SELECT * FROM customers;".to_string()),
        );
        raw_sources.insert(
            "step_ok".to_string(),
            Ok("CREATE TABLE good_summary AS SELECT * FROM customers;".to_string()),
        );
        let full = build_graph(&manifest, &raw_sources);
        let sql = manifest_sql(&raw_sources);
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);

        let mut statuses = BTreeMap::new();
        statuses.insert("step_fail".to_string(), SeamStatus::Failed);
        statuses.insert("step_ok".to_string(), SeamStatus::Ok);
        let mut quarantine_rows = BTreeMap::new();
        quarantine_rows.insert("asset.warn_demo.orders__failed".to_string(), 7);
        quarantine_rows.insert("asset.warn_demo.customers__failed".to_string(), 0);
        let mut warning_steps = BTreeSet::new();
        warning_steps.insert("step_warn".to_string());

        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &BTreeMap::new(),
        };
        let filter = FilterState {
            warnings_only: true,
            ..FilterState::default()
        };
        let matches = evaluate_filter(&full, &folded, &signals, &filter);
        assert!(matches.active);
        assert!(matches
            .visible_matches
            .contains("asset.warn_demo.bad_summary"));
        assert!(matches
            .visible_matches
            .contains("asset.warn_demo.warn_summary"));
        assert!(matches.visible_matches.contains("asset.warn_demo.orders"));
        assert_eq!(
            matches
                .hidden_match_counts
                .get("asset.warn_demo.orders")
                .copied(),
            Some(1)
        );
        assert!(!matches
            .visible_matches
            .contains("asset.warn_demo.customers"));
        assert!(!matches
            .visible_matches
            .contains("asset.warn_demo.good_summary"));
    }

    #[test]
    fn filter_query_ignores_protocol_namespace_prefix() {
        let (full, sql) = edgar_gleif_fixture();
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let resting = fold_graph(&full, &input, &FoldState::default_for(&full, &input));
        let expanded = fold_graph(&full, &input, &FoldState::expand_all(&resting));

        let statuses = BTreeMap::new();
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &BTreeMap::new(),
        };

        // Searching a fragment of the protocol name ("gleif") must match only
        // nodes carrying "gleif" in label/step/group/tag/kind, not every node
        // via its `<kind>.edgar_gleif.*` id prefix.
        let matches = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "gleif".to_string(),
                ..FilterState::default()
            },
        );
        assert!(matches.active);
        assert!(matches
            .visible_matches
            .contains("file.edgar_gleif.build/gleif.parquet"));
        assert!(matches
            .visible_matches
            .contains("file.edgar_gleif.build/edgar_gleif.parquet"));
        assert!(!matches
            .visible_matches
            .contains("file.edgar_gleif.build/edgar.parquet"));
        assert!(!matches
            .visible_matches
            .contains("file.edgar_gleif.build/resolved.parquet"));
        assert!(!matches
            .visible_matches
            .contains("asset.edgar_gleif.crosswalk_edges"));
        assert!(!matches
            .visible_matches
            .contains("file.edgar_gleif.datapackage.json"));

        // Searching "file" must not match unrelated `file.<proto>.*` nodes via their id prefix.
        let file_matches = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "file".to_string(),
                ..FilterState::default()
            },
        );
        assert!(!file_matches
            .visible_matches
            .contains("file.edgar_gleif.build/resolved.parquet"));
    }

    #[test]
    fn filter_includes_cte_expanded_nodes_in_search_and_lineage() {
        let yaml = r"
name: cte_filt
steps:
  - name: seed_a
    stage: acquire
    sql: models/seed_a.sql
  - name: seed_b
    stage: acquire
    sql: models/seed_b.sql
  - name: build_model
    stage: shape
    sql: models/build_model.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "seed_a".to_string(),
            Ok("CREATE TABLE raw_a AS SELECT 1 AS id;".to_string()),
        );
        raw.insert(
            "seed_b".to_string(),
            Ok("CREATE TABLE unrelated_b AS SELECT 2 AS id;".to_string()),
        );
        raw.insert(
            "build_model".to_string(),
            Ok(
                "CREATE TABLE final_tbl AS WITH my_cte AS (SELECT id FROM raw_a) SELECT id FROM my_cte;"
                    .to_string(),
            ),
        );
        let full = build_graph(&manifest, &raw);
        let sql = manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };

        let mut state = FoldState::default_for(&full, &input);
        assert!(state.toggle_cte("build_model"));
        let folded = fold_graph(&full, &input, &state);
        let cte_node = crate::cte::cte_id("cte_filt", "final_tbl", "my_cte");
        assert!(folded.graph.nodes.contains_key(&cte_node));

        let statuses = BTreeMap::new();
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &BTreeMap::new(),
        };

        // Substring query on the CTE name matches the visible CTE node and dims unrelated nodes.
        let search = evaluate_filter(
            &full,
            &folded,
            &signals,
            &FilterState {
                query: "my_cte".to_string(),
                ..FilterState::default()
            },
        );
        assert!(search.active);
        assert!(search.visible_matches.contains(&cte_node));
        assert!(!search
            .visible_matches
            .contains("asset.cte_filt.unrelated_b"));

        // Lineage anchored on the CTE node traverses both upstream and downstream.
        let lineage = evaluate_filter(
            &full,
            &folded,
            &signals,
            &FilterState {
                lineage_anchor: Some(cte_node.clone()),
                lineage_dir: Some(LineageDirection::Both),
                ..FilterState::default()
            },
        );
        assert!(lineage.active);
        assert!(lineage.visible_matches.contains(&cte_node));
        assert!(lineage.visible_matches.contains("asset.cte_filt.raw_a"));
        assert!(lineage.visible_matches.contains("asset.cte_filt.final_tbl"));
        assert!(!lineage
            .visible_matches
            .contains("asset.cte_filt.unrelated_b"));
    }

    #[test]
    fn step_matches_filter_covers_nodeless_drawer_gates_and_checks_across_predicates() {
        use crate::contract::parse_contract;
        use crate::contract_graph::build_contract_view;
        use crate::filter::step_matches_filter;

        let contract_json = r#"{
          "contract_version": "b5/1",
          "run": { "run_id": "r1", "protocol": { "name": "gate_check_filter" }, "outcome": "failed" },
          "assets": [
            { "id": "table:orders", "kind": "table", "name": "orders",
              "produced_by": "load_orders", "consumed_by": ["check_amount", "export_orders"] },
            { "id": "table:other_tbl", "kind": "table", "name": "other_tbl",
              "produced_by": "load_other", "consumed_by": [] },
            { "id": "file:build/orders.parquet", "kind": "file", "name": "orders.parquet",
              "produced_by": "export_orders", "consumed_by": ["validate_orders", "describe_orders"] },
            { "id": "file:build/datapackage.json", "kind": "file", "name": "datapackage.json",
              "produced_by": "describe_orders", "consumed_by": ["schema_gate"] }
          ],
          "steps": [
            { "name": "load_orders", "kind": "sql", "status": { "state": "success" } },
            { "name": "load_other", "kind": "sql", "status": { "state": "success" } },
            { "name": "check_amount", "kind": "check", "status": { "state": "success" } },
            { "name": "export_orders", "kind": "op",
              "op_ref": { "name": "parquet_export", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "validate_orders", "kind": "op",
              "op_ref": { "name": "finetype_validate", "version_resolved": "1" },
              "status": { "state": "failed" } },
            { "name": "describe_orders", "kind": "op",
              "op_ref": { "name": "datapackage_describe", "version_resolved": "1" },
              "status": { "state": "success" } },
            { "name": "schema_gate", "kind": "op",
              "op_ref": { "name": "frictionless_validate", "version_resolved": "1" },
              "status": { "state": "unknown" } }
          ]
        }"#;
        let view = build_contract_view(&parse_contract(contract_json.as_bytes()).expect("parse"));
        let full = view.graph;
        for nodeless in ["validate_orders", "schema_gate", "check_amount"] {
            assert!(
                full.nodes
                    .values()
                    .all(|n| n.step.as_deref() != Some(nodeless)),
                "{nodeless} must be nodeless so the test exercises the nodeless filter branch"
            );
        }

        let mut sql = BTreeMap::new();
        sql.insert(
            "load_orders".to_string(),
            "CREATE TABLE orders AS SELECT 1 AS id, 10 AS amount;".to_string(),
        );
        sql.insert(
            "load_other".to_string(),
            "CREATE TABLE other_tbl AS SELECT 2 AS id;".to_string(),
        );
        sql.insert(
            "check_amount".to_string(),
            "SELECT * FROM orders WHERE amount < 0;".to_string(),
        );
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);

        let orders_id = "asset.gate_check_filter.orders".to_string();
        let other_id = "asset.gate_check_filter.other_tbl".to_string();

        // Confirm `check_amount` resolves to the exact stage of the `StageBand`
        // holding it (`orders`'s `Shape` stage, not `Publish`).
        let orders_stage = folded
            .classification
            .node_stages
            .get(&orders_id)
            .expect("orders stage");
        assert_eq!(orders_stage, &ResolvedStage::Shape);
        let check_band = folded
            .bands
            .iter()
            .find(|b| b.step_ids.iter().any(|s| s == "check_amount"))
            .expect("StageBand holding check_amount");
        assert_eq!(&check_band.stage, orders_stage);
        assert_eq!(
            folded.classification.step_stages.get("check_amount"),
            Some(&check_band.stage),
            "check_amount stage must match its target table's StageBand"
        );

        let mut statuses = BTreeMap::new();
        statuses.insert("load_orders".to_string(), SeamStatus::Ok);
        statuses.insert("check_amount".to_string(), SeamStatus::Ok);
        statuses.insert("validate_orders".to_string(), SeamStatus::Failed);
        statuses.insert("schema_gate".to_string(), SeamStatus::NotRun);
        let quarantine_rows = BTreeMap::new();
        let mut warning_steps = BTreeSet::new();
        warning_steps.insert("check_amount".to_string());
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &BTreeMap::new(),
        };

        // 1. Query match / non-match (step name and operator name).
        let q_check = FilterState {
            query: "check_amount".to_string(),
            ..FilterState::default()
        };
        let m_q_check = evaluate_filter(&full, &folded, &signals, &q_check);
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &q_check,
            &m_q_check,
            "check_amount"
        ));
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &q_check,
            &m_q_check,
            "validate_orders"
        ));

        let q_op = FilterState {
            query: "frictionless".to_string(),
            ..FilterState::default()
        };
        let m_q_op = evaluate_filter(&full, &folded, &signals, &q_op);
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &q_op,
            &m_q_op,
            "schema_gate"
        ));
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &q_op,
            &m_q_op,
            "validate_orders"
        ));

        // 2. Stage chip match / non-match (`Publish` for publish gates,
        // `Shape` matching `orders` for `check_amount`).
        let stage_pub = FilterState {
            stage: Some(ResolvedStage::Publish),
            ..FilterState::default()
        };
        let m_stage_pub = evaluate_filter(&full, &folded, &signals, &stage_pub);
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &stage_pub,
            &m_stage_pub,
            "validate_orders"
        ));
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &stage_pub,
            &m_stage_pub,
            "schema_gate"
        ));
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &stage_pub,
            &m_stage_pub,
            "check_amount"
        ));
        let stage_shape = FilterState {
            stage: Some(ResolvedStage::Shape),
            ..FilterState::default()
        };
        let m_stage_shape = evaluate_filter(&full, &folded, &signals, &stage_shape);
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &stage_shape,
            &m_stage_shape,
            "check_amount"
        ));
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &stage_shape,
            &m_stage_shape,
            "validate_orders"
        ));
        let stage_acq = FilterState {
            stage: Some(ResolvedStage::Acquire),
            ..FilterState::default()
        };
        let m_stage_acq = evaluate_filter(&full, &folded, &signals, &stage_acq);
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &stage_acq,
            &m_stage_acq,
            "validate_orders"
        ));
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &stage_acq,
            &m_stage_acq,
            "check_amount"
        ));

        // 3. Kind chip match / non-match (`Check` for SQL checks, `FineType`
        // for `finetype_validate`), projecting nodeless matches onto Graph
        // `visible_matches` and `hidden_match_counts`.
        let kind_check = FilterState {
            kind: Some(KindBadge::Check),
            ..FilterState::default()
        };
        let m_kind_check = evaluate_filter(&full, &folded, &signals, &kind_check);
        assert!(
            m_kind_check.visible_matches.contains(&orders_id),
            "Check kind filter must highlight guarded orders card on the Graph: {:?}",
            m_kind_check.visible_matches
        );
        assert_eq!(
            m_kind_check.hidden_match_counts.get(&orders_id).copied(),
            Some(1),
            "Check kind filter must count matching nodeless check_amount on orders"
        );
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &kind_check,
            &m_kind_check,
            "check_amount"
        ));
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &kind_check,
            &m_kind_check,
            "validate_orders"
        ));
        let kind_ft = FilterState {
            kind: Some(KindBadge::FineType),
            ..FilterState::default()
        };
        let m_kind_ft = evaluate_filter(&full, &folded, &signals, &kind_ft);
        let parquet_anchor = "file.gate_check_filter.build/orders.parquet".to_string();
        assert!(
            m_kind_ft.visible_matches.contains(&parquet_anchor),
            "FineType kind filter must highlight publish drawer anchor on the Graph: {:?}",
            m_kind_ft.visible_matches
        );
        assert_eq!(
            m_kind_ft.hidden_match_counts.get(&parquet_anchor).copied(),
            Some(2),
            "FineType kind filter must count both matching publish-drawer gates (validate_orders and schema_gate) on their drawer anchor"
        );
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &kind_ft,
            &m_kind_ft,
            "validate_orders"
        ));
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &kind_ft,
            &m_kind_ft,
            "check_amount"
        ));
        let kind_csv = FilterState {
            kind: Some(KindBadge::Csv),
            ..FilterState::default()
        };
        let m_kind_csv = evaluate_filter(&full, &folded, &signals, &kind_csv);
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &kind_csv,
            &m_kind_csv,
            "check_amount"
        ));

        // 4. Warnings-only: failed and flagged-warning match; unrun/unflagged does not.
        let warn_only = FilterState {
            warnings_only: true,
            ..FilterState::default()
        };
        let m_warn = evaluate_filter(&full, &folded, &signals, &warn_only);
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &warn_only,
            &m_warn,
            "validate_orders"
        ));
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &warn_only,
            &m_warn,
            "check_amount"
        ));
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &warn_only,
            &m_warn,
            "schema_gate"
        ));

        // 5. Combined lineage_anchor + query matching the nodeless step name:
        // `orders` itself does not match `"check_amount"` (so
        // `matched_full_nodes` does not contain `orders`), yet `lineage_nodes`
        // contains `orders`, so `check_amount` matches when anchored on `orders`
        // and does not match when anchored on unrelated `other_tbl`.
        let lineage_orders_q = FilterState {
            query: "check_amount".to_string(),
            lineage_anchor: Some(orders_id.clone()),
            lineage_dir: Some(LineageDirection::Both),
            ..FilterState::default()
        };
        let m_lin_orders = evaluate_filter(&full, &folded, &signals, &lineage_orders_q);
        assert!(
            !m_lin_orders.matched_full_nodes.contains(&orders_id),
            "anchor table orders must not match query 'check_amount'"
        );
        assert!(
            m_lin_orders.visible_matches.contains(&orders_id),
            "query 'check_amount' must project onto guarded orders card on the Graph"
        );
        assert_eq!(
            m_lin_orders.hidden_match_counts.get(&orders_id).copied(),
            Some(1),
            "query 'check_amount' must record 1 hidden match on orders"
        );
        assert!(
            m_lin_orders
                .lineage_nodes
                .as_ref()
                .is_some_and(|s| s.contains(&orders_id)),
            "lineage_nodes retains orders"
        );
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &lineage_orders_q,
            &m_lin_orders,
            "check_amount"
        ));

        let lineage_other_q = FilterState {
            query: "check_amount".to_string(),
            lineage_anchor: Some(other_id),
            lineage_dir: Some(LineageDirection::Both),
            ..FilterState::default()
        };
        let m_lin_other = evaluate_filter(&full, &folded, &signals, &lineage_other_q);
        assert!(!step_matches_filter(
            &full,
            &folded,
            &signals,
            &lineage_other_q,
            &m_lin_other,
            "check_amount"
        ));

        // Same combined lineage + query check on a drawer gate (`validate_orders`).
        let lineage_orders_gate = FilterState {
            query: "validate_orders".to_string(),
            lineage_anchor: Some(orders_id),
            lineage_dir: Some(LineageDirection::Both),
            ..FilterState::default()
        };
        let m_lin_gate = evaluate_filter(&full, &folded, &signals, &lineage_orders_gate);
        assert!(step_matches_filter(
            &full,
            &folded,
            &signals,
            &lineage_orders_gate,
            &m_lin_gate,
            "validate_orders"
        ));
    }

    #[test]
    fn selector_grammar_lineage_hops_at_and_exact_name_matching() {
        let (full, sql) = edgar_gleif_fixture();
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let resting = fold_graph(&full, &input, &FoldState::default_for(&full, &input));
        let expanded = fold_graph(&full, &input, &FoldState::expand_all(&resting));

        let statuses = BTreeMap::new();
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        let one_item_warnings = BTreeMap::new();
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &one_item_warnings,
        };

        let acquire_tile = resting
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Acquire)
            .expect("Acquire band")
            .id
            .clone();
        let edgar_pq = "file.edgar_gleif.build/edgar.parquet".to_string();
        let gleif_pq = "file.edgar_gleif.build/gleif.parquet".to_string();
        let resolved_pq = "file.edgar_gleif.build/resolved.parquet".to_string();
        let crosswalk = "asset.edgar_gleif.crosswalk_edges".to_string();
        let sink = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();

        // Upstream only: `+resolved.parquet` keeps Acquire/Shape tiles undimmed
        // and dims downstream crosswalk_edges and terminal sink.
        let up = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "+resolved.parquet".to_string(),
                ..FilterState::default()
            },
        );
        assert!(up.active);
        assert_eq!(up.selector_issue, None);
        assert!(up.visible_matches.contains(&resolved_pq));
        assert!(up.visible_matches.contains(&acquire_tile));
        assert!(!up.visible_matches.contains(&crosswalk));
        assert!(!up.visible_matches.contains(&sink));

        // Downstream only: `resolved.parquet+` keeps crosswalk_edges and sink
        // undimmed and dims Acquire.
        let down = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "resolved.parquet+".to_string(),
                ..FilterState::default()
            },
        );
        assert!(down.active);
        assert_eq!(down.selector_issue, None);
        assert!(down.visible_matches.contains(&resolved_pq));
        assert!(down.visible_matches.contains(&crosswalk));
        assert!(down.visible_matches.contains(&sink));
        assert!(!down.visible_matches.contains(&acquire_tile));

        // Both directions: `+resolved.parquet+` includes upstream and downstream.
        let both = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "+resolved.parquet+".to_string(),
                ..FilterState::default()
            },
        );
        assert!(both.visible_matches.contains(&acquire_tile));
        assert!(both.visible_matches.contains(&resolved_pq));
        assert!(both.visible_matches.contains(&crosswalk));
        assert!(both.visible_matches.contains(&sink));

        // Depth-bounded `1+resolved.parquet`: immediate inputs match (sec_entities.parquet
        // and gleif.parquet), while distant sources more than 1 hop upstream dim.
        let one_up = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "1+resolved.parquet".to_string(),
                ..FilterState::default()
            },
        );
        assert!(one_up.matched_full_nodes.contains(&resolved_pq));
        assert!(one_up.matched_full_nodes.contains(&gleif_pq));
        assert!(!one_up.matched_full_nodes.contains(&edgar_pq));
        assert!(!one_up.matched_full_nodes.contains(&crosswalk));

        // `@edgar.parquet`: includes edgar.parquet, its downstream (`resolved.parquet`,
        // `sink`), AND upstream ancestors of those downstream nodes (`gleif.parquet`
        // feeding `resolved.parquet`), unlike `+edgar.parquet+`.
        let at_edgar = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "@edgar.parquet".to_string(),
                ..FilterState::default()
            },
        );
        let plus_edgar = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "+edgar.parquet+".to_string(),
                ..FilterState::default()
            },
        );
        assert!(at_edgar.matched_full_nodes.contains(&edgar_pq));
        assert!(at_edgar.matched_full_nodes.contains(&sink));
        assert!(
            at_edgar.matched_full_nodes.contains(&gleif_pq),
            "@edgar.parquet must include co-upstream gleif.parquet feeding downstream resolved.parquet"
        );
        assert!(
            !plus_edgar.matched_full_nodes.contains(&gleif_pq),
            "+edgar.parquet+ must not include unrelated upstream sibling gleif.parquet"
        );

        // Tier 1 exact-label matching in `+edgar` targets table `edgar`
        // (`asset.edgar_gleif.edgar`) and never substring-matches
        // `build/edgar_gleif.parquet`.
        let edgar_tbl = "asset.edgar_gleif.edgar".to_string();
        let up_edgar_tbl = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "+edgar".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(up_edgar_tbl.selector_issue, None);
        assert!(up_edgar_tbl.matched_full_nodes.contains(&edgar_tbl));
        assert!(
            !up_edgar_tbl.matched_full_nodes.contains(&sink),
            "+edgar must not substring-match build/edgar_gleif.parquet"
        );

        // Tier 2 file/dataset stem fallback: `resolved` has no exact node or
        // step name (the step is `resolve` and the file is `build/resolved.parquet`),
        // so `+resolved` exercises Tier 2 and targets `build/resolved.parquet`
        // without matching downstream `crosswalk_edges` or `sink`.
        assert!(!full.seams.contains_key("resolved"));
        assert!(full
            .nodes
            .values()
            .all(|n| !n.label.eq_ignore_ascii_case("resolved")));
        let up_resolved_stem = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "+resolved".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(up_resolved_stem.selector_issue, None);
        assert!(up_resolved_stem.matched_full_nodes.contains(&resolved_pq));
        assert!(up_resolved_stem.matched_full_nodes.contains(&gleif_pq));
        assert!(!up_resolved_stem.matched_full_nodes.contains(&crosswalk));
        assert!(!up_resolved_stem.matched_full_nodes.contains(&sink));

        // Tier 2 dataset stem fallback on `edgar_gleif+`: matches only the
        // terminal dataset `build/edgar_gleif.parquet` (not `edgar` or `gleif`).
        let down_sink_stem = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "edgar_gleif+".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(down_sink_stem.selector_issue, None);
        assert!(down_sink_stem.matched_full_nodes.contains(&sink));
        assert!(!down_sink_stem.matched_full_nodes.contains(&edgar_pq));
        assert!(!down_sink_stem.matched_full_nodes.contains(&gleif_pq));
    }

    #[test]
    fn selector_grammar_operator_and_shield_keep_marked_edges_full_ink() {
        use crate::filter::step_matches_filter;

        let (full, sql) = edgar_gleif_fixture();
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let resting = fold_graph(&full, &input, &FoldState::default_for(&full, &input));
        let expanded = fold_graph(&full, &input, &FoldState::expand_all(&resting));

        let statuses = BTreeMap::new();
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        let one_item_warnings = BTreeMap::new();
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &one_item_warnings,
        };

        let sec_pq = "file.edgar_gleif.build/sec_entities.parquet".to_string();
        let resolved_pq = "file.edgar_gleif.build/resolved.parquet".to_string();
        let crosswalk = "asset.edgar_gleif.crosswalk_edges".to_string();
        let edgar_out = "asset.edgar_gleif.edgar_gleif_out".to_string();
        let sink = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();

        // `op:splink` matches `resolve` (drawn as marked edges into `resolved.parquet`).
        let op_filter = FilterState {
            query: "op:splink".to_string(),
            ..FilterState::default()
        };
        let op_matches = evaluate_filter(&full, &expanded, &signals, &op_filter);
        assert!(op_matches.active);
        assert_eq!(op_matches.selector_issue, None);
        assert!(op_matches.visible_matches.contains(&resolved_pq));
        assert!(!op_matches.visible_matches.contains(&sec_pq));
        assert!(!op_matches.visible_matches.contains(&sink));
        assert!(op_matches.matched_edge_steps.contains("resolve"));
        assert!(
            !op_matches.is_edge_dimmed(&sec_pq, &resolved_pq, &["resolve".to_string()], false),
            "op:splink must keep resolve's marked edge full ink even though upstream sec_entities.parquet dims"
        );
        assert!(
            op_matches.is_edge_dimmed(&resolved_pq, &crosswalk, &["tier".to_string()], false),
            "unrelated downstream edge must dim under op:splink"
        );
        assert!(step_matches_filter(
            &full,
            &expanded,
            &signals,
            &op_filter,
            &op_matches,
            "resolve"
        ));
        assert!(!step_matches_filter(
            &full,
            &expanded,
            &signals,
            &op_filter,
            &op_matches,
            "tier"
        ));

        // Versioned operator selector `op:splink@1` matches identically.
        let op_ver = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "op:splink@1".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(op_ver.selector_issue, None);
        assert!(op_ver.matched_edge_steps.contains("resolve"));

        // Nodeless gate operator `op:finetype_validate` keeps its shielded edge
        // full ink and highlights the guarded terminal dataset.
        let gate_filter = FilterState {
            query: "op:finetype_validate".to_string(),
            ..FilterState::default()
        };
        let gate_matches = evaluate_filter(&full, &resting, &signals, &gate_filter);
        assert!(gate_matches.active);
        assert_eq!(gate_matches.selector_issue, None);
        assert!(gate_matches.visible_matches.contains(&sink));
        assert_eq!(
            gate_matches.hidden_match_counts.get(&sink).copied(),
            Some(1)
        );
        assert!(gate_matches.matched_shield_targets.contains(&sink));
        assert!(
            !gate_matches.is_edge_dimmed(
                &edgar_out,
                &sink,
                &["export_edgar_gleif".to_string()],
                true
            ),
            "op:finetype_validate must keep the shielded edge into edgar_gleif.parquet full ink"
        );
        assert!(
            gate_matches.is_edge_dimmed(&resolved_pq, &crosswalk, &["tier".to_string()], false),
            "unshielded edges must dim under op:finetype_validate"
        );
        assert!(step_matches_filter(
            &full,
            &resting,
            &signals,
            &gate_filter,
            &gate_matches,
            "validate"
        ));
        assert!(!step_matches_filter(
            &full,
            &resting,
            &signals,
            &gate_filter,
            &gate_matches,
            "resolve"
        ));

        // Combining `op:http_fetch` with an incompatible Stage chip (`Publish`)
        // drops Acquire edges from `matched_edge_steps`.
        let conflict = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "op:http_fetch".to_string(),
                stage: Some(ResolvedStage::Publish),
                ..FilterState::default()
            },
        );
        assert!(conflict.matched_edge_steps.is_empty());
        assert!(conflict.visible_matches.is_empty());

        // Narrowing a multi-output step (`step:load,ncen_registrant`) keeps
        // incoming `load` edges into `ncen_registrant` full ink while dimming
        // `load` edges into dimmed sibling outputs (`ncen_series`).
        let ncen_reg = "asset.edgar_gleif.ncen_registrant".to_string();
        let ncen_ser = "asset.edgar_gleif.ncen_series".to_string();
        let ncen_dir = "file.edgar_gleif.build/ncen/2026q2".to_string();
        let load_narrow = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "step:load,ncen_registrant".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(load_narrow.selector_issue, None);
        assert!(load_narrow.visible_matches.contains(&ncen_reg));
        assert!(!load_narrow.visible_matches.contains(&ncen_ser));
        assert!(load_narrow.matched_edge_steps.contains("load"));
        assert!(
            !load_narrow.is_edge_dimmed(&ncen_dir, &ncen_reg, &["load".to_string()], false),
            "load edge into matched ncen_registrant stays full ink"
        );
        assert!(
            load_narrow.is_edge_dimmed(&ncen_dir, &ncen_ser, &["load".to_string()], false),
            "load edge into dimmed sibling ncen_series must dim"
        );
    }

    #[test]
    fn versioned_operator_selectors_match_the_versions_arc_resolves() {
        use crate::graph::{build_graph_from_reading, SeamKind};

        let dir =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/protocol/edgar_gleif");
        let manifest = arc::spec::Manifest::load(&dir).expect("load edgar_gleif");
        let reading = arc::spec::read_protocol(&dir, &arc::spec::ReadOptions::default())
            .expect("arc reads edgar_gleif");
        let full = build_graph_from_reading(&manifest, &reading);
        // The manifest says `splink@1`; arc's reading carries the full version.
        assert_eq!(
            full.seams["resolve"].kind,
            SeamKind::Op {
                name: "splink".to_string(),
                version: "1.0.0".to_string(),
            }
        );

        let sql = manifest_sql(&load_model_sources(&manifest, &dir));
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let resting = fold_graph(&full, &input, &FoldState::default_for(&full, &input));
        let expanded = fold_graph(&full, &input, &FoldState::expand_all(&resting));
        let statuses = BTreeMap::new();
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        let one_item_warnings = BTreeMap::new();
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &one_item_warnings,
        };
        let run = |query: &str| {
            evaluate_filter(
                &full,
                &expanded,
                &signals,
                &FilterState {
                    query: query.to_string(),
                    ..FilterState::default()
                },
            )
        };

        let unversioned = run("op:splink");
        assert!(unversioned.matched_edge_steps.contains("resolve"));
        for query in [
            "op:splink@1",
            "op:splink@1.0",
            "op:splink@1.0.0",
            "op:SPLINK@1",
            "op:spl*@1",
            "op:splink@*",
            "op:splink@1.*",
        ] {
            let matches = run(query);
            assert_eq!(matches.selector_issue, None, "{query}");
            assert_eq!(
                matches.matched_edge_steps, unversioned.matched_edge_steps,
                "{query}"
            );
            assert_eq!(
                matches.visible_matches, unversioned.visible_matches,
                "{query}"
            );
        }
        for query in [
            "op:splink@2",
            "op:splink@1.1",
            "op:splink@1.0.1",
            "op:splink@",
            "op:splink@1.",
        ] {
            let matches = run(query);
            assert!(matches.selector_issue.is_some(), "{query}");
            assert!(matches.matched_edge_steps.is_empty(), "{query}");
            assert!(matches.visible_matches.is_empty(), "{query}");
        }
    }

    #[test]
    fn selector_grammar_qualifiers_set_algebra_and_issues() {
        use crate::selector::SelectorIssue;

        let (full, sql) = edgar_gleif_fixture();
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let resting = fold_graph(&full, &input, &FoldState::default_for(&full, &input));
        let expanded = fold_graph(&full, &input, &FoldState::expand_all(&resting));

        let mut statuses = BTreeMap::new();
        statuses.insert("tier".to_string(), SeamStatus::Failed);
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        let one_item_warnings = BTreeMap::new();
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &one_item_warnings,
        };

        let edgar_pq = "file.edgar_gleif.build/edgar.parquet".to_string();
        let gleif_pq = "file.edgar_gleif.build/gleif.parquet".to_string();
        let resolved_pq = "file.edgar_gleif.build/resolved.parquet".to_string();
        let crosswalk = "asset.edgar_gleif.crosswalk_edges".to_string();
        let sink = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();

        // Union (`edgar.parquet gleif.parquet`).
        let union = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "edgar.parquet gleif.parquet".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(union.selector_issue, None);
        assert!(union.visible_matches.contains(&edgar_pq));
        assert!(union.visible_matches.contains(&gleif_pq));
        assert!(!union.visible_matches.contains(&resolved_pq));

        // Intersection (`+crosswalk_edges+,op:splink`).
        let inter = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "+crosswalk_edges+,op:splink".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(inter.selector_issue, None);
        assert!(inter.visible_matches.contains(&resolved_pq));
        assert!(!inter.visible_matches.contains(&crosswalk));
        assert!(inter.matched_edge_steps.contains("resolve"));

        // Status qualifier + downstream (`status:failed+`).
        let failed_cone = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "status:failed+".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(failed_cone.selector_issue, None);
        assert!(failed_cone.visible_matches.contains(&crosswalk));
        assert!(failed_cone.visible_matches.contains(&sink));
        assert!(!failed_cone.visible_matches.contains(&resolved_pq));

        // Invalid syntax produces `SelectorIssue::Invalid` and leaves no visible matches.
        let invalid = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "bogus:foo".to_string(),
                ..FilterState::default()
            },
        );
        assert!(invalid.active);
        assert!(invalid.visible_matches.is_empty());
        assert!(matches!(
            invalid.selector_issue,
            Some(SelectorIssue::Invalid { .. })
        ));

        // Unresolvable operator reports cleanly.
        let missing_op = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "op:does_not_exist".to_string(),
                ..FilterState::default()
            },
        );
        assert!(missing_op.active);
        assert!(missing_op.visible_matches.is_empty());
        assert_eq!(
            missing_op.selector_issue,
            Some(SelectorIssue::Unresolved {
                terms: vec!["op:does_not_exist".to_string()],
                message: "No operator matches \"op:does_not_exist\".".to_string(),
            })
        );

        // Partial union keeps valid matches full ink while reporting the missing term.
        let partial = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "resolved.parquet +no_such_table+".to_string(),
                ..FilterState::default()
            },
        );
        assert!(partial.visible_matches.contains(&resolved_pq));
        assert_eq!(
            partial.selector_issue,
            Some(SelectorIssue::Unresolved {
                terms: vec!["+no_such_table+".to_string()],
                message: "No step or table matches \"no_such_table\".".to_string(),
            })
        );

        // Empty intersection of two valid clauses reports cleanly.
        let empty_inter = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "stage:acquire,stage:publish".to_string(),
                ..FilterState::default()
            },
        );
        assert!(empty_inter.visible_matches.is_empty());
        assert_eq!(
            empty_inter.selector_issue,
            Some(SelectorIssue::Unresolved {
                terms: vec!["stage:acquire,stage:publish".to_string()],
                message: "Nothing matches \"stage:acquire,stage:publish\".".to_string(),
            })
        );

        // Intersecting two distinct outputs of the same multi-output step
        // (`load` produces both `ncen_registrant` and `ncen_series`) must
        // prune `load` and report `Nothing matches` rather than leaving a
        // phantom step match.
        let sibling_inter = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "ncen_registrant,ncen_series".to_string(),
                ..FilterState::default()
            },
        );
        assert!(sibling_inter.visible_matches.is_empty());
        assert_eq!(
            sibling_inter.selector_matched_steps,
            Some(BTreeSet::new()),
            "shared multi-output producer load must be pruned when output nodes are disjoint"
        );
        assert_eq!(
            sibling_inter.selector_issue,
            Some(SelectorIssue::Unresolved {
                terms: vec!["ncen_registrant,ncen_series".to_string()],
                message: "Nothing matches \"ncen_registrant,ncen_series\".".to_string(),
            })
        );

        // Valid nodeless intersections preserve the gate and shield target:
        // lineage traversal (`+edgar_gleif.parquet`) attaches its gate, and
        // `stage:publish` matches `validate` directly.
        let gate_inter = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "+edgar_gleif.parquet,op:finetype_validate".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(gate_inter.selector_issue, None);
        assert!(gate_inter.visible_matches.contains(&sink));
        assert!(gate_inter.matched_shield_targets.contains(&sink));

        let gate_stage_inter = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "op:finetype_validate,stage:publish".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(gate_stage_inter.selector_issue, None);
        assert!(gate_stage_inter.visible_matches.contains(&sink));
        assert!(gate_stage_inter.matched_shield_targets.contains(&sink));

        // `op:parquet_export` must NOT pull unrelated nodeless gate `validate`
        // into `selector_matched_steps` or `hidden_match_counts`, and
        // `op:parquet_export,op:finetype_validate` must report an empty intersection.
        let pq_export = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "op:parquet_export".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(pq_export.selector_issue, None);
        assert!(pq_export.visible_matches.contains(&sink));
        assert!(
            !pq_export
                .selector_matched_steps
                .as_ref()
                .is_some_and(|s| s.contains("validate")),
            "op:parquet_export must not pull nodeless gate validate into matched steps"
        );
        assert_eq!(
            pq_export.hidden_match_counts.get(&sink).copied(),
            None,
            "op:parquet_export must not add a spurious hidden-match pill on sink"
        );
        let disjoint_ops = evaluate_filter(
            &full,
            &resting,
            &signals,
            &FilterState {
                query: "op:parquet_export,op:finetype_validate".to_string(),
                ..FilterState::default()
            },
        );
        assert!(disjoint_ops.visible_matches.is_empty());
        assert!(disjoint_ops.matched_shield_targets.is_empty());
        assert_eq!(
            disjoint_ops.selector_issue,
            Some(SelectorIssue::Unresolved {
                terms: vec!["op:parquet_export,op:finetype_validate".to_string()],
                message: "Nothing matches \"op:parquet_export,op:finetype_validate\".".to_string(),
            })
        );

        // Disjoint nodeless intersection reports unresolved cleanly.
        let gate_miss = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "op:finetype_validate,edgar.parquet".to_string(),
                ..FilterState::default()
            },
        );
        assert!(gate_miss.visible_matches.is_empty());
        assert!(gate_miss.matched_shield_targets.is_empty());
        assert_eq!(
            gate_miss.selector_issue,
            Some(SelectorIssue::Unresolved {
                terms: vec!["op:finetype_validate,edgar.parquet".to_string()],
                message: "Nothing matches \"op:finetype_validate,edgar.parquet\".".to_string(),
            })
        );
    }

    #[test]
    fn stage_selector_matches_stage_chip_and_one_item_warnings_stay_aligned() {
        use crate::filter::step_matches_filter;

        let (full, sql) = edgar_gleif_fixture();
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let resting = fold_graph(&full, &input, &FoldState::default_for(&full, &input));
        let expanded = fold_graph(&full, &input, &FoldState::expand_all(&resting));

        let statuses = BTreeMap::new();
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        // Attach a one-item warning on step `load` (Shape) pointing at `resolved.parquet` (Model).
        let resolved_pq = "file.edgar_gleif.build/resolved.parquet".to_string();
        let mut one_item_warnings: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        one_item_warnings.insert("load".to_string(), BTreeSet::from([resolved_pq.clone()]));
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &one_item_warnings,
        };

        // `stage:shape` must produce the exact same node set as the Stage::Shape chip.
        let stage_sel = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                query: "stage:shape".to_string(),
                ..FilterState::default()
            },
        );
        let stage_chip = evaluate_filter(
            &full,
            &expanded,
            &signals,
            &FilterState {
                stage: Some(ResolvedStage::Shape),
                ..FilterState::default()
            },
        );
        assert_eq!(
            stage_sel.matched_full_nodes, stage_chip.matched_full_nodes,
            "stage:shape selector must match the same nodes as the Stage chip"
        );

        // Under warnings_only + stage:Shape chip + structured selector targeting
        // the warned item (`resolved.parquet` in Model), `evaluate_filter` keeps
        // the collapsed Shape tile lit AND `step_matches_filter` matches `load`.
        let shape_tile = resting
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Shape)
            .expect("Shape band")
            .id
            .clone();
        let aligned_filter = FilterState {
            query: "resolved.parquet+".to_string(),
            stage: Some(ResolvedStage::Shape),
            warnings_only: true,
            ..FilterState::default()
        };
        let aligned_matches = evaluate_filter(&full, &resting, &signals, &aligned_filter);
        let tile_lit = aligned_matches.visible_matches.contains(&shape_tile);
        let step_lit = step_matches_filter(
            &full,
            &resting,
            &signals,
            &aligned_filter,
            &aligned_matches,
            "load",
        );
        assert!(
            tile_lit && step_lit,
            "Graph tile ({tile_lit}) and Spine step ({step_lit}) must agree on one_item_warnings"
        );
    }

    #[test]
    fn selector_grammar_anchors_nodeless_in_place_mutation_step_on_target() {
        use crate::graph::{AssetGraph, AssetKind, AssetNode, Edge, Seam, SeamKind};

        let src = "asset.mut_demo.src".to_string();
        let target = "asset.mut_demo.target".to_string();
        let sibling = "asset.mut_demo.sibling".to_string();
        let after_target = "asset.mut_demo.after_target".to_string();

        let make_table = |id: &str, label: &str, step: &str| AssetNode {
            id: id.to_string(),
            kind: AssetKind::Table,
            label: label.to_string(),
            step: Some(step.to_string()),
            family_count: None,
            issue: None,
            stage: None,
            group: None,
            kinds: Vec::new(),
            plumbing_drawer: None,
            tile_steps: Vec::new(),
            tile_group_count: None,
        };
        let make_seam = |step: &str, index: usize| Seam {
            step: step.to_string(),
            index,
            kind: SeamKind::Sql {
                model: format!("models/{step}.sql"),
            },
            gate: false,
            description: None,
            stage: Some("shape".to_string()),
            stage_authored: true,
            group: None,
            tags: Vec::new(),
            gate_target: None,
            command: None,
        };

        let mut nodes = BTreeMap::new();
        nodes.insert(src.clone(), make_table(&src, "src", "make_src"));
        nodes.insert(target.clone(), make_table(&target, "target", "make_target"));
        nodes.insert(sibling.clone(), make_table(&sibling, "sibling", "use_src"));
        nodes.insert(
            after_target.clone(),
            make_table(&after_target, "after_target", "use_target"),
        );

        let mut seams = BTreeMap::new();
        seams.insert("make_src".to_string(), make_seam("make_src", 0));
        seams.insert("make_target".to_string(), make_seam("make_target", 1));
        // Nodeless in-place SQL mutation (`INSERT INTO target SELECT * FROM src`):
        // emits `src -> target` and self-loop `target -> target` with via = append_target.
        seams.insert("append_target".to_string(), make_seam("append_target", 2));
        seams.insert("use_src".to_string(), make_seam("use_src", 3));
        seams.insert("use_target".to_string(), make_seam("use_target", 4));

        let full = AssetGraph {
            protocol: "mut_demo".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: src.clone(),
                    to: target.clone(),
                    via: Some("append_target".to_string()),
                    shield: false,
                },
                Edge {
                    from: target.clone(),
                    to: target.clone(),
                    via: Some("append_target".to_string()),
                    shield: false,
                },
                Edge {
                    from: src.clone(),
                    to: sibling.clone(),
                    via: Some("use_src".to_string()),
                    shield: false,
                },
                Edge {
                    from: target.clone(),
                    to: after_target.clone(),
                    via: Some("use_target".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };

        let sql = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let input = ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let folded = fold_graph(&full, &input, &FoldState::default_for(&full, &input));
        let statuses = BTreeMap::new();
        let quarantine_rows = BTreeMap::new();
        let warning_steps = BTreeSet::new();
        let one_item_warnings = BTreeMap::new();
        let signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warning_steps,
            one_item_warnings: &one_item_warnings,
        };

        // Bare `step:append_target` highlights mutated `target` (not `src` or `sibling`),
        // records `append_target` in `matched_nodeless_edge_steps` (not `matched_edge_steps`),
        // and keeps `src -> target` edge full ink while dimming `src -> sibling`.
        let bare = evaluate_filter(
            &full,
            &folded,
            &signals,
            &FilterState {
                query: "step:append_target".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(bare.selector_issue, None);
        assert!(bare.visible_matches.contains(&target));
        assert!(!bare.visible_matches.contains(&src));
        assert!(!bare.visible_matches.contains(&sibling));
        assert!(bare.matched_nodeless_edge_steps.contains("append_target"));
        assert!(!bare.matched_edge_steps.contains("append_target"));
        assert!(!bare.is_edge_dimmed(&src, &target, &["append_target".to_string()], false));
        assert!(bare.is_edge_dimmed(&src, &sibling, &["append_target".to_string()], false));
        assert!(bare.is_edge_dimmed(&src, &sibling, &["use_src".to_string()], false));

        // `append_target+` traverses downstream from `target` (`target`, `after_target`)
        // and does not leak into `src` or `sibling`.
        let down = evaluate_filter(
            &full,
            &folded,
            &signals,
            &FilterState {
                query: "append_target+".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(down.selector_issue, None);
        assert!(down.visible_matches.contains(&target));
        assert!(down.visible_matches.contains(&after_target));
        assert!(!down.visible_matches.contains(&src));
        assert!(!down.visible_matches.contains(&sibling));

        // `+append_target` traverses upstream from `target` (`target` and `src`)
        // and dims `sibling` and `after_target`.
        let up = evaluate_filter(
            &full,
            &folded,
            &signals,
            &FilterState {
                query: "+append_target".to_string(),
                ..FilterState::default()
            },
        );
        assert_eq!(up.selector_issue, None);
        assert!(up.visible_matches.contains(&target));
        assert!(up.visible_matches.contains(&src));
        assert!(!up.visible_matches.contains(&sibling));
        assert!(!up.visible_matches.contains(&after_target));

        // When `src` lives in a collapsed Acquire stage band and `target` in an
        // open Shape band, `topological_stage_bands` keeps `append_target` in
        // `target`'s band so `acquire_tile -> target` retains `via = append_target`
        // and stays full ink under `step:append_target`, while `warnings_only`
        // does not light up the unrelated collapsed Acquire tile.
        let mut cross_stage = full.clone();
        cross_stage.seams.get_mut("make_src").unwrap().stage = Some("acquire".to_string());
        cross_stage.seams.get_mut("use_src").unwrap().stage = Some("acquire".to_string());
        let mut cross_fold_state = FoldState::default_for(&cross_stage, &input);
        let init_folded = fold_graph(&cross_stage, &input, &cross_fold_state);
        let acquire_band_id = init_folded
            .bands
            .iter()
            .find(|b| b.stage == ResolvedStage::Acquire)
            .expect("Acquire band")
            .id
            .clone();
        cross_fold_state.open_stages.remove(&acquire_band_id);
        let cross_folded = fold_graph(&cross_stage, &input, &cross_fold_state);
        assert!(
            cross_folded
                .graph
                .edges
                .iter()
                .any(|e| e.from == acquire_band_id
                    && e.to == target
                    && e.via.as_deref() == Some("append_target")),
            "collapsed Acquire -> open Shape edge must retain via=append_target: {:?}",
            cross_folded.graph.edges
        );
        let cross_step = evaluate_filter(
            &cross_stage,
            &cross_folded,
            &signals,
            &FilterState {
                query: "step:append_target".to_string(),
                ..FilterState::default()
            },
        );
        assert!(cross_step.visible_matches.contains(&target));
        assert!(!cross_step.visible_matches.contains(&acquire_band_id));
        assert!(!cross_step.is_edge_dimmed(
            &acquire_band_id,
            &target,
            &["append_target".to_string()],
            false
        ));
        let mut warn_append = BTreeSet::new();
        warn_append.insert("append_target".to_string());
        let warn_signals = FilterSignals {
            statuses: &statuses,
            quarantine_rows: &quarantine_rows,
            warning_steps: &warn_append,
            one_item_warnings: &one_item_warnings,
        };
        let cross_warn = evaluate_filter(
            &cross_stage,
            &cross_folded,
            &warn_signals,
            &FilterState {
                warnings_only: true,
                ..FilterState::default()
            },
        );
        assert!(cross_warn.visible_matches.contains(&target));
        assert!(
            !cross_warn.visible_matches.contains(&acquire_band_id),
            "warning on Shape mutation step must not light up collapsed Acquire tile"
        );

        // Multi-target nodeless mutation step under `lineage_anchor` focused on
        // `target` must NOT highlight an out-of-lineage second mutated table `target_b`.
        let mut two_target = full.clone();
        let src_b = "asset.mut_demo.src_b".to_string();
        let target_b = "asset.mut_demo.target_b".to_string();
        two_target
            .nodes
            .insert(src_b.clone(), make_table(&src_b, "src_b", "make_src_b"));
        two_target.nodes.insert(
            target_b.clone(),
            make_table(&target_b, "target_b", "make_target_b"),
        );
        two_target
            .seams
            .insert("make_src_b".to_string(), make_seam("make_src_b", 5));
        two_target
            .seams
            .insert("make_target_b".to_string(), make_seam("make_target_b", 6));
        two_target.edges.push(Edge {
            from: src_b.clone(),
            to: target_b.clone(),
            via: Some("append_target".to_string()),
            shield: false,
        });
        let two_folded = fold_graph(
            &two_target,
            &input,
            &FoldState::default_for(&two_target, &input),
        );
        let lin_scoped = evaluate_filter(
            &two_target,
            &two_folded,
            &signals,
            &FilterState {
                query: "step:append_target".to_string(),
                lineage_anchor: Some(target.clone()),
                lineage_dir: Some(LineageDirection::Both),
                ..FilterState::default()
            },
        );
        assert!(lin_scoped.visible_matches.contains(&target));
        assert!(
            !lin_scoped.visible_matches.contains(&target_b),
            "out-of-lineage second target_b must stay dimmed under lineage_anchor on target"
        );
        assert!(
            lin_scoped.is_edge_dimmed(&src_b, &target_b, &["append_target".to_string()], false),
            "edge into out-of-lineage target_b must dim"
        );
    }
}

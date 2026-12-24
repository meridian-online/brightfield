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
    /// Case-insensitive substring matched against node labels, step names, groups, tags, operator names, stage display labels, and kind badge labels.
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
}

fn bfs_directed(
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
    let query = filter.query.trim().to_ascii_lowercase();
    let has_query = !query.is_empty();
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

    let mut matched_full_nodes = BTreeSet::new();
    for (id, node) in &eval_graph.nodes {
        if let Some(ref set) = lineage_set {
            if !set.contains(id) {
                continue;
            }
        }
        if has_query && !matches_query(eval_graph, folded, id, &query) {
            continue;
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

    for (step_id, seam) in &eval_graph.seams {
        let nodeless = !steps_with_nodes.contains(step_id.as_str());
        if !nodeless && !filter.warnings_only {
            continue;
        }
        if !step_itself_matches(
            eval_graph,
            folded,
            signals,
            filter,
            &query,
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
        let target = seam
            .gate_target
            .as_ref()
            .or_else(|| folded.classification.step_to_drawer_anchor.get(step_id))
            .or_else(|| {
                eval_graph
                    .edges
                    .iter()
                    .find(|edge| edge.via.as_deref() == Some(step_id.as_str()))
                    .map(|edge| &edge.from)
            });
        if let Some(target_id) = target {
            let visible_id = folded.full_to_visible.get(target_id).unwrap_or(target_id);
            if folded.graph.nodes.contains_key(visible_id) {
                visible_matches.insert(visible_id.clone());
                *hidden_match_counts.entry(visible_id.clone()).or_insert(0) += 1;
            }
        }
    }

    FilterMatches {
        active: true,
        matched_full_nodes,
        visible_matches,
        hidden_match_counts,
        lineage_nodes: lineage_set,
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
    step_itself_matches(
        eval_graph,
        folded,
        signals,
        filter,
        &query,
        matches.lineage_nodes.as_ref(),
        step_id,
    )
}

/// Whether the step meets every active predicate by its own name, stage, kinds,
/// warnings and place in the graph, whatever its nodes match.
fn step_itself_matches(
    eval_graph: &AssetGraph,
    folded: &FoldedGraph,
    signals: &FilterSignals<'_>,
    filter: &FilterState,
    query: &str,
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
        let in_lineage = warned_items.is_some_and(|items| !items.is_disjoint(lineage))
            || if made.peek().is_some() {
                // Reading a table in the lineage does not put what the step
                // makes there.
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
                        edge.via.as_deref() == Some(step_id)
                            && (lineage.contains(&edge.from) || lineage.contains(&edge.to))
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

    if !query.is_empty()
        && !step_matches_query(eval_graph, folded, step_id, query)
        && !warned_items.is_some_and(|items| {
            items
                .iter()
                .any(|id| matches_query(eval_graph, folded, id, query))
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
}

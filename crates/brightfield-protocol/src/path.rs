//! The path through the graph that runs by one chosen node or step: what feeds
//! it, and what it feeds.
//!
//! Choosing a step in the Protocol graph fades what is not on its path. The
//! path is read off the graph as it is drawn, so a folded tile counts as one
//! node.

use std::collections::{BTreeMap, BTreeSet};

use crate::filter::bfs_directed;
use crate::graph::{AssetGraph, AssetId, AssetKind, StepId};

/// What the graph's drawing knows of paths: the one the reader chose, if any,
/// and the steps the last run left alone because a condition said no.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct GraphPath {
    chosen: Option<Chosen>,
    dormant: BTreeSet<StepId>,
}

/// Both halves hold the chosen nodes themselves.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Chosen {
    /// The chosen nodes and everything they are made from.
    up: BTreeSet<AssetId>,
    /// The chosen nodes and everything made from them.
    down: BTreeSet<AssetId>,
}

impl GraphPath {
    /// No choice made, so nothing is off the path. `dormant` names the steps
    /// whose last run was skipped by a condition.
    #[must_use]
    pub fn resting(dormant: BTreeSet<StepId>) -> Self {
        Self {
            chosen: None,
            dormant,
        }
    }

    /// The path through `node`. A node `graph` does not draw leaves no choice
    /// made (`nothing_is_left_out_until_something_is_chosen`).
    #[must_use]
    pub fn through_node(mut self, graph: &AssetGraph, node: &AssetId) -> Self {
        if graph.nodes.contains_key(node) {
            let seeds = BTreeSet::from([node.clone()]);
            self.chosen = Some(Chosen::new(graph, &seeds, &seeds));
        }
        self
    }

    /// The path through `step`: what it reads and what it makes, and on from
    /// each. What else reads the same source is left out
    /// (`a_chosen_step_leaves_out_what_else_reads_its_source`). A step folded
    /// into a drawer runs through the node the drawer hangs from, and a check
    /// through the node it guards. A step the graph draws in none of these ways
    /// chooses no path.
    #[must_use]
    pub fn through_step(mut self, graph: &AssetGraph, step: &str) -> Self {
        let mut made: BTreeSet<AssetId> = graph
            .nodes
            .values()
            .filter(|n| {
                let drawer = n.plumbing_drawer.iter().flat_map(|d| &d.steps);
                // A source node carries the name of the first step that fetches
                // it, but it is an input, not something the step makes.
                let makes = n.kind != AssetKind::Source && n.step.as_deref() == Some(step);
                makes || n.tile_steps.iter().chain(drawer).any(|s| s == step)
            })
            .map(|n| n.id.clone())
            .collect();
        let guards = graph.seams.get(step).and_then(|s| s.gate_target.as_ref());
        made.extend(guards.filter(|id| graph.nodes.contains_key(*id)).cloned());
        let mut touched = BTreeSet::new();
        for edge in &graph.edges {
            if edge.via.as_deref() == Some(step) {
                made.insert(edge.to.clone());
                touched.insert(edge.from.clone());
            }
        }
        if !made.is_empty() {
            touched.extend(made.iter().cloned());
            self.chosen = Some(Chosen::new(graph, &touched, &made));
        }
        self
    }

    /// Whether a choice was made and `node` is not on its path.
    #[must_use]
    pub fn leaves_out_node(&self, node: &AssetId) -> bool {
        self.chosen
            .as_ref()
            .is_some_and(|c| !c.up.contains(node) && !c.down.contains(node))
    }

    /// Whether a choice was made and the edge is not on its path. An edge that
    /// goes round the chosen node is left out though both its ends are on it.
    #[must_use]
    pub fn leaves_out_edge(&self, from: &AssetId, to: &AssetId) -> bool {
        self.chosen
            .as_ref()
            .is_some_and(|c| !c.up.contains(to) && !c.down.contains(from))
    }

    /// Whether every step the edge carries was skipped by a condition, so no
    /// data came this way in the last run.
    #[must_use]
    pub fn is_dormant(&self, vias: &[StepId]) -> bool {
        !vias.is_empty() && vias.iter().all(|via| self.dormant.contains(via))
    }
}

impl Chosen {
    fn new(graph: &AssetGraph, ends: &BTreeSet<AssetId>, starts: &BTreeSet<AssetId>) -> Self {
        let mut feeds: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
        let mut fed_by: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
        for edge in &graph.edges {
            feeds
                .entry(edge.from.clone())
                .or_default()
                .insert(edge.to.clone());
            fed_by
                .entry(edge.to.clone())
                .or_default()
                .insert(edge.from.clone());
        }
        Self {
            up: bfs_directed(ends, &fed_by),
            down: bfs_directed(starts, &feeds),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::build_graph;
    use crate::parse_manifest_str;

    /// Two files, each loaded; one is also filtered on its own; both are
    /// joined, and a summary reads the join and the first table directly.
    fn graph() -> AssetGraph {
        let yaml = "\
name: quakes
steps:
  - name: load_quakes
    sql: models/load_quakes.sql
  - name: load_countries
    sql: models/load_countries.sql
  - name: strong
    sql: models/strong.sql
  - name: join
    sql: models/join.sql
  - name: summary
    sql: models/summary.sql
";
        let sources = [
            (
                "load_quakes",
                "CREATE TABLE quakes AS SELECT * FROM read_csv('data/quakes.csv')",
            ),
            (
                "load_countries",
                "CREATE TABLE countries AS SELECT * FROM read_csv('data/countries.csv')",
            ),
            (
                "strong",
                "CREATE TABLE strong AS SELECT * FROM quakes WHERE mag > 6",
            ),
            (
                "join",
                "CREATE TABLE joined AS SELECT * FROM quakes JOIN countries USING (country)",
            ),
            (
                "summary",
                "CREATE TABLE summary AS SELECT * FROM joined JOIN quakes USING (id)",
            ),
        ]
        .map(|(step, sql)| (step.to_string(), Ok(sql.to_string())));
        build_graph(&parse_manifest_str(yaml).unwrap(), &sources.into())
    }

    fn table(name: &str) -> AssetId {
        format!("asset.quakes.{name}")
    }

    fn left_out(path: &GraphPath, graph: &AssetGraph) -> Vec<String> {
        graph
            .nodes
            .values()
            .filter(|n| path.leaves_out_node(&n.id))
            .map(|n| n.label.clone())
            .collect()
    }

    #[test]
    fn nothing_is_left_out_until_something_is_chosen() {
        let graph = graph();
        let path = GraphPath::default();
        assert!(left_out(&path, &graph).is_empty());
        assert!(!path.leaves_out_edge(&table("quakes"), &table("strong")));
        let unknown = path.through_node(&graph, &"asset.quakes.gone".to_string());
        assert!(left_out(&unknown, &graph).is_empty());
        let undrawn = GraphPath::default().through_step(&graph, "gone");
        assert!(left_out(&undrawn, &graph).is_empty());
    }

    #[test]
    fn a_chosen_table_keeps_what_feeds_it_and_what_it_feeds() {
        let graph = graph();
        let path = GraphPath::default().through_node(&graph, &table("joined"));
        assert_eq!(left_out(&path, &graph), ["strong"]);
        assert!(!path.leaves_out_edge(&table("quakes"), &table("joined")));
        assert!(!path.leaves_out_edge(&table("joined"), &table("summary")));
        assert!(path.leaves_out_edge(&table("quakes"), &table("strong")));
        assert!(
            path.leaves_out_edge(&table("quakes"), &table("summary")),
            "the edge round the chosen table was kept"
        );
    }

    #[test]
    fn a_chosen_step_keeps_the_path_through_what_it_makes() {
        let graph = graph();
        let by_step = GraphPath::default().through_step(&graph, "strong");
        assert_eq!(
            left_out(&by_step, &graph).len(),
            graph.nodes.len() - 3,
            "the file, the table read and the table made: {:?}",
            left_out(&by_step, &graph)
        );
        assert!(!by_step.leaves_out_edge(&table("quakes"), &table("strong")));
        assert!(by_step.leaves_out_edge(&table("quakes"), &table("joined")));
    }

    /// A source two steps fetch is one node, which carries the first one's
    /// name. Choosing either step keeps the source and fades the other's file.
    #[test]
    fn a_chosen_step_leaves_out_what_else_reads_its_source() {
        let fetch = |name: &str| {
            format!(
                "  - name: fetch_{name}\n    op: http_fetch@1\n    with:\n      \
                 url: https://example.com/quakes.csv\n      out: {name}.csv\n"
            )
        };
        let yaml = format!("name: quakes\nsteps:\n{}{}", fetch("a"), fetch("b"));
        let graph = build_graph(&parse_manifest_str(&yaml).unwrap(), &BTreeMap::new());
        let source = &graph.nodes["source.quakes.https://example.com/quakes.csv"];
        assert_eq!(source.step.as_deref(), Some("fetch_a"));
        for (step, other) in [("fetch_a", "b.csv"), ("fetch_b", "a.csv")] {
            let path = GraphPath::default().through_step(&graph, step);
            assert_eq!(left_out(&path, &graph), [other], "{step}");
            let other = format!("file.quakes.{other}");
            assert!(path.leaves_out_edge(&source.id, &other), "{step}");
        }
    }

    /// A step with no node of its own still has a path: a drawer's step runs
    /// through the node the drawer hangs from, and a check through its target.
    #[test]
    fn a_step_in_a_drawer_and_a_check_run_through_the_node_they_belong_to() {
        let mut graph = graph();
        let through = GraphPath::default().through_node(&graph, &table("joined"));
        let drawer = crate::stage::PlumbingDrawer {
            anchor: table("joined"),
            kind: crate::stage::PlumbingKind::Ingest,
            label: "1 ingest step".to_string(),
            steps: vec!["tidy".to_string()],
            hidden_nodes: Vec::new(),
            kinds: Vec::new(),
        };
        let mut check = graph.seams["join"].clone();
        check.gate_target = Some(table("joined"));
        graph.seams.insert("check".to_string(), check);
        let joined = graph.nodes.get_mut(&table("joined")).expect("joined");
        joined.plumbing_drawer = Some(drawer);
        for step in ["tidy", "check"] {
            let path = GraphPath::default().through_step(&graph, step);
            assert_eq!(path, through, "{step}");
        }
    }

    #[test]
    fn an_edge_is_dormant_when_every_step_on_it_was_skipped() {
        let path = GraphPath::resting(["a".to_string(), "b".to_string()].into());
        let vias = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(path.is_dormant(&vias(&["a"])) && path.is_dormant(&vias(&["a", "b"])));
        assert!(!path.is_dormant(&vias(&["a", "c"])), "c ran");
        assert!(!path.is_dormant(&[]), "an edge no step carries");
    }
}

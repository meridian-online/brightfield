//! Chart and dashboard files as nodes of the asset graph.
//!
//! A chart saved in a Protocol's `charts/` folder, or a dashboard in its
//! `dashboards/` folder, carries a mosaic spec of its own, so each is a node of
//! the graph rather than a way of looking at a table. This module holds the
//! plain data a reader of those folders produces and the pass that hangs it on
//! the graph. Reading the files from disk is the caller's work.

use std::collections::BTreeSet;

use crate::graph::{AssetGraph, AssetId, AssetKind, AssetNode, Edge};

/// Which folder a file came from, and so what its node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartFileKind {
    /// One plot, from `charts/`.
    Chart,
    /// A composed page, from `dashboards/`.
    Dashboard,
}

/// What the graph needs to know of one chart or dashboard file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartFile {
    /// Chart or dashboard.
    pub kind: ChartFileKind,
    /// The name the node is labelled and identified by, already slugged.
    pub name: String,
    /// The tables the file's marks read that its own `data:` does not define.
    pub reads: Vec<String>,
    /// The chart names a dashboard's `chart:` entries give; empty for a chart.
    pub names: Vec<String>,
}

/// The id of the node a saved chart named `name` has in Protocol `proto`.
#[must_use]
pub fn chart_node_id(proto: &str, name: &str) -> AssetId {
    format!("chart.{proto}.{name}")
}

/// The id of the node a saved dashboard named `name` has in Protocol `proto`.
///
/// For a dashboard named for its table this is the generated dashboard's id, so
/// the dashboard saved for the table a file opened as is the same node when the
/// Protocol is opened again.
#[must_use]
pub fn saved_dashboard_id(proto: &str, name: &str) -> AssetId {
    format!("dashboard.{proto}.{name}")
}

/// Add a node for each file, with an edge from each table it reads and, for a
/// dashboard, from each chart it names. Returns the ids added, in file order.
///
/// A table matches by its node's label, ignoring case, among the nodes whose
/// content is rows, because DuckDB names ignore case. A table no node matches
/// gives no edge and the file's node is kept. A file whose node is already in
/// the graph is not added again, while any edge it now reads that the graph
/// lacks is appended without duplicating existing edges.
pub fn add_chart_files(graph: &mut AssetGraph, proto: &str, files: &[ChartFile]) -> Vec<AssetId> {
    // Every node goes in before any edge, so a dashboard listed ahead of the
    // chart it names still hangs off it.
    let mut added: Vec<AssetId> = Vec::new();
    let mut resolved: Vec<(&ChartFile, AssetId)> = Vec::new();
    for file in files {
        let (id, kind) = match file.kind {
            ChartFileKind::Chart => (chart_node_id(proto, &file.name), AssetKind::Chart),
            ChartFileKind::Dashboard => {
                (saved_dashboard_id(proto, &file.name), AssetKind::Dashboard)
            }
        };
        if !graph.nodes.contains_key(&id) {
            graph.nodes.insert(
                id.clone(),
                AssetNode {
                    id: id.clone(),
                    kind,
                    label: file.name.clone(),
                    step: None,
                    family_count: None,
                    issue: None,
                    stage: None,
                    group: None,
                    kinds: Vec::new(),
                    plumbing_drawer: None,
                    tile_steps: Vec::new(),
                    tile_group_count: None,
                },
            );
            added.push(id.clone());
        }
        resolved.push((file, id));
    }
    for (file, id) in &resolved {
        let mut seen: BTreeSet<AssetId> = graph
            .edges
            .iter()
            .filter(|e| &e.to == id)
            .map(|e| e.from.clone())
            .collect();
        for read in &file.reads {
            let wanted = read.to_lowercase();
            let table = graph
                .nodes
                .values()
                .find(|n| n.kind.is_tabular() && n.label.to_lowercase() == wanted)
                .map(|n| n.id.clone());
            if let Some(from) = table.filter(|t| seen.insert(t.clone())) {
                push_edge(graph, from, id);
            }
        }
        for name in &file.names {
            let chart = chart_node_id(proto, name);
            if graph.nodes.contains_key(&chart) && seen.insert(chart.clone()) {
                push_edge(graph, chart, id);
            }
        }
    }
    added
}

fn push_edge(graph: &mut AssetGraph, from: AssetId, to: &AssetId) {
    graph.edges.push(Edge {
        from,
        to: to.clone(),
        via: None,
        shield: false,
    });
}

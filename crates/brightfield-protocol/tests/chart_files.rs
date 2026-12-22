//! Chart and dashboard files become nodes of the asset graph.

use std::collections::BTreeMap;

use brightfield_protocol::chart_file::{
    add_chart_files, chart_node_id, saved_dashboard_id, ChartFile, ChartFileKind,
};
use brightfield_protocol::graph::{generated_dashboard_id, AssetGraph, AssetKind, AssetNode};
use brightfield_protocol::Edge;

const P: &str = "demo";

fn table(label: &str) -> AssetNode {
    AssetNode {
        id: format!("asset.{P}.{label}"),
        kind: AssetKind::Table,
        label: label.to_string(),
        step: None,
        family_count: None,
        issue: None,
        stage: None,
        group: None,
        kinds: Vec::new(),
        plumbing_drawer: None,
        tile_steps: Vec::new(),
        tile_group_count: None,
    }
}

fn graph(labels: &[&str]) -> AssetGraph {
    let nodes: BTreeMap<_, _> = labels
        .iter()
        .map(|l| {
            let n = table(l);
            (n.id.clone(), n)
        })
        .collect();
    AssetGraph {
        protocol: P.to_string(),
        nodes,
        seams: BTreeMap::new(),
        edges: Vec::new(),
        first_producers: BTreeMap::new(),
    }
}

fn chart(name: &str, reads: &[&str]) -> ChartFile {
    ChartFile {
        kind: ChartFileKind::Chart,
        name: name.to_string(),
        reads: reads.iter().map(ToString::to_string).collect(),
        names: Vec::new(),
    }
}

fn edge_pairs(g: &AssetGraph) -> Vec<(String, String)> {
    g.edges
        .iter()
        .map(|e: &Edge| (e.from.clone(), e.to.clone()))
        .collect()
}

#[test]
fn a_chart_file_is_a_chart_node_under_each_table_it_reads() {
    let mut g = graph(&["widgets", "orders"]);
    let ids = add_chart_files(&mut g, P, &[chart("x", &["widgets", "orders"])]);
    assert_eq!(ids, vec![chart_node_id(P, "x")]);
    assert_eq!(chart_node_id(P, "x"), "chart.demo.x");
    let node = &g.nodes["chart.demo.x"];
    assert_eq!(node.kind, AssetKind::Chart);
    assert_eq!(node.label, "x");
    assert_eq!(
        edge_pairs(&g),
        vec![
            ("asset.demo.widgets".into(), "chart.demo.x".into()),
            ("asset.demo.orders".into(), "chart.demo.x".into()),
        ]
    );
    assert!(g.edges.iter().all(|e| e.via.is_none() && !e.shield));
}

#[test]
fn a_dashboard_naming_a_chart_hangs_off_the_chart() {
    let mut g = graph(&["widgets"]);
    let d = ChartFile {
        kind: ChartFileKind::Dashboard,
        name: "d".to_string(),
        reads: Vec::new(),
        names: vec!["x".to_string()],
    };
    let ids = add_chart_files(&mut g, P, &[chart("x", &["widgets"]), d]);
    assert_eq!(ids, vec!["chart.demo.x", "dashboard.demo.d"]);
    assert_eq!(g.nodes["dashboard.demo.d"].kind, AssetKind::Dashboard);
    assert_eq!(
        edge_pairs(&g),
        vec![
            ("asset.demo.widgets".into(), "chart.demo.x".into()),
            ("chart.demo.x".into(), "dashboard.demo.d".into()),
        ]
    );
}

#[test]
fn a_table_no_node_matches_gives_no_edge_and_keeps_the_node() {
    let mut g = graph(&["widgets"]);
    add_chart_files(&mut g, P, &[chart("x", &["nowhere"])]);
    assert!(g.nodes.contains_key("chart.demo.x"));
    assert!(g.edges.is_empty());
}

#[test]
fn a_table_matches_by_label_ignoring_case() {
    let mut g = graph(&["Widgets"]);
    add_chart_files(&mut g, P, &[chart("x", &["widgets"])]);
    assert_eq!(
        edge_pairs(&g),
        vec![("asset.demo.Widgets".into(), "chart.demo.x".into())]
    );
}

#[test]
fn a_dashboard_named_for_its_table_is_the_generated_dashboards_node() {
    assert_eq!(
        saved_dashboard_id(P, "widgets"),
        generated_dashboard_id(&"asset.demo.widgets".to_string())
    );
}

#[test]
fn add_chart_files_twice_adds_nothing_the_second_time() {
    let mut g = graph(&["widgets"]);
    let files = [chart("x", &["widgets"])];
    add_chart_files(&mut g, P, &files);
    let once = g.clone();
    let again = add_chart_files(&mut g, P, &files);
    assert_eq!(g, once);
    assert!(again.is_empty());
}

#[test]
fn add_chart_files_appends_new_table_edges_to_an_existing_node() {
    let mut g = graph(&["widgets", "orders"]);
    add_chart_files(&mut g, P, &[chart("x", &["widgets"])]);
    assert_eq!(
        edge_pairs(&g),
        vec![("asset.demo.widgets".into(), "chart.demo.x".into())]
    );
    let added = add_chart_files(&mut g, P, &[chart("x", &["widgets", "orders"])]);
    assert!(
        added.is_empty(),
        "existing node is not reported as newly added"
    );
    assert_eq!(
        edge_pairs(&g),
        vec![
            ("asset.demo.widgets".into(), "chart.demo.x".into()),
            ("asset.demo.orders".into(), "chart.demo.x".into()),
        ]
    );
}

//! Bound markdown report files as nodes of the asset graph.
//!
//! A Protocol may carry at most one bound Markdown report (`report.md` at its
//! root, or the path configured by `report:` in `arcform.yaml`). When present,
//! [`attach_report_node`] adds an [`AssetKind::Report`] node to the graph and
//! connects incoming edges from matching existing chart, dashboard, panel,
//! table, measure, and check nodes referenced by the report.

use std::collections::BTreeSet;
use std::path::Path;

use crate::chart_file::{chart_node_id, saved_dashboard_id};
use crate::graph::{AssetGraph, AssetId, AssetKind, AssetNode, Edge};

/// The id of the node a bound report with file stem `stem` has in Protocol `proto`.
#[must_use]
pub fn report_node_id(proto: &str, stem: &str) -> AssetId {
    format!("report.{proto}.{stem}")
}

/// Discover the Protocol's bound report in `dir` and attach its node and
/// upstream dependency edges to `graph`.
///
/// When [`arc::spec::report_path`] returns `Ok(None)` (or no valid manifest
/// loads), `graph` is left untouched. When `report_path` returns an error for a
/// folder whose manifest loads via [`arc::spec::Manifest::load`] (for example,
/// a missing or unreadable configured `report:` target), a degraded
/// [`AssetKind::Report`] node is attached with `issue` populated. When a report
/// file is read and parsed via [`arc::spec::parse_report`], the node takes the
/// frontmatter `title` falling back to the filename stem, and receives
/// deduplicated incoming edges from matching existing nodes returned by
/// [`arc::spec::report_dependencies`] (degrading with `issue` populated if
/// reading or parsing fails).
pub fn attach_report_node(graph: &mut AssetGraph, dir: &Path, proto: &str) {
    let rel = match arc::spec::report_path(dir) {
        Ok(Some(rel)) => rel,
        Ok(None) => return,
        Err(err) => {
            let Ok(manifest) = arc::spec::Manifest::load(dir) else {
                return;
            };
            let stem = manifest
                .report
                .as_deref()
                .map_or("report", |p| report_stem(Path::new(p)));
            insert_report_node(graph, proto, stem, stem.to_string(), Some(err.to_string()));
            return;
        }
    };
    let stem = report_stem(&rel);

    let full_path = dir.join(&rel);
    let parsed = match std::fs::read_to_string(&full_path) {
        Ok(markdown) => match arc::spec::parse_report(&markdown) {
            Ok(parsed) => Ok(parsed),
            Err(err) => Err(format!("report parse error ({}): {err}", rel.display())),
        },
        Err(err) => Err(format!("could not read {}: {err}", rel.display())),
    };

    let label = match &parsed {
        Ok(report) => report
            .frontmatter
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map_or_else(|| stem.to_string(), str::to_string),
        Err(_) => stem.to_string(),
    };
    let issue = parsed.as_ref().err().cloned();

    let id = insert_report_node(graph, proto, stem, label, issue);

    let Ok(report) = parsed else {
        return;
    };
    let deps = arc::spec::report_dependencies(&report);

    let mut seen: BTreeSet<AssetId> = graph
        .edges
        .iter()
        .filter(|e| e.to == id)
        .map(|e| e.from.clone())
        .collect();
    seen.insert(id.clone());

    let mut to_add = Vec::new();
    let mut enqueue = |ids: Vec<AssetId>| {
        for from in ids {
            if seen.insert(from.clone()) {
                to_add.push(from);
            }
        }
    };
    for table in &deps.tables {
        enqueue(matching_tables(graph, proto, table));
    }
    for chart_ref in &deps.charts {
        enqueue(matching_charts(graph, proto, chart_ref));
    }
    let steps: BTreeSet<&str> = deps
        .measures
        .iter()
        .map(|(step, _)| step.as_str())
        .chain(deps.checks.iter().map(String::as_str))
        .collect();
    for step in steps {
        enqueue(matching_step_nodes(graph, proto, step));
    }
    for from in to_add {
        graph.edges.push(Edge {
            from,
            to: id.clone(),
            via: None,
            shield: false,
        });
    }
}

fn report_stem(path: &Path) -> &str {
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("report")
}

fn insert_report_node(
    graph: &mut AssetGraph,
    proto: &str,
    stem: &str,
    label: String,
    issue: Option<String>,
) -> AssetId {
    let id = report_node_id(proto, stem);
    graph.nodes.entry(id.clone()).or_insert_with(|| AssetNode {
        id: id.clone(),
        kind: AssetKind::Report,
        label,
        step: None,
        family_count: None,
        issue,
        stage: None,
        group: None,
        kinds: Vec::new(),
        plumbing_drawer: None,
        tile_steps: Vec::new(),
        tile_group_count: None,
    });
    id
}

fn matching_tables(graph: &AssetGraph, proto: &str, table: &str) -> Vec<AssetId> {
    let expected_asset = format!("asset.{proto}.{table}");
    let mut out = Vec::new();
    for node in graph.nodes.values() {
        if !node.kind.is_tabular() || node.id.starts_with("cte.") {
            continue;
        }
        if node.id.eq_ignore_ascii_case(&expected_asset) || node.label.eq_ignore_ascii_case(table) {
            out.push(node.id.clone());
        }
    }
    out
}

fn matching_charts(graph: &AssetGraph, proto: &str, chart_ref: &str) -> Vec<AssetId> {
    let rel = chart_ref.strip_prefix("./").unwrap_or(chart_ref);
    let path = Path::new(rel);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(rel);
    let folder = path
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str());
    let chart_id = chart_node_id(proto, stem);
    let dash_id = saved_dashboard_id(proto, stem);
    let file_id = format!("file.{proto}.{rel}");

    let mut out = Vec::new();
    for node in graph.nodes.values() {
        if node.kind == AssetKind::Report {
            continue;
        }
        let exact_file = node.id.eq_ignore_ascii_case(&file_id)
            || (matches!(
                node.kind,
                AssetKind::File | AssetKind::Chart | AssetKind::Dashboard
            ) && node.label.eq_ignore_ascii_case(rel));
        let by_kind = match folder {
            Some("charts") => {
                node.id.eq_ignore_ascii_case(&chart_id)
                    || (node.kind == AssetKind::Chart && node.label.eq_ignore_ascii_case(stem))
            }
            Some("dashboards") | Some("panels") => {
                node.id.eq_ignore_ascii_case(&dash_id)
                    || (node.kind == AssetKind::Dashboard && node.label.eq_ignore_ascii_case(stem))
            }
            _ => {
                node.id.eq_ignore_ascii_case(&chart_id)
                    || node.id.eq_ignore_ascii_case(&dash_id)
                    || (matches!(
                        node.kind,
                        AssetKind::File | AssetKind::Chart | AssetKind::Dashboard
                    ) && node.label.eq_ignore_ascii_case(stem))
            }
        };
        if exact_file || by_kind {
            out.push(node.id.clone());
        }
    }
    out
}

fn matching_step_nodes(graph: &AssetGraph, proto: &str, step: &str) -> Vec<AssetId> {
    let measure_id = format!("measure.{proto}.{step}");
    let check_id = format!("check.{proto}.{step}");
    let mut out = Vec::new();
    for node in graph.nodes.values() {
        if node.kind == AssetKind::Report {
            continue;
        }
        if node.step.as_deref() == Some(step)
            || node.id.eq_ignore_ascii_case(&measure_id)
            || node.id.eq_ignore_ascii_case(&check_id)
        {
            out.push(node.id.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::chart_file::{
        add_chart_files, chart_node_id, saved_dashboard_id, ChartFile, ChartFileKind,
    };
    use crate::graph::{AssetGraph, AssetKind, AssetNode};

    use super::{attach_report_node, report_node_id};

    const PROTO: &str = "demo";

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let seq = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("bf-report-file-{}-{tag}-{seq}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn base_graph() -> AssetGraph {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            format!("asset.{PROTO}.orders"),
            AssetNode {
                id: format!("asset.{PROTO}.orders"),
                kind: AssetKind::Table,
                label: "orders".to_string(),
                step: Some("load_orders".to_string()),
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
        nodes.insert(
            format!("asset.{PROTO}.unused"),
            AssetNode {
                id: format!("asset.{PROTO}.unused"),
                kind: AssetKind::Table,
                label: "unused".to_string(),
                step: Some("load_unused".to_string()),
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
        nodes.insert(
            format!("file.{PROTO}.panels/old_view.yaml"),
            AssetNode {
                id: format!("file.{PROTO}.panels/old_view.yaml"),
                kind: AssetKind::File,
                label: "panels/old_view.yaml".to_string(),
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
        nodes.insert(
            format!("stmt.{PROTO}.kpis#effect"),
            AssetNode {
                id: format!("stmt.{PROTO}.kpis#effect"),
                kind: AssetKind::Opaque,
                label: "kpis".to_string(),
                step: Some("kpis".to_string()),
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
        nodes.insert(
            format!("stmt.{PROTO}.no_negative#0"),
            AssetNode {
                id: format!("stmt.{PROTO}.no_negative#0"),
                kind: AssetKind::Opaque,
                label: "no_negative".to_string(),
                step: Some("no_negative".to_string()),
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
        let mut g = AssetGraph {
            protocol: PROTO.to_string(),
            nodes,
            seams: BTreeMap::new(),
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        add_chart_files(
            &mut g,
            PROTO,
            &[
                ChartFile {
                    kind: ChartFileKind::Chart,
                    name: "rev_bar".to_string(),
                    reads: vec!["orders".to_string()],
                    names: Vec::new(),
                },
                ChartFile {
                    kind: ChartFileKind::Dashboard,
                    name: "exec".to_string(),
                    reads: Vec::new(),
                    names: vec!["rev_bar".to_string()],
                },
            ],
        );
        g
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(path, content).expect("write test file");
    }

    #[test]
    fn attach_report_node_adds_edges_from_tables_charts_measures_and_checks() {
        let tmp = TempDir::new("case");
        let dir = tmp.path();
        write_file(
            &dir.join("arcform.yaml"),
            "name: demo\nreport: reports/executive.md\nsteps: []\n",
        );
        write_file(
            &dir.join("reports/executive.md"),
            "\
---
title: Quarterly Revenue Brief
---

Total revenue: {{ measures.kpis.net_rev }} and margin {{ measures.kpis.margin_pct }}.

Top order value: {{ tables.orders[0].total }}.

<!-- guard: no_negative -->
All order totals remained positive throughout the period.
<!-- /guard -->

![Revenue](charts/rev_bar.yaml)

![Overview](dashboards/exec.yaml)

![Legacy](panels/old_view.yaml)
",
        );

        let mut g = base_graph();
        attach_report_node(&mut g, dir, PROTO);

        let report_id = report_node_id(PROTO, "executive");
        assert_eq!(report_id, "report.demo.executive");
        assert!(!AssetKind::Report.is_tabular());

        let node = g
            .nodes
            .get(&report_id)
            .expect("report node attached to graph");
        assert_eq!(node.kind, AssetKind::Report);
        assert_eq!(node.label, "Quarterly Revenue Brief");
        assert_eq!(node.step, None);
        assert_eq!(node.issue, None);

        let incoming: Vec<String> = g
            .edges
            .iter()
            .filter(|e| e.to == report_id)
            .map(|e| e.from.clone())
            .collect();
        let expected: BTreeSet<String> = [
            format!("asset.{PROTO}.orders"),
            chart_node_id(PROTO, "rev_bar"),
            saved_dashboard_id(PROTO, "exec"),
            format!("file.{PROTO}.panels/old_view.yaml"),
            format!("stmt.{PROTO}.kpis#effect"),
            format!("stmt.{PROTO}.no_negative#0"),
        ]
        .into_iter()
        .collect();
        let actual: BTreeSet<String> = incoming.iter().cloned().collect();
        assert_eq!(actual, expected, "upstream edges into report node");
        assert_eq!(
            incoming.len(),
            expected.len(),
            "repeated measure refs must not produce duplicate edges"
        );
        assert!(
            !incoming.contains(&format!("asset.{PROTO}.unused")),
            "unreferenced table must not connect to report"
        );

        // Idempotent second call leaves graph identical.
        let before = g.clone();
        attach_report_node(&mut g, dir, PROTO);
        assert_eq!(g, before);
    }

    #[test]
    fn protocol_without_report_adds_no_report_node() {
        let tmp = TempDir::new("case");
        let dir = tmp.path();
        write_file(&dir.join("arcform.yaml"), "name: demo\nsteps: []\n");

        let mut g = base_graph();
        let before = g.clone();
        attach_report_node(&mut g, dir, PROTO);
        assert_eq!(g, before);
        assert!(g.nodes.values().all(|n| n.kind != AssetKind::Report));
    }

    #[test]
    fn attach_report_node_falls_back_to_stem_and_degrades_on_parse_error() {
        // Without frontmatter title, label falls back to filename stem.
        let tmp = TempDir::new("case");
        let dir = tmp.path();
        write_file(&dir.join("arcform.yaml"), "name: demo\nsteps: []\n");
        write_file(&dir.join("report.md"), "Plain prose with no title.\n");

        let mut g = base_graph();
        attach_report_node(&mut g, dir, PROTO);
        let id = report_node_id(PROTO, "report");
        let node = &g.nodes[&id];
        assert_eq!(node.label, "report");
        assert_eq!(node.issue, None);

        // With invalid report syntax, still attaches Report node with stem label and issue badge.
        let bad_tmp = TempDir::new("broken");
        let bad_dir = bad_tmp.path();
        write_file(
            &bad_dir.join("arcform.yaml"),
            "name: demo\nreport: reports/broken.md\nsteps: []\n",
        );
        write_file(
            &bad_dir.join("reports/broken.md"),
            "<!-- guard: unclosed_check -->\nMissing closing tag.\n",
        );

        let mut bad_g = base_graph();
        attach_report_node(&mut bad_g, bad_dir, PROTO);
        let broken_id = report_node_id(PROTO, "broken");
        let broken = bad_g
            .nodes
            .get(&broken_id)
            .expect("broken report still attaches degraded node");
        assert_eq!(broken.kind, AssetKind::Report);
        assert_eq!(broken.label, "broken");
        assert!(
            broken.issue.is_some(),
            "parse error must populate node.issue for badge rendering"
        );
    }

    #[test]
    fn explicit_missing_report_attaches_degraded_report_node() {
        let tmp = TempDir::new("missing");
        let dir = tmp.path();
        write_file(
            &dir.join("arcform.yaml"),
            "name: demo\nreport: reports/missing.md\nsteps: []\n",
        );

        let mut g = base_graph();
        attach_report_node(&mut g, dir, PROTO);
        let missing_id = report_node_id(PROTO, "missing");
        let node = g
            .nodes
            .get(&missing_id)
            .expect("explicit missing report still attaches degraded node");
        assert_eq!(node.kind, AssetKind::Report);
        assert_eq!(node.label, "missing");
        assert!(
            node.issue.is_some(),
            "missing configured report must populate node.issue"
        );

        let before = g.clone();
        attach_report_node(&mut g, dir, PROTO);
        assert_eq!(g, before);
    }

    #[test]
    fn cte_node_with_table_name_is_not_linked_to_report() {
        let tmp = TempDir::new("cte");
        let dir = tmp.path();
        write_file(&dir.join("arcform.yaml"), "name: demo\nsteps: []\n");
        write_file(
            &dir.join("report.md"),
            "Top order value: {{ tables.orders[0].total }}.\n",
        );

        let mut g = base_graph();
        let cte_id = crate::cte::cte_id(PROTO, "summary", "orders");
        g.nodes.insert(
            cte_id.clone(),
            AssetNode {
                id: cte_id.clone(),
                kind: AssetKind::Internal,
                label: "orders".to_string(),
                step: Some("summary".to_string()),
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

        attach_report_node(&mut g, dir, PROTO);
        let report_id = report_node_id(PROTO, "report");
        let incoming: BTreeSet<String> = g
            .edges
            .iter()
            .filter(|e| e.to == report_id)
            .map(|e| e.from.clone())
            .collect();
        assert_eq!(
            incoming,
            BTreeSet::from([format!("asset.{PROTO}.orders")]),
            "CTE node sharing table name must not link to report"
        );
        assert!(!incoming.contains(&cte_id));
    }

    #[test]
    fn unrelated_nodes_sharing_step_label_are_not_linked_by_measure_or_check() {
        let tmp = TempDir::new("labels");
        let dir = tmp.path();
        write_file(&dir.join("arcform.yaml"), "name: demo\nsteps: []\n");
        write_file(
            &dir.join("report.md"),
            "\
KPI total: {{ measures.kpis.net_rev }}.

<!-- guard: no_negative -->
All values are positive.
<!-- /guard -->
",
        );

        let mut g = base_graph();
        let chart_collision = chart_node_id(PROTO, "kpis");
        g.nodes.insert(
            chart_collision.clone(),
            AssetNode {
                id: chart_collision.clone(),
                kind: AssetKind::Chart,
                label: "kpis".to_string(),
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
        let file_collision = format!("file.{PROTO}.kpis");
        g.nodes.insert(
            file_collision.clone(),
            AssetNode {
                id: file_collision,
                kind: AssetKind::File,
                label: "kpis".to_string(),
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
        let table_collision = format!("asset.{PROTO}.no_negative");
        g.nodes.insert(
            table_collision,
            AssetNode {
                id: format!("asset.{PROTO}.no_negative"),
                kind: AssetKind::Table,
                label: "no_negative".to_string(),
                step: Some("unrelated_step".to_string()),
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

        attach_report_node(&mut g, dir, PROTO);
        let report_id = report_node_id(PROTO, "report");
        let incoming: BTreeSet<String> = g
            .edges
            .iter()
            .filter(|e| e.to == report_id)
            .map(|e| e.from.clone())
            .collect();
        let expected: BTreeSet<String> = [
            format!("stmt.{PROTO}.kpis#effect"),
            format!("stmt.{PROTO}.no_negative#0"),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            incoming, expected,
            "measure/check edges must not link unrelated nodes with matching labels"
        );
    }

    #[test]
    fn missing_panel_ref_does_not_link_same_named_chart() {
        let tmp = TempDir::new("panel");
        let dir = tmp.path();
        write_file(&dir.join("arcform.yaml"), "name: demo\nsteps: []\n");
        write_file(&dir.join("report.md"), "![Legacy](panels/rev_bar.yaml)\n");

        let mut g = base_graph();
        attach_report_node(&mut g, dir, PROTO);
        let report_id = report_node_id(PROTO, "report");
        let incoming: Vec<String> = g
            .edges
            .iter()
            .filter(|e| e.to == report_id)
            .map(|e| e.from.clone())
            .collect();
        assert!(
            incoming.is_empty(),
            "missing panels/rev_bar.yaml must not link charts/rev_bar.yaml, got {incoming:?}"
        );
    }
}

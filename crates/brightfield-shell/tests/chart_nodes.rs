//! A chart or dashboard saved in a Protocol's folder comes back, when the
//! Protocol is opened again, as a node of its graph under the tables it reads.

#[path = "support/agent_protocol.rs"]
mod agent_protocol;

use std::path::{Path, PathBuf};

use agent_protocol::ran_fixture;
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};

fn folder(stem: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bf-chart-nodes-{}-{stem}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    std::fs::write(dir.join("prices.csv"), "price,beds\n10,1\n20,2\n30,3\n").expect("the table");
    dir
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
    std::fs::write(path, text).expect("the file writes");
}

fn plot_over(table: &str) -> String {
    format!("plot:\n  - mark: rectY\n    data: {{ from: {table} }}\n    x: price\n")
}

fn dashboard_naming(charts: &[&str]) -> String {
    let entries: String = charts.iter().map(|c| format!("  - chart: {c}\n")).collect();
    format!("vconcat:\n{entries}")
}

fn open(dir: &Path) -> MeridianApp {
    let path = dir.join("prices.csv");
    let boot = Boot::data_file(&path.to_string_lossy()).expect("the file opens");
    MeridianApp::headless(boot, Mode::Light)
}

#[test]
fn a_saved_chart_comes_back_on_reopen_as_a_spine_row_under_its_table() {
    let dir = folder("reopen");
    write(&dir, "charts/price_hist.yaml", &plot_over("prices"));
    let app = open(&dir);
    let rows = app.protocol_model().spine();
    let at = rows
        .iter()
        .position(|r| r.label == "price_hist")
        .unwrap_or_else(|| {
            panic!(
                "no price_hist row: {:?}",
                rows.iter().map(|r| &r.label).collect::<Vec<_>>()
            )
        });
    assert_eq!(rows[at].kind, "chart");
    assert_eq!(rows[at].depth, 0);
    let table = rows
        .iter()
        .position(|r| r.label == "prices" && r.kind == "table")
        .expect("the table's row");
    assert!(table < at, "the chart follows the table's rows");
}

#[test]
fn charts_reading_lists_charts_then_the_dashboards_that_arrange_them() {
    let dir = folder("order");
    write(&dir, "charts/a.yaml", &plot_over("prices"));
    write(&dir, "dashboards/d.yaml", &dashboard_naming(&["a"]));
    write(&dir, "dashboards/e.yaml", &plot_over("prices"));
    let app = open(&dir);
    let model = app.protocol_model();
    let table = model.table().expect("a held table").clone();
    let proto = model.protocol.clone();
    assert_eq!(
        model.charts_reading(&table),
        [
            // The dashboard Brightfield generates for the table comes first.
            format!("dashboard.{proto}.{}", "prices"),
            format!("chart.{proto}.a"),
            format!("dashboard.{proto}.e"),
            format!("dashboard.{proto}.d"),
        ]
    );
    assert_eq!(
        model.tables_read_by(&format!("dashboard.{proto}.d")),
        [&table]
    );
    assert_eq!(
        model.table_read_by(&format!("chart.{proto}.a")),
        Some(&table)
    );
}

#[test]
fn the_dashboard_saved_under_the_tables_name_is_not_read_twice() {
    let dir = folder("twice");
    write(&dir, "dashboards/prices.yaml", &plot_over("prices"));
    let app = open(&dir);
    let model = app.protocol_model();
    let table = model.table().expect("a held table").clone();
    assert_eq!(model.charts_reading(&table).len(), 1);
    let dashboards = model
        .spine()
        .iter()
        .filter(|r| r.kind == "dashboard")
        .count();
    assert_eq!(dashboards, 1);
}

#[test]
fn an_agent_panel_protocol_still_opens_as_tiles() {
    let ran = ran_fixture("co2-per-capita");
    let manifest = ran.dir.join("arcform.yaml");
    let boot = Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None).expect("it opens");
    assert_eq!(boot.panels.as_ref().expect("tiles").tiles.len(), 2);
    assert!(!boot.has_chart());
    let app = MeridianApp::headless(boot, Mode::Light);
    assert!(app
        .protocol_model()
        .spine()
        .iter()
        .all(|r| r.kind != "chart" && r.kind != "dashboard"));
}

#[test]
fn chart_is_not_offered_on_a_saved_chart_the_window_cannot_load() {
    use brightfield_shell::node_activity::FocusedNode;
    let dir = folder("notoffered");
    write(&dir, "charts/price_hist.yaml", &plot_over("prices"));
    let mut app = open(&dir);
    let before = app.canvas_holds().clone();
    let table = app.protocol_model().table().expect("a held table").clone();
    let saved = format!("chart.{}.price_hist", app.protocol_model().protocol);
    let focus = FocusedNode::Chart {
        node: saved,
        table: table.clone(),
    };
    assert_eq!(app.chart_for(&focus), None);
    // The generated dashboard the window holds is still offered.
    let held = app
        .protocol_model()
        .dashboard()
        .expect("a dashboard")
        .clone();
    assert!(app
        .chart_for(&FocusedNode::Chart { node: held, table })
        .is_some());
    let ctx = egui::Context::default();
    for _ in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    }
    assert_eq!(app.canvas_holds(), &before);
}

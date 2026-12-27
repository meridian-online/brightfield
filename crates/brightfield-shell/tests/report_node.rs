//! Bound Markdown report files appear as a Report node in the Protocol's asset
//! graph and as a row in the navigator spine.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use brightfield_protocol::graph::AssetKind;
use brightfield_protocol::layout::Flow;
use brightfield_protocol::report_file::report_node_id;
use brightfield_render::asset_scene::render_asset_graph_with_status;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{
    load_protocol_offline, load_protocol_through_arc, SpineMarker, SpineRole,
};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

fn isolate(name: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    static LOCK: Mutex<()> = Mutex::new(());
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    let held = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let base = ROOT.get_or_init(|| {
        let p = std::env::temp_dir().join(format!("bf-report-node-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("scratch root");
        p
    });
    let dir = base.join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config")).expect("config dir");
    std::fs::create_dir_all(dir.join("protocols")).expect("protocols dir");
    std::env::set_var(startup::CONFIG_DIR_VAR, dir.join("config"));
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, dir.join("protocols"));
    (held, dir)
}

fn write(dir: &Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent directory");
    }
    std::fs::write(path, content).expect("write fixture file");
}

fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
        egui::Shape::Vec(shapes) => {
            for child in shapes {
                collect_text(child, out);
            }
        }
        _ => {}
    }
}

fn open_window(dir: &Path) -> (MeridianApp, egui::Context) {
    let manifest = dir.join("arcform.yaml");
    let boot = Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("{} failed to open: {e}", dir.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
    for _ in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    }
    (app, ctx)
}

fn click_and_settle(app: &mut MeridianApp, ctx: &egui::Context, pos: egui::Pos2) -> Vec<String> {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut texts = Vec::new();
    for events in [
        vec![egui::Event::PointerMoved(pos)],
        vec![button(true), button(false)],
        Vec::new(),
        Vec::new(),
    ] {
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        texts.clear();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
    }
    texts
}

#[test]
fn protocol_without_report_adds_no_report_node() {
    let (_held, root) = isolate("without-report");
    let dir = &root.join("proto");
    std::fs::create_dir_all(dir).expect("proto dir");
    write(
        dir,
        "arcform.yaml",
        "\
name: plain_proto
engine: duckdb
steps:
  - name: build_orders
    sql: models/orders.sql
",
    );
    write(
        dir,
        "models/orders.sql",
        "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id, 42 AS total;\n",
    );

    let inputs = load_protocol_through_arc(dir, None).expect("protocol loads");
    assert!(
        inputs
            .graph_full
            .nodes
            .values()
            .all(|n| n.kind != AssetKind::Report),
        "graph must not contain a Report node when no report exists"
    );

    let (app, _ctx) = open_window(dir);
    assert!(
        app.protocol_model()
            .spine()
            .iter()
            .all(|r| r.kind != "report"),
        "spine must not list a report row when no report exists"
    );
}

#[test]
fn protocol_with_custom_report_path_shows_report_row_in_spine() {
    let (_held, root) = isolate("custom-report");
    let dir = &root.join("proto");
    std::fs::create_dir_all(dir).expect("proto dir");
    write(
        dir,
        "arcform.yaml",
        "\
name: custom_report_proto
engine: duckdb
report: reports/brief.md
steps:
  - name: build_orders
    sql: models/orders.sql
  - name: kpis
    measure: measures/kpis.sql
  - name: positive_totals
    check: checks/positive_totals.sql
    severity: warn
    risk: Negative totals found in orders
",
    );
    write(
        dir,
        "models/orders.sql",
        "CREATE OR REPLACE TABLE orders AS SELECT 'North' AS region, 100.0 AS total;\n",
    );
    write(
        dir,
        "measures/kpis.sql",
        "SELECT sum(total)::DOUBLE AS sum_total FROM orders;\n",
    );
    write(
        dir,
        "checks/positive_totals.sql",
        "SELECT region, total FROM orders WHERE total < 0;\n",
    );
    write(
        dir,
        "charts/orders_bar.yaml",
        "\
plot:
  - mark: barY
    data: { from: orders }
    x: region
    y: total
",
    );
    write(
        dir,
        "reports/brief.md",
        "\
---
title: Weekly Executive Brief
---

Total across regions: {{ measures.kpis.sum_total }}.

First row region: {{ tables.orders[0].region }}.

<!-- guard: positive_totals -->
All regions stayed positive this week.
<!-- /guard -->

![Orders chart](charts/orders_bar.yaml)
",
    );

    let (mut app, ctx) = {
        let (app, ctx) = open_window(dir);
        // Check offline loader too so both open/refresh paths stay in sync.
        let offline = load_protocol_offline(&dir.join("arcform.yaml").to_string_lossy())
            .expect("offline protocol loads");
        let report_id = report_node_id("custom_report_proto", "brief");
        assert!(
            offline.graph_full.nodes.contains_key(&report_id),
            "offline loader also attaches Report node"
        );
        (app, ctx)
    };
    let report_id = {
        let model = app.protocol_model();
        let report_id = report_node_id(&model.protocol, "brief");
        assert_eq!(report_id, "report.custom_report_proto.brief");

        // Verify graph node + incoming edges from table and chart.
        let graph = model.displayed_graph();
        let report_node = graph
            .nodes
            .get(&report_id)
            .expect("Report node present in graph");
        assert_eq!(report_node.kind, AssetKind::Report);
        assert_eq!(report_node.label, "Weekly Executive Brief");
        assert_eq!(report_node.issue, None);
        assert!(
            graph
                .edges
                .iter()
                .any(|e| e.from == "asset.custom_report_proto.orders" && e.to == report_id),
            "table edge feeds Report node"
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|e| e.from == "chart.custom_report_proto.orders_bar" && e.to == report_id),
            "chart edge feeds Report node"
        );

        // Verify graph layout and vello scene render cleanly with the Report node.
        let layout = model.layout();
        assert!(
            layout.positions.contains_key(&report_id),
            "Report node is positioned in graph layout"
        );
        let mut scene = vello::Scene::new();
        render_asset_graph_with_status(&mut scene, layout, graph, model.statuses(), None, false);
        assert!(
            !scene.encoding().resources.glyph_runs.is_empty(),
            "graph scene draws node labels"
        );

        // Verify spine model row & drawn spine row.
        let spine = model.spine();
        let row = spine
            .iter()
            .find(|r| r.id.as_deref() == Some(report_id.as_str()))
            .unwrap_or_else(|| panic!("no Report row in spine: {spine:?}"));
        assert_eq!(row.role, SpineRole::Asset);
        assert_eq!(row.label, "Weekly Executive Brief");
        assert_eq!(row.kind, "report");
        assert_eq!(row.marker, SpineMarker::Filled);
        assert!(row.marks.is_empty());
        report_id
    };

    let center = {
        let drawn_rows = app.spine_rows();
        let drawn = drawn_rows
            .iter()
            .find(|r| r.label == "Weekly Executive Brief")
            .unwrap_or_else(|| panic!("no Report row drawn in spine: {drawn_rows:?}"));
        assert_eq!(drawn.role, SpineRole::Asset);
        assert_eq!(drawn.kind, "report");
        assert_eq!(drawn.flag, None);
        drawn.rect.center()
    };

    // Clicking the Report row in the spine selects it and shows the Inspector summary.
    let texts = click_and_settle(&mut app, &ctx, center);
    assert_eq!(app.protocol_model().selected(), Some(&report_id));
    // A report on the canvas has no columns to list: the rail shows its
    // Inspector tab, which draws the summary read below.
    assert!(
        matches!(
            app.canvas_holds(),
            brightfield_shell::window::CanvasHolds::Report { .. }
        ),
        "{:?}",
        app.canvas_holds()
    );
    assert_eq!(
        app.right_rail_tab(),
        brightfield_shell::window::RightRailTab::Inspector
    );
    let facts = app.protocol_model().inspector(None);
    assert!(facts.present);
    assert_eq!(facts.address, report_id);
    assert_eq!(facts.label, "Weekly Executive Brief");
    assert_eq!(facts.kind, AssetKind::Report);
    assert_eq!(facts.issue, None);
    assert!(
        texts.iter().any(|t| t.contains("report ·")),
        "inspector gloss mentions report kind: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "bound report file"),
        "inspector Produced by shows bound report file: {texts:?}"
    );
}

#[test]
fn protocol_with_broken_report_still_opens_with_badged_report_node() {
    let (_held, root) = isolate("broken-report");
    let dir = &root.join("proto");
    std::fs::create_dir_all(dir).expect("proto dir");
    write(
        dir,
        "arcform.yaml",
        "\
name: broken_report_proto
engine: duckdb
steps:
  - name: build_orders
    sql: models/orders.sql
",
    );
    write(
        dir,
        "models/orders.sql",
        "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;\n",
    );
    write(
        dir,
        "report.md",
        "<!-- guard: missing_close -->\nBroken guard tag.\n",
    );

    let inputs = load_protocol_through_arc(dir, None).expect("protocol still opens");
    assert!(
        !inputs.degrade_report().is_empty(),
        "broken report surfaces through degrade_report"
    );

    let (mut app, ctx) = open_window(dir);
    let report_id = {
        let model = app.protocol_model();
        let report_id = report_node_id(&model.protocol, "report");
        let node = &model.displayed_graph().nodes[&report_id];
        assert_eq!(node.kind, AssetKind::Report);
        assert_eq!(node.label, "report");
        assert!(node.issue.is_some());

        let spine = model.spine();
        let row = spine
            .iter()
            .find(|r| r.id.as_deref() == Some(report_id.as_str()))
            .expect("broken Report row present in spine");
        assert_eq!(row.kind, "report");
        assert_eq!(row.marker, SpineMarker::Hollow);
        assert!(!row.marks.is_empty());
        report_id
    };

    let center = {
        let drawn_rows = app.spine_rows();
        let drawn = drawn_rows
            .iter()
            .find(|r| r.label == "report")
            .expect("broken Report row rendered");
        assert!(drawn.flag.is_some(), "broken Report row draws warning flag");
        drawn.rect.center()
    };

    let texts = if app.rail_is_collapsed(INSPECTOR_RAIL) {
        let toggle = app
            .rail_collapse_rect(INSPECTOR_RAIL)
            .expect("inspector rail toggle");
        let _ = click_and_settle(&mut app, &ctx, toggle.center());
        click_and_settle(&mut app, &ctx, center)
    } else {
        click_and_settle(&mut app, &ctx, center)
    };
    assert_eq!(app.protocol_model().selected(), Some(&report_id));
    let facts = app.protocol_model().inspector(None);
    assert!(facts.issue.is_some());
    assert!(
        texts.iter().any(|t| t == "ISSUE"),
        "inspector surfaces parse error issue on degraded Report: {texts:?}"
    );
}

#[test]
fn report_needs_run_panel_stays_quiet_when_screen_has_filled_save_or_run() {
    use brightfield_shell::window::Filled;

    let (_held, root) = isolate("report-filled-rule");
    let dir = &root.join("proto");
    std::fs::create_dir_all(dir).expect("proto dir");
    write(
        dir,
        "arcform.yaml",
        "\
name: report_filled_proto
engine: duckdb
steps:
  - name: build_orders
    sql: models/orders.sql
",
    );
    write(
        dir,
        "models/orders.sql",
        "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;\n",
    );
    write(
        dir,
        "report.md",
        "---\ntitle: Orders Brief\n---\n\nOrder count: {{ tables.orders.id }}.\n",
    );

    let manifest = dir.join("arcform.yaml");
    let boot = Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("{} failed to open: {e}", dir.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light)
        .running_with(Some(crate::support::harness::runner()));
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
    let draw_once = |app: &mut MeridianApp| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| app.draw(ui),
        )
    };
    for _ in 0..3 {
        let _ = draw_once(&mut app);
    }

    // Select the Report row in the spine so the needs-run status panel opens.
    let center = app
        .spine_rows()
        .iter()
        .find(|r| r.label == "Orders Brief")
        .expect("Report row rendered")
        .rect
        .center();
    let _ = click_and_settle(&mut app, &ctx, center);
    for _ in 0..100 {
        let out = draw_once(&mut app);
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        if texts.iter().any(|t| t == "Run Protocol") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let key = brightfield_keys::keys_label("cmd-enter", brightfield_keys::KeyPlatform::host());
    let solid = [false, true].map(|dark| {
        brightfield_workbench::chrome::colour(
            meridian_design::semantic::semantic(dark)
                .role(meridian_design::Role::Accent)
                .background
                .base,
        )
    });
    let inspect_report_run = |out: &egui::FullOutput, app: &MeridianApp| {
        let run_rect = app
            .named_controls()
            .iter()
            .find(|c| c.name == "Run Protocol")
            .expect("Run Protocol control drawn")
            .rect;
        let mut in_btn = Vec::new();
        let mut is_solid = false;
        fn walk(
            shape: &egui::Shape,
            run_rect: egui::Rect,
            solid: &[egui::Color32; 2],
            in_btn: &mut Vec<String>,
            is_solid: &mut bool,
        ) {
            match shape {
                egui::Shape::Text(text) => {
                    let bounds = text.galley.rect.translate(text.pos.to_vec2());
                    if run_rect.expand(1.0).contains_rect(bounds) {
                        in_btn.push(text.galley.text().to_owned());
                    }
                }
                egui::Shape::Rect(rect)
                    if solid.contains(&rect.fill) && rect.rect.contains(run_rect.center()) =>
                {
                    *is_solid = true;
                }
                egui::Shape::Vec(shapes) => {
                    for child in shapes {
                        walk(child, run_rect, solid, in_btn, is_solid);
                    }
                }
                _ => {}
            }
        }
        for clipped in &out.shapes {
            walk(&clipped.shape, run_rect, &solid, &mut in_btn, &mut is_solid);
        }
        (is_solid, in_btn)
    };

    // 1. Unrun saved Protocol: the title band fills Run, so the report panel's Run Protocol
    //    must be quiet (not solid) and draw no resting keycap.
    assert_eq!(app.filled_button(), Filled::Run);
    let out = draw_once(&mut app);
    let (is_solid, in_btn) = inspect_report_run(&out, &app);
    assert!(
        !is_solid,
        "Run Protocol must not draw solid while the title band fills Run"
    );
    assert!(
        !in_btn.contains(&key),
        "Run Protocol must not draw key {key:?} at rest while the title band fills Run: {in_btn:?}"
    );

    // 2. With unsaved work (Filled::Save), the filled-button rule keeps Run quiet, so the report
    //    panel's Run Protocol must also stay quiet and without a resting keycap.
    app.chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("1 = 1".to_string()),
            order: None,
        });
    let out = draw_once(&mut app);
    assert_eq!(
        app.filled_button(),
        Filled::Save,
        "unsaved work must take precedence over Run: {:?}",
        app.filled_screen()
    );
    let (is_solid, in_btn) = inspect_report_run(&out, &app);
    assert!(
        !is_solid,
        "Run Protocol must not draw solid while unsaved work keeps Run quiet (Filled::Save)"
    );
    assert!(
        !in_btn.contains(&key),
        "Run Protocol must not draw key {key:?} at rest while Filled::Save applies: {in_btn:?}"
    );
}

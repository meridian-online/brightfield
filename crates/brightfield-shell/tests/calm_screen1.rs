//! Calm Screen 1 defaults: single-file drops open onto the compact Data Grid
//! beside a thin Protocol spine, collapsed ribbon and console, and open right
//! rail, while authored Protocols keep their dashboard with calm chrome.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use crate::support::agent_protocol;
use crate::support::harness::runner;
use crate::support::scenes;

/// Serialise tests in this file that run `PALMER_PENGUINS` against the shared
/// test-process DuckDB store so parallel `cargo test` threads do not collide
/// on `palmer_penguins.duckdb`.
fn palmer_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}
use brightfield_protocol::layout::Flow;
use brightfield_shell::column_header::GridDensity;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::NodeView;
use brightfield_shell::spine::SpineWidth;
use brightfield_shell::starts;
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp};
use brightfield_workbench::arrangement::{
    self, INSPECTOR_RAIL, LEDGER_RAIL, NAVIGATOR_RAIL, RIBBON_BAND,
};

fn data_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn render_at(app: &mut MeridianApp, size: egui::Vec2) -> egui::Context {
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    ctx
}

#[test]
fn single_file_drop_opens_calm_two_surface_screen1_at_1440x900() {
    let csv = data_path("california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", csv.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let _ctx = render_at(&mut app, egui::vec2(1440.0, 900.0));

    assert!(
        app.ribbon().collapsed,
        "single-file Screen 1 should start with the ribbon collapsed"
    );
    assert_eq!(
        app.region_rect(RIBBON_BAND),
        None,
        "a collapsed ribbon must draw no ribbon band"
    );
    assert_eq!(
        app.spine_width(),
        SpineWidth::Thin,
        "single-file Screen 1 should start with a thin Protocol spine"
    );
    assert!(
        app.rail_is_collapsed(NAVIGATOR_RAIL),
        "thin spine should report NAVIGATOR_RAIL collapsed"
    );
    assert!(
        app.rail_is_collapsed(LEDGER_RAIL),
        "single-file Screen 1 should start with LEDGER_RAIL collapsed"
    );
    assert!(
        !app.rail_is_collapsed(INSPECTOR_RAIL),
        "single-file Screen 1 should start with the right rail open"
    );
    let inspector = app
        .region_rect(INSPECTOR_RAIL)
        .expect("the open right rail should draw");
    assert!(
        (inspector.width() - 357.0).abs() < 1.0,
        "right rail drew at {}pt instead of ~357pt (declared {})",
        inspector.width(),
        arrangement::INSPECTOR_RAIL_WIDTH
    );
    assert!(
        matches!(
            app.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ),
        "single-file drop should open on NodeView::Grid, got {:?}",
        app.canvas_holds()
    );
    assert_eq!(
        app.chart_doc().grid_density,
        Some(GridDensity::Compact),
        "single-file Grid should use GridDensity::Compact headers"
    );
    let grid = app
        .chart_doc()
        .grid_drawn()
        .expect("single-file Screen 1 should draw the data grid");
    assert!(
        grid.on_screen() >= 4,
        "single-file Screen 1 at 1440x900 should fit at least 4 whole grid columns, drew {} of {}",
        grid.on_screen(),
        grid.columns
    );
    assert!(
        !app.chart_doc().is_empty(),
        "the generated auto-chart should remain available in ChartDoc for Chart and Split"
    );
}

#[test]
fn single_file_drop_keeps_auto_chart_available_for_split() {
    let csv = data_path("california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", csv.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let size = egui::vec2(1440.0, 900.0);
    let ctx = render_at(&mut app, size);

    assert!(matches!(
        app.canvas_holds(),
        CanvasHolds::View {
            view: NodeView::Grid,
            ..
        }
    ));

    let split_event = egui::Event::Key {
        key: egui::Key::Backslash,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
    };
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            events: vec![split_event],
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    for _ in 0..2 {
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
    }

    assert!(
        matches!(app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "Cmd+\\ from single-file Grid should open Split with the auto-chart, got {:?}",
        app.canvas_holds()
    );
    assert!(
        app.split_partner().is_some(),
        "Cmd+\\ from single-file Grid should keep the grid beside the auto-chart"
    );
}

#[test]
fn authored_protocol_opens_dashboard_with_calm_chrome() {
    let _serial = palmer_lock();
    scenes::scratch();

    let boot = Boot::start_running(starts::PALMER_PENGUINS, Flow::Vertical, Some(&runner()))
        .expect("boot Palmer Penguins getting-started Protocol");
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let _ctx = render_at(&mut app, egui::vec2(1440.0, 900.0));

    assert_eq!(
        app.panel_tiles().and_then(|tiles| tiles.selected()),
        Some(0),
        "getting-started Protocol should open onto its authored dashboard panel"
    );
    assert!(
        !app.chart_doc().is_empty(),
        "authored dashboard panel should be composed on the canvas"
    );
    assert!(
        app.ribbon().collapsed,
        "authored Protocol should inherit collapsed ribbon default"
    );
    assert_eq!(
        app.region_rect(RIBBON_BAND),
        None,
        "collapsed ribbon should draw no ribbon band"
    );
    assert!(
        app.rail_is_collapsed(LEDGER_RAIL),
        "authored Protocol should start with LEDGER_RAIL collapsed"
    );
    assert!(
        app.rail_is_collapsed(INSPECTOR_RAIL),
        "authored Protocol dashboard should start with the right rail collapsed"
    );
    assert_eq!(
        app.spine_width(),
        SpineWidth::List,
        "multi-step authored Protocol should open with SpineWidth::List"
    );
    assert!(
        !app.rail_is_collapsed(NAVIGATOR_RAIL),
        "SpineWidth::List should keep NAVIGATOR_RAIL open"
    );
    assert!(
        !app.split_is_open(),
        "bundled gallery start should open full-width with split_open = false"
    );
    assert!(
        app.canvas_panes().pane("map").is_some() && app.canvas_panes().pane("grid").is_none(),
        "bundled gallery start should draw only the full-width dashboard pane on open"
    );
}

#[test]
fn own_files_single_source_drop_opens_calm_screen1() {
    let mut win = scenes::data_file();
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    assert!(win.app.ribbon().collapsed);
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);
    assert!(win.app.rail_is_collapsed(NAVIGATOR_RAIL));
    assert!(win.app.rail_is_collapsed(LEDGER_RAIL));
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::View {
            view: NodeView::Grid,
            ..
        }
    ));
    assert_eq!(win.app.chart_doc().grid_density, Some(GridDensity::Compact));
}

#[test]
fn collapsing_right_rail_on_grid_restores_full_column_header_band() {
    let csv = data_path("california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", csv.display()));
    let mut win = scenes::Window::open(boot);
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.chart_doc().grid_density, Some(GridDensity::Compact));

    win.app.open_queue().ask_verb("toggle-inspector-rail");
    win.settle();
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.chart_doc().grid_density, Some(GridDensity::Full));

    win.app.open_queue().ask_verb("toggle-inspector-rail");
    win.settle();
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.chart_doc().grid_density, Some(GridDensity::Compact));
}

#[test]
fn reloading_raw_csv_preserves_widened_spine_and_collapsed_right_rail() {
    // Own-files Protocol path (`reload_one_table` -> `adopt_one_source_reloading`).
    let mut win = scenes::data_file();
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));

    win.app.open_queue().ask_verb("cycle-spine-width");
    win.app.open_queue().ask_verb("toggle-inspector-rail");
    win.settle();
    assert_eq!(win.app.spine_width(), SpineWidth::List);
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));

    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.settle();
    assert_eq!(
        win.app.spine_width(),
        SpineWidth::List,
        "reloading an own-files CSV must not snap a widened spine back to Thin"
    );
    assert!(
        win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "reloading an own-files CSV must not reopen a collapsed right rail"
    );
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::View {
            view: NodeView::Grid,
            ..
        }
    ));

    // Flat-file reload path (`open_keeping_grid`).
    let csv = data_path("california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", csv.display()));
    let mut flat = scenes::Window::open(boot);
    flat.app.open_queue().ask_verb("cycle-spine-width");
    flat.app.open_queue().ask_verb("toggle-inspector-rail");
    flat.settle();
    assert_eq!(flat.app.spine_width(), SpineWidth::List);
    assert!(flat.app.rail_is_collapsed(INSPECTOR_RAIL));

    let ctx = flat.ctx.clone();
    flat.app.reload_data_file(&ctx);
    flat.settle();
    assert_eq!(
        flat.app.spine_width(),
        SpineWidth::List,
        "reloading a flat CSV must not snap a widened spine back to Thin"
    );
    assert!(
        flat.app.rail_is_collapsed(INSPECTOR_RAIL),
        "reloading a flat CSV must not reopen a collapsed right rail"
    );
}

#[test]
fn reloading_csv_after_saving_chart_keeps_grid_and_open_right_rail() {
    let mut win = scenes::data_file();
    let protocol_dir = win
        .app
        .own_protocol()
        .expect("own-files Protocol")
        .dir
        .clone();

    // Write the generated dashboard so the Protocol now carries a saved chart on disk. It holds
    // no change, so the Save command has nothing to save and the write is asked for directly.
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    let ctx = win.ctx.clone();
    assert!(matches!(win.app.save_protocol(&ctx), Some(Ok(_))));
    win.settle();
    let dashboards_dir = protocol_dir.join("dashboards");
    assert!(
        std::fs::read_dir(&dashboards_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("yaml")),
        "saving should write a dashboard yaml under {}",
        dashboards_dir.display()
    );

    // Return to Grid with the right rail open, then reload the CSV in place.
    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    if win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::View {
            view: NodeView::Grid,
            ..
        }
    ));
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));

    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.settle();
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ),
        "reloading in place after saving a chart should stay on Grid, got {:?}",
        win.app.canvas_holds()
    );
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "reloading in place on Grid should keep the right rail open"
    );
}

fn copy_dir_all(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).expect("create fixture copy dir");
    for entry in std::fs::read_dir(from).expect("read fixture dir") {
        let entry = entry.expect("fixture dir entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("entry file type").is_dir() {
            copy_dir_all(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

#[test]
fn opening_panel_gallery_after_widening_csv_spine_starts_thin() {
    let csv = data_path("california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", csv.display()));
    let mut win = scenes::Window::open(boot);
    assert_eq!(win.app.spine_width(), SpineWidth::Thin);

    win.app.open_queue().ask_verb("cycle-spine-width");
    win.settle();
    assert_eq!(win.app.spine_width(), SpineWidth::List);

    let tmp = tempfile::Builder::new()
        .prefix("calm-screen1-co2-")
        .tempdir()
        .expect("tempdir for co2 fixture");
    let dir = tmp.path().join("co2-per-capita");
    copy_dir_all(&agent_protocol::fixture_dir("co2-per-capita"), &dir);
    agent_protocol::drop_fetch_steps(&dir);
    let out = brightfield_shell::run::arc_with_args(&runner(), &dir, &["run"]);
    assert!(
        out.succeeded,
        "co2-per-capita arc run failed:\n{}\n{}",
        out.stdout, out.stderr
    );
    let manifest = dir.join("arcform.yaml");
    let ctx = win.ctx.clone();
    win.app
        .open_protocol_path(&ctx, manifest.to_str().expect("utf-8 manifest path"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.panel_tiles().is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "co2-per-capita panel gallery did not open within 60s"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }

    assert!(
        win.app
            .panel_tiles()
            .is_some_and(|tiles| tiles.selected().is_none()),
        "multi-panel Protocol should open onto its tile gallery"
    );
    assert_eq!(
        win.app.spine_width(),
        SpineWidth::Thin,
        "opening a multi-panel gallery after widening a CSV's spine should start Thin"
    );
}

#[test]
fn landing_single_panel_start_from_front_door_opens_list_spine() {
    let _serial = palmer_lock();
    let scratch = scenes::scratch();
    // Clear any prior unpack so the first open runs through `finish_shipped_landing`.
    let _ = std::fs::remove_dir_all(scratch.join("config/datasets/protocols"));

    let start = starts::find(starts::PALMER_PENGUINS).expect("Palmer Penguins start ships");
    let protocol = start
        .protocol
        .as_ref()
        .expect("Palmer Penguins should be a shipped Protocol start");

    let mut win = scenes::Window::open(Boot::empty());
    let ctx = win.ctx.clone();
    // First open runs the shipped Protocol and lands via `finish_shipped_landing`.
    win.app
        .open_shipped_protocol(&ctx, starts::PALMER_PENGUINS, protocol);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.run_outstanding()
        || win.app.panel_tiles_reloading()
        || win
            .app
            .panel_tiles()
            .and_then(|tiles| tiles.selected())
            .is_none()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "Palmer Penguins start did not land on panel 0 within 60s"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    assert_eq!(
        win.app.spine_width(),
        SpineWidth::List,
        "landing a single-panel start after its first run should open in List spine width"
    );
    assert!(
        !win.app.rail_is_collapsed(NAVIGATOR_RAIL),
        "List spine should keep NAVIGATOR_RAIL open"
    );
    assert!(win.app.rail_is_collapsed(LEDGER_RAIL));
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));

    // Return Home and open the already-run start again so `land_panels` opens panel 0 immediately.
    win.app.open_queue().ask_verb("open-home");
    win.settle();
    assert!(
        win.app.front_door_is_live(),
        "open-home should return to the front door"
    );
    let ctx = win.ctx.clone();
    win.app
        .open_shipped_protocol(&ctx, starts::PALMER_PENGUINS, protocol);
    win.settle();
    assert_eq!(
        win.app.panel_tiles().and_then(|tiles| tiles.selected()),
        Some(0),
        "second click on already-run single-panel start should open panel 0 immediately"
    );
    assert_eq!(
        win.app.spine_width(),
        SpineWidth::List,
        "opening an already-run single-panel start from the front door should open in List spine width"
    );
    assert!(!win.app.rail_is_collapsed(NAVIGATOR_RAIL));
}

#[test]
fn going_home_from_a_grid_clears_the_column_explorers_named_controls() {
    let csv = data_path("california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", csv.display()));
    let mut win = scenes::Window::open(boot);

    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    if win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    let explorer: Vec<String> = win
        .app
        .column_explorer_drawn()
        .expect("the open right rail over a grid draws the column explorer")
        .controls
        .iter()
        .map(|c| c.name.clone())
        .collect();
    assert!(
        explorer
            .iter()
            .all(|name| win.app.named_controls().iter().any(|c| &c.name == name)),
        "the open right rail over a grid should report the explorer's controls in named_controls"
    );

    win.app.open_queue().ask_verb("open-home");
    win.settle();
    assert!(
        win.app.front_door_is_live(),
        "open-home should return to the front door"
    );
    assert!(win.app.column_explorer_drawn().is_none());
    let stale: Vec<String> = win
        .app
        .named_controls()
        .iter()
        .filter(|c| explorer.contains(&c.name))
        .map(|c| c.name.clone())
        .collect();
    assert!(
        stale.is_empty(),
        "front door frame must not carry stale explorer controls from the previous grid: {stale:?}"
    );
}

#[test]
fn keep_as_filter_appends_pending_mark_on_thin_spine_and_turns_solid_on_save() {
    use brightfield_engine::coordinator::Interaction;
    use brightfield_engine::{RowsView, SqlPredicate};
    use brightfield_shell::protocol::{SpineRole, ThinMarkKind};
    use brightfield_shell::startup::default_layout;
    use brightfield_spec::analysis::ComponentPath;

    let tmp = tempfile::Builder::new()
        .prefix("calm-screen1-pending-")
        .tempdir()
        .expect("tempdir for pending draft mark test");
    let data = tmp.path().join("california_housing_sample.csv");
    std::fs::copy(data_path("california_housing_sample.csv"), &data).expect("copy csv fixture");
    let history = tmp.path().join("history");
    std::fs::create_dir_all(&history).expect("history dir");

    let boot = Boot::data_file(data.to_str().expect("utf-8 fixture path")).expect("open csv");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .keeping_history(Some(brightfield_protocol::HistoryStore::At(history)));
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let draw = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    let settle = |app: &mut MeridianApp| {
        for _ in 0..4 {
            draw(app, Vec::new());
        }
    };
    settle(&mut app);

    assert_eq!(app.spine_width(), SpineWidth::Thin);
    assert!(
        !app.thin_marks()
            .iter()
            .any(|m| m.kind == ThinMarkKind::Pending),
        "fresh single-file open must have no pending mark on thin spine"
    );
    let initial_steps = app
        .thin_marks()
        .iter()
        .filter(|m| m.kind == ThinMarkKind::Step)
        .count();

    // Publish an ephemeral brush selection on the live coordinator, then promote it via Shift+W.
    let sel_name = brightfield_shell::dashboard::SELECTION.to_owned();
    let hero = ComponentPath(app.chart_doc().composed.plots[0].path.clone());
    assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
        name: sel_name,
        contributor: hero,
        predicate: SqlPredicate::Interval {
            column: "\"house_age\"".to_owned(),
            lo: brightfield_sql::ir::ScalarValue::Float(20.0),
            hi: brightfield_sql::ir::ScalarValue::Float(40.0),
            meta: None,
        },
    }));
    settle(&mut app);

    draw(
        &mut app,
        vec![
            egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
            egui::Event::Text("W".to_owned()),
        ],
    );
    settle(&mut app);

    // Thin spine immediately appends a dashed Pending mark with filter and Cmd+S tooltip.
    let pending = app
        .thin_marks()
        .iter()
        .find(|m| m.kind == ThinMarkKind::Pending)
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "Shift+W should append a Pending mark on Thin spine; marks={:?}",
                app.thin_marks()
            )
        });
    assert!(
        pending.tooltip.contains("house_age") && pending.tooltip.contains('\u{2318}'),
        "pending mark tooltip must name the filter and Cmd+S, got {:?}",
        pending.tooltip
    );

    // Expanding to List shows the pending draft row beneath the table.
    app.open_queue().ask_verb("cycle-spine-width");
    settle(&mut app);
    assert_eq!(app.spine_width(), SpineWidth::List);
    assert!(
        app.spine_rows()
            .iter()
            .any(|r| r.role == SpineRole::Pending),
        "List spine should display the pending draft row while unrecorded"
    );
    // Cycle Graph -> Thin back to Thin, verifying the Graph pending strip renders
    // cleanly below the rail DAG without overlapping it.
    app.open_queue().ask_verb("cycle-spine-width");
    settle(&mut app);
    assert_eq!(app.spine_width(), SpineWidth::Graph);
    let (strip_rect, strip_summary) = app
        .graph_pending_strip()
        .cloned()
        .expect("Graph width should draw the pending draft strip beneath the DAG");
    assert!(
        strip_rect.is_positive(),
        "Graph pending strip rect must have positive area: {strip_rect:?}"
    );
    assert!(
        strip_summary.contains("house_age"),
        "Graph pending strip should summarise the filter, got {strip_summary:?}"
    );
    let dag_rect = app
        .rail_graph_rect()
        .expect("Graph width should record rail_graph_rect above the pending strip");
    let rail = app
        .region_rect(NAVIGATOR_RAIL)
        .expect("navigator rail should draw in Graph width");
    assert!(
        strip_rect.top() >= dag_rect.bottom() - 0.5 && strip_rect.bottom() <= rail.bottom() + 0.5,
        "Graph pending strip {strip_rect:?} should sit cleanly below DAG {dag_rect:?} inside rail {rail:?}"
    );
    app.open_queue().ask_verb("cycle-spine-width");
    settle(&mut app);
    assert_eq!(app.spine_width(), SpineWidth::Thin);
    assert_eq!(
        app.graph_pending_strip(),
        None,
        "leaving Graph width must clear graph_pending_strip"
    );

    // Clearing the filter removes the pending mark immediately.
    app.chart_doc_mut().apply_grid_view(RowsView::default());
    settle(&mut app);
    assert!(
        !app.thin_marks()
            .iter()
            .any(|m| m.kind == ThinMarkKind::Pending),
        "clearing the unrecorded filter must remove the pending mark immediately"
    );

    // Footer order by alone also appends a pending mark, and clearing removes it.
    app.chart_doc_mut().apply_grid_view(RowsView {
        condition: None,
        order: Some("\"house_age\" DESC".to_string()),
    });
    settle(&mut app);
    let sort_pending = app
        .thin_marks()
        .iter()
        .find(|m| m.kind == ThinMarkKind::Pending)
        .cloned()
        .expect("unrecorded order by should append a Pending mark on Thin spine");
    assert!(
        sort_pending.tooltip.contains("sort") && sort_pending.tooltip.contains('\u{2318}'),
        "sort pending mark tooltip should describe the sort and Cmd+S, got {:?}",
        sort_pending.tooltip
    );

    // Re-apply filter and save (Cmd+S): pending mark vanishes and becomes a solid recorded step.
    app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("\"house_age\" >= 30".to_string()),
        order: None,
    });
    settle(&mut app);
    let saved = app
        .save_protocol(&ctx)
        .expect("window holds a Protocol to save");
    assert!(saved.is_ok(), "save_protocol failed: {saved:?}");
    settle(&mut app);

    assert!(
        !app.thin_marks()
            .iter()
            .any(|m| m.kind == ThinMarkKind::Pending),
        "after Cmd+S, no Pending mark should remain on the thin spine"
    );
    let after_steps = app
        .thin_marks()
        .iter()
        .filter(|m| m.kind == ThinMarkKind::Step)
        .count();
    assert!(
        after_steps > initial_steps,
        "saving the filter should turn the pending mark into a solid recorded step ({after_steps} vs {initial_steps})"
    );
}

#[test]
fn thin_spine_click_opens_table_grid_and_quarantine_badge_switches_to_failed_table() {
    use crate::support::harness::click_at;
    use brightfield_shell::own_files;
    use brightfield_shell::protocol::ThinMarkKind;

    let tmp = tempfile::Builder::new()
        .prefix("calm-screen1-quarantine-")
        .tempdir()
        .expect("tempdir for quarantine badge test");
    let protocols_dir = tmp.path().join("protocols");
    std::fs::create_dir_all(&protocols_dir).expect("protocols dir");
    let csv = tmp.path().join("clean_readings.csv");
    let mut csv_text = String::from("day,reading\n");
    for d in 1..=12u32 {
        csv_text.push_str(&format!("2026-02-{d:02},{d}\n"));
    }
    std::fs::write(&csv, &csv_text).expect("write clean csv");

    let run_bin = runner();
    let mut own = own_files::create_in(&protocols_dir, &csv).expect("create own Protocol");
    own_files::run_loads(&own, &run_bin).expect("run initial loads");
    own_files::profile(&mut own).expect("profile initial table");
    own_files::write_packages(&own).expect("write packages");
    let model =
        brightfield_shell::discovery::sample_pass(&brightfield_shell::discovery::StandIn, &own)
            .expect("stand-in model");
    own_files::write_silver(&own, &model).expect("write silver");
    own_files::run_loads(&own, &run_bin).expect("run silver");

    // Clean table (0 failed rows): no quarantine badge and no warning diamond on thin spine.
    let mut app =
        MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(run_bin.clone()));
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let draw = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    let settle = |app: &mut MeridianApp| {
        for _ in 0..4 {
            draw(app, Vec::new());
        }
    };
    app.adopt_own_protocol(&ctx, own.clone())
        .expect("adopt clean own Protocol");
    settle(&mut app);

    assert_eq!(app.spine_width(), SpineWidth::Thin);
    assert_eq!(
        app.quarantine_badge_drawn(),
        None,
        "a table with 0 failed rows must draw no quarantine badge"
    );
    assert!(
        !app.thin_marks()
            .iter()
            .any(|m| m.kind == ThinMarkKind::Quarantine),
        "a table with 0 failed rows must draw no warning diamond mark on thin spine"
    );

    // Now populate clean_readings__failed with 2 failed rows and re-run the Protocol.
    let failed_sql = own.dir.join("models/02_failed_clean_readings.sql");
    std::fs::write(
        &failed_sql,
        "CREATE OR REPLACE TABLE \"clean_readings__failed\" AS \
         SELECT 'clean_readings.csv' AS \"__source_file\", NULL::VARCHAR AS \"__source_part\", \
         13::BIGINT AS \"__source_row\", 'day' AS \"column\", '2026-02-30' AS \"value\" \
         UNION ALL \
         SELECT 'clean_readings.csv', NULL::VARCHAR, 14::BIGINT, 'reading', 'bad';\n",
    )
    .expect("write failed rows sql");
    let run_out = brightfield_shell::run::arc_with_args(&run_bin, &own.dir, &["run"]);
    assert!(
        run_out.succeeded,
        "arc run with failed rows failed:\n{}\n{}",
        run_out.stdout, run_out.stderr
    );

    let own_for_stale = own.clone();
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(run_bin));
    app.adopt_own_protocol(&ctx, own)
        .expect("adopt Protocol with failed rows");
    settle(&mut app);

    assert_eq!(app.spine_width(), SpineWidth::Thin);
    // 1. Thin spine draws a warning diamond mark for clean_readings__failed.
    let warn_mark = app
        .thin_marks()
        .iter()
        .find(|m| m.kind == ThinMarkKind::Quarantine)
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "expected Quarantine warning mark on thin spine; marks={:?}",
                app.thin_marks()
            )
        });
    assert!(
        warn_mark.tooltip.contains("clean_readings__failed")
            && warn_mark.tooltip.contains("2 values not converted")
            && warn_mark.tooltip.contains("ok"),
        "quarantine mark tooltip should name table, value count, and state, got {:?}",
        warn_mark.tooltip
    );
    // Verify the ok quarantine mark paints an outlined hollow diamond + centre
    // dot (zero solid filled diamond polygon), keeping its shape distinct from
    // StepMark::Failed's filled diamond even without colour.
    let raw_shapes = ctx
        .run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| app.draw(ui),
        )
        .shapes;
    let mut outlined_diamonds = 0usize;
    let mut filled_diamonds = 0usize;
    let mut centre_dots = 0usize;
    fn inspect_mark_shapes(
        shape: &egui::Shape,
        rect: egui::Rect,
        outlined_diamonds: &mut usize,
        filled_diamonds: &mut usize,
        centre_dots: &mut usize,
    ) {
        match shape {
            egui::Shape::Path(path)
                if path.closed
                    && path.points.len() == 4
                    && path.points.iter().all(|p| rect.expand(1.0).contains(*p)) =>
            {
                if path.fill == egui::Color32::TRANSPARENT && path.stroke.width > 0.0 {
                    *outlined_diamonds += 1;
                } else if path.fill != egui::Color32::TRANSPARENT {
                    *filled_diamonds += 1;
                }
            }
            egui::Shape::Circle(circle)
                if rect.contains(circle.center) && circle.fill != egui::Color32::TRANSPARENT =>
            {
                *centre_dots += 1;
            }
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    inspect_mark_shapes(s, rect, outlined_diamonds, filled_diamonds, centre_dots);
                }
            }
            _ => {}
        }
    }
    for clipped in &raw_shapes {
        inspect_mark_shapes(
            &clipped.shape,
            warn_mark.rect,
            &mut outlined_diamonds,
            &mut filled_diamonds,
            &mut centre_dots,
        );
    }
    assert_eq!(
        outlined_diamonds, 1,
        "ok quarantine mark should paint one hollow stroked diamond inside {:?}",
        warn_mark.rect
    );
    assert_eq!(
        filled_diamonds, 0,
        "ok quarantine mark must not paint StepMark::Failed's solid filled diamond"
    );
    assert_eq!(
        centre_dots, 1,
        "ok quarantine mark should paint its centre dot inside the outlined diamond"
    );

    // 2. Grid header draws clickable "2 values not converted" badge.
    let badge = app
        .quarantine_badge_drawn()
        .cloned()
        .expect("Grid header should draw clickable failed-rows badge");
    assert_eq!(badge.failed_rows, Some(2));
    assert_eq!(badge.target_table, "clean_readings__failed");
    assert!(
        badge.label.contains("2 values not converted"),
        "badge label should read '2 values not converted', got {:?}",
        badge.label
    );

    // The explorer's figures for the parent table, to tell the failed
    // table's apart from below.
    let figures = |app: &MeridianApp| -> Vec<(String, String, String)> {
        app.column_explorer_drawn()
            .map(|drawn| {
                drawn
                    .rows
                    .iter()
                    .map(|row| (row.column.clone(), row.summary.clone(), row.share.clone()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let parent_figures = figures(&app);
    assert!(
        !parent_figures.is_empty(),
        "the explorer drew no rows over the parent table"
    );

    // 3. Clicking the quarantine badge switches Grid directly to clean_readings__failed.
    draw(&mut app, click_at(badge.rect.center()));
    settle(&mut app);
    match app.canvas_holds() {
        CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } => {
            assert_eq!(
                app.protocol_model().label_of(node),
                Some("clean_readings__failed"),
                "clicking failed-rows badge should switch Grid to clean_readings__failed"
            );
        }
        other => panic!("expected Grid view of clean_readings__failed, got {other:?}"),
    }
    // The rail's Columns tab describes the quarantine table: its columns, as
    // the grid's header band states them.
    assert_eq!(
        app.right_rail_tab(),
        brightfield_shell::window::RightRailTab::Columns
    );
    let band = app.chart_doc().grid_band_facts();
    let explorer = app
        .column_explorer_drawn()
        .expect("the Columns tab drew the explorer");
    let listed: Vec<&str> = explorer
        .rows
        .iter()
        .map(|row| row.column.as_str())
        .collect();
    assert!(!listed.is_empty());
    for column in &listed {
        assert!(
            band.get(column).is_some(),
            "the explorer lists {column}, which the band does not: {listed:?}"
        );
    }
    assert_eq!(
        app.right_rail_labels().first().cloned(),
        Some(format!("Columns ({})", explorer.matched)),
    );
    // Its figures are the failed table's, not the parent's: the failed rows
    // are kept with where they came from, so it lists columns the parent
    // does not, and none of its rows repeats one of the parent's.
    let failed_figures = figures(&app);
    assert!(
        failed_figures
            .iter()
            .any(|(column, _, _)| parent_figures.iter().all(|(c, _, _)| c != column))
            && failed_figures
                .iter()
                .all(|row| !parent_figures.contains(row)),
        "the explorer drew the parent's figures over the failed table: \
         parent {parent_figures:?}, failed {failed_figures:?}"
    );
    // Back link appears on the quarantine table's header.
    let back = app
        .quarantine_badge_drawn()
        .cloned()
        .expect("quarantine Grid header should draw Back to clean_readings link");
    assert_eq!(back.failed_rows, None);
    assert_eq!(back.target_table, "clean_readings");
    assert!(
        back.label.contains("Back to clean_readings"),
        "back link should name parent table, got {:?}",
        back.label
    );

    // 4. Switch to Chart view, then click the silver_clean_readings step mark
    //    on the thin spine and verify it routes directly to clean_readings's Grid.
    app.open_queue().ask_verb("show-chart");
    settle(&mut app);
    let silver_mark = app
        .thin_marks()
        .iter()
        .find(|m| m.step == "silver_clean_readings")
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "expected silver_clean_readings mark on thin spine; marks={:?}",
                app.thin_marks()
            )
        });
    draw(&mut app, click_at(silver_mark.rect.center()));
    settle(&mut app);
    match app.canvas_holds() {
        CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } => {
            assert_eq!(
                app.protocol_model().label_of(node),
                Some("clean_readings"),
                "clicking silver_clean_readings mark on thin spine should open clean_readings Grid"
            );
        }
        other => panic!("expected Grid view of clean_readings, got {other:?}"),
    }

    // 5. Clicking the quarantine diamond mark on the thin spine also routes directly to
    //    clean_readings__failed Grid, and clicking Back link returns to clean_readings.
    let warn_mark = app
        .thin_marks()
        .iter()
        .find(|m| m.kind == ThinMarkKind::Quarantine)
        .cloned()
        .expect("quarantine mark on thin spine");
    draw(&mut app, click_at(warn_mark.rect.center()));
    settle(&mut app);
    match app.canvas_holds() {
        CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } => {
            assert_eq!(
                app.protocol_model().label_of(node),
                Some("clean_readings__failed"),
                "clicking quarantine diamond mark on thin spine should open clean_readings__failed Grid"
            );
        }
        other => panic!("expected Grid view of clean_readings__failed, got {other:?}"),
    }
    let back = app
        .quarantine_badge_drawn()
        .cloned()
        .expect("back link on quarantine table");
    draw(&mut app, click_at(back.rect.center()));
    settle(&mut app);
    match app.canvas_holds() {
        CanvasHolds::View {
            node,
            view: NodeView::Grid,
        } => {
            assert_eq!(
                app.protocol_model().label_of(node),
                Some("clean_readings"),
                "clicking Back link should return Grid to clean_readings"
            );
        }
        other => panic!("expected Grid view of clean_readings after Back link, got {other:?}"),
    }

    // 6. When the failed-rows step becomes stale (edited SQL on disk after a run),
    //    the Thin spine keeps its real Stale run-state mark and names "stale" in
    //    the tooltip instead of hiding it behind the Ok warning diamond.
    std::fs::write(
        &failed_sql,
        "CREATE OR REPLACE TABLE \"clean_readings__failed\" AS \
         SELECT 'clean_readings.csv' AS \"__source_file\", NULL::VARCHAR AS \"__source_part\", \
         15::BIGINT AS \"__source_row\", 'day' AS \"column\", '2026-02-31' AS \"value\";\n",
    )
    .expect("edit failed rows sql to make step stale");
    let mut stale_app =
        MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner()));
    stale_app
        .adopt_own_protocol(&ctx, own_for_stale)
        .expect("adopt stale Protocol");
    settle(&mut stale_app);
    let stale_mark = stale_app
        .thin_marks()
        .iter()
        .find(|m| m.step == "failed_clean_readings")
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "expected failed_clean_readings mark on thin spine; marks={:?}",
                stale_app.thin_marks()
            )
        });
    assert_eq!(
        stale_mark.mark,
        meridian_egui::StepMark::Stale,
        "edited quarantine step should carry StepMark::Stale"
    );
    assert_eq!(
        stale_mark.kind,
        ThinMarkKind::Step,
        "stale quarantine step must draw its real Stale step mark instead of the Ok diamond"
    );
    assert!(
        stale_mark.tooltip.contains("stale"),
        "stale quarantine tooltip must name its state, got {:?}",
        stale_mark.tooltip
    );
}

#[test]
fn bundled_gallery_start_opens_full_width_and_reaches_grid_without_reopening_run_log() {
    use brightfield_shell::protocol::SpineRole;

    let _serial = palmer_lock();
    scenes::scratch();

    let boot = Boot::start_running(starts::PALMER_PENGUINS, Flow::Vertical, Some(&runner()))
        .expect("boot Palmer Penguins getting-started Protocol");
    let mut win = scenes::Window::open(boot);
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    // Opens full-width beside SpineWidth::List with collapsed ribbon, right rail, and Run log.
    assert!(!win.app.split_is_open());
    assert!(win.app.canvas_panes().pane("map").is_some());
    assert!(win.app.canvas_panes().pane("grid").is_none());
    assert_eq!(win.app.spine_width(), SpineWidth::List);
    assert!(win.app.ribbon().collapsed);
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert!(win.app.rail_is_collapsed(LEDGER_RAIL));

    // Split (Cmd+\) opens the live Data Grid beside the dashboard, and closes back to full-width.
    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    assert!(win.app.split_is_open());
    assert!(
        win.app.canvas_panes().pane("grid").is_some(),
        "Split should open the Data Grid beside a bundled gallery start"
    );
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "opening Split must not auto-reopen Run log"
    );

    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    assert!(!win.app.split_is_open());
    assert!(
        win.app.canvas_panes().pane("grid").is_none(),
        "a second Split should return the gallery start to full width"
    );
    assert!(win.app.rail_is_collapsed(LEDGER_RAIL));

    // Grid (Cmd+Opt+G) switches to the table's standalone Grid; Chart returns to the dashboard;
    // Run log stays collapsed throughout.
    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ),
        "Grid should open the underlying table, got {:?}",
        win.app.canvas_holds()
    );
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "switching to Grid must not auto-reopen Run log"
    );

    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(
        win.app.panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "Chart should return to the gallery start panel"
    );
    assert!(!win.app.split_is_open());
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "returning to the panel must not auto-reopen Run log"
    );

    // Clicking a table node in the List spine opens its Grid without reopening Run log.
    let table_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "penguins")
        .cloned()
        .expect("penguins table row in List spine");
    win.click(table_row.rect.center());
    win.settle();
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ),
        "clicking a table node in the spine should open its Grid, got {:?}",
        win.app.canvas_holds()
    );
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "clicking a table node in the spine must not auto-reopen Run log"
    );
}

#[test]
fn authored_dashboard_and_saved_chart_open_full_width_and_keep_run_log_collapsed_across_switches() {
    use brightfield_shell::protocol::SpineRole;

    scenes::scratch();
    let tmp = tempfile::Builder::new()
        .prefix("calm-screen1-authored-")
        .tempdir()
        .expect("tempdir for authored dashboard fixture");
    let build_protocol = |dir: &std::path::Path, write_dashboard: bool| {
        std::fs::create_dir_all(dir.join("data")).expect("data dir");
        std::fs::create_dir_all(dir.join("models")).expect("models dir");
        std::fs::create_dir_all(dir.join("charts")).expect("charts dir");
        std::fs::write(
            dir.join("data/orders.csv"),
            "order_id,region,amount\n1,North,100\n2,South,250\n3,North,175\n4,West,320\n",
        )
        .expect("orders.csv");
        std::fs::write(
            dir.join("models/01_orders.sql"),
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv_auto('data/orders.csv');\n",
        )
        .expect("01_orders.sql");
        std::fs::write(
            dir.join("models/02_summary.sql"),
            "CREATE OR REPLACE TABLE region_summary AS \
             SELECT region, SUM(amount) AS total FROM orders GROUP BY region;\n",
        )
        .expect("02_summary.sql");
        std::fs::write(
            dir.join("arcform.yaml"),
            concat!(
                "name: authored_orders\n",
                "engine: duckdb\n",
                "steps:\n",
                "  - name: load_orders\n",
                "    sql: models/01_orders.sql\n",
                "  - name: summarise_regions\n",
                "    sql: models/02_summary.sql\n",
            ),
        )
        .expect("arcform.yaml");
        std::fs::write(
            dir.join("charts/by_region.yaml"),
            concat!(
                "plot:\n",
                "  - mark: barY\n",
                "    data: { from: region_summary }\n",
                "    x: region\n",
                "    y: total\n",
            ),
        )
        .expect("charts/by_region.yaml");
        if write_dashboard {
            std::fs::create_dir_all(dir.join("dashboards")).expect("dashboards dir");
            std::fs::write(
                dir.join("dashboards/overview.yaml"),
                concat!(
                    "vconcat:\n",
                    "  - chart: by_region\n",
                    "  - plot:\n",
                    "      - mark: dot\n",
                    "        data: { from: orders }\n",
                    "        x: order_id\n",
                    "        y: amount\n",
                ),
            )
            .expect("dashboards/overview.yaml");
        }
        let out = brightfield_shell::run::arc_with_args(&runner(), dir, &["run"]);
        assert!(
            out.succeeded,
            "arc run failed on {}: {}\n{}",
            dir.display(),
            out.stdout,
            out.stderr
        );
    };

    // Case 1: Authored multi-view dashboard (`dashboards/overview.yaml`).
    let dash_dir = tmp.path().join("with_dashboard");
    build_protocol(&dash_dir, true);
    let _ = brightfield_shell::trust::Store::current().trust(&dash_dir);
    let dash_boot = Boot::open(
        &dash_dir.join("arcform.yaml").to_string_lossy(),
        Flow::Vertical,
        None,
    )
    .expect("Boot::open authored dashboard Protocol");
    let mut dash_win = scenes::Window::open(dash_boot);
    dash_win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    dash_win.settle();

    assert!(
        matches!(dash_win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "authored Protocol should open onto its dashboard, got {:?}",
        dash_win.app.canvas_holds()
    );
    assert!(
        !dash_win.app.split_is_open(),
        "authored dashboard should open full-width (split_open = false)"
    );
    assert_eq!(dash_win.app.split_partner(), None);
    assert!(dash_win.app.canvas_panes().pane("map").is_some());
    assert!(dash_win.app.canvas_panes().pane("grid").is_none());
    assert_eq!(dash_win.app.spine_width(), SpineWidth::List);
    assert!(dash_win.app.ribbon().collapsed);
    assert!(dash_win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert!(dash_win.app.rail_is_collapsed(LEDGER_RAIL));

    // Split opens Data Grid beside the authored dashboard; Split again restores full width.
    dash_win.app.open_queue().ask_verb("split-canvas");
    dash_win.settle();
    assert!(dash_win.app.split_is_open());
    assert!(dash_win.app.split_partner().is_some());
    assert!(dash_win.app.canvas_panes().pane("grid").is_some());
    assert!(dash_win.app.rail_is_collapsed(LEDGER_RAIL));

    dash_win.app.open_queue().ask_verb("split-canvas");
    dash_win.settle();
    assert!(!dash_win.app.split_is_open());
    assert!(dash_win.app.canvas_panes().pane("grid").is_none());
    assert!(dash_win.app.rail_is_collapsed(LEDGER_RAIL));

    // Switching to Grid, another table in the spine, saved chart, and back to overview
    // never auto-reopens Run log.
    dash_win.app.open_queue().ask_verb("show-grid");
    dash_win.settle();
    assert!(matches!(
        dash_win.app.canvas_holds(),
        CanvasHolds::View {
            view: NodeView::Grid,
            ..
        }
    ));
    assert!(dash_win.app.rail_is_collapsed(LEDGER_RAIL));

    let orders_row = dash_win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "orders")
        .cloned()
        .expect("orders row in spine");
    dash_win.click(orders_row.rect.center());
    dash_win.settle();
    assert!(dash_win.app.rail_is_collapsed(LEDGER_RAIL));

    let overview_row = dash_win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "overview")
        .cloned()
        .expect("overview dashboard row in spine");
    dash_win.click(overview_row.rect.center());
    dash_win.settle();
    assert!(
        matches!(dash_win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "clicking overview row in spine should reopen dashboard, got {:?}",
        dash_win.app.canvas_holds()
    );
    assert!(!dash_win.app.split_is_open());
    assert!(dash_win.app.rail_is_collapsed(LEDGER_RAIL));

    // One chart opened from the dashboard has its rows beneath it and the rail
    // the dashboard shut open beside it. A rail the reader shuts stays shut.
    let open_row = |win: &mut scenes::Window, label: &str| {
        let row = win
            .app
            .spine_rows()
            .iter()
            .find(|r| r.role == SpineRole::Asset && r.label == label)
            .unwrap_or_else(|| panic!("no {label} row in the spine"))
            .rect
            .center();
        win.click(row);
        win.settle();
    };
    assert!(dash_win.app.rail_is_collapsed(INSPECTOR_RAIL));
    open_row(&mut dash_win, "by_region");
    assert!(dash_win.app.rows_beneath(), "{}", dash_win.said());
    assert!(!dash_win.app.rail_is_collapsed(INSPECTOR_RAIL));
    dash_win.app.open_queue().ask_verb("toggle-inspector-rail");
    dash_win.settle();
    assert!(dash_win.app.rail_is_collapsed(INSPECTOR_RAIL));
    open_row(&mut dash_win, "overview");
    open_row(&mut dash_win, "by_region");
    assert!(dash_win.app.rows_beneath(), "{}", dash_win.said());
    assert!(dash_win.app.rail_is_collapsed(INSPECTOR_RAIL));

    // Case 2: Saved chart (`charts/by_region.yaml`, no `dashboards/`).
    let chart_dir = tmp.path().join("with_chart_only");
    build_protocol(&chart_dir, false);
    let _ = brightfield_shell::trust::Store::current().trust(&chart_dir);
    let chart_boot = Boot::open(
        &chart_dir.join("arcform.yaml").to_string_lossy(),
        Flow::Vertical,
        None,
    )
    .expect("Boot::open saved chart Protocol");
    let mut chart_win = scenes::Window::open(chart_boot);
    chart_win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    chart_win.settle();

    assert!(matches!(
        chart_win.app.canvas_holds(),
        CanvasHolds::Dashboard { .. }
    ));
    assert!(
        !chart_win.app.split_is_open(),
        "saved chart should open full-width (split_open = false)"
    );
    assert_eq!(chart_win.app.split_partner(), None);
    assert!(chart_win.app.canvas_panes().pane("grid").is_none());
    assert_eq!(chart_win.app.spine_width(), SpineWidth::List);
    assert!(chart_win.app.ribbon().collapsed);
    // One chart stands over its rows, beside its columns' own charts.
    assert!(chart_win.app.rows_beneath());
    assert!(!chart_win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert!(chart_win.app.rail_is_collapsed(LEDGER_RAIL));

    chart_win.app.open_queue().ask_verb("split-canvas");
    chart_win.settle();
    assert!(chart_win.app.split_partner().is_some());
    assert!(chart_win.app.rail_is_collapsed(LEDGER_RAIL));

    // Case 3: Multi-step Protocol booted on Graph where Run log starts open, user closes
    // Run log (Cmd+J), and then switches to a table Grid and to an authored dashboard:
    // Run log stays collapsed and the authored dashboard opens full-width.
    let duckdb = brightfield_shell::run::reading_duckdb();
    let inputs =
        brightfield_shell::protocol::load_protocol_through_arc(&dash_dir, duckdb.as_deref())
            .expect("load protocol through arc");
    let mut graph_win = scenes::Window::open(Boot::protocol(inputs, Flow::Vertical, None));
    graph_win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    graph_win.settle();
    assert_eq!(graph_win.app.canvas_holds(), &CanvasHolds::Graph);
    assert!(
        !graph_win.app.rail_is_collapsed(LEDGER_RAIL),
        "multi-step Graph boot starts with LEDGER_RAIL open"
    );

    graph_win.app.open_queue().ask_verb("toggle-console");
    graph_win.settle();
    assert!(
        graph_win.app.rail_is_collapsed(LEDGER_RAIL),
        "toggle-console should collapse Run log"
    );

    // Click table row `orders` in spine (triggers `take_run_table`): Run log must stay collapsed.
    let orders_row = graph_win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "orders")
        .cloned()
        .expect("orders row in Graph spine");
    graph_win.click(orders_row.rect.center());
    graph_win.settle();
    assert!(
        matches!(
            graph_win.app.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ),
        "clicking orders from Graph should open Grid, got {:?}",
        graph_win.app.canvas_holds()
    );
    assert!(
        graph_win.app.rail_is_collapsed(LEDGER_RAIL),
        "switching from Graph to a table Grid must not auto-reopen user-closed Run log"
    );
    assert!(
        !graph_win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "switching from Graph to a table Grid should open the right rail for Columns"
    );

    // If the user closes the right rail on that Grid and then runs the Protocol,
    // reloading the table after the run must keep both the right rail and Run log collapsed.
    graph_win.app.open_queue().ask_verb("toggle-inspector-rail");
    graph_win.settle();
    assert!(graph_win.app.rail_is_collapsed(INSPECTOR_RAIL));
    let ctx = graph_win.ctx.clone();
    assert!(
        graph_win.app.run_protocol(&ctx),
        "running through-arc Protocol from Grid should start"
    );
    let run_deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while graph_win.app.run_outstanding() {
        assert!(
            std::time::Instant::now() < run_deadline,
            "through-arc run from Grid did not finish within 60s"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
        graph_win.settle();
    }
    graph_win.settle();
    assert!(
        graph_win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "reloading a run table on Grid must not reopen a user-closed right rail"
    );
    assert!(
        graph_win.app.rail_is_collapsed(LEDGER_RAIL),
        "reloading a run table on Grid must not reopen a user-closed Run log"
    );

    // Click authored dashboard `overview` in spine: opens full-width and keeps Run log collapsed.
    let overview_row = graph_win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "overview")
        .cloned()
        .expect("overview row in spine");
    graph_win.click(overview_row.rect.center());
    graph_win.settle();
    assert!(
        matches!(graph_win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "clicking overview from spine should open dashboard, got {:?}",
        graph_win.app.canvas_holds()
    );
    assert!(
        !graph_win.app.split_is_open(),
        "opening an authored dashboard from the spine should default to full width"
    );
    assert!(
        graph_win.app.rail_is_collapsed(LEDGER_RAIL),
        "switching to an authored dashboard must not auto-reopen user-closed Run log"
    );

    // Case 4: In a raw single-file Protocol that also has a saved chart (`charts/by_price.yaml`),
    // opening the saved chart opens full-width, and so does returning to the generated dashboard,
    // over its rows.
    let mut raw_win = scenes::data_file();
    let raw_dir = raw_win
        .app
        .own_protocol()
        .expect("raw data_file own Protocol")
        .dir
        .clone();
    let raw_table_id = raw_win
        .app
        .protocol_model()
        .table()
        .cloned()
        .expect("raw table id");
    let raw_table_label = raw_win
        .app
        .protocol_model()
        .label_of(&raw_table_id)
        .expect("raw table label")
        .to_string();
    std::fs::create_dir_all(raw_dir.join("charts")).expect("charts dir");
    std::fs::write(
        raw_dir.join("charts/by_price.yaml"),
        format!(
            "plot:\n  - mark: dot\n    data: {{ from: {raw_table_label} }}\n    x: house_age\n    y: median_income\n"
        ),
    )
    .expect("write saved chart");
    let ctx = raw_win.ctx.clone();
    raw_win.app.reload_data_file(&ctx);
    raw_win.settle();
    raw_win.expand_spine();

    let saved_chart_row = raw_win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "by_price")
        .cloned()
        .expect("saved chart row in raw file spine");
    raw_win.click(saved_chart_row.rect.center());
    raw_win.settle();
    assert!(
        !raw_win.app.split_is_open(),
        "opening a saved chart from a raw-file Protocol should default to full width"
    );
    assert_eq!(raw_win.app.split_partner(), None);

    let generated_row = raw_win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "dashboard")
        .cloned()
        .expect("generated dashboard row in raw file spine");
    raw_win.click(generated_row.rect.center());
    raw_win.settle();
    assert!(
        !raw_win.app.split_is_open() && raw_win.app.rows_beneath(),
        "the generated dashboard should open full-width over its rows"
    );
}

#[test]
fn file_just_opened_screen_matches_new_look_invariants() {
    use brightfield_shell::window::Filled;

    let csv = data_path("california_housing_sample.csv");
    for mode in [Mode::Light, Mode::Dark] {
        let boot = Boot::data_file_in_mode(csv.to_str().expect("utf-8 path"), mode)
            .unwrap_or_else(|e| panic!("open {}: {e}", csv.display()));
        let mut app = MeridianApp::headless(boot, mode);
        let _ctx = render_at(&mut app, egui::vec2(1440.0, 900.0));

        // Opening a file fills no button.
        assert_eq!(
            app.filled_button(),
            Filled::None,
            "{mode:?}: opening a file must fill no button"
        );
        // Pane header leads with the table title alone (no step breadcrumb) and
        // right-aligns the Grid | Chart switcher.
        assert_eq!(
            app.header_crumbs(),
            vec!["california_housing_sample".to_string()],
            "{mode:?}: file just opened should show table title without breadcrumb"
        );
        let header = app.pane_header().expect("pane header drew");
        let title = header.title.expect("screen title drew");
        let switcher = header.switcher.expect("activity switcher drew");
        assert!(
            title.right() < switcher.left(),
            "{mode:?}: screen title ({title:?}) must sit left of right-aligned switcher ({switcher:?})"
        );
        // Right rail carries Columns and Details tabs with the map/chart card in
        // a separate sheet above the Columns | Details sheet.
        let labels = app.right_rail_labels();
        assert_eq!(
            labels.get(1).map(String::as_str),
            Some("Details"),
            "{mode:?}: right rail second tab must be Details, got {labels:?}"
        );
        let mini = app
            .mini_map_card_drawn()
            .expect("auto-map card sheet should draw on single-file open");
        let explorer = app
            .column_explorer_drawn()
            .expect("column explorer should draw below map sheet");
        assert!(
            mini.rect.bottom() + brightfield_workbench::chrome::region_gap()
                <= explorer.rect.top() + 0.5,
            "{mode:?}: map sheet ({:?}) must stand separated from Columns sheet ({:?})",
            mini.rect,
            explorer.rect
        );
        // Grid footer labels controls in plain language (Filter, Sort).
        let named = app.named_controls();
        assert!(
            named.iter().any(|c| c.name == "Filter") && named.iter().any(|c| c.name == "Sort"),
            "{mode:?}: grid footer must expose plain Filter and Sort controls"
        );
        assert!(
            !named
                .iter()
                .any(|c| c.name == "where" || c.name == "order by"),
            "{mode:?}: raw SQL footer keywords must not appear in named controls"
        );
        // Compact column headers draw bars and put valid share on hover.
        let grid = app.chart_doc().grid_drawn().expect("grid drew");
        assert!(!grid.band.is_empty());
        for col in &grid.band {
            assert!(
                !col.bars.is_empty(),
                "{mode:?}: {} should draw bars",
                col.name
            );
            assert!(
                col.missing_mark.is_none(),
                "{mode:?}: 100% valid {} must not draw amber dot",
                col.name
            );
            assert!(
                col.hover_text.contains("valid"),
                "{mode:?}: {} hover tooltip must carry valid share",
                col.name
            );
        }
        // Run log stays collapsed on initial open.
        assert!(app.rail_is_collapsed(LEDGER_RAIL));
        // Only one open place exists so open-places strip stays hidden when expanded.
        app.open_queue().ask_verb("cycle-spine-width");
        let _ = render_at(&mut app, egui::vec2(1440.0, 900.0));
        assert!(
            app.places_drawn().is_empty(),
            "{mode:?}: open places must stay hidden when only one place is open"
        );
    }
}

#[test]
fn compact_column_header_hover_paints_tooltip_with_header_operations_active() {
    fn collect_texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect_texts(s, out);
                }
            }
            _ => {}
        }
    }

    let csv = data_path("california_housing_sample.csv");
    let boot = Boot::data_file_in_mode(csv.to_str().expect("utf-8 path"), Mode::Light)
        .unwrap_or_else(|e| panic!("open {}: {e}", csv.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let size = egui::vec2(1440.0, 900.0);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    for step in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(step as f64 * 0.1),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    }

    let col = app
        .chart_doc()
        .grid_drawn()
        .expect("grid drew")
        .band
        .first()
        .cloned()
        .expect("grid band drew at least one column");
    assert!(
        !col.hover_text.is_empty(),
        "compact column band must carry hover tooltip text"
    );
    let hover_pos = col.cell.center();

    // Move the pointer onto the column header cell once, then hold still
    // across subsequent frames while advancing time past egui's tooltip delay
    // so the tooltip actually paints with header operations (`Sense::click()`)
    // active.
    let mut last_shapes = Vec::new();
    for step in 0..4 {
        let events = if step == 0 {
            vec![egui::Event::PointerMoved(hover_pos)]
        } else {
            Vec::new()
        };
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(1.0 + step as f64 * 0.5),
            events,
            ..Default::default()
        };
        last_shapes = ctx.run_ui(raw, |ui| app.draw(ui)).shapes;
    }

    let mut painted = Vec::new();
    for clipped in &last_shapes {
        collect_texts(&clipped.shape, &mut painted);
    }
    let joined = painted.join("\n");
    assert!(
        joined.contains("valid") && joined.contains("distinct"),
        "hovering compact header cell ({}) must paint its tooltip text; got {joined:?}",
        col.name
    );
}

//! Calm Screen 1 defaults: single-file drops open onto the compact Data Grid
//! beside a thin Protocol spine, collapsed ribbon and console, and open right
//! rail, while authored Protocols keep their dashboard with calm chrome.

use std::path::PathBuf;

use crate::support::agent_protocol;
use crate::support::harness::runner;
use crate::support::scenes;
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
        (inspector.width() - 348.0).abs() < 1.0,
        "right rail drew at {}pt instead of ~348pt (declared {})",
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
    agent_protocol::arc_stores();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("calm_screen1")
        .join("authored_protocol");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch config dir");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &dir);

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

    // Save the generated dashboard so the Protocol now carries a saved chart on disk.
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    win.app.open_queue().ask_verb("save-spec");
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

    let dir = agent_protocol::ran_fixture("co2-per-capita");
    let manifest = dir.dir.join("arcform.yaml");
    let ctx = win.ctx.clone();
    win.app
        .open_protocol_path(&ctx, manifest.to_str().expect("utf-8 manifest path"));
    for _ in 0..20 {
        win.settle();
        if win.app.panel_tiles().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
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

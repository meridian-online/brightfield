//! **A dashboard that names two saved charts draws both, and a brush on one
//! narrows the other.**
//!
//! The dashboard file is written where a reopened Protocol reads its saved
//! dashboard, its two charts in the Protocol's `charts/` folder, and the
//! Protocol is opened through [`Boot::open`], the route a front-door row and the
//! command line both take. What is read back is the engine's own count of the
//! rows the second chart's mark draws, before and after the brush: the same
//! `count(*)` the status band reads.

use std::path::{Path, PathBuf};

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{RowsAudience, SqlPredicate};
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::analysis::ComponentPath;
use brightfield_sql::ir::ScalarValue;

const HOUSING_FILE: &str = "california_housing_sample.csv";

/// The chart that is brushed on: five rows, a brush over `a`.
const PICK: &str = "\
data:
  pts:
    - { a: 1,  b: 3 }
    - { a: 20, b: 22 }
    - { a: 50, b: 60 }
    - { a: 80, b: 71 }
    - { a: 99, b: 97 }
params:
  brush: { select: crossfilter }
plot:
  - mark: dot
    data: { from: pts }
    x: a
    y: b
  - select: intervalX
    as: $brush
width: 300
height: 240
";

/// The chart the brush narrows: the same five rows, filtered by the brush.
const VIEW: &str = "\
data:
  pts:
    - { a: 1,  b: 3 }
    - { a: 20, b: 22 }
    - { a: 50, b: 60 }
    - { a: 80, b: 71 }
    - { a: 99, b: 97 }
params:
  brush: { select: crossfilter }
plot:
  - mark: dot
    data: { from: pts, filterBy: $brush }
    x: a
    y: b
width: 300
height: 240
";

const DASHBOARD: &str = "hconcat:\n  - chart: pick\n  - chart: view\n";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-dashboard-names-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn housing() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(HOUSING_FILE)
}

fn frames(app: &mut MeridianApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 820.0),
        )),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

fn settle(app: &mut MeridianApp, ctx: &egui::Context) {
    for _ in 0..3 {
        frames(app, ctx, Vec::new());
    }
}

/// Save the Protocol a housing file opens as, through the palette's `save-spec`,
/// so there is a folder to put the dashboard and its charts in.
fn saved_protocol(folder: &Path) {
    let data = folder.join(HOUSING_FILE);
    std::fs::copy(housing(), &data).expect("the housing fixture copies");
    let boot = Boot::data_file(data.to_str().expect("utf-8 path")).expect("the file opens");
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    settle(&mut app, &ctx);
    let key = |app: &mut MeridianApp, key| {
        frames(
            app,
            &ctx,
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        frames(app, &ctx, Vec::new());
    };
    key(&mut app, egui::Key::Space);
    settle(&mut app, &ctx);
    frames(
        &mut app,
        &ctx,
        vec![egui::Event::Text("save-spec".to_owned())],
    );
    frames(&mut app, &ctx, Vec::new());
    key(&mut app, egui::Key::Enter);
    settle(&mut app, &ctx);
}

#[test]
fn a_dashboard_naming_two_charts_draws_both_and_they_cross_filter() {
    let root = TempDir::new();
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("the data file's folder");
    saved_protocol(&folder);

    // Where a reopened Protocol reads the dashboard it draws, and the folder the
    // dashboard's charts are named from.
    let dashboard = folder
        .join("dashboards")
        .join("california_housing_sample.yaml");
    std::fs::write(&dashboard, DASHBOARD).expect("the dashboard is written");
    let charts = folder.join("charts");
    std::fs::create_dir_all(&charts).expect("the charts folder");
    std::fs::write(charts.join("pick.yaml"), PICK).expect("a chart is written");
    std::fs::write(charts.join("view.yaml"), VIEW).expect("a chart is written");

    let manifest = folder.join("arcform.yaml");
    let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    let ctx = egui::Context::default();
    settle(&mut app, &ctx);

    assert_eq!(
        app.chart_doc().composed.plots.len(),
        2,
        "both named charts are drawn"
    );
    let brushed = ComponentPath(app.chart_doc().composed.plots[0].path.clone());
    let rows = |app: &mut MeridianApp| {
        app.chart_doc_mut()
            .live_coordinator()
            .expect("the dashboard has a live session")
            .session()
            .step_rows_count(1, RowsAudience::Reader)
            .expect("the second chart's mark counts")
    };
    assert_eq!(rows(&mut app), 5, "nothing is brushed yet");

    assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
        name: "brush".to_string(),
        contributor: brushed,
        predicate: SqlPredicate::Interval {
            column: "a".to_string(),
            lo: ScalarValue::Float(10.0),
            hi: ScalarValue::Float(60.0),
            meta: None,
        },
    }));
    settle(&mut app, &ctx);
    assert_eq!(
        rows(&mut app),
        2,
        "a brush on the first chart narrows the second to the rows inside it"
    );
}

/// A window over a saved Protocol whose dashboard file is `dashboard`, with the
/// two charts in `charts/`, the hero pane's shelf band switched on.
fn window_over(dashboard: &str) -> (MeridianApp, egui::Context, TempDir) {
    let root = TempDir::new();
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("the data file's folder");
    saved_protocol(&folder);
    std::fs::write(
        folder
            .join("dashboards")
            .join("california_housing_sample.yaml"),
        dashboard,
    )
    .expect("the dashboard is written");
    let charts = folder.join("charts");
    std::fs::create_dir_all(&charts).expect("the charts folder");
    std::fs::write(charts.join("pick.yaml"), PICK).expect("a chart is written");
    std::fs::write(charts.join("view.yaml"), VIEW).expect("a chart is written");
    let manifest = folder.join("arcform.yaml");
    let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    app.set_shelf_band_drawn(true);
    let ctx = egui::Context::default();
    settle(&mut app, &ctx);
    (app, ctx, root)
}

#[test]
fn a_dashboard_that_names_a_chart_offers_no_shelf_and_refuses_an_edit() {
    // The first plot is the dashboard's own text; the second is a named chart.
    let inline_first = "\
hconcat:
  - plot:
      - mark: dot
        data: [{ a: 1, b: 2 }, { a: 3, b: 4 }]
        x: a
        y: b
    width: 300
    height: 240
  - chart: view
";
    let (mut app, ctx, root) = window_over(inline_first);
    let file = root
        .0
        .join("data/dashboards/california_housing_sample.yaml");
    let before = std::fs::read(&file).expect("the dashboard file reads");
    assert!(
        app.shelf_drawn().is_none(),
        "a dashboard that names a chart offers no shelf, whichever plot is first"
    );
    assert!(
        !app.chart_doc_mut().set_plot_scale(
            0,
            brightfield_spec::layout::PlotAxis::X,
            brightfield_spec::layout::ScaleType::Log,
        ),
        "the edit is refused"
    );
    assert_eq!(
        app.chart_doc().chart_fault().map(|f| f.title),
        Some(brightfield_shell::app::NAMED_CHARTS_REFUSAL.to_string())
    );
    // The settings rows' write is refused the same way.
    let row = brightfield_shell::shelf::RowEdit {
        channel: brightfield_workbench::channel::ShelfChannel::X,
        row: "scale",
        value: brightfield_shell::shelf::SettingValue::Word("log".to_string()),
    };
    assert!(!app.chart_doc_mut().set_axis_row(0, &row));
    settle(&mut app, &ctx);
    assert_eq!(
        std::fs::read(&file).expect("the dashboard file reads"),
        before,
        "nothing was written"
    );
    assert!(!app.chart_doc().has_unsaved_work(), "no edit was recorded");
}

#[test]
fn a_missing_chart_draws_its_sentence_without_a_mark_fault() {
    let (app, _ctx, _keep) = window_over("hconcat:\n  - chart: pick\n  - chart: gone\n");
    let doc = app.chart_doc();
    assert_eq!(doc.composed.plots.len(), 2, "the placeholder is a plot");
    assert!(
        doc.composed.mark_faults.is_empty(),
        "the sentence's text mark composed: {:?}",
        doc.composed.mark_faults
    );
}

/// Whether the dashboard's Clear selection is drawn disabled, read from the
/// accesskit node at the control's own rect on a fresh frame. The chart pane
/// also lays its toolbar out once in an invisible sizing pass, which egui
/// reports as a disabled node of the same name, so the node is picked by
/// where the control landed.
fn clear_selection_disabled(app: &mut MeridianApp, ctx: &egui::Context) -> bool {
    ctx.enable_accesskit();
    let mut nodes = Vec::new();
    for _ in 0..2 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(raw, |ui| app.draw(ui));
        if let Some(update) = out.platform_output.accesskit_update {
            nodes = update.nodes.into_iter().map(|(_, node)| node).collect();
        }
    }
    let at = app
        .named_controls()
        .iter()
        .find(|c| c.name == "Clear selection")
        .expect("the dashboard draws Clear selection")
        .rect;
    nodes
        .iter()
        .find(|node| {
            node.label() == Some("Clear selection")
                && node.bounds().is_some_and(|b| {
                    (b.x0 as f32 - at.left()).abs() < 1.0 && (b.y0 as f32 - at.top()).abs() < 1.0
                })
        })
        .unwrap_or_else(|| panic!("no accesskit node at Clear selection's rect {at:?}"))
        .is_disabled()
}

/// A Protocol's dashboard, opened with nothing brushed, draws its Clear
/// selection greyed, and live once a brush holds a selection.
#[test]
fn a_dashboards_clear_selection_is_greyed_until_a_brush_holds_one() {
    let (mut app, ctx, _keep) = window_over(DASHBOARD);
    assert!(
        !app.chart_doc().selection_active(),
        "nothing is brushed yet"
    );
    assert!(
        clear_selection_disabled(&mut app, &ctx),
        "Clear selection is drawn live with nothing selected"
    );

    let brushed = ComponentPath(app.chart_doc().composed.plots[0].path.clone());
    assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
        name: "brush".to_string(),
        contributor: brushed,
        predicate: SqlPredicate::Interval {
            column: "a".to_string(),
            lo: ScalarValue::Float(10.0),
            hi: ScalarValue::Float(60.0),
            meta: None,
        },
    }));
    assert!(
        !clear_selection_disabled(&mut app, &ctx),
        "Clear selection stays greyed over a held selection"
    );
}

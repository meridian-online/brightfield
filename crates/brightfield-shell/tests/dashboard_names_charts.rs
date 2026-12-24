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

/// Save the Protocol a housing file opens as, through the palette's `save-protocol`,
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
        vec![egui::Event::Text("save-protocol".to_owned())],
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

/// A saved chart whose root is a `vconcat` (plot with its colour legend below
/// it), so its resolved plot path sits underneath its `chart:` entry path.
const BELOW_CHART: &str = "\
data:
  pts:
    - { a: 1,  b: 3, c: 10 }
    - { a: 20, b: 22, c: 20 }
    - { a: 50, b: 60, c: 30 }
vconcat:
  - plot:
      - mark: dot
        data: { from: pts }
        x: a
        y: b
        fill: c
    name: saved_below
    width: 300
    height: 240
  - legend: color
    for: saved_below
";

/// A window over a saved Protocol whose dashboard file is `dashboard`, with the
/// saved charts in `charts/`, the hero pane's shelf band switched on.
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
    std::fs::write(charts.join("below.yaml"), BELOW_CHART).expect("a chart is written");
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
fn inline_plot_beside_named_chart_takes_shelf_edits_and_saves_keeping_chart_entry() {
    // The first plot is the dashboard's own text; the second is a named chart.
    let inline_first = "\
# Dashboard mixing inline and saved charts
data:
  own:
    - { a: 1, b: 2 }
    - { a: 3, b: 4 }
    - { a: 10, b: 20 }
hconcat:
  - plot:
      - mark: dot
        data: { from: own }
        x: a
        y: b
    width: 300
    height: 240
  - chart: view   # kept byte for byte
";
    let (mut app, ctx, root) = window_over(inline_first);
    let file = root
        .0
        .join("data/dashboards/california_housing_sample.yaml");

    assert!(
        app.shelf_drawn().is_some(),
        "an inline hero beside a named chart offers its shelf"
    );

    // Editing the named chart's plot (plot 1) is still refused.
    assert!(
        !app.chart_doc_mut().set_plot_scale(
            1,
            brightfield_spec::layout::PlotAxis::X,
            brightfield_spec::layout::ScaleType::Log,
        ),
        "editing a named chart's plot is refused"
    );
    assert_eq!(
        app.chart_doc().chart_fault().map(|f| f.title),
        Some(brightfield_shell::app::NAMED_CHARTS_REFUSAL.to_string())
    );
    assert!(!app.chart_doc().has_unsaved_work(), "no edit was recorded");

    // Editing the inline hero (plot 0) succeeds via settings row and mark edit.
    let row = brightfield_shell::shelf::RowEdit {
        channel: brightfield_workbench::channel::ShelfChannel::X,
        row: "scale",
        value: brightfield_shell::shelf::SettingValue::Word("log".to_string()),
    };
    assert!(
        app.chart_doc_mut().set_axis_row(0, &row),
        "axis settings row edit on inline hero succeeds"
    );
    assert!(
        app.chart_doc_mut()
            .keep_shelf_mark(0, brightfield_spec::vocab::MarkKind::Line, &[]),
        "mark edit on inline hero succeeds"
    );
    assert!(app.chart_doc().has_unsaved_work(), "edits are recorded");

    // After rebuilding for the inline edits, editing the named chart's plot
    // (plot 1) must STILL be refused.
    assert!(
        !app.chart_doc_mut().set_axis_row(1, &row),
        "named chart's plot stays refused after inline edits rebuild the page"
    );
    assert_eq!(
        app.chart_doc().chart_fault().map(|f| f.title),
        Some(brightfield_shell::app::NAMED_CHARTS_REFUSAL.to_string())
    );

    // Save writes the inline edits into the dashboard file and keeps the
    // `chart:` entry and its trailing comment byte for byte.
    app.chart_doc_mut()
        .save_chart_at(&file, None)
        .expect("saving inline edits into a dashboard with chart entries succeeds");
    settle(&mut app, &ctx);
    assert!(!app.chart_doc().has_unsaved_work(), "edits are saved");

    let saved = std::fs::read_to_string(&file).expect("the saved dashboard reads");
    assert!(saved.contains("xScale: log"), "{saved}");
    assert!(saved.contains("mark: line"), "{saved}");
    assert!(
        saved.contains("  - chart: view   # kept byte for byte\n"),
        "the chart entry and its comment survive byte for byte:\n{saved}"
    );
    assert!(
        saved.starts_with("# Dashboard mixing inline and saved charts\n"),
        "the header comment survives:\n{saved}"
    );

    // Reopening the saved dashboard draws both plots with the saved edits.
    let manifest = root.0.join("data/arcform.yaml");
    let reopened = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
    let mut app2 = MeridianApp::headless(reopened, Mode::Light);
    app2.set_shelf_band_drawn(true);
    let ctx2 = egui::Context::default();
    settle(&mut app2, &ctx2);
    assert_eq!(app2.chart_doc().composed.plots.len(), 2);
    assert!(app2.shelf_drawn().is_some());
    assert!(!app2.chart_doc_mut().set_plot_scale(
        1,
        brightfield_spec::layout::PlotAxis::X,
        brightfield_spec::layout::ScaleType::Linear,
    ));
}

#[test]
fn a_named_chart_hero_offers_no_shelf_and_refuses_edits_even_when_wrapped_in_vconcat() {
    // Plot 0 comes from a named chart; plot 1 is inline; plot 2 comes from a
    // named chart whose root is a vconcat (`root/hconcat[2]/vconcat[0]`).
    let named_first = "\
data:
  own:
    - { a: 1, b: 2 }
    - { a: 3, b: 4 }
hconcat:
  - chart: pick
  - plot:
      - mark: dot
        data: { from: own }
        x: a
        y: b
    width: 300
    height: 240
  - chart: below
";
    let (mut app, ctx, root) = window_over(named_first);
    let file = root
        .0
        .join("data/dashboards/california_housing_sample.yaml");
    let before = std::fs::read(&file).expect("the dashboard file reads");

    assert!(
        app.shelf_drawn().is_none(),
        "a dashboard whose hero comes from a named chart offers no shelf"
    );

    // Editing plot 0 (direct named chart) is refused.
    assert!(
        !app.chart_doc_mut().set_plot_scale(
            0,
            brightfield_spec::layout::PlotAxis::X,
            brightfield_spec::layout::ScaleType::Log,
        ),
        "edit on named chart hero is refused"
    );
    assert_eq!(
        app.chart_doc().chart_fault().map(|f| f.title),
        Some(brightfield_shell::app::NAMED_CHARTS_REFUSAL.to_string())
    );
    let row = brightfield_shell::shelf::RowEdit {
        channel: brightfield_workbench::channel::ShelfChannel::X,
        row: "scale",
        value: brightfield_shell::shelf::SettingValue::Word("log".to_string()),
    };
    assert!(!app.chart_doc_mut().set_axis_row(0, &row));
    assert!(!app
        .chart_doc_mut()
        .keep_shelf_mark(0, brightfield_spec::vocab::MarkKind::Line, &[]));

    // Editing plot 2 (a plot nested inside a vconcat named chart) is also refused.
    assert!(
        !app.chart_doc_mut().set_plot_scale(
            2,
            brightfield_spec::layout::PlotAxis::X,
            brightfield_spec::layout::ScaleType::Log,
        ),
        "edit on plot inside a vconcat named chart is refused"
    );
    assert_eq!(
        app.chart_doc().chart_fault().map(|f| f.title),
        Some(brightfield_shell::app::NAMED_CHARTS_REFUSAL.to_string())
    );
    settle(&mut app, &ctx);
    assert_eq!(
        std::fs::read(&file).expect("the dashboard file reads"),
        before,
        "nothing was written"
    );
    assert!(!app.chart_doc().has_unsaved_work(), "no edit was recorded");

    // Plot 1 (inline plot beside named charts) still takes edits and saves cleanly.
    assert!(
        app.chart_doc_mut().set_plot_scale(
            1,
            brightfield_spec::layout::PlotAxis::X,
            brightfield_spec::layout::ScaleType::Log,
        ),
        "inline plot beside named charts accepts scale edit"
    );
    app.chart_doc_mut()
        .save_chart_at(&file, None)
        .expect("saving inline edit beside named charts succeeds");
    let saved = std::fs::read_to_string(&file).expect("saved dashboard reads");
    assert!(saved.contains("xScale: log"), "{saved}");
    assert!(saved.contains("  - chart: pick\n"), "{saved}");
    assert!(saved.contains("  - chart: below\n"), "{saved}");
}

#[test]
fn moving_inline_below_legend_above_a_chart_entry_keeps_named_chart_refusal_and_undo() {
    let vconcat_below = "\
data:
  own:
    - { a: 1, b: 2, c: 10 }
    - { a: 3, b: 4, c: 20 }
vconcat:
  - plot:
      - mark: dot
        data: { from: own }
        x: a
        y: b
        fill: c
    name: inline_hero
    width: 300
    height: 240
  - legend: color
    for: inline_hero
  - chart: view   # shifted from vconcat[2] to vconcat[1]
";
    let (mut app, _ctx, root) = window_over(vconcat_below);
    let file = root
        .0
        .join("data/dashboards/california_housing_sample.yaml");

    let to_right = brightfield_shell::shelf::RowEdit {
        channel: brightfield_workbench::channel::ShelfChannel::Colour,
        row: "legend",
        value: brightfield_shell::shelf::SettingValue::Word("right".to_string()),
    };
    assert!(
        app.chart_doc_mut().set_axis_row(0, &to_right),
        "moving inline hero's below legend to right succeeds"
    );
    assert_eq!(
        app.chart_doc().composed.plots[1].path,
        "root/vconcat[1]",
        "named chart shifted from vconcat[2] to vconcat[1]"
    );
    assert!(
        !app.chart_doc_mut().set_plot_scale(
            1,
            brightfield_spec::layout::PlotAxis::X,
            brightfield_spec::layout::ScaleType::Log,
        ),
        "named chart remains refused at its shifted path"
    );
    assert_eq!(
        app.chart_doc().chart_fault().map(|f| f.title),
        Some(brightfield_shell::app::NAMED_CHARTS_REFUSAL.to_string())
    );

    // Undo restores the legend below and keeps the refusal at vconcat[2].
    assert!(app.chart_doc_mut().undo_shelf_edit().is_some());
    assert_eq!(app.chart_doc().composed.plots[1].path, "root/vconcat[2]");
    assert!(
        !app.chart_doc_mut().set_plot_scale(
            1,
            brightfield_spec::layout::PlotAxis::X,
            brightfield_spec::layout::ScaleType::Log,
        ),
        "named chart remains refused after undo"
    );

    // Re-apply and save: `chart: view` and its comment stay byte for byte.
    assert!(app.chart_doc_mut().set_axis_row(0, &to_right));
    app.chart_doc_mut()
        .save_chart_at(&file, None)
        .expect("saving legend move above chart entry succeeds");
    let saved = std::fs::read_to_string(&file).expect("saved dashboard reads");
    assert!(
        saved.contains("  - chart: view   # shifted from vconcat[2] to vconcat[1]\n"),
        "{saved}"
    );
    assert!(saved.contains("- legend: color"), "{saved}");
}

#[test]
fn moving_unnamed_inline_legend_below_avoids_colliding_with_named_charts_plot_name() {
    // A saved chart whose legend sits below it carries `name: chart` (the first
    // pick of `fresh_plot_name`). Moving an unnamed inline plot's legend below
    // beside it must write the same collision-free name (`chart-2`) to disk
    // that the live page chose.
    let named_chart_uses_default_name = BELOW_CHART.replace("saved_below", "chart");
    let dashboard = "\
data:
  own:
    - { a: 1, b: 2, c: 10 }
    - { a: 3, b: 4, c: 20 }
hconcat:
  - plot:
      - mark: dot
        data: { from: own }
        x: a
        y: b
        fill: c
      - legend: color
    width: 300
    height: 240
  - chart: below_default
";
    let root = TempDir::new();
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("the data file's folder");
    saved_protocol(&folder);
    let file = folder
        .join("dashboards")
        .join("california_housing_sample.yaml");
    std::fs::write(&file, dashboard).expect("the dashboard is written");
    let charts = folder.join("charts");
    std::fs::create_dir_all(&charts).expect("the charts folder");
    std::fs::write(
        charts.join("below_default.yaml"),
        &named_chart_uses_default_name,
    )
    .expect("the chart is written");

    let manifest = folder.join("arcform.yaml");
    let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    app.set_shelf_band_drawn(true);
    let ctx = egui::Context::default();
    settle(&mut app, &ctx);

    let to_below = brightfield_shell::shelf::RowEdit {
        channel: brightfield_workbench::channel::ShelfChannel::Colour,
        row: "legend",
        value: brightfield_shell::shelf::SettingValue::Word("below".to_string()),
    };
    assert!(
        app.chart_doc_mut().set_axis_row(0, &to_below),
        "moving unnamed inline plot's legend below succeeds"
    );

    let live_name = app
        .chart_doc()
        .live_spec()
        .and_then(|spec| brightfield_spec::edit::plot_at_path(spec, "root/hconcat[0]/vconcat[0]"))
        .and_then(|plot| plot.attributes.get("name"))
        .cloned();
    assert_eq!(
        live_name,
        Some(brightfield_spec::ast::SpecValue::String(
            "chart-2".to_string()
        )),
        "live page avoids colliding with named chart's `name: chart`"
    );

    app.chart_doc_mut()
        .save_chart_at(&file, None)
        .expect("saving below move succeeds");
    let saved = std::fs::read_to_string(&file).expect("saved dashboard reads");
    assert!(saved.contains("name: chart-2"), "{saved}");
    assert!(saved.contains("for: chart-2"), "{saved}");
    assert!(saved.contains("  - chart: below_default\n"), "{saved}");

    // Reopening the saved dashboard yields distinct plot names for both plots.
    let reopened = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
    let app2 = MeridianApp::headless(reopened, Mode::Light);
    let reopened_spec = app2.chart_doc().live_spec().expect("live spec");
    let names: Vec<Option<&brightfield_spec::ast::SpecValue>> = app2
        .chart_doc()
        .composed
        .plots
        .iter()
        .map(|p| {
            brightfield_spec::edit::plot_at_path(reopened_spec, &p.path)
                .and_then(|plot| plot.attributes.get("name"))
        })
        .collect();
    assert_eq!(
        names,
        vec![
            Some(&brightfield_spec::ast::SpecValue::String(
                "chart-2".to_string()
            )),
            Some(&brightfield_spec::ast::SpecValue::String(
                "chart".to_string()
            )),
        ]
    );
}

#[test]
fn moving_colour_legend_with_unnamed_standalone_legend_and_named_chart_is_refused() {
    // A dashboard holding a colour-encoded inline plot, a standalone
    // `legend: color` without `for:`, and a coloured named chart refuses
    // legend-placement edits so the saved file cannot diverge from the live
    // page or shift the `chart:` entry unexpectedly.
    let coloured_chart = "\
data:
  pts:
    - { a: 1,  b: 3, c: 10 }
    - { a: 20, b: 22, c: 20 }
plot:
  - mark: dot
    data: { from: pts }
    x: a
    y: b
    fill: c
width: 300
height: 240
";
    let dashboard = "\
data:
  own:
    - { a: 1, b: 2, c: 10 }
    - { a: 3, b: 4, c: 20 }
hconcat:
  - plot:
      - mark: dot
        data: { from: own }
        x: a
        y: b
        fill: c
    width: 300
    height: 240
  - legend: color
  - chart: coloured
";
    let root = TempDir::new();
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("the data file's folder");
    saved_protocol(&folder);
    let file = folder
        .join("dashboards")
        .join("california_housing_sample.yaml");
    std::fs::write(&file, dashboard).expect("the dashboard is written");
    let charts = folder.join("charts");
    std::fs::create_dir_all(&charts).expect("the charts folder");
    std::fs::write(charts.join("coloured.yaml"), coloured_chart).expect("the chart is written");

    let manifest = folder.join("arcform.yaml");
    let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("reopen {}: {e}", manifest.display()));
    let mut app = MeridianApp::headless(boot, Mode::Light);
    app.set_shelf_band_drawn(true);
    let ctx = egui::Context::default();
    settle(&mut app, &ctx);

    for word in ["below", "right", "none"] {
        let row = brightfield_shell::shelf::RowEdit {
            channel: brightfield_workbench::channel::ShelfChannel::Colour,
            row: "legend",
            value: brightfield_shell::shelf::SettingValue::Word(word.to_string()),
        };
        assert!(
            !app.chart_doc_mut().set_axis_row(0, &row),
            "legend move to {word} must be refused beside unnamed standalone legend and named chart"
        );
        assert!(
            app.chart_doc().chart_fault().is_some(),
            "refusal raises a chart fault"
        );
    }
    assert!(!app.chart_doc().has_unsaved_work(), "no edit was recorded");
    assert_eq!(
        std::fs::read_to_string(&file).expect("dashboard reads"),
        dashboard,
        "dashboard file stays untouched"
    );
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

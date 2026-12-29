//! **A brush in the grid can be kept as the grid's filter, and saved as a step.**
//!
//! Covers the paths that turn an ephemeral chart selection (a brush on the
//! dashboard's hero or a categorical click) into the grid's footer `where`,
//! and verifies that Save records it through `arc` as a `filter-rows` step
//! named by its effect.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::support::harness::{button, runner};
use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{RowsView, SqlPredicate};
use brightfield_keys::Availability;
use brightfield_shell::chart_item::PREDICATE_READOUT;
use brightfield_shell::design::Mode;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{
    Boot, MeridianApp, KEEP_BRUSH_STATUS_ID, KEEP_SELECTION_AS_FILTER, SELECTED_ROWS_STATUS_ID,
};
use brightfield_spec::analysis::ComponentPath;
use brightfield_sql::ir::ScalarValue;

const SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 900.0),
};

fn hermetic_home() {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-keep-brush-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("scratch subdir");
        }
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    });
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-keep-brush-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rows_meeting_parquet(path: &Path, condition: &str) -> u64 {
    let conn = duckdb::Connection::open_in_memory().expect("open DuckDB");
    let n: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM read_parquet(?) WHERE {condition}"),
            [path.display().to_string()],
            |row| row.get(0),
        )
        .expect("count matching rows");
    u64::try_from(n).expect("non-negative count")
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    folder: PathBuf,
    data: PathBuf,
    _root: TempDir,
}

impl Window {
    fn open_housing(name: &str) -> Self {
        hermetic_home();
        let root = TempDir::new(name);
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("data dir");
        let data = folder.join(starts::HOUSING_FILE);
        std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
            .expect("write housing parquet");
        Self::over_file(data, root)
    }

    fn open_csv(name: &str, filename: &str, contents: &str) -> Self {
        hermetic_home();
        let root = TempDir::new(name);
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("data dir");
        let data = folder.join(filename);
        std::fs::write(&data, contents).expect("write csv");
        Self::over_file(data, root)
    }

    fn over_file(data: PathBuf, root: TempDir) -> Self {
        let folder = data.parent().expect("parent").to_path_buf();
        let history = root.0.join("history");
        let boot = Boot::data_file(&data.to_string_lossy()).expect("data file opens");
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner()))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(history))),
            ctx: egui::Context::default(),
            screen: SCREEN,
            folder,
            data,
            _root: root,
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    /// Ask for `verb` (`show-chart` or `show-grid`) and settle.
    fn show(&mut self, verb: &'static str) {
        self.app.open_queue().ask_verb(verb);
        self.settle();
    }

    /// Sweep a box across the middle of the hero, the only plot composed.
    fn brush_hero(&mut self) {
        let hero = self.app.composed_plot_rects()[0];
        self.drag(
            hero.lerp_inside(egui::vec2(0.35, 0.35)),
            hero.lerp_inside(egui::vec2(0.65, 0.65)),
        );
    }

    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.run(vec![egui::Event::PointerMoved(at), button(at, true)]);
        self.run(vec![egui::Event::PointerMoved(at), button(at, false)]);
        self.settle();
    }

    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
        let mid = from.lerp(to, 0.5);
        self.run(vec![egui::Event::PointerMoved(from), button(from, true)]);
        self.run(vec![egui::Event::PointerMoved(mid)]);
        self.run(vec![egui::Event::PointerMoved(to), button(to, false)]);
        self.settle();
    }

    fn press_shift_w(&mut self) -> Vec<&'static str> {
        self.run(vec![
            egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
            egui::Event::Text("W".to_owned()),
        ]);
        let answered = self.app.keys_answered().to_vec();
        self.settle();
        answered
    }

    fn save(&mut self) -> Result<PathBuf, String> {
        let saved = self
            .app
            .save_protocol(&self.ctx)
            .expect("window holds a Protocol to save");
        self.settle();
        saved
    }

    fn steps(&self) -> Vec<String> {
        let manifest =
            std::fs::read_to_string(self.folder.join("arcform.yaml")).expect("manifest reads");
        brightfield_protocol::parse_manifest_str(&manifest)
            .expect("manifest parses")
            .top_level_steps()
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }

    fn model(&self, name: &str) -> String {
        let manifest_text =
            std::fs::read_to_string(self.folder.join("arcform.yaml")).expect("manifest reads");
        let manifest =
            brightfield_protocol::parse_manifest_str(&manifest_text).expect("manifest parses");
        let step = manifest
            .top_level_steps()
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("no step {name} in {:?}", self.steps()));
        std::fs::read_to_string(self.folder.join(step.sql.as_ref().expect("sql step")))
            .expect("model reads")
    }

    fn keep_status_rect(&self) -> Option<egui::Rect> {
        self.app
            .rail()
            .controls
            .iter()
            .find(|c| c.name.starts_with("keep as filter"))
            .map(|c| c.rect)
    }

    fn selected_rows(&self) -> u64 {
        self.app
            .chart_doc()
            .composed
            .rows
            .expect("rows count reported")
            .selected
    }
}

/// The housing sample as CSV without its coordinate pair: the dashboard's
/// hero is then a histogram, whose brush is one column's interval.
fn housing_without_coordinates() -> String {
    let raw = std::fs::read_to_string(crate::support::harness::housing())
        .expect("the housing sample reads");
    let mut lines = raw.lines();
    let header: Vec<&str> = lines.next().expect("a header").split(',').collect();
    let keep: Vec<usize> = (0..header.len())
        .filter(|&i| !matches!(header[i].trim(), "longitude" | "latitude"))
        .collect();
    let pick = |cells: Vec<&str>| {
        keep.iter()
            .map(|&i| cells[i].trim())
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut out = pick(header.clone());
    out.push('\n');
    for line in lines {
        out.push_str(&pick(line.split(',').collect()));
        out.push('\n');
    }
    out
}

/// **At the window's default size, 1440 by 900, a one-column brush on the
/// hero is offered to keep**: the status band draws the predicate, the
/// selected count and Keep as filter in that order, and the click moves the
/// predicate into the grid's `where`.
#[test]
fn a_one_column_hero_brush_is_kept_at_the_default_window_size() {
    let mut win = Window::open_csv(
        "one-column-default-size",
        "housing_no_coordinates.csv",
        &housing_without_coordinates(),
    );
    assert_eq!(win.screen, SCREEN);
    assert_eq!(SCREEN.size(), egui::vec2(1440.0, 900.0));
    win.show("show-chart");
    win.brush_hero();
    let brushed_sql = win
        .app
        .chart_doc()
        .brush_filter_sql()
        .expect("the brush on the hero gives SQL");
    let columns: Vec<String> = win
        .app
        .chart_doc()
        .tile_columns()
        .iter()
        .map(|c| c.column.clone())
        .collect();
    let named: Vec<&String> = columns
        .iter()
        .filter(|c| brushed_sql.contains(&format!("\"{c}\"")))
        .collect();
    assert_eq!(
        named,
        vec![&columns[0]],
        "the histogram's brush is the hero column's interval alone: {brushed_sql:?}"
    );

    win.show("show-grid");
    let drawn = &win.app.rail().drawn;
    let at = drawn
        .iter()
        .position(|id| *id == PREDICATE_READOUT)
        .expect("predicate readout drew");
    assert_eq!(drawn.get(at + 1), Some(&SELECTED_ROWS_STATUS_ID));
    assert_eq!(
        drawn.get(at + 2),
        Some(&KEEP_BRUSH_STATUS_ID),
        "the status band at 1440 by 900 had no room for Keep as filter: {drawn:?}"
    );
    let keep = win
        .keep_status_rect()
        .expect("keep as filter status control drew");
    assert!(
        SCREEN.contains_rect(keep),
        "Keep as filter drew off the window: {keep:?}"
    );
    win.click(keep.center());
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some(brushed_sql.as_str())
    );
    assert!(!win.app.chart_doc().selection_active());
}

/// Brushing the dashboard's hero shows "Keep as filter" beside the brushed
/// SQL in the status band; clicking it moves the SQL into the footer's
/// `where`, narrows the rows and charts without keeping an ephemeral brush,
/// and Save records it through `arc` as a `filter-rows` step.
#[test]
fn hero_brush_kept_by_status_click_and_saved_as_filter_rows_step() {
    let mut win = Window::open_housing("hero-status-save");
    // Wide enough that the map's two-column predicate leaves the status band
    // room for its Keep as filter control.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(2000.0, 900.0));
    win.show("show-chart");
    win.brush_hero();

    assert!(win.app.chart_doc().selection_active());
    let brushed_sql = win
        .app
        .chart_doc()
        .brush_filter_sql()
        .expect("brush SQL available");
    assert!(
        brushed_sql.contains("longitude") || brushed_sql.contains("latitude"),
        "expected the hero map's coordinates in {brushed_sql:?}"
    );
    let expected_rows = rows_meeting_parquet(&win.data, &brushed_sql);
    assert!(expected_rows > 0 && expected_rows < 20_640);

    // The brush is held over the table's rows, and the status band offers to
    // keep it there.
    win.show("show-grid");
    assert!(win.app.chart_doc().selection_active());

    // Status band order: predicate readout -> selected count -> Keep as filter.
    let drawn = &win.app.rail().drawn;
    let at = drawn
        .iter()
        .position(|id| *id == PREDICATE_READOUT)
        .expect("predicate readout drew");
    assert_eq!(drawn.get(at + 1), Some(&SELECTED_ROWS_STATUS_ID));
    assert_eq!(drawn.get(at + 2), Some(&KEEP_BRUSH_STATUS_ID));

    let keep_rect = win
        .keep_status_rect()
        .expect("keep as filter status control drew");
    win.click(keep_rect.center());

    assert!(
        !win.app.chart_doc().selection_active(),
        "keeping the brush should retire the ephemeral gesture selection"
    );
    assert!(
        !win.app.rail().drawn.contains(&KEEP_BRUSH_STATUS_ID),
        "keep action should disappear once no gesture brush is held"
    );
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some(brushed_sql.as_str())
    );
    assert!(win.app.chart_doc().grid_view_unrecorded());
    assert!(win.app.carries_unsaved_mark());
    assert_eq!(
        win.selected_rows(),
        expected_rows,
        "charts should remain narrowed to the kept filter"
    );

    // The footer shows the kept condition with its dot.
    let foot = win
        .app
        .chart_doc()
        .foot_drawn()
        .expect("footer drew in rows layout");
    assert_eq!(foot.where_text, brushed_sql);
    assert!(foot.where_dot, "kept filter carries the unrecorded dot");
    assert!(
        !foot.count.contains("under the current selection"),
        "footer count should reflect the kept where, not an unkept selection: {}",
        foot.count
    );
    assert_eq!(
        win.app.chart_doc().grid_drawn().expect("rows drew").rows,
        expected_rows
    );

    // Save records a filter-rows step named by its effect.
    win.save().expect("Save records the filter-rows step");
    let steps = win.steps();
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert_eq!(steps[0], "load");
    let step_name = steps[1].clone();
    assert!(
        step_name.starts_with("california_housing_filtered"),
        "{step_name:?}"
    );
    let sql = win.model(&step_name);
    assert!(
        sql.starts_with("-- generated: filter-rows on california_housing"),
        "unexpected generated header:\n{sql}"
    );
    assert!(
        sql.contains(&brushed_sql),
        "saved step SQL does not contain brushed predicate {brushed_sql:?}:\n{sql}"
    );
    assert!(!win.app.carries_unsaved_mark());
}

/// Brushing the hero and pressing `Shift+W` keeps the brush as `where`
/// without opening the bare `w` foot field, and charts remain narrowed to the
/// brushed rows.
#[test]
fn hero_brush_kept_by_shift_w_and_narrowed_charts_follow() {
    let mut win = Window::open_housing("hero-shift-w");
    win.show("show-chart");
    win.brush_hero();

    assert!(win.app.chart_doc().selection_active());
    let brushed_sql = win
        .app
        .chart_doc()
        .brush_filter_sql()
        .expect("hero brush SQL");
    let expected = rows_meeting_parquet(&win.data, &brushed_sql);

    let answered = win.press_shift_w();

    assert!(
        answered.contains(&KEEP_SELECTION_AS_FILTER),
        "Shift+W should answer keep-selection-as-filter; answered {answered:?}"
    );
    assert!(
        win.app.chart_doc().foot_asking().is_none(),
        "Shift+W must not open the bare `w` foot editor"
    );
    assert!(!win.app.chart_doc().selection_active());
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some(brushed_sql.as_str())
    );
    assert_eq!(win.selected_rows(), expected);
}

/// Keeping a brush when `where` and `order by` already hold values conjoins the
/// second brush onto `where` with `AND`, preserves `order by`, and Save records
/// the multi-column filter and sort in order.
#[test]
fn keeping_a_second_brush_conjoins_with_and_and_preserves_order_by() {
    let mut win = Window::open_housing("combine-and-order");
    let sel = brightfield_shell::dashboard::SELECTION.to_owned();
    let hero = ComponentPath(win.app.chart_doc().composed.plots[0].path.clone());

    assert!(win
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name: sel.clone(),
            contributor: hero.clone(),
            predicate: SqlPredicate::Interval {
                column: "\"median_income\"".to_owned(),
                lo: ScalarValue::Float(6.0),
                hi: ScalarValue::Float(10.0),
                meta: None,
            },
        }));
    win.settle();
    win.press_shift_w();
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("(\"median_income\" >= 6 AND \"median_income\" <= 10)")
    );

    // Add a pending `order by` alongside the kept filter.
    let mut view = win.app.chart_doc().grid_view().clone();
    view.order = Some("median_house_value DESC".to_owned());
    win.app.chart_doc_mut().apply_grid_view(view);
    win.settle();

    // Brush a second column and keep it too.
    assert!(win
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name: sel,
            contributor: hero,
            predicate: SqlPredicate::Interval {
                column: "\"house_age\"".to_owned(),
                lo: ScalarValue::Float(20.0),
                hi: ScalarValue::Float(40.0),
                meta: None,
            },
        }));
    win.settle();
    win.press_shift_w();

    let combined = "(\"median_income\" >= 6 AND \"median_income\" <= 10) AND (\"house_age\" >= 20 AND \"house_age\" <= 40)";
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some(combined)
    );
    assert_eq!(
        win.app.chart_doc().grid_view().order.as_deref(),
        Some("median_house_value DESC")
    );
    let expected = rows_meeting_parquet(&win.data, combined);
    assert_eq!(win.selected_rows(), expected);

    win.save().expect("Save records combined filter and sort");
    assert_eq!(
        win.steps(),
        vec![
            "load".to_owned(),
            "california_housing_filtered".to_owned(),
            "california_housing_sorted_by_median_house_value".to_owned(),
        ]
    );
}

/// Keeping a categorical point selection writes its SQL equality into `where`
/// and saves a step named for that categorical column.
#[test]
fn categorical_point_selection_kept_and_saved() {
    let csv = "region,sales\nNorth,10\nNorth,20\nSouth,30\nEast,40\nWest,50\n";
    let mut win = Window::open_csv("point-select", "regional_sales.csv", csv);
    let sel = brightfield_shell::dashboard::SELECTION.to_owned();
    let plot = ComponentPath(win.app.chart_doc().composed.plots[0].path.clone());

    assert!(win
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name: sel,
            contributor: plot,
            predicate: SqlPredicate::Point {
                column: "\"region\"".to_owned(),
                values: vec![ScalarValue::Text("North".to_owned())],
                meta: None,
            },
        }));
    win.settle();
    win.press_shift_w();

    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("\"region\" = 'North'")
    );
    assert_eq!(win.app.chart_doc().grid_drawn().expect("rows drew").rows, 2);

    win.save().expect("Save records categorical filter");
    assert_eq!(
        win.steps(),
        vec![
            "load".to_owned(),
            "regional_sales_filtered_by_region".to_owned()
        ]
    );
}

/// Pressing `Shift+W` with no active selection refuses with the declared
/// sentence and does not fall through to bare `w` (`filter-rows-at-cursor`).
#[test]
fn shift_w_with_no_selection_refuses_cleanly_without_opening_where() {
    let mut win = Window::open_housing("shift-w-no-selection");
    // Put cursor on a cell so bare `w` would open the foot field.
    let cell_rect = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("grid drew")
        .controls
        .first()
        .expect("at least one cell control")
        .rect;
    win.click(cell_rect.center());
    assert!(win.app.chart_doc().grid_cursor_on_cell());

    assert_eq!(
        win.app.availability_of(KEEP_SELECTION_AS_FILTER),
        Some(Availability::Missing(
            "Keep as a step needs a selection. Drag across the chart to select part of it first."
                .to_owned()
        ))
    );

    let answered = win.press_shift_w();

    assert!(
        win.app.chart_doc().foot_asking().is_none(),
        "Shift+W with no brush must not open bare `w`"
    );
    assert!(win.app.chart_doc().grid_view().condition.is_none());
    assert!(
        !answered.contains(&KEEP_SELECTION_AS_FILTER),
        "refused Shift+W must not record as answered: {answered:?}"
    );
}

/// While a recorded `where` condition is held read-only alongside a pending
/// `order by`, Keep as filter refuses cleanly without clearing the brush.
#[test]
fn held_recorded_condition_refuses_keep_without_losing_brush() {
    let mut win = Window::open_housing("held-condition");
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age > 20".to_owned()),
        order: Some("median_income DESC".to_owned()),
    });
    win.app
        .chart_doc_mut()
        .mark_grid_condition_recorded("california_housing_filtered_by_house_age".to_owned());
    win.settle();

    let sel = brightfield_shell::dashboard::SELECTION.to_owned();
    let hero = ComponentPath(win.app.chart_doc().composed.plots[0].path.clone());
    assert!(win
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name: sel,
            contributor: hero,
            predicate: SqlPredicate::Interval {
                column: "\"median_income\"".to_owned(),
                lo: ScalarValue::Float(8.0),
                hi: ScalarValue::Float(15.0),
                meta: None,
            },
        }));
    win.settle();

    assert!(
        !win.app.rail().drawn.contains(&KEEP_BRUSH_STATUS_ID),
        "status band should not offer Keep as filter while where is held read-only"
    );
    let err = win
        .app
        .chart_doc_mut()
        .keep_selection_as_filter()
        .expect_err("held recorded condition must refuse");
    assert!(err.contains("already saved"), "{err}");
    assert!(
        win.app.chart_doc().selection_active(),
        "refusal must leave the brush intact"
    );
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("house_age > 20")
    );
}

/// On an authored dashboard whose brush uses `select: intersect` (not
/// `crossfilter`), pressing `Shift+W` puts the brush into `where`, retires the
/// gesture, and keeps the chart's own mark count narrowed to the brushed rows.
#[test]
fn intersect_selection_keeps_charts_narrowed_after_shift_w() {
    keeps_charts_narrowed_after_shift_w("params:\n  brush:\n    select: intersect\n");
}

/// A brush the file never declares is an `intersect` one, so it is kept the
/// same way, and the grid's condition reaches the charts it filters.
#[test]
fn an_undeclared_selection_keeps_charts_narrowed_after_shift_w() {
    keeps_charts_narrowed_after_shift_w("");
}

fn keeps_charts_narrowed_after_shift_w(params: &str) {
    hermetic_home();
    let root = TempDir::new("intersect-keep");
    let spec_path = root.0.join("intersect.yaml");
    let body = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
    - { x: 4, y: 40 }
    - { x: 5, y: 50 }
vconcat:
  - plot:
      - mark: dot
        data: { from: t, filterBy: $brush }
        x: x
        y: y
      - select: intervalX
        as: $brush
    width: 300
    height: 180
  - plot:
      - mark: dot
        data: { from: t, filterBy: $brush }
        x: x
        y: y
    width: 300
    height: 180
"#;
    std::fs::write(&spec_path, format!("{params}{body}")).expect("write intersect spec");

    let boot = Boot::open(
        spec_path.to_str().expect("utf-8"),
        brightfield_protocol::layout::Flow::Vertical,
        None,
    )
    .expect("open intersect spec");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let step = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(SCREEN),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    for _ in 0..4 {
        step(&mut app, Vec::new());
    }

    let plot = ComponentPath(app.chart_doc().composed.plots[0].path.clone());
    assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
        name: "brush".to_owned(),
        contributor: plot,
        predicate: SqlPredicate::Interval {
            column: "\"x\"".to_owned(),
            lo: ScalarValue::Int(2),
            hi: ScalarValue::Int(4),
            meta: None,
        },
    }));
    for _ in 0..3 {
        step(&mut app, Vec::new());
    }
    let count_mark = |doc: &mut brightfield_shell::app::ChartDoc, mark: usize| -> u64 {
        doc.live_coordinator()
            .expect("live session")
            .session()
            .step_rows_count(mark, brightfield_engine::RowsAudience::Plot)
            .expect("mark row count")
    };
    assert_eq!(count_mark(app.chart_doc_mut(), 0), 3);
    assert_eq!(count_mark(app.chart_doc_mut(), 1), 3);
    assert!(app.rail().drawn.contains(&KEEP_BRUSH_STATUS_ID));

    step(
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
    for _ in 0..3 {
        step(&mut app, Vec::new());
    }

    assert!(!app.chart_doc().selection_active());
    assert_eq!(
        app.chart_doc().grid_view().condition.as_deref(),
        Some("(\"x\" >= 2 AND \"x\" <= 4)")
    );
    assert_eq!(
        count_mark(app.chart_doc_mut(), 0),
        3,
        "first chart must stay narrowed to the kept intersect filter"
    );
    assert_eq!(
        count_mark(app.chart_doc_mut(), 1),
        3,
        "second chart must stay narrowed to the kept intersect filter"
    );
}

/// A non-conjunctive (`select: single`, e.g. highlight-only) selection is not
/// offered as Keep as filter and refuses cleanly without clearing the selection.
#[test]
fn single_highlight_selection_is_not_offered_and_refuses_without_clearing() {
    hermetic_home();
    let root = TempDir::new("single-highlight");
    let spec_path = root.0.join("single.yaml");
    std::fs::write(
        &spec_path,
        r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
  - select: intervalX
    as: $range
  - select: highlight
    by: $range
width: 300
height: 200
"#,
    )
    .expect("write single highlight spec");

    let boot = Boot::open(
        spec_path.to_str().expect("utf-8"),
        brightfield_protocol::layout::Flow::Vertical,
        None,
    )
    .expect("open single highlight spec");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let step = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(SCREEN),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };
    for _ in 0..4 {
        step(&mut app, Vec::new());
    }

    let plot = ComponentPath(app.chart_doc().composed.plots[0].path.clone());
    assert!(app.chart_doc_mut().apply_interaction(Interaction::Select {
        name: "range".to_owned(),
        contributor: plot,
        predicate: SqlPredicate::Interval {
            column: "\"x\"".to_owned(),
            lo: ScalarValue::Int(1),
            hi: ScalarValue::Int(2),
            meta: None,
        },
    }));
    for _ in 0..3 {
        step(&mut app, Vec::new());
    }

    assert!(app.chart_doc().selection_active());
    assert!(!app.chart_doc().can_keep_selection_as_filter());
    assert!(!app.rail().drawn.contains(&KEEP_BRUSH_STATUS_ID));

    let err = app
        .chart_doc_mut()
        .keep_selection_as_filter()
        .expect_err("non-conjunctive selection must refuse");
    assert!(err.contains("crossfilter or intersect"), "{err}");
    assert!(
        app.chart_doc().selection_active(),
        "refusal must leave the highlight selection intact"
    );
    assert!(app.chart_doc().grid_view().condition.is_none());
}

/// **Count and share, then a shelf undo, keep a generated dashboard's page.**
/// The toggle reloads the live spec in place and keeps the brush held on the
/// hero, narrowing the same rows. The undo rebuilds from the spec before the
/// edit with the offsets put back, on a new session that holds no brush.
/// Neither composes the tiles a generated dashboard skips.
#[test]
fn count_and_share_then_a_shelf_undo_keep_the_hero_alone() {
    use brightfield_spec::layout::{StackOffset, STACK_OFFSET_KEY};
    use brightfield_workbench::channel::ShelfChannel;
    let mut win = Window::open_housing("count-share-undo");
    win.show("show-chart");
    let plots = win.app.chart_doc().composed_plots();
    assert_eq!(
        plots, 1,
        "fixture check: a generated dashboard composes its hero alone"
    );
    let table = win
        .app
        .protocol_model()
        .source()
        .expect("a data file's protocol")
        .profiles
        .clone();
    assert!(win.app.chart_doc_mut().keep_shelf_column(
        0,
        ShelfChannel::Colour,
        "median_income",
        &table
    ));
    win.settle();
    assert_eq!(win.app.chart_doc().composed_plots(), plots);

    win.brush_hero();
    assert!(win.app.chart_doc().selection_active());
    let brushed = win
        .app
        .chart_doc()
        .brush_filter_sql()
        .expect("the brush on the hero gives SQL");
    // What the grid and its band describe: the grid's condition, a column's
    // figures in the band, and the status band's count of the brushed rows.
    let described = |win: &Window| {
        let band = win.app.chart_doc().grid_band_facts();
        let income = band
            .get("median_income")
            .map(|c| (c.rows, c.min.clone(), c.max.clone()));
        (
            win.app.chart_doc().grid_view().condition.clone(),
            income,
            win.app.status_count_words(),
        )
    };
    let before = described(&win);
    assert!(
        before.1.is_some(),
        "fixture check: the band describes median_income"
    );

    assert!(win
        .app
        .chart_doc_mut()
        .set_plot_stack_offset(0, StackOffset::Normalize));
    win.settle();
    assert_eq!(
        described(&win),
        before,
        "the toggle changed what the grid and its band describe"
    );
    assert_eq!(
        win.app.chart_doc().composed_plots(),
        plots,
        "the toggle composed another page"
    );
    assert_eq!(
        win.app.chart_doc().brush_filter_sql().as_deref(),
        Some(brushed.as_str()),
        "the toggle let the brush go"
    );

    assert!(
        win.app.chart_doc_mut().undo_shelf_edit().is_some(),
        "the colour is taken back"
    );
    win.settle();
    assert_eq!(
        win.app.chart_doc().composed_plots(),
        plots,
        "the undo composed another page"
    );
    let hero = win.app.chart_doc().composed.plots[0].path.clone();
    let offset = brightfield_spec::layout::collect_plot_nodes(
        win.app
            .chart_doc()
            .live_dashboard()
            .expect("a live page")
            .spec(),
    )
    .into_iter()
    .find(|(path, _)| *path == hero)
    .and_then(|(_, node)| node.attributes.get(STACK_OFFSET_KEY).cloned());
    assert_eq!(
        offset,
        Some(brightfield_spec::ast::SpecValue::String(
            StackOffset::Normalize.wire_name().to_owned()
        )),
        "the undo put the toggle back"
    );
    // The undo rebuilds the page on a new session, which drops a held brush
    // as every rebuild does, so the document holds none either.
    assert!(!win.app.chart_doc().selection_active());
    assert_eq!(win.app.chart_doc().brush_filter_sql(), None);
}

/// **A map brush reads short and on the globe, clear of the row count, and the
/// full-width grid offers a visible way out of it.**
///
/// California Housing's hero is a point map. A sweep from the data area's
/// top-left corner reaches as far north and west as the map is drawn, which on
/// a plot wider than the projection's shape can be past the globe. Every bound
/// the status band names must be a real latitude or longitude, printed in the
/// few digits a pixel tells apart; the condition must end before the trailing
/// row count starts; and in the full-width grid, where the chart and its
/// toolbar are not drawn, the foot band must carry `Clear selection`, whose
/// click retracts the brush.
#[test]
fn a_map_brush_reads_short_and_the_full_width_grid_offers_clear_selection() {
    let mut win = Window::open_housing("map-brush-clear");
    win.show("show-chart");
    let hero = win.app.composed_plot_rects()[0];
    win.drag(
        hero.lerp_inside(egui::vec2(0.0, 0.0)) + egui::vec2(1.0, 1.0),
        hero.lerp_inside(egui::vec2(0.55, 0.55)),
    );
    let readout = win
        .app
        .chart_doc()
        .selection_sql()
        .expect("the brush on the map holds a condition");
    let mut bounds = 0;
    for token in readout.split(|c: char| c.is_whitespace() || c == '(' || c == ')') {
        let Ok(value) = token.parse::<f64>() else {
            continue;
        };
        bounds += 1;
        assert!(
            (-180.0..=180.0).contains(&value),
            "{value} is no latitude or longitude: {readout}"
        );
        let decimals = token.split_once('.').map_or(0, |(_, d)| d.len());
        assert!(
            decimals <= 4,
            "{token} has more digits than a pixel tells apart: {readout}"
        );
    }
    assert_eq!(bounds, 4, "a map brush bounds two columns: {readout}");
    let latitudes: Vec<f64> = readout
        .split("\"latitude\"")
        .skip(1)
        .filter_map(|rest| rest.split_whitespace().nth(1))
        .filter_map(|t| t.trim_end_matches(')').parse().ok())
        .collect();
    assert_eq!(latitudes.len(), 2, "two latitude bounds: {readout}");
    assert!(
        latitudes.iter().all(|v| (-90.0..=90.0).contains(v)),
        "a latitude bound is past a pole: {readout}"
    );

    win.show("show-grid");
    let rail = win.app.rail();
    let rect_of = |id: &str| {
        rail.rects
            .iter()
            .find(|(drawn, _)| *drawn == id)
            .map(|(_, r)| *r)
    };
    let readout_rect = rect_of(PREDICATE_READOUT).expect("the condition is in the status band");
    let trailing = rail
        .rects
        .iter()
        .filter(|(id, _)| *id == brightfield_shell::window::RUN_STATUS_ID)
        .map(|(_, r)| *r)
        .next()
        .expect("the run status is in the status band");
    assert!(
        readout_rect.right() < trailing.left(),
        "the condition {readout_rect:?} runs into the run status {trailing:?}"
    );

    let foot = win
        .app
        .chart_doc()
        .foot_drawn()
        .expect("the grid's foot band drew")
        .clone();
    assert!(
        foot.count.contains("under the current selection"),
        "fixture check: the brush narrows the grid's rows: {}",
        foot.count
    );
    assert!(
        foot.clear_rect.is_positive() && SCREEN.contains_rect(foot.clear_rect),
        "the full-width grid offers no visible Clear selection: {:?}",
        foot.clear_rect
    );
    assert!(
        win.app
            .chart_doc()
            .controls
            .iter()
            .any(|c| c.name == "Clear selection" && c.rect == foot.clear_rect),
        "the foot band's Clear selection is not among the controls the window drew"
    );
    win.click(foot.clear_rect.center());
    assert!(
        !win.app.chart_doc().selection_active(),
        "Clear selection left the brush standing"
    );
    let foot = win
        .app
        .chart_doc()
        .foot_drawn()
        .expect("the grid's foot band drew");
    assert_eq!(
        foot.clear_rect,
        egui::Rect::NOTHING,
        "with nothing selected, the foot band offers nothing to clear"
    );
    assert!(!foot.count.contains("under the current selection"));
}

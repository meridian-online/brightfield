//! **A brush in the grid can be kept as the grid's filter, and saved as a step.**
//!
//! Covers every path that turns an ephemeral chart selection (a sparkline brush
//! in the column list, a histogram brush in chart rows, a dashboard tile brush,
//! a categorical click, or a brush on a ran step's grid) into the grid's footer
//! `where`, and verifies that Save records it through `arc` as a `filter-rows`
//! step named by its effect.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{RowsView, SqlPredicate};
use brightfield_keys::Availability;
use brightfield_shell::app::GridLayout;
use brightfield_shell::chart_item::PREDICATE_READOUT;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{NodeView, SpineRole};
use brightfield_shell::run::Runner;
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

const PATIENCE: Duration = Duration::from_secs(180);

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

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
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

fn button(at: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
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

    fn throw(&mut self, layout: GridLayout) {
        self.app.set_grid_layout(layout);
        self.settle();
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

    fn run_protocol_and_wait(&mut self) {
        self.app.run_protocol(&self.ctx);
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.run(Vec::new());
            if !self.app.run_in_progress() {
                break;
            }
            assert!(Instant::now() < deadline, "protocol run timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
        self.settle();
    }

    fn steps(&self) -> Vec<String> {
        let manifest =
            std::fs::read_to_string(self.folder.join("arcform.yaml")).expect("manifest reads");
        brightfield_protocol::parse_manifest_str(&manifest)
            .expect("manifest parses")
            .steps
            .into_iter()
            .map(|s| s.name)
            .collect()
    }

    fn model(&self, name: &str) -> String {
        let manifest_text =
            std::fs::read_to_string(self.folder.join("arcform.yaml")).expect("manifest reads");
        let manifest =
            brightfield_protocol::parse_manifest_str(&manifest_text).expect("manifest parses");
        let step = manifest
            .steps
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

    fn click_grid_under(&mut self, node: &str) {
        let rows = self.app.spine_rows().to_vec();
        let at = rows
            .iter()
            .position(|row| row.role == SpineRole::Asset && row.label == node)
            .unwrap_or_else(|| {
                let drawn: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
                panic!("spine drew no asset row labelled {node:?}: {drawn:?}")
            });
        let grid = rows
            .get(at + 1)
            .filter(|row| row.role == SpineRole::View && row.label == "grid")
            .unwrap_or_else(|| panic!("no grid row under {node:?}"));
        self.click(grid.rect.center());
    }
}

/// Brushing a sparkline in the column list shows "Keep as filter" beside the
/// brushed SQL in the status band; clicking it moves the SQL into the footer's
/// `where`, narrows the rows and charts without keeping an ephemeral brush,
/// and Save records it through `arc` as `california_housing_filtered_by_median_income`.
#[test]
fn column_list_brush_kept_by_status_click_and_saved_as_filter_rows_step() {
    let mut win = Window::open_housing("list-status-save");
    win.throw(GridLayout::List);

    let line = win
        .app
        .chart_doc()
        .column_list_drawn
        .as_ref()
        .expect("list drew")
        .lines
        .iter()
        .find(|l| l.column == "median_income")
        .expect("median_income line")
        .clone();
    let spark = line.spark_rect;
    let y = spark.center().y;
    win.drag(
        egui::pos2(spark.left() + spark.width() * 0.45, y),
        egui::pos2(spark.left() + spark.width() * 0.85, y),
    );

    assert!(win.app.chart_doc().selection_active());
    let brushed_sql = win
        .app
        .chart_doc()
        .brush_filter_sql()
        .expect("brush SQL available");
    assert!(
        brushed_sql.contains("median_income"),
        "expected median_income in {brushed_sql:?}"
    );
    let expected_rows = rows_meeting_parquet(&win.data, &brushed_sql);
    assert!(expected_rows > 0 && expected_rows < 20_640);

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

    // Switch to rows and verify the footer shows the kept condition with its dot.
    win.throw(GridLayout::Rows);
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

    // Save records a filter-rows step named by its effect and column.
    win.save().expect("Save records the filter-rows step");
    let step_name = "california_housing_filtered_by_median_income";
    assert_eq!(win.steps(), vec!["load".to_owned(), step_name.to_owned()]);
    let sql = win.model(step_name);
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

/// Brushing a histogram in chart rows and pressing `Shift+W` keeps the brush
/// as `where` without opening the bare `w` foot field, and charts remain
/// narrowed to the brushed rows.
#[test]
fn chart_rows_brush_kept_by_shift_w_and_narrowed_charts_follow() {
    let mut win = Window::open_housing("charts-shift-w");
    win.throw(GridLayout::Charts);

    let row = win
        .app
        .chart_doc()
        .transposed_rows
        .iter()
        .find(|r| r.name == "house_age")
        .expect("house_age chart row")
        .clone();
    let plot_rect = win
        .app
        .composed_plot_rects()
        .into_iter()
        .find(|rect| {
            (rect.left() - row.cell.right()).abs() < 1.0
                && (rect.top() - row.cell.top()).abs() < 1.0
                && (rect.bottom() + brightfield_shell::column_rows::UNDER_TILE_HEIGHT
                    - row.cell.bottom())
                .abs()
                    < 1.0
        })
        .expect("house_age chart row tile rect");
    let y = plot_rect.center().y;
    win.drag(
        egui::pos2(plot_rect.left() + plot_rect.width() * 0.30, y),
        egui::pos2(plot_rect.left() + plot_rect.width() * 0.70, y),
    );

    assert!(win.app.chart_doc().selection_active());
    let brushed_sql = win
        .app
        .chart_doc()
        .brush_filter_sql()
        .expect("chart row brush SQL");
    assert!(brushed_sql.contains("house_age"), "{brushed_sql:?}");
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

/// In the spine's grid view (`NodeView::Grid`, where `Selected::Chart` is
/// false), brushing a column list sparkline enables Keep as filter, promotes
/// the brush into `where`, and Save records the `filter-rows` step. On a ran
/// step's grid, keeping a brush likewise narrows the step's rows to it.
#[test]
fn spine_grid_view_keeps_brush_and_saves_on_opening_table_and_narrows_ran_step() {
    let mut win = Window::open_housing("spine-grid");
    win.click_grid_under("california_housing");
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));
    win.throw(GridLayout::List);

    let line = win
        .app
        .chart_doc()
        .column_list_drawn
        .as_ref()
        .expect("opening spine list drew")
        .lines
        .iter()
        .find(|l| l.column == "house_age")
        .expect("house_age line")
        .clone();
    let spark = line.spark_rect;
    let y = spark.center().y;
    win.drag(
        egui::pos2(spark.left() + spark.width() * 0.35, y),
        egui::pos2(spark.left() + spark.width() * 0.75, y),
    );

    assert!(win.app.chart_doc().selection_active());
    assert_eq!(
        win.app.availability_of(KEEP_SELECTION_AS_FILTER),
        Some(Availability::Available),
        "keep-selection-as-filter must be available in NodeView::Grid"
    );
    assert!(
        win.app.rail().drawn.contains(&KEEP_BRUSH_STATUS_ID),
        "status band should offer Keep as filter in NodeView::Grid"
    );

    let brushed_sql = win
        .app
        .chart_doc()
        .brush_filter_sql()
        .expect("opening spine brush SQL");
    win.press_shift_w();
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some(brushed_sql.as_str())
    );
    win.save().expect("save filter step from spine grid");
    let first_step = "california_housing_filtered_by_house_age";
    assert_eq!(win.steps(), vec!["load".to_owned(), first_step.to_owned()]);
    win.run_protocol_and_wait();

    // Move to the ran step's grid, brush its column list, and keep as filter.
    win.click_grid_under(first_step);
    assert_eq!(win.app.canvas_holds().view(), Some(NodeView::Grid));
    win.throw(GridLayout::List);

    let line = win
        .app
        .chart_doc()
        .column_list_drawn
        .as_ref()
        .expect("ran step list drew")
        .lines
        .iter()
        .find(|l| l.column == "median_income")
        .expect("median_income line on ran step")
        .clone();
    let spark = line.spark_rect;
    let y = spark.center().y;
    win.drag(
        egui::pos2(spark.left() + spark.width() * 0.40, y),
        egui::pos2(spark.left() + spark.width() * 0.80, y),
    );

    assert!(win.app.chart_doc().selection_active());
    assert_eq!(
        win.app.availability_of(KEEP_SELECTION_AS_FILTER),
        Some(Availability::Available)
    );
    assert!(win.app.rail().drawn.contains(&KEEP_BRUSH_STATUS_ID));

    let step_brush_sql = win
        .app
        .chart_doc()
        .brush_filter_sql()
        .expect("ran step brush SQL");
    win.press_shift_w();

    assert!(!win.app.chart_doc().selection_active());
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some(step_brush_sql.as_str())
    );
    win.throw(GridLayout::Rows);
    let foot = win
        .app
        .chart_doc()
        .foot_drawn()
        .expect("ran step footer drew");
    assert_eq!(foot.where_text, step_brush_sql);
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
            "Keep as filter needs a selection on the chart.".to_owned()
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
    assert!(err.contains("already recorded"), "{err}");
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
    hermetic_home();
    let root = TempDir::new("intersect-keep");
    let spec_path = root.0.join("intersect.yaml");
    std::fs::write(
        &spec_path,
        r#"
params:
  brush:
    select: intersect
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
"#,
    )
    .expect("write intersect spec");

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

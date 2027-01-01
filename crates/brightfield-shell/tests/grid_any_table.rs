//! Every ran step's table opens in the grid with its own rows, its own
//! charts, its own crossfilter brush, and the opening file's type labels.
//!
//! A step whose run did not make its table keeps the first-page preview
//! labelled as a preview with no row count claimed. A ran step whose run
//! predates an edit upstream still opens and brushes the table the run made,
//! and its pane header states its spine state beside the table name.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::support::harness::{button, collect_text, runner};
use brightfield_engine::semantic::{OpenTypeSource, TypeSource, TypeSourceSpec};
use brightfield_engine::{RowsView, SemanticType, ValueCheck};
use brightfield_protocol::layout::Flow;
use brightfield_shell::column_header::GridDensity;
use brightfield_shell::data_file::OpenOptions;
use brightfield_shell::data_grid::{PREVIEW_COUNT, PREVIEW_LABEL, PREVIEW_ROWS};
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{NodeView, SpineRole};
use brightfield_shell::spine::SpineState;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use duckdb::arrow::array::Array;
use duckdb::Connection;

const FILTER_STEP: &str = "california_housing_filtered_by_house_age";
const FILTER_CONDITION: &str = "house_age > 28";
const SORT_STEP: &str = "california_housing_sorted_by_median_income";
const SORT_ORDER: &str = "median_income DESC";
const PATIENCE: Duration = Duration::from_secs(180);

/// A screen tall enough to hold the pane header and several rows of the grid
/// under it.
const TALL_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 1344.0),
};

const DEFAULT_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 900.0),
};

fn hermetic_home() {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-grid-any-table-home-{}", std::process::id()));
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
            "bf-grid-any-table-{name}-{}-{}",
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

fn cold_cache() -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NTH: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "bf-grid-any-table-cold-ext-{}-{}",
        std::process::id(),
        NTH.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("an empty extension directory");
    dir
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    shapes: Vec<egui::epaint::ClippedShape>,
    texts: Vec<(egui::Pos2, String)>,
    /// The nodes of the last frame's accesskit update: what a screen reader
    /// is told about each drawn widget, its disabled state included. Empty
    /// until [`Window::read_accesskit`] has turned the tree on.
    accesskit: Vec<egui::accesskit::Node>,
}

impl Window {
    fn over(boot: Boot) -> Self {
        Self::over_at(boot, DEFAULT_SCREEN)
    }

    fn over_at(boot: Boot, screen: egui::Rect) -> Self {
        hermetic_home();
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner())),
            ctx: egui::Context::default(),
            screen,
            shapes: Vec::new(),
            texts: Vec::new(),
            accesskit: Vec::new(),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<Vec<egui::Event>>) {
        for frame in events {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events: frame,
                ..Default::default()
            };
            let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
            let mut texts = Vec::new();
            for clipped in &out.shapes {
                collect_text(&clipped.shape, &mut texts);
            }
            self.shapes = out.shapes;
            self.texts = texts;
            if let Some(update) = out.platform_output.accesskit_update {
                self.accesskit = update.nodes.into_iter().map(|(_, node)| node).collect();
            }
        }
    }

    /// Publish the accesskit tree from the next frame on.
    fn read_accesskit(&mut self) {
        self.ctx.enable_accesskit();
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    fn drew(&self, needle: &str) -> bool {
        self.texts.iter().any(|(_, text)| text.contains(needle))
    }

    fn run_to_completion(&mut self) {
        assert!(self.app.run_protocol(&self.ctx), "the run did not start");
        self.wait_for_the_run();
    }

    fn wait_for_the_run(&mut self) {
        let deadline = Instant::now() + PATIENCE;
        while self.app.run_outstanding() {
            assert!(Instant::now() < deadline, "the run did not land");
            self.run(vec![Vec::new()]);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle();
    }

    fn click_grid_under(&mut self, node: &str) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.app.open_queue().ask_verb("cycle-spine-width");
            self.settle();
        }
        if !self
            .app
            .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
        {
            self.app.open_queue().ask_verb("toggle-inspector-rail");
            self.settle();
        }
        let rows = self.app.spine_rows().to_vec();
        let asset = rows
            .iter()
            .find(|row| row.role == SpineRole::Asset && row.label == node)
            .unwrap_or_else(|| {
                let drawn: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
                panic!("the rail drew no asset row labelled {node:?}: {drawn:?}")
            });
        let centre = asset.rect.center();
        self.run(vec![
            vec![egui::Event::PointerMoved(centre)],
            vec![button(centre, true), button(centre, false)],
        ]);
        self.settle();
        self.wait_for_preview();
    }

    fn wait_for_preview(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while self
            .app
            .chart_doc()
            .grid_preview()
            .is_some_and(|p| p.is_reading())
        {
            assert!(Instant::now() < deadline, "the preview never arrived");
            std::thread::sleep(Duration::from_millis(5));
            self.run(vec![Vec::new()]);
        }
        self.settle();
    }

    fn press_key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.run(vec![
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            Vec::new(),
        ]);
        self.settle();
    }

    fn click_at(&mut self, at: egui::Pos2) {
        self.run(vec![
            vec![egui::Event::PointerMoved(at)],
            vec![button(at, true), button(at, false)],
        ]);
        self.settle();
    }

    fn wait_for_preview_profile(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while self.app.column_profile_under_way() {
            assert!(
                Instant::now() < deadline,
                "the preview profile never arrived"
            );
            std::thread::sleep(Duration::from_millis(5));
            self.run(vec![Vec::new()]);
        }
        self.settle();
    }

    /// From the node's grid to its chart: the generated hero over a few rows.
    fn show_chart(&mut self) {
        self.app.open_queue().ask_verb("show-chart");
        self.settle();
        self.wait_for_preview();
    }

    /// The one plot the generated dashboard composed: its hero.
    fn hero_rect(&self) -> egui::Rect {
        let drawn: Vec<egui::Rect> = self
            .app
            .composed_plot_rects()
            .into_iter()
            .filter(|rect| rect.width() > 1.0 && rect.height() > 1.0)
            .collect();
        assert_eq!(drawn.len(), 1, "expected the hero alone, got {drawn:?}");
        drawn[0]
    }

    /// Drag across the hero from `from` to `to` of its width and height, so
    /// the drag makes a brush whether the hero brushes one axis or two.
    fn brush_hero(&mut self, rect: egui::Rect, from: f32, to: f32) {
        let at = |t: f32| {
            egui::pos2(
                egui::lerp(rect.left()..=rect.right(), t),
                egui::lerp(rect.top()..=rect.bottom(), t),
            )
        };
        let (start, end) = (at(from), at(to));
        self.run(vec![
            vec![egui::Event::PointerMoved(start)],
            vec![egui::Event::PointerMoved(start), button(start, true)],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerMoved(end), button(end, false)],
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ]);
    }
}

/// The columns the generated dashboard has a histogram or bar tile for, in
/// order: a coordinate pair's map is left out.
fn tile_names(win: &Window) -> Vec<String> {
    win.app
        .chart_doc()
        .tile_columns()
        .iter()
        .filter(|facts| facts.paired.is_none())
        .map(|facts| facts.column.clone())
        .collect()
}

fn housing_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing.parquet")
}

fn housing_columns() -> Vec<String> {
    let conn = Connection::open_in_memory().expect("duckdb opens");
    let path = housing_path();
    let sql = format!(
        "SELECT * FROM read_parquet('{}') LIMIT 0",
        path.display().to_string().replace('\'', "''")
    );
    let mut stmt = conn.prepare(&sql).expect("prepare");
    let arrow = stmt.query_arrow([]).expect("arrow");
    arrow
        .get_schema()
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect()
}

fn housing_filtered_count(extra_where: Option<&str>) -> u64 {
    let conn = Connection::open_in_memory().expect("duckdb opens");
    let path = housing_path();
    let where_clause = match extra_where {
        Some(extra) => format!("{FILTER_CONDITION} AND ({extra})"),
        None => FILTER_CONDITION.to_string(),
    };
    let sql = format!(
        "SELECT count(*) FROM read_parquet('{}') WHERE {where_clause}",
        path.display().to_string().replace('\'', "''")
    );
    conn.query_row(&sql, [], |row| row.get::<_, i64>(0))
        .expect("count")
        .try_into()
        .expect("non-negative count")
}

fn saved_housing_folder(root: &TempDir, condition: Option<&str>, order: Option<&str>) -> PathBuf {
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("the data file's folder");
    let data = folder.join(starts::HOUSING_FILE);
    std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
        .expect("the housing file writes");
    let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
    let mut win = Window::over(boot);
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: condition.map(str::to_owned),
        order: order.map(str::to_owned),
    });
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("the window has a Protocol to save")
        .expect("the Save records");
    folder
}

fn manifest(folder: &Path) -> String {
    folder.join("arcform.yaml").to_string_lossy().into_owned()
}

fn reopen(folder: &Path, screen: egui::Rect) -> Window {
    let boot = Boot::open(&manifest(folder), Flow::Vertical, None).expect("the folder opens");
    Window::over_at(boot, screen)
}

fn files_under(root: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(path);
            }
        }
    }
    out
}

#[test]
fn a_ran_steps_grid_scrolls_its_whole_table() {
    let root = TempDir::new("whole-table");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.run_to_completion();

    let expected = housing_filtered_count(None);
    assert!(
        expected > PREVIEW_ROWS,
        "test fixture must exceed PREVIEW_ROWS ({PREVIEW_ROWS}); got {expected}"
    );

    let before_files = files_under(&folder);
    win.click_grid_under(FILTER_STEP);

    assert_eq!(
        win.app.canvas_holds().view(),
        Some(NodeView::Grid),
        "clicking grid under ran step did not hold grid on canvas"
    );
    assert!(
        win.app.chart_doc().grid_preview().is_none(),
        "a ran step's grid must not stay in preview mode"
    );
    assert!(
        !win.drew(PREVIEW_LABEL),
        "a ran step's grid drew the preview label"
    );

    let drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the ran step's grid drew rows")
        .clone();
    assert_eq!(
        drawn.rows, expected,
        "grid row count {} does not equal step table count {expected}",
        drawn.rows
    );

    // Scroll well past PREVIEW_ROWS into the ran step's table with real wheel
    // events over the grid pane and confirm rows beyond the preview cap render.
    let grid_body = win
        .app
        .canvas_panes()
        .pane("grid")
        .expect("grid pane drew")
        .body;
    let over = grid_body.center();
    win.run(vec![vec![egui::Event::PointerMoved(over)]]);
    for _ in 0..20 {
        win.run(vec![vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            modifiers: egui::Modifiers::default(),
            phase: egui::TouchPhase::Move,
        }]]);
    }
    win.settle();

    let scrolled = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the scrolled grid drew")
        .clone();
    assert!(
        scrolled.row_cells.iter().any(|(r, ..)| *r > PREVIEW_ROWS),
        "scrolling past PREVIEW_ROWS ({PREVIEW_ROWS}) only drew rows {:?}",
        scrolled
            .row_cells
            .iter()
            .map(|(r, ..)| *r)
            .collect::<Vec<_>>()
    );

    // Viewing the ran step's grid wrote no chart, spec, snapshot, or layout
    // into the Protocol folder.
    assert_eq!(
        files_under(&folder),
        before_files,
        "viewing a ran step's grid wrote files into the Protocol folder"
    );
}

/// The `median_income` figures the grid drew on the last frame, top to bottom.
fn drawn_incomes(win: &Window) -> Vec<f64> {
    let drawn = win.app.chart_doc().grid_drawn().expect("the grid drew");
    let col = housing_columns()
        .iter()
        .position(|c| c == "median_income")
        .expect("median_income column");
    let (_, head, head_clip) = drawn
        .header_cells
        .iter()
        .find(|(c, ..)| *c == col)
        .expect("median_income header");
    let across = head.intersect(*head_clip).x_range();
    let mut rows = drawn.row_cells.clone();
    rows.sort_by_key(|(row, ..)| *row);
    rows.iter()
        .filter_map(|(_, rect, clip)| {
            let down = rect.intersect(*clip).y_range();
            win.texts
                .iter()
                .filter(|(at, _)| across.contains(at.x) && down.contains(at.y))
                .find_map(|(_, text)| text.replace(',', "").parse().ok())
        })
        .collect()
}

#[test]
fn a_ran_sorts_grid_shows_its_rows_in_the_sorts_order() {
    let root = TempDir::new("sorted-rows");
    let folder = saved_housing_folder(&root, None, Some(SORT_ORDER));
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.run_to_completion();
    win.click_grid_under(SORT_STEP);
    assert!(
        win.app.chart_doc().grid_preview().is_none(),
        "the ran sort's grid is still its preview"
    );
    assert!(
        win.app.chart_doc().grid_read_view().order.is_none(),
        "the order must come from the table, not from a pending `order by`"
    );

    let top = drawn_incomes(&win);
    assert!(top.len() > 5, "too few incomes drawn: {top:?}");
    assert!(
        (top[0] - 15.0001).abs() < 0.01,
        "row 0 is not the highest income: {top:?}"
    );
    assert!(top.windows(2).all(|w| w[0] >= w[1]), "{top:?}");

    // Past the first window, whose rows the read ahead brings in.
    let over = win
        .app
        .canvas_panes()
        .pane("grid")
        .expect("grid pane drew")
        .body
        .center();
    win.run(vec![vec![egui::Event::PointerMoved(over)]]);
    for _ in 0..40 {
        win.run(vec![vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            modifiers: egui::Modifiers::default(),
            phase: egui::TouchPhase::Move,
        }]]);
    }
    win.settle();
    let deep = drawn_incomes(&win);
    assert!(deep.len() > 5, "too few incomes drawn: {deep:?}");
    assert!(
        deep[0] < top[top.len() - 1],
        "the grid did not scroll: {deep:?}"
    );
    assert!(deep.windows(2).all(|w| w[0] >= w[1]), "{deep:?}");
}

#[test]
fn a_step_the_run_did_not_make_keeps_its_preview() {
    let root = TempDir::new("not-reached");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), Some(SORT_ORDER));
    // Run the folder, then remove the sort table from the run's database so
    // the filter step has a table and the sort step returns NodeRows::NotReached.
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.run_to_completion();

    let db = arc::spec::protocol_db_path(&folder).expect("protocol db path");
    if db.is_file() {
        let conn = Connection::open(&db).expect("open run db");
        conn.execute_batch(&format!("DROP TABLE IF EXISTS \"{SORT_STEP}\";"))
            .expect("drop sort table");
    }

    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.click_grid_under(SORT_STEP);

    assert!(
        win.app.chart_doc().grid_preview().is_some(),
        "a step the run did not make must stay on its preview"
    );
    assert!(
        win.drew(PREVIEW_LABEL),
        "expected preview label {PREVIEW_LABEL:?} when table was not made"
    );
    assert!(
        win.drew(PREVIEW_COUNT),
        "expected preview count notice {PREVIEW_COUNT:?}, claiming no full count"
    );
}

/// Type source that returns FineType labels distinct from DuckDB storage types,
/// proving `LoadOptions::type_source` travels from the opening file into step
/// table profiling.
struct EmailAndHousingTypes;

impl TypeSource for EmailAndHousingTypes {
    fn name(&self) -> &str {
        "test-finetype"
    }

    fn typing_expr(&self, column: &str, duckdb_type: &str) -> Result<String, String> {
        let label = match column {
            "reply_to" => "identity.person.email",
            "house_age" => "representation.numeric.integer_number",
            _ if duckdb_type.eq_ignore_ascii_case("DOUBLE") => {
                "representation.numeric.decimal_number"
            }
            _ => return Ok("CAST(NULL AS VARCHAR)".to_string()),
        };
        let escaped = column.replace('"', "\"\"");
        Ok(format!(
            "any_value('{label}') FILTER (WHERE \"{escaped}\" IS NOT NULL)"
        ))
    }

    fn read_and_check(
        &self,
        _conn: &Connection,
        _view: &str,
        _column: &str,
        cell: &dyn Array,
        row: usize,
    ) -> SemanticType {
        let label = cell
            .as_any()
            .downcast_ref::<duckdb::arrow::array::StringArray>()
            .filter(|a| !a.is_null(row))
            .map(|a| a.value(row).to_string());
        match label {
            None => SemanticType::Unlabelled,
            Some(label) => SemanticType::Labelled {
                label,
                confidence: 1.0,
                check: ValueCheck::NoConstraint,
            },
        }
    }
}

struct OpenEmailAndHousingTypes;

impl OpenTypeSource for OpenEmailAndHousingTypes {
    fn open(&self, _conn: &Connection) -> Result<Box<dyn TypeSource>, String> {
        Ok(Box::new(EmailAndHousingTypes))
    }
}

#[test]
fn a_step_tables_columns_carry_finetype_labels() {
    let root = TempDir::new("finetype-labels");
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("folder");
    let data = folder.join("housing_contacts.csv");
    let mut csv = String::from("reply_to,house_age,median_income\n");
    for i in 0..260 {
        let age = 20 + (i % 30);
        let inc = 2.0 + f64::from(i % 40) * 0.15;
        csv.push_str(&format!("user{i}@example.com,{age},{inc:.2}\n"));
    }
    std::fs::write(&data, csv).expect("csv writes");

    let options = OpenOptions {
        type_source: Some(TypeSourceSpec::Other(Arc::new(OpenEmailAndHousingTypes))),
        extension_directory: Some(cold_cache()),
        ..OpenOptions::default()
    };
    let boot = Boot::data_file_with(&data.to_string_lossy(), &options).expect("opens with source");
    let mut win = Window::over(boot);
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some(FILTER_CONDITION.to_string()),
        order: None,
    });
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("has protocol")
        .expect("saved");
    win.run_to_completion();

    let step_table = "housing_contacts_filtered_by_house_age";
    win.click_grid_under(step_table);

    assert!(
        win.app.chart_doc().grid_preview().is_none(),
        "ran step should hold its own session rather than preview"
    );

    let reply_facts = win
        .app
        .protocol_model()
        .columns()
        .iter()
        .find(|c| c.column == "reply_to")
        .expect("step table carries reply_to column");
    assert_eq!(
        reply_facts.label.as_deref(),
        Some("identity.person.email"),
        "step table lost FineType label from opening type source"
    );
    assert_eq!(reply_facts.leaf, "email");
    assert_ne!(reply_facts.leaf, reply_facts.storage);

    let drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("grid drew the step table");
    let band_cell = drawn
        .band
        .iter()
        .find(|c| c.name == "reply_to")
        .expect("header band drew reply_to");
    assert_eq!(band_cell.density, GridDensity::Full);
    assert_eq!(band_cell.leaf.as_deref(), Some("email"));
    assert_eq!(band_cell.storage.as_deref(), Some("VARCHAR"));
    assert!(
        win.texts
            .iter()
            .any(|(pos, t)| band_cell.cell.contains(*pos) && t == "email"),
        "painted header band for reply_to omitted FineType leaf 'email'"
    );
}

#[test]
fn a_ran_step_behind_an_upstream_edit_carries_its_spine_state_in_the_header() {
    let root = TempDir::new("stale-upstream");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), Some(SORT_ORDER));
    let mut win = reopen(&folder, TALL_SCREEN);
    win.run_to_completion();

    // Edit the upstream filter step on disk so the downstream sort step's run
    // now predates an edit upstream while its table still sits in the database.
    let filter_model = std::fs::read_dir(folder.join("models"))
        .expect("models directory")
        .flatten()
        .map(|e| e.path())
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains(FILTER_CONDITION)))
        .expect("filter step model file");
    let old_sql = std::fs::read_to_string(&filter_model).expect("filter model reads");
    std::fs::write(
        &filter_model,
        old_sql.replace(FILTER_CONDITION, "house_age > 35"),
    )
    .expect("upstream edit writes");

    let mut win = reopen(&folder, TALL_SCREEN);
    let spine_step = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|row| row.step_id() == Some(SORT_STEP))
        .expect("spine row for sort step");
    assert_eq!(
        spine_step.state,
        Some(SpineState::Stale),
        "spine row did not mark downstream step stale after upstream edit"
    );

    win.click_grid_under(SORT_STEP);
    assert!(
        win.app.chart_doc().grid_preview().is_none(),
        "stale ran step still opens its table rather than falling back to preview"
    );

    let header = win.app.pane_header().expect("grid pane drew a header");
    let table_rect = header
        .crumbs
        .iter()
        .find(|(label, _)| label == SORT_STEP)
        .map(|(_, rect)| *rect)
        .expect("pane header carries the step table name");
    let band_rect = win.app.canvas_panes().panes[0].header;

    let stale_words_beside_name = win.texts.iter().any(|(pos, text)| {
        band_rect.contains(*pos) && pos.x >= table_rect.right() && text.contains("stale")
    });
    assert!(
        stale_words_beside_name,
        "pane header beside {SORT_STEP:?} did not draw spine stale state words; texts in band: {:?}",
        win.texts
            .iter()
            .filter(|(pos, _)| band_rect.contains(*pos))
            .collect::<Vec<_>>()
    );
}

/// Whether the chart pane's Clear selection is drawn disabled, read from the
/// accesskit node at the control's own rect. The pane also lays its toolbar
/// out once in an invisible sizing pass, which egui reports as a disabled
/// node of the same name, so the node is picked by where the control landed.
fn clear_selection_disabled(win: &Window) -> bool {
    let at = win
        .app
        .named_controls()
        .iter()
        .find(|c| c.name == "Clear selection")
        .expect("Clear selection toolbar control")
        .rect;
    let node = win
        .accesskit
        .iter()
        .find(|node| {
            node.label() == Some("Clear selection")
                && node.bounds().is_some_and(|b| {
                    (b.x0 as f32 - at.left()).abs() < 1.0 && (b.y0 as f32 - at.top()).abs() < 1.0
                })
        })
        .unwrap_or_else(|| panic!("no accesskit node at Clear selection's rect {at:?}"));
    node.is_disabled()
}

/// The opening table's charts hold no selection, so their Clear selection is
/// drawn greyed until a brush makes one, live after, and a click on it clears
/// the selection.
#[test]
fn clear_selection_is_greyed_until_a_brush_makes_a_selection() {
    let root = TempDir::new("clear-greyed");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.read_accesskit();
    win.run_to_completion();
    win.show_chart();

    assert!(!win.app.chart_doc().selection_active());
    assert!(
        clear_selection_disabled(&win),
        "Clear selection is drawn live with nothing selected"
    );

    let hero = win.hero_rect();
    win.brush_hero(hero, 0.25, 0.60);
    win.settle();
    assert!(win.app.chart_doc().selection_active());
    assert!(
        !clear_selection_disabled(&win),
        "Clear selection stays greyed over a held selection"
    );

    let clear = win
        .app
        .named_controls()
        .iter()
        .find(|c| c.name == "Clear selection")
        .expect("Clear selection toolbar control after brush")
        .rect;
    win.click_at(clear.center());
    assert!(
        !win.app.chart_doc().selection_active(),
        "clicking Clear selection did not clear the selection"
    );
}

#[test]
fn returning_after_a_saved_chart_over_a_step_restores_its_generated_session() {
    let root = TempDir::new("saved-chart-over-step");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), Some(SORT_ORDER));
    let charts_dir = folder.join("charts");
    std::fs::create_dir_all(&charts_dir).expect("charts dir");
    std::fs::write(
        charts_dir.join("filter_plot.yaml"),
        format!(
            "plot:\n  - mark: dot\n    data: {{ from: {FILTER_STEP} }}\n    x: house_age\n    y: median_income\n"
        ),
    )
    .expect("write saved chart");

    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.run_to_completion();

    win.click_grid_under(FILTER_STEP);
    let expected_cols = housing_columns();
    assert_eq!(tile_names(&win), expected_cols);

    // Open saved chart over step A.
    win.press_key(
        egui::Key::C,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
    );
    assert!(
        win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/filter_plot.yaml")),
        "expected saved chart open over step A"
    );
    assert!(win.app.chart_doc().drawn_over.is_some());

    // Move to step B while step A displays the saved chart, then return to step A's grid.
    win.click_grid_under(SORT_STEP);
    win.click_grid_under(FILTER_STEP);

    assert!(
        win.app.chart_doc().drawn_over.is_none(),
        "returning to step A grid must restore its generated session rather than saved chart"
    );
    assert!(win.app.chart_doc().spec_path.is_none());
    assert_eq!(tile_names(&win), expected_cols);
}

/// The housing folder with its filter step run and a saved chart over that step open.
fn window_with_a_saved_chart_over_the_filter_step(root: &TempDir) -> Window {
    let folder = saved_housing_folder(root, Some(FILTER_CONDITION), None);
    let charts_dir = folder.join("charts");
    std::fs::create_dir_all(&charts_dir).expect("charts dir");
    std::fs::write(
        charts_dir.join("filter_plot.yaml"),
        format!(
            "plot:\n  - mark: dot\n    data: {{ from: {FILTER_STEP} }}\n    x: house_age\n    y: median_income\n"
        ),
    )
    .expect("write saved chart");

    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.run_to_completion();
    win.click_grid_under(FILTER_STEP);
    win.press_key(
        egui::Key::C,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
    );
    assert_the_saved_chart_is_open(&win);
    win
}

fn assert_the_saved_chart_is_open(win: &Window) {
    let doc = win.app.chart_doc();
    assert!(
        doc.spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/filter_plot.yaml")),
        "the saved chart is not open: {:?}",
        doc.spec_path
    );
    assert!(!doc.composed.plots.is_empty());
}

/// The file the open saved chart reads its step's rows from.
fn rows_file_of_the_open_chart(win: &Window) -> PathBuf {
    let drawn_over = win.app.chart_doc().drawn_over.as_ref();
    let drawn_over = drawn_over.expect("the saved chart is drawn over the step");
    drawn_over.rows[0].1.clone()
}

/// How many rows of the Parquet file `file` meet `condition`.
fn rows_in(file: &Path, condition: &str) -> u64 {
    let sql = format!(
        "SELECT count(*) FROM read_parquet('{}') WHERE {condition}",
        file.display()
    );
    let db = Connection::open_in_memory().expect("a database");
    db.query_row(&sql, [], |row| row.get(0))
        .expect("the file reads")
}

/// A run that lands draws an open saved chart again over a fresh copy of the rows, and only then
/// deletes the copy it read before. The grid beneath it shows that copy's rows.
#[test]
fn a_run_landing_moves_an_open_saved_chart_to_a_fresh_snapshot() {
    let root = TempDir::new("snapshot-after-run");
    let mut win = window_with_a_saved_chart_over_the_filter_step(&root);
    let before = rows_file_of_the_open_chart(&win);
    assert!(before.is_file(), "snapshot must exist before run lands");

    win.run_to_completion();

    assert_the_saved_chart_is_open(&win);
    let after = rows_file_of_the_open_chart(&win);
    assert!(
        after.is_file(),
        "the open chart reads {}, which is gone",
        after.display()
    );
    assert_ne!(
        after, before,
        "the chart still reads the earlier run's rows"
    );
    assert!(
        !before.exists(),
        "the earlier run's copy {} was left behind",
        before.display()
    );
    let grid = win.app.chart_doc().grid_drawn();
    assert_eq!(
        grid.expect("the rows beneath the chart").rows,
        rows_in(&after, "true")
    );
}

/// An open saved chart with unsaved edits keeps the rows it was edited over, so a run that lands
/// leaves their file in place.
#[test]
fn a_run_landing_keeps_the_snapshot_an_edited_saved_chart_reads() {
    let root = TempDir::new("snapshot-kept-for-edits");
    let mut win = window_with_a_saved_chart_over_the_filter_step(&root);
    let before = rows_file_of_the_open_chart(&win);

    assert!(win.app.run_protocol(&win.ctx), "the run did not start");
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age > 30".to_string()),
        order: None,
    });
    assert!(win.app.chart_doc().has_unsaved_work());
    assert!(win.app.run_outstanding(), "the run landed before the edit");
    win.wait_for_the_run();

    assert_the_saved_chart_is_open(&win);
    assert!(win.app.chart_doc().has_unsaved_work(), "the edit went");
    assert_eq!(rows_file_of_the_open_chart(&win), before);
    assert!(
        before.is_file(),
        "landing a run deleted snapshot {} still held by the edited chart",
        before.display()
    );
    let grid = win.app.chart_doc().grid_drawn();
    assert_eq!(
        grid.expect("the rows beneath the chart").rows,
        rows_in(&before, "house_age > 30")
    );
}

#[test]
fn an_unrun_steps_grid_draws_its_preview_and_writes_nothing() {
    brightfield_shell::data_grid::use_own_preview_gate_on_this_thread();
    let root = TempDir::new("unrun-preview");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, DEFAULT_SCREEN);

    let before_files = files_under(&folder);
    win.click_grid_under(FILTER_STEP);
    win.wait_for_preview_profile();
    assert!(win.app.chart_doc().grid_preview().is_some());
    assert!(win.drew(PREVIEW_LABEL));
    assert!(win.drew(PREVIEW_COUNT));
    assert_eq!(
        win.app.chart_doc().grid_drawn().expect("preview rows").rows,
        PREVIEW_ROWS
    );
    assert_eq!(
        win.app.composed_plot_rects(),
        Vec::<egui::Rect>::new(),
        "an unrun step composes no chart of its own"
    );
    assert_eq!(
        files_under(&folder),
        before_files,
        "viewing an unrun step's preview wrote files into the Protocol folder"
    );
}

/// A brush held on the opening table is neither shown on an unrun step's
/// preview nor changed by viewing it.
#[test]
fn an_unrun_step_leaves_the_opening_tables_brush_alone() {
    brightfield_shell::data_grid::use_own_preview_gate_on_this_thread();
    let root = TempDir::new("unrun-no-brush");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);

    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.show_chart();
    let hero = win.hero_rect();
    win.brush_hero(hero, 0.30, 0.62);
    assert!(win.app.chart_doc().selection_active());
    let background_rows = win.app.chart_doc().composed.rows;

    win.click_grid_under(FILTER_STEP);
    win.wait_for_preview_profile();
    assert_eq!(
        win.app.chart_doc().grid_drawn().expect("preview rows").rows,
        PREVIEW_ROWS,
        "the unrun step's preview was narrowed by the opening table's brush"
    );
    assert_eq!(
        win.app.chart_doc().composed.rows,
        background_rows,
        "viewing an unrun step changed the opening table's selection"
    );
}

fn run_record_count(folder: &Path) -> usize {
    brightfield_shell::run::records_newest_first(folder, "california_housing").count()
}

#[test]
fn reopening_a_ran_protocol_shows_each_steps_table_with_run_time_without_running() {
    let root = TempDir::new("reopen-ran-time");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), Some(SORT_ORDER));
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.run_to_completion();
    let runs_before = run_record_count(&folder);
    assert_eq!(runs_before, 1);
    drop(win);

    // Reopen the ran Protocol folder: no run starts, and each step's grid reads
    // its table from arc's working database with the run's time in the header.
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    assert!(
        !win.app.run_outstanding(),
        "reopening a ran Protocol started a run"
    );
    let expected = housing_filtered_count(None);
    let expected_when = win
        .app
        .last_run()
        .expect("the reopened Protocol reads its last run")
        .when;

    for step in [FILTER_STEP, SORT_STEP] {
        win.click_grid_under(step);
        assert!(
            win.app.chart_doc().grid_preview().is_none(),
            "reopened ran step {step} stayed in preview mode"
        );
        assert!(!win.drew(PREVIEW_LABEL));
        let drawn = win
            .app
            .chart_doc()
            .grid_drawn()
            .expect("the ran step drew rows");
        assert_eq!(drawn.rows, expected);

        let header = win.app.pane_header().expect("grid pane drew a header");
        let table_rect = header
            .crumbs
            .iter()
            .find(|(label, _)| label == step)
            .map(|(_, rect)| *rect)
            .expect("pane header carries the step table name");
        let band_rect = win.app.canvas_panes().panes[0].header;
        let run_time_drawn = win.texts.iter().any(|(pos, text)| {
            band_rect.contains(*pos) && pos.x >= table_rect.right() && text.contains(&expected_when)
        });
        assert!(
            run_time_drawn,
            "pane header beside {step:?} omitted run time {expected_when:?}; band texts: {:?}",
            win.texts
                .iter()
                .filter(|(pos, _)| band_rect.contains(*pos))
                .collect::<Vec<_>>()
        );
    }

    assert_eq!(
        run_record_count(&folder),
        runs_before,
        "reopening and inspecting ran steps wrote a new run record"
    );
}

#[test]
fn filtering_a_ran_step_records_a_new_step_on_that_step() {
    use brightfield_shell::grid_foot::FootField;

    let root = TempDir::new("filter-ran-step");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.run_to_completion();
    drop(win);

    // Reopen, open the ran filter step's table, press `w` on a median_income cell,
    // refine it to `median_income > 5`, press Enter, and Save.
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.click_grid_under(FILTER_STEP);
    assert!(win.app.chart_doc().grid_preview().is_none());

    let drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("ran step drew")
        .clone();
    let income_col = housing_columns()
        .iter()
        .position(|c| c == "median_income")
        .expect("median_income column");
    let (_, head, head_clip) = drawn
        .header_cells
        .iter()
        .find(|(c, ..)| *c == income_col)
        .expect("median_income header");
    let (_, row, row_clip) = drawn
        .row_cells
        .iter()
        .find(|(r, ..)| *r == 0)
        .expect("row 0");
    let cell = egui::pos2(
        head.intersect(*head_clip).center().x,
        row.intersect(*row_clip).center().y,
    );
    win.click_at(cell);
    win.settle();

    win.run(vec![
        vec![
            egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("w".to_owned()),
        ],
        Vec::new(),
    ]);
    win.settle();
    assert!(
        !win.app.run_outstanding(),
        "w on an already-ran step should not start a run"
    );
    let (field, asked) = win
        .app
        .chart_doc()
        .foot_asking()
        .expect("w did not open where on the ran step's table");
    assert_eq!(field, FootField::Where);
    assert!(asked.starts_with("median_income = "), "{asked}");

    // Replace the pre-filled condition with `median_income > 5` and press Enter.
    win.app
        .chart_doc_mut()
        .foot_offer(FootField::Where, "median_income > 5".to_owned());
    win.settle();
    win.press_key(egui::Key::Enter, egui::Modifiers::NONE);

    let narrowed = housing_filtered_count(Some("median_income > 5"));
    assert_eq!(
        win.app.chart_doc().grid_drawn().expect("narrowed").rows,
        narrowed,
        "filtering the ran step did not narrow its rows"
    );
    assert!(win.app.has_unsaved_work());

    win.app
        .save_protocol(&win.ctx)
        .expect("window has a Protocol")
        .expect("Save over a ran step's grid view should succeed");
    win.settle();
    assert!(!win.app.has_unsaved_work());

    let new_step = "california_housing_filtered_by_median_income";
    let manifest_text = std::fs::read_to_string(manifest(&folder)).expect("manifest reads");
    assert!(
        manifest_text.contains(new_step),
        "manifest did not record {new_step}: {manifest_text}"
    );
    let model_text = std::fs::read_dir(folder.join("models"))
        .expect("models dir")
        .flatten()
        .map(|e| e.path())
        .find_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            text.contains(&format!("CREATE OR REPLACE TABLE \"{new_step}\""))
                .then_some(text)
        })
        .expect("recorded model for new step");
    assert!(
        model_text.starts_with(&format!("-- generated: filter-rows on {FILTER_STEP}")),
        "new step did not read the ran step's table: {model_text}"
    );
    assert!(model_text.contains("median_income > 5"), "{model_text}");
}

#[test]
fn clicking_foot_field_on_unrun_step_runs_protocol_and_opens_field_on_ran_table() {
    use brightfield_shell::grid_foot::FootField;

    let root = TempDir::new("foot-click-unrun");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, DEFAULT_SCREEN);
    win.click_grid_under(FILTER_STEP);
    assert!(win.app.chart_doc().grid_preview().is_some());

    // Click inside the `order by` box of the read-only preview foot band.
    let foot_rect = win
        .app
        .chart_doc()
        .foot_drawn()
        .expect("preview foot band drew")
        .rect;
    let order_click = egui::pos2(
        egui::lerp(foot_rect.left()..=foot_rect.right(), 0.68),
        foot_rect.center().y,
    );
    win.run(vec![
        vec![egui::Event::PointerMoved(order_click)],
        vec![button(order_click, true), button(order_click, false)],
    ]);
    assert!(
        win.app.run_outstanding(),
        "clicking order by on an unrun recorded step did not start a run"
    );
    assert_eq!(win.app.chart_doc().foot_asking(), None);

    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.run(vec![Vec::new()]);
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();

    assert!(
        win.app.chart_doc().grid_preview().is_none(),
        "step stayed on preview after run landed"
    );
    assert_eq!(
        win.app.chart_doc().grid_drawn().expect("ran table").rows,
        housing_filtered_count(None)
    );
    assert_eq!(
        win.app.chart_doc().foot_asking(),
        Some((FootField::OrderBy, ""))
    );
}

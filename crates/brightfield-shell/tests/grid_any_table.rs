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

use brightfield_engine::semantic::{OpenTypeSource, TypeSource, TypeSourceSpec};
use brightfield_engine::{RowsAudience, RowsView, SemanticType, ValueCheck};
use brightfield_protocol::layout::Flow;
use brightfield_shell::app::GridLayout;
use brightfield_shell::column_header::GridDensity;
use brightfield_shell::data_file::OpenOptions;
use brightfield_shell::data_grid::{PREVIEW_COUNT, PREVIEW_LABEL, PREVIEW_ROWS};
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{NodeView, SpineRole};
use brightfield_shell::run::Runner;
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

/// Tall enough that all nine columns of the housing table fit above the fold
/// when drawn in the columns layout, as in `grid_transposed_layout.rs`.
const TRANSPOSED_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 1344.0),
};

const DEFAULT_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1440.0, 900.0),
};

const WIDE_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1600.0, 1344.0),
};

const WIDE_ROWS_SCREEN: egui::Rect = egui::Rect {
    min: egui::Pos2::ZERO,
    max: egui::pos2(1600.0, 900.0),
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

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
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

fn collect_text(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, String)>) {
    match shape {
        egui::Shape::Text(text) => out.push((text.pos, text.galley.text().to_owned())),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

fn collect_filled_rects(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
    match shape {
        egui::Shape::Rect(rect) if rect.fill.a() > 0 => out.push(rect.rect),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_filled_rects(shape, out);
            }
        }
        _ => {}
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
        let deadline = Instant::now() + PATIENCE;
        while self.app.run_outstanding() {
            assert!(Instant::now() < deadline, "the run did not land");
            self.run(vec![Vec::new()]);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle();
    }

    fn click_grid_under(&mut self, node: &str) {
        let rows = self.app.spine_rows().to_vec();
        let at = rows
            .iter()
            .position(|row| row.role == SpineRole::Asset && row.label == node)
            .unwrap_or_else(|| {
                let drawn: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
                panic!("the rail drew no asset row labelled {node:?}: {drawn:?}")
            });
        let grid = rows
            .get(at + 1)
            .filter(|row| row.role == SpineRole::View && row.label == "grid")
            .unwrap_or_else(|| panic!("no grid row stands under {node:?}"));
        let centre = grid.rect.center();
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

    fn brush_tile(&mut self, plot_rect: egui::Rect, from: f32, to: f32) {
        let y = plot_rect.center().y;
        let start = egui::pos2(egui::lerp(plot_rect.left()..=plot_rect.right(), from), y);
        let end = egui::pos2(egui::lerp(plot_rect.left()..=plot_rect.right(), to), y);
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

    fn click_and_settle(&mut self, at: egui::Pos2) {
        self.run(vec![
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerMoved(at), button(at, true)],
            vec![egui::Event::PointerMoved(at), button(at, false)],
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

    fn switch_grid_layout(&mut self, layout: GridLayout) {
        let switch = self
            .app
            .chart_doc()
            .grid_layout_switch
            .clone()
            .expect("grid pane drew layout switch");
        let words: Vec<&str> = switch.states.iter().map(|(s, _)| s.word()).collect();
        assert_eq!(
            words,
            vec!["rows", "list", "charts"],
            "expected rows · list · charts switch, got {words:?}"
        );
        let at = switch
            .states
            .iter()
            .find(|(state, _)| *state == layout)
            .unwrap_or_else(|| panic!("layout switch has no {layout:?}"))
            .1
            .center();
        self.click_and_settle(at);
        self.wait_for_preview_profile();
    }

    fn filled_rects_inside(&self, bounds: egui::Rect) -> Vec<egui::Rect> {
        let mut rects = Vec::new();
        for clipped in &self.shapes {
            let mut found = Vec::new();
            collect_filled_rects(&clipped.shape, &mut found);
            rects.extend(
                found
                    .into_iter()
                    .filter(|r| bounds.intersects(*r) && r.width() > 0.0 && r.height() > 0.0),
            );
        }
        rects
    }

    fn collision_report(&mut self, what: &str) -> Option<String> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let mut report = None;
        let _ = self.ctx.run_ui(raw, |ui| {
            self.app.draw(ui);
            report = brightfield_shell::text_ink::collision_report(&ctx, what);
        });
        report
    }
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

#[test]
fn a_ran_steps_table_has_a_tile_per_column() {
    let root = TempDir::new("tiles-per-column");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    win.run_to_completion();

    win.click_grid_under(FILTER_STEP);
    win.app.set_grid_layout(GridLayout::Charts);
    win.settle();

    assert_eq!(
        win.app.drawn_grid_layout(),
        GridLayout::Charts,
        "ran step's grid did not enter columns layout"
    );

    let expected_columns = housing_columns();
    let rows = win.app.chart_doc().transposed_rows.clone();
    let row_names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
    assert_eq!(
        row_names, expected_columns,
        "columns layout on ran step drew {row_names:?}, expected {expected_columns:?}"
    );

    let rects = win.app.composed_plot_rects();
    for cell in &rows {
        assert!(
            rects.iter().any(|rect| {
                (rect.left() - cell.cell.right()).abs() < 1.0
                    && (rect.top() - cell.cell.top()).abs() < 1.0
                    && (rect.bottom() + brightfield_shell::column_rows::UNDER_TILE_HEIGHT
                        - cell.cell.bottom())
                    .abs()
                        < 1.0
            }),
            "no composed tile stands beside transposed row {:?} at {:?}",
            cell.name,
            cell.cell
        );
    }

    // NodeView::Grid Columns mode also draws the sortable heading strip and
    // quartile ladders, and sorts rows and tiles identically on heading click.
    let strip = win
        .app
        .chart_doc()
        .column_heading_strip
        .clone()
        .expect("step grid Columns mode draws a heading strip");
    let drawn_rows = win.app.chart_doc().column_rows_drawn.clone();
    assert!(drawn_rows
        .iter()
        .all(|r| r.value_strip.is_some() && r.quartile_ladder.is_some()));
    let name_pos = strip
        .headings
        .iter()
        .find(|(f, _)| *f == brightfield_shell::app::SortField::Name)
        .expect("Name heading")
        .1
        .center();
    win.run(vec![
        vec![egui::Event::PointerMoved(name_pos)],
        vec![egui::Event::PointerMoved(name_pos), button(name_pos, true)],
        vec![egui::Event::PointerMoved(name_pos), button(name_pos, false)],
        Vec::new(),
        Vec::new(),
    ]);
    win.settle();
    let mut alpha = expected_columns;
    alpha.sort_by_key(|c| c.to_ascii_lowercase());
    let sorted_names: Vec<String> = win
        .app
        .chart_doc()
        .column_rows_drawn
        .iter()
        .map(|r| r.column.clone())
        .collect();
    assert_eq!(sorted_names, alpha);
}

#[test]
fn a_brush_on_a_step_tables_tile_narrows_its_rows() {
    let root = TempDir::new("brush-narrows");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    win.run_to_completion();

    win.click_grid_under(FILTER_STEP);
    win.app.set_grid_layout(GridLayout::Charts);
    win.settle();

    let total = housing_filtered_count(None);
    let cell = win
        .app
        .chart_doc()
        .transposed_rows
        .iter()
        .find(|r| r.name == "median_income")
        .expect("transposed row for median_income")
        .clone();
    let plot_rect = win
        .app
        .composed_plot_rects()
        .into_iter()
        .find(|rect| {
            (rect.left() - cell.cell.right()).abs() < 1.0
                && (rect.top() - cell.cell.top()).abs() < 1.0
                && (rect.bottom() + brightfield_shell::column_rows::UNDER_TILE_HEIGHT
                    - cell.cell.bottom())
                .abs()
                    < 1.0
        })
        .expect("plot rect beside median_income");

    win.brush_tile(plot_rect, 0.30, 0.62);

    let doc = win.app.chart_doc_mut();
    assert!(
        doc.selection_active(),
        "brushing the step table's tile did not activate selection"
    );
    let rows_count = doc.composed.rows.expect("composed row count after brush");
    assert_eq!(rows_count.total, total);
    assert!(
        rows_count.selected > 0 && rows_count.selected < total,
        "brush did not narrow selected rows ({} of {total})",
        rows_count.selected
    );

    let mark = doc
        .live_dashboard()
        .expect("step session holds a live dashboard")
        .rows_mark();
    let grid_rows = doc
        .live_coordinator()
        .expect("step session holds a live coordinator")
        .session()
        .step_rows_count(mark, RowsAudience::Reader)
        .expect("reader row count");
    assert_eq!(grid_rows, rows_count.selected);

    win.app.set_grid_layout(GridLayout::Rows);
    win.settle();
    let drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("narrowed grid drew rows");
    assert_eq!(drawn.rows, rows_count.selected);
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
    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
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

    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    let spine_step = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|row| row.role == SpineRole::Step && row.label == SORT_STEP)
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

#[test]
fn a_step_table_without_coordinates_draws_all_tiles_including_the_first() {
    let root = TempDir::new("non-coord-columns");
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("folder");
    let data = folder.join("metrics.csv");
    let mut csv = String::from("house_age,median_income,population\n");
    for i in 0..120 {
        let age = 20 + (i % 30);
        let inc = 2.0 + f64::from(i % 40) * 0.25;
        let pop = 400 + i * 15;
        csv.push_str(&format!("{age},{inc:.2},{pop}\n"));
    }
    std::fs::write(&data, csv).expect("csv writes");

    let boot = Boot::data_file(&data.to_string_lossy()).expect("metrics opens");
    let mut win = Window::over_at(boot, TRANSPOSED_SCREEN);
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some(FILTER_CONDITION.to_string()),
        order: None,
    });
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("has protocol")
        .expect("saved");

    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    win.run_to_completion();

    let step = "metrics_filtered_by_house_age";
    win.click_grid_under(step);
    win.app.set_grid_layout(GridLayout::Charts);
    win.settle();

    assert_eq!(win.app.drawn_grid_layout(), GridLayout::Charts);
    let rows = win.app.chart_doc().transposed_rows.clone();
    let row_names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
    assert_eq!(
        row_names,
        vec!["house_age", "median_income", "population"],
        "columns mode without coordinates must include tile 0 (`house_age`): {row_names:?}"
    );

    let rects = win.app.composed_plot_rects();
    assert_eq!(rects.len(), 3, "expected 3 tiles: {rects:?}");
    for (i, cell) in rows.iter().enumerate() {
        assert!(
            rects.iter().any(|rect| {
                (rect.left() - cell.cell.right()).abs() < 1.0
                    && (rect.top() - cell.cell.top()).abs() < 1.0
                    && (rect.bottom() + brightfield_shell::column_rows::UNDER_TILE_HEIGHT
                        - cell.cell.bottom())
                    .abs()
                        < 1.0
            }),
            "row {i} ({:?}) at {:?} had no matching tile in {rects:?}",
            cell.name,
            cell.cell
        );
    }

    // Brushing tile 0 (`house_age`) also narrows the step table rows.
    let tile0_rect = rects[0];
    win.brush_tile(tile0_rect, 0.25, 0.65);
    assert!(win.app.chart_doc().selection_active());
    let counts = win.app.chart_doc().composed.rows.expect("row count");
    assert!(counts.selected > 0 && counts.selected < counts.total);
}

#[test]
fn a_one_column_step_table_stays_in_columns_layout_with_its_tile() {
    let root = TempDir::new("one-tile-columns");
    let folder = root.0.join("data");
    std::fs::create_dir_all(&folder).expect("folder");
    let data = folder.join("single.csv");
    let mut csv = String::from("tag,house_age\n");
    for i in 0..80 {
        let age = 20 + (i % 30);
        csv.push_str(&format!("only,{age}\n"));
    }
    std::fs::write(&data, csv).expect("csv writes");

    let boot = Boot::data_file(&data.to_string_lossy()).expect("single opens");
    let mut win = Window::over_at(boot, TRANSPOSED_SCREEN);
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some(FILTER_CONDITION.to_string()),
        order: None,
    });
    win.settle();
    win.app
        .save_protocol(&win.ctx)
        .expect("has protocol")
        .expect("saved");

    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    win.run_to_completion();

    let step = "single_filtered_by_house_age";
    win.click_grid_under(step);
    win.app.set_grid_layout(GridLayout::Charts);
    win.settle();

    assert_eq!(
        win.app.drawn_grid_layout(),
        GridLayout::Charts,
        "1-tile table must draw in Columns mode rather than falling back to Rows"
    );
    let rows = win.app.chart_doc().transposed_rows.clone();
    let row_names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
    assert_eq!(row_names, vec!["tag", "house_age"]);
    let drawn_rows = win.app.chart_doc().column_rows_drawn.clone();
    assert!(
        drawn_rows[0]
            .omission
            .as_deref()
            .is_some_and(|r| r.contains("one distinct value")),
        "expected omission reason on 1-value column: {:?}",
        drawn_rows[0].omission
    );

    let rects = win.app.composed_plot_rects();
    assert_eq!(rects.len(), 1);
    assert!(
        (rects[0].left() - rows[1].cell.right()).abs() < 1.0
            && (rects[0].top() - rows[1].cell.top()).abs() < 1.0
            && (rects[0].bottom() + brightfield_shell::column_rows::UNDER_TILE_HEIGHT
                - rows[1].cell.bottom())
            .abs()
                < 1.0,
        "single tile {:?} does not align with house_age row {:?}",
        rects[0],
        rows[1].cell
    );
}

#[test]
fn clear_selection_toolbar_sits_above_row_zero_without_overlap() {
    let root = TempDir::new("toolbar-clearance");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    win.run_to_completion();

    win.click_grid_under(FILTER_STEP);
    win.app.set_grid_layout(GridLayout::Charts);
    win.settle();

    let row0_before = win.app.chart_doc().transposed_rows[0].clone();
    let plot0_before = win
        .app
        .composed_plot_rects()
        .into_iter()
        .find(|rect| {
            (rect.left() - row0_before.cell.right()).abs() < 1.0
                && (rect.top() - row0_before.cell.top()).abs() < 1.0
        })
        .expect("tile beside row 0");

    let clear_ctrl = win
        .app
        .named_controls()
        .iter()
        .find(|c| c.name == "Clear selection")
        .expect("Clear selection toolbar control")
        .rect;
    assert!(
        clear_ctrl.bottom() <= row0_before.cell.top() + 0.5,
        "Clear selection {:?} overlaps row 0 {:?}",
        clear_ctrl,
        row0_before.cell
    );
    assert!(
        clear_ctrl.bottom() <= plot0_before.top() + 0.5,
        "Clear selection {:?} overlaps plot 0 {:?}",
        clear_ctrl,
        plot0_before
    );

    win.brush_tile(plot0_before, 0.25, 0.60);
    assert!(win.app.chart_doc().selection_active());

    let clear_after_brush = win
        .app
        .named_controls()
        .iter()
        .find(|c| c.name == "Clear selection")
        .expect("Clear selection toolbar control after brush")
        .rect;
    let row0_after = win.app.chart_doc().transposed_rows[0].clone();
    assert!(
        clear_after_brush.bottom() <= row0_after.cell.top() + 0.5,
        "Clear selection {:?} overlaps row 0 {:?} after brushing",
        clear_after_brush,
        row0_after.cell
    );

    win.click_at(clear_after_brush.center());
    assert!(
        !win.app.chart_doc().selection_active(),
        "clicking Clear selection toolbar button did not clear active selection"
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

/// A step's charts, opened from its spine row, hold no selection, so their
/// Clear selection is drawn greyed until a brush makes one, and live after.
#[test]
fn clear_selection_is_greyed_until_a_brush_makes_a_selection() {
    let root = TempDir::new("clear-greyed");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    win.read_accesskit();
    win.run_to_completion();

    win.click_grid_under(FILTER_STEP);
    win.app.set_grid_layout(GridLayout::Charts);
    win.settle();

    // The step's own filter is published to the charts, and is not a
    // selection Clear selection could retract.
    assert!(!win.app.chart_doc().selection_active());
    assert!(
        clear_selection_disabled(&win),
        "Clear selection is drawn live with nothing selected"
    );

    let row0 = win.app.chart_doc().transposed_rows[0].clone();
    let plot0 = win
        .app
        .composed_plot_rects()
        .into_iter()
        .find(|rect| {
            (rect.left() - row0.cell.right()).abs() < 1.0
                && (rect.top() - row0.cell.top()).abs() < 1.0
        })
        .expect("tile beside row 0");
    win.brush_tile(plot0, 0.25, 0.60);
    win.settle();
    assert!(win.app.chart_doc().selection_active());
    assert!(
        !clear_selection_disabled(&win),
        "Clear selection stays greyed over a held selection"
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

    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    win.run_to_completion();

    win.click_grid_under(FILTER_STEP);
    win.app.set_grid_layout(GridLayout::Charts);
    win.settle();
    let expected_cols = housing_columns();
    assert_eq!(
        win.app
            .chart_doc()
            .transposed_rows
            .iter()
            .map(|r| r.name.clone())
            .collect::<Vec<_>>(),
        expected_cols
    );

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
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::Charts);
    assert_eq!(
        win.app
            .chart_doc()
            .transposed_rows
            .iter()
            .map(|r| r.name.clone())
            .collect::<Vec<_>>(),
        expected_cols
    );
}

#[test]
fn brushing_a_step_and_switching_nodes_preserves_selection_active_and_escape() {
    let root = TempDir::new("roundtrip-brush");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), Some(SORT_ORDER));
    let mut win = reopen(&folder, TRANSPOSED_SCREEN);
    win.run_to_completion();

    win.click_grid_under(FILTER_STEP);
    win.app.set_grid_layout(GridLayout::Charts);
    win.settle();

    let total = housing_filtered_count(None);
    let cell = win
        .app
        .chart_doc()
        .transposed_rows
        .iter()
        .find(|r| r.name == "median_income")
        .expect("median_income row")
        .clone();
    let plot_rect = win
        .app
        .composed_plot_rects()
        .into_iter()
        .find(|rect| {
            (rect.left() - cell.cell.right()).abs() < 1.0
                && (rect.top() - cell.cell.top()).abs() < 1.0
        })
        .expect("median_income tile");
    win.brush_tile(plot_rect, 0.30, 0.62);

    assert!(win.app.chart_doc().selection_active());
    let narrowed = win.app.chart_doc().composed.rows.expect("row count");
    assert!(narrowed.selected > 0 && narrowed.selected < total);

    // Visit another step and return to step A.
    win.click_grid_under(SORT_STEP);
    assert!(!win.app.chart_doc().selection_active());

    win.click_grid_under(FILTER_STEP);
    assert!(
        win.app.chart_doc().selection_active(),
        "selection_active() dropped across park/checkout round-trip"
    );
    assert_eq!(win.app.chart_doc().composed.rows, Some(narrowed));

    // Esc / Clear selection must retract the restored selection.
    win.press_key(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        !win.app.chart_doc().selection_active(),
        "Esc did not clear restored brush after node round-trip"
    );
    assert_eq!(
        win.app.chart_doc().composed.rows.map(|r| r.selected),
        Some(total)
    );
}

#[test]
fn a_snapshot_held_by_an_open_saved_chart_survives_a_run_landing() {
    let root = TempDir::new("snapshot-survives-run");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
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
    let snap_path = win
        .app
        .chart_doc()
        .drawn_over
        .as_ref()
        .expect("saved chart drawn over step")
        .rows[0]
        .1
        .clone();
    assert!(snap_path.is_file(), "snapshot must exist before run lands");

    win.run_to_completion();

    assert!(
        snap_path.is_file(),
        "landing a run deleted snapshot {} still held by open saved chart",
        snap_path.display()
    );
    assert!(
        win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/filter_plot.yaml")),
        "open saved chart must stay loaded when run lands"
    );
    assert!(!win.app.chart_doc().composed.plots.is_empty());
}

#[test]
fn an_unrun_steps_list_draws_from_its_preview() {
    brightfield_shell::data_grid::use_own_preview_gate_on_this_thread();
    let root = TempDir::new("unrun-list-preview");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, TRANSPOSED_SCREEN);

    let opening_age = win
        .app
        .protocol_model()
        .columns()
        .iter()
        .find(|c| c.column == "house_age")
        .expect("opening house_age")
        .clone();
    assert!(
        opening_age
            .min
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(|v| v < 28.0),
        "expected opening house_age min < 28, got {:?}",
        opening_age.min
    );

    let before_files = files_under(&folder);
    win.click_grid_under(FILTER_STEP);
    assert!(win.app.chart_doc().grid_preview().is_some());

    win.switch_grid_layout(GridLayout::List);
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::List);

    let list = win
        .app
        .chart_doc()
        .column_list_drawn
        .clone()
        .expect("unrun step drew column list");
    assert!(
        list.tiles_drawn.is_empty(),
        "unrun step must not draw live crossfilter tiles: {:?}",
        list.tiles_drawn
    );

    let expected_cols = housing_columns();
    let list_cols: Vec<String> = list.lines.iter().map(|l| l.column.clone()).collect();
    assert_eq!(list_cols, expected_cols);

    let age_line = list
        .lines
        .iter()
        .find(|l| l.column == "house_age")
        .expect("house_age line")
        .clone();
    assert!(
        age_line.range_text.starts_with("29 to "),
        "expected filtered preview range starting at 29, got {:?} (opening table started at {:?})",
        age_line.range_text,
        opening_age.min
    );
    assert!(
        !win.filled_rects_inside(age_line.spark_rect).is_empty(),
        "expected static preview bars inside unrun step sparkline {:?}",
        age_line.spark_rect
    );

    // Clicking a line (even on its non-brushing sparkline area) opens its chart row from preview stats.
    win.click_and_settle(age_line.name_rect.center());
    let after_open = win
        .app
        .chart_doc()
        .column_list_drawn
        .clone()
        .expect("list after open");
    assert_eq!(after_open.open_rows.len(), 1);
    let opened = &after_open.open_rows[0];
    assert_eq!(opened.column, "house_age");
    assert!(opened.value_strip.is_some());
    assert!(opened.quartile_ladder.is_some());
    assert!(
        !win.filled_rects_inside(opened.tile_rect).is_empty(),
        "expected static preview histogram inside opened chart row {:?}",
        opened.tile_rect
    );
    assert!(
        opened
            .receipt
            .entries
            .iter()
            .any(|(label, val, ..)| *label == "min" && val == "29"),
        "expected receipt min = 29 from preview, got {:?}",
        opened.receipt.entries
    );

    // Sorting the heading strip reorders the preview list.
    let name_heading = after_open
        .heading
        .headings
        .iter()
        .find(|(f, _)| *f == brightfield_shell::app::SortField::Name)
        .expect("name heading")
        .1
        .center();
    win.click_and_settle(name_heading);
    let mut alpha = expected_cols.clone();
    alpha.sort_by_key(|c| c.to_ascii_lowercase());
    let sorted_cols: Vec<String> = win
        .app
        .chart_doc()
        .column_list_drawn
        .as_ref()
        .expect("sorted list")
        .lines
        .iter()
        .map(|l| l.column.clone())
        .collect();
    assert_eq!(sorted_cols, alpha);

    // Charts mode also draws all columns from the preview profile.
    win.switch_grid_layout(GridLayout::Charts);
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::Charts);
    let chart_rows = win.app.chart_doc().column_rows_drawn.clone();
    assert_eq!(chart_rows.len(), expected_cols.len());
    let charts_age = chart_rows
        .iter()
        .find(|r| r.column == "house_age")
        .expect("house_age chart row");
    assert!(charts_age.value_strip.is_some());
    assert!(charts_age.quartile_ladder.is_some());
    assert!(
        !win.filled_rects_inside(charts_age.tile_rect).is_empty(),
        "expected static preview histogram in Charts mode"
    );
    assert!(
        charts_age
            .receipt
            .entries
            .iter()
            .any(|(label, val, ..)| *label == "min" && val == "29"),
        "expected Charts mode receipt min = 29, got {:?}",
        charts_age.receipt.entries
    );

    // Switching back to Rows keeps the preview rows and preview labels.
    win.switch_grid_layout(GridLayout::Rows);
    assert_eq!(win.app.drawn_grid_layout(), GridLayout::Rows);
    assert!(win.drew(PREVIEW_LABEL));
    assert!(win.drew(PREVIEW_COUNT));
    assert_eq!(
        files_under(&folder),
        before_files,
        "viewing an unrun step's preview columns wrote files into the Protocol folder"
    );
}

#[test]
fn an_unrun_steps_sparklines_do_not_brush() {
    brightfield_shell::data_grid::use_own_preview_gate_on_this_thread();
    let root = TempDir::new("unrun-no-brush");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);

    // 1. In List, Charts, and wide Rows side list, dragging across a sparkline or chart area
    //    never creates a selection, never narrows rows, and never narrows sibling sparklines.
    let mut win = reopen(&folder, WIDE_SCREEN);
    win.click_grid_under(FILTER_STEP);
    win.switch_grid_layout(GridLayout::List);

    assert!(!win.app.chart_doc().selection_active());
    let list_before = win
        .app
        .chart_doc()
        .column_list_drawn
        .clone()
        .expect("preview list");
    let income_spark = list_before
        .lines
        .iter()
        .find(|l| l.column == "median_income")
        .expect("median_income line")
        .spark_rect;
    let pop_line_before = list_before
        .lines
        .iter()
        .find(|l| l.column == "population")
        .expect("population line")
        .clone();
    let pop_bars_before = win.filled_rects_inside(pop_line_before.spark_rect);

    win.brush_tile(income_spark, 0.30, 0.62);
    win.settle();

    assert!(
        !win.app.chart_doc().selection_active(),
        "dragging an unrun step's sparkline activated selection"
    );
    assert!(win.app.chart_doc().gesture_ink.is_none());
    assert!(win.app.composed_plot_rects().is_empty());

    let list_after = win
        .app
        .chart_doc()
        .column_list_drawn
        .clone()
        .expect("preview list after drag");
    let pop_line_after = list_after
        .lines
        .iter()
        .find(|l| l.column == "population")
        .expect("population line after drag");
    assert_eq!(pop_line_after.median_text, pop_line_before.median_text);
    assert_eq!(pop_line_after.range_text, pop_line_before.range_text);
    assert_eq!(
        win.filled_rects_inside(pop_line_after.spark_rect),
        pop_bars_before,
        "dragging an unrun step's sparkline changed sibling sparkline bars"
    );

    // Dragging a chart area in Charts mode does not brush either.
    win.switch_grid_layout(GridLayout::Charts);
    let chart_tile = win
        .app
        .chart_doc()
        .column_rows_drawn
        .iter()
        .find(|r| r.column == "median_income")
        .expect("median_income chart row")
        .tile_rect;
    win.brush_tile(chart_tile, 0.30, 0.62);
    win.settle();
    assert!(!win.app.chart_doc().selection_active());

    // Dragging the wide Rows side list does not brush or narrow the preview rows.
    win.switch_grid_layout(GridLayout::Rows);
    assert_eq!(
        win.app.chart_doc().grid_drawn().expect("rows").rows,
        PREVIEW_ROWS
    );
    let side_income_spark = win
        .app
        .chart_doc()
        .column_list_drawn
        .as_ref()
        .expect("wide rows side list")
        .lines
        .iter()
        .find(|l| l.column == "median_income")
        .expect("side list median_income")
        .spark_rect;
    win.brush_tile(side_income_spark, 0.30, 0.62);
    win.settle();
    assert!(!win.app.chart_doc().selection_active());
    assert_eq!(
        win.app.chart_doc().grid_drawn().expect("rows").rows,
        PREVIEW_ROWS
    );

    // 2. If the opening table already holds an active brush in the background,
    //    viewing and dragging on the unrun step neither shows nor mutates that brush.
    let mut win2 = reopen(&folder, TRANSPOSED_SCREEN);
    win2.app.set_grid_layout(GridLayout::Charts);
    win2.settle();
    let opening_cell = win2
        .app
        .chart_doc()
        .transposed_rows
        .iter()
        .find(|r| r.name == "median_income")
        .expect("opening median_income")
        .clone();
    let opening_plot = win2
        .app
        .composed_plot_rects()
        .into_iter()
        .find(|rect| {
            (rect.left() - opening_cell.cell.right()).abs() < 1.0
                && (rect.top() - opening_cell.cell.top()).abs() < 1.0
        })
        .expect("opening plot");
    win2.brush_tile(opening_plot, 0.30, 0.62);
    assert!(win2.app.chart_doc().selection_active());
    let background_rows = win2.app.chart_doc().composed.rows;

    win2.click_grid_under(FILTER_STEP);
    win2.switch_grid_layout(GridLayout::List);
    let age_line = win2
        .app
        .chart_doc()
        .column_list_drawn
        .as_ref()
        .expect("unrun list")
        .lines
        .iter()
        .find(|l| l.column == "house_age")
        .expect("house_age")
        .clone();
    assert!(
        age_line.range_text.starts_with("29 to "),
        "unrun step leaked opening table range {:?} while background brush active",
        age_line.range_text
    );
    win2.brush_tile(age_line.spark_rect, 0.25, 0.70);
    win2.settle();
    assert_eq!(
        win2.app.chart_doc().composed.rows,
        background_rows,
        "dragging on unrun step mutated background table selection"
    );
    win2.switch_grid_layout(GridLayout::Rows);
    assert_eq!(
        win2.app
            .chart_doc()
            .grid_drawn()
            .expect("preview rows")
            .rows,
        PREVIEW_ROWS
    );
}

#[test]
fn an_unrun_step_says_to_run_it_to_brush() {
    brightfield_shell::data_grid::use_own_preview_gate_on_this_thread();
    const NOTICE: &str = "Run the step to brush its columns";
    let root = TempDir::new("unrun-notice");
    let folder = saved_housing_folder(&root, Some(FILTER_CONDITION), None);
    let mut win = reopen(&folder, WIDE_ROWS_SCREEN);

    win.click_grid_under(FILTER_STEP);
    win.wait_for_preview_profile();

    // Wide Rows (with side list at 1440x900) shows the notice without overlapping anything.
    assert!(
        win.drew(NOTICE),
        "wide Rows side list on unrun step did not say {NOTICE:?}"
    );
    assert!(win.drew(PREVIEW_LABEL));
    assert!(win.drew(PREVIEW_COUNT));
    assert_eq!(
        win.collision_report("unrun step wide rows"),
        None,
        "overlapping text in unrun step wide Rows"
    );

    // List mode shows the notice cleanly, both closed and with an open row.
    win.switch_grid_layout(GridLayout::List);
    assert!(
        win.drew(NOTICE),
        "List mode on unrun step did not say {NOTICE:?}"
    );
    assert_eq!(
        win.collision_report("unrun step list"),
        None,
        "overlapping text in unrun step List"
    );
    let income_at = win
        .app
        .chart_doc()
        .column_list_drawn
        .as_ref()
        .expect("list")
        .lines
        .iter()
        .find(|l| l.column == "median_income")
        .expect("median_income")
        .name_rect
        .center();
    win.click_and_settle(income_at);
    assert_eq!(
        win.collision_report("unrun step list open row"),
        None,
        "overlapping text in unrun step List open row"
    );

    // Charts mode shows the notice cleanly.
    win.switch_grid_layout(GridLayout::Charts);
    assert!(
        win.drew(NOTICE),
        "Charts mode on unrun step did not say {NOTICE:?}"
    );
    assert_eq!(
        win.collision_report("unrun step charts"),
        None,
        "overlapping text in unrun step Charts"
    );

    // Once the step runs, the notice disappears and the grid brushes normally.
    win.run_to_completion();
    win.click_grid_under(FILTER_STEP);
    assert!(!win.drew(NOTICE));
    win.switch_grid_layout(GridLayout::List);
    assert!(!win.drew(NOTICE));
    win.switch_grid_layout(GridLayout::Charts);
    assert!(!win.drew(NOTICE));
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

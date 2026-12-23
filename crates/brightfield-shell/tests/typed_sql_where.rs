//! **Typed SQL that arc reads as a filter of the loaded table lands in the
//! `where` field**, as the filter key leaves it: the grid previews the
//! condition with the band's count while the statement is on the form, and
//! Cmd+Enter applies it as the grid's view, unrecorded, with no step of its
//! own. A filter of another table, or one beside a recorded condition the
//! field holds, is kept as a SQL step.
//!
//! The window is handed the `brightfield-shell` binary cargo built for this
//! suite as its runner, so what arc makes of a statement is arc's own answer.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::support::harness::{press, runner};
use brightfield_engine::RowsView;
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, PREVIEW_ROWS};
use brightfield_shell::design::Mode;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

const FILTER: &str = "select * from california_housing where house_age > 28";
const BY_AGE: &str = "select house_age, count(*) as n\nfrom california_housing\ngroup by house_age";
const STEP: &str = "california_housing_sql_by_house_age";

/// A directory of this test's own. The window over it hands back a
/// [`Removed`] for it, so the directory lasts as long as that does.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-typed-sql-where-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }
}

/// Removes its directory when the test ends.
struct Removed(PathBuf);

impl Drop for Removed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A headless window.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    /// The egui clock, a second on per frame, so a layer that fades in is
    /// drawn whole by the frame after it opens, as a person sees it.
    time: f64,
}

impl Window {
    /// A window over the housing file's bytes, written into `root`'s `data`
    /// folder, and what removes `root` once dropped. Its documents read their
    /// previews behind a gate of this test's own.
    fn housing(root: &TempDir) -> (Self, Removed) {
        use_own_preview_gate_on_this_thread();
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("the data file's folder");
        let data = folder.join(starts::HOUSING_FILE);
        std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
            .expect("the housing file writes");
        let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
        let history: &Path = &root.0.join("history");
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(Some(runner()))
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                history.to_path_buf(),
            )));
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
            time: 0.0,
        };
        win.settle();
        (win, Removed(root.0.clone()))
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0;
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![press(key, egui::Modifiers::NONE)]);
        self.settle();
    }

    /// Type `text` as a keyboard does: the text a keystroke makes.
    fn type_text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.settle();
    }

    /// Cmd+Enter, which keeps the statement on the form.
    fn cmd_enter(&mut self) {
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    /// Keep `text`: the palette on `space`, the text typed, its read
    /// finished, and Cmd+Enter.
    fn keep(&mut self, text: &str) {
        self.key(egui::Key::Space);
        self.type_text(text);
        assert!(
            self.app.finish_typed_reads(Duration::from_secs(60)),
            "the read of {text:?} did not finish"
        );
        self.cmd_enter();
        assert_eq!(self.app.open_overlay(), None, "{text:?} was not kept");
    }

    /// The rows the grid's table drew: what the band counts.
    fn grid_rows(&self) -> u64 {
        self.app
            .chart_doc()
            .grid_drawn()
            .expect("the grid drew a table")
            .rows
    }
}

#[test]
fn a_typed_filter_lands_in_where_as_the_filter_key_leaves_it() {
    let (mut win, _f) = Window::housing(&TempDir::new("where"));
    assert_eq!(win.grid_rows(), 16_640);
    win.key(egui::Key::Space);
    win.type_text(FILTER);
    win.app.finish_typed_reads(Duration::from_secs(60));
    win.settle();
    assert_eq!(
        win.app.typed_said().as_deref(),
        Some("filter-rows on california_housing \u{b7} 8,831 rows")
    );
    assert_eq!(
        win.grid_rows(),
        8_831,
        "the grid's count changes before Cmd+Enter"
    );
    assert!(!win.app.carries_unsaved_mark());
    win.cmd_enter();
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("house_age > 28")
    );
    assert!(win.app.chart_doc().foot_drawn().unwrap().where_dot);
    assert!(win.app.carries_unsaved_mark());
    assert!(win.app.chart_doc().typed_steps().is_empty());
}

#[test]
fn a_typed_filter_in_another_case_still_lands_in_where() {
    let (mut win, _f) = Window::housing(&TempDir::new("case"));
    win.keep("SELECT * FROM California_Housing WHERE house_age > 28");
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("house_age > 28")
    );
}

#[test]
fn a_filter_of_an_unsaved_table_becomes_a_sql_step() {
    let (mut win, _f) = Window::housing(&TempDir::new("on-typed"));
    win.keep(BY_AGE);
    win.key(egui::Key::Space);
    win.type_text(&format!("select * from {STEP} where n > 100"));
    win.app.finish_typed_reads(Duration::from_secs(60));
    assert_eq!(win.app.typed_said().as_deref(), Some("a SQL step"));
    win.cmd_enter();
    assert_eq!(win.app.chart_doc().typed_steps().len(), 2);
    assert_eq!(win.app.chart_doc().grid_view().condition, None);
}

#[test]
fn a_filter_beside_a_held_condition_becomes_a_sql_step() {
    let (mut win, _f) = Window::housing(&TempDir::new("held"));
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age > 10".into()),
        order: Some("house_age".into()),
    });
    win.app
        .chart_doc_mut()
        .mark_grid_condition_recorded("california_housing_filtered_by_house_age".into());
    win.keep(FILTER);
    assert_eq!(win.app.chart_doc().typed_steps().len(), 1);
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("house_age > 10")
    );
}

#[test]
fn esc_after_a_typed_filter_gives_the_grid_its_rows_back() {
    let (mut win, _f) = Window::housing(&TempDir::new("esc"));
    win.key(egui::Key::Space);
    win.type_text(FILTER);
    win.app.finish_typed_reads(Duration::from_secs(60));
    win.settle();
    win.key(egui::Key::Escape);
    assert_eq!(win.grid_rows(), 16_640);
    assert_eq!(win.app.chart_doc().grid_view().condition, None);
}

/// The typed filter's count is read on a worker, as the statement's page is:
/// while a read is held, frames go on drawing, and the grid shows the count
/// last answered until the new one lands.
#[test]
fn typed_where_preview_does_not_block_the_ui_thread() {
    let (mut win, _f) = Window::housing(&TempDir::new("held-read"));
    win.key(egui::Key::Space);
    // One character short of the filter: `house_age > 2`.
    win.type_text(&FILTER[..FILTER.len() - 1]);
    win.app.finish_typed_reads(Duration::from_secs(60));
    win.settle();
    let before = win.grid_rows();
    assert!(
        before != 16_640 && before != 8_831,
        "the shorter filter's own count: {before}"
    );
    win.app.chart_doc().hold_preview_reads(true);
    let started = Instant::now();
    win.type_text("8");
    // Past the pause, so the read of the new text has started and is held.
    std::thread::sleep(Duration::from_millis(400));
    win.settle();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "frames drew while the read was held"
    );
    assert_eq!(
        win.grid_rows(),
        before,
        "the last answered count while the new read is held"
    );
    win.app.chart_doc().hold_preview_reads(false);
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert_eq!(win.grid_rows(), 8_831);
}

#[test]
fn a_kept_statement_rewritten_as_a_filter_of_the_loaded_table_stays_a_step() {
    let (mut win, _f) = Window::housing(&TempDir::new("rewrite"));
    win.keep(BY_AGE);
    // Over the kept statement's grid, the form holds it selected, so the
    // filter typed replaces it.
    win.keep(FILTER);
    let steps = win.app.chart_doc().typed_steps();
    assert_eq!(steps.len(), 1);
    assert_eq!(
        (steps[0].name.as_str(), steps[0].statement.as_str()),
        (STEP, FILTER)
    );
    assert_eq!(win.app.chart_doc().grid_view().condition, None);
}

#[test]
fn a_typed_filter_keeps_the_pending_order() {
    let (mut win, _f) = Window::housing(&TempDir::new("order"));
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: None,
        order: Some("house_age desc".into()),
    });
    win.keep(FILTER);
    assert_eq!(
        win.app.chart_doc().grid_view(),
        &RowsView {
            condition: Some("house_age > 28".into()),
            order: Some("house_age desc".into()),
        }
    );
}

/// **The statistics row is the typed rows'.** While a typed filter is on the
/// form, the column band states the rows the condition keeps, not the loaded
/// table's, and the grid says whose figures they are; Esc gives the band the
/// loaded table's figures back.
#[test]
fn a_typed_filter_draws_the_band_of_the_rows_it_keeps() {
    use brightfield_shell::data_grid::{PreviewStatistics, PREVIEW_STATISTICS};
    let (mut win, _f) = Window::housing(&TempDir::new("band"));
    let valid = |win: &Window| {
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("the grid drew a table")
            .band_named("house_age")
            .expect("the band drew house_age")
            .valid
    };
    assert_eq!(valid(&win), 16_640, "the loaded table's band");
    win.key(egui::Key::Space);
    win.type_text(FILTER);
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    let statistics = win
        .app
        .chart_doc()
        .typed_where_statistics()
        .expect("the typed filter is previewed");
    assert!(
        matches!(statistics, PreviewStatistics::Read(_)),
        "{statistics:?}"
    );
    assert_eq!(statistics.line(), PREVIEW_STATISTICS);
    assert_eq!(
        valid(&win),
        8_831,
        "the band counts the rows the filter keeps"
    );
    let min = statistics
        .facts()
        .and_then(|facts| facts.get("house_age"))
        .and_then(|column| column.min.clone());
    assert_eq!(min.as_deref(), Some("29.0"), "the kept rows' own range");
    win.key(egui::Key::Escape);
    assert_eq!(valid(&win), 16_640, "Esc gives the band back");
}

/// Any other typed statement draws the band of its own result's columns,
/// where the grid drew none before: every row the statement returns, not the
/// first page.
#[test]
fn a_typed_statement_draws_the_band_of_its_own_rows() {
    use brightfield_shell::data_grid::PreviewStatistics;
    let (mut win, _f) = Window::housing(&TempDir::new("band-step"));
    win.key(egui::Key::Space);
    win.type_text(BY_AGE);
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    let preview = win
        .app
        .chart_doc()
        .grid_preview()
        .expect("the statement is previewed");
    assert!(preview.is_typed());
    let statistics = preview.statistics().expect("a typed preview has a band");
    let facts = statistics
        .facts()
        .unwrap_or_else(|| panic!("{statistics:?}"));
    let groups = facts.get("n").expect("the statement's own column").rows;
    assert_eq!(groups, preview.page().expect("rows").rows.len() as u64);
    let drawn = win.app.chart_doc().grid_drawn().expect("the grid drew");
    assert_eq!(
        drawn.band_named("n").expect("the band drew n").valid,
        groups
    );
    assert!(matches!(statistics, PreviewStatistics::Read(_)));
}

impl Window {
    /// Frames until the grid's band has measured the rows its `where` keeps.
    fn await_band(&mut self) {
        let started = Instant::now();
        while self.app.grid_rows_profile_under_way()
            || (self.app.chart_doc().grid_view().condition.is_some()
                && self.app.chart_doc().grid_band_condition().is_none())
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "the band's read of the filtered rows did not finish"
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    /// What the grid's header band says of `column`: its rows and minimum.
    fn band(&self, column: &str) -> (u64, f64) {
        let facts = self.app.chart_doc().grid_band_facts();
        let column = facts.get(column).expect("the band describes the column");
        let min = column
            .min
            .as_deref()
            .and_then(|m| m.parse().ok())
            .expect("a numeric minimum");
        (column.rows, min)
    }
}

/// **A typed filter's rows are what the header band and the status band
/// describe**: once kept, the band's counts and ranges are the rows the
/// condition keeps, and the status band counts them; with the condition
/// gone, both describe the whole table again.
#[test]
fn a_kept_typed_filter_narrows_the_header_band_and_the_status_count() {
    let (mut win, _f) = Window::housing(&TempDir::new("band"));
    let (rows, min) = win.band("house_age");
    assert_eq!(rows, 16_640);
    assert!(min <= 28.0, "the whole table's youngest house: {min}");
    win.keep(FILTER);
    win.await_band();
    assert_eq!(
        win.app.chart_doc().grid_band_condition(),
        Some("house_age > 28")
    );
    let (rows, min) = win.band("house_age");
    assert_eq!(rows, 8_831, "the band counts the rows the filter keeps");
    assert!(min > 28.0, "the band's range starts past the filter: {min}");
    assert_eq!(
        win.band("median_income").0,
        8_831,
        "a column the condition does not name is measured over the same rows"
    );
    let moments = win
        .app
        .chart_doc()
        .grid_band_facts()
        .get("house_age")
        .and_then(|c| c.moments.clone())
        .expect("house_age has moments");
    let counted: u64 = match &moments.distribution {
        brightfield_engine::profile::Distribution::Values(values) => {
            values.iter().map(|(_, n)| n).sum()
        }
        brightfield_engine::profile::Distribution::Bins(bins) => bins.iter().sum(),
    };
    assert_eq!(counted, 8_831, "the histogram counts the filtered rows");
    let count = win
        .app
        .status_count_words()
        .expect("the status band counts");
    assert!(
        count.starts_with("8,831"),
        "the status band counts the filtered rows: {count:?}"
    );

    win.app.chart_doc_mut().apply_grid_view(RowsView::default());
    win.settle();
    assert_eq!(win.app.chart_doc().grid_band_condition(), None);
    assert_eq!(win.band("house_age").0, 16_640);

    win.keep(FILTER);
    win.await_band();
    assert_eq!(
        win.app.chart_doc().grid_band_condition(),
        Some("house_age > 28"),
        "the same condition kept again is measured again"
    );
    assert_eq!(win.band("house_age").0, 8_831);
}

/// **The Columns tab describes a typed statement's own rows**, as the band
/// does: the statement's columns, read from its rows.
#[test]
fn a_typed_statement_feeds_the_column_explorer_its_own_rows() {
    use brightfield_shell::window::RightRailTab;
    let (mut win, _f) = Window::housing(&TempDir::new("explorer-step"));
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.key(egui::Key::Space);
    win.type_text(BY_AGE);
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    let columns: Vec<String> = win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .rows
        .iter()
        .map(|row| row.column.clone())
        .collect();
    assert_eq!(columns, ["house_age", "n"]);
    assert_eq!(
        win.app.right_rail_labels().first().map(String::as_str),
        Some("Columns (2)")
    );
}

/// The preview holds the filter's first page, so the table ends at that
/// page's last row however far it is scrolled, and the band at the foot says
/// which rows those are.
#[test]
fn a_typed_filters_preview_ends_at_the_last_row_it_read() {
    let (mut win, _f) = Window::housing(&TempDir::new("scroll"));
    win.key(egui::Key::Space);
    win.type_text(FILTER);
    assert!(win.app.finish_typed_reads(Duration::from_secs(60)));
    win.settle();
    let at = {
        let table = win.app.chart_doc().grid_drawn().expect("a drawn table");
        let (_, cell, clip) = table.row_cells.last().expect("a drawn row");
        cell.intersect(*clip).left_center() + egui::vec2(4.0, 0.0)
    };
    win.run(vec![
        egui::Event::PointerMoved(at),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -1_000_000.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    for _ in 0..10 {
        win.settle();
    }
    let doc = win.app.chart_doc();
    let table = doc.grid_drawn().expect("a drawn table");
    assert_eq!(
        table.row_cells.last().map(|(row, _, _)| row + 1),
        Some(PREVIEW_ROWS),
        "the scroll ends at the last row read"
    );
    assert!(
        table.row_cells[0].0 > 0,
        "the wheel scrolled the grid: {:?}",
        table.row_cells
    );
    assert_eq!(
        doc.foot_drawn().expect("the foot band").count,
        "first 128 of 8,831 rows \u{b7} 9 columns"
    );
}

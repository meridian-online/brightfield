//! **The part of a statement at the cursor**: with the statement form's
//! cursor in a CTE or a subquery, the grid previews that part's rows and the
//! line above the grid names it; back in the statement's own query, the grid
//! shows the whole statement again. What keeping makes stays the whole
//! statement's.

use std::time::Duration;

use crate::support::harness::{press, runner};
use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

const PATIENCE: Duration = Duration::from_secs(60);

/// A headless window over the housing file, with the chart palette open.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    _folder: tempfile::TempDir,
}

impl Window {
    fn open() -> Self {
        use_own_preview_gate_on_this_thread();
        let folder = tempfile::tempdir().expect("a folder for the housing file");
        let data = folder.path().join(starts::HOUSING_FILE);
        std::fs::write(&data, include_bytes!("data/california_housing.parquet"))
            .expect("the housing file writes");
        let history = brightfield_protocol::HistoryStore::At(folder.path().join("history"));
        let boot = Boot::data_file(&data.to_string_lossy()).expect("the housing file opens");
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner()))
                .keeping_history(Some(history)),
            ctx: egui::Context::default(),
            time: 0.0,
            _folder: folder,
        };
        win.settle();
        win.key(egui::Key::Space);
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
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

    /// Press `key` `times` times in one frame.
    fn keys(&mut self, key: egui::Key, times: usize) {
        self.run(vec![press(key, egui::Modifiers::NONE); times]);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.settle();
    }

    /// Type the lines of a statement with Enter between them, the cursor
    /// left at the end of the last.
    fn state(&mut self, lines: &[&str]) {
        let (first, rest) = lines[0].split_once(' ').expect("two words");
        self.type_text(first);
        self.type_text(&format!(" {rest}"));
        for line in &lines[1..] {
            self.key(egui::Key::Enter);
            self.type_text(line);
        }
    }

    /// Wait for the statement's read and the part's, then draw the grid.
    fn read(&mut self) {
        assert!(
            self.app.finish_typed_reads(PATIENCE),
            "the statement was never read"
        );
        // The part is found from where the cursor was drawn.
        self.settle();
        assert!(
            self.app.finish_typed_part_read(PATIENCE),
            "the part at the cursor was never read"
        );
        self.settle();
    }

    /// The preview page's columns and the text of each of its rows.
    fn page(&self) -> (Vec<String>, Vec<Vec<String>>) {
        let page = self
            .app
            .chart_doc()
            .grid_preview()
            .and_then(|p| p.page())
            .expect("the grid holds a preview page");
        (
            page.columns.iter().map(|c| c.name.clone()).collect(),
            page.rows
                .iter()
                .map(|row| row.iter().map(|c| c.full().to_owned()).collect())
                .collect(),
        )
    }
}

#[test]
fn the_cte_at_the_cursor_is_previewed_and_named_and_the_whole_statement_after_it() {
    let mut win = Window::open();
    win.state(&[
        "with old as (select house_age from california_housing where house_age >= 52)",
        "select count(*) as n from old",
    ]);
    win.read();
    // The cursor is in the statement's own query: the whole statement.
    assert_eq!(win.app.typed_part(), None);
    assert_eq!(win.app.typed_part_line(), None);
    let (columns, rows) = win.page();
    assert_eq!(columns, ["n"]);
    assert_eq!(rows.len(), 1);
    let (_, marked) = win.app.typed_marked().expect("the field marks the caret");
    assert!(marked.clause.is_some(), "the statement's query is washed");

    // Back over the last line and the bracket that closes the CTE, so the
    // cursor stands inside the CTE's brackets.
    let back = "select count(*) as n from old".len() + 2;
    win.keys(egui::Key::ArrowLeft, back);
    win.read();
    let part = win.app.typed_part().expect("the cursor is in the CTE");
    assert_eq!(part.name.as_deref(), Some("old"));
    assert_eq!(
        win.app.typed_part_line().as_deref(),
        Some("Previewing old, the part of the statement at the cursor")
    );
    let (columns, rows) = win.page();
    assert_eq!(columns, ["house_age"]);
    assert!(rows.len() > 1, "the CTE's rows, not the count");
    let (text, marked) = win.app.typed_marked().expect("the field marks the caret");
    assert_eq!(
        &text[marked.clause.expect("the CTE's query is washed")],
        "select house_age from california_housing where house_age >= 52"
    );
    // Keeping is still the whole statement's.
    assert_eq!(win.app.typed_said().as_deref(), Some("a SQL step"));

    // Half typed, the CTE and the statement are both refused: the CTE's
    // last rows stay, under its name, rather than older rows of the whole.
    win.type_text(" and");
    win.read();
    assert_eq!(
        win.app.typed_part_line().as_deref(),
        Some("Previewing old, the part of the statement at the cursor")
    );
    assert_eq!(win.page().0, ["house_age"]);
    assert!(
        win.app
            .chart_doc()
            .grid_preview()
            .is_some_and(|p| p.is_faded()),
        "the CTE's last rows are drawn faded"
    );
    // Typing on in the refused CTE keeps them faded while the edit waits to
    // be read, rather than drawing them whole between pauses.
    win.type_text("x");
    assert!(
        win.app
            .chart_doc()
            .grid_preview()
            .is_some_and(|p| p.is_faded()),
        "still faded while the next edit waits"
    );
    win.keys(egui::Key::Backspace, 1);
    win.read();
    win.keys(egui::Key::Backspace, " and".len());
    win.read();
    assert!(
        win.app
            .chart_doc()
            .grid_preview()
            .is_some_and(|p| !p.is_faded()),
        "whole again once the CTE reads"
    );

    // Forward again: the whole statement.
    win.keys(egui::Key::ArrowRight, back);
    win.read();
    assert_eq!(win.app.typed_part(), None);
    assert_eq!(win.app.typed_part_line(), None);
    assert_eq!(win.page().0, ["n"]);
}

#[test]
fn a_subquery_that_cannot_be_read_alone_says_why_over_the_whole_statement() {
    let mut win = Window::open();
    win.state(&[
        "select house_age from california_housing c where house_age = (",
        "select max(house_age) from california_housing where population = c.population)",
    ]);
    // The cursor stands after the closing bracket: move it inside.
    win.key(egui::Key::ArrowLeft);
    win.read();
    let part = win.app.typed_part().expect("the cursor is in the subquery");
    assert_eq!(part.name, None);
    let line = win.app.typed_part_line().expect("a line above the grid");
    assert!(
        line.starts_with(
            "Cannot preview the subquery on its own, so the whole statement is shown: "
        ),
        "{line}"
    );
    assert_eq!(win.page().0, ["house_age"], "the whole statement's rows");
}

#[test]
fn an_empty_cte_says_it_returned_no_rows_not_the_statement() {
    let mut win = Window::open();
    let last = "select count(*) as n from old";
    win.state(&[
        "with old as (select house_age from california_housing where house_age > 9000)",
        last,
    ]);
    win.keys(egui::Key::ArrowLeft, last.len() + 2);
    win.read();
    let preview = win.app.chart_doc().grid_preview().expect("a preview");
    assert!(preview.is_part(), "the rows are the CTE's");
    assert!(preview.page().is_some_and(|p| p.rows.is_empty()));
    let statistics = preview.statistics().expect("the band's line").part_line();
    assert!(
        statistics.contains("the part at the cursor"),
        "{statistics}"
    );
}

#[test]
fn a_derived_table_is_named_by_its_alias() {
    let mut win = Window::open();
    win.state(&[
        "select * from (select house_age, count(*) as n from california_housing group by 1) as by_age",
        "order by n desc",
    ]);
    win.keys(
        egui::Key::ArrowLeft,
        "order by n desc".len() + ") as by_age".len() + 2,
    );
    win.read();
    let part = win
        .app
        .typed_part()
        .expect("the cursor is in the derived table");
    assert_eq!(part.name.as_deref(), Some("by_age"));
    assert_eq!(
        win.app.typed_part_line().as_deref(),
        Some("Previewing by_age, the part of the statement at the cursor")
    );
    assert_eq!(win.page().0, ["house_age", "n"]);
}

#[test]
fn a_filter_whose_subquery_cannot_be_read_alone_says_why_over_its_rows() {
    let mut win = Window::open();
    win.state(&[
        "select * from california_housing where house_age = (",
        "select max(house_age) from california_housing b where b.population = california_housing.population)",
    ]);
    win.key(egui::Key::ArrowLeft);
    win.read();
    assert!(
        win.app
            .typed_said()
            .is_some_and(|said| said.starts_with("filter-rows on california_housing")),
        "the whole statement is still a filter: {:?}",
        win.app.typed_said()
    );
    let line = win.app.typed_part_line().expect("a line above the grid");
    assert!(
        line.starts_with("Cannot preview the subquery on its own"),
        "{line}"
    );
}

/// A part's profile stopped by an edit is read again when the text comes
/// back to it, rather than left saying it was stopped.
#[test]
fn a_parts_profile_stopped_by_an_edit_is_read_again_on_coming_back() {
    use brightfield_engine::FileReader;
    use brightfield_shell::run::Runner;
    use brightfield_shell::typed_sql::{
        PartView, TypedProfile, TypedReads, TypedSource, TYPED_PAUSE,
    };
    use std::time::Instant;

    use_own_preview_gate_on_this_thread();
    let source = TypedSource {
        data: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing.parquet"),
        reader: FileReader::Parquet,
        root_table: "california_housing".into(),
        steps: Vec::new(),
        order: None,
        runner: Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))),
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: Default::default(),
    };
    let mut r = TypedReads::new(source, TYPED_PAUSE, || {});
    let until = Instant::now() + PATIENCE;
    let wait = |r: &mut TypedReads, done: &dyn Fn(&TypedReads) -> bool| {
        while !done(r) {
            assert!(Instant::now() < until, "no answer in time");
            r.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let text = "with old as (select * from california_housing where house_age >= 52) \
                select count(*) from old";
    let caret = text.find(">= 52").expect("the CTE's condition");
    r.edit(text, Instant::now());
    // The parser opens on a worker; the part is found once it has.
    while r.part().is_none() {
        assert!(Instant::now() < until, "the part was never found");
        r.caret_at(text, caret);
        r.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    r.hold_profiles(true);
    r.ask_part();
    wait(&mut r, &|r| {
        matches!(r.part_view(), Some(PartView::Rows(_)))
    });
    let profile = |r: &TypedReads| match r.part_view() {
        Some(PartView::Rows(part)) => part.profile.clone(),
        _ => panic!("the part's rows are shown"),
    };
    assert_eq!(
        profile(&r),
        TypedProfile::Reading,
        "held before it profiles"
    );
    r.edit("select 1", Instant::now());
    r.edit(text, Instant::now());
    assert_eq!(profile(&r), TypedProfile::Stopped, "the edit stopped it");
    r.hold_profiles(false);
    r.ask_part();
    wait(&mut r, &|r| r.part_answered());
    assert!(
        matches!(profile(&r), TypedProfile::Read(..)),
        "read again: {:?}",
        profile(&r)
    );
}

#[test]
fn two_subqueries_with_the_same_query_are_each_named_by_their_own_alias() {
    let mut win = Window::open();
    let text = "select * from (select house_age from california_housing limit 3) a \
                union all select * from (select house_age from california_housing limit 3) b";
    win.state(&[text]);
    win.keys(egui::Key::ArrowLeft, ") b".len());
    win.read();
    assert_eq!(
        win.app.typed_part_line().as_deref(),
        Some("Previewing b, the part of the statement at the cursor")
    );
    let into_a = text.len() - text.find(") a").expect("the first alias");
    win.keys(egui::Key::ArrowLeft, into_a - ") b".len());
    win.read();
    assert_eq!(
        win.app.typed_part_line().as_deref(),
        Some("Previewing a, the part of the statement at the cursor")
    );
}

#[test]
fn another_parts_rows_are_not_brought_back_under_the_part_at_the_cursor() {
    let mut win = Window::open();
    let last = "select * from old o where population = \
                (select max(population) from california_housing where house_age = o.house_age)";
    win.state(&[
        "with old as (select * from california_housing where house_age >= 52)",
        last,
    ]);
    win.keys(egui::Key::ArrowLeft, last.len() + 2);
    win.read();
    assert_eq!(
        win.app.typed_part_line().as_deref(),
        Some("Previewing old, the part of the statement at the cursor")
    );
    // Into the correlated subquery, just before its closing bracket.
    win.keys(egui::Key::ArrowRight, last.len() + 1);
    win.read();
    let line = win.app.typed_part_line().expect("a line above the grid");
    assert!(line.starts_with("Cannot preview the subquery"), "{line}");
    // Half typed there, nothing reads; the CTE's rows do not come back,
    // neither while the edit waits to be read nor once it is refused.
    win.type_text(" and");
    let line = win.app.typed_part_line();
    assert!(
        !line.as_deref().is_some_and(|l| l.contains("old")),
        "{line:?}"
    );
    win.read();
    let line = win.app.typed_part_line();
    assert!(
        !line.as_deref().is_some_and(|l| l.contains("old")),
        "{line:?}"
    );
    // Back to the CTE, and again into the subquery: half typed there, the
    // CTE's rows still do not come back.
    win.keys(egui::Key::Backspace, " and".len());
    win.read();
    win.keys(egui::Key::ArrowLeft, last.len() + 1);
    win.read();
    assert_eq!(
        win.app.typed_part_line().as_deref(),
        Some("Previewing old, the part of the statement at the cursor")
    );
    win.keys(egui::Key::ArrowRight, last.len() + 1);
    win.read();
    win.type_text(" and");
    let line = win.app.typed_part_line();
    assert!(
        !line.as_deref().is_some_and(|l| l.contains("old")),
        "{line:?}"
    );
}

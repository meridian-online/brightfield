//! **Names offered as a statement is typed**: the Protocol's tables where a
//! table is named, and the columns of the tables the statement reads
//! elsewhere, listed at the statement form's caret.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::support::harness::{button, press, runner};
use brightfield_engine::FileReader;
use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::generated::{GeneratedStep, StepEffect};
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::typed_sql::{TypedReads, TypedSource, TYPED_PAUSE};
use brightfield_shell::window::{Boot, MeridianApp};

const PATIENCE: Duration = Duration::from_secs(60);

/// A headless window over the housing file, with the statement form's palette
/// open.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    /// Holds the data file, and the history kept of it, for as long as the
    /// window stands.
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
        self.run_after(1.0, events);
    }

    /// Draw a frame `seconds` after the last.
    fn run_after(&mut self, seconds: f64, events: Vec<egui::Event>) {
        self.time += seconds;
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

    /// Draw until nothing the names come from is being read.
    fn settle(&mut self) {
        let until = Instant::now() + PATIENCE;
        loop {
            for _ in 0..3 {
                self.run(Vec::new());
            }
            if !self.app.typed_names_pending() {
                return;
            }
            assert!(Instant::now() < until, "the names were never read");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![press(key, egui::Modifiers::NONE)]);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.settle();
    }

    /// Press and let go at `at` a frame apart, as a hand does, and soon enough
    /// for egui to take it as a click.
    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.run(vec![button(at, true)]);
        self.run_after(0.1, vec![button(at, false)]);
        self.settle();
    }

    /// Type `text` on the open form: its first word turns the palette into
    /// the form, and the rest is typed there.
    fn state(&mut self, text: &str) {
        let (first, rest) = text.split_once(' ').expect("two words");
        self.type_text(first);
        self.type_text(&format!(" {rest}"));
    }

    fn names(&self) -> Vec<String> {
        self.app.typed_names().into_iter().map(|(n, _)| n).collect()
    }

    fn statement(&self) -> &str {
        self.app.typed_statement().expect("the form is open")
    }
}

#[test]
fn a_table_is_offered_after_from_and_enter_takes_it() {
    let mut win = Window::open();
    win.state("select * from cal");
    assert_eq!(win.names(), ["california_housing"]);
    win.key(egui::Key::Enter);
    assert_eq!(win.statement(), "select * from california_housing");
    assert!(win.names().is_empty(), "the list closes on the name taken");
    // The caret is after the name and the field has the keys.
    win.type_text(" where hou");
    assert_eq!(
        win.statement(),
        "select * from california_housing where hou"
    );
    // The columns that hold the letters, and no function or keyword.
    assert_eq!(win.names(), ["house_age", "median_house_value"]);
    win.key(egui::Key::ArrowDown);
    win.key(egui::Key::Tab);
    assert_eq!(
        win.statement(),
        "select * from california_housing where median_house_value"
    );
    win.type_text(" > 3");
    assert!(win.app.finish_typed_reads(PATIENCE));
    assert!(
        win.app
            .typed_said()
            .is_some_and(|said| said.starts_with("filter-rows on california_housing")),
        "{:?}",
        win.app.typed_said()
    );
}

#[test]
fn esc_closes_the_list_and_then_the_form() {
    let mut win = Window::open();
    win.state("select * from california_housing where hou");
    assert!(!win.names().is_empty());
    win.key(egui::Key::Escape);
    assert!(win.names().is_empty());
    assert_eq!(
        win.statement(),
        "select * from california_housing where hou"
    );
    win.key(egui::Key::Escape);
    assert_eq!(win.app.typed_statement(), None);
}

#[test]
fn enter_adds_a_line_where_no_name_is_offered() {
    let mut win = Window::open();
    // A whole name, an alias and a keyword: each has columns that hold its
    // letters.
    for line in [
        "select avg_rooms, count(*) as h",
        "from california_housing h",
        "order by avg_rooms desc",
    ] {
        if win.app.typed_statement().is_none() {
            win.state(line);
        } else {
            win.type_text(line);
        }
        assert!(win.names().is_empty(), "{line}: {:?}", win.names());
        win.key(egui::Key::Enter);
    }
    assert_eq!(
        win.statement(),
        "select avg_rooms, count(*) as h\nfrom california_housing h\norder by avg_rooms desc\n"
    );
}

#[test]
fn ctrl_space_lists_every_column_and_a_moved_caret_closes_it() {
    let mut win = Window::open();
    win.state("select * from california_housing where ");
    assert!(win.names().is_empty(), "nothing is typed of a name");
    win.run(vec![press(egui::Key::Space, egui::Modifiers::CTRL)]);
    win.settle();
    assert!(win.names().contains(&"median_income".to_string()));
    win.key(egui::Key::ArrowLeft);
    assert!(win.names().is_empty());
}

#[test]
fn a_click_takes_a_name_and_the_field_keeps_the_keys() {
    let mut win = Window::open();
    win.state("select * from california_housing where hou");
    let (name, row) = win.app.typed_names()[1].clone();
    let at = row.center();
    win.click(at);
    win.type_text(" > 3");
    assert_eq!(
        win.statement(),
        format!("select * from california_housing where {name} > 3")
    );
}

#[test]
fn a_press_beside_the_list_closes_it() {
    let mut win = Window::open();
    win.state("select * from california_housing where hou");
    assert!(!win.names().is_empty());
    let at = egui::pos2(1400.0, 860.0);
    win.click(at);
    assert!(win.names().is_empty());
}

/// The housing file with the steps `(name, statement, reads)` after its load.
fn source(steps: &[(&str, &str, &str)]) -> TypedSource {
    use_own_preview_gate_on_this_thread();
    TypedSource {
        data: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing.parquet"),
        reader: FileReader::Parquet,
        root_table: "california_housing".into(),
        steps: steps
            .iter()
            .map(|(name, statement, reads)| GeneratedStep {
                name: (*name).into(),
                effect: StepEffect::Sql,
                on: (*reads).into(),
                reads: vec![(*reads).into()],
                argument: (*statement).into(),
                extensions: Vec::new(),
            })
            .collect(),
        order: None,
        runner: None,
        shown: Default::default(),
        casts: Vec::new(),
        file_roots: Vec::new(),
        load_extensions: Vec::new(),
        extensions: Default::default(),
    }
}

/// The names `r` offers at the `|` of `marked`, once its workers are done,
/// each as it would be written.
fn offered(r: &mut TypedReads, marked: &str) -> Vec<String> {
    let caret = marked.find('|').expect("a caret");
    let text = marked.replace('|', "");
    let until = Instant::now() + PATIENCE;
    loop {
        let names = r.names_at(&text, caret, false);
        if !r.names_pending() {
            // What landed between the call and the question is taken up here.
            let names = r.names_at(&text, caret, false).or(names);
            let items = names.map(|n| n.items).unwrap_or_default();
            return items.iter().map(|i| i.insert_text()).collect();
        }
        assert!(Instant::now() < until, "{marked}: never read");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn only_the_columns_of_the_tables_the_statement_reads_are_offered() {
    let mut r = TypedReads::new(
        source(&[
            (
                "boats",
                "select house_age as houseboat, 1 as \"Big House\" from california_housing",
                "california_housing",
            ),
            ("broken", "select * from no_such_table", "no_such_table"),
        ]),
        TYPED_PAUSE,
        || {},
    );
    let housing = ["house_age", "median_house_value"];
    assert_eq!(
        offered(&mut r, "select hou| from california_housing"),
        housing
    );
    assert_eq!(
        offered(&mut r, "select hou| from boats"),
        ["houseboat", "\"Big House\""],
        "a step's columns, quoted where a bare name would not parse"
    );
    assert_eq!(
        offered(
            &mut r,
            "select b.hou| from california_housing h join boats b on true"
        ),
        ["houseboat", "\"Big House\""],
        "a table's alias narrows them to its own"
    );
    assert_eq!(
        offered(&mut r, "select hou| from california_housing, boats"),
        [
            "house_age",
            "houseboat",
            "\"Big House\"",
            "median_house_value"
        ]
    );
    assert_eq!(offered(&mut r, "select * from bo|"), ["boats"]);
    assert_eq!(offered(&mut r, "select hou|"), [""; 0], "no table is named");
    // A step that cannot be made offers nothing, and spoils no other table.
    assert_eq!(offered(&mut r, "select hou| from broken"), [""; 0]);
    assert_eq!(
        offered(&mut r, "select hou| from california_housing"),
        housing
    );
}

#[test]
fn a_cte_hides_the_table_of_its_name_from_the_statement_after_it() {
    let mut r = TypedReads::new(source(&[]), TYPED_PAUSE, || {});
    let cte = "with california_housing as (select hou| from california_housing) select 1";
    assert_eq!(offered(&mut r, cte), ["house_age", "median_house_value"]);
    let after = "with california_housing as (select 1 as one) select hou| from california_housing";
    assert_eq!(offered(&mut r, after), ["california_housing"]);
    assert_eq!(
        offered(&mut r, "with recent as (select 1) select * from rec|"),
        ["recent"]
    );
}

/// A statement is typed from left to right, so the bracket around the caret is
/// usually still open.
#[test]
fn a_bracket_still_open_offers_the_columns_read_inside_it() {
    let boats = "select house_age as houseboat, 1 as skipper from california_housing";
    let mut r = TypedReads::new(
        source(&[("boats", boats, "california_housing")]),
        TYPED_PAUSE,
        || {},
    );
    let housing = ["house_age", "median_house_value"];
    for typed in [
        "with a as (select house_age from california_housing where hou|",
        "with a as (select * from california_housing h where h.hou|",
        "with a as (select 1 from boats where skipper > (select 1 from california_housing where hou|",
        "select * from boats where skipper > (select max(house_age) from california_housing where hou|",
        "select * from california_housing where abs(hou|",
        "select * from boats where skipper > (select 1 from california_housing where hou|) limit 1",
    ] {
        assert_eq!(offered(&mut r, typed), housing, "{typed}");
    }
    // The CTEs of the queries around a subquery are in its reach.
    assert_eq!(
        offered(
            &mut r,
            "with recent as (select 1) select * from boats where skipper in (select 1 from rec|"
        ),
        ["recent"]
    );
    // Once the bracket is closed, the table outside it is read again.
    assert_eq!(
        offered(
            &mut r,
            "select * from boats where skipper > (select 1 from california_housing) and hou|"
        ),
        ["houseboat"]
    );
}

#[test]
fn statement_card_marks_follow_read_step_tables_without_leaking_loaded_table() {
    use brightfield_engine::{ColumnProfile, SemanticType, ValueCheck};
    use brightfield_shell::column_header::ColumnBandFacts;
    use brightfield_shell::one_step::facts_of_column;
    use meridian_design::semantic::ColumnKind;

    // `boats` defines a unique numeric column (`houseboat`) and redefines
    // `ocean_proximity` as BIGINT, whereas the loaded `california_housing`
    // table has `ocean_proximity` as a labelled Place VARCHAR.
    let boats_sql =
        "select house_age as houseboat, 1::BIGINT as ocean_proximity from california_housing";
    let mut r = TypedReads::new(
        source(&[("boats", boats_sql, "california_housing")]),
        TYPED_PAUSE,
        || {},
    );
    let loaded_facts = ColumnBandFacts::new(&[
        facts_of_column(&ColumnProfile {
            name: "ocean_proximity".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 3,
            distinct_approximate: false,
            min: None,
            max: None,
            semantic: SemanticType::Labelled {
                label: "geography.location.city".to_owned(),
                confidence: 0.99,
                check: ValueCheck::NoConstraint,
            },
            top: None,
            moments: None,
            temporal: None,
            top_values: Vec::new(),
            example: None,
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }),
        facts_of_column(&ColumnProfile {
            name: "house_age".to_owned(),
            type_name: "DOUBLE".to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 5,
            distinct_approximate: false,
            min: None,
            max: None,
            semantic: SemanticType::Unlabelled,
            top: None,
            moments: None,
            temporal: None,
            top_values: Vec::new(),
            example: None,
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }),
    ]);

    let sql = "select houseboat, ocean_proximity from boats";
    let deadline = Instant::now() + Duration::from_secs(10);
    let marks = loop {
        let m = r.column_marks_for(sql, &loaded_facts);
        if m.get("houseboat").is_some() {
            break m;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for boats columns in column_marks_for"
        );
        std::thread::sleep(Duration::from_millis(5));
    };

    let refs: Vec<(&str, Option<ColumnKind>, &'static str)> = marks
        .referenced_in_sql(sql)
        .into_iter()
        .map(|m| (m.column.as_str(), m.kind, m.glyph.name()))
        .collect();
    assert_eq!(
        refs,
        vec![
            ("houseboat", Some(ColumnKind::Number), "hash"),
            ("ocean_proximity", Some(ColumnKind::Number), "hash"),
        ],
        "boats columns get their own marks without inheriting california_housing's Place mark"
    );

    // When reading california_housing itself, loaded semantic marks remain intact.
    let housing_sql = "select ocean_proximity, house_age from california_housing";
    let housing_marks = r.column_marks_for(housing_sql, &loaded_facts);
    let housing_refs: Vec<(&str, Option<ColumnKind>, &'static str)> = housing_marks
        .referenced_in_sql(housing_sql)
        .into_iter()
        .map(|m| (m.column.as_str(), m.kind, m.glyph.name()))
        .collect();
    assert_eq!(
        housing_refs,
        vec![
            ("ocean_proximity", Some(ColumnKind::Place), "map-pin"),
            ("house_age", Some(ColumnKind::Number), "hash"),
        ]
    );
}

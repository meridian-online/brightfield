//! `parse-address` in the window: split a column of United States addresses
//! into its parts with pre-lock `us_address_standardizer` extension loading,
//! from its key, the palette and a header's menu; keep on Enter, Save, reopen
//! and run.

use std::time::{Duration, Instant};

use brightfield_shell::operation_ui::parse_address::PREFIX_FIELD;

use crate::support::operations::OpWindow;

const FIXTURE: &str = "offices.csv";

/// Three offices: a full address, one with a unit, and one with no address.
const OFFICES: &str = "id,addr\n\
     1,\"1600 Pennsylvania Ave NW, Washington, DC 20500\"\n\
     2,\"350 Fifth Avenue Suite 3300, New York, NY 10118\"\n\
     3,\n";

/// The same offices in a table that already holds a column named `address_city`.
const OFFICES_WITH_CITY: &str = "id,addr,address_city\n\
     1,\"1600 Pennsylvania Ave NW, Washington, DC 20500\",capital\n";

fn offices() -> OpWindow {
    OpWindow::on_inline_csv_prepared(FIXTURE, OFFICES, |_| {})
}

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_making(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn start_with_key(win: &mut OpWindow) {
    win.cursor_on("addr");
    until_making(win, |win| win.press("ctrl-u"));
    win.settle_reads();
}

#[test]
fn us_addresses_are_split_previewed_kept_saved_reopened_and_run() {
    let mut win = offices();
    start_with_key(&mut win);
    let draft = win.making().expect("parse-address draft");
    assert_eq!(draft.long_name, "parse-address");
    assert_eq!(draft.value("column"), Some("addr"));
    assert_eq!(draft.value("prefix"), None, "arc's prefix stands");

    // The preview is an answer as the form opens: the source column, then fifteen parts.
    assert!(!win.grid_faded(), "{:?}", win.said());
    let columns = win.grid_columns();
    assert_eq!(&columns[..2], ["id", "addr"], "{columns:?}");
    assert_eq!(columns.len(), 2 + 15, "{columns:?}");
    for part in [
        "address_street_number",
        "address_city",
        "address_state",
        "address_zip",
    ] {
        assert!(columns.iter().any(|c| c == part), "{part} in {columns:?}");
    }
    assert_eq!(
        win.grid_cell(0, "address_street_number").as_deref(),
        Some("1600")
    );
    assert_eq!(win.grid_cell(0, "address_state").as_deref(), Some("DC"));
    assert_eq!(win.grid_cell(0, "address_zip").as_deref(), Some("20500"));
    assert!(
        win.grid_cell(0, "address_city")
            .is_some_and(|city| city.eq_ignore_ascii_case("washington")),
        "{:?}",
        win.grid_cell(0, "address_city")
    );
    assert_eq!(win.grid_cell(1, "address_zip").as_deref(), Some("10118"));
    // A row with no address gives no parts, and does not stop the rest.
    assert_eq!(win.grid_cell(2, "address_zip").as_deref(), Some("NULL"));
    assert_eq!(win.grid_cell(2, "address_city").as_deref(), Some("NULL"));

    // A prefix typed renames every new column.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new(PREFIX_FIELD)));
    win.settle();
    win.type_text("office_");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    let columns = win.grid_columns();
    assert!(columns.iter().any(|c| c == "office_city"), "{columns:?}");
    assert!(!columns.iter().any(|c| c == "address_city"), "{columns:?}");

    // Turning the toggle off drops the address column itself.
    win.click_text("Keep the address column");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    let columns = win.grid_columns();
    assert!(!columns.iter().any(|c| c == "addr"), "{columns:?}");
    assert_eq!(columns.len(), 1 + 15, "{columns:?}");
    assert_eq!(
        win.making()
            .and_then(|d| d.value("keep_source").map(str::to_string))
            .as_deref(),
        Some("false")
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "offices_address_addr");
    assert_eq!(win.snapshot(), before, "keeping writes no file");

    win.save().expect("save records parse-address");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "offices_address_addr"),
        "{:?}",
        win.manifest_steps()
    );
    let model = win.model_of("offices_address_addr");
    assert!(
        model.contains("addrust_parse("),
        "arc wrote the model:\n{model}"
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("offices_address_addr");
    reopened.wait_for_preview();
    let columns = reopened.preview_columns();
    assert_eq!(columns.len(), 1 + 15, "{columns:?}");
    assert!(columns.iter().any(|c| c == "office_zip"), "{columns:?}");

    // Run through arc, and read the table it made.
    let ctx = reopened.ctx.clone();
    assert!(reopened.app.run_protocol(&ctx), "Run is taken");
    let start = Instant::now();
    while reopened.app.run_in_progress() || !reopened.step_ran("offices_address_addr") {
        assert!(
            start.elapsed() < Duration::from_secs(180),
            "the run did not finish: {:?}",
            reopened.banners()
        );
        std::thread::sleep(Duration::from_millis(25));
        reopened.run(Vec::new());
    }
    let manifest = arc::spec::Manifest::load(reopened.dir()).expect("the manifest loads");
    let db = manifest
        .db_path(reopened.dir())
        .expect("the manifest names a database");
    let conn = duckdb::Connection::open(&db).expect("the Protocol's database opens");
    let zips: Vec<Option<String>> = conn
        .prepare("SELECT office_zip FROM offices_address_addr ORDER BY id")
        .expect("the query prepares")
        .query_map([], |row| row.get(0))
        .expect("the query runs")
        .map(|row| row.expect("a row"))
        .collect();
    assert_eq!(
        zips,
        [Some("20500".to_string()), Some("10118".to_string()), None]
    );
}

#[test]
fn us_addresses_start_from_the_palette_and_a_header_menu_with_the_same_draft() {
    let mut win = offices();
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");
    win.key(egui::Key::Escape);
    win.settle();

    // The palette finds it by one of arc's words for it.
    win.cursor_on("addr");
    until_making(&mut win, |win| win.palette("ZIP code"));
    let from_words = win.making().expect("draft from the palette");
    assert_eq!(from_words, from_key);
    win.key(egui::Key::Escape);
    win.settle();

    win.cursor_on("addr");
    until_making(&mut win, |win| {
        win.header_menu("addr", "Split US addresses")
    });
    let from_menu = win.making().expect("draft from header menu");
    assert_eq!(from_menu, from_key);
}

#[test]
fn a_table_that_holds_a_parts_name_says_why_and_keeps_nothing() {
    let mut win = OpWindow::on_inline_csv_prepared(FIXTURE, OFFICES_WITH_CITY, |_| {});
    start_with_key(&mut win);
    assert!(win.making().is_some(), "the draft is open");

    // arc renames a new column to `address_city`, which the table already holds, and
    // DuckDB refuses the rename when the preview runs, so no preview draws over the table's
    // own rows and the band carries the reason.
    assert!(win.grid_columns().is_empty(), "{:?}", win.grid_columns());
    assert!(!win.grid_faded());
    let said = win.said().unwrap_or_default();
    assert!(
        said.contains("address_city"),
        "the reason names the column: {said}"
    );
    win.key(egui::Key::Enter);
    win.settle_reads();
    assert!(
        win.kept().is_empty(),
        "Enter keeps nothing: {:?}",
        win.said()
    );

    // Another prefix clears the clash, and the draft keeps.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new(PREFIX_FIELD)));
    win.settle();
    win.type_text("parsed_");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "parsed_city"),
        "{:?}",
        win.grid_columns()
    );
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
}

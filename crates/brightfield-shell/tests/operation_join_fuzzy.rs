//! `join-fuzzy` in the window: join two tables on approximate string
//! similarity or edit distance. `z` on a cell, "Join on approximate matches"
//! on a header's menu, or the palette opens the spine's pick; Enter on a table
//! opens the form with live preview, and Enter keeps the step
//! (`<table>_fuzzy_joined_<other>`).

use crate::support::operations;

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation;
use brightfield_shell::operation_ui::join_fuzzy::SCORE_COLUMN_FIELD;
use operations::{runner, OpWindow};

const FILE: &str = "with_nulls.csv";
const ROOT: &str = "with_nulls";

/// Save `with_nulls.csv`'s Protocol and record a lookup table `cities` with
/// slightly misspelled city names so approximate matching produces live hits.
fn prepare_cities(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("fixture opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    operation::record_sql(
        &runner(),
        dir,
        "SELECT 'Alamedaa' AS city, 'East Bay' AS region UNION ALL SELECT 'Fresno' AS city, 'Central' AS region",
        "cities",
    )
    .unwrap_or_else(|e| panic!("arc records cities: {e}"));
}

fn window() -> OpWindow {
    OpWindow::on_copy_prepared(FILE, prepare_cities)
}

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_picking(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.app.spine_pick().is_some() {
            let deadline = Instant::now() + Duration::from_secs(60);
            while win
                .app
                .spine_pick()
                .is_some_and(|pick| pick.candidates().iter().any(|c| c.columns.is_none()))
            {
                assert!(Instant::now() < deadline, "the columns never arrived");
                std::thread::sleep(Duration::from_millis(5));
                win.run(Vec::new());
            }
            win.settle();
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn take(win: &mut OpWindow, table: &str) {
    let under = win
        .app
        .spine_pick()
        .and_then(|pick| pick.under_cursor())
        .map(|c| c.table.clone());
    assert_eq!(under.as_deref(), Some(table));
    win.key(egui::Key::Enter);
    assert!(win.making().is_some(), "{:?}", win.said());
    win.settle_reads();
    win.wait_for_preview();
}

fn start_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_picking(win, |win| win.press("z"));
    take(win, "cities");
}

fn retype(win: &mut OpWindow, id: &str, text: &str) {
    let rect = win
        .ctx
        .read_response(egui::Id::new(id))
        .unwrap_or_else(|| panic!("the form drew no field {id}"))
        .rect;
    win.click(rect.center());
    win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
    win.type_text(text);
    win.settle_reads();
}

fn click_exact(win: &mut OpWindow, text: &str) {
    let at = win
        .text_rects
        .iter()
        .rev()
        .find(|(drawn, _)| drawn == text)
        .unwrap_or_else(|| panic!("no exact text {text:?} drawn: {:?}", win.texts))
        .1
        .center();
    win.click(at);
}

#[test]
fn join_fuzzy_previews_live_and_adjusts_threshold_across_metrics() {
    let mut win = window().with_height(1400.0);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("join-fuzzy draft");
    assert_eq!(draft.long_name, "join-fuzzy");
    assert_eq!(draft.on.as_deref(), Some(ROOT));
    assert_eq!(draft.reads, [("other".to_string(), "cities".to_string())]);
    assert_eq!(draft.value("left_column"), Some("city"));
    assert_eq!(draft.value("threshold"), Some("0.8"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"cities_region".to_string()),
        "{:?}",
        win.grid_columns()
    );

    // Switch to Levenshtein: threshold adjusts to integer `2` and preview stays live.
    click_exact(&mut win, "Levenshtein");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("metric"), Some("levenshtein"));
    assert_eq!(draft.value("threshold"), Some("2"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Toggle best match and set a score column.
    win.click_text("best match per row");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("best_only"), Some("true"));

    retype(&mut win, SCORE_COLUMN_FIELD, "dist");
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"dist".to_string()),
        "{:?}",
        win.grid_columns()
    );
}

#[test]
fn join_fuzzy_keeps_saves_and_reopens_with_same_preview_columns() {
    let mut win = window();
    start_with_key(&mut win, "city");
    let columns = win.grid_columns();
    let before = win.snapshot();

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{ROOT}_fuzzy_joined_cities");
    assert_eq!(kept[0].name, name);
    assert!(win.making().is_none());
    assert_eq!(win.snapshot(), before);

    let statement = kept[0].statement.clone();
    win.save()
        .unwrap_or_else(|e| panic!("the Save records: {e}"));
    assert!(win.manifest_steps().contains(&name));
    assert_eq!(win.model_of(&name), statement);

    let mut again = win.reopen();
    assert!(!again.step_ran(&name));
    again.show_grid_of(&name);
    assert_eq!(again.preview_columns(), columns);
}

#[test]
fn join_fuzzy_starts_from_header_menu_and_palette_with_same_draft() {
    let mut win = window();
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = window().with_height(1600.0);
    win.cursor_on("city");
    until_picking(&mut win, |win| {
        win.header_menu("city", "Join on approximate matches");
        win.settle();
    });
    take(&mut win, "cities");
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = window();
    win.cursor_on("city");
    until_picking(&mut win, |win| win.palette("join-fuzzy"));
    take(&mut win, "cities");
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn join_fuzzy_with_no_other_table_says_what_it_needs() {
    let mut win = OpWindow::on_copy_of(FILE);
    win.cursor_on("city");
    for _ in 0..600 {
        win.press("z");
        if !reading_description(&win) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert!(win.app.spine_pick().is_none());
    assert!(win.making().is_none());
    assert_eq!(
        win.said().as_deref(),
        Some("Join on approximate matches needs a second table in the Protocol. Add one first.")
    );
}

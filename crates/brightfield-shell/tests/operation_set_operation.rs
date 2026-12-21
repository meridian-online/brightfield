//! `set-operation` in the window: intersect or subtract rows of the table in
//! front with a second table picked in the spine. `n` on a cell, "Intersect or
//! subtract tables" on a header's menu, or the palette opens the pick; Enter on
//! a table begins the operation with shared columns preselected when the two
//! schemas differ, the form in the inspector's Operation section switches
//! between `INTERSECT` and `EXCEPT` and toggles `ALL`, each edit previews
//! arc's model live, and Enter keeps the step.
//!
//! The folder is a copy of the housing sample with `by_age` recorded through
//! arc, which counts the rows by `house_age`, and arc is the `brightfield-shell`
//! binary cargo built for the suite.

use crate::support::operations;

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};
use operations::{runner, OpWindow};

const SAMPLE: &str = "california_housing_sample.csv";
const ROOT: &str = "california_housing_sample";

/// Save the sample's Protocol into `dir`, so its load is written, and record
/// `by_age` on the loaded table.
fn by_age(dir: &Path) {
    let opened = data_file::open(&dir.join(SAMPLE).to_string_lossy()).expect("the sample opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let request = StepRequest {
        long_name: "summarise-rows".to_string(),
        on: Some(ROOT.to_string()),
        reads: Vec::new(),
        args: vec![
            ("aggregates".to_string(), "count(*) AS n".to_string()),
            ("group_by".to_string(), "house_age".to_string()),
        ],
    };
    operation::record_step(&runner(), dir, "by_age", &request)
        .unwrap_or_else(|e| panic!("arc records by_age: {e}"));
}

/// A window on the sample with `by_age` recorded.
fn window() -> OpWindow {
    OpWindow::on_copy_prepared(SAMPLE, by_age)
}

/// Whether the status band says arc's description is still on its way.
fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

/// Run `start` until arc's description has come and the spine's pick opens,
/// then draw frames until it knows each candidate's columns.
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

/// Take the table under the pick's cursor, which must be `table`, and wait
/// for the set operation's preview.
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

/// Start `set-operation` with `n` on `column`'s cell, taking `by_age`.
fn set_op_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_picking(win, |win| win.press("n"));
    take(win, "by_age");
}

#[test]
fn set_operation_starts_from_a_cell_previews_live_and_switches_kind_and_duplicates() {
    let mut win = window();
    set_op_with_key(&mut win, "house_age");
    let draft = win.making().expect("the set operation is being made");
    assert_eq!(draft.long_name, "set-operation");
    assert_eq!(draft.on.as_deref(), Some(ROOT));
    assert_eq!(draft.reads, [("other".to_string(), "by_age".to_string())]);
    assert_eq!(draft.value("kind"), Some("intersect"));
    assert_eq!(draft.value("columns"), Some("house_age"));
    assert_eq!(draft.value("all"), None);

    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), ["house_age"]);
    let editor = win.editor_text();
    assert!(editor.contains("INTERSECT"), "{editor}");

    // Switch to `except` and enable `ALL`: editor updates to `EXCEPT ALL` and
    // the preview stays live.
    win.click_text("except (only in first)");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("kind"), Some("except"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("keep duplicates (ALL)");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("all"), Some("true"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    let editor = win.editor_text();
    assert!(editor.contains("EXCEPT ALL"), "{editor}");
}

#[test]
fn set_operation_keeps_on_enter_saves_and_reopens_with_same_preview_columns() {
    let mut win = window();
    set_op_with_key(&mut win, "house_age");
    let columns = win.grid_columns();
    let before = win.snapshot();

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{ROOT}_set_by_age");
    assert_eq!(kept[0].name, name);
    assert!(
        kept[0].statement.contains("INTERSECT"),
        "{}",
        kept[0].statement
    );
    assert!(win.making().is_none());
    // Kept, and no file written.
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
fn set_operation_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = window();
    set_op_with_key(&mut win, "house_age");
    let from_key = win.making().expect("the set operation is being made");

    let mut win = window().with_height(1600.0);
    win.cursor_on("house_age");
    until_picking(&mut win, |win| {
        win.header_menu("house_age", "Intersect or subtract tables");
        win.settle();
    });
    take(&mut win, "by_age");
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = window();
    win.cursor_on("house_age");
    until_picking(&mut win, |win| win.palette("set-operation"));
    take(&mut win, "by_age");
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn set_operation_with_no_other_table_says_what_it_needs() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.cursor_on("house_age");
    for _ in 0..600 {
        win.press("n");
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
        Some("Intersect or subtract tables needs a second table in the Protocol. Add one first.")
    );
}

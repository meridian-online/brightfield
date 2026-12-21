//! `join-range` in the window: join two tables by nearest ordered key
//! (`asof`), value in range (`between`), or overlapping intervals (`overlap`).
//! `r` on a cell, "Join on a range or nearest time" on a header's menu, or the
//! palette opens the spine's pick; Enter on a table opens the form with live
//! preview, and Enter keeps the step (`<table>_range_joined_<other>`).

use crate::support::operations;

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation;
use operations::{runner, OpWindow};

const FILE: &str = "with_nulls.csv";
const ROOT: &str = "with_nulls";

/// Prepare an interval-bearing table and a second table `bands` with both a
/// matching ordered key `ts` and range columns `lo`/`hi` so `asof`, `between`,
/// and `overlap` all preview live cleanly.
fn prepare_ranges(dir: &Path) {
    std::fs::write(dir.join(FILE), "ts,ts_end,val\n10,20,a\n25,35,b\n50,60,c\n")
        .expect("events write");
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("events open");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    operation::record_sql(
        &runner(),
        dir,
        "SELECT 0 AS ts, 30 AS hi, 'early' AS band UNION ALL SELECT 31 AS ts, 100 AS hi, 'late' AS band",
        "bands",
    )
    .unwrap_or_else(|e| panic!("arc records bands: {e}"));
}

fn window() -> OpWindow {
    OpWindow::on_copy_prepared(FILE, prepare_ranges)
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
    until_picking(win, |win| win.press("r"));
    take(win, "bands");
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
fn join_range_previews_asof_between_and_overlap_modes_live() {
    let mut win = window().with_height(1200.0);
    start_with_key(&mut win, "ts");
    let draft = win.making().expect("join-range draft");
    assert_eq!(draft.long_name, "join-range");
    assert_eq!(draft.on.as_deref(), Some(ROOT));
    assert_eq!(draft.reads, [("other".to_string(), "bands".to_string())]);
    assert_eq!(draft.value("on"), Some("ts"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(win.editor_text().contains("ASOF"), "{}", win.editor_text());

    // Switch direction to `nearest`.
    click_exact(&mut win, "nearest");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("direction"), Some("nearest"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch to `between`: clears `direction` and seeds `range_start`/`range_end`.
    win.click_text("value in range");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("between"));
    assert_eq!(draft.value("direction"), Some(""));
    assert!(draft.value("range_start").is_some_and(|v| !v.is_empty()));
    assert!(draft.value("range_end").is_some_and(|v| !v.is_empty()));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch to `overlap`: seeds `end_column` and previews live.
    win.click_text("overlapping intervals");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("overlap"));
    assert_eq!(draft.value("end_column"), Some("ts_end"));
    assert!(!win.grid_faded(), "{:?}", win.said());
}

#[test]
fn join_range_keeps_saves_and_reopens_with_same_preview_columns() {
    let mut win = window();
    start_with_key(&mut win, "ts");
    let columns = win.grid_columns();
    let before = win.snapshot();

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{ROOT}_range_joined_bands");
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
fn join_range_starts_from_header_menu_and_palette_with_same_draft() {
    let mut win = window();
    start_with_key(&mut win, "ts");
    let from_key = win.making().expect("draft from key");

    let mut win = window().with_height(1600.0);
    win.cursor_on("ts");
    until_picking(&mut win, |win| {
        win.header_menu("ts", "Join on a range or nearest time");
        win.settle();
    });
    take(&mut win, "bands");
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = window();
    win.cursor_on("ts");
    until_picking(&mut win, |win| win.palette("join-range"));
    take(&mut win, "bands");
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn join_range_with_no_other_table_says_what_it_needs() {
    let mut win = OpWindow::on_copy_of("california_housing_sample.csv");
    win.cursor_on("house_age");
    for _ in 0..600 {
        win.press("r");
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
        Some(
            "Join on a range or nearest time needs a second table in the Protocol. Add one first."
        )
    );
}

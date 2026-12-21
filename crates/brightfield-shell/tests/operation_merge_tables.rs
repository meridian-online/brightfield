//! `merge-tables` in the window: merge incoming rows into a target table by
//! `upsert`, `update_only`, `insert_new`, `sync_flag`, `replace_slice`, or
//! `history` (SCD Type 2). `shift-j` on a cell, "Merge into a table" on a
//! header's menu, or the palette opens the spine's pick; Enter on a table
//! opens the form with live preview, and Enter keeps the step
//! (`<table>_merged_with_<other>`).

use crate::support::operations;

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation;
use operations::{runner, OpWindow};

const FILE: &str = "with_nulls.csv";
const ROOT: &str = "with_nulls";

/// Prepare a target table with `valid_from` / `valid_to` columns so `upsert`,
/// `update_only`, `insert_new`, `replace_slice`, and `history` preview live
/// cleanly against `incoming`.
fn prepare_merge(dir: &Path) {
    std::fs::write(
        dir.join(FILE),
        "id,val,valid_from,valid_to\n1,old,2025-01-01,\n2,keep,2025-01-01,\n",
    )
    .expect("target writes");
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("target opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    operation::record_sql(
        &runner(),
        dir,
        "SELECT 1 AS id, 'new' AS val UNION ALL SELECT 3 AS id, 'added' AS val",
        "incoming",
    )
    .unwrap_or_else(|e| panic!("arc records incoming: {e}"));
}

fn window() -> OpWindow {
    OpWindow::on_copy_prepared(FILE, prepare_merge)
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
    until_picking(win, |win| win.press("shift-j"));
    take(win, "incoming");
}

#[test]
fn merge_tables_previews_modes_live_and_clears_mode_forbidden_args() {
    let mut win = window();
    start_with_key(&mut win, "id");
    let draft = win.making().expect("merge-tables draft");
    assert_eq!(draft.long_name, "merge-tables");
    assert_eq!(draft.on.as_deref(), Some(ROOT));
    assert_eq!(draft.reads, [("other".to_string(), "incoming".to_string())]);
    assert_eq!(draft.value("keys"), Some("id"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.editor_text().contains("MERGE INTO"),
        "{}",
        win.editor_text()
    );

    // Switch through `update only`, `insert new`, `replace slice`, and `history (SCD2)`.
    win.click_text("update only");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("update_only"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("insert new");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("insert_new"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("replace slice");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("replace_slice"));
    assert_eq!(draft.value("keys"), Some(""));
    assert_eq!(draft.value("slice_by"), Some("id"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("history (SCD2)");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("history"));
    assert_eq!(draft.value("slice_by"), Some(""));
    assert_eq!(draft.value("keys"), Some("id"));
    assert_eq!(draft.value("columns"), Some("val"));
    assert_eq!(draft.value("effective_at"), Some("DATE '2026-01-01'"));
    assert!(!win.grid_faded(), "{:?}", win.said());
}

#[test]
fn merge_tables_keeps_saves_and_reopens_inline_create_model() {
    let mut win = window();
    start_with_key(&mut win, "id");
    let columns = win.grid_columns();
    let before = win.snapshot();

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{ROOT}_merged_with_incoming");
    assert_eq!(kept[0].name, name);
    assert!(
        kept[0].statement.contains("MERGE INTO"),
        "{}",
        kept[0].statement
    );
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
fn merge_tables_starts_from_header_menu_and_palette_with_same_draft() {
    let mut win = window();
    start_with_key(&mut win, "id");
    let from_key = win.making().expect("draft from key");

    let mut win = window().with_height(1600.0);
    win.cursor_on("id");
    until_picking(&mut win, |win| {
        win.header_menu("id", "Merge into a table");
        win.settle();
    });
    take(&mut win, "incoming");
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = window();
    win.cursor_on("id");
    until_picking(&mut win, |win| win.palette("merge-tables"));
    take(&mut win, "incoming");
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn merge_tables_with_no_other_table_says_what_it_needs() {
    let mut win = OpWindow::on_copy_of(FILE);
    win.cursor_on("house_age");
    for _ in 0..600 {
        win.press("shift-j");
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
        Some("Merge into a table needs a second table in the Protocol. Add one first.")
    );
}

//! `compare-tables` in the window: compare two tables by key (`rows`, `cells`,
//! `summary`) or keyless multiset `summary`. `d` on a cell, "Compare two
//! tables" on a header's menu, or the palette opens the spine's pick; Enter on
//! a table opens the form with live preview, and Enter keeps the step
//! (`<table>_compared_to_<other>`).

use crate::support::operations;

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation;
use operations::{runner, OpWindow};

const FILE: &str = "with_nulls.csv";
const ROOT: &str = "with_nulls";

/// Replace the copied fixture with a unique-key table, save its Protocol, and
/// record a modified second table `v2` via `arc sql record`.
fn prepare_versions(dir: &Path) {
    std::fs::write(dir.join(FILE), "id,val\n1,a\n2,b\n3,c\n").expect("v1 writes");
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("v1 opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    operation::record_sql(
        &runner(),
        dir,
        "SELECT 1 AS id, 'a' AS val UNION ALL SELECT 2 AS id, 'b2' AS val UNION ALL SELECT 4 AS id, 'd' AS val",
        "v2",
    )
    .unwrap_or_else(|e| panic!("arc records v2: {e}"));
}

fn window() -> OpWindow {
    OpWindow::on_copy_prepared(FILE, prepare_versions)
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
    until_picking(win, |win| win.press("d"));
    take(win, "v2");
}

#[test]
fn compare_tables_previews_rows_cells_and_summary_modes_live() {
    let mut win = window();
    start_with_key(&mut win, "id");
    let draft = win.making().expect("compare-tables draft");
    assert_eq!(draft.long_name, "compare-tables");
    assert_eq!(draft.on.as_deref(), Some(ROOT));
    assert_eq!(draft.reads, [("other".to_string(), "v2".to_string())]);
    assert_eq!(draft.value("keys"), Some("id"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"status".to_string()),
        "{:?}",
        win.grid_columns()
    );

    // Toggle `include_same`, then switch to `cells` and confirm `include_same`
    // is cleared and `columns` is auto-seeded so `cells` previews live.
    win.click_text("include unchanged");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("include_same"), Some("true"));

    win.click_text("cells");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("cells"));
    assert_eq!(draft.value("include_same"), Some(""));
    assert_eq!(draft.value("columns"), Some("val"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"column_name".to_string()),
        "{:?}",
        win.grid_columns()
    );

    // Switch to `summary` mode.
    win.click_text("summary");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("summary"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"identical".to_string()),
        "{:?}",
        win.grid_columns()
    );
}

#[test]
fn compare_tables_keeps_saves_and_reopens_with_same_preview_columns() {
    let mut win = window();
    start_with_key(&mut win, "id");
    let columns = win.grid_columns();
    let before = win.snapshot();

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{ROOT}_compared_to_v2");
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
fn compare_tables_starts_from_header_menu_and_palette_with_same_draft() {
    let mut win = window();
    start_with_key(&mut win, "id");
    let from_key = win.making().expect("draft from key");

    let mut win = window().with_height(1600.0);
    win.cursor_on("id");
    until_picking(&mut win, |win| {
        win.header_menu("id", "Compare two tables");
        win.settle();
    });
    take(&mut win, "v2");
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = window();
    win.cursor_on("id");
    until_picking(&mut win, |win| win.palette("compare-tables"));
    take(&mut win, "v2");
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn compare_tables_with_no_other_table_says_what_it_needs() {
    let mut win = OpWindow::on_copy_of("california_housing_sample.csv");
    win.cursor_on("house_age");
    for _ in 0..600 {
        win.press("d");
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
        Some("Compare two tables needs a second table in the Protocol. Add one first.")
    );
}

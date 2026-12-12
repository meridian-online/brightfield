//! `group-matches` in the window: turn matched record pairs into transitive
//! cluster ids (`WITH RECURSIVE`), with optional `nodes` table selection in
//! the inspector form. `g` on a cell, "Group matched records" on a header's
//! menu, or the palette opens the form with live preview, and Enter keeps the
//! step (`<table>_grouped`).

use crate::support::operations;

use std::path::Path;

use brightfield_shell::data_file;
use brightfield_shell::operation;
use brightfield_shell::operation_ui::group_matches::NODE_COLUMN_FIELD;
use operations::{runner, OpWindow};

const FILE: &str = "with_nulls.csv";
const ROOT: &str = "with_nulls";

/// Prepare a matched-pairs table `(a, b)` and an `all_ids` table holding the
/// record ids (including unmatched singleton `6`).
fn prepare_pairs(dir: &Path) {
    std::fs::write(dir.join(FILE), "a,b\n1,2\n2,3\n4,5\n").expect("pairs write");
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("pairs open");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    operation::record_sql(
        &runner(),
        dir,
        "SELECT 1 AS id UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6",
        "all_ids",
    )
    .unwrap_or_else(|e| panic!("arc records all_ids: {e}"));
}

fn window() -> OpWindow {
    OpWindow::on_copy_prepared(FILE, prepare_pairs)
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
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn start_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_making(win, |win| win.press("g"));
    win.settle_reads();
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

/// Click the rightmost occurrence of exact text `text` (so we click inside the
/// right inspector rail rather than the left navigator spine).
fn click_rightmost_exact(win: &mut OpWindow, text: &str) {
    let at = win
        .text_rects
        .iter()
        .filter(|(drawn, _)| drawn == text)
        .max_by(|(_, a), (_, b)| a.center().x.total_cmp(&b.center().x))
        .unwrap_or_else(|| panic!("no exact text {text:?} drawn: {:?}", win.texts))
        .1
        .center();
    win.click(at);
}

#[test]
fn group_matches_previews_live_and_supports_optional_nodes_table() {
    let mut win = window().with_height(1200.0);
    start_with_key(&mut win, "a");
    let draft = win.making().expect("group-matches draft");
    assert_eq!(draft.long_name, "group-matches");
    assert_eq!(draft.on.as_deref(), Some(ROOT));
    assert_eq!(draft.value("left_column"), Some("a"));
    assert_eq!(draft.value("right_column"), Some("b"));
    assert!(draft.reads.is_empty());
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), ["id", "group_id"]);
    assert!(
        win.editor_text().contains("WITH RECURSIVE"),
        "{}",
        win.editor_text()
    );

    // Select optional `all_ids` nodes table inside the inspector form and type `node_column = id`.
    click_rightmost_exact(&mut win, "all_ids");
    win.settle();
    assert_eq!(
        win.making().unwrap().reads,
        [("nodes".to_string(), "all_ids".to_string())]
    );
    retype(&mut win, NODE_COLUMN_FIELD, "id");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.editor_text().contains("all_ids"),
        "{}",
        win.editor_text()
    );

    // Clearing `nodes` clears `node_column` too and keeps the preview live.
    win.click_text("None (matched pairs only)");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert!(draft.reads.is_empty());
    assert_eq!(draft.value("node_column"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());
}

#[test]
fn group_matches_keeps_saves_and_reopens_with_same_preview_columns() {
    let mut win = window();
    start_with_key(&mut win, "a");
    let columns = win.grid_columns();
    let before = win.snapshot();

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{ROOT}_grouped");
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
fn group_matches_starts_from_header_menu_and_palette_with_same_draft() {
    let mut win = window();
    start_with_key(&mut win, "a");
    let from_key = win.making().expect("draft from key");

    let mut win = window().with_height(1600.0);
    win.cursor_on("a");
    until_making(&mut win, |win| {
        win.header_menu("a", "Group matched records");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = window();
    win.cursor_on("a");
    until_making(&mut win, |win| win.palette("group-matches"));
    assert_eq!(win.making(), Some(from_key));
}

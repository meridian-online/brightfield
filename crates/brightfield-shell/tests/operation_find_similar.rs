//! `find-similar` in the window: vector distance and similarity search across
//! rows in the current table or against an optional candidate table, preview
//! live, and keep on Enter / Save / reopen.

use crate::support::operations::OpWindow;

const WITH_NULLS: &str = "with_nulls.csv";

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
    until_making(win, |win| win.press("["));
    win.settle_reads();
}

#[test]
fn find_similar_previews_nearest_and_pairwise_keeps_saves_and_reopens() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("find-similar draft");
    assert_eq!(draft.long_name, "find-similar");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("id_column"), Some("city"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    let cols = win.grid_columns();
    assert!(
        cols.contains(&"query_id".to_string()) && cols.contains(&"score".to_string()),
        "nearest preview columns: {cols:?}"
    );

    // Switch metric to cosine similarity and mode to pairwise.
    win.click_text("cosine sim");
    win.settle_reads();
    assert_eq!(
        win.making().unwrap().value("metric"),
        Some("cosine_similarity")
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("pairwise");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("pairwise"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    let pair_cols = win.grid_columns();
    assert!(
        pair_cols.contains(&"left_id".to_string()) && pair_cols.contains(&"right_id".to_string()),
        "pairwise preview columns: {pair_cols:?}"
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_similar", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records find-similar");
    let step_name = format!("{}_similar", win.table());
    assert!(
        win.manifest_steps().contains(&step_name),
        "{:?}",
        win.manifest_steps()
    );

    let reopened = win.reopen();
    assert!(
        reopened.manifest_steps().contains(&step_name),
        "{:?}",
        reopened.manifest_steps()
    );
}

#[test]
fn find_similar_can_compare_against_another_table_in_the_protocol() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1400.0);
    // Keep a hidden-column step so the Protocol holds a second table sharing
    // `city` and `house_age`. `hide-column` keeps at once, so break as soon as
    // it has kept or arc's description has loaded.
    win.cursor_on("order");
    for _ in 0..600 {
        win.press("-");
        if !win.kept().is_empty() || !reading_description(&win) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    win.settle_reads();
    win.settle();
    let other_table = format!("{}_without_order", win.table());
    assert_eq!(win.kept().len(), 1);
    assert_eq!(win.kept()[0].name, other_table);

    let base_table = win.table();
    win.show_grid_of(&base_table);
    win.focus_grid();
    start_with_key(&mut win, "house_age");
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Select the second table under COMPARE AGAINST and verify DraftReads
    // reloads and previews cross-table results.
    win.click_text(&other_table);
    win.settle_reads();
    let draft = win.making().expect("still making find-similar");
    assert_eq!(
        draft.reads,
        vec![("other".to_string(), other_table.clone())]
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switching back to `(same table)` clears `other` and keeps preview live.
    win.click_text("(same table)");
    win.settle_reads();
    let draft = win.making().expect("still making find-similar");
    assert!(draft.reads.is_empty());
    assert!(!win.grid_faded(), "{:?}", win.said());
}

#[test]
fn find_similar_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Find similar rows");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("find-similar"));
    assert_eq!(win.making(), Some(from_key));
}

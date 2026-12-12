//! `number-rows` in the window: add row numbers, ranks, dense ranks, ntile
//! buckets, or distribution columns from `shift-i`, the column header's menu,
//! or the palette.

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
    until_making(win, |win| win.press("shift-i"));
    win.settle_reads();
}

#[test]
fn number_rows_previews_row_number_switches_to_ntile_and_dense_rank_and_keeps() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("number-rows draft");
    assert_eq!(draft.long_name, "number-rows");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("row_number"));
    assert_eq!(draft.value("order_by"), Some("house_age"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "row_number"),
        "{:?}",
        win.grid_columns()
    );

    // Switch to ntile: seeds buckets = 4 and updates default column name to `bucket`.
    win.click_text("ntile");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("kind"), Some("ntile"));
    assert_eq!(draft.value("buckets"), Some("4"));
    assert_eq!(draft.value("column"), Some("bucket"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "bucket"),
        "{:?}",
        win.grid_columns()
    );

    // Switch to dense_rank: clears buckets and updates default column name.
    win.click_text("dense rank");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("kind"), Some("dense_rank"));
    assert_eq!(draft.value("buckets"), Some(""));
    assert_eq!(draft.value("column"), Some("dense_rank"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_numbered_dense_rank", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records number-rows");
    assert!(
        win.manifest_steps().iter().any(|s| s == &kept[0].name),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn number_rows_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Number or rank rows");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("number-rows"));
    assert_eq!(win.making(), Some(from_key));
}

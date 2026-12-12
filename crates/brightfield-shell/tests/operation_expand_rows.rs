//! `expand-rows` in the window: split delimited text, unnest a list column, or
//! expand a per-row `generate_series` range into rows from `shift-v`, the
//! column header's menu, or the palette.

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

fn preview_rows(win: &OpWindow) -> usize {
    win.app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .map_or(0, |page| page.rows.len())
}

fn start_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_making(win, |win| win.press("shift-v"));
    win.settle_reads();
}

#[test]
fn expand_rows_opens_split_on_text_and_range_on_number_and_keeps() {
    // On a text column (`city`), opens in delimited-text mode with live preview.
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("expand-rows draft");
    assert_eq!(draft.long_name, "expand-rows");
    assert_eq!(draft.value("column"), Some("city"));
    assert_eq!(draft.value("separator"), Some(","));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(preview_rows(&win), 3, "{:?}", win.said());

    // Switch to range mode (1..=3 into `n`): 3 input rows expand to 9 rows.
    win.click_text("range");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("range_start"), Some("1"));
    assert_eq!(draft.value("range_stop"), Some("3"));
    assert_eq!(draft.value("into"), Some("n"));
    assert_eq!(draft.value("column"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(preview_rows(&win), 9, "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "n"),
        "{:?}",
        win.grid_columns()
    );

    // Toggle `Keep empty or null rows`.
    win.click_text("Keep empty or null rows");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("keep_empty"), Some("true"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_expanded", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records expand-rows");
    assert!(
        win.manifest_steps().iter().any(|s| s == &kept[0].name),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn expand_rows_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Split a list into rows");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("expand-rows"));
    assert_eq!(win.making(), Some(from_key));
}

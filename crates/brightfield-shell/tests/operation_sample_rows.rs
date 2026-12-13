//! `sample-rows` in the window: take a repeatable random or stratified sample
//! of rows, or label rows into train/validation/test splits, from `shift-y`,
//! the column header's menu, or the palette.

use crate::support::operations::OpWindow;

const SAMPLE: &str = "california_housing_sample.csv";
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
    until_making(win, |win| win.press("shift-y"));
    win.settle_reads();
}

#[test]
fn sample_rows_previews_count_switches_to_percent_and_train_test_split_and_keeps() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("sample-rows draft");
    assert_eq!(draft.long_name, "sample-rows");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("count"), Some("10"));
    assert_eq!(draft.value("seed"), Some("42"));
    assert_eq!(preview_rows(&win), 10, "{:?}", win.said());
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch to percent mode.
    win.click_text("percent");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("percent"), Some("10"));
    assert_eq!(draft.value("count"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch to train / test split mode: keeps all rows and adds a `split` column.
    win.click_text("train / test");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("split_column"), Some("split"));
    assert_eq!(draft.value("percent"), Some("80"));
    assert_eq!(draft.value("count"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "split"),
        "{:?}",
        win.grid_columns()
    );

    // Keep on Enter (no files written yet), then Save through arc.
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_sampled", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records sample-rows");
    assert!(
        win.manifest_steps().iter().any(|s| s == &kept[0].name),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn sample_rows_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Sample rows");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("sample-rows"));
    assert_eq!(win.making(), Some(from_key));
}

//! `split-table` in the window: divide a table by key, chunk size, parts, or
//! condition from `shift-s`, the column header's menu, or the palette; switch
//! modes in the Operation section; preview live and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-s"));
    win.settle_reads();
}

#[test]
fn split_table_tags_rows_switches_modes_and_keeps_on_enter() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("split-table draft");
    assert_eq!(draft.long_name, "split-table");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("city"));

    assert_eq!(preview_rows(&win), 3, "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "split"),
        "{:?}",
        win.grid_columns()
    );

    // Switching to `by size` clears `column`, seeds `size = 10`, and stays live.
    win.click_text("by size");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("by_size"));
    assert_eq!(draft.value("size"), Some("10"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switching to `by condition` seeds a valid condition and allows keeping `matching`.
    win.click_text("by condition");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("by_condition"));
    assert_eq!(draft.value("condition"), Some("city IS NOT NULL"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("matching");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("branch"), Some("matching"));
    assert!(
        !win.grid_columns().iter().any(|c| c == "split"),
        "extracting a single branch should omit the split tag column: {:?}",
        win.grid_columns()
    );

    // Switch back to `by key` and keep on Enter.
    win.click_text("by key");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("column"), Some("city"));

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_split_by_city", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records split-table");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_split_by_city")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn split_table_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Split a table");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("split-table"));
    assert_eq!(win.making(), Some(from_key));
}

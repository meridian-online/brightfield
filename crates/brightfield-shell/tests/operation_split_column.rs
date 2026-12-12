//! `split-column` in the window: split one column by delimiter, character
//! position, or into a list column, preview live, and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-d"));
    win.settle_reads();
}

#[test]
fn split_column_switches_modes_previews_live_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("split-column draft");
    assert_eq!(draft.long_name, "split-column");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("city"));
    assert_eq!(draft.value("delimiter"), Some(","));
    assert_eq!(draft.value("into"), Some("city_1, city_2"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "city_1")
            && win.grid_columns().iter().any(|c| c == "city_2"),
        "{:?}",
        win.grid_columns()
    );

    // Switching to `position` clears `delimiter`, seeds `widths`, and stays live.
    win.click_text("position");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("position"));
    assert_eq!(draft.value("widths"), Some("4, 4"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switching to `list` trims `into` to one column and stays live.
    win.click_text("list");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("list"));
    assert_eq!(draft.value("into"), Some("city_1"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "city_1")
            && !win.grid_columns().iter().any(|c| c == "city_2"),
        "{:?}",
        win.grid_columns()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_split_city", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records split-column");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_split_city")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn split_column_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Split a column");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("split-column"));
    assert_eq!(win.making(), Some(from_key));
}

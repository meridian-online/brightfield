//! `reorder-columns` in the window: place chosen columns first, reorder them,
//! toggle keeping or dropping the rest, preview live, and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-q"));
    win.settle_reads();
}

#[test]
fn reorder_columns_moves_cursor_column_first_toggles_keep_others_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("reorder-columns draft");
    assert_eq!(draft.long_name, "reorder-columns");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("columns"), Some("house_age"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns().first().map(String::as_str),
        Some("house_age"),
        "{:?}",
        win.grid_columns()
    );
    assert_eq!(win.grid_columns().len(), 4, "{:?}", win.grid_columns());

    // Dropping remaining columns narrows the preview to `house_age` alone.
    win.click_text("drop rest");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("keep_others"), Some("false"));
    assert_eq!(win.grid_columns(), ["house_age"]);

    // Adding `city` from the unpicked list places it second.
    win.click_text("+ city");
    win.settle_reads();
    assert_eq!(
        win.making().unwrap().value("columns"),
        Some("house_age, city")
    );
    assert_eq!(win.grid_columns(), ["house_age", "city"]);

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_reordered", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records reorder-columns");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_reordered")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn reorder_columns_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Reorder columns");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("reorder-columns"));
    assert_eq!(win.making(), Some(from_key));
}

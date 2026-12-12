//! `set-column-metadata` in the window: attach an analytical role, description,
//! display format, or unit to a column, preview live, and keep on Enter / Save.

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
fn set_column_metadata_chooses_role_previews_live_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("set-column-metadata draft");
    assert_eq!(draft.long_name, "set-column-metadata");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("house_age"));
    assert_eq!(draft.value("role"), Some("measure"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch role to `feature`.
    win.click_text("feature");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("role"), Some("feature"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = format!("{}_annotated_house_age", win.table());
    assert_eq!(kept[0].name, step_name);
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records set-column-metadata");
    let model = win.model_of(&step_name);
    assert!(model.contains("COMMENT ON COLUMN"), "{model}");
    assert!(model.contains("\"role\":\"feature\""), "{model}");
}

#[test]
fn set_column_metadata_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Set column metadata or role");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("set-column-metadata"));
    assert_eq!(win.making(), Some(from_key));
}

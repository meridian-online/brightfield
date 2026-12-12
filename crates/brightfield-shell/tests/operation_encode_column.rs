//! `encode-column` in the window: one-hot, label, target mean, and collapse
//! encoding, preview live, keep on Enter, Save, and reopen cleanly.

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
    until_making(win, |win| win.press("shift-e"));
    win.settle_reads();
}

#[test]
fn encode_column_previews_one_hot_switches_methods_saves_and_reopens() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("encode-column draft");
    assert_eq!(draft.long_name, "encode-column");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("city"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c.starts_with("city_")),
        "{:?}",
        win.grid_columns()
    );

    // Switch to `label` encoding, then `target mean`, then back to `one-hot`.
    win.click_text("label");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some("label"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("target mean");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some("target"));
    assert_eq!(win.making().unwrap().value("target"), Some("house_age"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("one-hot");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = format!("{}_encoded_city", win.table());
    assert_eq!(kept[0].name, step_name);
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records encode-column");
    assert!(
        win.manifest_steps().iter().any(|s| s == &step_name),
        "{:?}",
        win.manifest_steps()
    );

    // Saved guarded transaction model reopens cleanly and previews indicator columns.
    let mut reopened = win.reopen();
    assert!(!reopened.step_ran(&step_name));
    reopened.show_grid_of(&step_name);
    assert!(
        reopened
            .grid_columns()
            .iter()
            .any(|c| c.starts_with("city_")),
        "{:?}",
        reopened.grid_columns()
    );
}

#[test]
fn encode_column_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Encode categories as numbers");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("encode-column"));
    assert_eq!(win.making(), Some(from_key));
}

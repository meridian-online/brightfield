//! `promote-headers` in the window: promote a row to headers, demote headers
//! into a row, or clean column names, preview live, keep on Enter, Save, and
//! reopen cleanly.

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
    until_making(win, |win| win.press("shift-h"));
    win.settle_reads();
}

#[test]
fn promote_headers_switches_modes_saves_and_reopens() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("promote-headers draft");
    assert_eq!(draft.long_name, "promote-headers");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("row"), Some("1"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch to `demote headers`: columns become `column0`, `column1`, ...
    win.click_text("demote headers");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("demote"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns().first().map(String::as_str),
        Some("column0"),
        "{:?}",
        win.grid_columns()
    );

    // Switch to `clean names` + `UPPER`.
    win.click_text("clean names");
    win.settle_reads();
    win.click_text("UPPER");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("clean"));
    assert_eq!(win.making().unwrap().value("style"), Some("upper"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "CITY"),
        "{:?}",
        win.grid_columns()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = format!("{}_headers", win.table());
    assert_eq!(kept[0].name, step_name);
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records promote-headers");
    assert!(
        win.manifest_steps().iter().any(|s| s == &step_name),
        "{:?}",
        win.manifest_steps()
    );

    // Saved `SET VARIABLE` generated model reopens cleanly and previews its columns.
    let mut reopened = win.reopen();
    assert!(!reopened.step_ran(&step_name));
    reopened.show_grid_of(&step_name);
    assert!(
        reopened.grid_columns().iter().any(|c| c == "CITY"),
        "{:?}",
        reopened.grid_columns()
    );
}

#[test]
fn promote_headers_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Promote a row to headers");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("promote-headers"));
    assert_eq!(win.making(), Some(from_key));
}

//! `scale-column` in the window: z-score, min-max, robust IQR, and logarithm
//! scaling, preview live, and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-z"));
    win.settle_reads();
}

#[test]
fn scale_column_switches_methods_previews_live_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("scale-column draft");
    assert_eq!(draft.long_name, "scale-column");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("house_age"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch to `min-max`, then `ln(x+1)` (which clears bounds/partition).
    win.click_text("min-max");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some("minmax"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("ln(x+1)");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some("log1p"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_scaled_house_age", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records scale-column");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_scaled_house_age")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn scale_column_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Rescale a number column");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("scale-column"));
    assert_eq!(win.making(), Some(from_key));
}

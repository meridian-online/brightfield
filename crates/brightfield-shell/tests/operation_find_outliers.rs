//! `find-outliers` in the window: IQR, z-score, and modified z-score outlier
//! detection with flag, keep, and drop actions, preview live, and keep on
//! Enter / Save / reopen.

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
    until_making(win, |win| win.press("a"));
    win.settle_reads();
}

#[test]
fn find_outliers_switches_methods_and_actions_previews_live_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("find-outliers draft");
    assert_eq!(draft.long_name, "find-outliers");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("house_age"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"is_outlier".to_string()),
        "flag mode adds is_outlier: {:?}",
        win.grid_columns()
    );

    win.click_text("z-score");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("method"), Some("zscore"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("drop outliers");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("action"), Some("drop_outliers"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        !win.grid_columns().contains(&"is_outlier".to_string()),
        "drop_outliers keeps original columns without is_outlier: {:?}",
        win.grid_columns()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_outliers_house_age", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records find-outliers");
    let step_name = format!("{}_outliers_house_age", win.table());
    assert!(
        win.manifest_steps().contains(&step_name),
        "{:?}",
        win.manifest_steps()
    );

    let reopened = win.reopen();
    assert!(
        reopened.manifest_steps().contains(&step_name),
        "{:?}",
        reopened.manifest_steps()
    );
}

#[test]
fn find_outliers_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Find outliers");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("find-outliers"));
    assert_eq!(win.making(), Some(from_key));
}

//! `fit-regression` in the window: ordinary least-squares simple linear
//! regression in `summary` and `predict` modes, preview live, and keep on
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
    until_making(win, |win| win.press("y"));
    win.settle_reads();
}

#[test]
fn fit_regression_switches_summary_and_predict_previews_live_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("fit-regression draft");
    assert_eq!(draft.long_name, "fit-regression");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("target_column"), Some("house_age"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    let summary_cols = win.grid_columns();
    assert!(
        summary_cols.contains(&"slope".to_string()) && summary_cols.contains(&"r2".to_string()),
        "summary preview columns: {summary_cols:?}"
    );

    win.click_text("predict rows");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("output"), Some("predict"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"predicted".to_string()),
        "predict preview columns: {:?}",
        win.grid_columns()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(
        kept[0].name,
        format!("{}_regression_house_age", win.table())
    );
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records fit-regression");
    let step_name = format!("{}_regression_house_age", win.table());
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
fn fit_regression_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Fit a regression");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("fit-regression"));
    assert_eq!(win.making(), Some(from_key));
}

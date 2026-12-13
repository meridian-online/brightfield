//! `evaluate-model` in the window: classification, confusion matrix,
//! regression, and ROC curve evaluation, preview live, and keep on Enter /
//! Save / reopen.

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
    until_making(win, |win| win.press("q"));
    win.settle_reads();
}

#[test]
fn evaluate_model_switches_tasks_previews_live_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("evaluate-model draft");
    assert_eq!(draft.long_name, "evaluate-model");
    assert_eq!(draft.on, Some(win.table()));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"accuracy".to_string()),
        "classification columns: {:?}",
        win.grid_columns()
    );

    win.click_text("confusion matrix");
    win.settle_reads();
    assert_eq!(
        win.making().unwrap().value("task"),
        Some("confusion_matrix")
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"actual".to_string())
            && win.grid_columns().contains(&"predicted".to_string()),
        "confusion matrix columns: {:?}",
        win.grid_columns()
    );

    // Switch to ROC curve (seeds positive_label = "1" and hides GROUP BY),
    // pick numeric `median income` in PREDICTED COLUMN, then switch to
    // regression (clears positive_label) and assert live regression metrics (`rmse`).
    win.click_text("ROC curve");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("task"), Some("roc_curve"));
    assert_eq!(win.making().unwrap().value("positive_label"), Some("1"));
    win.click_text("median income");
    win.settle_reads();
    assert_eq!(
        win.making().unwrap().value("predicted_column"),
        Some("median income")
    );

    win.click_text("regression");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("task"), Some("regression"));
    assert_eq!(win.making().unwrap().value("positive_label"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"rmse".to_string()),
        "regression columns: {:?}",
        win.grid_columns()
    );

    // Return to classification so it previews cleanly on any columns and keep.
    win.click_text("classification");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_evaluated", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records evaluate-model");
    let step_name = format!("{}_evaluated", win.table());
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
fn evaluate_model_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Evaluate a model");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("evaluate-model"));
    assert_eq!(win.making(), Some(from_key));
}

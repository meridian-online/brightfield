//! `build-features` in the window: scale, encode, lag & roll, weight rows, and
//! bin modes, preview live, and keep on Enter / Save / reopen.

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
    until_making(win, |win| win.press("x"));
    win.settle_reads();
}

#[test]
fn build_features_switches_all_five_modes_previews_live_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("build-features draft");
    assert_eq!(draft.long_name, "build-features");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("columns"), Some("house_age"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"house_age_zscore".to_string()),
        "scale preview columns: {:?}",
        win.grid_columns()
    );

    // Switch through encode (frequency), lag & roll, bin, and weight rows.
    win.click_text("encode");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("encode"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("lag & roll");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("lag_roll"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"house_age_lag_1".to_string()),
        "lag_roll preview columns: {:?}",
        win.grid_columns()
    );

    win.click_text("bin");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("bin"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"house_age_bin".to_string()),
        "bin preview columns: {:?}",
        win.grid_columns()
    );

    win.click_text("weight rows");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("weight_rows"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"sample_weight".to_string()),
        "weight_rows preview columns: {:?}",
        win.grid_columns()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_features", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records build-features");
    let step_name = format!("{}_features", win.table());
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
fn build_features_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Build features for a model");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("build-features"));
    assert_eq!(win.making(), Some(from_key));
}

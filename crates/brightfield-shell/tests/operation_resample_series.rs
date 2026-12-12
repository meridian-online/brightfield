//! `resample-series` in the window: bucket, fill gaps, difference, decompose,
//! and autocorrelation modes, preview live, and keep on Enter / Save / reopen.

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
    until_making(win, |win| win.press("t"));
    win.settle_reads();
}

#[test]
fn resample_series_previews_all_five_modes_on_temporal_data_and_saves() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(
            dir.join(WITH_NULLS),
            "obs_date,revenue\n\
             2026-01-01,10.0\n\
             2026-01-02,12.0\n\
             2026-01-04,16.0\n\
             2026-01-05,14.0\n\
             2026-01-06,18.0\n\
             2026-01-07,20.0\n\
             2026-01-08,22.0\n\
             2026-01-09,24.0\n",
        )
        .expect("write temporal series fixture");
    });
    start_with_key(&mut win, "revenue");
    let draft = win.making().expect("resample-series draft");
    assert_eq!(draft.long_name, "resample-series");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("time_column"), Some("obs_date"));
    assert_eq!(draft.value("value_column"), Some("revenue"));
    assert_eq!(draft.value("interval"), Some("1 day"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"bucket".to_string()),
        "bucket preview columns: {:?}",
        win.grid_columns()
    );

    win.click_text("fill gaps");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("fill_gaps"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("difference");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("difference"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"transformed".to_string()),
        "difference preview columns: {:?}",
        win.grid_columns()
    );

    win.click_text("decompose");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("decompose"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"trend".to_string())
            && win.grid_columns().contains(&"seasonal".to_string()),
        "decompose preview columns: {:?}",
        win.grid_columns()
    );

    win.click_text("ACF");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("autocorrelation"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"autocorrelation".to_string()),
        "autocorrelation preview columns: {:?}",
        win.grid_columns()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_resampled_revenue", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records resample-series");
    let step_name = format!("{}_resampled_revenue", win.table());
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
fn resample_series_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");
    // Non-temporal fixture defaults to `difference` so preview starts live.
    assert_eq!(from_key.value("mode"), Some("difference"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Resample a time series");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("resample-series"));
    assert_eq!(win.making(), Some(from_key));
}

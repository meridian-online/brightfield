//! `correlate-columns` in the window: compute pairwise correlations,
//! covariances, or a two-column contingency table from `shift-c`, the column
//! header's menu, or the palette; switch method and layout in the Operation
//! section; preview live and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-c"));
    win.settle_reads();
}

#[test]
fn correlate_columns_previews_pearson_switches_to_matrix_and_crosstab_and_keeps() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("correlate-columns draft");
    assert_eq!(draft.long_name, "correlate-columns");
    assert_eq!(draft.on, Some(win.table()));
    // Numeric columns chosen automatically (skipping VARCHAR `city`).
    assert_eq!(
        draft.value("columns"),
        Some("house_age, order, median income")
    );

    assert_eq!(
        win.grid_columns(),
        ["column_a", "column_b", "value", "n"],
        "{:?}",
        win.said()
    );

    // Switching layout to `matrix` pivots the correlation table cleanly.
    win.click_text("matrix");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("shape"), Some("matrix"));
    assert!(
        win.grid_columns().iter().any(|c| c == "column_a")
            && win.grid_columns().iter().any(|c| c == "house_age"),
        "{:?}",
        win.grid_columns()
    );

    // Switching method to `crosstab` trims to 2 columns so preview stays live.
    win.click_text("crosstab");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("method"), Some("crosstab"));
    assert_eq!(draft.value("columns"), Some("house_age, order"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_correlated", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records correlate-columns");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_correlated")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn correlate_columns_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Measure correlation");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("correlate-columns"));
    assert_eq!(win.making(), Some(from_key));
}

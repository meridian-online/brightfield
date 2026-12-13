//! `window-column` in the window: add a SQL `OVER` window column from
//! `shift-o`, the column header's menu, or the palette; switch presets and
//! frame options in the Operation section; preview live and keep on Enter / Save.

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

fn preview_rows(win: &OpWindow) -> usize {
    win.app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .map_or(0, |page| page.rows.len())
}

fn start_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_making(win, |win| win.press("shift-o"));
    win.settle_reads();
}

#[test]
fn window_column_previews_running_sum_switches_preset_and_keeps_on_enter() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("window-column draft");
    assert_eq!(draft.long_name, "window-column");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("running_house_age"));
    assert_eq!(draft.value("expression"), Some("sum(house_age)"));
    assert_eq!(draft.value("order_by"), Some("house_age"));

    assert_eq!(preview_rows(&win), 3, "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "running_house_age"),
        "{:?}",
        win.grid_columns()
    );

    // Switching to `row_number` updates the expression and default output name.
    win.click_text("row_number");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("expression"), Some("row_number()"));
    assert_eq!(draft.value("column"), Some("row_num"));
    assert!(
        win.grid_columns().iter().any(|c| c == "row_num"),
        "{:?}",
        win.grid_columns()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_window_row_num", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records window-column");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_window_row_num")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn window_column_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");
    assert_eq!(from_key.value("expression"), Some("row_number()"));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Calculate across rows");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("window-column"));
    assert_eq!(win.making(), Some(from_key));
}

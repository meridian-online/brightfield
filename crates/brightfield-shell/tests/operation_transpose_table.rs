//! `transpose-table` in the window: swap rows and columns from `shift-x`, the
//! column header's menu, or the palette; pick a header column or value type in
//! the Operation section; preview live and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-x"));
    win.settle_reads();
}

#[test]
fn transpose_table_previews_mixed_types_with_varchar_and_keeps_on_enter() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("transpose-table draft");
    assert_eq!(draft.long_name, "transpose-table");
    assert_eq!(draft.on, Some(win.table()));
    // `with_nulls.csv` mixes VARCHAR and numeric columns, so VARCHAR cast is chosen.
    assert_eq!(draft.value("value_type"), Some("VARCHAR"));

    let cols = win.grid_columns();
    assert_eq!(
        cols,
        ["column", "row_1", "row_2", "row_3"],
        "{:?}",
        win.said()
    );
    // 4 original columns become 4 rows.
    assert_eq!(preview_rows(&win), 4, "{:?}", win.said());

    // Setting `header_column` to `city` names the columns after the cities.
    win.app
        .chart_doc_mut()
        .making_mut()
        .expect("making")
        .draft
        .set("header_column", "city".to_string());
    win.settle_reads();
    let cols = win.grid_columns();
    assert!(
        cols.iter().any(|c| c == "Alameda")
            && cols.iter().any(|c| c == "Berkeley")
            && cols.iter().any(|c| c == "Concord"),
        "transposed headers should use city values: {cols:?} ({:?})",
        win.said()
    );
    // Remaining 3 columns become 3 rows.
    assert_eq!(preview_rows(&win), 3, "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_transposed", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records transpose-table");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_transposed")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn transpose_table_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Transpose a table");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("transpose-table"));
    assert_eq!(win.making(), Some(from_key));
}

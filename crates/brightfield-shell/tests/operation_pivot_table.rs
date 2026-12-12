//! `pivot-table` in the window: reshape rows into wide columns from `shift-p`,
//! the column header's menu, or the palette; edit pivot columns, values, and
//! grouping in the Operation section; preview live and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-p"));
    win.settle_reads();
}

#[test]
fn pivot_table_previews_on_open_edits_values_and_keeps_on_enter() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("pivot-table draft");
    assert_eq!(draft.long_name, "pivot-table");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("on"), Some("city"));
    assert_eq!(draft.value("values"), Some("count(*)"));

    let cols = win.grid_columns();
    assert!(
        cols.iter().any(|c| c == "Alameda")
            && cols.iter().any(|c| c == "Berkeley")
            && cols.iter().any(|c| c == "Concord"),
        "pivoted columns should carry city values: {cols:?} ({:?})",
        win.said()
    );

    // Clicking a numeric preset updates `values` and re-previews cleanly.
    win.click_text("sum(house_age)");
    win.settle_reads();
    assert_eq!(
        win.making().unwrap().value("values"),
        Some("sum(house_age)")
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_pivoted_by_city", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records pivot-table");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_pivoted_by_city")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn pivot_table_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Pivot a table");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("pivot-table"));
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn pivot_table_refusal_fades_grid_with_arcs_reason() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    win.app
        .chart_doc_mut()
        .making_mut()
        .expect("making")
        .draft
        .set("values", "sum(house_age); DROP TABLE t".to_string());
    win.settle_reads();
    assert!(win.grid_faded());
    assert!(win.said().is_some_and(|s| s.contains(';')));
}

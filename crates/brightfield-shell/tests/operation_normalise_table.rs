//! `normalise-table` in the window: gather each group's values into numbered
//! positional columns from `shift-n`, the column header's menu, or the
//! palette; edit count and columns in the Operation section; preview live and
//! keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-n"));
    win.settle_reads();
}

#[test]
fn normalise_table_previews_numbered_columns_and_keeps_on_enter() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("normalise-table draft");
    assert_eq!(draft.long_name, "normalise-table");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("group_by"), Some("city"));
    assert_eq!(draft.value("value"), Some("house_age"));
    assert_eq!(draft.value("count"), Some("3"));

    assert_eq!(
        win.grid_columns(),
        ["city", "house_age_1", "house_age_2", "house_age_3"],
        "{:?}",
        win.said()
    );

    // Changing count updates the generated positional columns.
    win.app
        .chart_doc_mut()
        .making_mut()
        .expect("making")
        .draft
        .set("count", "2".to_string());
    win.settle_reads();
    assert_eq!(
        win.grid_columns(),
        ["city", "house_age_1", "house_age_2"],
        "{:?}",
        win.said()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_normalised_by_city", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records normalise-table");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_normalised_by_city")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn normalise_table_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Gather rows into columns");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("normalise-table"));
    assert_eq!(win.making(), Some(from_key));
}

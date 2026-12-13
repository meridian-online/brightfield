//! `rollup-rows` in the window: summarise rows with subtotals from `shift-g`,
//! the column header's menu, or the palette; switch between rollup, cube, and
//! grouping sets in the Operation section; preview live and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-g"));
    win.settle_reads();
}

#[test]
fn rollup_rows_previews_subtotals_switches_modes_and_keeps_on_enter() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("rollup-rows draft");
    assert_eq!(draft.long_name, "rollup-rows");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("group_by"), Some("city"));
    assert_eq!(draft.value("aggregates"), Some("count(*) AS n"));

    // 3 distinct cities + 1 grand total row = 4 rows.
    assert_eq!(preview_rows(&win), 4, "{:?}", win.said());

    // Switching to `grouping sets` seeds valid sets and stays live.
    win.click_text("grouping sets");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("grouping_sets"));
    assert_eq!(draft.value("sets"), Some("(city), ()"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(preview_rows(&win), 4, "{:?}", win.said());

    // Switching to `cube` clears `sets` so arc does not refuse it.
    win.click_text("cube");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("mode"), Some("cube"));
    assert_eq!(draft.value("sets"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_rolled_up_by_city", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records rollup-rows");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_rolled_up_by_city")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn rollup_rows_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Add subtotals");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("rollup-rows"));
    assert_eq!(win.making(), Some(from_key));
}

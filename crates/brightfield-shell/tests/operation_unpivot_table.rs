//! `unpivot-table` in the window: melt chosen columns into name and value rows
//! from `shift-m`, the column header's menu, or the palette; toggle null
//! handling in the Operation section; preview live and keep on Enter / Save.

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
    until_making(win, |win| win.press("shift-m"));
    win.settle_reads();
}

#[test]
fn unpivot_table_melts_column_toggles_nulls_and_keeps_on_enter() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("unpivot-table draft");
    assert_eq!(draft.long_name, "unpivot-table");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("columns"), Some("house_age"));

    let cols = win.grid_columns();
    assert!(cols.iter().any(|c| c == "name"), "{cols:?}");
    assert!(cols.iter().any(|c| c == "value"), "{cols:?}");
    // `house_age` has 1 null out of 3 rows; default `exclude` yields 2 rows.
    assert_eq!(preview_rows(&win), 2, "{:?}", win.said());

    // Switching to `include` keeps the null row as well (3 rows).
    win.click_text("include");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("nulls"), Some("include"));
    assert_eq!(preview_rows(&win), 3, "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_unpivoted", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records unpivot-table");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_unpivoted")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn unpivot_table_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Unpivot a table");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("unpivot-table"));
    assert_eq!(win.making(), Some(from_key));
}

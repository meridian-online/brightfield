//! `fill-rows` in the window: forward-fill, backward-fill, or blank out
//! repeated values across rows from `shift-d`, the column header's menu, or
//! the palette.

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
    until_making(win, |win| win.press("shift-d"));
    win.settle_reads();
}

#[test]
fn fill_rows_fills_null_down_switches_directions_and_keeps_on_enter() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("fill-rows draft");
    assert_eq!(draft.long_name, "fill-rows");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("columns"), Some("house_age"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // `with_nulls.csv` has a NULL in `house_age` on row 1 (after 28 on row 0);
    // forward-fill replaces that NULL with 28.
    let values: Vec<String> = (0..3)
        .filter_map(|row| win.grid_cell(row, "house_age"))
        .collect();
    assert_eq!(values.len(), 3, "{values:?}");
    assert!(
        values.iter().all(|v| v != "NULL"),
        "fill-rows down should fill missing house_age: {values:?}"
    );

    // Switch to `fill up` and `blank repeated`.
    win.click_text("fill up");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("direction"), Some("up"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("blank repeated");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("direction"), Some("blank_down"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(
        kept[0].name,
        format!("{}_filled_rows_house_age", win.table())
    );
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records fill-rows");
    assert!(
        win.manifest_steps().iter().any(|s| s == &kept[0].name),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn fill_rows_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Fill down or up");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("fill-rows"));
    assert_eq!(win.making(), Some(from_key));
}

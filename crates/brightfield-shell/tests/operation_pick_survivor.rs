//! `pick-survivor` in the window: collapse each group of matched records into
//! one surviving record using per-field rules. `c` on a cell, "Pick a
//! surviving record" on a header's menu, or the palette opens the form with
//! live preview, and Enter keeps the step (`<table>_survivor_by_<group>`).

use crate::support::operations::OpWindow;
use brightfield_shell::operation_ui::pick_survivor::{COUNT_COLUMN_FIELD, DEFAULT_ORDER_BY_FIELD};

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
    until_making(win, |win| win.press("c"));
    win.settle_reads();
}

fn retype(win: &mut OpWindow, id: &str, text: &str) {
    let rect = win
        .ctx
        .read_response(egui::Id::new(id))
        .unwrap_or_else(|| panic!("the form drew no field {id}"))
        .rect;
    win.click(rect.center());
    win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
    win.type_text(text);
    win.settle_reads();
}

#[test]
fn pick_survivor_previews_live_adds_rule_and_count_column_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1200.0);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("pick-survivor draft");
    assert_eq!(draft.long_name, "pick-survivor");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("group_by"), Some("city"));
    assert!(
        draft
            .value("rules")
            .is_some_and(|r| r.contains("\"house_age\"")),
        "{:?}",
        draft.value("rules")
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"city".to_string()),
        "{:?}",
        win.grid_columns()
    );

    // Set default_order_by and count_column, and add a rule.
    retype(&mut win, DEFAULT_ORDER_BY_FIELD, "house_age");
    retype(&mut win, COUNT_COLUMN_FIELD, "record_count");
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"record_count".to_string()),
        "{:?}",
        win.grid_columns()
    );

    win.click_text("+ Add rule");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    let columns = win.grid_columns();
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{}_survivor_by_city", win.table());
    assert_eq!(kept[0].name, name);
    assert!(win.making().is_none());
    assert_eq!(win.snapshot(), before);

    let statement = kept[0].statement.clone();
    win.save()
        .unwrap_or_else(|e| panic!("the Save records: {e}"));
    assert!(win.manifest_steps().contains(&name));
    assert_eq!(win.model_of(&name), statement);

    let mut again = win.reopen();
    assert!(!again.step_ran(&name));
    again.show_grid_of(&name);
    assert_eq!(again.preview_columns(), columns);
}

#[test]
fn pick_survivor_starts_from_header_menu_and_palette_with_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Pick a surviving record");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("pick-survivor"));
    assert_eq!(win.making(), Some(from_key));
}

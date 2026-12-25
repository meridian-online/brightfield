//! `read-ods` in the window: start from the key and from the palette, type a
//! local OpenDocument spreadsheet's path, preview its first sheet live with
//! the `rusty_sheet` extension loaded first, turn the header row off and on,
//! name another sheet, keep on Enter, Save, reopen, and Run.
//!
//! The `rusty_sheet` extension is a community one, installed from the network
//! the first time a preview or a run asks for it.

use brightfield_shell::operation_ui::read_ods::{PATH_FIELD, SHEET_FIELD};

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

fn start_with_key(win: &mut OpWindow) {
    win.cursor_on("city");
    until_making(win, |win| win.press("ctrl-u"));
    win.settle_reads();
}

/// A window over the data file with the reader fixture `file` copied beside it.
fn window_with(file: &str) -> OpWindow {
    OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/readers")
            .join(file);
        std::fs::copy(&from, dir.join(file)).expect("the reader fixture copies");
    })
}

/// Put the keyboard in the form's field `id`.
fn focus(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
    win.settle();
}

/// Take the keyboard out of the form's field `id`, so Enter keeps the step.
fn leave(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.surrender_focus(egui::Id::new(id)));
    win.settle();
}

#[test]
fn read_ods_previews_a_sheet_keeps_saves_reopens_and_runs() {
    let mut win = window_with("stock.ods");
    start_with_key(&mut win);
    let draft = win.making().expect("read-ods draft");
    assert_eq!(draft.long_name, "read-ods");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("path"), None);

    // With no path the step is not kept, and Enter says what arc needs.
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert_eq!(win.said().as_deref(), Some("read-ods needs path"));

    // The first sheet, its first row the column names.
    focus(&mut win, PATH_FIELD);
    win.type_text("stock.ods");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["item", "qty", "price"]);
    let mut items = vec![win.grid_cell(0, "item"), win.grid_cell(1, "item")];
    items.sort();
    assert_eq!(
        items,
        vec![Some("lamp".to_string()), Some("rug".to_string())]
    );

    // With the header row off, the columns take the sheet's letters.
    win.click_text("First row holds the column names");
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("header").map(str::to_owned)),
        Some("false".to_string())
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["A", "B", "C"]);
    win.click_text("First row holds the column names");
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("header").map(str::to_owned)),
        Some(String::new())
    );
    assert_eq!(win.grid_columns(), vec!["item", "qty", "price"]);

    // The sheet named.
    focus(&mut win, SHEET_FIELD);
    win.type_text("Sites");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    let columns = win.grid_columns();
    assert!(columns.iter().any(|c| c == "code"), "{columns:?}");
    assert_eq!(columns.len(), 2, "{columns:?}");

    leave(&mut win, SHEET_FIELD);
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_ods");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records read-ods");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_ods"),
        "{:?}",
        win.manifest_steps()
    );
    let model = win.model_of("table_ods");
    assert!(model.starts_with("-- generated: read-ods"), "{model}");
    assert!(
        model.contains("read_sheet('stock.ods', sheet = 'Sites', header = true)"),
        "{model}"
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_ods");
    reopened.wait_for_preview();
    assert_eq!(reopened.preview_columns(), columns);

    reopened.run_to_end();
    assert_eq!(
        reopened.db_text("SELECT count(*)::VARCHAR FROM table_ods"),
        ["2"],
        "{}",
        reopened.banners()
    );
}

#[test]
fn read_ods_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("read-ods"));
    assert_eq!(win.making(), Some(from_key));
}

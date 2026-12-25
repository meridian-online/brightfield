//! `read-html-table` in the window: start from the key and from the palette,
//! type a local page's path, pick its second table, keep on Enter, Save,
//! reopen, and Run.
//!
//! Brightfield previews neither the draft nor the saved step, and says Run
//! reads the page. The run loads the `webbed` extension, a community one
//! installed from the network the first time a run asks for it.

use brightfield_shell::operation_ui::read_html_table::{PATH_FIELD, TABLE_NUMBER_FIELD};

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
    until_making(win, |win| win.press("ctrl-f"));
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

fn value(win: &OpWindow, key: &str) -> Option<String> {
    win.making().and_then(|d| d.value(key).map(str::to_owned))
}

#[test]
fn read_html_table_keeps_saves_says_run_reads_it_and_runs() {
    let mut win = window_with("tables.html");
    start_with_key(&mut win);
    let draft = win.making().expect("read-html-table draft");
    assert_eq!(draft.long_name, "read-html-table");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("path"), None);

    // With no path the step is not kept, and Enter says what arc needs.
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert_eq!(win.said().as_deref(), Some("read-html-table needs path"));

    // arc admits the draft, and no row is read before a run.
    focus(&mut win, PATH_FIELD);
    win.type_text("tables.html");
    win.settle_reads();
    assert_eq!(win.app.operation_refusal(), None);
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(win.grid_columns().is_empty(), "{:?}", win.grid_columns());

    focus(&mut win, TABLE_NUMBER_FIELD);
    win.type_text("2");
    assert_eq!(value(&win, "table_number").as_deref(), Some("2"));
    win.click_text("First row holds the column names");
    assert_eq!(value(&win, "header_row").as_deref(), Some("true"));
    win.click_text("First row holds the column names");
    assert_eq!(value(&win, "header_row").as_deref(), Some(""));
    win.settle_reads();
    assert_eq!(win.app.operation_refusal(), None);

    leave(&mut win, TABLE_NUMBER_FIELD);
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_html");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records read-html-table");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_html"),
        "{:?}",
        win.manifest_steps()
    );
    let model = win.model_of("table_html");
    assert!(
        model.starts_with("-- generated: read-html-table"),
        "{model}"
    );
    assert!(model.contains("read_text('tables.html')"), "{model}");
    assert!(model.contains("WHERE t.table_index = 1"), "{model}");

    // Reopened, the step's grid says Run reads the page.
    let mut reopened = win.reopen();
    assert!(!reopened.step_ran("table_html"), "the step is not run");
    reopened.show_grid_of("table_html");
    let refusal = reopened
        .app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.refusal())
        .map(ToString::to_string);
    assert_eq!(
        refusal.as_deref(),
        Some("Brightfield does not preview read-html-table; Run reads tables.html.")
    );

    reopened.run_to_end();
    assert_eq!(
        reopened.db_text("SELECT count(*)::VARCHAR FROM table_html"),
        ["3"],
        "{}",
        reopened.banners()
    );
    assert_eq!(
        reopened.db_text("SELECT \"Count\" FROM table_html WHERE \"Item\" = 'Chair'"),
        ["12"]
    );
}

#[test]
fn read_html_table_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("read-html-table"));
    assert_eq!(win.making(), Some(from_key));
}

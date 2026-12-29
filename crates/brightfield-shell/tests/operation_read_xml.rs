//! `read-xml` in the window: start from the key and from the palette, type a
//! local XML file's path, preview its records live with the `webbed`
//! extension loaded first, name the record element, see typed columns and
//! everything-as-text clear each other, keep on Enter, Save, reopen, and Run.
//!
//! The `webbed` extension is a community one, installed from the network the
//! first time a preview or a run asks for it.

use brightfield_shell::operation_ui::read_xml::{PATH_FIELD, RECORD_FIELD};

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
    until_making(win, |win| win.press("ctrl-i"));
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
fn read_xml_previews_records_keeps_saves_reopens_and_runs() {
    let mut win = window_with("books.xml");
    start_with_key(&mut win);
    let draft = win.making().expect("read-xml draft");
    assert_eq!(draft.long_name, "read-xml");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("path"), None);

    // With no path the step is not kept, and Enter says what arc needs.
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert_eq!(win.said().as_deref(), Some("read-xml needs path"));

    focus(&mut win, PATH_FIELD);
    win.type_text("books.xml");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    // A row for each `book`.
    focus(&mut win, RECORD_FIELD);
    win.type_text("book");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    let columns = win.grid_columns();
    for column in ["id", "title", "price"] {
        assert!(columns.iter().any(|c| c == column), "{column}: {columns:?}");
    }
    let mut titles = vec![win.grid_cell(0, "title"), win.grid_cell(1, "title")];
    titles.sort();
    assert_eq!(
        titles,
        vec![Some("Salt".to_string()), Some("Tides & Time".to_string())]
    );
    assert_eq!(win.grid_cell(2, "title"), None, "the file has two books");

    // arc takes typed columns or everything as text, never both.
    win.click_text("Read every column as text");
    assert_eq!(value(&win, "all_varchar").as_deref(), Some("true"));
    win.click_text("+ Add column");
    assert_eq!(value(&win, "all_varchar").as_deref(), Some(""));
    assert_eq!(
        value(&win, "columns").as_deref(),
        Some(r#"[{"name":"col","type":"VARCHAR"}]"#)
    );
    win.click_text("Read every column as text");
    assert_eq!(value(&win, "columns").as_deref(), Some(""));
    assert_eq!(value(&win, "all_varchar").as_deref(), Some("true"));
    win.click_text("Read every column as text");
    assert_eq!(value(&win, "all_varchar").as_deref(), Some(""));

    win.click_text("Add a filename column");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    let columns = win.grid_columns();
    assert!(columns.iter().any(|c| c == "filename"), "{columns:?}");

    leave(&mut win, RECORD_FIELD);
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_xml");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records read-xml");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_xml"),
        "{:?}",
        win.manifest_steps()
    );
    let model = win.model_of("table_xml");
    assert!(model.starts_with("-- generated: read-xml"), "{model}");
    assert!(
        model.contains(
            "read_xml('books.xml', record_element = 'book', inference_mode = 'sax', sample_files = -1, filename = true)"
        ),
        "{model}"
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_xml");
    reopened.wait_for_preview();
    assert_eq!(reopened.preview_columns(), columns);

    reopened.run_to_end();
    assert_eq!(
        reopened.db_text("SELECT count(*)::VARCHAR FROM table_xml"),
        ["2"],
        "{}",
        reopened.banners()
    );
}

#[test]
fn read_xml_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("read-xml"));
    assert_eq!(win.making(), Some(from_key));
}

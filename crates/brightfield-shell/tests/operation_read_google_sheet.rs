//! `read-google-sheet` in the window: start from the key and from the
//! palette, type a sheet's address, name a tab, set the reader's switches,
//! keep on Enter, Save, read the recorded step back, and reopen.
//!
//! The step reads the sheet from the web, so Brightfield previews neither the
//! draft nor the saved step, and says Run reads it. No test here runs the
//! step: a run would ask Google for a sheet.

use brightfield_shell::operation_ui::read_google_sheet::{GID_FIELD, SHEET_FIELD};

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
    until_making(win, |win| win.press("ctrl-h"));
    win.settle_reads();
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

/// The document id Google's own guides use for their sample sheet.
const SHEET: &str = "1BxiMVs0XRA5nFMdKvBdBZjgmUUqptlbs74OgvE2upms";

#[test]
fn read_google_sheet_keeps_saves_and_reopens_saying_run_reads_it() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let draft = win.making().expect("read-google-sheet draft");
    assert_eq!(draft.long_name, "read-google-sheet");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("sheet"), None);

    // With no address the step is not kept, and Enter says what arc needs.
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert_eq!(win.said().as_deref(), Some("read-google-sheet needs sheet"));

    // arc admits the address, and no row is read: the sheet is on the web.
    focus(&mut win, SHEET_FIELD);
    win.type_text(&format!(
        "https://docs.google.com/spreadsheets/d/{SHEET}/edit#gid=7"
    ));
    win.settle_reads();
    assert_eq!(win.app.operation_refusal(), None);
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(win.grid_columns().is_empty(), "{:?}", win.grid_columns());
    assert!(
        win.texts
            .iter()
            .any(|t| t.contains("The sheet is read live")),
        "expected arc's note that the sheet is read at each run, got: {:?}",
        win.texts
    );

    // The tab typed is the one read, whatever the address names.
    focus(&mut win, GID_FIELD);
    win.type_text("3");
    win.click_text("First row holds the column names");
    win.click_text("Read every column as text");
    win.settle_reads();
    let draft = win.making().expect("read-google-sheet draft");
    assert_eq!(draft.value("gid"), Some("3"));
    assert_eq!(draft.value("header"), Some("false"));
    assert_eq!(draft.value("all_varchar"), Some("true"));
    assert_eq!(win.app.operation_refusal(), None);

    leave(&mut win, GID_FIELD);
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_sheet");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records read-google-sheet");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_sheet"),
        "{:?}",
        win.manifest_steps()
    );
    let export = format!("https://docs.google.com/spreadsheets/d/{SHEET}/export?format=csv&gid=3");
    let model = win.model_of("table_sheet");
    assert!(
        model.starts_with("-- generated: read-google-sheet"),
        "{model}"
    );
    assert!(
        model.contains(&format!(
            "read_csv('{export}', header = false, all_varchar = true)"
        )),
        "{model}"
    );

    // Reopened, the step is listed and its grid says Run reads the sheet.
    let mut reopened = win.reopen();
    assert!(!reopened.step_ran("table_sheet"), "the step is not run");
    reopened.show_grid_of("table_sheet");
    let refusal = reopened
        .app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.refusal())
        .map(ToString::to_string);
    assert_eq!(
        refusal,
        Some(format!(
            "Brightfield does not preview read-google-sheet, which reads the sheet from the web; Run reads {export}."
        ))
    );
}

#[test]
fn read_google_sheet_refuses_what_is_no_sheet_address_in_arcs_words() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);

    focus(&mut win, SHEET_FIELD);
    win.type_text("not-a-sheet");
    win.settle_reads();
    let refusal = win
        .app
        .operation_refusal()
        .map(str::to_string)
        .expect("arc refuses the address");
    assert!(refusal.contains("Google Sheets address"), "{refusal}");

    leave(&mut win, SHEET_FIELD);
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty(), "a refused draft is not kept");
}

#[test]
fn read_google_sheet_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("read-google-sheet"));
    assert_eq!(win.making(), Some(from_key));
}

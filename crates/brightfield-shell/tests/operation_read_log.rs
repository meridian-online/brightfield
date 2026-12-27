//! `read-log` in the window: start from the key and from the palette, type a
//! local access log's path, preview its lines live, add the file-name column,
//! switch to syslog, keep on Enter, Save, reopen, and Run. The step loads no
//! extension, so nothing here needs the network.

use brightfield_shell::operation_ui::read_log::PATH_FIELD;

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
    until_making(win, |win| win.press("ctrl-e"));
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

/// Click the text drawn that is exactly `label`.
fn click_exact(win: &mut OpWindow, label: &str) {
    let at = win
        .text_rects
        .iter()
        .rev()
        .find(|(drawn, _)| drawn == label)
        .unwrap_or_else(|| panic!("no exact text {label:?}: {:?}", win.texts))
        .1
        .center();
    win.click(at);
}

const ACCESS_COLUMNS: [&str; 14] = [
    "line_number",
    "host",
    "ident",
    "remote_user",
    "requested_at",
    "method",
    "url",
    "protocol",
    "status",
    "bytes",
    "referrer",
    "user_agent",
    "parsed",
    "line",
];

#[test]
fn read_log_previews_an_access_log_keeps_saves_reopens_and_runs() {
    let mut win = window_with("access.log");
    start_with_key(&mut win);
    let draft = win.making().expect("read-log draft");
    assert_eq!(draft.long_name, "read-log");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("format"), Some("access"));
    assert_eq!(draft.value("path"), None);

    // With no path the step is not kept, and Enter says what arc needs.
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert_eq!(win.said().as_deref(), Some("read-log needs path"));

    focus(&mut win, PATH_FIELD);
    win.type_text("access.log");
    win.settle_reads();

    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), ACCESS_COLUMNS);
    assert_eq!(win.grid_cell(0, "host").as_deref(), Some("203.0.113.7"));
    assert_eq!(win.grid_cell(0, "url").as_deref(), Some("/index.html"));
    assert_eq!(win.grid_cell(1, "status").as_deref(), Some("500"));
    assert_eq!(win.grid_cell(1, "remote_user").as_deref(), Some("ada"));
    // The line that is no request is kept, unparsed.
    assert_eq!(win.grid_cell(2, "parsed").as_deref(), Some("false"));
    assert_eq!(
        win.grid_cell(2, "line").as_deref(),
        Some("this line is not a request")
    );
    assert_eq!(win.grid_cell(3, "line"), None, "the log has three lines");

    win.click_text("Add a filename column");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    let mut with_filename = vec!["filename"];
    with_filename.extend(ACCESS_COLUMNS);
    assert_eq!(win.grid_columns(), with_filename);

    leave(&mut win, PATH_FIELD);
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_log");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records read-log");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_log"),
        "{:?}",
        win.manifest_steps()
    );
    let model = win.model_of("table_log");
    assert!(model.starts_with("-- generated: read-log"), "{model}");
    assert!(model.contains("FROM read_text('access.log')"), "{model}");

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_log");
    reopened.wait_for_preview();
    assert_eq!(reopened.preview_columns(), with_filename);

    reopened.run_to_end();
    assert_eq!(
        reopened.db_text("SELECT count(*)::VARCHAR FROM table_log"),
        ["3"],
        "{}",
        reopened.banners()
    );
    assert_eq!(
        reopened.db_text("SELECT host FROM table_log WHERE parsed ORDER BY line_number"),
        ["203.0.113.7", "198.51.100.4"]
    );
}

#[test]
fn read_log_switches_to_syslog_and_previews_its_messages() {
    let mut win = window_with("syslog.log");
    start_with_key(&mut win);

    click_exact(&mut win, "syslog");
    assert_eq!(
        win.making()
            .and_then(|d| d.value("format").map(str::to_owned)),
        Some("syslog".to_string())
    );
    focus(&mut win, PATH_FIELD);
    win.type_text("syslog.log");
    win.settle_reads();

    assert!(!win.grid_faded(), "{:?}", win.said());
    let columns = win.grid_columns();
    for column in ["facility", "severity", "logged_at", "app", "message"] {
        assert!(columns.iter().any(|c| c == column), "{column}: {columns:?}");
    }
    assert_eq!(win.grid_cell(0, "app").as_deref(), Some("su"));
    assert_eq!(win.grid_cell(1, "message").as_deref(), Some("started"));
    // Six lines hold text: the blank one is passed over.
    assert_eq!(win.grid_cell(5, "parsed").as_deref(), Some("false"));
    assert_eq!(win.grid_cell(6, "parsed"), None);

    // Back to an access log, the same file's lines fit no request.
    click_exact(&mut win, "access log");
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("format").map(str::to_owned)),
        Some("access".to_string())
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), ACCESS_COLUMNS);
    assert_eq!(win.grid_cell(0, "parsed").as_deref(), Some("false"));
}

#[test]
fn read_log_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("read-log"));
    assert_eq!(win.making(), Some(from_key));
}

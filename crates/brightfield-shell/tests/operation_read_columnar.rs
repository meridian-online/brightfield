//! `read-columnar` in the window: read a local Parquet file with reader
//! options, switch across columnar formats (clearing incompatible options),
//! preview live, keep on Enter, Save, and reopen.

use brightfield_shell::operation_ui::read_columnar::PATH_FIELD;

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
    until_making(win, |win| win.press("ctrl-k"));
    win.settle_reads();
}

#[test]
fn read_columnar_previews_parquet_keeps_saves_and_reopens() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        let out = dir.join("orders.parquet");
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        conn.execute_batch(&format!(
            "COPY (SELECT 1 AS order_id, 'north' AS region UNION ALL SELECT 2, 'south') \
             TO '{}' (FORMAT PARQUET);",
            out.display()
        ))
        .expect("write parquet fixture");
    });
    start_with_key(&mut win);
    let draft = win.making().expect("read-columnar draft");
    assert_eq!(draft.long_name, "read-columnar");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("format"), Some("parquet"));

    win.click_text("./data.parquet");
    win.type_text("orders.parquet");
    win.click_text("Include filename column");
    win.settle_reads();

    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["order_id", "region", "filename"]);
    assert_eq!(win.grid_cell(0, "order_id").as_deref(), Some("1"));
    assert_eq!(win.grid_cell(1, "region").as_deref(), Some("south"));

    win.ctx
        .memory_mut(|m| m.surrender_focus(egui::Id::new(PATH_FIELD)));
    win.settle();
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_columnar_parquet");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records read-columnar");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "table_columnar_parquet"),
        "{:?}",
        win.manifest_steps()
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_columnar_parquet");
    reopened.wait_for_preview();
    assert_eq!(
        reopened.preview_columns(),
        vec!["order_id", "region", "filename"]
    );
}

#[test]
fn read_columnar_format_switches_and_remote_path_leaves_preview_to_run() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);

    // Toggle a Parquet option, then switch to ORC and verify it clears.
    win.click_text("Include filename column");
    assert_eq!(
        win.making()
            .and_then(|d| d.value("filename").map(str::to_owned)),
        Some("true".to_string())
    );
    win.click_text("ORC");
    let draft = win.making().expect("orc draft");
    assert_eq!(draft.value("format"), Some("orc"));
    assert_eq!(draft.value("filename"), Some(""));

    // Switch to Delta and Iceberg, checking format transitions and remote path handling.
    let click_exact = |win: &mut OpWindow, label: &str| {
        let at = win
            .text_rects
            .iter()
            .find(|(drawn, _)| drawn == label)
            .unwrap_or_else(|| panic!("no exact text {label:?}: {:?}", win.texts))
            .1
            .center();
        win.click(at);
    };
    click_exact(&mut win, "Delta");
    assert_eq!(
        win.making()
            .and_then(|d| d.value("format").map(str::to_owned)),
        Some("delta".to_string())
    );
    click_exact(&mut win, "Iceberg");
    assert_eq!(
        win.making()
            .and_then(|d| d.value("format").map(str::to_owned)),
        Some("iceberg".to_string())
    );
    click_exact(&mut win, "Parquet");
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new(PATH_FIELD)));
    win.settle();
    win.type_text("s3://example-bucket/orders.parquet");
    win.settle_reads();

    assert!(
        win.texts
            .iter()
            .any(|t| t.contains("is read live at each run")),
        "expected remote path notice in drawn text, got: {:?} (said: {:?})",
        win.texts,
        win.said()
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
}

#[test]
fn read_columnar_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");
    win.key(egui::Key::Escape);
    win.settle();

    until_making(&mut win, |win| win.palette("read-columnar"));
    let from_palette = win.making().expect("draft from palette");
    assert_eq!(from_palette, from_key);
}

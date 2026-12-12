//! `list-files` in the window: list files in the Protocol folder with glob and
//! size filters, toggle raw bytes, preview live, keep on Enter, Save, and
//! reopen.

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
    until_making(win, |win| win.press("ctrl-d"));
    win.settle_reads();
}

#[test]
fn list_files_previews_folder_filters_and_saves() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join("notes.txt"), "hello world\n").expect("write notes fixture");
    });
    start_with_key(&mut win);
    let draft = win.making().expect("list-files draft");
    assert_eq!(draft.long_name, "list-files");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("path"), Some("*"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["filename", "size", "last_modified"]
    );

    // Filter to `*.txt` and include raw bytes.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("list-files-path")));
    win.settle();
    win.key(egui::Key::Backspace);
    win.type_text("*.txt");
    win.click_text("include raw bytes");
    win.settle_reads();

    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["filename", "size", "last_modified", "content"]
    );
    assert!(
        win.grid_cell(0, "filename")
            .is_some_and(|name| name.ends_with("notes.txt")),
        "{:?}",
        win.grid_cell(0, "filename")
    );

    // Add a `min_size` filter of 1 byte and verify preview stays clean.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("list-files-min-size")));
    win.settle();
    win.type_text("1");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.ctx
        .memory_mut(|m| m.surrender_focus(egui::Id::new("list-files-min-size")));
    win.settle();
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_files");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records list-files");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_files"),
        "{:?}",
        win.manifest_steps()
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_files");
    reopened.wait_for_preview();
    assert_eq!(
        reopened.preview_columns(),
        vec!["filename", "size", "last_modified", "content"]
    );
}

#[test]
fn list_files_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("list-files"));
    assert_eq!(win.making(), Some(from_key));
}

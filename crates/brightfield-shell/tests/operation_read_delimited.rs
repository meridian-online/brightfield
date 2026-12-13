//! `read-delimited` in the window: read a semicolon-delimited file with
//! skipped lines and a fixed-width file, preview live, keep on Enter, Save,
//! and reopen.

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
    until_making(win, |win| win.press("ctrl-r"));
    win.settle_reads();
}

#[test]
fn read_delimited_previews_semicolon_file_keeps_saves_and_reopens() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(
            dir.join("semicolon.txt"),
            "# leading comment\ncode;amount\nA;10\nB;25\n",
        )
        .expect("write semicolon fixture");
    });
    start_with_key(&mut win);
    let draft = win.making().expect("read-delimited draft");
    assert_eq!(draft.long_name, "read-delimited");
    assert_eq!(draft.on, None);

    // Type the relative path, pick `;` delimiter, and skip 1 leading comment line.
    win.click_text("./data.csv");
    win.type_text("semicolon.txt");
    win.click_text(";");
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("read-delimited-skip")));
    win.settle();
    win.type_text("1");
    win.settle_reads();

    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["code", "amount"]);
    assert_eq!(win.grid_cell(0, "code").as_deref(), Some("A"));
    assert_eq!(win.grid_cell(1, "amount").as_deref(), Some("25"));

    // Leave the text field so Enter keeps the step.
    win.ctx
        .memory_mut(|m| m.surrender_focus(egui::Id::new("read-delimited-skip")));
    win.settle();
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_delimited");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records read-delimited");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_delimited"),
        "{:?}",
        win.manifest_steps()
    );

    // Reopen the saved Protocol and confirm the recorded step previews its rows.
    let mut reopened = win.reopen();
    reopened.show_grid_of("table_delimited");
    reopened.wait_for_preview();
    assert_eq!(reopened.preview_columns(), vec!["code", "amount"]);
}

#[test]
fn read_delimited_fixed_width_mode_previews_and_saves() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join("fixed.txt"), "ALPHA     0042\nBETA      0108\n")
            .expect("write fixed-width fixture");
    });
    start_with_key(&mut win);

    win.click_text("fixed width");
    win.click_text("./data.csv");
    win.type_text("fixed.txt");
    win.click_text("+ Add field");
    win.settle_reads();

    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["col_1", "col"]);
    assert_eq!(win.grid_cell(0, "col_1").as_deref(), Some("ALPHA"));
    assert_eq!(win.grid_cell(0, "col").as_deref(), Some("0042"));

    win.ctx
        .memory_mut(|m| m.surrender_focus(egui::Id::new("read-delimited-path")));
    win.settle();
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());

    win.save().expect("save records fixed-width read-delimited");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_delimited"),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn read_delimited_tab_preset_previews_tab_file_with_commas_in_values() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(
            dir.join("rows.txt"),
            "name\tnote\nAlice\ta,b,c\nBob\td,e,f\n",
        )
        .expect("write tab-delimited fixture");
    });
    start_with_key(&mut win);
    win.click_text("./data.csv");
    win.type_text("rows.txt");
    let tab_btn = win
        .text_rects
        .iter()
        .rev()
        .find(|(drawn, _)| drawn == "tab")
        .expect("tab preset button drawn")
        .1
        .center();
    win.click(tab_btn);
    win.settle_reads();

    assert_eq!(
        win.making()
            .and_then(|d| d.value("delimiter").map(str::to_owned)),
        Some("\t".to_string()),
        "tab preset sets delimiter to literal tab"
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["name", "note"]);
    assert_eq!(win.grid_cell(0, "name").as_deref(), Some("Alice"));
    assert_eq!(win.grid_cell(0, "note").as_deref(), Some("a,b,c"));
}

#[test]
fn read_delimited_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("read-delimited"));
    assert_eq!(win.making(), Some(from_key));
}

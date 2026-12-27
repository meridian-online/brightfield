//! `write-html-table` end-to-end: find from the palette, confirm the
//! Destination modal, preview HTML lines live via `webbed` without writing
//! `exports/`, set caption title and fragment toggle, keep, save, reopen, run,
//! verify written HTML on disk and post-Run Inspector summary, and edit in
//! place.

use std::time::{Duration, Instant};

use brightfield_shell::operation_ui::write_html_table::TITLE_FIELD;
use brightfield_shell::protocol::{SinkOutputTarget, EDIT_STEP, REVEAL_IN_FINDER};
use brightfield_workbench::RunState;

use crate::support::operations::OpWindow;

const SALES_CSV: &str = "region,sales\nnorth,100\nsouth,250\n";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn start_from_palette(win: &mut OpWindow, query: &str) {
    win.cursor_on("region");
    for _ in 0..600 {
        win.key(egui::Key::Space);
        assert_eq!(win.app.open_overlay(), Some("palette"));
        win.settle();
        win.type_text(query);
        win.key(egui::Key::Enter);
        win.settle();
        if win.app.open_overlay() == Some("destination") {
            return;
        }
        assert!(
            reading_description(win),
            "expected Destination modal or pending description, got overlay={:?} said={:?}",
            win.app.open_overlay(),
            win.said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never arrived for {query}");
}

fn focus(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
    win.settle();
}

fn leave(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.surrender_focus(egui::Id::new(id)));
    win.settle();
}

fn show_inspector(win: &mut OpWindow) {
    if !win.texts.iter().any(|t| t == "Columns") && !win.texts.iter().any(|t| t == "STEP") {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    if win.texts.iter().any(|t| t == "Columns") && win.texts.iter().any(|t| t == "Inspector") {
        win.click_text("Inspector");
        win.settle();
    }
}

fn open_edit_step(win: &mut OpWindow) {
    for _ in 0..600 {
        win.click_text(EDIT_STEP);
        win.settle();
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never arrived for Edit step");
}

fn cmd_s_close_form(win: &mut OpWindow) {
    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    let started = Instant::now();
    while win.making().is_some() {
        assert!(
            started.elapsed().as_secs() < 30,
            "Cmd+S never closed form: {:?}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(10));
        win.settle();
    }
    win.settle();
}

#[test]
fn write_html_table_palette_preview_keep_save_run_summary_and_edit() {
    let mut win = OpWindow::on_inline_csv_prepared("sales.csv", SALES_CSV, |_| {});
    start_from_palette(&mut win, "write-html-table");

    // Confirm default `exports/sales.html` into the Operation form.
    win.key(egui::Key::Enter);
    win.settle();
    win.settle_reads();
    let draft = win.making().expect("write-html-table form opens");
    assert_eq!(draft.long_name, "write-html-table");
    assert_eq!(draft.value("path"), Some("exports/sales.html"));
    assert!(
        !win.dir().join("exports").exists(),
        "preview must not create exports/"
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Set caption title and switch to a bare <table> fragment.
    focus(&mut win, TITLE_FIELD);
    win.type_text("Regional Sales");
    leave(&mut win, TITLE_FIELD);
    win.click_text("Write a complete web page");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.making().expect("draft").value("page"), Some("false"));
    assert!(
        win.grid_cell(0, "line")
            .is_some_and(|line| line.contains("<table><caption>Regional Sales</caption>")),
        "HTML preview should show fragment table with caption: {:?}",
        win.grid_cell(0, "line")
    );

    win.key(egui::Key::Enter);
    win.settle();
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "sales_html");
    assert!(!win.dir().join("exports").exists());

    win.save().expect("save records write-html-table");
    assert!(win.manifest_steps().iter().any(|s| s == "sales_html"));
    assert!(!win.dir().join("exports").exists());

    // Reopen, run through `arc run`, and verify the written HTML fragment.
    let mut reopened = win.reopen();
    reopened.run_to_end();
    let html_path = reopened.dir().join("exports/sales.html");
    assert!(
        html_path.is_file(),
        "Run must create exports/sales.html: {}",
        reopened.banners()
    );
    let html = std::fs::read_to_string(&html_path).expect("read written HTML");
    assert!(!html.contains("<!DOCTYPE html>"), "{html}");
    assert!(html.contains("<caption>Regional Sales</caption>"), "{html}");
    assert!(html.contains("<td>north</td><td>100</td>"), "{html}");

    reopened.show_grid_of("sales_html");
    show_inspector(&mut reopened);
    let expected_bytes = std::fs::metadata(&html_path).expect("metadata").len();
    let summary = reopened
        .app
        .inspected_sink_output()
        .expect("post-Run sink summary")
        .clone();
    assert_eq!(
        summary.target,
        SinkOutputTarget::File {
            destination: "exports/sales.html".to_string(),
            full_path: html_path.clone(),
            bytes: Some(expected_bytes),
        }
    );
    assert!(reopened.texts.iter().any(|t| t == REVEAL_IN_FINDER));

    // Edit step in place back to a full web page and verify StaleOwnEdit.
    open_edit_step(&mut reopened);
    reopened.click_text("Write a complete web page");
    reopened.settle();
    cmd_s_close_form(&mut reopened);
    assert!(reopened.model_of("sales_html").contains("<!DOCTYPE html>"));
    reopened.show_grid_of("sales_html");
    show_inspector(&mut reopened);
    assert_eq!(
        reopened.app.protocol_model().step_run_state("sales_html"),
        RunState::StaleOwnEdit
    );
}

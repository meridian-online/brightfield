//! `write-xlsx` end-to-end: find from the palette, confirm the Destination
//! modal, preview rows without writing `exports/`, configure sheet name and
//! header row, keep, save, reopen, run, read the workbook back with `calamine`,
//! inspect the post-Run output summary, and edit the saved step in place.

use std::time::{Duration, Instant};

use brightfield_shell::operation_ui::write_xlsx::SHEET_FIELD;
use brightfield_shell::protocol::{SinkOutputTarget, EDIT_STEP, REVEAL_IN_FINDER};
use brightfield_workbench::RunState;
use calamine::{open_workbook, Reader, Xlsx};

use crate::support::operations::OpWindow;

const ORDERS_CSV: &str = "id,region,amount\n1,north,10\n2,south,25\n3,north,15\n";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

/// Start `long_name` from the command palette, retrying briefly while arc's
/// description loads, and wait until the Destination modal opens.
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
fn write_xlsx_palette_preview_keep_save_run_summary_and_edit() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    start_from_palette(&mut win, "write-xlsx");

    // Confirm the default `exports/orders.xlsx` destination into the Operation form.
    win.key(egui::Key::Enter);
    win.settle();
    win.settle_reads();
    let draft = win.making().expect("write-xlsx form opens");
    assert_eq!(draft.long_name, "write-xlsx");
    assert_eq!(draft.value("path"), Some("exports/orders.xlsx"));
    assert!(
        !win.dir().join("exports").exists(),
        "preview must not create exports/"
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Set custom sheet name and keep on Enter.
    focus(&mut win, SHEET_FIELD);
    win.type_text("Summary");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.making().expect("draft").value("sheet"), Some("Summary"));
    leave(&mut win, SHEET_FIELD);
    win.key(egui::Key::Enter);
    win.settle();
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "orders_xlsx");
    assert!(
        !win.dir().join("exports").exists(),
        "keeping must not create exports/"
    );

    // Save records the generated step without writing the workbook yet.
    win.save().expect("save records write-xlsx");
    assert!(win.manifest_steps().iter().any(|s| s == "orders_xlsx"));
    let model = win.model_of("orders_xlsx");
    assert!(model.contains("FORMAT xlsx"), "{model}");
    assert!(model.contains("SHEET 'Summary'"), "{model}");
    assert!(!win.dir().join("exports").exists());

    // Reopen, run through `arc run`, and read back the workbook with `calamine`.
    let mut reopened = win.reopen();
    reopened.run_to_end();
    let xlsx_path = reopened.dir().join("exports/orders.xlsx");
    assert!(
        xlsx_path.is_file(),
        "Run must create exports/orders.xlsx: {}",
        reopened.banners()
    );
    let mut wb: Xlsx<_> = open_workbook(&xlsx_path).expect("valid xlsx workbook");
    assert_eq!(wb.sheet_names(), vec!["Summary".to_string()]);
    let range = wb.worksheet_range("Summary").expect("Summary sheet reads");
    assert_eq!(range.height(), 4, "header + 3 rows");
    assert_eq!(
        range.get_value((0, 1)).map(ToString::to_string),
        Some("region".into())
    );
    assert_eq!(
        range.get_value((1, 1)).map(ToString::to_string),
        Some("north".into())
    );

    // Post-Run Inspector summary shows destination, exact byte size, and Reveal in Finder.
    reopened.show_grid_of("orders_xlsx");
    show_inspector(&mut reopened);
    let expected_bytes = std::fs::metadata(&xlsx_path).expect("metadata").len();
    let summary = reopened
        .app
        .inspected_sink_output()
        .expect("post-Run sink summary")
        .clone();
    assert_eq!(
        summary.target,
        SinkOutputTarget::File {
            destination: "exports/orders.xlsx".to_string(),
            full_path: xlsx_path.clone(),
            bytes: Some(expected_bytes),
        }
    );
    assert!(reopened.texts.iter().any(|t| t == REVEAL_IN_FINDER));
    reopened.click_text(REVEAL_IN_FINDER);
    reopened.settle();
    assert_eq!(reopened.app.last_revealed_path(), Some(xlsx_path.as_path()));

    // Edit step in place: turn header off and update sheet, then check Stale state.
    assert!(reopened.texts.iter().any(|t| t == EDIT_STEP));
    open_edit_step(&mut reopened);
    reopened.click_text("Write column names in the first row");
    reopened.settle();
    assert_eq!(
        reopened.making().expect("edit draft").value("header"),
        Some("false")
    );
    cmd_s_close_form(&mut reopened);
    assert!(reopened.model_of("orders_xlsx").contains("HEADER false"));
    reopened.show_grid_of("orders_xlsx");
    show_inspector(&mut reopened);
    assert_eq!(
        reopened.app.protocol_model().step_run_state("orders_xlsx"),
        RunState::StaleOwnEdit
    );
    assert_eq!(reopened.app.inspected_sink_output(), None);

    // Reverting the SQL sink edit back to its last-run settings returns it to
    // Fresh and restores the post-Run Inspector output summary.
    open_edit_step(&mut reopened);
    reopened.click_text("Write column names in the first row");
    reopened.settle();
    assert!(reopened
        .making()
        .expect("edit draft")
        .value("header")
        .unwrap_or_default()
        .is_empty());
    cmd_s_close_form(&mut reopened);
    reopened.show_grid_of("orders_xlsx");
    show_inspector(&mut reopened);
    assert_eq!(
        reopened.app.protocol_model().step_run_state("orders_xlsx"),
        RunState::Fresh
    );
    assert!(reopened.app.inspected_sink_output().is_some());
}

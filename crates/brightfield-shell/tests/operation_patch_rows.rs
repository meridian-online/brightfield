//! `patch-rows` in the window: edit cells, set cells to null, delete rows, and
//! insert new rows directly in the grid, previewed live through arc's
//! `patch-rows` operation and saved as a Parquet patch file under `patches/`
//! loaded by `read-file` and applied by `patch-rows`.

use crate::support::harness::runner;
use crate::support::operations::OpWindow;
use brightfield_shell::run::arc_with_args;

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

fn preview_rows(win: &OpWindow) -> usize {
    win.app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .map_or(0, |page| page.rows.len())
}

fn start_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_making(win, |win| win.press("shift-e"));
    win.settle_reads();
    // Run one more frame so `patch_grid_pass` syncs `selected_cell` on the drawn preview grid.
    win.settle();
}

/// Clear the focused single-line text field and type `text`.
fn replace_focused_text(win: &mut OpWindow, text: &str) {
    win.key(egui::Key::End);
    for _ in 0..16 {
        win.key(egui::Key::Backspace);
    }
    win.type_text(text);
}

/// Send a real primary double-click on the grid cell control showing `text`.
fn double_click_cell_text(win: &mut OpWindow, text: &str) {
    let at = win
        .app
        .chart_doc()
        .controls
        .iter()
        .find(|c| c.name == text)
        .unwrap_or_else(|| {
            let labels: Vec<&str> = win
                .app
                .chart_doc()
                .controls
                .iter()
                .map(|c| c.name.as_str())
                .collect();
            panic!("no grid cell control holding {text:?}: {labels:?}")
        })
        .rect
        .center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    win.run(vec![egui::Event::PointerMoved(at)]);
    win.run(vec![
        button(true),
        button(false),
        button(true),
        button(false),
    ]);
    win.settle();
}

#[test]
fn patch_rows_edits_cells_deletes_and_inserts_rows_saves_patch_file_and_runs() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");

    let draft = win.making().expect("patch-rows draft");
    assert_eq!(draft.long_name, "patch-rows");
    assert_eq!(draft.on, Some(win.table()));
    // `order` is verified unique across the full table via ColumnFacts moments,
    // so it is proposed ahead of unverified text columns.
    assert_eq!(draft.value("keys"), Some("order"));
    assert_eq!(draft.value("action_column"), Some("__arc_action"));
    assert_eq!(preview_rows(&win), 3, "{:?}", win.said());
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Keeping with zero edits refuses gently and stays open.
    win.click_text("Keep edits");
    assert!(win.kept().is_empty());
    assert!(win.making().is_some());
    assert!(
        win.said()
            .is_some_and(|s| s.contains("Edit a cell, delete a row, or insert a row")),
        "{:?}",
        win.said()
    );

    // 1. Cursor stays on (row 0, house_age = "28"); Esc while typing in Selected
    // Cell reverts the draft value without dropping the patch session, then Apply
    // updates it to `99`.
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("28"));
    win.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win.run(Vec::new());
    replace_focused_text(&mut win, "999");
    win.key(egui::Key::Escape);
    assert!(
        win.making().is_some(),
        "Esc in Selected Cell must revert only that box, not drop the patch session"
    );
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("28"));
    assert_eq!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .map(|p| p.edits.len()),
        Some(0)
    );

    win.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win.run(Vec::new());
    replace_focused_text(&mut win, "99");
    win.click_text("Apply");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("99"));

    // 1b. Inline grid edit via real double-click on grid cell `"99"`:
    // first double-click and cancel with Esc (keeps patch-rows open!),
    // second double-click and move cursor away (closes inline editor cleanly!),
    // third double-click, type `105`, and commit with Enter (keeps patch-rows open!).
    double_click_cell_text(&mut win, "99");
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_some()),
        "double-click on grid cell must open inline editor"
    );
    replace_focused_text(&mut win, "123");
    win.key(egui::Key::Escape);
    assert!(
        win.making().is_some(),
        "Esc inside inline cell editor must cancel only the cell edit, not drop patch-rows"
    );
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_none() && p.edits.len() == 1),
        "Esc must close inline editor without staging the cancelled text"
    );
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("99"));

    double_click_cell_text(&mut win, "99");
    assert!(win
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| p.inline_edit.is_some()));
    // Moving cursor away from the cell closes the inline editor so no hidden widget stays open.
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 1, col: 1 });
    win.settle();
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_none()),
        "moving cursor away must close the inline editor"
    );

    double_click_cell_text(&mut win, "99");
    replace_focused_text(&mut win, "105");
    win.key(egui::Key::Enter);
    win.settle_reads();
    assert!(
        win.making().is_some(),
        "Enter inside inline cell editor must commit only the cell edit, not keep the whole patch"
    );
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("105"));

    // 2. Set a cell to NULL (`replace` action) on row 0's `median income`, preserving `house_age = 105`.
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 3 });
    win.settle();
    win.click_text("Set null");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "median income").as_deref(), Some("NULL"));
    assert_eq!(
        win.grid_cell(0, "house_age").as_deref(),
        Some("105"),
        "replace action must preserve untouched edited values on the same row"
    );

    // 3. Delete row 2 (`Concord`) via Delete row button.
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 2, col: 1 });
    win.settle();
    win.click_text("Delete row");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(preview_rows(&win), 2, "deleting one row leaves 2 rows");

    // 4. Insert a new row via `+ Insert row` (including reserved `order` and space-named `median income`).
    win.click_text("+ Insert row");
    win.settle();
    for (col, val) in [
        ("city", "Napa"),
        ("house_age", "15"),
        ("order", "6"),
        ("median income", "4.25"),
    ] {
        win.ctx.memory_mut(|m| {
            m.request_focus(brightfield_shell::operation_ui::patch_rows::insert_field_id(col));
        });
        win.run(Vec::new());
        win.type_text(val);
    }
    win.click_text("Add row");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(preview_rows(&win), 3, "inserting one row restores 3 rows");
    let cities: Vec<String> = (0..3).filter_map(|r| win.grid_cell(r, "city")).collect();
    assert!(
        cities.iter().any(|c| c == "Napa"),
        "inserted row missing: {cities:?}"
    );

    // 5. Keep edits: writes no file to the Protocol folder before Save.
    let before = win.snapshot();
    win.click_text("Keep edits");
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_patched", win.table()));
    assert!(kept[0].patch.is_some());
    assert_eq!(win.snapshot(), before);

    // 6. Save records `patches/<table_patch>.parquet`, `read-file`, and `patch-rows`.
    win.save().expect("save records patch file and steps");
    let patch_file = win
        .dir()
        .join("patches")
        .join(format!("{}_patch.parquet", win.table()));
    assert!(
        patch_file.is_file(),
        "expected patch file at {}",
        patch_file.display()
    );
    let steps = win.manifest_steps();
    assert!(
        steps.iter().any(|s| s == &format!("{}_patch", win.table())),
        "missing read-file patch step: {steps:?}"
    );
    assert!(
        steps
            .iter()
            .any(|s| s == &format!("{}_patched", win.table())),
        "missing patch-rows step: {steps:?}"
    );

    // 7. Reopening the saved (un-run) Protocol loads the `patch-rows` step
    // cleanly as a generated step (no folder refusal) and previews its patched
    // rows from the saved Parquet patch file.
    let patched_name = format!("{}_patched", win.table());
    let mut reopened = win.reopen();
    assert_eq!(
        reopened.app.protocol_doc().model.folder_refused(),
        None,
        "reopened patch Protocol must lay out cleanly without refusal"
    );
    let gen_step = reopened
        .app
        .protocol_doc()
        .model
        .generated()
        .and_then(|g| g.steps.iter().find(|s| s.name == patched_name))
        .unwrap_or_else(|| panic!("missing generated step {patched_name}"));
    assert_eq!(
        gen_step.effect,
        brightfield_shell::generated::StepEffect::Generated("patch-rows".to_string())
    );
    reopened.show_grid_of(&patched_name);
    assert!(!reopened.grid_faded(), "{:?}", reopened.said());
    assert_eq!(reopened.grid_cell(0, "house_age").as_deref(), Some("105"));
    assert_eq!(
        reopened.grid_cell(0, "median income").as_deref(),
        Some("NULL")
    );
    let reopened_cities: Vec<String> = (0..3)
        .filter_map(|r| reopened.grid_cell(r, "city"))
        .collect();
    assert!(
        reopened_cities.iter().any(|c| c == "Napa"),
        "reopened preview missing inserted row: {reopened_cities:?}"
    );

    // 8. Saved Protocol executes cleanly end-to-end under `arc run`.
    let run_out = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        run_out.succeeded,
        "arc run failed on saved patch Protocol:\nstdout: {}\nstderr: {}",
        run_out.stdout, run_out.stderr
    );
}

#[test]
fn patch_rows_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Edit cells by hand");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("patch-rows"));
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn correcting_a_kept_patch_rows_step_preserves_staged_edits_and_patch_table() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");

    // Stage an edit on row 0 and keep it.
    win.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win.run(Vec::new());
    replace_focused_text(&mut win, "99");
    win.click_text("Apply");
    win.settle_reads();
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("99"));

    win.click_text("Keep edits");
    let expected_patch_table = format!("{}_patch", win.table());
    assert_eq!(win.kept().len(), 1);
    assert_eq!(
        win.kept()[0].patch.as_ref().map(|p| p.patch_table.as_str()),
        Some(expected_patch_table.as_str())
    );
    win.wait_for_preview();
    win.focus_grid();

    // Reopen `patch-rows` over the kept step: it must restore the staged edit
    // and reuse the same patch table name instead of wiping edits or taking `_2`.
    until_making(&mut win, |win| win.press("shift-e"));
    win.settle_reads();
    win.settle();
    {
        let making = win.app.chart_doc().making().expect("reopened patch-rows");
        let patch = making.patch.as_ref().expect("restored PatchState");
        assert_eq!(patch.patch_table, expected_patch_table);
        assert_eq!(patch.edits.len(), 1, "staged edit must survive reopening");
    }
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("99"));

    // Add a second edit on row 1 (`Berkeley`) and keep again.
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 1, col: 1 });
    win.settle();
    win.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win.run(Vec::new());
    replace_focused_text(&mut win, "55");
    win.click_text("Apply");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("99"));
    assert_eq!(win.grid_cell(1, "house_age").as_deref(), Some("55"));

    win.click_text("Keep edits");
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "correction replaces kept step in place");
    let kept_patch = kept[0].patch.as_ref().expect("kept PatchStep");
    assert_eq!(kept_patch.patch_table, expected_patch_table);
    assert_eq!(kept_patch.edits.len(), 2);

    win.save().expect("save corrected patch");
    let run_out = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        run_out.succeeded,
        "arc run failed on corrected patch Protocol:\nstdout: {}\nstderr: {}",
        run_out.stdout, run_out.stderr
    );
}

#[test]
fn patch_rows_on_a_kept_step_preserves_numeric_key_and_column_types() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    // Hide `city` first so the kept step is in front (no loaded `ColumnFacts`)
    // and the unique key column is numeric `order` (`BIGINT`).
    win.cursor_on("city");
    for _ in 0..600 {
        win.press("-");
        if !reading_description(&win) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    win.settle_reads();
    assert_eq!(win.kept().len(), 1, "hide-column kept step");
    win.wait_for_preview();
    win.focus_grid();
    let step_name = win.kept()[0].name.clone();
    // Place cursor on column 0 (`house_age`, since `city` was hidden) on the kept step's grid.
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 0 });
    win.settle();
    until_making(&mut win, |win| win.press("shift-e"));
    win.settle_reads();
    win.settle();
    let draft = win.making().expect("patch-rows draft on kept step");
    assert_eq!(draft.on.as_deref(), Some(step_name.as_str()));
    assert_eq!(draft.value("keys"), Some("order"));

    win.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win.run(Vec::new());
    replace_focused_text(&mut win, "77");
    win.click_text("Apply");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("77"));

    win.click_text("Keep edits");
    let kept = win.kept();
    assert_eq!(kept.len(), 2, "{:?}", win.said());
    let kept_patch = kept[1].patch.as_ref().expect("kept PatchStep").clone();
    assert!(
        kept_patch
            .setup_sql
            .contains("CAST('1' AS BIGINT) AS \"order\""),
        "numeric key must stay BIGINT on a kept step: {}",
        kept_patch.setup_sql
    );
    assert!(
        kept_patch
            .setup_sql
            .contains("CAST('77' AS BIGINT) AS \"house_age\""),
        "numeric column must stay BIGINT on a kept step: {}",
        kept_patch.setup_sql
    );

    win.save().expect("save patch on kept step");
    let patch_file = win.dir().join(&kept_patch.patch_rel_path);
    assert!(patch_file.is_file(), "expected {}", patch_file.display());
    let batches = brightfield_engine::preview_first_page(
        &patch_file,
        brightfield_engine::FileReader::Parquet,
        "patch_check",
        &[],
        10,
    )
    .expect("read saved patch parquet");
    assert!(!batches.is_empty());
    let schema = batches[0].schema();
    assert_eq!(
        schema.field_with_name("order").expect("order").data_type(),
        &arrow::datatypes::DataType::Int64,
        "saved Parquet key column must keep Int64/BIGINT type"
    );
    assert_eq!(
        schema
            .field_with_name("house_age")
            .expect("house_age")
            .data_type(),
        &arrow::datatypes::DataType::Int64,
        "saved Parquet edited column must keep Int64/BIGINT type"
    );

    let run_out = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        run_out.succeeded,
        "arc run failed on kept-step patch Protocol:\nstdout: {}\nstderr: {}",
        run_out.stdout, run_out.stderr
    );
}

#[test]
fn patch_rows_verifies_full_table_key_uniqueness_past_64_rows() {
    // 70-row table: `id` is unique through row 69 (past the 64-row sample!)
    // and repeats `1` on row 70; `seq` is unique across all 70 rows.
    let mut csv = String::from("id,seq,val\n");
    for i in 1..=69 {
        csv.push_str(&format!("{i},{i},{}\n", i * 10));
    }
    csv.push_str("1,70,700\n");

    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join(WITH_NULLS), &csv).expect("write 70-row fixture");
    });
    start_with_key(&mut win, "val");

    // Full-table uniqueness check skips duplicate `id` and proposes `seq`.
    let draft = win.making().expect("patch-rows draft");
    assert_eq!(draft.value("keys"), Some("seq"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch key to non-unique `id`: full-table guard refuses preview, blocks
    // staging a base-row delete, and refuses Keep.
    {
        let cols = win.grid_columns();
        let making = win.app.chart_doc_mut().making_mut().expect("making");
        let patch = making.patch.as_mut().expect("patch");
        patch.toggle_key("seq", &cols);
        patch.toggle_key("id", &cols);
        patch.sync_draft(&mut making.draft, &cols);
    }
    win.settle_reads();
    win.settle();
    assert!(win.grid_faded(), "non-unique key must fade preview");
    assert!(
        win.said().is_some_and(|s| s.contains("not unique")),
        "expected non-unique key refusal: {:?}",
        win.said()
    );
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.key_uniqueness_error.is_some()),
        "form must hold key uniqueness warning"
    );

    // Clicking Delete row while key is non-unique must be refused (stages 0 edits).
    win.click_text("Delete row");
    win.settle();
    assert_eq!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .map(|p| p.edits.len()),
        Some(0),
        "non-unique key must block staging Delete row"
    );
    win.click_text("Keep edits");
    assert!(win.kept().is_empty(), "non-unique key must block Keep");

    // Switching Grid -> ExistingTable -> Grid must NOT cache `id` as verified:
    // the full-table guard must still refuse `id` when returning to Grid mode.
    {
        let cols = win.grid_columns();
        let making = win.app.chart_doc_mut().making_mut().expect("making");
        let patch = making.patch.as_mut().expect("patch");
        patch.mode = brightfield_shell::operation_ui::patch_rows::PatchMode::ExistingTable;
        patch.revision += 1;
        patch.sync_draft(&mut making.draft, &cols);
    }
    win.settle();
    {
        let cols = win.grid_columns();
        let making = win.app.chart_doc_mut().making_mut().expect("making");
        let patch = making.patch.as_mut().expect("patch");
        patch.mode = brightfield_shell::operation_ui::patch_rows::PatchMode::Grid;
        patch.revision += 1;
        patch.sync_draft(&mut making.draft, &cols);
    }
    win.settle_reads();
    win.settle();
    assert!(
        win.grid_faded(),
        "returning to Grid mode with duplicate key must still fade preview"
    );
    assert!(
        win.said().is_some_and(|s| s.contains("not unique")),
        "returning to Grid mode must still refuse duplicate key: {:?}",
        win.said()
    );

    // Adding `seq` makes a unique composite key (`id, seq`): warning clears,
    // Delete row removes exactly 1 row (70 -> 69), and Keep + Save + arc run succeed.
    {
        let cols = win.grid_columns();
        let making = win.app.chart_doc_mut().making_mut().expect("making");
        let patch = making.patch.as_mut().expect("patch");
        patch.toggle_key("seq", &cols);
        patch.sync_draft(&mut making.draft, &cols);
    }
    win.settle_reads();
    win.settle();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(win
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| p.key_uniqueness_error.is_none()));

    win.click_text("Delete row");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        preview_rows(&win),
        69,
        "deleting row 0 with composite key must remove exactly one row"
    );

    win.click_text("Keep edits");
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    win.save().expect("save composite-key patch");
    let run_out = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        run_out.succeeded,
        "arc run failed on composite-key patch Protocol:\nstdout: {}\nstderr: {}",
        run_out.stdout, run_out.stderr
    );
}

#[test]
fn patch_rows_cmd_enter_commits_and_keeps_and_esc_confirms_discard() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");

    // 1. Stage an edit and verify plain Esc asks for confirmation before discarding.
    win.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win.run(Vec::new());
    replace_focused_text(&mut win, "88");
    win.click_text("Apply");
    win.settle_reads();
    assert_eq!(win.grid_cell(0, "house_age").as_deref(), Some("88"));

    // First Esc with nothing focused keeps the session open and asks to confirm.
    win.key(egui::Key::Escape);
    assert!(
        win.making().is_some(),
        "first Esc with staged edits must ask for confirmation"
    );
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.confirm_discard),
        "confirm_discard must be armed after first Esc"
    );

    // Second Esc discards the session cleanly.
    win.key(egui::Key::Escape);
    assert!(win.making().is_none(), "second Esc discards staged edits");
    assert!(win.kept().is_empty());

    // 2. Reopen, type a new cell value in Selected Cell, and press Cmd+Enter once:
    // it commits the edit and automatically keeps once the preview read answers.
    start_with_key(&mut win, "house_age");
    win.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win.run(Vec::new());
    replace_focused_text(&mut win, "91");
    win.key_with(egui::Key::Enter, egui::Modifiers::COMMAND);
    for _ in 0..600 {
        if !win.kept().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    let kept = win.kept();
    assert_eq!(
        kept.len(),
        1,
        "single Cmd+Enter should commit the pending cell edit and keep: {:?}",
        win.said()
    );
    let kept_patch = kept[0].patch.as_ref().expect("kept PatchStep");
    assert_eq!(kept_patch.edits.len(), 1);
    assert!(
        kept_patch.setup_sql.contains("CAST('91' AS BIGINT)"),
        "committed value 91 must be in kept patch: {}",
        kept_patch.setup_sql
    );

    // 3. Clicking "Keep edits" with an uncommitted inline edit commits it and keeps too.
    let mut win2 = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win2, "house_age");
    double_click_cell_text(&mut win2, "28");
    replace_focused_text(&mut win2, "73");
    win2.click_text("Keep edits");
    for _ in 0..600 {
        if !win2.kept().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win2.run(Vec::new());
    }
    let kept2 = win2.kept();
    assert_eq!(
        kept2.len(),
        1,
        "Keep edits button must commit pending inline edit and keep: {:?}",
        win2.said()
    );
    let kept_patch2 = kept2[0].patch.as_ref().expect("kept PatchStep 2");
    assert!(
        kept_patch2.setup_sql.contains("CAST('73' AS BIGINT)"),
        "uncommitted inline value 73 must be in kept patch: {}",
        kept_patch2.setup_sql
    );

    // 4. Focusing Selected Cell while an inline editor is open closes the inline
    // editor and routes Enter to Selected Cell so Selected Cell's value wins.
    let mut win3 = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win3, "house_age");
    double_click_cell_text(&mut win3, "28");
    replace_focused_text(&mut win3, "105");
    win3.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win3.settle();
    assert!(
        win3.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_none()),
        "moving focus to Selected Cell must close the inline editor"
    );
    replace_focused_text(&mut win3, "50");
    win3.key(egui::Key::Enter);
    win3.settle_reads();
    assert_eq!(
        win3.grid_cell(0, "house_age").as_deref(),
        Some("50"),
        "Enter in Selected Cell must commit 50, not the closed inline editor's text"
    );

    // 5. Set null on a VARCHAR column followed immediately by Keep edits (before
    // the preview refreshes) must keep CAST(NULL AS VARCHAR), not empty string `''`.
    let mut win4 = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win4, "city");
    assert_eq!(win4.grid_cell(0, "city").as_deref(), Some("Alameda"));
    win4.app.chart_doc().hold_preview_reads(true);
    win4.click_text("Set null");
    win4.click_text("Keep edits");
    win4.app.chart_doc().hold_preview_reads(false);
    for _ in 0..600 {
        if !win4.kept().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win4.run(Vec::new());
    }
    let kept4 = win4.kept();
    assert_eq!(kept4.len(), 1, "{:?}", win4.said());
    let kept_patch4 = kept4[0].patch.as_ref().expect("kept PatchStep 4");
    assert!(
        kept_patch4
            .setup_sql
            .contains("CAST(NULL AS VARCHAR) AS \"city\""),
        "Set null + immediate Keep must keep NULL, not empty string: {}",
        kept_patch4.setup_sql
    );
    assert!(
        !kept_patch4.setup_sql.contains("CAST('' AS VARCHAR)"),
        "Set null + immediate Keep must not overwrite NULL with '': {}",
        kept_patch4.setup_sql
    );
}

#[test]
fn patch_rows_identifies_inserted_rows_by_position_for_formatted_types_and_duplicates() {
    // Fixture with TIMESTAMP and BOOLEAN columns whose DuckDB formatted text
    // differs from user-typed input (`2024-01-01` -> `2024-01-01 00:00:00`,
    // `TRUE` -> `true`).
    let csv = "\
id,created_at,active
1,2023-05-01 00:00:00,true
2,2023-06-01 00:00:00,false
";
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join(WITH_NULLS), csv).expect("write typed fixture");
    });
    start_with_key(&mut win, "active");
    assert_eq!(preview_rows(&win), 2);

    // 1. Insert a row typing `2024-01-01` into TIMESTAMP and `TRUE` into BOOLEAN.
    win.click_text("+ Insert row");
    win.settle();
    for (col, val) in [
        ("id", "3"),
        ("created_at", "2024-01-01"),
        ("active", "TRUE"),
    ] {
        win.ctx.memory_mut(|m| {
            m.request_focus(brightfield_shell::operation_ui::patch_rows::insert_field_id(col));
        });
        win.run(Vec::new());
        win.type_text(val);
    }
    win.click_text("Add row");
    win.settle_reads();
    win.settle();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(preview_rows(&win), 3);

    // Cursor on the inserted row (row 2): editing its key column `id` succeeds
    // and mutates the Insert rather than refusing "is a key column".
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 2, col: 0 });
    win.settle();
    win.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
    });
    win.run(Vec::new());
    replace_focused_text(&mut win, "30");
    win.click_text("Apply");
    win.settle_reads();
    win.settle();
    assert_eq!(win.grid_cell(2, "id").as_deref(), Some("30"));
    assert_eq!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .map(|p| p.edits.len()),
        Some(1)
    );

    // Clicking Delete row on that inserted row removes the Insert cleanly
    // (0 staged edits, 2 preview rows) even though DuckDB reformatted TIMESTAMP/BOOLEAN.
    win.click_text("Delete row");
    win.settle_reads();
    win.settle();
    assert_eq!(preview_rows(&win), 2);
    assert_eq!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .map(|p| p.edits.len()),
        Some(0),
        "deleting inserted TIMESTAMP/BOOLEAN row must remove the staged Insert"
    );

    // 2. Insert a row with values identical to base row 0, then delete base row 0:
    // row-position identity must stage a base-row Delete on row 0 instead of
    // removing the staged Insert at row 2.
    win.click_text("+ Insert row");
    win.settle();
    for (col, val) in [
        ("id", "1"),
        ("created_at", "2023-05-01 00:00:00"),
        ("active", "true"),
    ] {
        win.ctx.memory_mut(|m| {
            m.request_focus(brightfield_shell::operation_ui::patch_rows::insert_field_id(col));
        });
        win.run(Vec::new());
        win.type_text(val);
    }
    win.click_text("Add row");
    win.settle_reads();
    win.settle();
    assert_eq!(preview_rows(&win), 3);

    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 2 });
    win.settle();
    win.click_text("Delete row");
    win.settle_reads();
    win.settle();
    assert_eq!(preview_rows(&win), 2);
    let counts = win
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .map(|p| p.edit_counts());
    assert_eq!(
        counts,
        Some((0, 1, 1)),
        "deleting base row 0 must stage 1 Delete while keeping the 1 Insert"
    );
}

#[test]
fn patch_rows_partly_visible_cell_keeps_inline_editor_open() {
    let mut csv = String::from("id,val\n");
    for i in 1..=40 {
        csv.push_str(&format!("{i},val_{i:02}\n"));
    }
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join(WITH_NULLS), &csv).expect("write 40-row fixture");
    })
    .with_height(420.0);
    start_with_key(&mut win, "val");

    let row0_before = win
        .app
        .chart_doc()
        .controls
        .iter()
        .find(|c| c.name == "val_01")
        .expect("val_01 cell drawn")
        .rect;

    // Scroll the grid down by half a row so `val_01` is partly behind the sticky
    // header (clipped at its top edge, visible at its bottom edge).
    let hover = egui::pos2(row0_before.center().x, row0_before.max.y + 40.0);
    win.run(vec![
        egui::Event::PointerMoved(hover),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -12.0),
            modifiers: egui::Modifiers::default(),
            phase: egui::TouchPhase::Move,
        },
    ]);
    win.settle();

    let row0_after = win
        .app
        .chart_doc()
        .controls
        .iter()
        .find(|c| c.name == "val_01")
        .expect("val_01 still drawn while partly visible")
        .rect;
    assert!(
        row0_after.height() < row0_before.height() - 2.0,
        "expected grid to scroll so val_01 is partly clipped: before={row0_before:?}, after={row0_after:?}"
    );

    // Double-click the visible portion of `val_01` and verify the inline
    // editor stays open across frames and commits an edit.
    double_click_cell_text(&mut win, "val_01");

    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_some()),
        "double-clicking a partly visible cell must keep the inline editor open"
    );

    replace_focused_text(&mut win, "val_edited");
    win.key(egui::Key::Enter);
    win.settle_reads();
    win.settle();
    assert_eq!(win.grid_cell(0, "val").as_deref(), Some("val_edited"));

    // Reopen inline edit on `val_edited`, verify a click in the sticky header
    // strip directly above the clipped cell is not swallowed by a Foreground
    // Area (the header sits at `y < row0_after.min.y` where the unclipped cell
    // rect extends), and verify scrolling wholly past row 0 closes the editor.
    double_click_cell_text(&mut win, "val_edited");
    assert!(win
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| p.inline_edit.is_some()));

    let hidden_header_spot = egui::pos2(row0_after.center().x, row0_after.min.y - 4.0);
    assert_ne!(
        win.ctx
            .layer_id_at(hidden_header_spot)
            .map(|layer| layer.order),
        Some(egui::Order::Foreground),
        "inline editor must not register a Foreground hit layer over the sticky header"
    );
    win.click(hidden_header_spot);
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_none()),
        "clicking the sticky header above the clipped cell must unfocus and close the inline editor"
    );

    double_click_cell_text(&mut win, "val_edited");
    assert!(win
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| p.inline_edit.is_some()));

    win.run(vec![
        egui::Event::PointerMoved(hover),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -600.0),
            modifiers: egui::Modifiers::default(),
            phase: egui::TouchPhase::Move,
        },
    ]);
    win.settle();
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_none()),
        "scrolling the edited cell wholly out of view must close the inline editor"
    );
}

#[test]
fn patch_rows_from_table_previews_keeps_and_saves() {
    let base_csv = "id,name,val\n1,Alice,10\n2,Bob,20\n";
    let patch_csv = "id,val\n1,999\n";
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join(WITH_NULLS), base_csv).expect("write base csv");
        std::fs::write(dir.join("corrections.csv"), patch_csv).expect("write patch csv");
        let opened = brightfield_shell::data_file::open(&dir.join(WITH_NULLS).to_string_lossy())
            .expect("open base csv");
        opened.protocol.save_to(dir).expect("save Protocol");
        let req = brightfield_shell::operation::StepRequest {
            long_name: "read-file".to_string(),
            on: None,
            reads: Vec::new(),
            args: vec![("path".to_string(), "corrections.csv".to_string())],
        };
        brightfield_shell::operation::record_step(&runner(), dir, "corrections", &req)
            .expect("record corrections read-file step");
    });

    // Reopening a data-file Protocol with a recorded step puts the last step
    // (`corrections`) in front; switch back to `with_nulls` to patch it.
    win.show_grid_of("with_nulls");
    win.settle();

    start_with_key(&mut win, "val");
    win.click_text("from table");
    win.settle_reads();
    win.settle();

    // Tick `val` under `COLUMNS TO UPDATE` so the existing patch table updates `val`.
    let cols_header = win
        .text_rects
        .iter()
        .find(|(text, _)| text == "COLUMNS TO UPDATE")
        .expect("COLUMNS TO UPDATE heading drawn")
        .1;
    let val_in_update = win
        .text_rects
        .iter()
        .find(|(text, rect)| {
            text == "val" && rect.min.y > cols_header.max.y && rect.min.x >= cols_header.min.x - 4.0
        })
        .expect("val checkbox under COLUMNS TO UPDATE")
        .1
        .center();
    win.click(val_in_update);
    win.settle_reads();
    win.settle();
    let draft_now = win.making().expect("from-table draft");
    assert_eq!(
        draft_now.value("columns"),
        Some("val"),
        "draft={draft_now:?}, said={:?}",
        win.said()
    );

    assert!(
        !win.grid_faded(),
        "from-table preview must succeed without fading: {:?}",
        win.said()
    );
    assert_eq!(
        win.grid_cell(0, "val").as_deref(),
        Some("999"),
        "row 0 val must reflect the existing `corrections` patch table"
    );
    assert_eq!(
        win.grid_cell(1, "val").as_deref(),
        Some("20"),
        "unmatched row 1 val must keep its base value"
    );

    win.click_text("Keep patch");
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    assert!(
        win.kept()[0].patch.is_none(),
        "ExistingTable patch step must not carry an unsaved PatchStep"
    );

    win.save().expect("save from-table patch");
    assert!(
        !win.dir().join("patches").exists(),
        "from-table patch must not write a patches/ Parquet file"
    );

    let run_out = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        run_out.succeeded,
        "arc run failed on from-table patch Protocol:\nstdout: {}\nstderr: {}",
        run_out.stdout, run_out.stderr
    );
}

#[test]
fn patch_rows_inline_edit_keeps_row_identity_across_refresh_and_keep_guards_pending_insert() {
    let csv = "id,val\n1,alpha\n2,beta\n3,gamma\n";
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join(WITH_NULLS), csv).expect("write 3-row fixture");
    });
    start_with_key(&mut win, "val");

    // Stage 1 Insert (`4, ins`) so the 4-row preview has rows:
    // 0: alpha, 1: beta, 2: gamma, 3: ins.
    win.click_text("+ Insert row");
    win.settle();
    for (col, val) in [("id", "4"), ("val", "ins")] {
        win.ctx.memory_mut(|m| {
            m.request_focus(brightfield_shell::operation_ui::patch_rows::insert_field_id(col));
        });
        win.run(Vec::new());
        win.type_text(val);
    }
    win.click_text("Add row");
    win.settle_reads();
    win.settle();
    assert_eq!(preview_rows(&win), 4);

    // Hold preview reads, delete row 0 (`alpha`), and double-click base row 2
    // (`gamma`) while the grid is still showing the stale 4-row preview.
    win.app.chart_doc().hold_preview_reads(true);
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 1 });
    win.settle();
    win.click_text("Delete row");
    win.settle();

    double_click_cell_text(&mut win, "gamma");
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .and_then(|p| p.inline_edit.as_ref())
            .is_some_and(|inline| inline.target_insert_id.is_none()),
        "inline editor opened on base row 2 must capture base-row identity"
    );

    // Type the new value while the stale grid still shows `gamma` at row 2,
    // then release preview reads: the preview shrinks to 3 rows (`0: beta`,
    // `1: gamma`, `2: ins`), so row index 2 now holds the staged Insert.
    // Because the row drawn at position 2 changed underneath the editor, it
    // commits to its pinned base-row identity (`id=3`) and closes rather than
    // staying drawn over `ins`, leaving the staged Insert (`4, ins`) untouched.
    replace_focused_text(&mut win, "gamma_edited");
    win.app.chart_doc().hold_preview_reads(false);
    win.settle_reads();
    win.settle();
    assert!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_none()),
        "inline editor must close when a preview refresh shifts another row into its position"
    );

    let edits = win
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .map(|p| p.edits.clone())
        .expect("patch edits");
    let insert_val = edits
        .iter()
        .find(|e| e.action == brightfield_shell::operation_ui::patch_rows::RowEditAction::Insert)
        .and_then(|e| e.changes.get("val").and_then(|v| v.as_deref()));
    assert_eq!(
        insert_val,
        Some("ins"),
        "staged Insert must stay unchanged after base-row inline edit across refresh: {edits:?}"
    );
    let gamma_update = edits.iter().find(|e| {
        e.action == brightfield_shell::operation_ui::patch_rows::RowEditAction::Update
            && e.base_row.get("id").and_then(|v| v.as_deref()) == Some("3")
    });
    assert_eq!(
        gamma_update.and_then(|e| e.changes.get("val").and_then(|v| v.as_deref())),
        Some("gamma_edited"),
        "base row 3 must receive the inline edit: {edits:?}"
    );

    // Filling `+ Insert row` without clicking Add row must block Keep edits
    // with a calm notice and preserve the typed insert fields.
    win.click_text("+ Insert row");
    win.settle();
    for (col, val) in [("id", "5"), ("val", "pending_row")] {
        win.ctx.memory_mut(|m| {
            m.request_focus(brightfield_shell::operation_ui::patch_rows::insert_field_id(col));
        });
        win.run(Vec::new());
        win.type_text(val);
    }
    win.click_text("Keep edits");
    assert!(
        win.making().is_some(),
        "Keep edits must stay open when + Insert row has unadded values"
    );
    assert!(win.kept().is_empty());
    assert!(
        win.said()
            .is_some_and(|s| s.contains("Add or cancel the new row first")),
        "expected pending-insert notice: {:?}",
        win.said()
    );
    let pending_val = win
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .and_then(|p| p.inserting.as_ref())
        .and_then(|f| f.get("val"))
        .cloned();
    assert_eq!(
        pending_val.as_deref(),
        Some("pending_row"),
        "refused Keep must preserve typed new-row fields"
    );

    // Cancel the pending insert, arm `pending_patch_keep` while preview reads
    // are held, then swap documents: a later `patch-rows` session reaching the
    // same revision must not inherit the old armed keep.
    win.click_text("Cancel");
    win.settle();
    win.app.chart_doc().hold_preview_reads(true);
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 1 });
    win.settle();
    win.click_text("Delete row");
    win.settle();
    let armed_rev = win
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .map(|p| p.revision)
        .expect("revision");
    win.click_text("Keep edits");
    assert!(
        win.making().is_some(),
        "Keep edits waits while preview reads are held"
    );

    let other_dir = win.dir().join("other_doc");
    std::fs::create_dir_all(&other_dir).expect("create other doc dir");
    let other_csv = other_dir.join("other.csv");
    std::fs::write(&other_csv, "id,val\n10,x\n20,y\n30,z\n40,w\n50,v\n")
        .expect("write other doc csv");
    let old_hold = win.app.chart_doc().preview_hold();
    let ctx = win.ctx.clone();
    win.app.open_data_file(&ctx, &other_csv.to_string_lossy());
    old_hold.store(false, std::sync::atomic::Ordering::SeqCst);
    win.settle();
    assert!(win.making().is_none(), "document swap clears open making");

    // Start a new patch-rows session on the swapped document and advance it to
    // the exact same `armed_rev`: it must stay open until Keep is clicked.
    start_with_key(&mut win, "val");
    for step in 0..armed_rev {
        win.ctx.memory_mut(|m| {
            m.request_focus(brightfield_shell::operation_ui::patch_rows::cell_value_id());
        });
        win.run(Vec::new());
        replace_focused_text(&mut win, &format!("v{step}"));
        win.click_text("Apply");
        win.settle_reads();
        win.settle();
    }
    assert_eq!(
        win.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .map(|p| p.revision),
        Some(armed_rev)
    );
    assert!(
        win.making().is_some(),
        "new patch-rows session after document swap must not auto-keep from stale pending_patch_keep"
    );
    assert!(win.kept().is_empty());

    // 3. Same-row value refresh must keep an open inline editor alive without
    // committing half-typed text: edit column `a` of row 0 while preview reads
    // are held, double-click column `b` of the SAME row, type partial text,
    // then release reads.
    let two_col_csv = "id,a,b\n1,a1,b1\n2,a2,b2\n";
    let mut win2 = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join(WITH_NULLS), two_col_csv).expect("write two-col csv");
    });
    start_with_key(&mut win2, "a");

    win2.app.chart_doc().hold_preview_reads(true);
    double_click_cell_text(&mut win2, "a1");
    replace_focused_text(&mut win2, "a1_done");
    win2.key(egui::Key::Enter);
    win2.settle();

    // Preview read for `a1_done` is still in flight; open inline editor on `b1`
    // of the same row (id=1) and type partial text before the read lands.
    double_click_cell_text(&mut win2, "b1");
    replace_focused_text(&mut win2, "b1_part");

    win2.app.chart_doc().hold_preview_reads(false);
    win2.settle_reads();
    win2.settle();
    assert_eq!(win2.grid_cell(0, "a").as_deref(), Some("a1_done"));
    assert_eq!(
        win2.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .and_then(|p| p.inline_edit.as_ref())
            .map(|i| i.text.as_str()),
        Some("b1_part"),
        "same-row preview update must keep inline editor open with in-progress text"
    );
    assert_eq!(
        win2.grid_cell(0, "b").as_deref(),
        Some("b1"),
        "half-typed text must not be committed on a same-row refresh"
    );

    // 4. Arming Esc discard confirmation, then opening & cancelling an inline
    // edit, must disarm `confirm_discard` so a later Esc asks again instead of
    // discarding staged edits silently.
    win2.key(egui::Key::Escape);
    assert!(win2
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| p.inline_edit.is_none()));

    // First Esc with nothing focused arms discard confirmation.
    win2.key(egui::Key::Escape);
    assert!(win2
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| p.confirm_discard));

    // Double-click a cell and press Esc to cancel that inline edit: disarms
    // `confirm_discard`.
    double_click_cell_text(&mut win2, "b1");
    win2.key(egui::Key::Escape);
    assert!(win2
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| !p.confirm_discard));

    // Pressing Esc once more must warn again rather than discarding the session.
    win2.key(egui::Key::Escape);
    assert!(
        win2.making().is_some(),
        "Esc after cancelling an inline edit must re-arm discard confirmation, not discard"
    );
    assert!(win2
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| p.discard_prompt_active()));

    // 5. Replacing the discard prompt with a refusal notice (such as
    // double-clicking a key column cell) must disarm discard confirmation so
    // the next Esc warns again instead of discarding edits without warning.
    double_click_cell_text(&mut win2, "1");
    assert!(
        win2.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| !p.discard_prompt_active()
                && p.notice
                    .as_deref()
                    .is_some_and(|n| n.contains("key column"))),
        "key-column refusal must replace and disarm the discard prompt"
    );
    win2.key(egui::Key::Escape);
    assert!(
        win2.making().is_some(),
        "Esc after a refusal notice must re-arm discard confirmation, not discard"
    );
    assert!(win2
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .is_some_and(|p| p.discard_prompt_active()));

    // 6. Editing a second cell on a staged Insert while the first edit's
    // preview read is still in flight must update the staged Insert directly
    // (using drawn-page insert identity) and stage no base-row Update.
    win2.click_text("+ Insert row");
    win2.settle();
    for (col, val) in [("id", "9"), ("a", "ia1"), ("b", "ib1")] {
        win2.ctx.memory_mut(|m| {
            m.request_focus(brightfield_shell::operation_ui::patch_rows::insert_field_id(col));
        });
        win2.run(Vec::new());
        win2.type_text(val);
    }
    win2.click_text("Add row");
    win2.settle_reads();
    win2.settle();

    win2.app.chart_doc().hold_preview_reads(true);
    double_click_cell_text(&mut win2, "ia1");
    replace_focused_text(&mut win2, "ia2");
    win2.key(egui::Key::Enter);
    win2.settle();

    // First edit's read is still in flight; edit column `b` of the same
    // inserted row before the read answers.
    double_click_cell_text(&mut win2, "ib1");
    replace_focused_text(&mut win2, "ib2");
    win2.app.chart_doc().hold_preview_reads(false);
    win2.settle_reads();
    win2.settle();
    assert!(
        win2.app
            .chart_doc()
            .making()
            .and_then(|m| m.patch.as_ref())
            .is_some_and(|p| p.inline_edit.is_some()),
        "inline editor on second cell of staged Insert must stay open across first edit's refresh"
    );
    win2.key(egui::Key::Enter);
    win2.settle_reads();
    win2.settle();

    let edits2 = win2
        .app
        .chart_doc()
        .making()
        .and_then(|m| m.patch.as_ref())
        .map(|p| p.edits.clone())
        .expect("win2 edits");
    let ins_edit = edits2
        .iter()
        .find(|e| e.action == brightfield_shell::operation_ui::patch_rows::RowEditAction::Insert)
        .expect("staged Insert");
    assert_eq!(
        ins_edit.changes.get("a").and_then(|v| v.as_deref()),
        Some("ia2")
    );
    assert_eq!(
        ins_edit.changes.get("b").and_then(|v| v.as_deref()),
        Some("ib2")
    );
    assert!(
        !edits2.iter().any(|e| {
            e.action != brightfield_shell::operation_ui::patch_rows::RowEditAction::Insert
                && e.base_row.get("id").and_then(|v| v.as_deref()) == Some("9")
        }),
        "editing a staged Insert while preview read is in flight must not create a base-row edit: {edits2:?}"
    );

    // 7. Cmd+S (save_everything) while `+ Insert row` holds unadded values
    // must keep the session open and preserve the typed new row instead of
    // saving without it.
    win2.click_text("+ Insert row");
    win2.settle();
    for (col, val) in [("id", "11"), ("a", "unadded_a")] {
        win2.ctx.memory_mut(|m| {
            m.request_focus(brightfield_shell::operation_ui::patch_rows::insert_field_id(col));
        });
        win2.run(Vec::new());
        win2.type_text(val);
    }
    win2.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    win2.settle();
    assert!(
        win2.making().is_some(),
        "Cmd+S with unadded new-row fields must keep the session open"
    );
    assert!(
        win2.said()
            .is_some_and(|s| s.contains("Add or cancel the new row first")),
        "expected pending-insert notice on Cmd+S: {:?}",
        win2.said()
    );
    win2.click_text("Cancel");
    win2.settle();

    // 8. Cmd+S while an inline cell edit holds uncommitted text must commit
    // that typed value, keep the patch once the preview answers, and save the
    // Parquet patch file with the typed value included.
    double_click_cell_text(&mut win2, "b1");
    replace_focused_text(&mut win2, "b1_saved_via_cmd_s");
    win2.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    win2.settle_reads();
    win2.settle();
    assert!(
        win2.making().is_none(),
        "Cmd+S with pending inline edit must commit, keep, and save once reads settle: {:?}",
        win2.said()
    );
    assert!(
        win2.kept().is_empty(),
        "kept step must be recorded by Cmd+S"
    );
    let patch_file = win2.dir().join("patches/with_nulls_patch.parquet");
    assert!(
        patch_file.is_file(),
        "Cmd+S must write patches Parquet file"
    );

    let run_out = arc_with_args(&runner(), win2.dir(), &["run"]);
    assert!(
        run_out.succeeded,
        "arc run failed after Cmd+S with inline edit:\nstdout: {}\nstderr: {}",
        run_out.stdout, run_out.stderr
    );
    // Confirm the saved Parquet file holds `b1_saved_via_cmd_s`.
    let batches = brightfield_engine::preview_first_page(
        &patch_file,
        brightfield_engine::FileReader::Parquet,
        "patch_cmd_s_check",
        &[],
        20,
    )
    .expect("read saved patch parquet");
    let mut found_cmd_s_val = false;
    for batch in batches {
        if let Ok(idx) = batch.schema().index_of("b") {
            let col = batch.column(idx);
            let opts = arrow::util::display::FormatOptions::default();
            let fmt = arrow::util::display::ArrayFormatter::try_new(col.as_ref(), &opts)
                .expect("formatter");
            for r in 0..batch.num_rows() {
                if fmt.value(r).to_string() == "b1_saved_via_cmd_s" {
                    found_cmd_s_val = true;
                }
            }
        }
    }
    assert!(
        found_cmd_s_val,
        "saved Parquet patch file must contain the inline edit typed before Cmd+S"
    );

    // 9. When another step is kept and a `patch-rows` session cannot be kept
    // (such as unadded `+ Insert row` fields), Cmd+S must still record the
    // other kept step into the manifest while leaving `patch-rows` open with
    // its notice.
    let mut win3 = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join(WITH_NULLS), two_col_csv).expect("write two-col csv");
    });
    win3.cursor_on("b");
    for _ in 0..600 {
        win3.press("-");
        if !reading_description(&win3) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win3.run(Vec::new());
    }
    win3.settle_reads();
    win3.settle();
    assert_eq!(
        win3.kept().len(),
        1,
        "hide-column should keep a step waiting for Save: {:?}",
        win3.said()
    );
    let kept_step_name = win3.kept()[0].name.clone();

    start_with_key(&mut win3, "a");
    win3.click_text("+ Insert row");
    win3.settle();
    win3.ctx.memory_mut(|m| {
        m.request_focus(brightfield_shell::operation_ui::patch_rows::insert_field_id("id"));
    });
    win3.run(Vec::new());
    win3.type_text("99");
    win3.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    win3.settle();
    assert!(
        win3.making().is_some(),
        "unkeepable patch-rows session must stay open on Cmd+S"
    );
    assert!(
        win3.said()
            .is_some_and(|s| s.contains("Add or cancel the new row first")),
        "expected pending-insert notice: {:?}",
        win3.said()
    );
    assert!(
        win3.kept().is_empty(),
        "the earlier kept step must still be recorded by Cmd+S"
    );
    assert!(
        win3.manifest_steps().contains(&kept_step_name),
        "manifest must hold {kept_step_name}: {:?}",
        win3.manifest_steps()
    );
}

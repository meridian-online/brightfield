//! **The grid's cells copy as tab-separated text**: the cell, row or column
//! under the cursor and every row the grid shows, each by its key and by the
//! command a menu, the ribbon or the palette chooses.

use crate::support::scenes;
use brightfield_engine::RowsView;

/// The housing sample's rows on the canvas, with the cursor on the first row's
/// `house_age`.
fn grid() -> scenes::Window {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.settle();
    assert!(scenes::click_a_grid_cell(&mut win), "no cell took a click");
    win.commands.clear();
    win
}

/// The text the last copy put on the clipboard.
fn copied(win: &mut scenes::Window) -> String {
    let text = win.commands.iter().rev().find_map(|c| match c {
        egui::OutputCommand::CopyText(text) => Some(text.clone()),
        _ => None,
    });
    win.commands.clear();
    text.unwrap_or_else(|| panic!("nothing was copied: {}", win.said()))
}

const HEADER: &str = "median_income\thouse_age\tavg_rooms\tavg_bedrooms\tpopulation\t\
                      avg_occupancy\tlatitude\tlongitude\tmedian_house_value";

#[test]
fn each_copy_is_the_same_by_key_and_by_command() {
    let mut win = grid();
    let at = win.app.chart_doc().grid_drawn().unwrap().cursor.clone();
    let value = at.expect("a cursor").value.expect("a value");
    for (key, verb) in [
        ("cmd-c", "copy-cell"),
        (",", "copy-row"),
        ("|", "copy-column"),
        ("*", "copy-rows"),
    ] {
        win.press(key);
        assert_eq!(win.answered, [verb], "{key}");
        let by_key = copied(&mut win);
        win.choose(verb);
        assert_eq!(win.applied, [verb]);
        assert_eq!(copied(&mut win), by_key, "{verb} copies as {key} does");
        match verb {
            "copy-cell" => assert_eq!(by_key, value),
            // The stored values, not the grid's formatted ones.
            "copy-row" => {
                assert_eq!(by_key.split('\t').count(), 9);
                assert!(by_key.starts_with("0."), "{by_key}");
            }
            "copy-column" => assert!(by_key.starts_with("house_age\n"), "{by_key}"),
            _ => assert_eq!(by_key.lines().next(), Some(HEADER)),
        }
    }
}

#[test]
fn a_copy_of_the_rows_takes_the_ones_off_screen_and_leaves_out_the_filtered() {
    let mut win = grid();
    let rows = win.app.chart_doc().grid_drawn().unwrap().rows;
    win.press("*");
    assert_eq!(copied(&mut win).lines().count() as u64, rows + 1);

    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age > 40".to_owned()),
        order: None,
    });
    win.settle();
    let kept = win.app.chart_doc().grid_drawn().unwrap().rows;
    assert!(kept > 0 && kept < rows, "the filter kept {kept} of {rows}");
    win.press("*");
    let text = copied(&mut win);
    assert_eq!(text.lines().count() as u64, kept + 1);
    for line in text.lines().skip(1) {
        let age: f64 = line.split('\t').nth(1).unwrap().parse().unwrap();
        assert!(age > 40.0, "{line}");
    }
}

#[test]
fn a_copy_of_no_rows_is_refused_and_leaves_the_clipboard_alone() {
    let mut win = grid();
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age < 0".to_owned()),
        order: None,
    });
    win.settle();
    win.commands.clear();
    win.press("*");
    assert!(
        !win.commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(_))),
        "an empty copy replaced the clipboard"
    );
    let refused = win.app.chart_doc_mut().copy_from_grid("copy-rows");
    assert_eq!(
        refused.expect_err("there was nothing to copy"),
        "The grid shows no rows to copy."
    );
}

#[test]
fn text_highlighted_in_a_label_is_what_the_copy_key_takes() {
    let mut win = grid();
    let at = win.app.chart_doc().grid_drawn().unwrap().cursor.clone();
    let value = at.expect("a cursor").value.expect("a value");
    let pane = win.app.chart_doc().grid_drawn().unwrap().row_cells[0].1;
    let corner = pane.left_top() + egui::vec2(40.0, 60.0);
    // A label over the grid, as a refused preview's reason is.
    let mut time = 1_000.0;
    let mut frame = |win: &mut scenes::Window, events: Vec<egui::Event>| {
        // Slow enough that no press is another's second click, and quick
        // enough that a press and its release are a click.
        time += 0.5;
        let raw = egui::RawInput {
            screen_rect: Some(win.ctx.content_rect()),
            time: Some(time),
            events,
            ..Default::default()
        };
        let app = &mut win.app;
        let mut drawn = egui::Rect::NOTHING;
        let out = win.ctx.run_ui(raw, |ui| {
            app.draw(ui);
            egui::Area::new(egui::Id::new("a-label-over-the-grid"))
                .order(egui::Order::Foreground)
                .fixed_pos(corner)
                .show(ui.ctx(), |ui| {
                    drawn = ui.add(egui::Label::new("why").selectable(true)).rect;
                });
        });
        let text = out
            .platform_output
            .commands
            .into_iter()
            .find_map(|c| match c {
                egui::OutputCommand::CopyText(text) => Some(text),
                _ => None,
            });
        (drawn, text)
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut win, Vec::new());
    let (label, _) = frame(&mut win, Vec::new());
    let (from, to) = (label.left_center(), label.right_center());
    frame(&mut win, vec![egui::Event::PointerMoved(from)]);
    frame(&mut win, vec![button(from, true)]);
    frame(&mut win, vec![egui::Event::PointerMoved(to)]);
    frame(&mut win, vec![button(to, false)]);
    let (_, text) = frame(&mut win, vec![egui::Event::Copy]);
    assert_eq!(text.as_deref(), Some("why"));
    // A click highlights nothing, so the grid has the key again.
    frame(&mut win, vec![egui::Event::PointerMoved(from)]);
    frame(&mut win, vec![button(from, true)]);
    frame(&mut win, vec![button(from, false)]);
    let (_, text) = frame(&mut win, vec![egui::Event::Copy]);
    assert_eq!(text, Some(value));
}

/// The grid cannot print an object, and draws a `?` for it.
#[test]
fn an_object_is_copied_as_its_text_and_not_as_the_grids_placeholder() {
    let dir = scenes::scratch().join("copy-objects");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("people.parquet");
    let write = format!(
        "COPY (SELECT * FROM (VALUES (1, {{'town': 'Hay', 'km': 4}}), \
         (2, {{'town': 'Orange', 'km': 9}})) AS t(n, place)) TO '{}' (FORMAT PARQUET)",
        file.display()
    );
    let db = duckdb::Connection::open_in_memory().expect("a database");
    db.execute_batch(&write).expect("the file writes");
    let boot = brightfield_shell::window::Boot::data_file(&file.to_string_lossy());
    let mut win = scenes::Window::open(boot.expect("the file opens"));
    win.press("cmd-alt-g");
    win.settle();
    assert!(
        win.drawn.iter().any(|(_, text)| text == "?"),
        "the grid prints the object, so this tests nothing"
    );
    let copied = win.app.chart_doc_mut().copy_from_grid("copy-rows");
    let text = copied.expect("the rows copy").text;
    assert!(text.contains("Hay") && text.contains("Orange"), "{text}");
    assert!(!text.contains('?'), "{text}");
}

/// Non-UTF-8 bytes in a BLOB column are dropped to `NULL` by Arrow's text cast,
/// so copying reads them again as DuckDB's text while keeping NULL blobs empty.
#[test]
fn a_binary_column_copies_as_duckdb_text_and_null_blob_stays_empty() {
    let dir = scenes::scratch().join("copy-binary");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("hashes.parquet");
    let write = format!(
        "COPY (SELECT * FROM (VALUES (1, '\\xFF\\xFE'::BLOB), (2, NULL::BLOB)) AS t(n, raw)) \
         TO '{}' (FORMAT PARQUET)",
        file.display()
    );
    let db = duckdb::Connection::open_in_memory().expect("a database");
    db.execute_batch(&write).expect("the file writes");
    let boot = brightfield_shell::window::Boot::data_file(&file.to_string_lossy());
    let mut win = scenes::Window::open(boot.expect("the file opens"));
    win.press("cmd-alt-g");
    win.settle();
    // Both rows draw as NULL on the grid because Arrow's Utf8 cast drops non-UTF-8 bytes.
    assert!(
        win.drawn.iter().filter(|(_, text)| text == "NULL").count() >= 2,
        "expected both binary cells to render as NULL before re-reading"
    );

    let copied = win
        .app
        .chart_doc_mut()
        .copy_from_grid("copy-rows")
        .expect("the rows copy");
    assert_eq!(copied.text, "n\traw\n1\t\\xFF\\xFE\n2\t");

    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 1 });
    let cell = win
        .app
        .chart_doc_mut()
        .copy_from_grid("copy-cell")
        .expect("the binary cell copies");
    assert_eq!(cell.text, "\\xFF\\xFE");

    let column = win
        .app
        .chart_doc_mut()
        .copy_from_grid("copy-column")
        .expect("the binary column copies");
    assert_eq!(column.text, "raw\n\\xFF\\xFE\n");

    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 1, col: 1 });
    let missing = win
        .app
        .chart_doc_mut()
        .copy_from_grid("copy-cell")
        .expect("the NULL binary cell copies");
    assert_eq!(missing.text, "");
}

/// Over a preview, copying a binary column is refused rather than returning
/// empty text, while a sibling non-binary cell still copies.
#[test]
fn a_binary_column_cannot_be_copied_from_a_preview() {
    let mut win = scenes::data_file();
    win.key(egui::Key::Space);
    win.type_text("select 1 as n, '\\xFF\\xFE'::BLOB as raw union all select 2, null::BLOB");
    assert!(win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60)));
    win.settle();
    let refused = win.app.chart_doc_mut().copy_from_grid("copy-rows");
    assert_eq!(
        refused.expect_err("a preview cannot copy binary bytes"),
        "The column raw holds binary values, which cannot be copied from a preview."
    );
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 0 });
    let sibling = win
        .app
        .chart_doc_mut()
        .copy_from_grid("copy-cell")
        .expect("the non-binary sibling cell copies from a preview");
    assert_eq!(sibling.text, "1");
}

#[test]
fn a_copy_key_with_no_cell_says_what_it_needs() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.settle();
    win.commands.clear();
    win.choose("copy-cell");
    assert!(
        !win.commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(_))),
        "a cell was copied with no cell under the cursor"
    );
}

/// A preview's page may hold the first of many rows, so the toast does not call
/// them the table's.
#[test]
fn rows_copied_from_a_preview_are_said_to_be_the_ones_previewed() {
    let mut win = scenes::data_file();
    let table = win.table.clone().expect("the scene's table");
    win.key(egui::Key::Space);
    win.type_text(&format!("select house_age from {table} limit 3"));
    assert!(win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60)));
    win.settle();
    let copied = win
        .app
        .chart_doc_mut()
        .copy_from_grid("copy-rows")
        .expect("the previewed rows");
    assert_eq!(copied.said, "Copied the 3 rows previewed");
    assert_eq!(copied.text.lines().count(), 4, "{}", copied.text);
}

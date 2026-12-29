//! **Rows are marked selected, flagged or starred**, by key and by command:
//! the row under the cursor, or every row the grid shows. The marks are counted,
//! can be shown alone, are kept in the Protocol's folder, and are on the same
//! rows after a run and after the Protocol is opened again.

use std::path::PathBuf;

use crate::support::scenes;
use brightfield_engine::RowsView;
use brightfield_shell::row_marks::{Mark, Showing, MARKS_FILE};
use brightfield_shell::window::Boot;

fn on_the_grid(mut win: scenes::Window) -> scenes::Window {
    win.press("cmd-alt-g");
    win.settle();
    assert!(scenes::click_a_grid_cell(&mut win), "no cell took a click");
    win
}

fn grid() -> scenes::Window {
    on_the_grid(scenes::data_file())
}

fn folder(win: &scenes::Window) -> PathBuf {
    win.app.held_protocol_dir().expect("a Protocol's folder")
}

/// The least value of `column` over the rows the header band describes, once it
/// has read the rows the grid shows.
fn band_least(win: &mut scenes::Window, column: &str) -> String {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if let Some(profiles) = win.app.chart_doc().grid_rows_profiles() {
            let of = profiles
                .iter()
                .find(|p| p.name == column)
                .expect("the column");
            return of.min.clone().expect("the band describes no rows");
        }
        assert!(
            std::time::Instant::now() < until,
            "the band never read the rows"
        );
        win.settle();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The rows drawn with a mark, by index.
fn drawn(win: &scenes::Window) -> Vec<u64> {
    let doc = win.app.chart_doc();
    let table = doc.grid_drawn().expect("the grid drew");
    table.row_marks.keys().copied().collect()
}

fn count(win: &scenes::Window, mark: Mark) -> u64 {
    win.app.chart_doc().row_marks().counts().of(Some(mark))
}

fn rows(win: &scenes::Window) -> u64 {
    win.app
        .chart_doc()
        .grid_drawn()
        .expect("the grid drew")
        .rows
}

/// Run frames until the table's own count of its marked rows has landed.
fn counted(win: &mut scenes::Window) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !win.app.chart_doc().row_marks().counted() {
        assert!(std::time::Instant::now() < until, "the count never landed");
        win.settle();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn each_mark_goes_on_and_off_the_cursors_row_by_key_and_by_command() {
    let mut win = grid();
    for (key, verb, mark) in [
        ("1", "mark-row-selected", Mark::Selected),
        ("2", "mark-row-flagged", Mark::Flagged),
        ("3", "mark-row-starred", Mark::Starred),
    ] {
        win.press(key);
        assert_eq!(win.answered, [verb]);
        win.settle();
        assert_eq!(count(&win, mark), 1, "{key} put no mark on");
        assert_eq!(drawn(&win), [0], "{key} drew no mark on the first row");
        win.choose(verb);
        assert_eq!(count(&win, mark), 0, "{verb} did not take the mark off");
        win.settle();
        assert!(drawn(&win).is_empty());
    }
    assert!(
        !folder(&win).join(MARKS_FILE).exists(),
        "a file with no mark in it was left"
    );
}

/// A layout may type `&` with the key another types `1` with, and `1` with
/// Shift held.
#[test]
fn a_digit_marks_by_what_is_typed_and_not_by_its_key() {
    let mut win = grid();
    let shift = egui::Modifiers::SHIFT;
    let stroke = |win: &mut scenes::Window, modifiers, text: &str| {
        let key = scenes::chord(modifiers, egui::Key::Num1);
        win.frame(modifiers, vec![key, egui::Event::Text(text.to_owned())]);
        win.settle();
    };
    stroke(&mut win, shift, "!");
    assert!(drawn(&win).is_empty(), "a symbol marked the row");
    stroke(&mut win, shift, "1");
    assert_eq!(drawn(&win).len(), 1, "the digit typed did not mark the row");
    stroke(&mut win, egui::Modifiers::NONE, "&");
    assert_eq!(drawn(&win).len(), 1, "a symbol took the row's mark off");
}

#[test]
fn every_row_a_filter_shows_is_marked_then_shown_alone() {
    let mut win = grid();
    let all = rows(&win);
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age > 40".to_owned()),
        order: None,
    });
    win.settle();
    let kept = rows(&win);
    assert!(kept > 1 && kept < all);

    win.press("4");
    assert_eq!(win.app.open_overlay(), Some("marks"));
    win.key(egui::Key::ArrowDown);
    win.key(egui::Key::Enter);
    win.settle();
    counted(&mut win);
    assert_eq!(count(&win, Mark::Flagged), kept);

    // With the filter gone every row is back, and the marks show the ones kept.
    win.app.chart_doc_mut().apply_grid_view(RowsView::default());
    win.settle();
    assert_eq!(rows(&win), all);
    let foot = win.app.chart_doc().foot_drawn().expect("the foot").clone();
    let at = foot.marks_rect.center();
    assert!(foot.marks_text.ends_with("marked"), "{}", foot.marks_text);
    win.click(at);
    assert_eq!(
        win.app.open_overlay(),
        Some("marks"),
        "a click on the count"
    );
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(
        win.app.chart_doc().row_marks().showing(),
        Some(Showing::Any)
    );
    assert_eq!(rows(&win), kept);
    // The header band describes the marked rows, not the whole table.
    let low = band_least(&mut win, "house_age");
    let low: f64 = low.parse().expect("a number");
    assert!(
        low > 40.0,
        "the least house_age of the marked rows is {low}"
    );
    assert!(
        !win.app.has_unsaved_work(),
        "showing marks is no edit to save"
    );

    // And back to every row, by the key.
    assert!(scenes::click_a_grid_cell(&mut win));
    win.press("5");
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(rows(&win), all);
}

#[test]
fn no_marks_clears_the_rows_shown_and_leaves_the_ones_a_filter_hides() {
    let mut win = grid();
    win.press("2");
    win.press("j");
    win.press("2");
    win.settle();
    counted(&mut win);
    assert_eq!(count(&win, Mark::Flagged), 2);
    let first = {
        win.press("k");
        under_the_cursor(&win)
    };
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some(format!("house_age = {first}")),
        order: None,
    });
    win.settle();
    let cleared = win.app.chart_doc_mut().mark_rows_shown(None);
    assert_eq!(cleared.expect("a marked row"), "Took the marks off 1 row");
    let again = win.app.chart_doc_mut().mark_rows_shown(None);
    assert_eq!(
        again.expect_err("nothing is left to clear"),
        "The rows shown carry no marks."
    );
    counted(&mut win);
    assert_eq!(count(&win, Mark::Flagged), 1);
}

/// The value in the cell the cursor is on, as the grid holds it.
fn under_the_cursor(win: &scenes::Window) -> String {
    let drawn = win.app.chart_doc().grid_drawn().expect("the grid");
    let cursor = drawn.cursor.as_ref().expect("a cursor");
    cursor.value.clone().expect("a value")
}

#[test]
fn a_filter_asked_for_over_marked_rows_reads_the_cell_under_the_cursor() {
    let mut win = grid();
    let first = under_the_cursor(&win);
    win.press("j");
    win.press("2");
    win.settle();
    let marked = under_the_cursor(&win);
    assert_ne!(
        marked, first,
        "the two rows hold one value, so prove nothing"
    );
    win.press("5");
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(rows(&win), 1);
    assert!(scenes::click_a_grid_cell(&mut win));
    assert_eq!(under_the_cursor(&win), marked);
    win.press("w");
    let (_, text) = win.app.chart_doc().foot_asking().expect("the where field");
    assert!(text.ends_with(&format!("= {marked}")), "{text}");
}

#[test]
fn a_mark_follows_its_row_through_a_sort() {
    let mut win = grid();
    win.press("2");
    win.settle();
    let first = win.app.chart_doc().grid_drawn().unwrap().rows;
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: None,
        order: Some("median_income desc".to_owned()),
    });
    win.settle();
    assert_eq!(rows(&win), first);
    assert!(
        !drawn(&win).contains(&0),
        "the mark stayed at the first row, where another now is"
    );
    assert_eq!(count(&win, Mark::Flagged), 1);
}

#[test]
fn marks_are_on_the_same_rows_after_a_run_and_after_a_reopen() {
    let mut win = grid();
    win.press("2");
    win.press("3");
    win.settle();
    let dir = folder(&win);
    let saved = std::fs::read_to_string(dir.join(MARKS_FILE)).expect("the marks are saved");
    assert_eq!(saved.lines().count(), 3, "{saved}");

    win.choose("run-protocol");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while win.app.run_in_progress() {
        assert!(std::time::Instant::now() < until, "the run never ended");
        win.settle();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    win.settle();
    if win.app.chart_doc().grid_drawn().is_none() {
        win.press("cmd-alt-g");
        win.settle();
    }
    counted(&mut win);
    assert_eq!(count(&win, Mark::Flagged), 1, "after a run: {}", win.said());
    assert_eq!(drawn(&win), [0], "after a run");

    let mut again = scenes::Window::open(Boot::empty());
    again.open_path(&dir);
    let mut again = on_the_grid(again);
    counted(&mut again);
    assert_eq!(count(&again, Mark::Flagged), 1);
    assert_eq!(count(&again, Mark::Starred), 1);
    assert_eq!(drawn(&again), [0], "after a reopen");
    assert_eq!(
        std::fs::read_to_string(dir.join(MARKS_FILE)).unwrap(),
        saved
    );
}

#[test]
fn a_file_that_does_not_read_as_marks_is_never_taken_for_no_marks() {
    let mut win = grid();
    let file = folder(&win).join(MARKS_FILE);
    std::fs::write(&file, "these are not marks\n").unwrap();
    win.settle();
    let said = win.app.chart_doc_mut().mark_rows_shown(None);
    let said = said.expect_err("the file does not read");
    assert!(said.contains("Move the file away"), "{said}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "these are not marks\n"
    );
}

/// The dashboard over a file with times adds a column of each time's hour or
/// day to the rows it draws. The column is no part of what a row holds.
#[test]
fn a_mark_is_kept_against_the_files_own_columns_and_not_a_charts() {
    let dir = scenes::scratch().join("marks-times");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("visits.csv");
    let mut text = "seen,visits\n".to_owned();
    for row in 0..240 {
        let (day, hour) = (1 + row / 24, row % 24);
        text.push_str(&format!("2026-01-{day:02} {hour:02}:15:00,{}\n", 500 + row));
    }
    std::fs::write(&file, text).unwrap();
    let boot = Boot::data_file(&file.to_string_lossy()).expect("the file opens");
    let mut win = on_the_grid(scenes::Window::open(boot));
    let live = win.app.chart_doc().live_dashboard().expect("a session");
    let source = format!("{:?}", live.spec().data);
    assert!(source.contains("strftime"), "no column was added: {source}");

    win.press("j");
    win.press("2");
    counted(&mut win);
    assert_eq!(count(&win, Mark::Flagged), 1);
    win.press("5");
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(rows(&win), 1);
    band_least(&mut win, "visits");
}

/// The open casts `revenue`'s text to a number, and a chart over the same file
/// reads the text. The row is one row to both.
#[test]
fn a_mark_stays_on_its_row_beside_a_chart_that_reads_a_cast_column_as_text() {
    use brightfield_shell::{column_record, data_file};
    let dir = scenes::scratch().join("marks-cast");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("typed_formats.csv");
    std::fs::write(&file, include_str!("data/typed_formats.csv")).unwrap();
    let mut record = column_record::SourceRecord::default();
    record.fields.insert(
        "revenue".to_owned(),
        column_record::FieldRecord {
            label: Some("finance.currency.amount".to_owned()),
            nominated: true,
            ..column_record::FieldRecord::default()
        },
    );
    let package = column_record::flat_record_path(&file).expect("a record path");
    column_record::write_record(&package, data_file::SOURCE, &record).expect("the record writes");
    let options = data_file::OpenOptions {
        type_source: None,
        ..data_file::OpenOptions::default()
    };
    let boot = Boot::data_file_with(&file.to_string_lossy(), &options).expect("the file opens");
    let mut win = on_the_grid(scenes::Window::open(boot));
    let live = win.app.chart_doc().live_dashboard().expect("a session");
    let source = format!("{:?}", live.spec().data);
    assert!(source.contains("__raw__revenue"), "no cast: {source}");
    win.press("2");
    win.settle();
    assert_eq!(drawn(&win).len(), 1);

    let table = win.app.protocol_model().table().cloned().expect("a table");
    let ctx = win.ctx.clone();
    assert!(win.app.open_draft(&ctx, &table), "{}", win.said());
    win.settle();
    if win.app.split_partner().is_none() {
        win.choose("split-canvas");
        win.settle();
    }
    let live = win.app.chart_doc().live_dashboard().expect("a session");
    let source = format!("{:?}", live.spec().data);
    assert!(!source.contains("__raw__revenue"), "a cast too: {source}");
    // The text sorts apart from the number, so the row may be off screen.
    let shown = win.app.chart_doc_mut().show_marked_rows(Some(Showing::Any));
    shown.expect("the marked rows are told apart");
    win.settle();
    assert_eq!(rows(&win), 1, "the mark went: {}", win.said());
    band_least(&mut win, "downloads");
}

/// A table with no column to chart opens on a page with no chart's mark, and its
/// marked rows are counted from the table all the same.
#[test]
fn the_marks_on_a_table_with_no_chart_are_counted_from_its_rows() {
    let dir = scenes::scratch().join("marks-no-chart");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("flags.csv");
    std::fs::write(&file, "status,code\nready,7007\nready,7007\n,7007\n").unwrap();
    let boot = Boot::data_file(&file.to_string_lossy()).expect("the file opens");
    assert!(boot.has_no_charts());
    let mut win = scenes::Window::open(boot);
    assert!(scenes::click_a_grid_cell(&mut win), "no cell took a click");
    win.press("1");
    counted(&mut win);
    assert_eq!(rows(&win), 3);
    assert_eq!(
        count(&win, Mark::Selected),
        2,
        "two of the rows hold the same values"
    );
}

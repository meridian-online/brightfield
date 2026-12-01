//! **A table's rows saved as an Excel workbook or a CSV from the window.**
//!
//! `save-rows-csv` and `save-rows-excel` copy the focused node's whole output
//! from the last run's database, ignoring any draft filter or sort in the grid.
//! Before a run, both wait for one with the `NodeRun` sentence; above an Excel
//! sheet's 1,048,575 data rows, Excel is unavailable and points to CSV.

#[path = "support/scenes.rs"]
mod scenes;

use std::path::{Path, PathBuf};

use brightfield_keys::{Availability, Need, Selected};
use brightfield_shell::design::Mode;
use brightfield_shell::export::XLSX_MAX_ROWS;
use brightfield_shell::run::Runner;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp, SAVE_ROWS_CSV, SAVE_ROWS_EXCEL};
use calamine::{Data, Reader};

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

/// Whether `ext` can be installed and loaded here; prints the reason when it
/// cannot.
fn extension_available(ext: &str) -> bool {
    let conn = duckdb::Connection::open_in_memory().expect("DuckDB");
    let sql = if brightfield_engine::Extensions::linked().installs() {
        format!("INSTALL {ext}; LOAD {ext};")
    } else {
        format!("LOAD {ext};")
    };
    match conn.execute_batch(&sql) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("skipping: the {ext} extension is neither installed nor reachable: {e}");
            false
        }
    }
}

/// A fresh scratch folder inside `scenes::scratch()` for one test.
fn fixture_dir(stem: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = scenes::scratch()
        .join("input")
        .join(format!("share-rows-{stem}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a fixture folder");
    dir
}

/// Open a data file in a headless window wired to run `arc` and save exported
/// files into `exports` without raising a native dialog.
fn window_over_data_file(csv: &Path, exports: PathBuf) -> scenes::Window {
    scenes::scratch();
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path")).expect("the file opens");
    let mut win = scenes::Window::open(Boot::empty());
    win.app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .exporting_files_to(exports)
        .keeping_history(Some(brightfield_protocol::HistoryStore::At(
            scenes::scratch().join("versions"),
        )));
    win.settle();
    win
}

/// Run the open Protocol through the window's `run-protocol` verb and wait for
/// the run to land.
fn run_and_wait(win: &mut scenes::Window) {
    win.choose("run-protocol");
    assert!(
        win.app.run_in_progress(),
        "run-protocol did not start: {}",
        win.said()
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    while win.app.run_in_progress() {
        assert!(std::time::Instant::now() < deadline, "the run hung");
        std::thread::sleep(std::time::Duration::from_millis(10));
        win.settle();
    }
    win.settle();
}

/// Confirm `longname` from the command palette, the way a person reaches an
/// unbound verb without the menu.
fn confirm_from_palette(win: &mut scenes::Window, longname: &str) {
    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.type_text(longname);
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        None,
        "confirming {longname} left the palette open"
    );
}

#[test]
fn saving_rows_as_csv_writes_the_nodes_whole_output() {
    let dir = fixture_dir("csv");
    let exports = dir.join("out");
    let csv = dir.join("harbour.csv");
    std::fs::write(
        &csv,
        "station,reading\nnorth,12\nsouth,31\neast,7\nwest,52\n",
    )
    .expect("fixture csv");

    let mut win = window_over_data_file(&csv, exports.clone());
    run_and_wait(&mut win);

    // Put the table's grid on the canvas and apply a draft filter in its foot
    // row so the grid shows fewer rows than the table holds.
    win.choose("show-grid");
    let full_rows = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the grid drew")
        .rows;
    assert_eq!(full_rows, 4, "the fixture holds four rows");

    assert!(
        scenes::arrange(&mut win, Need::Selected(Selected::GridCell)),
        "could not click a cell in the grid"
    );
    win.press("w");
    win.key(egui::Key::Enter);
    win.settle();

    let filtered_rows = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the grid drew")
        .rows;
    assert!(
        filtered_rows < full_rows,
        "the draft filter did not narrow the grid ({filtered_rows} vs {full_rows})"
    );

    confirm_from_palette(&mut win, SAVE_ROWS_CSV);

    let written = exports.join("harbour.csv");
    let text = std::fs::read_to_string(&written)
        .unwrap_or_else(|e| panic!("save-rows-csv wrote no {}: {e}", written.display()));
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        5,
        "CSV should hold header + all 4 rows, not the filtered grid ({filtered_rows}): {text}"
    );
    assert_eq!(lines[0], "station,reading");
}

#[test]
fn saving_rows_as_excel_writes_a_workbook() {
    if !extension_available("excel") {
        return;
    }
    let dir = fixture_dir("xlsx");
    let exports = dir.join("out");
    let csv = dir.join("ledger.csv");
    std::fs::write(
        &csv,
        "booked_on,amount,item\n2026-03-15,123.45,widget\n2026-03-16,67.89,gadget\n",
    )
    .expect("fixture csv");

    let mut win = window_over_data_file(&csv, exports.clone());
    run_and_wait(&mut win);
    win.choose("show-grid");

    confirm_from_palette(&mut win, SAVE_ROWS_EXCEL);

    let written = exports.join("ledger.xlsx");
    let mut book = calamine::open_workbook_auto(&written)
        .unwrap_or_else(|e| panic!("save-rows-excel wrote no {}: {e}", written.display()));
    let sheet = book
        .sheet_names()
        .first()
        .cloned()
        .expect("at least one sheet");
    let range = book.worksheet_range(&sheet).expect("the sheet reads");
    let rows: Vec<&[Data]> = range.rows().collect();
    assert_eq!(rows.len(), 3, "header row plus two data rows: {rows:?}");
    assert_eq!(
        rows[0],
        &[
            Data::String("booked_on".to_owned()),
            Data::String("amount".to_owned()),
            Data::String("item".to_owned()),
        ]
    );
}

#[test]
fn the_save_rows_verbs_wait_for_a_run() {
    let dir = fixture_dir("never-run");
    let exports = dir.join("out");
    let csv = dir.join("harbour.csv");
    std::fs::write(&csv, "station,reading\nnorth,12\nsouth,31\n").expect("fixture csv");

    let mut win = window_over_data_file(&csv, exports.clone());
    let expected = Some(Availability::Missing(
        "Run the Protocol to save its rows.".to_owned(),
    ));
    assert_eq!(
        win.app.availability_of(SAVE_ROWS_CSV),
        expected,
        "CSV should wait for a run"
    );
    assert_eq!(
        win.app.availability_of(SAVE_ROWS_EXCEL),
        expected,
        "Excel should wait for a run"
    );

    // Asking either verb directly before a run writes nothing.
    win.choose(SAVE_ROWS_CSV);
    win.choose(SAVE_ROWS_EXCEL);
    assert!(
        !exports.exists(),
        "unrun Protocol should write no files into {}",
        exports.display()
    );
}

#[test]
fn excel_waits_for_sheet_limit_while_csv_stays_available() {
    let dir = fixture_dir("sheet-limit");
    let exports = dir.join("out");
    let csv = dir.join("harbour.csv");
    std::fs::write(&csv, "station,reading\nnorth,12\nsouth,31\n").expect("fixture csv");

    let mut win = window_over_data_file(&csv, exports.clone());
    run_and_wait(&mut win);

    // Rewrite the recorded row count in the newest run record to one over
    // XLSX_MAX_ROWS and reload, simulating a table larger than an Excel sheet.
    let record = brightfield_shell::run::record_paths_newest_first(&dir)
        .into_iter()
        .next()
        .expect("a run record");
    let original = std::fs::read_to_string(&record).expect("read run record");
    let mut json: serde_json::Value = serde_json::from_str(&original).expect("parse run record");
    let too_many = XLSX_MAX_ROWS + 1;
    let assets = json["assets"]
        .as_array_mut()
        .expect("run record holds assets");
    for asset in assets.iter_mut() {
        if asset["row_count"].is_u64() {
            asset["row_count"] = serde_json::json!(too_many);
        }
    }
    std::fs::write(&record, serde_json::to_string_pretty(&json).expect("json"))
        .expect("rewrite run record");

    // Reopen the window over the same folder so it reads the updated record.
    let win_over = window_over_data_file(&csv, exports.clone());
    assert_eq!(
        win_over.app.availability_of(SAVE_ROWS_CSV),
        Some(Availability::Available),
        "CSV stays available over the Excel sheet limit"
    );
    match win_over.app.availability_of(SAVE_ROWS_EXCEL) {
        Some(Availability::Missing(reason)) => {
            assert!(
                reason.contains(&too_many.to_string()) && reason.contains("CSV"),
                "expected reason naming row count and offering CSV, got {reason:?}"
            );
        }
        other => panic!("expected save-rows-excel unavailable over sheet limit, got {other:?}"),
    }

    // At exactly XLSX_MAX_ROWS, Excel fits a sheet and stays available.
    for asset in json["assets"].as_array_mut().expect("assets") {
        if asset["row_count"].is_u64() {
            asset["row_count"] = serde_json::json!(XLSX_MAX_ROWS);
        }
    }
    std::fs::write(&record, serde_json::to_string_pretty(&json).expect("json"))
        .expect("rewrite run record");
    let win_exact = window_over_data_file(&csv, exports);
    assert_eq!(
        win_exact.app.availability_of(SAVE_ROWS_EXCEL),
        Some(Availability::Available),
        "XLSX_MAX_ROWS data rows fit an Excel sheet"
    );
}

#[test]
fn a_restricted_protocol_refuses_to_save_rows_until_trusted() {
    let dir = fixture_dir("restricted");
    let exports = dir.join("out");
    let csv = dir.join("harbour.csv");
    std::fs::write(&csv, "station,reading\nnorth,12\nsouth,31\n").expect("fixture csv");

    let mut win = window_over_data_file(&csv, exports.clone());
    run_and_wait(&mut win);
    assert_eq!(
        win.app.availability_of(SAVE_ROWS_CSV),
        Some(Availability::Available),
        "trusted ran Protocol can save rows before untrusting"
    );

    // Keep an unsaved filter edit, then untrust and press Escape to stay on
    // the table without reopening: the window still focuses the ran table
    // (NodeRows and NodeRun are met), while Trusted is revoked.
    win.choose("show-grid");
    assert!(
        scenes::arrange(&mut win, Need::Selected(Selected::GridCell)),
        "could not click a cell in the grid"
    );
    win.press("w");
    win.key(egui::Key::Enter);
    win.settle();
    win.choose("untrust-protocol");
    win.key(egui::Key::Escape);
    win.settle();

    assert!(
        win.app
            .node_in_focus()
            .as_ref()
            .and_then(|f| f.table())
            .is_some(),
        "the untrusted Protocol still focuses its table"
    );
    assert_eq!(
        win.app.availability_of(SAVE_ROWS_CSV),
        Some(Availability::Missing(
            "Save as CSV needs the Protocol trusted: trust it from the band over its canvas."
                .to_owned()
        ))
    );
    assert_eq!(
        win.app.availability_of(SAVE_ROWS_EXCEL),
        Some(Availability::Missing(
            "Save as Excel needs the Protocol trusted: trust it from the band over its canvas."
                .to_owned()
        ))
    );

    // Performing either verb while untrusted refuses without writing anything.
    win.choose(SAVE_ROWS_CSV);
    win.choose(SAVE_ROWS_EXCEL);
    assert!(
        !exports.exists(),
        "untrusted Protocol should write no files into {}",
        exports.display()
    );
}

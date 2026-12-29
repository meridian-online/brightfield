//! **Save a copy to share: the dialog that lists what travels and refuses what can't.**
//!
//! `share-protocol` opens the Save a copy dialog over the open Protocol, listing
//! every source with its fate and size, any credentials that stay behind, and
//! the last run's results. Save waits for a fresh run, refuses any blocker in a
//! Warning Callout pointing to shared storage and Managed datasets, lets the
//! analyst bring small outside files in and re-run, and writes a `.zip` archive
//! that Brightfield's opener unpacks and draws before Trust.

use crate::support::scenes;

use std::path::{Path, PathBuf};

use crate::support::harness::runner;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol_archive;
use brightfield_shell::protocol_panels::load_shipped;
use brightfield_shell::share_door::{door_url, Want};
use brightfield_shell::share_protocol::SEED_LIMIT;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp, SHARE_PROTOCOL};

/// A fresh scratch folder inside `scenes::scratch()` for one test.
fn fixture_dir(stem: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = scenes::scratch().join("input").join(format!(
        "share-dialog-{stem}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a fixture folder");
    dir
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dirs");
    }
    std::fs::write(path, bytes).expect("write fixture file");
}

fn measures_csv() -> &'static [u8] {
    b"region,amount,units\nNorth,120.5,10\nSouth,85.0,7\nEast,210.25,18\nWest,154.0,12\n"
}

fn overview_panel() -> &'static str {
    "\
title: Revenue by region
plot:
  - mark: barY
    data: { from: measures }
    x: region
    y: amount
"
}

/// Build a runnable panel Protocol inside `dir` whose load step reads `csv_ref`.
fn make_protocol(dir: &Path, name: &str, csv_ref: &str) {
    write_file(
        &dir.join("models/01_measures.sql"),
        format!("CREATE OR REPLACE TABLE measures AS SELECT * FROM read_csv('{csv_ref}');\n")
            .as_bytes(),
    );
    write_file(
        &dir.join("panels/01_overview.yaml"),
        overview_panel().as_bytes(),
    );
    let manifest = format!(
        "name: \"{name}\"\nengine: duckdb\nsteps:\n  - name: measures\n    sql: models/01_measures.sql\n"
    );
    write_file(&dir.join(arc::spec::MANIFEST_FILENAME), manifest.as_bytes());
}

/// Open a trusted Protocol folder in a headless window wired to run `arc` and
/// write saved archives into `exports` without raising a native dialog.
fn window_over_protocol(dir: &Path, exports: PathBuf) -> scenes::Window {
    scenes::scratch();
    brightfield_shell::trust::Store::current()
        .trust(dir)
        .expect("trust fixture protocol");
    let mut win = scenes::Window::open(Boot::empty());
    win.app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .exporting_files_to(exports)
        .keeping_history(Some(brightfield_protocol::HistoryStore::At(
            scenes::scratch().join("versions"),
        )));
    win.settle();
    win.open_path(dir);
    win
}

/// Wait for any in-progress run to finish and settle the window.
fn wait_for_run(win: &mut scenes::Window) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    while win.app.run_in_progress() {
        assert!(std::time::Instant::now() < deadline, "the run hung");
        std::thread::sleep(std::time::Duration::from_millis(10));
        win.settle();
    }
    win.settle();
}

/// Run the open Protocol through `run-protocol` and wait for it to land.
fn run_and_wait(win: &mut scenes::Window) {
    win.choose("run-protocol");
    assert!(
        win.app.run_in_progress(),
        "run-protocol did not start: {}",
        win.said()
    );
    wait_for_run(win);
}

/// Join all text drawn on the last frame into one searchable string.
fn drawn_text(win: &scenes::Window) -> String {
    win.drawn
        .iter()
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn saving_a_copy_of_a_fresh_protocol_writes_an_archive_that_opens() {
    let work = fixture_dir("fresh");
    let dir = work.join("sales");
    let exports = work.join("out");
    write_file(&dir.join("data/measures.csv"), measures_csv());
    make_protocol(&dir, "sales", "data/measures.csv");

    let mut win = window_over_protocol(&dir, exports.clone());
    run_and_wait(&mut win);

    win.choose(SHARE_PROTOCOL);
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));

    let text = drawn_text(&win);
    assert!(
        text.contains("Share sales"),
        "expected dialog title 'Share sales' in:\n{text}"
    );
    assert!(
        text.contains("data/measures.csv"),
        "expected travelling source in:\n{text}"
    );
    assert!(text.contains("Results"), "expected Results row in:\n{text}");
    assert!(
        text.contains(brightfield_shell::share_dialog::TRUST_STATE_EXPLANATION),
        "expected plain Trust explanation in:\n{text}"
    );

    let drawn = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew")
        .clone();
    let [hdr_item, hdr_size, hdr_status] =
        drawn.summary_header_rects.expect("summary headers drew");
    assert_eq!(drawn.summary_rows.len(), 2, "data/measures.csv and Results");
    assert!(
        (hdr_item.left() - drawn.summary_rows[0].item_rect.left()).abs() < 1.0,
        "Item header must align with item column: {hdr_item:?} vs {:?}",
        drawn.summary_rows[0].item_rect
    );
    assert!(
        (hdr_size.left() - drawn.summary_rows[0].size_rect.left()).abs() < 1.0
            && (hdr_size.right() - drawn.summary_rows[0].size_rect.right()).abs() < 1.0,
        "Size header must align with size column: {hdr_size:?} vs {:?}",
        drawn.summary_rows[0].size_rect
    );
    assert!(
        (hdr_status.left() - drawn.summary_rows[0].status_rect.left()).abs() < 1.0,
        "Status header must align with status column: {hdr_status:?} vs {:?}",
        drawn.summary_rows[0].status_rect
    );
    for row in &drawn.summary_rows {
        assert!(
            !row.item.contains('\u{00b7}')
                && !row.size.contains('\u{00b7}')
                && !row.status.contains('\u{00b7}'),
            "separator dot leaked into summary row: {row:?}"
        );
        assert!(
            row.size_rect.right() <= row.status_rect.left() + 0.5,
            "size and status must occupy separate columns: {row:?}"
        );
    }
    assert!(
        (drawn.summary_rows[0].size_rect.left() - drawn.summary_rows[1].size_rect.left()).abs()
            < 1.0,
        "size column must align across rows: {:?}",
        drawn.summary_rows
    );
    assert!(
        (drawn.summary_rows[0].status_rect.left() - drawn.summary_rows[1].status_rect.left()).abs()
            < 1.0,
        "status column must align across rows: {:?}",
        drawn.summary_rows
    );
    assert_eq!(
        drawn.save_unavailable, None,
        "Save should be available on a fresh Protocol"
    );
    let save_rect = drawn.save_rect.expect("Save button drew");
    win.click(save_rect.center());

    assert_eq!(
        win.app.open_overlay(),
        None,
        "saving closes the Share dialog"
    );
    let toast_text = drawn_text(&win);
    assert!(
        toast_text.contains("Saved sales.zip"),
        "expected 'Saved sales.zip' toast in:\n{toast_text}"
    );

    let archive = exports.join("sales.zip");
    assert!(
        archive.is_file(),
        "Save did not write {}",
        archive.display()
    );

    let unpacked_root = work.join("unpacked");
    let unpacked = protocol_archive::unpack(&archive, &unpacked_root).expect("archive unpacks");
    let viewport = brightfield_shell::panel_tiles::viewport(egui::vec2(480.0, 320.0));
    let panels = load_shipped(&unpacked, viewport).expect("shipped panels draw before Trust");
    assert_eq!(panels.tiles.len(), 1);
    assert!(
        panels.tiles[0].outcome.is_ok(),
        "tile failed to draw before Trust: {:?}",
        panels.tiles[0].outcome.as_ref().err()
    );
}

#[test]
fn save_waits_for_a_fresh_run() {
    let work = fixture_dir("stale");
    let dir = work.join("sales");
    let exports = work.join("out");
    write_file(&dir.join("data/measures.csv"), measures_csv());
    make_protocol(&dir, "sales", "data/measures.csv");

    let mut win = window_over_protocol(&dir, exports.clone());
    run_and_wait(&mut win);

    // Edit the step's SQL after the run so the last run no longer matches the
    // current steps.
    write_file(
        &dir.join("models/01_measures.sql"),
        b"CREATE OR REPLACE TABLE measures AS SELECT region, amount * 2 AS amount, units FROM read_csv('data/measures.csv');\n",
    );

    win.choose(SHARE_PROTOCOL);
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));

    let drawn = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew")
        .clone();
    assert_eq!(
        drawn.save_unavailable.as_deref(),
        Some("Run the Protocol to share it."),
        "Save should wait for a fresh run after a step edit"
    );

    // Clicking the unavailable Save button writes nothing and leaves the dialog open.
    let save_rect = drawn.save_rect.expect("Save button drew");
    win.click(save_rect.center());
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));
    assert!(
        !exports.join("sales.zip").exists(),
        "stale Protocol must not write an archive"
    );
}

#[test]
fn a_too_large_file_shows_the_callout_and_save_names_it() {
    let work = fixture_dir("too-large");
    let dir = work.join("big_sales");
    let exports = work.join("out");
    let big = work.join("ledger.csv");
    // Write a valid CSV strictly larger than SEED_LIMIT (10 MB).
    let mut buf = Vec::with_capacity((SEED_LIMIT as usize) + 1024);
    buf.extend_from_slice(b"region,amount\n");
    let row = b"North,120.500000000000000000000000000000000000000000000000000000\n";
    while buf.len() <= SEED_LIMIT as usize {
        buf.extend_from_slice(row);
    }
    write_file(&big, &buf);
    make_protocol(&dir, "big_sales", &big.to_string_lossy());

    let mut win = window_over_protocol(&dir, exports.clone());
    win.choose(SHARE_PROTOCOL);
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));

    let text = drawn_text(&win);
    assert!(
        text.contains("ledger.csv cannot travel."),
        "expected warning callout naming ledger.csv in:\n{text}"
    );
    assert!(
        text.contains("so the recipient's copy could not read it"),
        "expected explanation that the recipient's copy could not read the file in:\n{text}"
    );
    assert!(
        text.contains("storage both of you can read (https, S3)"),
        "expected shared storage guidance in:\n{text}"
    );
    assert!(
        text.contains("Managed datasets \u{2197}"),
        "expected Managed datasets link in:\n{text}"
    );

    let drawn = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew")
        .clone();
    assert_eq!(
        drawn.save_unavailable.as_deref(),
        Some("ledger.csv cannot travel."),
        "Save should name the refused file"
    );
    let save_rect = drawn.save_rect.expect("Save button drew");
    win.click(save_rect.center());
    assert!(
        !exports.join("big_sales.zip").exists(),
        "blocked Protocol must not write an archive"
    );
}

#[test]
fn bringing_files_in_from_the_dialog_reruns_and_unlocks_save() {
    let work = fixture_dir("bring-in");
    let dir = work.join("outside_sales");
    let exports = work.join("out");
    let outside_csv = work.join("orders.csv");
    write_file(&outside_csv, measures_csv());
    make_protocol(&dir, "outside_sales", &outside_csv.to_string_lossy());

    let mut win = window_over_protocol(&dir, exports.clone());
    run_and_wait(&mut win);

    win.choose(SHARE_PROTOCOL);
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));

    let text = drawn_text(&win);
    assert!(
        text.contains("Bring 1 file into outside_sales"),
        "expected bring-in button label in:\n{text}"
    );
    assert!(
        text.contains("original files stay"),
        "expected sentence explaining originals stay in:\n{text}"
    );

    let before = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew")
        .clone();
    assert_eq!(
        before.save_unavailable.as_deref(),
        Some("Bring the files in first."),
        "Save should wait until outside files are brought in"
    );

    let bring_rect = before.bring_in_rect.expect("Bring in button drew");
    win.click(bring_rect.center());
    wait_for_run(&mut win);

    // After bring-in and re-run, the dialog stays open and Save is unlocked.
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));
    assert!(
        dir.join("data/orders.csv").is_file(),
        "bring-in copied orders.csv into data/"
    );
    let after = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew")
        .clone();
    assert_eq!(
        after.bring_in_rect, None,
        "Bring in button should disappear once files are inside"
    );
    assert_eq!(
        after.save_unavailable, None,
        "Save should unlock after bring-in and fresh run"
    );

    let save_rect = after.save_rect.expect("Save button drew");
    win.click(save_rect.center());
    assert!(
        exports.join("outside_sales.zip").is_file(),
        "unlocked Save should write outside_sales.zip"
    );
}

#[test]
fn the_managed_datasets_link_opens_the_door() {
    let work = fixture_dir("door");
    let dir = work.join("big_sales");
    let exports = work.join("out");
    let big = work.join("ledger.csv");
    let mut buf = Vec::with_capacity((SEED_LIMIT as usize) + 1024);
    buf.extend_from_slice(b"region,amount\n");
    let row = b"North,120.500000000000000000000000000000000000000000000000000000\n";
    while buf.len() <= SEED_LIMIT as usize {
        buf.extend_from_slice(row);
    }
    write_file(&big, &buf);
    make_protocol(&dir, "big_sales", &big.to_string_lossy());

    let mut win = window_over_protocol(&dir, exports);
    win.choose(SHARE_PROTOCOL);
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));

    let drawn = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew")
        .clone();
    let link_rect = drawn
        .managed_datasets_rect
        .expect("Managed datasets link drew");
    win.commands.clear();
    win.click(link_rect.center());

    let opened: Vec<_> = win
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::OpenUrl(open) => Some(open.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened,
        vec![egui::OpenUrl::new_tab(door_url(Want::Dataset))],
        "clicking Managed datasets did not open the dataset door URL"
    );
}

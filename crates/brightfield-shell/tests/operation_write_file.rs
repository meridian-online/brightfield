//! `write-file` in the window: start from the command palette, confirm the
//! Destination modal, preview rows without writing to disk, switch formats via
//! chips, keep on Enter, Save, reopen, Run, verify written Parquet output and
//! post-Run Inspector summary, and edit the saved step in place.

use std::time::{Duration, Instant};

use brightfield_shell::protocol::{SinkOutputTarget, REVEAL_IN_FINDER};
use brightfield_workbench::RunState;

use crate::support::operations::OpWindow;

const ORDERS_CSV: &str = "id,region,amount\n1,north,10\n2,south,25\n3,north,15\n";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn start_from_palette(win: &mut OpWindow, query: &str) {
    for _ in 0..600 {
        win.palette(query);
        if win.app.open_overlay() == Some("destination") {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("destination modal never opened for {query}");
}

fn cmd_s(win: &mut OpWindow) {
    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    for _ in 0..200 {
        win.settle();
        if win.making().is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    win.settle();
}

fn show_inspector(win: &mut OpWindow) {
    if !win.texts.iter().any(|t| t == "Details") && !win.texts.iter().any(|t| t == "STEP") {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    if win.texts.iter().any(|t| t == "Details") && !win.texts.iter().any(|t| t == "STEP") {
        win.click_text("Details");
        win.settle();
    }
}

#[test]
fn write_file_previews_switches_format_saves_runs_and_edits_in_place() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.cursor_on("region");

    start_from_palette(&mut win, "write-file");
    assert_eq!(win.app.open_overlay(), Some("destination"));
    win.key(egui::Key::Enter);
    win.settle_reads();

    let draft = win.making().expect("write-file form opens");
    assert_eq!(draft.long_name, "write-file");
    assert_eq!(draft.on.as_deref(), Some("orders"));
    assert_eq!(draft.value("path"), Some("exports/orders.csv"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        !win.dir().join("exports").exists(),
        "previewing must not create exports/"
    );

    // Switch format chip from CSV to Parquet.
    win.click_text("Parquet");
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("path").map(str::to_owned)),
        Some("exports/orders.parquet".to_string())
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Keep on Enter: unsaved step, no files written.
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    win.settle();
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "orders_written");
    assert_eq!(win.snapshot(), before);

    // Save writes the model without executing COPY.
    win.save().expect("save records write-file");
    let model = win.model_of("orders_written");
    assert!(
        model.starts_with("-- generated: write-file on orders"),
        "{model}"
    );
    assert!(
        model.contains("COPY orders TO 'exports/orders.parquet' (FORMAT parquet);"),
        "{model}"
    );
    assert!(
        !win.dir().join("exports").exists(),
        "saving must not create exports/"
    );

    // Reopen previews the sink rows without writing, then Run writes Parquet.
    let mut reopened = win.reopen();
    reopened.show_grid_of("orders_written");
    let started = Instant::now();
    while !reopened
        .texts
        .iter()
        .any(|t| t.contains("exports/orders.parquet"))
    {
        reopened.settle();
        assert!(
            started.elapsed().as_secs() < 15,
            "sink preview banner never appeared: {:?}",
            reopened.texts
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!reopened.dir().join("exports").exists());

    reopened.run_to_end();
    // Looking at a step's preview is not unsaved work, so the run is not said to have left rows.
    assert!(
        !reopened.banners().contains("from before the last run"),
        "{}",
        reopened.banners()
    );
    let parquet_path = reopened.dir().join("exports/orders.parquet");
    assert!(
        parquet_path.is_file(),
        "Run did not write exports/orders.parquet: {}",
        reopened.banners()
    );
    let expected_bytes = std::fs::metadata(&parquet_path).expect("metadata").len();
    assert!(expected_bytes > 0);
    assert_eq!(
        reopened.db_text(&format!(
            "SELECT count(*)::VARCHAR FROM read_parquet('{}')",
            parquet_path.display()
        )),
        ["3"]
    );

    // Post-Run Inspector summary shows destination, exact byte size, and Reveal in Finder.
    reopened.show_grid_of("orders_written");
    show_inspector(&mut reopened);
    let summary = reopened
        .app
        .inspected_sink_output()
        .expect("post-Run sink summary")
        .clone();
    assert_eq!(
        summary.target,
        SinkOutputTarget::File {
            destination: "exports/orders.parquet".to_string(),
            full_path: parquet_path,
            bytes: Some(expected_bytes),
        }
    );
    assert!(
        reopened.texts.iter().any(|t| t == REVEAL_IN_FINDER),
        "{:?}",
        reopened.texts
    );

    // Edit step in place: switch to TSV, save via Cmd+S, verify stale state, and Run.
    let ctx = reopened.ctx.clone();
    for _ in 0..600 {
        if reopened.app.start_edit_step("orders_written", &ctx) {
            break;
        }
        assert!(reading_description(&reopened), "{:?}", reopened.said());
        std::thread::sleep(Duration::from_millis(20));
        reopened.run(Vec::new());
    }
    assert!(reopened.making().is_some(), "{:?}", reopened.said());
    reopened.settle_reads();
    reopened.click_text("TSV");
    reopened.settle_reads();
    cmd_s(&mut reopened);
    assert!(reopened.making().is_none(), "{:?}", reopened.said());
    assert_eq!(
        reopened
            .app
            .protocol_model()
            .step_stale_state("orders_written"),
        Some(RunState::StaleOwnEdit)
    );
    assert!(reopened
        .model_of("orders_written")
        .contains("exports/orders.tsv"));

    reopened.run_to_end();
    let tsv = std::fs::read_to_string(reopened.dir().join("exports/orders.tsv"))
        .expect("Run wrote exports/orders.tsv");
    assert!(tsv.contains("id\tregion\tamount"), "{tsv}");
    assert!(tsv.contains("1\tnorth\t10"), "{tsv}");
}

//! End-to-end lifecycle of file-writing sink steps:
//!
//! - Before Run: locked `PreviewOp::Sink` shows the exact rows to be written
//!   without creating the destination directory, status reads neutral `Not run`
//!   (`RunState::NeverRun` / `SeamStatus::NotRun`), and **Edit step** opens the
//!   editable Operation panel.
//! - After Run (`arc run`): the destination file or directory is created on
//!   disk, status turns green (`RunState::Fresh` / `SeamStatus::Ok`), and the
//!   Inspector's Step section surfaces the destination path, exact byte size
//!   (for a file) or file count (for a directory), and **Reveal in Finder**
//!   (local) or **Copy URI** (remote).
//! - On a second Run with no changes: status reads `up to date` (`hash_clean`),
//!   stays green `Fresh`, and keeps the post-Run output summary.
//! - After editing the saved step in place (`arc operation update`): status
//!   transitions to `StaleOwnEdit` on the spine and Inspector, dropping the
//!   post-Run summary until Run writes the new output.

use std::time::{Duration, Instant};

use brightfield_protocol::contract::SkipReason;
use brightfield_protocol::contract_graph::SeamStatus;
use brightfield_shell::protocol::{
    SinkOutputTarget, SpineMarker, COPY_URI, EDIT_STEP, REVEAL_IN_FINDER,
};
use brightfield_shell::spine::SpineState;
use brightfield_workbench::RunState;

use crate::support::operations::OpWindow;
use crate::support::sink::{self, WRITE_DELIMITED_FORM};

const ORDERS_CSV: &str = "id,region,amount\n1,north,10\n2,south,25\n3,north,15\n";

/// Cmd+S and wait until the open form closes.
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

/// Run the open Protocol through `arc run` and wait for the run to land.
fn run_protocol(win: &mut OpWindow) {
    assert!(win.app.run_protocol(&win.ctx), "{}", win.banners());
    let started = Instant::now();
    loop {
        win.settle();
        if !win.app.run_outstanding() {
            break;
        }
        assert!(started.elapsed().as_secs() < 120, "the run never landed");
        std::thread::sleep(Duration::from_millis(20));
    }
    win.settle();
}

/// Ensure the right rail is open and switched to the Inspector tab.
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

/// Find the spine row representing `step`.
fn spine_row_of(win: &OpWindow, step: &str) -> brightfield_shell::protocol::SpineRow {
    win.app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|row| row.step_id() == Some(step))
        .unwrap_or_else(|| panic!("no spine row for step {step}"))
}

#[test]
fn sink_step_lifecycle_preview_not_run_then_run_green_then_stale_on_edit() {
    let mut win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    win.app = win
        .app
        .with_descriptions(sink::descriptions())
        .with_operation_slot(&WRITE_DELIMITED_FORM);
    win.settle();

    // Start the file-writing sink operation: default destination is `exports/orders.csv`.
    sink::start(&mut win);
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(
        win.making().expect("the form opens").value("path"),
        Some("exports/orders.csv")
    );
    // Previewing while drafting never creates the `exports/` directory.
    assert!(
        !win.dir().join("exports").exists(),
        "draft preview must not create exports/"
    );

    // Save records the generated `COPY orders TO 'exports/orders.csv'` step.
    cmd_s(&mut win);
    let step = win
        .manifest_steps()
        .into_iter()
        .find(|s| win.model_of(s).contains("COPY"))
        .expect("saved sink step");
    assert!(
        win.model_of(&step).contains("exports/orders.csv"),
        "{}",
        win.model_of(&step)
    );
    assert!(
        !win.dir().join("exports").exists(),
        "saving must not create exports/"
    );

    // Select the sink step on the grid: locked PreviewOp::Sink shows the rows
    // and sink preview banner without creating `exports/`.
    win.show_grid_of(&step);
    let started = Instant::now();
    while !win.texts.iter().any(|t| t.contains("exports/orders.csv")) {
        win.settle();
        assert!(
            started.elapsed().as_secs() < 15,
            "sink preview banner never appeared: {:?}",
            win.texts
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        win.texts.iter().any(
            |t| t.contains("Preview of rows to be written") && t.contains("exports/orders.csv")
        ),
        "expected sink preview banner in {:?}",
        win.texts
    );
    assert!(
        win.texts.iter().any(|t| t == "north") && win.texts.iter().any(|t| t == "south"),
        "expected previewed rows in {:?}",
        win.texts
    );
    assert!(
        !win.dir().join("exports").exists(),
        "selecting sink preview must not create exports/"
    );

    // Switch to Inspector before Run: neutral Not run status, no post-Run
    // summary, and Edit step opens the editable Operation panel.
    show_inspector(&mut win);
    assert_eq!(
        win.app.protocol_model().step_states().get(&step).copied(),
        Some(SeamStatus::NotRun)
    );
    assert_eq!(
        win.app.protocol_model().step_run_state(&step),
        RunState::NeverRun
    );
    let row_before = spine_row_of(&win, &step);
    assert_eq!(row_before.state, Some(SpineState::NotRun));
    assert_eq!(row_before.marker, SpineMarker::Hollow);
    assert_eq!(win.app.inspected_sink_output(), None);
    assert!(
        !win.texts
            .iter()
            .any(|t| t == REVEAL_IN_FINDER || t == COPY_URI),
        "post-Run action buttons must not draw before Run: {:?}",
        win.texts
    );
    assert!(
        win.texts.iter().any(|t| t == EDIT_STEP),
        "Edit step must be available before Run: {:?}",
        win.texts
    );
    win.click_text(EDIT_STEP);
    win.settle();
    assert_eq!(
        win.making()
            .expect("Edit step opens Operation panel")
            .value("path"),
        Some("exports/orders.csv")
    );
    win.key(egui::Key::Escape);
    win.settle();
    assert!(win.making().is_none());
    assert!(!win.dir().join("exports").exists());

    // Run #1: `arc run` creates `exports/orders.csv`, status turns green, and
    // Inspector shows destination path, exact byte size, and Reveal in Finder.
    run_protocol(&mut win);
    let written = win.dir().join("exports/orders.csv");
    assert!(
        written.is_file(),
        "Run did not write exports/orders.csv: {}",
        win.banners()
    );
    let content = std::fs::read_to_string(&written).expect("read written CSV");
    assert!(
        content.contains("north") && content.contains("south"),
        "{content}"
    );
    let expected_bytes = std::fs::metadata(&written).expect("metadata").len();

    win.show_grid_of(&step);
    show_inspector(&mut win);
    assert_eq!(
        win.app.protocol_model().step_states().get(&step).copied(),
        Some(SeamStatus::Ok)
    );
    assert_eq!(
        win.app.protocol_model().step_run_state(&step),
        RunState::Fresh
    );
    let row_after = spine_row_of(&win, &step);
    assert_eq!(row_after.state, Some(SpineState::Ok));
    assert_eq!(row_after.marker, SpineMarker::Filled);

    let summary = win
        .app
        .inspected_sink_output()
        .expect("post-Run sink output summary")
        .clone();
    assert_eq!(summary.step, step);
    assert_eq!(
        summary.target,
        SinkOutputTarget::File {
            destination: "exports/orders.csv".to_string(),
            full_path: written.clone(),
            bytes: Some(expected_bytes),
        }
    );
    let expected_size_text = format!("{expected_bytes} B");
    assert!(
        win.texts.iter().any(|t| t == "exports/orders.csv"),
        "Inspector must show destination path: {:?}",
        win.texts
    );
    assert!(
        win.texts.iter().any(|t| t == &expected_size_text),
        "Inspector must show exact byte size {expected_size_text}: {:?}",
        win.texts
    );
    assert!(
        win.texts.iter().any(|t| t == REVEAL_IN_FINDER),
        "Inspector must show {REVEAL_IN_FINDER}: {:?}",
        win.texts
    );
    assert!(
        !win.texts.iter().any(|t| t == COPY_URI),
        "local file output must not show {COPY_URI}: {:?}",
        win.texts
    );
    win.click_text(REVEAL_IN_FINDER);
    win.settle();
    assert_eq!(win.app.last_revealed_path(), Some(written.as_path()));

    // Run #2 with no changes: hash-clean skip reports `up to date`, stays green
    // Fresh, and keeps the post-Run output summary.
    run_protocol(&mut win);
    win.show_grid_of(&step);
    show_inspector(&mut win);
    assert_eq!(
        win.app.protocol_model().step_states().get(&step).copied(),
        Some(SeamStatus::Skipped)
    );
    assert_eq!(
        win.app
            .protocol_model()
            .recorded_step(&step)
            .and_then(|s| s.skip_reason_kind()),
        Some(SkipReason::HashClean)
    );
    assert_eq!(
        win.app.protocol_model().step_run_state(&step),
        RunState::Fresh
    );
    assert!(
        win.texts
            .iter()
            .any(|t| t == brightfield_protocol::UP_TO_DATE),
        "hash-clean skip must read {:?}: {:?}",
        brightfield_protocol::UP_TO_DATE,
        win.texts
    );
    assert!(win.app.inspected_sink_output().is_some());

    // Edit the saved sink step in place: status becomes StaleOwnEdit on spine
    // and Inspector, dropping `up to date` and the stale post-Run summary.
    win.click_text(EDIT_STEP);
    win.settle();
    win.app
        .chart_doc_mut()
        .making_mut()
        .expect("Edit step opens")
        .draft
        .set("path", "exports/orders_v2.csv".to_string());
    cmd_s(&mut win);
    win.show_grid_of(&step);
    show_inspector(&mut win);
    assert_eq!(
        win.app.protocol_model().step_stale_state(&step),
        Some(RunState::StaleOwnEdit)
    );
    assert_eq!(
        win.app.protocol_model().step_run_state(&step),
        RunState::StaleOwnEdit
    );
    assert_eq!(spine_row_of(&win, &step).state, Some(SpineState::Stale));
    assert_eq!(win.app.inspected_sink_output(), None);
    assert!(
        win.texts
            .iter()
            .any(|t| t == RunState::StaleOwnEdit.label()),
        "Inspector DATA field must transition to {:?}: {:?}",
        RunState::StaleOwnEdit.label(),
        win.texts
    );
    assert!(
        !win.texts.iter().any(|t| t == REVEAL_IN_FINDER),
        "stale sink step must hide post-Run {REVEAL_IN_FINDER}: {:?}",
        win.texts
    );
}

#[test]
fn sink_post_run_summary_handles_directory_file_count_and_remote_copy_uri() {
    // Part 1: real partitioned directory output via `arc run`.
    let mut dir_win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |dir| {
        std::fs::write(
            dir.join("arcform.yaml"),
            "name: orders_dir_proto\nsteps:\n  - name: load\n    sql: models/load.sql\n  - name: export_partitions\n    sql: models/export_partitions.sql\n",
        )
        .expect("write manifest");
        std::fs::create_dir_all(dir.join("models")).expect("models dir");
        std::fs::write(
            dir.join("models/load.sql"),
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv_auto('orders.csv');\n",
        )
        .expect("write load.sql");
        std::fs::write(
            dir.join("models/export_partitions.sql"),
            "COPY orders TO 'exports/by_region' (FORMAT parquet, PARTITION_BY (region));\n",
        )
        .expect("write export_partitions.sql");
    });
    // Trust the temp Protocol folder without mutating process-wide env vars;
    // `trust::Store::current()` uses an in-memory store when
    // `BRIGHTFIELD_CONFIG_DIR` is unset.
    brightfield_shell::trust::Store::current()
        .trust(dir_win.dir())
        .expect("trust manifest dir");

    // Open the manifest Protocol directly so `arc run` executes `export_partitions`.
    let manifest_path = dir_win.dir().join("arcform.yaml");
    let boot = brightfield_shell::window::Boot::open(
        &manifest_path.to_string_lossy(),
        brightfield_protocol::layout::Flow::Vertical,
        None,
    )
    .expect("manifest Protocol opens");
    dir_win.app = brightfield_shell::window::MeridianApp::headless_with_layout(
        boot,
        brightfield_shell::startup::default_layout(),
        brightfield_shell::design::Mode::Light,
    )
    .running_with(Some(crate::support::operations::runner()));
    dir_win.settle();

    run_protocol(&mut dir_win);
    let out_dir = dir_win.dir().join("exports/by_region");
    assert!(
        out_dir.is_dir(),
        "partitioned export folder created: {}",
        dir_win.banners()
    );

    dir_win
        .app
        .protocol_model_mut()
        .select_step("export_partitions".to_string());
    dir_win.settle();
    show_inspector(&mut dir_win);

    let dir_summary = dir_win
        .app
        .inspected_sink_output()
        .expect("directory post-Run summary")
        .clone();
    assert_eq!(dir_summary.step, "export_partitions");
    match &dir_summary.target {
        SinkOutputTarget::Directory {
            destination,
            full_path,
            file_count,
            bytes,
        } => {
            assert_eq!(destination, "exports/by_region");
            assert_eq!(full_path, &out_dir);
            assert_eq!(
                *file_count,
                Some(2),
                "two regions -> two Parquet partition files"
            );
            assert!(bytes.is_some_and(|b| b > 0));
        }
        other => panic!("expected Directory summary, got {other:?}"),
    }
    assert!(
        dir_win.texts.iter().any(|t| t == "exports/by_region"),
        "Inspector must show directory destination: {:?}",
        dir_win.texts
    );
    assert!(
        dir_win.texts.iter().any(|t| t.contains("2 files")),
        "Inspector must show directory file count: {:?}",
        dir_win.texts
    );
    assert!(
        dir_win.texts.iter().any(|t| t == REVEAL_IN_FINDER),
        "directory output must offer {REVEAL_IN_FINDER}: {:?}",
        dir_win.texts
    );
    assert!(
        !dir_win.texts.iter().any(|t| t == COPY_URI),
        "directory output must not offer {COPY_URI}: {:?}",
        dir_win.texts
    );
    dir_win.click_text(REVEAL_IN_FINDER);
    dir_win.settle();
    assert_eq!(dir_win.app.last_revealed_path(), Some(out_dir.as_path()));

    // Fail-closed check: removing the written directory reports `file_count: None`
    // rather than falsely claiming `Some(0)` ("0 files").
    std::fs::remove_dir_all(&out_dir).expect("remove output directory");
    let missing_summary = dir_win
        .app
        .protocol_model()
        .sink_output_summary("export_partitions", Some(dir_win.dir()), None)
        .expect("directory summary still resolves from contract");
    match &missing_summary.target {
        SinkOutputTarget::Directory { file_count, .. } => {
            assert_eq!(
                *file_count, None,
                "missing directory must fail closed rather than claiming 0 files"
            );
        }
        other => panic!("expected Directory summary, got {other:?}"),
    }

    // Part 2: remote URL sink output offers Copy URI instead of Reveal in Finder.
    let remote_uri = "s3://my-bucket/exports/orders.parquet";
    let contract_json = format!(
        r#"{{
  "contract_version": "b5/1",
  "run": {{
    "run_id": "run-remote-1",
    "attempt_id": "run-remote-1",
    "protocol": {{ "name": "remote_proto" }},
    "started_at": "2026-12-26T00:00:00Z",
    "finished_at": "2026-12-26T00:00:01Z",
    "outcome": "success"
  }},
  "steps": [
    {{
      "name": "export_remote",
      "kind": "sql",
      "sql": {{
        "model_path": "models/export_remote.sql",
        "sql_text": "COPY orders TO '{remote_uri}' (FORMAT parquet);",
        "statements": []
      }},
      "status": {{ "state": "success" }}
    }}
  ],
  "assets": [
    {{
      "id": "remote:{remote_uri}",
      "kind": "remote",
      "name": "{remote_uri}",
      "path": null,
      "bytes": null,
      "row_count": null,
      "content_hash": null,
      "produced_by": "export_remote",
      "consumed_by": []
    }}
  ]
}}"#
    );
    let inputs = brightfield_shell::protocol::load_contract_str(contract_json.as_bytes())
        .expect("remote contract loads");
    let boot = brightfield_shell::window::Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    );
    let mut remote_win = OpWindow::on_inline_csv_prepared("orders.csv", ORDERS_CSV, |_| {});
    remote_win.app = brightfield_shell::window::MeridianApp::headless_with_layout(
        boot,
        brightfield_shell::startup::default_layout(),
        brightfield_shell::design::Mode::Light,
    );
    remote_win.settle();
    remote_win
        .app
        .protocol_model_mut()
        .select_step("export_remote".to_string());
    remote_win.settle();
    show_inspector(&mut remote_win);

    let remote_summary = remote_win
        .app
        .inspected_sink_output()
        .expect("remote post-Run summary")
        .clone();
    assert_eq!(remote_summary.step, "export_remote");
    assert_eq!(
        remote_summary.target,
        SinkOutputTarget::Remote {
            uri: remote_uri.to_string(),
        }
    );
    assert!(
        remote_win.texts.iter().any(|t| t == remote_uri),
        "Inspector must show remote URI: {:?}",
        remote_win.texts
    );
    assert!(
        remote_win.texts.iter().any(|t| t == COPY_URI),
        "remote output must offer {COPY_URI}: {:?}",
        remote_win.texts
    );
    assert!(
        !remote_win.texts.iter().any(|t| t == REVEAL_IN_FINDER),
        "remote output must not offer {REVEAL_IN_FINDER}: {:?}",
        remote_win.texts
    );
    remote_win.click_text(COPY_URI);
    remote_win.settle();
    assert_eq!(remote_win.app.last_copied_uri(), Some(remote_uri));
}

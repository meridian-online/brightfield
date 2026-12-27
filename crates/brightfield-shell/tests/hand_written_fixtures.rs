//! Checks that every hand-written test Protocol fixture copies cleanly into a
//! fresh folder and behaves as expected under the pinned arc.

use crate::support::hand_written;

use std::path::{Path, PathBuf};
use std::process::Command;

use brightfield_shell::run::{ENGINE_ENV, RUNNER_ENV};

fn relative_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_files(root, root, &mut out);
    out.sort();
    out
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read directory") {
        let entry = entry.expect("directory entry");
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else {
            out.push(
                path.strip_prefix(root)
                    .expect("relative path")
                    .to_path_buf(),
            );
        }
    }
}

/// Run the workspace's pinned `arc` CLI in `dir` with an isolated database
/// directory so no test writes to `~/.arcform/db`.
fn run_pinned_arc(dir: &Path, db_dir: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_brightfield-shell"));
    cmd.env(RUNNER_ENV, "1")
        .env("ARCFORM_DB_DIR", db_dir)
        .current_dir(dir)
        .args(args);
    if std::env::var_os(ENGINE_ENV).is_none() {
        let pinned = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/duckdb-cli/duckdb");
        if pinned.is_file() {
            cmd.env(ENGINE_ENV, pinned);
        }
    }
    cmd.output().expect("run pinned arc child")
}

#[test]
fn every_shape_copies_cleanly_into_a_fresh_folder() {
    for &shape in hand_written::ALL_SHAPES {
        let committed = hand_written::fixture_dir(shape);
        let copy = hand_written::fixture(shape);
        assert_ne!(
            copy.path(),
            committed.as_path(),
            "fixture copy for '{shape}' must not point at the committed tree"
        );
        assert_eq!(
            relative_files(copy.path()),
            relative_files(&committed),
            "copied file list for '{shape}' must match the committed folder"
        );
        assert!(
            copy.path().join("arcform.yaml").is_file(),
            "fixture '{shape}' must hold arcform.yaml"
        );
    }
}

#[test]
fn every_manifest_loads_with_the_pinned_arc() {
    for &shape in hand_written::ALL_SHAPES {
        let dir = hand_written::fixture(shape);
        let manifest = arc::spec::Manifest::load(dir.path())
            .unwrap_or_else(|e| panic!("Manifest::load failed for '{shape}': {e}"));
        assert!(
            !manifest.top_level_steps().is_empty(),
            "fixture '{shape}' must declare at least one step"
        );
        for step in manifest.top_level_steps() {
            if let Some(sql) = &step.sql {
                assert!(
                    dir.path().join(sql).is_file(),
                    "fixture '{shape}' step '{}' references missing SQL file '{sql}'",
                    step.name
                );
            }
        }
    }
}

#[test]
fn runnable_shapes_succeed_and_only_refused_fails_order_validation() {
    let runnable = [
        "several_statements",
        "op_fetch_and_export",
        "command_declared",
        "command_undeclared_between",
        "explicit_empty",
        "create_then_upsert",
        "two_creators",
    ];
    for shape in runnable {
        let dir = hand_written::fixture(shape);
        let db = tempfile::TempDir::new().expect("temp db dir");
        let out = run_pinned_arc(dir.path(), db.path(), &["run"]);
        assert!(
            out.status.success(),
            "pinned arc run failed on '{shape}':\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // `change_before_create` loads and passes dependency-order validation, then
    // fails at SQL execution time because no earlier step creates `orders`.
    let change_dir = hand_written::fixture("change_before_create");
    let change_db = tempfile::TempDir::new().expect("temp db dir");
    let change_out = run_pinned_arc(change_dir.path(), change_db.path(), &["run"]);
    let change_stderr = String::from_utf8_lossy(&change_out.stderr);
    assert!(
        !change_out.status.success(),
        "change_before_create should fail at execution when orders does not exist"
    );
    assert!(
        !change_stderr.contains("dependency order violation"),
        "change_before_create must not be refused for dependency order: {change_stderr}"
    );
    assert!(
        change_dir.path().join("build/.arcform/runs").is_dir(),
        "change_before_create must pass load validation and reach step execution: {change_stderr}"
    );

    // `refused` fails before any step runs because `summarise_orders` reads
    // `orders`, which the later step `load_orders` creates.
    let refused_dir = hand_written::fixture(hand_written::REFUSED);
    let refused_db = tempfile::TempDir::new().expect("temp db dir");
    let refused_out = run_pinned_arc(refused_dir.path(), refused_db.path(), &["run"]);
    let refused_stderr = String::from_utf8_lossy(&refused_out.stderr);
    assert!(
        !refused_out.status.success(),
        "refused fixture must be refused by the pinned arc"
    );
    assert!(
        refused_stderr.contains("dependency order violation")
            && refused_stderr.contains(
                "step 'summarise_orders' reads asset 'orders' \
                 but 'orders' is produced by step 'load_orders'"
            ),
        "refused stderr should report the dependency order violation: {refused_stderr}"
    );
    assert!(
        !refused_dir.path().join("build/.arcform/runs").exists(),
        "refused fixture must be rejected before starting a run"
    );
}

/// Running a Protocol with a `parquet_export` step twice without changes
/// skips the export as current on the second run; the exported file keeps its
/// `Dataset` kind and has no issue on both runs.
#[test]
fn a_rerun_that_skips_an_export_as_current_keeps_its_dataset_kind() {
    let dir = hand_written::fixture("op_fetch_and_export");
    let db = tempfile::TempDir::new().expect("temp db dir");

    let first = run_pinned_arc(dir.path(), db.path(), &["run"]);
    assert!(
        first.status.success(),
        "first arc run failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    let first_view =
        brightfield_shell::run::records_newest_first(dir.path(), "op_fetch_and_export")
            .next()
            .expect("first run wrote a contract record");

    let dest_id = "file.op_fetch_and_export.build/orders.parquet";
    assert_eq!(
        first_view.steps["export_parquet"].state,
        brightfield_protocol::contract::StepState::Success,
        "first run executes export_parquet"
    );
    assert_eq!(
        first_view.graph.nodes[dest_id].kind,
        brightfield_protocol::AssetKind::Dataset,
        "first run marks the terminal export as Dataset"
    );
    assert!(first_view.assets[dest_id].materialized);
    assert!(!first_view.assets[dest_id].in_place);
    assert_eq!(first_view.graph.nodes[dest_id].issue, None);

    let second = run_pinned_arc(dir.path(), db.path(), &["run"]);
    assert!(
        second.status.success(),
        "second arc run failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );
    let runs: Vec<_> =
        brightfield_shell::run::records_newest_first(dir.path(), "op_fetch_and_export").collect();
    assert_eq!(runs.len(), 2, "two runs wrote two contract records");
    let second_view = runs
        .into_iter()
        .find(|view| view.run.run_id != first_view.run.run_id)
        .expect("second run wrote a distinct run record");

    let export_step = &second_view.steps["export_parquet"];
    assert_eq!(
        export_step.state,
        brightfield_protocol::contract::StepState::Skipped,
        "second run skips export_parquet as current (skip_reason={:?})",
        export_step.skip_reason
    );
    assert!(
        export_step
            .skip_reason_kind()
            .is_some_and(brightfield_protocol::SkipReason::proves_fresh),
        "second run skip reason proves fresh (skip_reason={:?})",
        export_step.skip_reason
    );
    assert!(
        second_view.assets[dest_id].in_place,
        "skipped-as-current export is marked in place"
    );
    assert!(
        !second_view.assets[dest_id].materialized,
        "second run did not rewrite the export"
    );
    assert_eq!(
        second_view.graph.nodes[dest_id].issue, None,
        "in-place export carries no issue"
    );
    assert_eq!(
        second_view.graph.nodes[dest_id].kind,
        brightfield_protocol::AssetKind::Dataset,
        "export skipped as current must keep its Dataset kind"
    );
}

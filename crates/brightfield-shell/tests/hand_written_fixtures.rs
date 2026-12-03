//! Checks that every hand-written test Protocol fixture copies cleanly into a
//! fresh folder and behaves as expected under the pinned arc.

#[path = "support/hand_written.rs"]
mod hand_written;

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
            !manifest.steps.is_empty(),
            "fixture '{shape}' must declare at least one step"
        );
        for step in &manifest.steps {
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
        refused_stderr.contains(
            "dependency order violation: step 'summarise_orders' reads asset 'orders' \
             but 'orders' is produced by step 'load_orders'"
        ),
        "refused stderr should report the dependency order violation: {refused_stderr}"
    );
    assert!(
        !refused_dir.path().join("build/.arcform/runs").exists(),
        "refused fixture must be rejected before starting a run"
    );
}

//! End-to-end checks for refusing the Intel macOS build under Rosetta at launch.
//!
//! Runs the compiled `brightfield-shell` binary with `BRIGHTFIELD_SIMULATE_ROSETTA=1` so the real
//! `main` entry point executes the refusal path on any host architecture without requiring Rosetta.
//! Because `target/debug/brightfield-shell` is not inside a `.app` bundle, these invocations print
//! the refusal to stderr and exit `1` without popping a modal alert.

use std::path::PathBuf;
use std::process::{Command, Output};

use brightfield_shell::discovery::DOVETAIL_ENV;
use brightfield_shell::edition::full_edition_url;
use brightfield_shell::rosetta::SIMULATE_ROSETTA_ENV;
use brightfield_shell::run::RUNNER_ENV;

fn bin_path() -> PathBuf {
    PathBuf::from(
        std::env::var("CARGO_BIN_EXE_brightfield-shell").expect("cargo exposes the bin path"),
    )
}

fn run_simulated(args: &[&str], extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(bin_path());
    cmd.args(args)
        .env(SIMULATE_ROSETTA_ENV, "1")
        .env_remove(RUNNER_ENV)
        .env_remove(DOVETAIL_ENV);
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    cmd.output().expect("the brightfield-shell binary runs")
}

fn assert_rosetta_refusal(output: &Output, context: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{context} should exit 1 under Rosetta; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("Apple Silicon") && stderr.contains(full_edition_url()),
        "{context} should direct the user to the Apple Silicon download; stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("layout:"),
        "{context} must refuse before reading layout or opening a window; stderr:\n{stderr}"
    );
}

#[test]
fn launch_under_rosetta_refuses_before_opening_a_window() {
    let scratch = tempfile::tempdir().expect("scratch config dir");
    let output = run_simulated(
        &[],
        &[(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            scratch.path().to_str().expect("utf-8 temp path"),
        )],
    );
    assert_rosetta_refusal(&output, "default launch");
    assert!(
        std::fs::read_dir(scratch.path())
            .expect("scratch dir readable")
            .next()
            .is_none(),
        "refused launch must not write anything into the config directory"
    );
}

#[test]
fn shot_after_under_rosetta_refuses_and_writes_no_png() {
    let scratch = tempfile::tempdir().expect("scratch dir");
    let shot_out = scratch.path().join("shot.png");
    let output = run_simulated(
        &[
            "--shot-after",
            "1",
            "--shot-out",
            shot_out.to_str().expect("utf-8 shot path"),
        ],
        &[],
    );
    assert_rosetta_refusal(&output, "--shot-after");
    assert!(
        !shot_out.exists(),
        "refused --shot-after launch must not write a screenshot"
    );
}

#[test]
fn check_engine_check_type_source_and_export_refuse_under_rosetta() {
    let engine_out = run_simulated(&["--check-engine"], &[]);
    assert_rosetta_refusal(&engine_out, "--check-engine");

    let type_source_out = run_simulated(&["--check-type-source"], &[]);
    assert_rosetta_refusal(&type_source_out, "--check-type-source");

    let export_out = run_simulated(&["export-pdf", "protocol-dir"], &[]);
    assert_rosetta_refusal(&export_out, "export-pdf");
}

#[test]
fn runner_and_dovetail_child_modes_refuse_under_rosetta() {
    let arc_out = run_simulated(&["--version"], &[(RUNNER_ENV, "1")]);
    assert_rosetta_refusal(&arc_out, "arc runner child");

    let dovetail_out = run_simulated(&["--version"], &[(DOVETAIL_ENV, "1")]);
    assert_rosetta_refusal(&dovetail_out, "dovetail child");
}

#[test]
fn version_and_help_still_succeed_under_rosetta() {
    let version = run_simulated(&["--version"], &[]);
    assert!(
        version.status.success(),
        "--version must still exit 0; stderr:\n{}",
        String::from_utf8_lossy(&version.stderr)
    );
    assert!(
        String::from_utf8_lossy(&version.stdout).contains(env!("CARGO_PKG_VERSION")),
        "--version should still print crate version"
    );

    let help = run_simulated(&["--help"], &[]);
    assert!(
        help.status.success(),
        "--help must still exit 0; stderr:\n{}",
        String::from_utf8_lossy(&help.stderr)
    );
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("Usage:"),
        "--help should still print usage"
    );
}

#[test]
fn native_build_without_simulation_is_not_refused_as_rosetta() {
    let output = Command::new(bin_path())
        .arg("--check-engine")
        .env_remove(SIMULATE_ROSETTA_ENV)
        .output()
        .expect("the brightfield-shell binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("Rosetta"),
        "native build must not trigger Rosetta refusal; stderr:\n{stderr}"
    );
}

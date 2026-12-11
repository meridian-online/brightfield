//! Integration tests for the `brightfield-shell` binary's `--version` / `--help`.
//!
//! Both must answer on stdout and exit 0 **without opening a window**. Asserting
//! "no window" without a display is done by a proxy that needs none: the
//! window-open path's first act is `eprintln!("layout: …")` (`main` reads the
//! saved layout before it builds the viewport), so the absence of that line from
//! stderr means execution short-circuited above it — the spec boot, the
//! viewport and `eframe::run_native` were never reached.
//!
//! Running the real binary here is safe precisely because these flags exit
//! before any GPU or windowing code: nothing is rendered and no window appears.

use std::path::{Path, PathBuf};
use std::process::Command;

use brightfield_shell::discovery::DOVETAIL_ENV;
use brightfield_shell::rosetta::SIMULATE_ROSETTA_ENV;
use brightfield_shell::run::RUNNER_ENV;

fn bin_path() -> PathBuf {
    PathBuf::from(
        std::env::var("CARGO_BIN_EXE_brightfield-shell").expect("cargo exposes the bin path"),
    )
}

fn run(args: &[&str]) -> (bool, String, String) {
    let output = Command::new(bin_path())
        .args(args)
        .env_remove(RUNNER_ENV)
        .env_remove(DOVETAIL_ENV)
        .env_remove(SIMULATE_ROSETTA_ENV)
        .output()
        .expect("the brightfield-shell binary runs");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

/// The full 40-character `rev` pinned for `arc` in the workspace root `Cargo.toml`.
fn pinned_arc_rev() -> String {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("workspace Cargo.toml reads");
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("arc = {"))
        .expect("workspace Cargo.toml pins `arc`");
    let rest = line
        .split_once("rev = \"")
        .expect("`arc` entry carries a `rev`")
        .1;
    let rev = rest
        .split_once('"')
        .expect("`rev` string terminates")
        .0
        .to_string();
    assert!(
        rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()),
        "pinned `arc` rev should be a 40-char hex SHA, got: {rev:?}"
    );
    rev
}

#[test]
fn version_prints_crate_version_and_opens_no_window() {
    let (ok, stdout, stderr) = run(&["--version"]);
    assert!(ok, "--version must exit 0; stderr:\n{stderr}");
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")),
        "stdout should carry the crate version {}, got: {stdout:?}",
        env!("CARGO_PKG_VERSION")
    );
    assert!(
        !stderr.contains("layout:"),
        "the window-open path must never be reached; stderr:\n{stderr}"
    );
}

#[test]
fn version_prints_embedded_arc_commit_matching_pinned_rev() {
    let rev = pinned_arc_rev();
    let short = &rev[..12];

    let (ok, stdout, stderr) = run(&["--version"]);
    assert!(ok, "--version must exit 0; stderr:\n{stderr}");
    assert!(
        stderr.is_empty(),
        "--version should produce no warnings on stderr; got:\n{stderr}"
    );
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "--version should print brightfield and arc lines, got: {stdout:?}"
    );
    assert_eq!(
        lines[0],
        format!("brightfield {}", env!("CARGO_PKG_VERSION"))
    );
    assert!(
        lines[1].starts_with("arc ") && lines[1].ends_with(&format!("({short})")),
        "arc version line should name pinned rev {short}, got: {:?}",
        lines[1]
    );

    // Confirm the line matches what the embedded arc runner prints directly.
    let direct = Command::new(bin_path())
        .arg("--version")
        .env(RUNNER_ENV, "1")
        .env_remove(DOVETAIL_ENV)
        .env_remove(SIMULATE_ROSETTA_ENV)
        .output()
        .expect("embedded arc runner runs");
    assert!(
        direct.status.success(),
        "embedded arc --version failed: {direct:?}"
    );
    let direct_line = String::from_utf8_lossy(&direct.stdout).trim().to_string();
    assert_eq!(lines[1], direct_line);
}

#[test]
fn help_prints_usage_and_opens_no_window() {
    let (ok, stdout, stderr) = run(&["--help"]);
    assert!(ok, "--help must exit 0; stderr:\n{stderr}");
    assert!(
        stdout.contains("Usage:"),
        "stdout should carry a usage summary, got: {stdout:?}"
    );
    assert!(
        !stderr.contains("layout:"),
        "the window-open path must never be reached; stderr:\n{stderr}"
    );
}

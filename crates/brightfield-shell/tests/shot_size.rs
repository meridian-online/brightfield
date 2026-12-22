//! `brightfield-shot --size` over a document, run through the compiled binary.
//!
//! The flag was accepted and ignored on this path once, so a capture asked for
//! at one size came back at another with a zero exit. These hold the PNG to the
//! size asked for, and the one combination that has no window to size to a
//! refusal.
//!
//! The capture needs a GPU, and there is no skip switch, for the reason
//! `dashboard_baseline.rs` gives.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).ok();
    let path = dir.join(name);
    std::fs::remove_file(&path).ok();
    path
}

fn shot(extra: &[&str], out: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_brightfield-shot"))
        .current_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args(["--spec", "examples/scatter.yaml", "--out"])
        .arg(out)
        .args(extra)
        .output()
        .expect("brightfield-shot runs")
}

#[test]
fn a_document_is_captured_in_a_window_of_the_size_asked_for() {
    let out = scratch("shot_size_named.png");
    let run = shot(&["--size", "1100x632", "--scale", "2"], &out);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let image = image::open(&out).expect("the capture is a PNG");
    assert_eq!((image.width(), image.height()), (2200, 1264));
}

#[test]
fn a_size_is_refused_where_no_window_is_drawn_and_where_it_is_empty() {
    for extra in [
        &["--size", "1100x632", "--vello-only"][..],
        &["--size", "0x632"][..],
    ] {
        let out = scratch("shot_size_refused.png");
        let run = shot(extra, &out);
        assert_eq!(run.status.code(), Some(2), "{extra:?} was not refused");
        assert!(
            String::from_utf8_lossy(&run.stderr).contains("error: --size"),
            "{extra:?} was refused for another reason: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(!out.exists(), "{extra:?} wrote a picture");
    }
}

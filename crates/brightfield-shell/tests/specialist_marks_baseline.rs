//! **`examples/specialist-marks.yaml`: one small plot for each family of
//! specialist mark, as structure and as a committed picture.** Each mark's
//! geometry is held to Observable Plot's in `brightfield-render`; this holds the
//! marks together on a page. The picture is drawn on the Mac Studio and never
//! from a hosted run.
//!
//! Regenerate with: `UPDATE_SNAPSHOTS=1 cargo nextest run -p brightfield-shell
//! --test gpu --test-threads 1 specialist_marks_baseline::`.

use std::path::PathBuf;

use crate::support::harness::capture_path as scratch;
use brightfield_shell::capture::capture_png;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::live_spec;
use brightfield_shell::window::Boot;

/// Device pixels per logical point.
const SCALE: f32 = 1.0;

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/specialist-marks.yaml")
}

#[test]
fn every_plot_of_the_example_draws_and_none_has_a_note() {
    let path = example();
    let (_, composed) = live_spec(path.to_str().expect("utf-8 path")).expect("the example loads");
    assert_eq!(composed.plots.len(), 6);
    assert!(composed.mark_faults.is_empty());
    assert_eq!(composed.diagnostics.notes(), Vec::<&str>::new());
}

fn baseline(name: &str, mode: Mode) {
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let path = example();
    let (live, composed) =
        live_spec(path.to_str().expect("utf-8 path")).expect("the example loads");
    let mut boot = Boot::charts(composed);
    boot.live = Some(live);
    boot.spec_path = Some(path);
    let out = scratch(name);
    let (w, h) = capture_png(boot, mode, SCALE, &out, Vec::new())
        .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    crate::support::gpu_jitter::image_snapshot(&image, name);
}

/// **The specialist marks, light.**
#[test]
fn the_specialist_marks_light_baseline() {
    baseline("specialist_marks_light", Mode::Light);
}

/// **The specialist marks, dark.**
#[test]
fn the_specialist_marks_dark_baseline() {
    baseline("specialist_marks_dark", Mode::Dark);
}

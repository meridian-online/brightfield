//! End-to-end checks and golden baseline for mark options that agent charts set:
//! - `dx`, `dy`, and `fontSize` on `text`
//! - `inset` on `barX` / `barY` / `rect` / `cell`
//! - `opacity` across marks
//! - `r` on `dot` (constant radius and data-driven square-root bubble sizes)
//!
//! Regenerate the committed PNG baselines on the reference machine with:
//! `UPDATE_SNAPSHOTS=1 cargo test -p brightfield-shell --test shell mark_options::`

use std::path::PathBuf;

use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::capture::capture_png;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::{compose_spec_sampled, compose_spec_str, compose_spec_str_in};
use brightfield_shell::window::Boot;
use brightfield_spec::layout::Rect;
use brightfield_sql::ir::SampleRate;

const SCALE: f32 = 1.0;

const MARK_OPTIONS_SPEC: &str = "\
meta:
  title: Mark options showcase
data:
  bubbles:
    - { x: 10, y: 20, pop: 10, region: North, label: North }
    - { x: 30, y: 45, pop: 40, region: East, label: East }
    - { x: 55, y: 30, pop: 160, region: South, label: South }
    - { x: 80, y: 65, pop: 90, region: West, label: West }
  bars:
    - { item: Alpha, score: 82 }
    - { item: Beta, score: 54 }
    - { item: Gamma, score: 96 }
    - { item: Delta, score: 38 }
  cells:
    - { col: Q1, row: A, val: 10 }
    - { col: Q2, row: A, val: 35 }
    - { col: Q1, row: B, val: 60 }
    - { col: Q2, row: B, val: 95 }
hconcat:
  - plot:
      - mark: dot
        data: { from: bubbles }
        x: x
        y: y
        r: pop
        fill: region
        opacity: 0.65
      - mark: dot
        data: { from: bubbles }
        x: x
        y: y
        r: 2.5
        fill: '#222222'
      - mark: text
        data: { from: bubbles }
        x: x
        y: y
        text: label
        dx: 6
        dy: -12
        fontSize: 13
        opacity: 0.9
    xDomain: [0, 95]
    yDomain: [0, 80]
    rRange: [4, 18]
    width: 340
    height: 260
  - plot:
      - mark: barX
        data: { from: bars }
        x: score
        y: item
        fill: item
        inset: 3
        opacity: 0.85
      - mark: text
        data: { from: bars }
        x: score
        y: item
        text: score
        dx: -14
        dy: 4
        fontSize: 10
        fill: '#ffffff'
    width: 280
    height: 260
  - plot:
      - mark: cell
        data: { from: cells }
        x: col
        y: row
        fill: val
        inset: 3
        opacity: 0.9
      - mark: text
        data: { from: cells }
        x: col
        y: row
        text: val
        dy: 4
        fontSize: 12
        fill: '#ffffff'
    width: 220
    height: 260
";

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).ok();
    dir.join(format!("{name}.capture.png"))
}

#[test]
fn mark_options_produce_no_advisory_notes_and_infer_sqrt_radius_scale() {
    let composed = compose_spec_str(MARK_OPTIONS_SPEC, None).expect("spec composes");
    assert!(
        composed.diagnostics.advisory().is_empty(),
        "drawn mark options must emit no advisory diagnostics: {:?}",
        composed.diagnostics.advisory()
    );
    assert!(
        composed.diagnostics.notes().is_empty(),
        "drawn mark options must emit no panel notes: {:?}",
        composed.diagnostics.notes()
    );
    assert_eq!(composed.plots.len(), 3);

    let r_scale = composed.plots[0]
        .scales
        .get(Channel::R)
        .expect("bubble plot infers a radius scale");
    assert!(
        matches!(r_scale, Scale::Sqrt { .. }),
        "expected Scale::Sqrt, got {r_scale:?}"
    );
    // rRange: [4, 18] with max pop = 160 -> 0 maps to 4, 160 maps to 18, 40 maps to 11.
    assert!((r_scale.map_f64(0.0) - 4.0).abs() < 1e-6);
    assert!((r_scale.map_f64(40.0) - 11.0).abs() < 1e-6);
    assert!((r_scale.map_f64(160.0) - 18.0).abs() < 1e-6);
}

#[test]
fn sampling_an_opacity_column_is_refused_while_constant_opacity_is_allowed() {
    let dir = std::env::temp_dir().join(format!("bf-mark-opts-sample-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let rate = SampleRate::from_modulus(2).expect("power of two");

    let rows: String = (1..=16)
        .map(|i| format!("    - {{ x: {i}, y: {}, w: {} }}\n", i * 2, i * 10))
        .collect();

    let col_spec = dir.join("opacity_column.yaml");
    std::fs::write(
        &col_spec,
        format!(
            "data:\n  t:\n{rows}\
             plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    opacity: w\n"
        ),
    )
    .expect("write spec");
    let err = compose_spec_sampled(col_spec.to_str().unwrap(), Some(rate))
        .err()
        .expect("sampling a plot with an opacity column must be refused");
    assert!(
        err.contains("refusing to sample") && err.contains("opacity"),
        "expected opacity sampling refusal, got: {err}"
    );

    let const_spec = dir.join("opacity_const.yaml");
    std::fs::write(
        &const_spec,
        format!(
            "data:\n  t:\n{rows}\
             plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    opacity: 0.5\n"
        ),
    )
    .expect("write spec");
    compose_spec_sampled(const_spec.to_str().unwrap(), Some(rate))
        .expect("constant opacity does not depend on the sample and stays allowed");

    let _ = std::fs::remove_dir_all(&dir);
}

fn baseline(name: &str, mode: Mode) {
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let composed =
        compose_spec_str_in(MARK_OPTIONS_SPEC, None, Rect::zero(), mode).expect("spec composes");
    let boot = Boot::charts(composed);
    let out = scratch(name);
    let (w, h) = capture_png(boot, mode, SCALE, &out, Vec::new())
        .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    egui_kittest::image_snapshot(&image, name);
}

#[test]
fn mark_options_light_baseline() {
    baseline("mark_options_light", Mode::Light);
}

#[test]
fn mark_options_dark_baseline() {
    baseline("mark_options_dark", Mode::Dark);
}

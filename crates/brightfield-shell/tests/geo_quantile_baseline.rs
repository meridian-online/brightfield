//! **`examples/geo-quantile.yaml`: a choropleth cut at the data's quartiles, as
//! structure and as a committed picture.**
//!
//! The structural tests run ahead of the photograph, as `tests/legend_baseline.rs`
//! explains: an image diff reddens on a font bump as loudly as on a changed ramp,
//! so the facts about the scale are held first. The pictures are drawn on the Mac
//! Studio and never from a hosted run.
//!
//! Regenerate with: `UPDATE_SNAPSHOTS=1 cargo test -p brightfield-shell --test shell
//! geo_quantile_baseline::`.

use std::path::PathBuf;

use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::capture::capture_png;
use brightfield_shell::design::Mode;
use brightfield_shell::legend::LegendSpec;
use brightfield_shell::pipeline::live_spec;
use brightfield_shell::window::Boot;

/// Device pixels per logical point.
const SCALE: f32 = 1.0;

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/geo-quantile.yaml")
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).ok();
    dir.join(format!("{name}.capture.png"))
}

/// The eight regions fall two to a step, and the legend is the four blocks.
#[test]
fn the_example_cuts_its_eight_regions_into_four_steps_of_two() {
    let path = example();
    let (_, composed) = live_spec(path.to_str().expect("utf-8 path")).expect("the example loads");
    let plot = &composed.plots[0];
    let scale = plot.scales.get(Channel::Fill).expect("a fill scale");
    let Scale::Quantile { colours, .. } = scale else {
        panic!("expected the quantile fill scale, got {scale:?}");
    };
    assert_eq!(colours.len(), 4);
    let populations = [0.4, 1.2, 2.5, 3.1, 14.0, 38.0, 120.0, 610.0];
    let mut per_step = [0usize; 4];
    for p in populations {
        per_step[scale.step_of(p).expect("a step")] += 1;
    }
    assert_eq!(per_step, [2, 2, 2, 2]);
    match LegendSpec::of_plot(plot) {
        Some(LegendSpec::Steps { colours, edges }) => {
            assert_eq!(colours.len(), 4);
            assert_eq!(edges.len(), 5);
        }
        other => panic!("expected the stepped legend, got {other:?}"),
    }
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
    egui_kittest::image_snapshot(&image, name);
}

/// **The quartile choropleth — light.**
#[test]
fn the_quartile_choropleth_light_baseline() {
    baseline("geo_quantile_light", Mode::Light);
}

/// **The quartile choropleth — dark.**
#[test]
fn the_quartile_choropleth_dark_baseline() {
    baseline("geo_quantile_dark", Mode::Dark);
}

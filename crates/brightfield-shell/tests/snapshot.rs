//! Tier-1 of the real-UI loop: `egui_kittest` snapshot tests.
//!
//! These render the Meridian design bridge through egui's real wgpu backend and
//! perceptually diff against committed baselines (`tests/snapshots/*.png`) using
//! `dify` (egui_kittest's snapshot engine) — NOT byte-exact, so text AA jitter
//! doesn't fail the gate. They pin the design→egui chrome (fonts, visuals, widget
//! ink); the full Vello composite is covered headlessly by `brightfield-shot`
//! (Tier-2), whose zero-copy native texture can't ride kittest's own renderer.
//!
//! Regenerate baselines with: `UPDATE_SNAPSHOTS=1 cargo +1.95.0 test -p
//! brightfield-shell --test snapshot`.
//!
//! Thresholds come from `kittest.toml` at the workspace root — read the policy
//! comment there before reaching for any per-test override.
//!
//! This tier needs a real wgpu adapter, so it is the one part of the suite a
//! GPU-less machine cannot run. There is deliberately no skip switch: every
//! machine that runs the suite today (the local loop and the macOS CI runner)
//! has an adapter, and an env-var opt-out would render "no GPU here" as a
//! passing test — the exact silently-green outcome this tier exists to prevent.
//! If a GPU-less runner is ever added, mark these `#[ignore]` and opt in
//! explicitly on the runners that can render, so a skip reads as a skip.

#[path = "support/gpu_jitter.rs"]
mod gpu_jitter;

use brightfield_shell::design::{self, Mode};
use egui_kittest::{Harness, SnapshotOptions};

/// A representative chrome sheet exercising the bridged widgets: heading, body
/// text (Inter), monospace (JetBrains Mono), a slider, a checkbox, and the
/// categorical swatches — everything the shell's native side panel uses.
fn chrome_sheet(ui: &mut egui::Ui, mode: Mode, demo: &mut f32, checked: &mut bool) {
    design::apply(ui.ctx(), mode);
    egui::containers::CentralPanel::default().show(ui, |ui| {
        ui.heading("Meridian chrome");
        ui.separator();
        ui.label("Inter body — situational awareness");
        ui.label(egui::RichText::new("JetBrains Mono  0O 1l  =>").monospace());
        ui.add_space(6.0);
        ui.label(egui::RichText::new("Series").strong());
        for (name, token) in [
            ("A", meridian_design::scales::MARITIME_LIGHT[8]),
            ("B", meridian_design::scales::GREEN_LIGHT[8]),
            ("C", meridian_design::scales::AMBER_LIGHT[8]),
        ] {
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, 2.0, design::to_color32(token));
                ui.label(name);
            });
        }
        ui.separator();
        ui.add(egui::Slider::new(demo, 0.0..=1.0).text("param"));
        ui.checkbox(checked, "hover overlay");
        let _ = ui.button("Run");
    });
}

/// The repo-default perceptual gate, straight from `kittest.toml`: `dify`
/// per-pixel delta `0.6`, and `failed_pixel_count_threshold = 0` so no pixel may
/// exceed that delta.
///
/// Read the second number honestly: zero pixels of *budget*, not zero
/// difference. `0.6` is itself a perceptual tolerance, so a render that differs
/// from the baseline everywhere by less than it still passes. Measured on this
/// harness, nudging the swatch corner rounding 2.0 → 3.0 does **not** trip the
/// gate — sub-pixel geometry on a 12x12 square stays under the per-pixel delta.
/// What does trip it is a change with real ink behind it: swapping one swatch to
/// the adjacent shade of the same scale marks 536 pixels.
///
/// This used to carry `.threshold(2.5).failed_pixel_count_threshold(400)`, a
/// pre-emptive loosening against cross-machine AA jitter that had never been
/// shown to be necessary. Re-measured at the library floor, both baselines pass
/// with zero differing pixels on the reference machine, so the slack bought
/// nothing here and is gone.
///
/// If the hosted runner jitters here, pass its measured count through
/// `gpu_jitter::options`, which allows it on that runner's adapter alone, and
/// say in the comment which jitter, and which run measured it.
fn options() -> SnapshotOptions {
    SnapshotOptions::default()
}

/// Names the GPU this run renders on, so a run's log says which machine's
/// pixel budget in `support/gpu_jitter.rs` applied: asking for the adapter's
/// name writes it to stderr, past the test harness's capture.
#[test]
fn the_adapter_is_named_in_the_log() {
    gpu_jitter::adapter_name();
}

#[test]
fn chrome_light_snapshot() {
    let mut demo = 0.5_f32;
    let mut checked = true;
    let mut harness = Harness::builder()
        .with_size(egui::vec2(280.0, 340.0))
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui(move |ui| chrome_sheet(ui, Mode::Light, &mut demo, &mut checked));
    harness.run();
    harness.snapshot_options("chrome_light", &gpu_jitter::options(options(), 0));
}

#[test]
fn chrome_dark_snapshot() {
    let mut demo = 0.5_f32;
    let mut checked = true;
    let mut harness = Harness::builder()
        .with_size(egui::vec2(280.0, 340.0))
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui(move |ui| chrome_sheet(ui, Mode::Dark, &mut demo, &mut checked));
    harness.run();
    harness.snapshot_options("chrome_dark", &gpu_jitter::options(options(), 0));
}

/// The window the four-square's baselines are drawn in: the split open, so
/// the draft's chart pane stands beside the table's rows.
const FOUR_SQUARE_WINDOW: (f32, f32) = (1280.0, 800.0);

/// **A draft chart over the housing sample, its four-square under the
/// shelf**, captured through the crate's headless path in `mode`.
///
/// The draft is opened once the window has settled on the file's dashboard,
/// as New chart opens it, and the capture is of the frames after it.
fn capture_four_square(mode: Mode, name: &str) -> image::RgbaImage {
    let dir = std::env::temp_dir().join(format!("bf-four-square-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder for the data file");
    let data = dir.join("california_housing_sample.csv");
    std::fs::copy(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv"),
        &data,
    )
    .expect("the housing fixture copies");
    let boot = brightfield_shell::window::Boot::data_file(data.to_str().expect("utf-8 path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", data.display()));
    let out =
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.capture.png"));
    std::fs::create_dir_all(out.parent().expect("a parent")).expect("the capture's folder");
    let mut cells = None;
    let (w, h) = brightfield_shell::capture::capture_png_staged(
        boot,
        brightfield_shell::startup::default_layout(),
        mode,
        1.0,
        FOUR_SQUARE_WINDOW,
        &out,
        Vec::new(),
        // The shelf band is authoring chrome a capture leaves out, and the
        // draft is drawn under it.
        |app| app.set_shelf_band_drawn(true),
        |app| {
            let table = app
                .protocol_model()
                .table()
                .cloned()
                .expect("the file holds a table");
            assert!(
                app.open_draft(&egui::Context::default(), &table),
                "no draft opened over {table}"
            );
            assert!(app.split_partner().is_some(), "the draft draws alone");
            cells = app.four_square_cells();
        },
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(cells.is_some(), "{name}: the draft shows no four-square");
    assert!(w > 0 && h > 0, "{name}: empty capture");
    let image = image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8();
    let _ = std::fs::remove_dir_all(&dir);
    image
}

#[test]
fn four_square_light_snapshot() {
    let image = capture_four_square(Mode::Light, "four_square_light");
    egui_kittest::image_snapshot(&image, "four_square_light");
}

#[test]
fn four_square_dark_snapshot() {
    let image = capture_four_square(Mode::Dark, "four_square_dark");
    egui_kittest::image_snapshot(&image, "four_square_dark");
}

//! Tier-1 of the real-UI loop: `egui_kittest` snapshot tests.
//!
//! These render the Meridian design bridge through egui's real wgpu backend and
//! perceptually diff against committed baselines (`tests/snapshots/*.png`) using
//! `dify` (egui_kittest's snapshot engine) — NOT byte-exact, so text AA jitter
//! doesn't fail the gate. They pin the design→egui chrome (fonts, visuals, widget
//! ink); the full Vello composite is covered headlessly by `brightfield-shot`
//! (Tier-2), whose zero-copy native texture can't ride kittest's own renderer.
//!
//! Regenerate baselines with: `UPDATE_SNAPSHOTS=1 cargo +1.95.0 nextest run -p
//! brightfield-shell --test gpu --test-threads 1 -E 'test(/^snapshot::/)'`.
//! The filter is anchored because a bare `snapshot::` also matches
//! `editor_snapshot::`.
//!
//! Thresholds come from `kittest.toml` at the workspace root — read the policy
//! comment there before reaching for any per-test override.
//!
//! This tier needs a real wgpu adapter, so it is the one part of the suite a
//! GPU-less machine cannot run. There is deliberately no env-var skip switch:
//! every machine that runs the suite today (the local loop and the macOS CI
//! runner) has an adapter, and an env-var opt-out would render "no GPU here"
//! as a passing test. On the hosted macOS runner's paravirtual GPU (`Apple
//! Paravirtual device`), `gpu_jitter` still runs the real wgpu render pass and
//! structural assertions, skipping the pixel diff against the reference
//! Mac's committed PNGs. If a GPU-less runner is ever added, mark these
//! `#[ignore]` and opt in explicitly on the runners that can render, so a skip
//! reads as a skip.

use crate::support::gpu_jitter;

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
/// Pixel comparisons run at `kittest.toml`'s floor everywhere except the hosted
/// macOS runner's paravirtual GPU, where `gpu_jitter` runs the render pass and
/// skips the baseline diff against the reference Mac's PNGs.
fn options() -> SnapshotOptions {
    SnapshotOptions::default()
}

/// Names the GPU this run renders on, so a run's log says which adapter
/// rendered the suite: asking for the adapter's name writes it to stderr, past
/// the test harness's capture.
#[test]
fn the_adapter_is_named_in_the_log() {
    gpu_jitter::adapter_name();
}

/// Only the hosted macOS runner's paravirtual GPU adapter skips pixel baseline
/// diffs; the reference Mac and any other adapter keep `kittest.toml`'s floor.
#[test]
fn hosted_runner_detection_matches_only_paravirtual_adapter() {
    assert!(gpu_jitter::is_hosted_adapter(gpu_jitter::HOSTED_RUNNER));
    assert!(!gpu_jitter::is_hosted_adapter("Apple M5 Max"));
    assert!(!gpu_jitter::is_hosted_adapter(""));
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
    gpu_jitter::harness_snapshot_options(&mut harness, "chrome_light", &options());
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
    gpu_jitter::harness_snapshot_options(&mut harness, "chrome_dark", &options());
}

/// The window the four-square's baselines are drawn in: a laptop's, narrower
/// than the one a file opens in, with the draft's chart at the full width of
/// the canvas and no split open.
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
        brightfield_shell::capture::WindowCapture {
            boot,
            layout: brightfield_shell::startup::default_layout(),
            mode,
            scale: 1.0,
            size: FOUR_SQUARE_WINDOW,
            out: &out,
            script: Vec::new(),
        },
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
            assert!(app.split_partner().is_none(), "the draft opened split");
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
    gpu_jitter::image_snapshot(&image, "four_square_light");
}

#[test]
fn four_square_dark_snapshot() {
    let image = capture_four_square(Mode::Dark, "four_square_dark");
    gpu_jitter::image_snapshot(&image, "four_square_dark");
}

use crate::support::operations;

use brightfield_shell::inspector::Section;
use brightfield_shell::protocol::SpineRole;

/// The window an operator step's values are photographed in: the width the
/// operation harness draws at, and tall enough that the Step section's values,
/// reads and writes all stand inside the inspector rail.
const STEP_VALUES_WINDOW: (f32, f32) = (1440.0, 1600.0);

/// One frame's pointer move and primary click at `at`.
fn click_frame(at: egui::Pos2) -> Vec<egui::Event> {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    vec![egui::Event::PointerMoved(at), button(true), button(false)]
}

/// The frames that select what the `project` step makes on the `umap-step`
/// fixture, and, when `narrow`, then drag the inspector rail's edge past its
/// floor, so the rail rests at its minimum width.
///
/// Read off a probe window of the same size, which takes the same clicks and
/// drag, so the frames land where the capture's window draws the same rows.
fn step_values_script(narrow: bool) -> Vec<Vec<egui::Event>> {
    let settle = || vec![Vec::new(), Vec::new(), Vec::new()];
    let mut win = operations::OpWindow::on_offline_protocol_folder("umap-step")
        .with_height(STEP_VALUES_WINDOW.1);
    let mut script = Vec::new();
    if !win.app.graph_on_canvas() {
        let chip = win
            .app
            .spine_rows()
            .iter()
            .find_map(|r| r.chip)
            .expect("the spine's head drew its graph chip")
            .rect
            .center();
        script.push(click_frame(chip));
        script.extend(settle());
        win.graph_to_canvas();
    }
    let rows = win.rows();
    let step = rows
        .iter()
        .position(|r| r.matches_step("project"))
        .expect("the project step's row");
    let made = if rows[step].role == SpineRole::Asset {
        rows[step].rect.center()
    } else {
        rows[step + 1..]
            .iter()
            .find(|r| r.role == SpineRole::Asset)
            .expect("the row of what project makes")
            .rect
            .center()
    };
    script.push(click_frame(made));
    script.extend(settle());
    win.select_made_by("project");
    assert!(
        win.app
            .inspector_sections()
            .iter()
            .any(|(section, open)| *section == Section::Step && *open),
        "the Step section is open over the node: {:?}",
        win.app.inspector_sections()
    );

    if narrow {
        let rail = win
            .app
            .region_rect(brightfield_workbench::arrangement::INSPECTOR_RAIL)
            .expect("the inspector rail is drawn");
        // The rail stands on the right, so its edge is its left side; well
        // past the floor, so what stops the drag is the floor.
        let grab = egui::pos2(rail.left(), rail.center().y);
        let to = egui::pos2(rail.right() - 100.0, rail.center().y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        script.extend([
            vec![egui::Event::PointerMoved(grab)],
            vec![egui::Event::PointerMoved(grab), button(grab, true)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerMoved(to), button(to, false)],
        ]);
        script.extend(settle());
    }
    script
}

/// **The `umap-step` window with what `project` makes selected, its Step
/// section showing arc's answer for the step's values**, captured through the
/// crate's headless path in `mode`. `narrow` drags the inspector rail to its
/// minimum width first.
fn capture_step_values(mode: Mode, narrow: bool, name: &str) -> image::RgbaImage {
    let script = step_values_script(narrow);
    let dir = tempfile::Builder::new()
        .prefix("bf-step-values-")
        .tempdir()
        .expect("a temp folder for the Protocol");
    let from = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/umap-step");
    operations::copy_tree(&from, dir.path());
    let manifest = dir.path().join("arcform.yaml");
    let inputs = brightfield_shell::protocol::load_protocol_offline(&manifest.to_string_lossy())
        .expect("the offline Protocol loads");
    let boot = brightfield_shell::window::Boot::protocol(
        inputs,
        brightfield_protocol::layout::Flow::Vertical,
        None,
    );
    let out =
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.capture.png"));
    std::fs::create_dir_all(out.parent().expect("a parent")).expect("the capture's folder");
    // What arc answered: `Ok` once the values are in, `Err` with arc's
    // sentence when it refused, so a refusal fails here and not as a pixel diff.
    let mut answered: Option<Result<(), String>> = None;
    let (w, h) = brightfield_shell::capture::capture_png_awaiting(
        brightfield_shell::capture::WindowCapture {
            boot,
            layout: brightfield_shell::startup::default_layout(),
            mode,
            scale: 1.0,
            size: STEP_VALUES_WINDOW,
            out: &out,
            script,
        },
        |app| app.set_runner(Some(operations::runner())),
        |app| match app.step_values_view() {
            // Nothing selected yet, so nothing to wait on.
            None => true,
            Some(brightfield_shell::protocol::StepValuesView::Pending) => false,
            Some(brightfield_shell::protocol::StepValuesView::Ready(_)) => {
                answered = Some(Ok(()));
                true
            }
            Some(brightfield_shell::protocol::StepValuesView::Failed(sentence)) => {
                answered = Some(Err(sentence.clone()));
                true
            }
        },
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    match answered {
        Some(Ok(())) => {}
        Some(Err(sentence)) => panic!("{name}: arc refused to describe the step: {sentence}"),
        None => panic!("{name}: the Step section never held arc's answer"),
    }
    image::open(&out)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", out.display()))
        .to_rgba8()
}

#[test]
fn step_values_light_snapshot() {
    let image = capture_step_values(Mode::Light, false, "step_values_light");
    gpu_jitter::image_snapshot(&image, "step_values_light");
}

#[test]
fn step_values_dark_snapshot() {
    let image = capture_step_values(Mode::Dark, false, "step_values_dark");
    gpu_jitter::image_snapshot(&image, "step_values_dark");
}

#[test]
fn step_values_narrow_snapshot() {
    let image = capture_step_values(Mode::Light, true, "step_values_narrow");
    gpu_jitter::image_snapshot(&image, "step_values_narrow");
}

//! Regression suite for the bundled Online Retail II dashboard's `count · share`
//! toggle (`stackOffset: normalize`):
//!
//! 1. Clicking `share` on the monthly stacked bar chart (which pairs an
//!    ungrouped `#b7b3ae` ghost layer with a grouped `fill: customer` foreground
//!    layer) preserves all three customer series colours (`#0083c4`, `#cca124`,
//!    `#31aa8c`), rescales the y-axis from raw counts to `[0, 1]` proportions,
//!    and keeps crossfilter highlights visible across `count -> share -> count`
//!    in both Light and Dark modes.
//! 2. `count · share` is a view-only interaction toggle: it never marks the
//!    panel unsaved (`•`) and never blocks returning to `All panels`.
//! 3. Verified both through `egui_kittest::Harness` (plus Vello raster pixel
//!    checks) and through the real `brightfield-shot` binary in Light and Dark
//!    themes.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

use brightfield_protocol::layout::Flow;
use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::capture::render_composed;
use brightfield_shell::design::Mode;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp, UNSAVED_MARK};
use brightfield_spec::layout::StackOffset;
use egui_kittest::Harness;
use image::RgbaImage;

use crate::support::agent_protocol;
use crate::support::harness::button;
use crate::support::shipped_protocol;

const VIEWPORT: egui::Vec2 = egui::vec2(1440.0, 900.0);

/// The three declared customer series colours in Online Retail II's
/// `panels/dashboard.yaml`: `returning`, `new this month`, `no customer ID`.
const CUSTOMER_SERIES_RGB: [(&str, [i32; 3]); 3] = [
    ("returning (#0083c4)", [0x00, 0x83, 0xc4]),
    ("new this month (#cca124)", [0xcc, 0xa1, 0x24]),
    ("no customer ID (#31aa8c)", [0x31, 0xaa, 0x8c]),
];

static CONFIG: Mutex<()> = Mutex::new(());

#[must_use = "the directory is only this test's while the guard is held"]
fn scratch_env(test: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    let held = CONFIG.lock().unwrap_or_else(PoisonError::into_inner);
    agent_protocol::arc_stores();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("online_retail_count_share")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch config dir");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &dir);
    (held, dir)
}

fn run_online_retail_once() -> PathBuf {
    let start = starts::find(starts::ONLINE_RETAIL).expect("online-retail-ii start exists");
    let boot = shipped_protocol::boot_offline(start).expect("online-retail-ii boots offline");
    let app = MeridianApp::headless(boot, Mode::Light);
    let dir = app
        .panel_tiles()
        .expect("Online Retail II has panel tiles")
        .dir()
        .to_path_buf();
    let manifest = dir.join("arcform.yaml");
    assert!(
        manifest.is_file(),
        "ran Online Retail II manifest must exist at {}",
        manifest.display()
    );
    manifest
}

fn open_online_retail(manifest: &std::path::Path, mode: Mode) -> Harness<'static, MeridianApp> {
    let mut boot = Boot::open(
        manifest.to_str().expect("utf-8 manifest path"),
        Flow::Vertical,
        None,
    )
    .expect("ran Online Retail II manifest opens");
    boot.open_panel = Some(0);
    let app = MeridianApp::headless_with_layout(boot, default_layout(), mode)
        .running_with(Some(shipped_protocol::runner()));
    let mut harness = Harness::builder()
        .with_size(VIEWPORT)
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    settle(&mut harness);
    harness
}

fn settle(harness: &mut Harness<'_, MeridianApp>) {
    for _ in 0..5 {
        harness.step();
    }
}

fn click_at(harness: &mut Harness<'_, MeridianApp>, pos: egui::Pos2) {
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.push(button(pos, true));
    harness.step();
    harness.input_mut().events.push(button(pos, false));
    settle(harness);
}

fn drag_across(harness: &mut Harness<'_, MeridianApp>, from: egui::Pos2, to: egui::Pos2) {
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(from));
    harness.step();
    harness.input_mut().events.push(button(from, true));
    harness.step();
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(to));
    harness.step();
    harness.input_mut().events.push(button(to, false));
    settle(harness);
}

fn normalise_button_center(harness: &Harness<'_, MeridianApp>, target: StackOffset) -> egui::Pos2 {
    let control = harness
        .state()
        .chart_doc()
        .normalise_switches
        .first()
        .cloned()
        .expect("Online Retail II monthly stacked bar chart draws a count · share toggle");
    control
        .states
        .iter()
        .find(|(state, _)| *state == target)
        .unwrap_or_else(|| panic!("normalise control offers no {target:?}"))
        .1
        .center()
}

fn y_domain(harness: &Harness<'_, MeridianApp>, plot: usize) -> (f64, f64) {
    match harness.state().chart_doc().composed.plots[plot]
        .scales
        .get(Channel::Y)
    {
        Some(Scale::Linear {
            domain_min,
            domain_max,
            ..
        }) => (*domain_min, *domain_max),
        other => panic!("expected linear y scale on plot {plot}, got {other:?}"),
    }
}

/// Plot 0's data-area frame in Vello composition pixels.
struct PixelFrame {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl PixelFrame {
    fn from_plot(plot: &brightfield_shell::pipeline::PlotHandle) -> Self {
        let l = &plot.layout;
        Self {
            x0: (plot.rect.x + l.plot_x_start()).ceil().max(0.0) as u32,
            y0: (plot.rect.y + l.plot_y_start()).ceil().max(0.0) as u32,
            x1: (plot.rect.x + l.plot_x_end()).floor().max(0.0) as u32,
            y1: (plot.rect.y + l.plot_y_end()).floor().max(0.0) as u32,
        }
    }

    fn from_screen_rect(rect: egui::Rect, img: &RgbaImage) -> Self {
        Self {
            x0: (rect.left().ceil().max(0.0) as u32).min(img.width()),
            y0: (rect.top().ceil().max(0.0) as u32).min(img.height()),
            x1: (rect.right().floor().max(0.0) as u32).min(img.width()),
            y1: (rect.bottom().floor().max(0.0) as u32).min(img.height()),
        }
    }
}

fn render_current_scene(harness: &Harness<'_, MeridianApp>) -> RgbaImage {
    render_composed(&harness.state().chart_doc().composed, 1.0)
        .expect("render composed Vello scene")
}

fn rgb_matches(pixel: [u8; 4], target: [i32; 3], tolerance: i32) -> bool {
    (0..3).all(|c| (i32::from(pixel[c]) - target[c]).abs() <= tolerance)
}

fn count_matching_pixels(
    img: &RgbaImage,
    frame: &PixelFrame,
    target: [i32; 3],
    tolerance: i32,
) -> usize {
    let mut hits = 0usize;
    let x1 = frame.x1.min(img.width());
    let y1 = frame.y1.min(img.height());
    for y in frame.y0..y1 {
        for x in frame.x0..x1 {
            if rgb_matches(img.get_pixel(x, y).0, target, tolerance) {
                hits += 1;
            }
        }
    }
    hits
}

fn assert_all_three_customer_colours_present(img: &RgbaImage, frame: &PixelFrame, context: &str) {
    for (name, rgb) in CUSTOMER_SERIES_RGB {
        let pixels = count_matching_pixels(img, frame, rgb, 24);
        assert!(
            pixels >= 20,
            "{context}: expected visible pixels for {name}, found only {pixels} in frame ({}..{}, {}..{})",
            frame.x0,
            frame.x1,
            frame.y0,
            frame.y1
        );
    }
}

/// Topmost saturated bar pixel row per x-column in `frame`, deduplicated
/// within a 2-pixel band to check uniform normalised stack height.
fn distinct_saturated_tops(img: &RgbaImage, frame: &PixelFrame) -> Vec<u32> {
    let x1 = frame.x1.min(img.width());
    let y1 = frame.y1.min(img.height());
    let mut rows = Vec::new();
    for x in frame.x0..x1 {
        if let Some(y) = (frame.y0..y1).find(|&y| {
            let p = img.get_pixel(x, y).0;
            let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
            // All three customer series swatches have channel spread >= 121;
            // 60 excludes sub-pixel anti-aliased edge fringes on bar borders.
            r.max(g).max(b) - r.min(g).min(b) >= 60
        }) {
            rows.push(y);
        }
    }
    rows.sort_unstable();
    rows.dedup_by(|a, b| a.abs_diff(*b) <= 2);
    rows
}

fn run_count_share_flow(manifest: &std::path::Path, mode: Mode) {
    let tag = match mode {
        Mode::Light => "light",
        Mode::Dark => "dark",
    };
    let mut harness = open_online_retail(manifest, mode);

    // 1. Starts on panel 0 (`dashboard`), clean, in `count` mode with raw-count y-axis.
    assert_eq!(
        harness.state().panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "{tag}: Online Retail II should land on panel 0"
    );
    assert!(
        !harness.state().has_unsaved_work(),
        "{tag}: fresh dashboard must start clean"
    );
    assert!(
        !harness.state().title().contains(UNSAVED_MARK),
        "{tag}: fresh title must carry no unsaved dot: {:?}",
        harness.state().title()
    );
    let initial_control = harness.state().chart_doc().normalise_switches[0].clone();
    assert_eq!(initial_control.plot, 0);
    assert_eq!(initial_control.group, "customer");
    assert_eq!(initial_control.active, StackOffset::None);

    let (count_lo, count_hi) = y_domain(&harness, 0);
    assert!(
        count_lo == 0.0 && count_hi > 10.0,
        "{tag}: count mode y-axis should be raw counts (0..>10), got ({count_lo}, {count_hi})"
    );
    let frame = PixelFrame::from_plot(&harness.state().chart_doc().composed.plots[0]);
    let count_img = render_current_scene(&harness);
    assert_all_three_customer_colours_present(&count_img, &frame, &format!("{tag} count mode"));

    // 2. Click `share`: preserves all three colours, rescales y-axis to [0, 1],
    //    reaches one uniform 100% top across occupied months, and stays clean.
    let share_pos = normalise_button_center(&harness, StackOffset::Normalize);
    click_at(&mut harness, share_pos);

    assert_eq!(
        harness.state().chart_doc().normalise_switches[0].active,
        StackOffset::Normalize,
        "{tag}: clicking share must switch the control to Normalize"
    );
    let (share_lo, share_hi) = y_domain(&harness, 0);
    assert!(
        share_lo.abs() < 1e-6 && (share_hi - 1.0).abs() < 1e-6,
        "{tag}: share mode y-axis must rescale to [0, 1] proportions, got ({share_lo}, {share_hi})"
    );
    assert!(
        !harness.state().has_unsaved_work(),
        "{tag}: clicking share must not mark a view-only toggle as unsaved work"
    );
    assert!(
        !harness.state().chart_doc().has_unsaved_edit(),
        "{tag}: clicking share must not add pending chart edits"
    );
    assert!(
        !harness.state().title().contains(UNSAVED_MARK),
        "{tag}: title must stay clean in share mode, got {:?}",
        harness.state().title()
    );

    let share_frame = PixelFrame::from_plot(&harness.state().chart_doc().composed.plots[0]);
    let share_img = render_current_scene(&harness);
    assert_all_three_customer_colours_present(
        &share_img,
        &share_frame,
        &format!("{tag} share mode"),
    );
    let share_tops = distinct_saturated_tops(&share_img, &share_frame);
    assert_eq!(
        share_tops.len(),
        1,
        "{tag}: under share mode every occupied month must reach one common 100% top, got {share_tops:?}"
    );

    // 3. Crossfilter while in `share` mode:
    //    (a) Brush a middle month interval on Plot 0 (`intervalX`) and confirm
    //        the committed brush highlight band stays visible while Plot 0
    //        stays on `[0, 1]` with all three customer colours.
    let plot0_rect = harness.state().composed_plot_rects()[0];
    let brush_from = egui::pos2(
        plot0_rect.left() + plot0_rect.width() * 0.35,
        plot0_rect.center().y,
    );
    let brush_to = egui::pos2(
        plot0_rect.left() + plot0_rect.width() * 0.65,
        plot0_rect.center().y,
    );
    drag_across(&mut harness, brush_from, brush_to);

    assert!(
        harness.state().chart_doc().selection_sql().is_some(),
        "{tag}: brushing Plot 0 in share mode must commit a crossfilter selection"
    );
    assert!(
        harness.state().chart_doc().composed.plots[0]
            .committed_rect
            .is_some(),
        "{tag}: Plot 0 must display its committed crossfilter brush highlight in share mode"
    );
    assert_eq!(
        harness.state().chart_doc().normalise_switches[0].active,
        StackOffset::Normalize,
        "{tag}: share mode must stay active after brushing"
    );
    let (brushed_lo, brushed_hi) = y_domain(&harness, 0);
    assert!(
        brushed_lo.abs() < 1e-6 && (brushed_hi - 1.0).abs() < 1e-6,
        "{tag}: brushed share mode must stay on [0, 1], got ({brushed_lo}, {brushed_hi})"
    );
    let brushed_frame = PixelFrame::from_plot(&harness.state().chart_doc().composed.plots[0]);
    let brushed_img = render_current_scene(&harness);
    assert_all_three_customer_colours_present(
        &brushed_img,
        &brushed_frame,
        &format!("{tag} brushed share mode"),
    );

    //    (b) Click a customer bar in sibling Plot 1 ("Orders, by customer") so
    //        `$sel` filters Plot 0's grouped layer directly in `share` mode,
    //        confirming crossfilter updates Plot 0's coloured share bars.
    let share_returning_before =
        count_matching_pixels(&share_img, &share_frame, CUSTOMER_SERIES_RGB[0].1, 24);
    let plot1_rect = harness.state().composed_plot_rects()[1];
    let plot1_layout = harness.state().chart_doc().composed.plots[1].layout;
    // Bottom band of Plot 1's horizontal bars is `returning` (the largest bar).
    let returning_bar = egui::pos2(
        plot1_rect.left() + plot1_layout.plot_x_start() as f32 + 24.0,
        plot1_rect.top() + plot1_layout.plot_y_end() as f32 - 8.0,
    );
    click_at(&mut harness, returning_bar);
    let filtered_frame = PixelFrame::from_plot(&harness.state().chart_doc().composed.plots[0]);
    let filtered_img = render_current_scene(&harness);
    let share_returning_after =
        count_matching_pixels(&filtered_img, &filtered_frame, CUSTOMER_SERIES_RGB[0].1, 24);
    let share_new_after =
        count_matching_pixels(&filtered_img, &filtered_frame, CUSTOMER_SERIES_RGB[1].1, 24);
    assert!(
        share_returning_after > share_returning_before,
        "{tag}: crossfiltering by returning in share mode should expand the returning series to 100% ({share_returning_after} vs {share_returning_before})"
    );
    assert_eq!(
        share_new_after, 0,
        "{tag}: crossfiltering by returning in share mode must filter out 'new this month' bars"
    );

    // 4. Toggle back `share -> count` while crossfiltered: preserves the active
    //    selection and committed brush highlight, restores raw-count y-axis,
    //    and stays clean.
    let count_pos = normalise_button_center(&harness, StackOffset::None);
    click_at(&mut harness, count_pos);

    assert_eq!(
        harness.state().chart_doc().normalise_switches[0].active,
        StackOffset::None,
        "{tag}: clicking count must switch back to count mode"
    );
    assert!(
        harness.state().chart_doc().selection_sql().is_some(),
        "{tag}: toggling share -> count must preserve the active crossfilter selection"
    );
    assert!(
        harness.state().chart_doc().composed.plots[0]
            .committed_rect
            .is_some(),
        "{tag}: toggling share -> count must keep the committed brush highlight visible"
    );
    let (restored_lo, restored_hi) = y_domain(&harness, 0);
    assert!(
        restored_lo == 0.0 && (restored_hi - count_hi).abs() < 1.0,
        "{tag}: toggling back to count must restore raw-count y-axis (~{count_hi}), got ({restored_lo}, {restored_hi})"
    );
    // Clear the Plot 1 customer filter and verify all three customer colours
    // remain intact in count mode.
    click_at(&mut harness, returning_bar);
    let restored_frame = PixelFrame::from_plot(&harness.state().chart_doc().composed.plots[0]);
    let restored_img = render_current_scene(&harness);
    assert_all_three_customer_colours_present(
        &restored_img,
        &restored_frame,
        &format!("{tag} restored count mode"),
    );
    assert!(
        !harness.state().has_unsaved_work(),
        "{tag}: toggling count -> share -> count must leave the panel clean"
    );

    // 5. Toggle back to `share` once more and return to `All panels`: must
    //    succeed immediately with no "This panel has unsaved edits" banner.
    let share_pos_again = normalise_button_center(&harness, StackOffset::Normalize);
    click_at(&mut harness, share_pos_again);
    assert_eq!(
        harness.state().chart_doc().normalise_switches[0].active,
        StackOffset::Normalize
    );
    assert!(
        harness.state_mut().back_to_panel_tiles(),
        "{tag}: returning to All panels after toggling count · share must not be blocked"
    );
    settle(&mut harness);
    assert_eq!(
        harness.state().panel_tiles().and_then(|t| t.selected()),
        None,
        "{tag}: window must be back on All panels"
    );
    let banner_titles: Vec<String> = harness
        .state()
        .notifications()
        .iter()
        .map(|n| n.title.clone())
        .collect();
    assert!(
        !banner_titles.iter().any(|t| t.contains("unsaved edits")),
        "{tag}: returning to All panels must raise no unsaved-edits banner: {banner_titles:?}"
    );
}

#[test]
fn online_retail_count_share_toggle_preserves_colours_axis_crossfilter_and_clean_state() {
    let (_guard, _scratch) = scratch_env("kittest");
    let manifest = run_online_retail_once();
    run_count_share_flow(&manifest, Mode::Light);
    run_count_share_flow(&manifest, Mode::Dark);
}

#[test]
fn brightfield_shot_online_retail_share_mode_renders_customer_colours_in_light_and_dark() {
    let (_guard, scratch) = scratch_env("shot");
    let protocols = scratch.join("protocols");
    std::fs::create_dir_all(&protocols).expect("protocols dir");

    // Materialise and run the offline Online Retail II Protocol once, then open
    // its ran `arcform.yaml` with `MeridianApp::headless` (the same collapsed-rail
    // layout `brightfield-shot` uses) to locate Plot 0's `share` click target at 1440x900.
    let manifest = run_online_retail_once();

    let shot_boot = Boot::open(
        manifest.to_str().expect("utf-8 manifest path"),
        Flow::Vertical,
        None,
    )
    .expect("ran Online Retail II manifest opens");
    let (shot_w, shot_h) = shot_boot.window_size();
    let mut shot_app = MeridianApp::headless(shot_boot, Mode::Light);
    // `brightfield-shot` hides the shelf band (`capture_window`); match that
    // layout so the measured `share` click coordinates land on the button.
    shot_app.set_shelf_band_drawn(false);
    let mut shot_harness = Harness::builder()
        .with_size(egui::vec2(shot_w, shot_h))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), shot_app);
    settle(&mut shot_harness);

    // `Boot::open` on a ran Protocol manifest lands on the All panels gallery;
    // click the centre of the single dashboard tile to open it, matching what
    // `brightfield-shot --spec arcform.yaml` renders before the script clicks.
    let tile_click = egui::pos2(shot_w * 0.5, shot_h * 0.5);
    click_at(&mut shot_harness, tile_click);
    assert_eq!(
        shot_harness
            .state()
            .panel_tiles()
            .and_then(|t| t.selected()),
        Some(0),
        "clicking the Online Retail II panel tile must open dashboard"
    );

    let share_pos = normalise_button_center(&shot_harness, StackOffset::Normalize);
    // Click `share` in the measurement harness too so `plot0_data_screen`
    // reflects the post-toggle `[0, 1]` y-axis margins.
    click_at(&mut shot_harness, share_pos);
    let plot0_screen = shot_harness.state().composed_plot_rects()[0];
    let plot0_layout = shot_harness.state().chart_doc().composed.plots[0].layout;
    let plot0_data_screen = egui::Rect::from_min_max(
        egui::pos2(
            plot0_screen.left() + plot0_layout.plot_x_start() as f32 + 2.0,
            plot0_screen.top() + plot0_layout.plot_y_start() as f32 + 1.0,
        ),
        egui::pos2(
            plot0_screen.left() + plot0_layout.plot_x_end() as f32 - 2.0,
            plot0_screen.top() + plot0_layout.plot_y_end() as f32 - 1.0,
        ),
    );
    drop(shot_harness);

    let script_path = scratch.join("click_share.ndjson");
    // 1. Click the single dashboard tile to open it from All panels.
    // 2. Move the pointer onto `share` across two frames so the opened panel
    //    settles and registers the normalise switch widget, then click `share`.
    // 3. Move the pointer away from the chart so no hover crosshair sits inside
    //    the plot data area when the screenshot is captured.
    let script = format!(
        "{{\"pointer\":[{tx:.1},{ty:.1}]}}\n\
         {{\"click\":[{tx:.1},{ty:.1}]}}\n\
         {{\"pointer\":[{sx:.1},{sy:.1}]}}\n\
         {{\"pointer\":[{sx:.1},{sy:.1}]}}\n\
         {{\"click\":[{sx:.1},{sy:.1}]}}\n\
         {{\"pointer\":[0.0,0.0]}}\n",
        tx = tile_click.x,
        ty = tile_click.y,
        sx = share_pos.x,
        sy = share_pos.y
    );
    std::fs::write(&script_path, script).expect("write click script");

    for theme in ["light", "dark"] {
        let out = scratch.join(format!("online_retail_share_{theme}.png"));
        let output = Command::new(env!("CARGO_BIN_EXE_brightfield-shot"))
            .args([
                "--spec",
                manifest.to_str().expect("utf-8 manifest path"),
                "--scale",
                "1",
                "--theme",
                theme,
                "--script",
                script_path.to_str().expect("utf-8 script path"),
                "--out",
                out.to_str().expect("utf-8 out path"),
            ])
            .env(brightfield_shell::startup::CONFIG_DIR_VAR, &scratch)
            .env(
                brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
                &protocols,
            )
            .env_remove(brightfield_shell::devtools::DEVTOOLS_VAR)
            .output()
            .expect("run brightfield-shot");
        assert!(
            output.status.success(),
            "brightfield-shot ({theme}) failed ({}):\nstdout: {}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let img = image::open(&out)
            .expect("read brightfield-shot PNG")
            .to_rgba8();
        let frame = PixelFrame::from_screen_rect(plot0_data_screen, &img);
        assert_all_three_customer_colours_present(
            &img,
            &frame,
            &format!("brightfield-shot {theme} share mode"),
        );
        let tops = distinct_saturated_tops(&img, &frame);
        assert_eq!(
            tops.len(),
            1,
            "brightfield-shot {theme}: scripted click on share must rescale every occupied month to one uniform 100% top, got {tops:?}"
        );
    }
}

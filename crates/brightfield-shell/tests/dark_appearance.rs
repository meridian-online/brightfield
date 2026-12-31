//! Dark-appearance startup, Preferences Appearance switcher, `brightfield-shot`
//! dark capture, and macOS window-theme integration checks.
//!
//! Guards against Brightfield ignoring macOS Dark Mode (`AppleInterfaceStyle=Dark`)
//! or leaving the window, rails, data grid, chart canvas, or Preferences modal
//! in Light Mode.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use brightfield_shell::appearance::{self, Appearance};
use brightfield_shell::capture::{capture_png_with_system_theme, WindowCapture};
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::{
    CANVAS, INSPECTOR_RAIL, NAVIGATOR_RAIL, RIBBON_BAND, STATUS_BAND, TITLE_BAND,
};
use meridian_design::chrome::{INK_DARK, INK_LIGHT};
use meridian_design::colour::Rgba;
use meridian_design::semantic::semantic;

use crate::support::harness::{capture_path as scratch, command, press};

const SCALE: f32 = 1.0;

fn own_housing_copy(tag: &str) -> PathBuf {
    let committed =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("dark_appearance")
        .join(tag);
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    let copy = dir.join("california_housing_sample.csv");
    let bytes = std::fs::read(&committed).expect("read housing fixture");
    if std::fs::read(&copy).ok().as_deref() != Some(bytes.as_slice()) {
        std::fs::write(&copy, &bytes).expect("write housing fixture copy");
    }
    copy
}

fn hermetic_prefs_env(tag: &str) -> (PathBuf, PathBuf) {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("dark_appearance_env")
        .join(tag);
    let _ = std::fs::remove_dir_all(&root);
    let config = root.join("config");
    let protocols = root.join("protocols");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::create_dir_all(&protocols).expect("protocols dir");
    (config, protocols)
}

fn to_rgb(token: Rgba) -> [u8; 3] {
    [
        (token.r * 255.0).round() as u8,
        (token.g * 255.0).round() as u8,
        (token.b * 255.0).round() as u8,
    ]
}

fn pixels_of(image: &image::RgbaImage, token: Rgba) -> usize {
    let want = to_rgb(token);
    image
        .pixels()
        .filter(|p| p.0[0] == want[0] && p.0[1] == want[1] && p.0[2] == want[2])
        .count()
}

fn pixels_in_rect(image: &image::RgbaImage, rect: egui::Rect, token: Rgba) -> usize {
    let want = to_rgb(token);
    let x0 = (rect.left().floor().max(0.0) as u32).min(image.width());
    let y0 = (rect.top().floor().max(0.0) as u32).min(image.height());
    let x1 = (rect.right().ceil().max(0.0) as u32).min(image.width());
    let y1 = (rect.bottom().ceil().max(0.0) as u32).min(image.height());
    let mut count = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y);
            if p.0[0] == want[0] && p.0[1] == want[1] && p.0[2] == want[2] {
                count += 1;
            }
        }
    }
    count
}

fn relative_luminance(rgb: [u8; 3]) -> f64 {
    let linear = |c: u8| {
        let s = f64::from(c) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
}

fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Mean luminance of all pixels inside `rect`.
fn mean_luminance_in_rect(image: &image::RgbaImage, rect: egui::Rect) -> f64 {
    let x0 = (rect.left().floor().max(0.0) as u32).min(image.width());
    let y0 = (rect.top().floor().max(0.0) as u32).min(image.height());
    let x1 = (rect.right().ceil().max(0.0) as u32).min(image.width());
    let y1 = (rect.bottom().ceil().max(0.0) as u32).min(image.height());
    let mut sum = 0.0;
    let mut count = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y);
            sum += relative_luminance([p.0[0], p.0[1], p.0[2]]);
            count += 1;
        }
    }
    assert!(count > 0, "empty region rect {rect:?}");
    sum / count as f64
}

/// Fraction of pixels in `rect` whose luminance is below `threshold` (dark surface).
fn dark_pixel_share(image: &image::RgbaImage, rect: egui::Rect, threshold: f64) -> f64 {
    let x0 = (rect.left().floor().max(0.0) as u32).min(image.width());
    let y0 = (rect.top().floor().max(0.0) as u32).min(image.height());
    let x1 = (rect.right().ceil().max(0.0) as u32).min(image.width());
    let y1 = (rect.bottom().ceil().max(0.0) as u32).min(image.height());
    let mut dark = 0usize;
    let mut total = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y);
            if relative_luminance([p.0[0], p.0[1], p.0[2]]) < threshold {
                dark += 1;
            }
            total += 1;
        }
    }
    assert!(total > 0, "empty region rect {rect:?}");
    dark as f64 / total as f64
}

/// Brightest foreground pixel luminance inside `rect` (verifies readable text/marks).
fn max_contrast_in_rect(image: &image::RgbaImage, rect: egui::Rect, bg: Rgba) -> f64 {
    let bg_rgb = to_rgb(bg);
    let x0 = (rect.left().floor().max(0.0) as u32).min(image.width());
    let y0 = (rect.top().floor().max(0.0) as u32).min(image.height());
    let x1 = (rect.right().ceil().max(0.0) as u32).min(image.width());
    let y1 = (rect.bottom().ceil().max(0.0) as u32).min(image.height());
    let mut best = 1.0_f64;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y);
            let ratio = contrast_ratio([p.0[0], p.0[1], p.0[2]], bg_rgb);
            if ratio > best {
                best = ratio;
            }
        }
    }
    best
}

fn find_radio_center(
    tree: &egui::accesskit::TreeUpdate,
    label: &str,
) -> Option<(egui::Pos2, bool)> {
    for (_, node) in &tree.nodes {
        if node.role() == egui::accesskit::Role::RadioButton && node.label() == Some(label) {
            let bounds = node.bounds()?;
            let center = egui::pos2(
                ((bounds.x0 + bounds.x1) * 0.5) as f32,
                ((bounds.y0 + bounds.y1) * 0.5) as f32,
            );
            let selected = node.toggled() == Some(egui::accesskit::Toggled::True);
            return Some((center, selected));
        }
    }
    None
}

fn run_frame_with_system_theme(
    ctx: &egui::Context,
    app: &mut MeridianApp,
    screen: egui::Vec2,
    events: Vec<egui::Event>,
    system_theme: Option<egui::Theme>,
) -> egui::FullOutput {
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        events,
        system_theme,
        ..Default::default()
    };
    let id = raw.viewport_id;
    raw.viewports.entry(id).or_default().native_pixels_per_point = Some(1.0);
    ctx.run_ui(raw, |ui| app.draw(ui))
}

/// When the host OS reports Dark Mode and Appearance is `System`, the window
/// background, title band, ribbon, rails, data grid, and chart canvas adopt
/// dark surface and foreground tokens with legible contrast, even when the
/// window was initially constructed with `Mode::Light`.
#[test]
fn system_dark_appearance_adopts_dark_tokens_across_window_rails_grid_and_chart() {
    let path = own_housing_copy("system_dark_window");
    let chosen = path.to_str().expect("utf-8 path");
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);

    let boot = Boot::data_file(chosen).expect("open housing data file");
    let size = boot.window_size();
    let out = scratch("system_dark_window");
    let mut layout = brightfield_shell::startup::default_layout();
    layout.ribbon_collapsed = false;

    // Capture the exact window started in Mode::Light with Appearance::System
    // while the OS reports Theme::Dark, with the ribbon open, spine expanded,
    // and live dashboard (chart + data grid) on canvas so every chrome region
    // and both canvas halves are verified.
    let (w, h) = capture_png_with_system_theme(
        WindowCapture {
            boot,
            layout: layout.clone(),
            mode: Mode::Light,
            scale: SCALE,
            size,
            out: &out,
            script: Vec::new(),
        },
        Some(egui::Theme::Dark),
        |app| {
            app.set_appearance(Appearance::System);
            app.open_queue().ask_verb("show-chart");
            app.open_queue().ask_verb("split-canvas");
            app.open_queue().ask_verb("cycle-spine-width");
        },
    )
    .expect("capture system dark window");
    assert!(w > 0 && h > 0);

    // Measure the same layout's region rects in a matching headless frame so we
    // can assert each region's pixels directly.
    let boot2 = Boot::data_file(chosen).expect("open housing data file for rects");
    let mut app = MeridianApp::headless_with_layout(boot2, layout, Mode::Light)
        .with_appearance(Appearance::System);
    app.open_queue().ask_verb("show-chart");
    app.open_queue().ask_verb("split-canvas");
    app.open_queue().ask_verb("cycle-spine-width");
    let ctx = egui::Context::default();
    let screen = egui::vec2(size.0, size.1);
    let mut out_frame = None;
    for _ in 0..4 {
        out_frame = Some(run_frame_with_system_theme(
            &ctx,
            &mut app,
            screen,
            Vec::new(),
            Some(egui::Theme::Dark),
        ));
    }
    assert_eq!(
        app.mode(),
        Mode::Dark,
        "System appearance must resolve to Dark"
    );
    assert_eq!(ctx.theme(), egui::Theme::Dark, "egui theme must be Dark");
    let _ = out_frame;

    let image = image::open(&out).expect("read capture").to_rgba8();

    // No light-mode page or chart surface anywhere in the window.
    assert_eq!(
        pixels_of(&image, INK_LIGHT.surface),
        0,
        "dark window must not contain light chart surface pixels"
    );
    assert_eq!(
        pixels_of(&image, INK_LIGHT.page),
        0,
        "dark window must not contain light page background pixels"
    );
    assert_eq!(
        pixels_of(&image, semantic(false).surfaces.frame),
        0,
        "dark window must not contain light frame pixels"
    );

    // The dark chart surface and the dark frame the window's sheets stand on
    // must both be present.
    assert!(
        pixels_of(&image, INK_DARK.surface) > 0,
        "chart canvas must render with dark surface token"
    );
    assert!(
        pixels_of(&image, semantic(true).surfaces.frame) > 0,
        "the window's ground must render with the dark frame token"
    );

    // Every chrome region and the canvas (chart + data grid) must be dark with
    // legible high-contrast foreground text/marks.
    let sem_dark = semantic(true);
    for (name, id) in [
        ("title band", TITLE_BAND),
        ("ribbon band", RIBBON_BAND),
        ("status band", STATUS_BAND),
        ("navigator rail", NAVIGATOR_RAIL),
        ("inspector rail", INSPECTOR_RAIL),
        ("canvas (chart + data grid)", CANVAS),
    ] {
        let rect = app
            .region_rect(id)
            .unwrap_or_else(|| panic!("{name} region was not drawn"));
        let mean_lum = mean_luminance_in_rect(&image, rect);
        assert!(
            mean_lum < 0.15,
            "{name} mean luminance {mean_lum:.3} is too bright for Dark Mode (rect {rect:?})"
        );
        let dark_share = dark_pixel_share(&image, rect, 0.15);
        assert!(
            dark_share > 0.70,
            "{name} dark pixel share {dark_share:.2} is too low (rect {rect:?})"
        );
        let contrast = max_contrast_in_rect(&image, rect, sem_dark.surfaces.app);
        assert!(
            contrast >= 4.5,
            "{name} foreground contrast {contrast:.2} is below 4.5:1 WCAG AA (rect {rect:?})"
        );
    }

    // The split's two panes, read where the window drew them, so the chart and
    // the data grid each answer for their own dark surface and contrast.
    assert!(app.split_partner().is_some(), "Split did not open");
    let pane = |name: &str| {
        let panes = app.canvas_panes();
        let pane = panes.pane(name).unwrap_or_else(|| panic!("no {name} pane"));
        pane.rect
    };
    let (chart_pane, grid_pane) = (pane("map"), pane("grid"));
    assert!(
        pixels_in_rect(&image, chart_pane, INK_DARK.surface) > 0,
        "the chart's pane must use dark chart surface"
    );
    assert!(
        dark_pixel_share(&image, grid_pane, 0.15) > 0.75,
        "the data grid's pane must use dark surface"
    );
    assert!(
        max_contrast_in_rect(&image, grid_pane, sem_dark.surfaces.app) >= 4.5,
        "data grid text must maintain >= 4.5:1 contrast in Dark Mode"
    );

    // Semantic dark text tokens themselves satisfy WCAG AA against dark surfaces.
    assert!(contrast_ratio(to_rgb(sem_dark.text.primary), to_rgb(sem_dark.surfaces.app),) >= 4.5);
    assert!(
        contrast_ratio(
            to_rgb(sem_dark.text.primary),
            to_rgb(sem_dark.surfaces.overlay),
        ) >= 4.5
    );
}

/// Opening Preferences in system Dark Mode renders the modal card in dark
/// overlay tokens with legible contrast, exposes the System / Light / Dark
/// Appearance segmented control, and matches the committed `preferences_dark`
/// egui_kittest baseline.
#[test]
fn system_dark_appearance_preferences_modal_baseline() {
    let (config, _) = hermetic_prefs_env("prefs_modal_dark");
    // Use a fixed, worktree-independent path in `preferences.json` so the
    // committed snapshot does not depend on the checkout directory or username.
    let fixed_protocols = Path::new("/tmp/brightfield-dark-appearance-protocols");
    std::fs::create_dir_all(fixed_protocols).expect("fixed protocols dir");
    std::fs::write(
        config.join(brightfield_shell::protocols_dir::PREFERENCES_FILE),
        format!(r#"{{"protocols_dir":"{}"}}"#, fixed_protocols.display()),
    )
    .expect("seed fixed protocols_dir");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &config);
    std::env::remove_var(brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR);
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);

    let path = own_housing_copy("prefs_modal_dark");
    let chosen = path.to_str().expect("utf-8 path");
    let boot = Boot::data_file(chosen).expect("open housing data file");
    let size = boot.window_size();
    let out = scratch("preferences_dark");

    let open_prefs = vec![press(egui::Key::Comma, command())];
    let (w, h) = capture_png_with_system_theme(
        WindowCapture {
            boot,
            layout: brightfield_shell::startup::default_layout(),
            mode: Mode::Light,
            scale: SCALE,
            size,
            out: &out,
            script: vec![open_prefs.clone()],
        },
        Some(egui::Theme::Dark),
        |app| {
            app.set_appearance(Appearance::System);
        },
    )
    .expect("capture preferences_dark");
    assert!(w > 0 && h > 0);

    // Confirm modal facts and card rect via AccessKit on a matching frame before
    // checking the snapshot baseline.
    let boot2 = Boot::data_file(chosen).expect("open housing data file for modal check");
    let mut app = MeridianApp::headless(boot2, Mode::Light).with_appearance(Appearance::System);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let screen = egui::vec2(size.0, size.1);
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, open_prefs, Some(egui::Theme::Dark));
    let settled =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));

    assert_eq!(app.mode(), Mode::Dark);
    assert_eq!(app.open_overlay(), Some("preferences"));

    let tree = settled
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accesskit tree present");
    let (_, sys_selected) =
        find_radio_center(tree, "System").expect("System option in Preferences");
    let (_, light_selected) =
        find_radio_center(tree, "Light").expect("Light option in Preferences");
    let (_, dark_selected) = find_radio_center(tree, "Dark").expect("Dark option in Preferences");
    assert!(sys_selected, "System must be selected by default");
    assert!(!light_selected && !dark_selected);

    let card_rect = ctx
        .memory(|m| m.area_rect(egui::Id::new("bf-overlay-preferences")))
        .expect("Preferences modal card rect");

    let image = image::open(&out)
        .expect("read preferences_dark capture")
        .to_rgba8();
    let sem_dark = semantic(true);
    let sem_light = semantic(false);

    assert_eq!(
        pixels_in_rect(&image, card_rect, sem_light.surfaces.overlay),
        0,
        "Preferences modal in Dark Mode must not paint light overlay surface"
    );
    assert!(
        pixels_in_rect(&image, card_rect, sem_dark.surfaces.overlay) > 0,
        "Preferences modal in Dark Mode must paint dark overlay surface"
    );
    assert!(
        max_contrast_in_rect(&image, card_rect, sem_dark.surfaces.overlay) >= 4.5,
        "Preferences modal text must have >= 4.5:1 contrast in Dark Mode"
    );

    crate::support::gpu_jitter::image_snapshot(&image, "preferences_dark");
}

/// The real `brightfield-shot --theme dark` binary captures a dark window
/// (background, rails, data grid, chart canvas, and Preferences modal) with no
/// light-mode surfaces.
#[test]
fn brightfield_shot_dark_renders_dark_surfaces() {
    let (config, protocols) = hermetic_prefs_env("shot_dark");
    let path = own_housing_copy("shot_dark");
    let out = scratch("brightfield_shot_dark");
    let script_path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("dark_appearance")
        .join("open_prefs.ndjson");
    std::fs::write(&script_path, "{\"key\":\"Comma\",\"command\":true}\n").expect("write script");

    let status = Command::new(env!("CARGO_BIN_EXE_brightfield-shot"))
        .args([
            "--spec",
            path.to_str().expect("utf-8 fixture"),
            "--theme",
            "dark",
            "--scale",
            "1",
            "--script",
            script_path.to_str().expect("utf-8 script"),
            "--out",
            out.to_str().expect("utf-8 out"),
        ])
        .env(brightfield_shell::startup::CONFIG_DIR_VAR, &config)
        .env(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            &protocols,
        )
        .env_remove(brightfield_shell::devtools::DEVTOOLS_VAR)
        .status()
        .expect("run brightfield-shot");
    assert!(
        status.success(),
        "brightfield-shot --theme dark failed: {status}"
    );

    let image = image::open(&out)
        .expect("read brightfield-shot dark PNG")
        .to_rgba8();
    assert_eq!(
        pixels_of(&image, INK_LIGHT.surface),
        0,
        "brightfield-shot --theme dark must produce zero light chart pixels"
    );
    assert_eq!(
        pixels_of(&image, INK_LIGHT.page),
        0,
        "brightfield-shot --theme dark must produce zero light page pixels"
    );
    assert!(
        pixels_of(&image, semantic(true).surfaces.overlay) > 0,
        "brightfield-shot --theme dark with Preferences open must paint dark overlay pixels"
    );
    let full = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(image.width() as f32, image.height() as f32),
    );
    assert!(
        mean_luminance_in_rect(&image, full) < 0.15,
        "brightfield-shot --theme dark frame must be dark overall"
    );
}

/// Clicking System / Light / Dark in Preferences switches the active mode,
/// emits matching `ViewportCommand::SetTheme` commands for the native window,
/// persists to `preferences.json` without clobbering other keys, and tracks
/// live OS appearance changes when set to `System`.
#[test]
fn preferences_appearance_switches_mode_emits_viewport_theme_and_persists() {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let (config, protocols) = hermetic_prefs_env("prefs_switch");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &config);
    std::env::set_var(
        brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
        &protocols,
    );

    let prefs_file = config.join(brightfield_shell::protocols_dir::PREFERENCES_FILE);
    std::fs::write(&prefs_file, r#"{"protocols_dir":"/tmp/kept"}"#).expect("seed prefs");

    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .with_appearance(Appearance::System)
        .persisting_appearance();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let screen = egui::vec2(1280.0, 800.0);

    let sent_themes = |out: &egui::FullOutput| -> Vec<egui::SystemTheme> {
        out.viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|vp| {
                vp.commands
                    .iter()
                    .filter_map(|cmd| match cmd {
                        egui::ViewportCommand::SetTheme(theme) => Some(*theme),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    // Frame 1: host OS reports Dark Mode -> adopts Dark and sets native window
    // to follow SystemDefault.
    let out1 =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(app.appearance(), Appearance::System);
    assert_eq!(app.mode(), Mode::Dark);
    assert_eq!(ctx.theme(), egui::Theme::Dark);
    assert_eq!(sent_themes(&out1), vec![egui::SystemTheme::SystemDefault]);

    // Open Preferences via Cmd+,.
    let _ = run_frame_with_system_theme(
        &ctx,
        &mut app,
        screen,
        vec![press(egui::Key::Comma, command())],
        Some(egui::Theme::Dark),
    );
    let open_out =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(app.open_overlay(), Some("preferences"));

    let click_option = |ctx: &egui::Context,
                        app: &mut MeridianApp,
                        tree: &egui::accesskit::TreeUpdate,
                        label: &str,
                        os_theme: egui::Theme|
     -> (egui::FullOutput, egui::FullOutput) {
        let (pos, _) =
            find_radio_center(tree, label).unwrap_or_else(|| panic!("missing radio {label}"));
        let events = vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let click_out = run_frame_with_system_theme(ctx, app, screen, events, Some(os_theme));
        let next_out = run_frame_with_system_theme(ctx, app, screen, Vec::new(), Some(os_theme));
        (click_out, next_out)
    };

    // Switch to Light while OS is Dark.
    let tree = open_out
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accesskit tree");
    let (click_light, after_light) = click_option(&ctx, &mut app, tree, "Light", egui::Theme::Dark);
    assert_eq!(app.appearance(), Appearance::Light);
    assert_eq!(app.mode(), Mode::Light);
    assert_eq!(ctx.theme(), egui::Theme::Light);
    assert!(
        sent_themes(&click_light).contains(&egui::SystemTheme::Light)
            || sent_themes(&after_light).contains(&egui::SystemTheme::Light),
        "switching to Light must emit ViewportCommand::SetTheme(Light)"
    );
    assert_eq!(appearance::load_from(&prefs_file), Appearance::Light);
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&prefs_file).expect("read prefs"))
            .expect("json");
    assert_eq!(raw["protocols_dir"], "/tmp/kept");

    // Switch to Dark while OS is Light.
    let tree = after_light
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accesskit tree");
    let (click_dark, after_dark) = click_option(&ctx, &mut app, tree, "Dark", egui::Theme::Light);
    assert_eq!(app.appearance(), Appearance::Dark);
    assert_eq!(app.mode(), Mode::Dark);
    assert_eq!(ctx.theme(), egui::Theme::Dark);
    assert!(
        sent_themes(&click_dark).contains(&egui::SystemTheme::Dark)
            || sent_themes(&after_dark).contains(&egui::SystemTheme::Dark),
        "switching to Dark must emit ViewportCommand::SetTheme(Dark)"
    );
    assert_eq!(appearance::load_from(&prefs_file), Appearance::Dark);

    // Switch back to System while OS reports Dark -> adopts Dark and resets
    // native window to SystemDefault.
    let tree = after_dark
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accesskit tree");
    let (click_sys, after_sys) = click_option(&ctx, &mut app, tree, "System", egui::Theme::Dark);
    assert_eq!(app.appearance(), Appearance::System);
    assert_eq!(app.mode(), Mode::Dark);
    assert_eq!(ctx.theme(), egui::Theme::Dark);
    assert!(
        sent_themes(&click_sys).contains(&egui::SystemTheme::SystemDefault)
            || sent_themes(&after_sys).contains(&egui::SystemTheme::SystemDefault),
        "switching to System must emit ViewportCommand::SetTheme(SystemDefault)"
    );
    assert_eq!(appearance::load_from(&prefs_file), Appearance::System);

    // Close Preferences and verify live OS toggle (Dark -> Light -> Dark)
    // updates the window automatically while set to System.
    let _ = run_frame_with_system_theme(
        &ctx,
        &mut app,
        screen,
        vec![press(egui::Key::Escape, egui::Modifiers::NONE)],
        Some(egui::Theme::Light),
    );
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Light));
    assert_eq!(
        app.mode(),
        Mode::Light,
        "System must follow live OS switch to Light"
    );
    assert_eq!(ctx.theme(), egui::Theme::Light);

    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(
        app.mode(),
        Mode::Dark,
        "System must follow live OS switch back to Dark"
    );
    assert_eq!(ctx.theme(), egui::Theme::Dark);
}

/// Returning from an explicit `Light` or `Dark` override back to `System`
/// after the host OS appearance changed while overridden adopts the fresh OS
/// reading immediately, even when `ctx.system_theme()` stays stale because
/// `winit` emitted no `ThemeChanged` event.
#[test]
fn returning_to_system_after_os_changed_under_override_adopts_fresh_os_mode() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    let os_is_dark = Arc::new(AtomicBool::new(true));
    let reader_calls = Arc::new(AtomicUsize::new(0));
    let reader_flag = Arc::clone(&os_is_dark);
    let reader_count = Arc::clone(&reader_calls);

    let mut app = MeridianApp::headless(Boot::empty(), Mode::Dark)
        .with_appearance(Appearance::System)
        .with_initial_system_mode(Some(Mode::Dark))
        .with_system_mode_reader(move || {
            reader_count.fetch_add(1, Ordering::SeqCst);
            Some(if reader_flag.load(Ordering::SeqCst) {
                Mode::Dark
            } else {
                Mode::Light
            })
        });
    let ctx = egui::Context::default();
    let screen = egui::vec2(1280.0, 800.0);

    // 1. Start in System with OS Dark Mode: normal steady-state frames do not
    // poll the direct OS reader.
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(app.mode(), Mode::Dark);
    assert_eq!(
        reader_calls.load(Ordering::SeqCst),
        0,
        "steady-state System frames should not poll the OS defaults reader"
    );

    // 2. User overrides Appearance to Light in Preferences.
    app.perform_preferences_action(
        &ctx,
        brightfield_shell::preferences::PreferencesAction::SetAppearance(Appearance::Light),
    );
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(app.appearance(), Appearance::Light);
    assert_eq!(app.mode(), Mode::Light);

    // 3. OS switches to Light (for example Auto at sunrise), while
    // `ctx.system_theme()` stays stale at `Some(Theme::Dark)` because the
    // window carried a custom Light appearance.
    os_is_dark.store(false, Ordering::SeqCst);

    // 4. User returns to System: adopt Light from the fresh OS reader instead
    // of snapping back to stale Dark.
    app.perform_preferences_action(
        &ctx,
        brightfield_shell::preferences::PreferencesAction::SetAppearance(Appearance::System),
    );
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(app.appearance(), Appearance::System);
    assert_eq!(
        app.mode(),
        Mode::Light,
        "returning to System must adopt the fresh OS appearance even when ctx.system_theme() is stale"
    );
    assert_eq!(ctx.theme(), egui::Theme::Light);

    // 5. Later (for example at sunset), the OS switches back to Dark while
    // `ctx.system_theme()` was still frozen at `Some(Theme::Dark)` with no
    // intermediate Light frame. The window must immediately follow back to Dark,
    // and once `ctx.system_theme()` agrees, stop polling the OS reader.
    os_is_dark.store(true, Ordering::SeqCst);
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(
        app.mode(),
        Mode::Dark,
        "System must adopt the subsequent OS switch back to Dark without needing an intermediate ctx.system_theme() change"
    );
    assert_eq!(ctx.theme(), egui::Theme::Dark);

    let calls_after_sync = reader_calls.load(Ordering::SeqCst);
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(
        reader_calls.load(Ordering::SeqCst),
        calls_after_sync,
        "once ctx.system_theme() agrees with the OS reader, steady-state frames must stop polling"
    );

    // 6. A fresh `ThemeChanged` on `ctx.system_theme()` is adopted immediately
    // even if the OS defaults reader has not caught up yet.
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Light));
    assert_eq!(
        app.mode(),
        Mode::Light,
        "fresh ctx.system_theme() transitions must be adopted immediately"
    );
    assert_eq!(ctx.theme(), egui::Theme::Light);
}

/// Without a direct OS reader (Linux, Windows, or headless windows), starting
/// in an explicit `Light` override while the OS reports Dark and then choosing
/// `System` in Preferences adopts Dark from `ctx.system_theme()`.
#[test]
fn switching_from_initial_light_override_to_system_without_os_reader_adopts_ctx_theme() {
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
    let ctx = egui::Context::default();
    let screen = egui::vec2(1280.0, 800.0);

    // Launched in explicit Light override while host OS reports Dark.
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(app.appearance(), Appearance::Light);
    assert_eq!(app.mode(), Mode::Light);

    // Choose System in Preferences with no direct OS reader attached.
    app.perform_preferences_action(
        &ctx,
        brightfield_shell::preferences::PreferencesAction::SetAppearance(Appearance::System),
    );
    let _ =
        run_frame_with_system_theme(&ctx, &mut app, screen, Vec::new(), Some(egui::Theme::Dark));
    assert_eq!(app.appearance(), Appearance::System);
    assert_eq!(
        app.mode(),
        Mode::Dark,
        "choosing System without a direct OS reader must adopt ctx.system_theme()"
    );
    assert_eq!(ctx.theme(), egui::Theme::Dark);
}

/// macOS window-theme and bundle integration check:
/// - `packaging/Info.plist` must not opt out of Dark Mode via
///   `NSRequiresAquaSystemAppearance = true`.
/// - On macOS, `appearance::system_mode()` must match the live
///   `defaults read -g AppleInterfaceStyle` setting.
#[test]
fn macos_window_theme_and_bundle_integration() {
    let plist_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/Info.plist");
    let plist = plist::Value::from_file(&plist_path).expect("parse packaging/Info.plist");
    let dict = plist.as_dictionary().expect("Info.plist dictionary");
    assert_ne!(
        dict.get("NSRequiresAquaSystemAppearance")
            .and_then(plist::Value::as_boolean),
        Some(true),
        "packaging/Info.plist must not force Light Mode via NSRequiresAquaSystemAppearance"
    );

    assert_eq!(
        Appearance::System.viewport_theme(),
        egui::SystemTheme::SystemDefault
    );
    assert_eq!(Appearance::Light.viewport_theme(), egui::SystemTheme::Light);
    assert_eq!(Appearance::Dark.viewport_theme(), egui::SystemTheme::Dark);

    #[cfg(target_os = "macos")]
    {
        let output = Command::new("defaults")
            .args(["read", "-g", appearance::APPLE_INTERFACE_STYLE_KEY])
            .output()
            .expect("invoke defaults read -g AppleInterfaceStyle");
        let expected = if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            appearance::parse_apple_interface_style(Some(stdout.trim()))
        } else {
            Mode::Light
        };
        assert_eq!(
            appearance::system_mode(),
            Some(expected),
            "appearance::system_mode() must agree with macOS AppleInterfaceStyle"
        );
    }
}

/// A dark-mode start composes its first chart scene once, directly in dark,
/// rather than composing once in light during `Boot` and recomposing on the
/// first frame via `ChartDoc::set_mode`.
#[test]
fn dark_start_composes_first_chart_scene_once_in_dark() {
    use brightfield_protocol::layout::Flow;

    let housing = own_housing_copy("dark_start_single_compose");
    let housing_str = housing.to_str().expect("utf-8 housing path");
    let bars_spec = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/bars.yaml");
    let bars_str = bars_spec.to_str().expect("utf-8 bars spec path");

    // 1. Data-file dark boot (`Boot::data_file_in_mode` and `startup::opening_boot_in_mode`):
    //    one composition in Dark; `ChartDoc::set_mode(Mode::Dark)` is a no-op.
    let boot = Boot::data_file_in_mode(housing_str, Mode::Dark).expect("dark data_file boot");
    assert_eq!(boot.composed.mode, Mode::Dark);
    let live = boot
        .live
        .as_ref()
        .expect("data_file boot carries a live dashboard");
    assert_eq!(live.mode(), Mode::Dark);
    assert_eq!(
        live.composes(),
        1,
        "Boot::data_file_in_mode must compose once"
    );

    let mut dark_data_app = MeridianApp::headless(boot, Mode::Dark)
        .with_appearance(Appearance::System)
        .with_initial_system_mode(Some(Mode::Dark));
    assert!(
        !dark_data_app.chart_doc_mut().set_mode(Mode::Dark),
        "first-frame set_mode(Dark) must not recompose a dark-booted data file"
    );
    assert_eq!(
        dark_data_app
            .chart_doc()
            .live_dashboard()
            .expect("live dashboard")
            .composes(),
        1,
        "data-file dark start must remain at one composition after set_mode(Dark)"
    );

    let startup_data_boot = brightfield_shell::startup::opening_boot_in_mode(
        Some(housing_str),
        None,
        Flow::Vertical,
        None,
        Mode::Dark,
    )
    .expect("startup dark data_file boot");
    assert_eq!(startup_data_boot.composed.mode, Mode::Dark);
    assert_eq!(
        startup_data_boot
            .live
            .as_ref()
            .expect("live dashboard")
            .composes(),
        1
    );

    // 2. Chart-spec dark boot (`Boot::open_sampled_in_mode` and
    //    `startup::opening_boot_in_mode`): one composition in Dark, and the
    //    first full window frame performs the exact same number of compositions
    //    as a Light start (no extra `set_mode` re-composition), whereas a
    //    Light-booted document in a Dark window pays one extra composition.
    let spec_dark_boot =
        Boot::open_sampled_in_mode(bars_str, Flow::Vertical, None, None, Mode::Dark)
            .expect("dark chart spec boot");
    assert_eq!(spec_dark_boot.composed.mode, Mode::Dark);
    assert_eq!(
        spec_dark_boot
            .live
            .as_ref()
            .expect("live dashboard")
            .composes(),
        1,
        "Boot::open_sampled_in_mode must compose once"
    );
    let size = spec_dark_boot.window_size();
    let screen = egui::vec2(size.0, size.1);

    let mut dark_spec_app = MeridianApp::headless(spec_dark_boot, Mode::Dark)
        .with_appearance(Appearance::System)
        .with_initial_system_mode(Some(Mode::Dark));
    assert!(
        !dark_spec_app.chart_doc_mut().set_mode(Mode::Dark),
        "first-frame set_mode(Dark) must not recompose a dark-booted chart spec"
    );
    assert_eq!(
        dark_spec_app
            .chart_doc()
            .live_dashboard()
            .expect("live dashboard")
            .composes(),
        1
    );
    let dark_ctx = egui::Context::default();
    let _ = run_frame_with_system_theme(
        &dark_ctx,
        &mut dark_spec_app,
        screen,
        Vec::new(),
        Some(egui::Theme::Dark),
    );
    assert_eq!(dark_spec_app.mode(), Mode::Dark);
    assert_eq!(dark_spec_app.chart_doc().composed.mode, Mode::Dark);
    let dark_frame_composes = dark_spec_app
        .chart_doc()
        .live_dashboard()
        .expect("live dashboard")
        .composes();

    let spec_light_boot =
        Boot::open_sampled_in_mode(bars_str, Flow::Vertical, None, None, Mode::Light)
            .expect("light chart spec boot");
    let mut light_spec_app = MeridianApp::headless(spec_light_boot, Mode::Light);
    let light_ctx = egui::Context::default();
    let _ = run_frame_with_system_theme(
        &light_ctx,
        &mut light_spec_app,
        screen,
        Vec::new(),
        Some(egui::Theme::Light),
    );
    let light_frame_composes = light_spec_app
        .chart_doc()
        .live_dashboard()
        .expect("live dashboard")
        .composes();
    assert_eq!(
        dark_frame_composes, light_frame_composes,
        "dark start must not perform an extra composition relative to a light start"
    );

    // Control check: a document booted in Light and handed to a Dark window
    // still self-heals via `ChartDoc::set_mode`, paying one extra composition.
    let legacy_light_boot =
        Boot::open_sampled(bars_str, Flow::Vertical, None, None).expect("light boot");
    let mut mismatched_app = MeridianApp::headless(legacy_light_boot, Mode::Dark);
    let mismatched_ctx = egui::Context::default();
    let _ = run_frame_with_system_theme(
        &mismatched_ctx,
        &mut mismatched_app,
        screen,
        Vec::new(),
        Some(egui::Theme::Dark),
    );
    assert_eq!(mismatched_app.chart_doc().composed.mode, Mode::Dark);
    assert_eq!(
        mismatched_app
            .chart_doc()
            .live_dashboard()
            .expect("live dashboard")
            .composes(),
        dark_frame_composes + 1,
        "a mismatched Light boot in a Dark window must pay exactly one extra composition"
    );

    // 3. Shipped chart start dark boot (`Boot::start_in_mode` and
    //    `startup::opening_boot_in_mode`).
    let start_boot = brightfield_shell::startup::opening_boot_in_mode(
        None,
        Some(brightfield_shell::starts::DASHBOARD),
        Flow::Vertical,
        None,
        Mode::Dark,
    )
    .expect("dark shipped start boot");
    assert_eq!(start_boot.composed.mode, Mode::Dark);
    assert_eq!(
        start_boot.live.as_ref().expect("live dashboard").composes(),
        1,
        "shipped chart start dark boot must compose once"
    );

    // 4. Opening a data file inside an already-dark window composes once in Dark.
    let mut open_app = MeridianApp::headless(Boot::empty(), Mode::Dark);
    let open_ctx = egui::Context::default();
    open_app.open_data_file(&open_ctx, housing_str);
    assert_eq!(open_app.chart_doc().composed.mode, Mode::Dark);
    assert_eq!(
        open_app
            .chart_doc()
            .live_dashboard()
            .expect("live dashboard")
            .composes(),
        1,
        "open_data_file in a dark window must compose once in Dark"
    );
    assert!(!open_app.chart_doc_mut().set_mode(Mode::Dark));
}

/// `brightfield-shot --theme dark --vello-only` writes `boot.composed` directly
/// without running an egui frame, so dark mode must reach `Boot::open_sampled_in_mode`.
#[test]
fn brightfield_shot_vello_only_dark_composes_in_dark_mode() {
    let bars_spec = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/bars.yaml");
    let out = scratch("brightfield_shot_vello_only_dark");
    let status = Command::new(env!("CARGO_BIN_EXE_brightfield-shot"))
        .args([
            "--spec",
            bars_spec.to_str().expect("utf-8 bars spec"),
            "--theme",
            "dark",
            "--scale",
            "1",
            "--vello-only",
            "--out",
            out.to_str().expect("utf-8 out"),
        ])
        .status()
        .expect("run brightfield-shot --vello-only");
    assert!(
        status.success(),
        "brightfield-shot --theme dark --vello-only failed: {status}"
    );

    let image = image::open(&out)
        .expect("read vello-only dark PNG")
        .to_rgba8();
    assert_eq!(
        pixels_of(&image, INK_LIGHT.surface),
        0,
        "vello-only dark capture must contain zero light chart surface pixels"
    );
    assert!(
        pixels_of(&image, INK_DARK.surface) > 0,
        "vello-only dark capture must contain dark chart surface pixels"
    );
}

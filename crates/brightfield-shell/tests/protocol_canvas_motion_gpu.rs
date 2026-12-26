//! GPU-backed verification for Protocol canvas idle motion and the optional
//! ambient background layer:
//!
//! 1. The Vello node texture is cached without a time term and is never
//!    re-encoded across animation frames, with or without the ambient field.
//! 2. Rendered canvas pixels move across timestamps while focused, differ when
//!    the ambient field is enabled behind the transparent graph layer, and hold
//!    byte-identical when reduced motion stops both.

use std::path::PathBuf;

use brightfield_protocol::layout::Flow;
use brightfield_shell::capture::{capture_png_prepared, WindowCapture};
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::load_protocol_offline;
use brightfield_shell::window::Boot;

fn edgar_boot() -> Boot {
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = load_protocol_offline(spec.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    Boot::protocol(inputs, Flow::Vertical, None)
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("protocol_canvas_motion_gpu");
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir.join(format!("{name}.png"))
}

fn capture_at_time(
    mode: Mode,
    name: &str,
    ambient_field: bool,
    reduce_motion: bool,
    time_secs: f64,
) -> image::RgbaImage {
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let out = scratch(name);
    capture_png_prepared(
        WindowCapture {
            boot: edgar_boot(),
            layout: brightfield_shell::startup::default_layout(),
            mode,
            scale: 1.0,
            size: (1280.0, 960.0),
            out: &out,
            script: Vec::new(),
        },
        |app| {
            app.set_ambient_field(ambient_field);
            app.set_reduce_motion_override(Some(reduce_motion));
            app.set_canvas_motion_time(Some(time_secs));
        },
    )
    .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    image::open(&out)
        .unwrap_or_else(|e| panic!("open {name}: {e}"))
        .to_rgba8()
}

/// Advancing the motion clock never re-encodes the cached Vello node texture,
/// whether the ambient field is off or on (toggling the preference itself
/// re-encodes exactly once to switch between opaque and transparent canvas
/// backdrops).
#[test]
fn animating_dots_and_ambient_field_never_re_encodes_node_texture() {
    let mut presents_off = 0u64;
    let mut presents_on = 0u64;
    let out = scratch("cache_key_invariance");
    // Drive 6 frames with ambient off, then toggle ambient on via script-free
    // capture verification using `capture_png_prepared` + direct multi-frame
    // assertions. Here we verify across two captures and also drive an
    // offscreen GPU host directly across 10 timestamps.
    let _ = capture_png_prepared(
        WindowCapture {
            boot: edgar_boot(),
            layout: brightfield_shell::startup::default_layout(),
            mode: Mode::Light,
            scale: 1.0,
            size: (1280.0, 960.0),
            out: &out,
            script: vec![Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        },
        |app| {
            app.set_ambient_field(false);
            app.set_reduce_motion_override(Some(false));
        },
    )
    .expect("capture off");

    // Verify directly with a real GPU `EguiCanvasHost` that `present_count`
    // stays constant as `time` advances across multiple frames with ambient
    // off and then with ambient on.
    let instance = vello::wgpu::Instance::default();
    let adapter = pollster::block_on(
        instance.request_adapter(&vello::wgpu::RequestAdapterOptions::default()),
    )
    .expect("wgpu adapter");
    let (device, queue) =
        pollster::block_on(adapter.request_device(&vello::wgpu::DeviceDescriptor {
            label: Some("motion-cache-test"),
            required_limits: brightfield_render::vello_renderer::device_limits(&adapter),
            ..Default::default()
        }))
        .expect("wgpu device");
    let egui_renderer = std::sync::Arc::new(egui::mutex::RwLock::new(egui_wgpu::Renderer::new(
        &device,
        vello::wgpu::TextureFormat::Rgba8Unorm,
        egui_wgpu::RendererOptions::default(),
    )));
    let vello_a = brightfield_render::vello_renderer::VelloRenderer::from_shared(
        device.clone(),
        queue.clone(),
    );
    let vello_b = brightfield_render::vello_renderer::VelloRenderer::from_shared(
        device.clone(),
        queue.clone(),
    );
    let chart_host = brightfield_shell::canvas::EguiCanvasHost::new(
        device.clone(),
        queue.clone(),
        vello_a,
        egui_renderer.clone(),
    );
    let protocol_host =
        brightfield_shell::canvas::EguiCanvasHost::new(device, queue, vello_b, egui_renderer);
    let mut app = brightfield_shell::window::MeridianApp::new(
        edgar_boot(),
        chart_host,
        protocol_host,
        Mode::Light,
    );
    app.set_reduce_motion_override(Some(false));
    let ctx = egui::Context::default();
    let run_at = |ctx: &egui::Context, app: &mut brightfield_shell::window::MeridianApp, t: f64| {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 960.0),
            )),
            focused: true,
            time: Some(t),
            ..Default::default()
        };
        let id = raw.viewport_id;
        raw.viewports.entry(id).or_default().focused = Some(true);
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };

    // Frame 0 + 5 animated frames with ambient off: node texture encodes once.
    for step in 0..6 {
        run_at(&ctx, &mut app, step as f64 * 0.5);
        if step == 1 {
            presents_off = app.protocol_canvas_present_count();
        }
    }
    assert_eq!(
        presents_off, 1,
        "first paint should encode node texture once"
    );
    assert_eq!(
        app.protocol_canvas_present_count(),
        presents_off,
        "advancing edge-dot time must never re-encode the cached node texture"
    );

    // Enable ambient field: switches node texture to transparent once, then
    // never re-encodes across subsequent animated frames.
    app.set_ambient_field(true);
    for step in 0..6 {
        run_at(&ctx, &mut app, 10.0 + step as f64 * 0.5);
        if step == 0 {
            presents_on = app.protocol_canvas_present_count();
        }
    }
    assert_eq!(
        presents_on,
        presents_off + 1,
        "toggling ambient field should re-encode the node texture exactly once"
    );
    assert_eq!(
        app.protocol_canvas_present_count(),
        presents_on,
        "animating ambient field must never re-encode the cached node texture"
    );
    assert!(app.canvas_flow_dots_drawn() > 0);
    assert!(app.canvas_ambient_segments_drawn() > 0);
}

/// End-to-end GPU pixel verification across both themes:
/// - Moving edge dots change pixels across timestamps while focused.
/// - Turning on the ambient field paints visibly behind the graph and evolves
///   across timestamps.
/// - Reduced motion freezes both layers (byte-identical across timestamps) and
///   removes moving edge dots, leaving the static arrowheads as the still frame.
#[test]
fn idle_dots_ambient_field_and_reduced_motion_render_as_specified_in_both_themes() {
    for (mode, tag) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
        let dots_t0 = capture_at_time(mode, &format!("dots_{tag}_t0"), false, false, 0.0);
        let dots_t1 = capture_at_time(mode, &format!("dots_{tag}_t1"), false, false, 1.0);
        assert_ne!(
            dots_t0.as_raw(),
            dots_t1.as_raw(),
            "{tag}: edge flow dots must advance pixels between t=0s and t=1s"
        );

        let still_t0 = capture_at_time(mode, &format!("still_{tag}_t0"), false, true, 0.0);
        let still_t1 = capture_at_time(mode, &format!("still_{tag}_t1"), false, true, 3.0);
        assert_eq!(
            still_t0.as_raw(),
            still_t1.as_raw(),
            "{tag}: reduced motion with ambient off must be byte-identical across time"
        );
        assert_ne!(
            dots_t0.as_raw(),
            still_t0.as_raw(),
            "{tag}: focused idle canvas with dots must differ from reduced-motion still frame"
        );

        let ambient_t0 = capture_at_time(mode, &format!("ambient_{tag}_t0"), true, false, 0.0);
        let ambient_t1 = capture_at_time(mode, &format!("ambient_{tag}_t1"), true, false, 4.0);
        assert_ne!(
            ambient_t0.as_raw(),
            dots_t0.as_raw(),
            "{tag}: enabling ambient field must visibly paint behind the graph"
        );
        assert_ne!(
            ambient_t0.as_raw(),
            ambient_t1.as_raw(),
            "{tag}: ambient field must evolve between t=0s and t=4s"
        );

        let ambient_still_t0 =
            capture_at_time(mode, &format!("ambient_still_{tag}_t0"), true, true, 0.0);
        let ambient_still_t1 =
            capture_at_time(mode, &format!("ambient_still_{tag}_t1"), true, true, 4.0);
        assert_eq!(
            ambient_still_t0.as_raw(),
            ambient_still_t1.as_raw(),
            "{tag}: reduced motion with ambient on must hold a static snapshot across time"
        );

        if let Ok(out_dir) = std::env::var("BRIGHTFIELD_MOTION_RENDER_DIR") {
            let dir = PathBuf::from(out_dir);
            std::fs::create_dir_all(&dir).expect("render out dir");
            let gap = 12u32;
            let w = still_t0.width();
            let h = still_t0.height();
            let mut strip = image::RgbaImage::from_pixel(
                w * 3 + gap * 2,
                h,
                image::Rgba([0x80, 0x80, 0x80, 0xff]),
            );
            image::imageops::overlay(&mut strip, &still_t0, 0, 0);
            image::imageops::overlay(&mut strip, &dots_t0, i64::from(w + gap), 0);
            image::imageops::overlay(&mut strip, &ambient_t0, i64::from((w + gap) * 2), 0);
            strip
                .save(dir.join(format!("side_by_side_{tag}.png")))
                .expect("save side-by-side strip");
            dots_t0
                .save(dir.join(format!("idle_dots_{tag}.png")))
                .expect("save idle dots");
            ambient_t0
                .save(dir.join(format!("ambient_field_{tag}.png")))
                .expect("save ambient field");
        }
    }
}

//! Headless real-UI capture (Tier-2): boot the real shell on egui, render the
//! full window through `egui_wgpu` into an offscreen wgpu texture, read it back,
//! write a PNG.
//!
//! This is the loop the gpui host never had: no display server, no window — the
//! same [`crate::window::MeridianApp`] that runs live is driven by a synthetic
//! [`egui::RawInput`] and rendered by egui's real wgpu backend, so the PNG is
//! the actual UI, Vello canvas included, not a Vello-only composite.

use std::path::Path;
use std::sync::Arc;

use brightfield_render::vello_renderer::{device_limits, VelloRenderer};
use vello::wgpu;

use crate::canvas::SharedEguiRenderer;
use crate::design::Mode;
use crate::pipeline::Composed;
use crate::protocol::host_on_device;
use crate::window::{Boot, MeridianApp};

/// The device pixel ratio a capture runs at when nobody names one — what
/// `brightfield-shot` uses without `--scale`, and a HiDPI screen's ratio.
///
/// Declared beside the capture rather than inside the binary's argument parser
/// so a test can hold the capture path **at the setting the shipped default
/// actually uses**. It was a `2.0` literal in `brightfield-shot`'s parser and a
/// `1.0` literal in the test, and the gap between the two hid a capture defect
/// that bit at every scale except exactly 1.0: the test issued its certificate
/// at the one value where the bug did not fire. A shared constant is what makes
/// moving the default move the guard with it.
pub const DEFAULT_SCALE: f32 = 2.0;

/// Create a headless (surface-less) wgpu device on the default adapter.
///
/// Asks for [`device_limits`] — the adapter's real limits — so a capture and
/// the live window share one ceiling. A capture on the conservative default
/// limits would refuse scenes the window draws, or draw scenes the window
/// refuses, and either way the PNG would stop being evidence about the window.
///
/// # Errors
/// Returns a message if no adapter or device is available.
pub fn headless_device() -> Result<(wgpu::Device, wgpu::Queue), String> {
    brightfield_render::screen_lock::check_unlocked_allowing_sandbox("capture::headless_device")?;
    let instance = wgpu::Instance::default();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .map_err(|e| format!("no suitable GPU adapter: {e}"))?;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("brightfield-shot"),
        required_features: wgpu::Features::empty(),
        required_limits: device_limits(&adapter),
        memory_hints: wgpu::MemoryHints::default(),
        ..Default::default()
    }))
    .map_err(|e| format!("device creation failed: {e}"))
}

/// Render the window to `out` as a PNG at `scale` device pixels per logical
/// point, optionally applying one scripted frame of events per entry in
/// `script`. Returns the device pixel dimensions written.
///
/// **One entry point for both documents.** It used to be two — `capture_png`
/// over the chart shell and `capture_protocol_png` over the protocol shell —
/// and those two functions were two of the four places the old fork was
/// load-bearing: each constructed a different shell, read a different
/// `window_size`, and could only ever photograph the surface it was named
/// after. [`Boot`] carries both documents' contents and derives which one the
/// canvas holds, so what used to be the choice of function is now the
/// contents.
///
/// The window is sized from the boot's content, which is the right answer for
/// every boot that *has* content and a wrong one for [`Boot::empty`] — an
/// empty boot's content self-measures a few tens of points, and a capture at
/// that size photographs a sliver of top bar and calls it the front door. A
/// capture of the empty window goes through [`capture_png_at`] with the size
/// said out loud.
///
/// # Errors
/// Returns a message on GPU, encode, or file-write failure.
pub fn capture_png(
    boot: Boot,
    mode: Mode,
    scale: f32,
    out: &Path,
    script: Vec<Vec<egui::Event>>,
) -> Result<(u32, u32), String> {
    let size = boot.window_size();
    capture_png_at(boot, mode, scale, size, out, script)
}

/// [`capture_png`] at an explicit logical window size, instead of the size the
/// boot's content asks for.
///
/// For a caller that names the window itself, as `brightfield-shot --size` and
/// the pixel baselines of a fixed window do, and for a boot with no content to
/// derive a size from: [`Boot::empty`], whose window is the front door. The live
/// binary answers that case from the saved geometry or
/// [`WindowGeometry`](brightfield_workbench::WindowGeometry)'s default — see
/// [`Boot::is_empty`] — and a capture has neither, so the size is a parameter
/// rather than a guess.
///
/// # Errors
/// As [`capture_png`].
pub fn capture_png_at(
    boot: Boot,
    mode: Mode,
    scale: f32,
    size: (f32, f32),
    out: &Path,
    script: Vec<Vec<egui::Event>>,
) -> Result<(u32, u32), String> {
    capture_png_at_with_layout(WindowCapture {
        boot,
        layout: crate::startup::default_layout(),
        mode,
        scale,
        size,
        out,
        script,
    })
}

/// Window, layout, theme, resolution, destination, and scripted events for a
/// headless PNG capture.
pub struct WindowCapture<'a> {
    /// Document boot payload to open in the window.
    pub boot: Boot,
    /// Saved workbench layout handed to [`MeridianApp::with_layout`].
    pub layout: brightfield_workbench::SavedLayout,
    /// Light or dark theme mode.
    pub mode: Mode,
    /// Device pixels per logical point.
    pub scale: f32,
    /// Logical window size `(width, height)` in points.
    pub size: (f32, f32),
    /// Destination PNG path.
    pub out: &'a Path,
    /// Scripted input events, one entry per frame after the warm-up frame.
    pub script: Vec<Vec<egui::Event>>,
}

/// [`capture_png_at`] over a window arranged as [`WindowCapture::layout`] says,
/// instead of over the default arrangement.
///
/// The caller that needs this is the front door's **returning** state: the
/// door's two halves differ only in what the layout remembers, so
/// photographing the second one means handing in a layout that remembers
/// something. Everything else about the capture is identical, which is the
/// property that makes the pair of baselines comparable — a difference between
/// them is a difference the recents made.
///
/// Like [`MeridianApp::with_layout`], the layout is a parameter rather than
/// something this function reads: a capture that read the developer's real
/// `workspace-layout.json` would photograph their session.
///
/// # Errors
/// As [`capture_png`].
pub fn capture_png_at_with_layout(capture: WindowCapture<'_>) -> Result<(u32, u32), String> {
    capture_png_prepared(capture, |_| {})
}

/// [`capture_png_at_with_layout`] over a window `prepare` has been handed before
/// its first frame.
///
/// For a capture whose picture depends on something a [`Boot`] does not carry,
/// such as the store the Versions panel lists and the clock it words its times
/// by: a baseline of that panel is drawn under a store and a clock the test
/// owns, so it reads the same on every machine and on every day.
///
/// # Errors
/// As [`capture_png`].
pub fn capture_png_prepared(
    capture: WindowCapture<'_>,
    prepare: impl FnOnce(&mut MeridianApp),
) -> Result<(u32, u32), String> {
    capture_window(capture, None, prepare, |_| {}, |_| true)
}

/// [`capture_png_prepared`] with `after` handed the window once its script has
/// run, before the frames that settle it and the one photographed.
///
/// For a capture whose picture is reached by something a script of input
/// events cannot carry: a close request is the operating system's, raised in
/// the viewport's input and not as an event, so a baseline of the question it
/// opens drives the window's edits by the script and opens the question here,
/// through [`MeridianApp::ask_before_closing`], the entry the request reaches.
///
/// # Errors
/// As [`capture_png`].
pub fn capture_png_staged(
    capture: WindowCapture<'_>,
    prepare: impl FnOnce(&mut MeridianApp),
    after: impl FnOnce(&mut MeridianApp),
) -> Result<(u32, u32), String> {
    capture_window(capture, None, prepare, after, |_| true)
}

/// [`capture_png_staged`] with `ready` in place of `after`: it waits, after
/// each frame, until `ready` holds of the window before it draws the next
/// frame of the script or settles.
///
/// For a capture whose picture is reached through work the window does on a
/// worker: the read of a statement typed on the chart palette answers some
/// frames after the text was typed, and Cmd+Enter keeps the statement only
/// once it has, so a script that presses it on the frame after typing keeps
/// nothing. While `ready` is false the window is drawn with no input, a few
/// milliseconds apart, so what the worker sends back lands. Its clock stands
/// still over those frames, so a caret's blink in the picture does not depend
/// on how long the worker took. The capture panics after [`READY_PATIENCE`],
/// as it does past the settle frames' cap, rather than photograph a window
/// still waiting. `ready` is asked after the last frame too, so it can note
/// what that frame drew.
///
/// # Errors
/// As [`capture_png`].
///
/// # Panics
/// When `ready` does not hold within [`READY_PATIENCE`] of a frame.
pub fn capture_png_awaiting(
    capture: WindowCapture<'_>,
    prepare: impl FnOnce(&mut MeridianApp),
    ready: impl FnMut(&MeridianApp) -> bool,
) -> Result<(u32, u32), String> {
    capture_window(capture, None, prepare, |_| {}, ready)
}

/// [`capture_png_prepared`] feeding an explicit OS `system_theme` into the
/// captured frames' `RawInput`, so a test can verify
/// [`crate::appearance::Appearance::System`] adopts dark or light appearance
/// from the host OS end to end.
///
/// # Errors
/// As [`capture_png`].
pub fn capture_png_with_system_theme(
    capture: WindowCapture<'_>,
    system_theme: Option<egui::Theme>,
    prepare: impl FnOnce(&mut MeridianApp),
) -> Result<(u32, u32), String> {
    capture_window(capture, system_theme, prepare, |_| {}, |_| true)
}

/// How long [`capture_png_awaiting`] waits on one frame's `ready`.
pub const READY_PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

/// Borrowed headless egui/wgpu context and surface geometry shared by
/// [`run_ui_frames`], [`finish_capture`] and the clip ([`crate::clip`]).
pub(crate) struct CaptureHost<'a> {
    pub(crate) ctx: &'a egui::Context,
    pub(crate) egui_renderer: &'a SharedEguiRenderer,
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    pub(crate) screen: egui::Vec2,
    pub(crate) scale: f32,
    pub(crate) system_theme: Option<egui::Theme>,
}

/// The window's capture behind [`capture_png_staged`] and
/// [`capture_png_awaiting`]. `after` is counted in frames, so it is only
/// handed the window at the end of the script when `ready` never holds a
/// frame back, which is how the first of them calls this. The frames drawn
/// while the window waits on a plot's regions are not counted, since they are
/// no part of the script.
fn capture_window(
    capture: WindowCapture<'_>,
    system_theme: Option<egui::Theme>,
    prepare: impl FnOnce(&mut MeridianApp),
    after: impl FnOnce(&mut MeridianApp),
    mut ready: impl FnMut(&MeridianApp) -> bool,
) -> Result<(u32, u32), String> {
    let WindowCapture {
        boot,
        layout,
        mode,
        scale,
        size,
        out,
        script,
    } = capture;
    let (device, queue) = headless_device()?;
    let target_format = wgpu::TextureFormat::Rgba8Unorm;
    let egui_renderer = new_egui_renderer(&device, target_format);
    // One host per document, as the live window builds them: a document owns
    // the canvas it rasters into, and the two views' rasters are independent.
    let chart_host = host_on_device(device.clone(), queue.clone(), egui_renderer.clone());
    let protocol_host = host_on_device(device.clone(), queue.clone(), egui_renderer.clone());

    let (win_w, win_h) = size;
    let mut app = MeridianApp::with_layout(boot, layout, chart_host, protocol_host, mode);
    // The shelf band is authoring chrome: a picture of the dashboard derives
    // from the spec alone, so the capture draws none.
    app.set_shelf_band_drawn(false);
    // Keep captures hermetic against the host machine's Reduce motion setting
    // and pin the Protocol canvas flow-dot clock to `t = 0.0` so scripted vs
    // unscripted baseline guards compare identical dot positions; tests
    // exercising reduced motion or time evolution override these in `prepare`.
    app.set_reduce_motion_override(Some(false));
    app.set_canvas_motion_time(Some(0.0));
    prepare(&mut app);

    let ctx = egui::Context::default();
    let host = CaptureHost {
        ctx: &ctx,
        egui_renderer: &egui_renderer,
        device: &device,
        queue: &queue,
        screen: egui::vec2(win_w, win_h),
        scale,
        system_theme,
    };

    // The warm-up frame and the script's run first; `after` comes before the
    // frame that follows them, the first of the settle frames.
    let scripted = script.len() + 1;
    let mut drawn = 0usize;
    let mut after = Some(after);
    let held = std::cell::Cell::new(false);
    let mut waiting_on_regions = false;
    let full = run_ui_frames(&host, script, &held, |ui| {
        let regions_wait = waiting_on_regions;
        if !regions_wait {
            if drawn == scripted {
                if let Some(after) = after.take() {
                    after(&mut app);
                }
            }
            drawn += 1;
        }
        app.draw(ui);
        // Skip `ready` on discarded layout passes so stateful waiters run once
        // per completed frame rather than advancing twice on a single input.
        if ui.ctx().will_discard() {
            return;
        }
        // A plot's regions, the suggestion four-square's cell previews and the front
        // door's map arrive from workers some frames after they are first drawn, so the
        // capture waits for them as it waits on `ready`: otherwise the picture
        // would hold them or not by how fast the workers ran.
        let unready = !ready(&app);
        waiting_on_regions = !unready
            && (app.chart_doc().regions_pending()
                || app.chart_doc().pictures_pending()
                || app.four_square_pending()
                || app.front_door_map_awaited());
        held.set(unready || waiting_on_regions);
    });
    finish_capture(&host, full, app.mode(), target_format, out)
}

/// A headless `egui_wgpu` renderer with the shot's deterministic options
/// (dithering off, predictable filtering) so captures are stable across machines.
pub(crate) fn new_egui_renderer(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> SharedEguiRenderer {
    let r = egui_wgpu::Renderer::new(
        device,
        format,
        egui_wgpu::RendererOptions {
            msaa_samples: 1,
            depth_stencil_format: None,
            dithering: false,
            predictable_texture_filtering: true,
        },
    );
    Arc::new(egui::mutex::RwLock::new(r))
}

/// One capture frame's input: the window's logical rect, this frame's events,
/// and `scale` as the viewport's **`native_pixels_per_point`**.
///
/// The scale is carried here, on the input, rather than through
/// [`egui::Context::set_pixels_per_point`] — and that is a correctness
/// requirement, not a preference. `set_pixels_per_point` is a *zoom* control:
/// it defers to the start of the next pass, and when that pass begins egui
/// **replaces the caller's `screen_rect`** with the previous pass's content
/// rect divided by the zoom ratio (`Context::begin_pass`, the "bit hacky, but
/// is required to avoid jitter" branch). Before any pass has run there is no
/// previous content rect to divide, only `InputState`'s default. Measured, at
/// scale 2 on `examples/bars.yaml`: the first frame laid the whole window out
/// at 5000×5000 logical points, the dashboard reflowed into that box (composed
/// 640×480 → 3962×4904), and the next frame rastered the reflowed size onto a
/// 7924×9808 texture. A vello raster of that size comes back **uniform** — one
/// distinct colour over 7680×5760, at exit 0, measured through `--vello-only`
/// — so the PNG carried an empty chart pane and reported success. At exactly
/// 1.0 the setter is a no-op, nothing was ever clobbered, and the capture drew;
/// that is the whole of "every scale except 1.0".
///
/// `native_pixels_per_point` is plain input: egui multiplies it by the zoom
/// factor (left at 1.0) to get `pixels_per_point`, from the very first pass,
/// and never rewrites `screen_rect` over it. It is also what a HiDPI capture
/// means — the same field `egui-winit` fills from the window's scale factor —
/// so the capture and the live window now reach `pixels_per_point` the same
/// way.
pub(crate) fn frame_input(
    screen: egui::Vec2,
    scale: f32,
    events: Vec<egui::Event>,
    system_theme: Option<egui::Theme>,
) -> egui::RawInput {
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        events,
        system_theme,
        ..Default::default()
    };
    let id = raw.viewport_id;
    raw.viewports.entry(id).or_default().native_pixels_per_point = Some(scale);
    raw
}

/// The most settle frames a capture will run before giving up on the window
/// ever going quiet. At the 1/60 s `predicted_dt` egui advances its clock by
/// when [`frame_input`] hands it no `time`, this is four seconds of animation
/// — an order of magnitude past `Style::animation_time`, which the design
/// system sets to 120 ms. A capture that reaches it has found a window that
/// asks for a new frame forever, and [`run_ui_frames`] panics rather than
/// photographing whatever the last one happened to hold.
const MAX_SETTLE_FRAMES: usize = 240;

/// Whether `out` asks for another frame **immediately** — egui's way of saying
/// "what I just drew is not the final appearance".
///
/// `repaint_delay` is the shortest delay any viewport asked for; zero is the
/// value [`egui::Context::request_repaint`] writes, and `Duration::MAX` is what
/// a viewport that did not ask leaves it at.
fn wants_another_frame(out: &egui::FullOutput) -> bool {
    out.viewport_output
        .values()
        .any(|v| v.repaint_delay.is_zero())
}

/// Drive the window's draw through a warm-up frame (fonts atlas + layout
/// settle), the scripted frames (one per entry), and then settle frames until
/// the window stops asking for another — keeping the renderer's texture atlas
/// current each frame. The last frame run is the one captured. Returns its
/// [`egui::FullOutput`].
///
/// After any frame that leaves `held` set, the window is drawn again with no
/// input, a few milliseconds apart and with the clock stopped, until `draw`
/// clears it: the wait [`capture_png_awaiting`] asks for.
///
/// # Why settling is a loop and not one frame
///
/// It used to be one frame, and that is what made the committed modal
/// baselines pictures of an appearance the app does not reach. `egui::Area` —
/// which is what `egui::Modal`, and so a `meridian_egui::ModalLayer` overlay,
/// floats on — **fades in**. `Area::begin` reads how long the area has been
/// visible, remaps it over `Style::animation_time`, and calls
/// `ui.multiply_opacity` with the result, which scales the alpha of the shapes
/// in that layer together: the card's fill, its hairline, its shadow and the
/// modal's backdrop scrim. While the fade is unfinished it calls
/// `ctx.request_repaint()`.
///
/// A fixed frame list drops that request. One settle frame after the keystroke
/// that opens a modal is ~25 ms of egui clock against a 120 ms animation, so
/// the layer was photographed at roughly a third of its opacity: the opaque
/// overlay surface composited as a wash, the chart behind it read straight
/// through the command list, and the scrim dimmed the page by a fraction of
/// what the token asks for. The live window has no such stop — eframe honours
/// the repaint request, so by the time anyone looks the fade is over and the
/// card is opaque. **The product was right and the capture path was wrong**,
/// which is exactly the direction that is invisible to a golden.
///
/// Honouring the request settles a time-driven animation of any length rather
/// than this one, and it leaves an idle window on the same single settle frame
/// it had before — a capture with no animation in it is byte-identical to what
/// this ran previously. What it holds for the modal layer is measured by
/// `every_modal_card_is_opaque_over_whatever_it_covers` and
/// `every_modal_backdrop_is_exactly_the_scrim_token_over_the_page`, over the
/// overlays `every_modal_layer_the_shell_shows_is_covered` enumerates.
fn run_ui_frames(
    host: &CaptureHost<'_>,
    script: Vec<Vec<egui::Event>>,
    held: &std::cell::Cell<bool>,
    mut draw: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let CaptureHost {
        ctx,
        egui_renderer,
        device,
        queue,
        screen,
        scale,
        system_theme,
    } = *host;
    // A frame drawn while `held` is set keeps the clock where the frame
    // before it left it, so how long a worker takes does not move an
    // animation or a caret's blink in the picture.
    let mut one = |events: Vec<egui::Event>, frozen: bool| {
        let mut input = frame_input(screen, scale, events, system_theme);
        if frozen {
            input.time = Some(ctx.input(|i| i.time));
        }
        let out = ctx.run_ui(input, |ui| draw(ui));
        {
            let mut r = egui_renderer.write();
            for (id, delta) in &out.textures_delta.set {
                r.update_texture(device, queue, *id, delta);
            }
            for id in &out.textures_delta.free {
                r.free_texture(id);
            }
        }
        out
    };

    let mut frames: Vec<Vec<egui::Event>> = Vec::with_capacity(script.len() + 1);
    frames.push(Vec::new());
    frames.extend(script);
    // While `held` says the window is waiting on a worker, it is drawn again
    // with no input until it is not; those frames count toward neither the
    // script nor the settle frames.
    let wait_out =
        |mut out: egui::FullOutput,
         one: &mut dyn FnMut(Vec<egui::Event>, bool) -> egui::FullOutput| {
            let deadline = std::time::Instant::now() + READY_PATIENCE;
            while held.get() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the window was not ready after {READY_PATIENCE:?}"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
                out = one(Vec::new(), true);
            }
            out
        };
    for events in frames {
        // The warm-up and the script are driven for their effect on the
        // window, never captured: the frame that gets photographed is always a
        // settle frame below, so nothing here is read back.
        let out = one(events, false);
        drop(wait_out(out, &mut one));
    }

    for settled in 0..MAX_SETTLE_FRAMES {
        let out = one(Vec::new(), false);
        let out = wait_out(out, &mut one);
        if !wants_another_frame(&out) {
            return out;
        }
        assert!(
            settled + 1 < MAX_SETTLE_FRAMES,
            "the window still asked for an immediate repaint after \
             {MAX_SETTLE_FRAMES} settle frames, so no frame here is the \
             settled appearance. Find what calls request_repaint every frame \
             — an unfinished egui animation settles well inside this — rather \
             than raising the cap"
        );
    }
    unreachable!("the loop above returns or asserts on its last iteration")
}

/// Render the final frame ([`render_shapes`]) and write the PNG. Returns the
/// device pixel dimensions.
fn finish_capture(
    host: &CaptureHost<'_>,
    full: egui::FullOutput,
    mode: Mode,
    target_format: wgpu::TextureFormat,
    out: &Path,
) -> Result<(u32, u32), String> {
    let img = render_shapes(host, full.shapes, mode, target_format)?;
    img.save(out)
        .map_err(|e| format!("failed to write {}: {e}", out.display()))?;
    Ok(img.dimensions())
}

/// Tessellate + render one frame's shapes into an offscreen target on the page
/// tone and read it back.
pub(crate) fn render_shapes(
    host: &CaptureHost<'_>,
    shapes: Vec<egui::epaint::ClippedShape>,
    mode: Mode,
    target_format: wgpu::TextureFormat,
) -> Result<image::RgbaImage, String> {
    let CaptureHost {
        ctx,
        egui_renderer,
        device,
        queue,
        screen,
        scale,
        system_theme: _,
    } = *host;
    let clipped = ctx.tessellate(shapes, scale);
    let size_px = [
        ((screen.x * scale).round() as u32).max(1),
        ((screen.y * scale).round() as u32).max(1),
    ];
    let screen_desc = egui_wgpu::ScreenDescriptor {
        size_in_pixels: size_px,
        pixels_per_point: scale,
    };

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("brightfield-shot-target"),
        size: wgpu::Extent3d {
            width: size_px[0],
            height: size_px[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: target_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());

    // The window's own clear colour: the frame tone.
    let ground = meridian_design::semantic(mode.is_dark()).surfaces.frame;
    let clear = wgpu::Color {
        r: f64::from(ground.r),
        g: f64::from(ground.g),
        b: f64::from(ground.b),
        a: 1.0,
    };

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("brightfield-shot-encoder"),
    });
    let user_cmds = {
        let mut r = egui_renderer.write();
        r.update_buffers(device, queue, &mut encoder, &clipped, &screen_desc)
    };
    {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("brightfield-shot-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime();
        let r = egui_renderer.read();
        r.render(&mut pass, &clipped, &screen_desc);
    }
    queue.submit(
        user_cmds
            .into_iter()
            .chain(std::iter::once(encoder.finish())),
    );

    let pixels = read_texture(device, queue, &target, size_px[0], size_px[1]);
    image::RgbaImage::from_raw(size_px[0], size_px[1], pixels)
        .ok_or_else(|| "readback pixel buffer size mismatch".to_string())
}

/// Offscreen headless wgpu render loop shared by [`bench_frames`] and
/// [`bench_frames_until_settled`].
struct BenchFrameHost {
    device: wgpu::Device,
    queue: wgpu::Queue,
    egui_renderer: SharedEguiRenderer,
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Vec2,
    scale: f32,
    screen_desc: egui_wgpu::ScreenDescriptor,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    clear: wgpu::Color,
    clear_rgba: [u8; 4],
}

impl BenchFrameHost {
    fn new(boot: Boot, mode: Mode, scale: f32) -> Result<Self, String> {
        let size = boot.window_size();
        Self::new_at(boot, mode, scale, size, false)
    }

    fn new_at(
        boot: Boot,
        mode: Mode,
        scale: f32,
        size: (f32, f32),
        allow_readback: bool,
    ) -> Result<Self, String> {
        let (device, queue) = headless_device()?;
        let target_format = wgpu::TextureFormat::Rgba8Unorm;
        let egui_renderer = new_egui_renderer(&device, target_format);
        let chart_host = host_on_device(device.clone(), queue.clone(), egui_renderer.clone());
        let protocol_host = host_on_device(device.clone(), queue.clone(), egui_renderer.clone());

        let (win_w, win_h) = size;
        let app = MeridianApp::new(boot, chart_host, protocol_host, mode);
        let ctx = egui::Context::default();
        let screen = egui::vec2(win_w, win_h);
        let size_px = [
            ((win_w * scale).round() as u32).max(1),
            ((win_h * scale).round() as u32).max(1),
        ];
        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: size_px,
            pixels_per_point: scale,
        };
        let usage = if allow_readback {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("brightfield-bench-target"),
            size: wgpu::Extent3d {
                width: size_px[0],
                height: size_px[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: target_format,
            usage,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        // The window's own clear colour: the frame tone.
        let ground = meridian_design::semantic(mode.is_dark()).surfaces.frame;
        let clear = wgpu::Color {
            r: f64::from(ground.r),
            g: f64::from(ground.g),
            b: f64::from(ground.b),
            a: 1.0,
        };
        let to_u8 = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        let clear_rgba = [to_u8(ground.r), to_u8(ground.g), to_u8(ground.b), 255];
        Ok(Self {
            device,
            queue,
            egui_renderer,
            app,
            ctx,
            screen,
            scale,
            screen_desc,
            target,
            view,
            clear,
            clear_rgba,
        })
    }

    fn render_frame(
        &mut self,
        before_draw: impl FnOnce(&mut MeridianApp),
    ) -> Result<std::time::Duration, String> {
        self.render_frame_with_events(before_draw, Vec::new())
    }

    fn render_frame_with_events(
        &mut self,
        before_draw: impl FnOnce(&mut MeridianApp),
        events: Vec<egui::Event>,
    ) -> Result<std::time::Duration, String> {
        self.render_frame_sampled(before_draw, events, None)
            .map(|sample| sample.duration)
    }

    fn render_frame_sampled(
        &mut self,
        before_draw: impl FnOnce(&mut MeridianApp),
        events: Vec<egui::Event>,
        time_s: Option<f64>,
    ) -> Result<BenchFrameSample, String> {
        let started = std::time::Instant::now();
        before_draw(&mut self.app);

        let mut input = frame_input(self.screen, self.scale, events, None);
        if let Some(t) = time_s {
            input.time = Some(t);
        }
        let out = self.ctx.run_ui(input, |ui| self.app.draw(ui));
        let wants_immediate_repaint = wants_another_frame(&out);
        let repaint_delay = out
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(std::time::Duration::MAX);
        {
            let mut r = self.egui_renderer.write();
            for (id, delta) in &out.textures_delta.set {
                r.update_texture(&self.device, &self.queue, *id, delta);
            }
            for id in &out.textures_delta.free {
                r.free_texture(id);
            }
        }
        let clipped = self.ctx.tessellate(out.shapes, self.scale);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("brightfield-bench-encoder"),
            });
        let user_cmds = {
            let mut r = self.egui_renderer.write();
            r.update_buffers(
                &self.device,
                &self.queue,
                &mut encoder,
                &clipped,
                &self.screen_desc,
            )
        };
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("brightfield-bench-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(self.clear),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            let r = self.egui_renderer.read();
            r.render(&mut pass, &clipped, &self.screen_desc);
        }
        self.queue.submit(
            user_cmds
                .into_iter()
                .chain(std::iter::once(encoder.finish())),
        );
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| format!("GPU wait failed: {e:?}"))?;
        Ok(BenchFrameSample {
            duration: started.elapsed(),
            wants_immediate_repaint,
            repaint_delay,
        })
    }
}

/// Frame-by-frame timing and settle telemetry returned by
/// [`bench_frames_until_settled`].
#[derive(Debug, Clone)]
pub struct SettledFrameStats {
    /// Longest single frame duration observed from the trigger frame through
    /// settle, ms. Captures synchronous main-thread blocking separately from
    /// asynchronous worker completion.
    pub main_thread_stall_ms: f64,
    /// Wall-clock duration from immediately before `trigger` until
    /// `is_settled` returned `true` after a GPU-completed frame, ms.
    pub settle_ms: f64,
    /// Number of frames rendered from the trigger frame through settle
    /// (inclusive).
    pub frames_elapsed: usize,
    /// Per-frame GPU-completed durations from the trigger frame through settle.
    pub frame_durations: Vec<std::time::Duration>,
}

/// Run two warm-up frames, invoke `trigger(&mut app)` on the next frame, and
/// continue rendering full headless wgpu frames until `is_settled(&app)`
/// returns `true` (up to `max_frames`).
///
/// Between post-trigger polling frames, sleeps 2 ms outside the per-frame
/// clock so worker threads progress without spinning a CPU core or inflating
/// individual frame durations, while keeping [`SettledFrameStats::settle_ms`]
/// honest against wall-clock settle time.
///
/// # Errors
/// Returns a message if `max_frames == 0`, no GPU adapter/device is available,
/// GPU polling fails, or `is_settled` does not return `true` within
/// `max_frames`.
pub fn bench_frames_until_settled(
    boot: Boot,
    mode: Mode,
    scale: f32,
    max_frames: usize,
    trigger: impl FnOnce(&mut MeridianApp),
    is_settled: impl Fn(&MeridianApp) -> bool,
) -> Result<SettledFrameStats, String> {
    bench_frames_until_settled_prepared(boot, mode, scale, max_frames, |_| {}, trigger, is_settled)
}

/// [`bench_frames_until_settled`] with an explicit `prepare(&mut MeridianApp)`
/// callback executed before the two warm-up frames so setup state (such as
/// focusing a tile before timing the return transition) is excluded from the
/// measured trigger window.
///
/// # Errors
/// As [`bench_frames_until_settled`].
pub fn bench_frames_until_settled_prepared(
    boot: Boot,
    mode: Mode,
    scale: f32,
    max_frames: usize,
    prepare: impl FnOnce(&mut MeridianApp),
    trigger: impl FnOnce(&mut MeridianApp),
    is_settled: impl Fn(&MeridianApp) -> bool,
) -> Result<SettledFrameStats, String> {
    if max_frames == 0 {
        return Err("bench_frames_until_settled: max_frames must be non-zero".to_string());
    }
    let mut host = BenchFrameHost::new(boot, mode, scale)?;
    prepare(&mut host.app);
    // Discard two warm-up frames so font atlas upload and initial layout settle
    // precede `trigger` and cannot masquerade as edit stall.
    for _ in 0..2 {
        host.render_frame(|_| {})?;
    }

    let mut trigger = Some(trigger);
    let mut frame_durations = Vec::new();
    let settle_started = std::time::Instant::now();

    for frame_idx in 0..max_frames {
        if frame_idx > 0 {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let dur = host.render_frame(|app| {
            if let Some(fire) = trigger.take() {
                fire(app);
            }
        })?;
        frame_durations.push(dur);
        if is_settled(&host.app) {
            let settle_ms = settle_started.elapsed().as_secs_f64() * 1000.0;
            let main_thread_stall_ms = frame_durations
                .iter()
                .map(|d| d.as_secs_f64() * 1000.0)
                .fold(0.0_f64, f64::max);
            return Ok(SettledFrameStats {
                main_thread_stall_ms,
                settle_ms,
                frames_elapsed: frame_durations.len(),
                frame_durations,
            });
        }
    }

    Err(format!(
        "bench_frames_until_settled: did not settle within {max_frames} frames"
    ))
}

/// Run the real shell headlessly for `frames` frames and time each one — the
/// measurement twin of [`capture_png`], for the performance baseline.
///
/// Every frame is a complete produce-a-picture cycle, timed end to end:
///
/// 1. `on_frame(&mut app, i)` — the caller's per-frame action (inject an
///    interaction through [`MeridianApp::chart_doc_mut`], or nothing for a
///    steady-state frame);
/// 2. the egui pass over the real [`MeridianApp::draw`] (which is where a
///    live-document interaction's re-query, re-composite and canvas re-raster
///    happen, exactly as in the live window);
/// 3. tessellation + the `egui_wgpu` render pass into an offscreen target;
/// 4. a blocking wait for the GPU to finish the submitted work.
///
/// What it deliberately is NOT: there is no swapchain, no present and no
/// vsync — the number is the cost of *producing* a frame, not of displaying
/// one — and no pixel readback (a live frame never reads back). The first
/// frame includes one-off costs (font atlas upload, layout settle, first
/// materialisation): callers discard warm-up frames themselves so the discard
/// count is visible at the call site, next to the numbers it shapes.
///
/// # Errors
/// Returns a message if no GPU adapter/device is available.
pub fn bench_frames(
    boot: Boot,
    mode: Mode,
    scale: f32,
    frames: usize,
    mut on_frame: impl FnMut(&mut MeridianApp, usize),
) -> Result<Vec<std::time::Duration>, String> {
    let mut host = BenchFrameHost::new(boot, mode, scale)?;
    let mut times = Vec::with_capacity(frames);
    for i in 0..frames {
        times.push(host.render_frame(|app| on_frame(app, i))?);
    }
    Ok(times)
}

/// Per-frame GPU timing and egui repaint request captured by
/// [`bench_frames_with_clock`].
#[derive(Debug, Clone, Copy)]
pub struct BenchFrameSample {
    /// End-to-end GPU-completed frame duration.
    pub duration: std::time::Duration,
    /// Whether any viewport asked for an immediate next-frame repaint
    /// (`repaint_delay.is_zero()`).
    pub wants_immediate_repaint: bool,
    /// Shortest repaint delay requested by any viewport (`Duration::MAX` when
    /// completely idle).
    pub repaint_delay: std::time::Duration,
}

/// Render `frames` real headless wgpu frames with explicit per-frame clock
/// times, inputs, and repaint-request inspection.
///
/// # Errors
/// Returns a message if no GPU adapter/device is available or GPU polling fails.
pub fn bench_frames_with_clock(
    config: BenchFrameConfig,
    prepare: impl FnOnce(&mut MeridianApp),
    time_for_frame: impl FnMut(usize) -> Option<f64>,
    before_draw: impl FnMut(&mut MeridianApp, usize),
    events_for_frame: impl FnMut(&mut MeridianApp, usize) -> Vec<egui::Event>,
    observe_frame: impl FnMut(&MeridianApp, usize, &BenchFrameSample),
) -> Result<Vec<BenchFrameSample>, String> {
    bench_frames_with_clock_held(
        config,
        prepare,
        time_for_frame,
        before_draw,
        events_for_frame,
        observe_frame,
        |_, _| false,
    )
}

/// The longest [`bench_frames_with_clock_held`] holds one frame.
const HOLD_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// [`bench_frames_with_clock`], holding the clock at a frame while workers
/// finish.
///
/// A scripted clock runs through seconds in a few milliseconds, so a worker's
/// answer can land on any later frame. After each frame `hold(&app, i)` is
/// asked whether to stay at frame `i`: while it says yes the window is drawn
/// again at the same clock time, with no input, 2 ms apart. Those extra frames
/// are neither observed nor returned.
///
/// # Errors
/// Returns a message if no GPU adapter/device is available, GPU polling fails,
/// or one frame is held for longer than a minute.
pub fn bench_frames_with_clock_held(
    config: BenchFrameConfig,
    prepare: impl FnOnce(&mut MeridianApp),
    mut time_for_frame: impl FnMut(usize) -> Option<f64>,
    mut before_draw: impl FnMut(&mut MeridianApp, usize),
    mut events_for_frame: impl FnMut(&mut MeridianApp, usize) -> Vec<egui::Event>,
    mut observe_frame: impl FnMut(&MeridianApp, usize, &BenchFrameSample),
    mut hold: impl FnMut(&MeridianApp, usize) -> bool,
) -> Result<Vec<BenchFrameSample>, String> {
    let BenchFrameConfig {
        boot,
        mode,
        scale,
        size,
        frames,
    } = config;
    let mut host = BenchFrameHost::new_at(boot, mode, scale, size, false)?;
    prepare(&mut host.app);
    let mut samples = Vec::with_capacity(frames);
    for i in 0..frames {
        let time_s = time_for_frame(i);
        let events = events_for_frame(&mut host.app, i);
        let sample = host.render_frame_sampled(|app| before_draw(app, i), events, time_s)?;
        observe_frame(&host.app, i, &sample);
        samples.push(sample);
        let held_since = std::time::Instant::now();
        while hold(&host.app, i) {
            if held_since.elapsed() > HOLD_LIMIT {
                return Err(format!(
                    "frame {i} was still held after {} s",
                    HOLD_LIMIT.as_secs()
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            host.render_frame_sampled(|_| {}, Vec::new(), time_s)?;
        }
    }
    Ok(samples)
}

/// Per-frame durations and post-loop ink readback returned by
/// [`bench_frames_with_events`].
#[derive(Debug, Clone)]
pub struct BenchFrameRun {
    /// Per-frame GPU-completed durations.
    pub durations: Vec<std::time::Duration>,
    /// Offscreen render target dimensions in device pixels `[width, height]`.
    pub size_px: [u32; 2],
    /// Device pixels in the final rendered frame that differ from the cleared
    /// page tone. Read back once after the timed loop finishes so readback sits
    /// outside [`Self::durations`].
    pub inked_pixels: u64,
    /// Total device pixels in the offscreen render target.
    pub total_pixels: u64,
    /// Whether every pixel in the final rendered frame held one identical RGBA
    /// value (a clear-colour-independent blankness guard).
    pub uniform: bool,
}

/// Configuration for [`bench_frames_with_events`].
pub struct BenchFrameConfig {
    /// Document boot payload to open in the headless window.
    pub boot: Boot,
    /// Light or dark theme mode.
    pub mode: Mode,
    /// Device pixels per logical point.
    pub scale: f32,
    /// Explicit logical window size `(width, height)` in points.
    pub size: (f32, f32),
    /// Total frames to render (caller discards warm-up frames from
    /// [`BenchFrameRun::durations`]).
    pub frames: usize,
}

/// [`bench_frames`] at an explicit logical window size, feeding synthetic
/// [`egui::Event`]s per frame and reading back final-frame ink once after the
/// timed frames complete.
///
/// `prepare` runs once before frame 0 (outside the frame clock); `events_for_frame`
/// builds each frame's input events before that frame's timer starts; and
/// `observe_frame` inspects `MeridianApp` after each frame's GPU completion so
/// non-vacuity checks stay outside [`BenchFrameRun::durations`].
///
/// # Errors
/// Returns a message if no GPU adapter/device is available or GPU polling fails.
pub fn bench_frames_with_events(
    config: BenchFrameConfig,
    prepare: impl FnOnce(&mut MeridianApp),
    mut events_for_frame: impl FnMut(&mut MeridianApp, usize) -> Vec<egui::Event>,
    mut observe_frame: impl FnMut(&MeridianApp, usize),
) -> Result<BenchFrameRun, String> {
    let BenchFrameConfig {
        boot,
        mode,
        scale,
        size,
        frames,
    } = config;
    let mut host = BenchFrameHost::new_at(boot, mode, scale, size, true)?;
    prepare(&mut host.app);
    let mut durations = Vec::with_capacity(frames);
    for i in 0..frames {
        let events = events_for_frame(&mut host.app, i);
        let dur = host.render_frame_with_events(|_| {}, events)?;
        observe_frame(&host.app, i);
        durations.push(dur);
    }
    let size_px = host.screen_desc.size_in_pixels;
    let pixels = read_texture(
        &host.device,
        &host.queue,
        &host.target,
        size_px[0],
        size_px[1],
    );
    let total_pixels = u64::from(size_px[0]) * u64::from(size_px[1]);
    let mut inked_pixels = 0_u64;
    let mut first_px: Option<[u8; 4]> = None;
    let mut uniform = true;
    for chunk in pixels.chunks_exact(4) {
        let px = [chunk[0], chunk[1], chunk[2], chunk[3]];
        if let Some(first) = first_px {
            if px != first {
                uniform = false;
            }
        } else {
            first_px = Some(px);
        }
        if px != host.clear_rgba {
            inked_pixels += 1;
        }
    }
    Ok(BenchFrameRun {
        durations,
        size_px,
        inked_pixels,
        total_pixels,
        uniform,
    })
}

/// Render one gallery component solo — themed page, no window chrome — to a
/// PNG. The `--gallery <component-id>` arm of `brightfield-shot`.
///
/// This is the confirmation that the determinism apparatus generalises past
/// `--spec`: the headless device, the deterministic renderer options
/// (`new_egui_renderer`: dithering off, predictable filtering), the
/// warm-up/settle frame loop (`run_ui_frames`) and the readback
/// (`finish_capture`) are all spec-agnostic — only [`Boot`] is spec-shaped,
/// and a component needs no boot. The frame drawn is
/// [`crate::gallery::solo`], the same composition the pixel-tier gate
/// measures, so what an agent screenshots is what the gate held.
///
/// `size` is the logical window; `None` takes the component's own
/// [`solo_size`](crate::gallery::ComponentInfo::solo_size). `brightfield-shot --size`
/// names it here and, over a document, for [`capture_png_at`].
///
/// # Errors
/// An unknown id — reported with the catalog, before any GPU work — or a
/// GPU, encode, or file-write failure.
pub fn capture_component(
    id: &str,
    mode: Mode,
    scale: f32,
    size: Option<(f32, f32)>,
    out: &Path,
) -> Result<(u32, u32), String> {
    let mut component = crate::gallery::catalog()
        .into_iter()
        .find(|c| c.info().id == id)
        .ok_or_else(|| {
            let ids: Vec<&str> = crate::gallery::catalog()
                .iter()
                .map(|c| c.info().id)
                .collect();
            format!(
                "unknown gallery component {id:?}; catalog: {}",
                ids.join(", ")
            )
        })?;
    let (win_w, win_h) = size.unwrap_or(component.info().solo_size);

    let (device, queue) = headless_device()?;
    let target_format = wgpu::TextureFormat::Rgba8Unorm;
    let egui_renderer = new_egui_renderer(&device, target_format);

    let ctx = egui::Context::default();
    let host = CaptureHost {
        ctx: &ctx,
        egui_renderer: &egui_renderer,
        device: &device,
        queue: &queue,
        screen: egui::vec2(win_w, win_h),
        scale,
        system_theme: None,
    };

    let full = run_ui_frames(&host, Vec::new(), &std::cell::Cell::new(false), |ui| {
        crate::gallery::solo(ui, mode, component.as_mut());
    });
    finish_capture(&host, full, mode, target_format, out)
}

/// Render just the composited Vello dashboard (no egui chrome) to a PNG on a
/// dedicated device — the pipeline's "Vello baseline", for parity-checking the
/// egui path against the app's `BRIGHTFIELD_DUMP_PNG` output. `scale` scales the
/// scene onto the device-resolution raster.
///
/// # Errors
/// Returns a message on GPU or file-write failure.
pub fn capture_vello_only(
    composed: Composed,
    scale: f32,
    out: &Path,
) -> Result<(u32, u32), String> {
    let img = render_composed(&composed, scale)?;
    img.save(out)
        .map_err(|e| format!("write {}: {e}", out.display()))?;
    Ok(img.dimensions())
}

/// Render a composed dashboard to an RGBA raster on a dedicated device, `scale`
/// device pixels to a logical pixel: the picture [`capture_vello_only`] saves,
/// and what a headless PNG export writes.
///
/// # Errors
/// Returns a message on GPU failure.
pub fn render_composed(composed: &Composed, scale: f32) -> Result<image::RgbaImage, String> {
    let dev_w = ((composed.width as f32) * scale).round().max(1.0) as u32;
    let dev_h = ((composed.height as f32) * scale).round().max(1.0) as u32;
    let mut scaled = vello::Scene::new();
    scaled.append(
        &composed.scene,
        Some(kurbo::Affine::scale(f64::from(scale))),
    );
    let renderer = VelloRenderer::try_new()?;
    let pixels = renderer
        .lock()
        .expect("renderer poisoned")
        .render_to_pixels(&scaled, dev_w, dev_h);
    image::RgbaImage::from_raw(dev_w, dev_h, pixels)
        .ok_or_else(|| "vello pixel buffer size mismatch".to_string())
}

/// The first chart of `live` alone, `width` by `height` points at `scale`
/// device pixels to a point, with no title, axes or legend: the picture a
/// front-door tile shows. What the marks do not cover is transparent past the
/// chart's own ground.
///
/// # Errors
/// Returns a message when the chart does not compose or the GPU fails.
pub fn render_first_chart(
    live: &mut crate::pipeline::LiveDashboard,
    (width, height): (u32, u32),
    scale: f32,
    mode: Mode,
) -> Result<image::RgbaImage, String> {
    let plots = brightfield_spec::layout::collect_plot_nodes(live.spec()).len();
    let _ = live.set_mode(mode);
    let _ = live.set_viewport(brightfield_spec::layout::Rect::new(
        0.0,
        0.0,
        f64::from(width),
        f64::from(height),
    ));
    let _ = live.set_plot_placements(Some(crate::pipeline::mini_hero_placements(plots)));
    render_composed(&live.present()?, scale)
}

/// Render a composed chart for a headless export: the Vello scene, as
/// [`render_composed`] draws it, with each plot's legend drawn over it where
/// the window draws it, `scale` device pixels to a logical pixel.
///
/// A legend is not part of the scene. The window draws it with egui into the
/// band beside or under its plot ([`crate::legend::draw_right`] and
/// [`crate::legend::draw_below`]), or for a plot that holds no mark into the
/// legend's own box ([`crate::legend::draw_page_legends`]), so this runs those same functions in an
/// egui pass over the picture rather than drawing a second legend: the
/// placement, the entries, the names and the colours are the window's. The
/// picture is as tall as the composition plus the band a legend under the
/// lowest plot hangs below it ([`crate::legend::below_overhang`]), so the
/// export holds what the window shows.
///
/// [`render_composed`] stays the scene alone: it is the Vello baseline the
/// parity tests compare the window against.
///
/// # Errors
/// Returns a message on GPU failure.
pub fn render_export(composed: &Composed, scale: f32) -> Result<image::RgbaImage, String> {
    if !crate::legend::any(composed) {
        return render_composed(composed, scale);
    }
    let win_w = composed.width as f32;
    let win_h = composed.height as f32 + crate::legend::below_overhang(composed).max(0.0);
    let (device, queue) = headless_device()?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let egui_renderer = new_egui_renderer(&device, format);
    let ctx = egui::Context::default();
    crate::apply_theme_without_unaligned_marker(&ctx, composed.mode);
    let host = CaptureHost {
        ctx: &ctx,
        egui_renderer: &egui_renderer,
        device: &device,
        queue: &queue,
        screen: egui::vec2(win_w, win_h),
        scale,
        system_theme: None,
    };
    let full = run_ui_frames(&host, Vec::new(), &std::cell::Cell::new(false), |ui| {
        crate::legend::draw_right(ui, egui::Pos2::ZERO, composed);
        crate::legend::draw_below(ui, egui::Pos2::ZERO, composed, composed.mode);
        crate::legend::draw_page_legends(ui, egui::Pos2::ZERO, composed);
    });
    let composed_mode = composed.mode;
    let scene = render_composed(composed, scale)?;

    let size_px = [
        ((win_w * scale).round() as u32).max(1),
        ((win_h * scale).round() as u32).max(1),
    ];
    // The scene's pixels at the top of a canvas tall enough for the bands
    // under it. The band a legend hangs in below the plot is the chart
    // surface the plot itself is drawn on, so a viewer that flattens alpha
    // onto black does not lose the legend's text against it.
    let surface = brightfield_render::ink::ChartInk::for_mode(composed_mode.is_dark())
        .background
        .to_rgba8();
    let mut canvas = image::RgbaImage::from_pixel(
        size_px[0],
        size_px[1],
        image::Rgba([surface.r, surface.g, surface.b, surface.a]),
    );
    image::imageops::replace(&mut canvas, &scene, 0, 0);

    let extent = wgpu::Extent3d {
        width: size_px[0],
        height: size_px[1],
        depth_or_array_layers: 1,
    };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("brightfield-export-target"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        target.as_image_copy(),
        canvas.as_raw(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * size_px[0]),
            rows_per_image: Some(size_px[1]),
        },
        extent,
    );
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let clipped = ctx.tessellate(full.shapes, scale);
    let screen_desc = egui_wgpu::ScreenDescriptor {
        size_in_pixels: size_px,
        pixels_per_point: scale,
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("brightfield-export-encoder"),
    });
    let user_cmds = {
        let mut r = egui_renderer.write();
        r.update_buffers(&device, &queue, &mut encoder, &clipped, &screen_desc)
    };
    {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("brightfield-export-legends"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        // Over the scene, not in place of it.
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime();
        let r = egui_renderer.read();
        r.render(&mut pass, &clipped, &screen_desc);
    }
    queue.submit(
        user_cmds
            .into_iter()
            .chain(std::iter::once(encoder.finish())),
    );
    let pixels = read_texture(&device, &queue, &target, size_px[0], size_px[1]);
    image::RgbaImage::from_raw(size_px[0], size_px[1], pixels)
        .ok_or_else(|| "readback pixel buffer size mismatch".to_string())
}

/// Fit-and-pad (letterbox) a capture into exactly `w`×`h` — the shape a
/// shipped start's gallery thumbnail takes.
///
/// One definition, used by the regeneration test that produces the committed
/// `assets/starts/*.png` files and by nothing else at runtime: the shipped
/// thumbnail is bytes in the binary, never a render. **Letterbox rather than
/// centre-crop**, so a start's whole dashboard shows on its card instead of a
/// centre slice of it — every card is still the same `w`×`h` shape whatever
/// window its content asked for, the picture inside is just fitted rather than
/// cropped. Lanczos3 because it is deterministic for a given input, which is
/// what lets the regeneration test hold the committed file against the
/// bundled spec.
///
/// The pad is **transparent**, not an inked tone: the door draws each card
/// over its own `surfaces.raised` and composites the thumbnail with its alpha
/// honoured (`ColorImage::from_rgba_unmultiplied`), so transparent bars take
/// the card's colour in both light and dark. A fixed grey would fight one mode
/// or the other; transparent reads as the fitted picture floating on a uniform
/// card. The capture's own opaque page tone stays inside the fitted rectangle.
#[must_use]
pub fn thumbnail(capture: &image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
    let fitted = image::DynamicImage::ImageRgba8(capture.clone())
        .resize(w, h, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let mut canvas = image::RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 0]));
    let x = i64::from((w - fitted.width()) / 2);
    let y = i64::from((h - fitted.height()) / 2);
    image::imageops::overlay(&mut canvas, &fitted, x, y);
    canvas
}

/// Read an `Rgba8Unorm` texture back into tightly-packed RGBA bytes.
fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let bytes_per_row = width * 4;
    let padded = (bytes_per_row + 255) & !255;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("brightfield-shot-readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("readback"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("GPU poll failed during readback");
    rx.recv()
        .expect("readback channel closed")
        .expect("readback failed");

    let data = slice.get_mapped_range();
    if padded == bytes_per_row {
        data.to_vec()
    } else {
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            let start = (row * padded) as usize;
            out.extend_from_slice(&data[start..start + bytes_per_row as usize]);
        }
        out
    }
}

/// Parse a `--script` ndjson file into per-frame egui events. Supported line
/// forms (one JSON object per line):
///
/// - `{"pointer":[x,y]}`  — move the pointer to logical (x,y)
/// - `{"click":[x,y]}`    — move + press + release the primary button
/// - `{"key":"A"}`        — press+release a named key
/// - `{"key":"S","shift":true}` — with the shift modifier (chorded verbs)
///
/// The `z a` fold chord is two lines: `{"key":"Z"}` then `{"key":"A"}`.
/// Unknown lines are skipped with a warning.
///
/// # Errors
/// Returns a message if the file cannot be read.
pub fn parse_script(path: &Path) -> Result<Vec<Vec<egui::Event>>, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut frames = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("script line {}: skipped ({e})", n + 1);
                continue;
            }
        };
        let mut events = Vec::new();
        if let Some(p) = v.get("pointer").and_then(xy) {
            events.push(egui::Event::PointerMoved(egui::pos2(p.0, p.1)));
        } else if let Some(p) = v.get("click").and_then(xy) {
            let pos = egui::pos2(p.0, p.1);
            events.push(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
            }
        } else if let Some(k) = v.get("key").and_then(|k| k.as_str()) {
            if let Some(key) = egui::Key::from_name(k) {
                // Optional `"shift": true` / `"command": true` for chorded verbs
                // (e.g. shift-S, Cmd+,).
                let shift = v
                    .get("shift")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let command = v
                    .get("command")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let modifiers = egui::Modifiers {
                    shift,
                    command,
                    mac_cmd: command && cfg!(target_os = "macos"),
                    ctrl: command && !cfg!(target_os = "macos"),
                    ..Default::default()
                };
                for pressed in [true, false] {
                    events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    });
                }
            }
        }
        if !events.is_empty() {
            frames.push(events);
        }
    }
    Ok(frames)
}

fn xy(v: &serde_json::Value) -> Option<(f32, f32)> {
    let a = v.as_array()?;
    Some((a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32))
}

/// A pixel rectangle in device-pixel (capture) coordinates: the size, then
/// the top-left offset — ImageMagick's own `-crop` geometry order, so a
/// reader who has used `convert -crop` already knows the shape of
/// [`parse_crop`]'s input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub w: u32,
    pub h: u32,
    pub x: u32,
    pub y: u32,
}

/// Parse a `WxH+X+Y` crop geometry, e.g. `1285x815+0+0`.
///
/// # Errors
/// A message naming the input and the expected shape, on anything that does
/// not parse as four non-negative integers in that order.
pub fn parse_crop(v: &str) -> Result<Crop, String> {
    let bad = || format!("--crop {v}: expected WxH+X+Y, e.g. 1285x815+0+0");
    let (size, offset) = v.split_once('+').ok_or_else(bad)?;
    let (w, h) = size.split_once('x').ok_or_else(bad)?;
    let (x, y) = offset.split_once('+').ok_or_else(bad)?;
    Ok(Crop {
        w: w.parse().map_err(|_| bad())?,
        h: h.parse().map_err(|_| bad())?,
        x: x.parse().map_err(|_| bad())?,
        y: y.parse().map_err(|_| bad())?,
    })
}

/// Re-read the PNG at `path`, cut `crop` out of it, and overwrite `path` with
/// the result. Returns the cropped dimensions, matching [`capture_png`]'s own
/// `(u32, u32)` result so a caller can chain the two.
///
/// A round trip through disk rather than a function that crops the in-memory
/// buffer a capture produced: [`capture_png`] and its siblings already own
/// writing the file, and PNG is lossless, so reopening what one of them just
/// wrote costs a caller no data it would otherwise have kept, and keeps this
/// GPU-unrelated operation off the GPU-facing code path.
///
/// # Errors
/// A message naming the rectangle and the capture's actual size if `crop`
/// does not fit inside it, or if the file cannot be read back or rewritten.
pub fn crop_captured_png(path: &Path, crop: Crop) -> Result<(u32, u32), String> {
    let img = image::open(path)
        .map_err(|e| format!("reopen {} for --crop: {e}", path.display()))?
        .to_rgba8();
    let (iw, ih) = img.dimensions();
    if crop.x.saturating_add(crop.w) > iw || crop.y.saturating_add(crop.h) > ih {
        // `path` currently holds the full, uncropped capture — a real
        // picture, just not the one the caller asked for. Removing it (best
        // effort; a caller diagnosing a permissions problem gets the crop
        // error either way) keeps a refused crop from leaving behind a file
        // whose only defect is invisible until someone opens it. Not a
        // silently wrong picture, per the module doc on `--crop`.
        let _ = std::fs::remove_file(path);
        return Err(format!(
            "--crop {}x{}+{}+{} does not fit inside the {iw}x{ih} capture",
            crop.w, crop.h, crop.x, crop.y
        ));
    }
    let cropped = image::imageops::crop_imm(&img, crop.x, crop.y, crop.w, crop.h).to_image();
    write_png_smallest(&cropped, path)?;
    Ok((crop.w, crop.h))
}

/// Write `img` as a PNG at the smallest encoding this crate's `image` (0.25)
/// dependency can produce: `CompressionType::Best` + `FilterType::NoFilter`.
///
/// Measured over both themes of the `edgar_gleif` protocol frame this flag
/// was built for — each of the 18 `CompressionType`x`FilterType`
/// combinations the encoder exposes, on the identical pixel buffer, so the
/// comparison isolates the encoding choice from any other variable:
///
/// | encoding            | light (bytes) | dark (bytes) |
/// |----------------------|---------------|--------------|
/// | `Best`+`NoFilter`    | 81,191        | 76,727       |
/// | `Default`+`NoFilter` | 85,683        | 81,237       |
/// | `Default`+`Adaptive` (`RgbaImage::save`'s own default) | 99,576 | 96,035 |
/// | `Fast`+`Adaptive`    | 162,214       | 160,707      |
///
/// `NoFilter` beating `Adaptive` — normally the better choice, and what
/// `image`'s own default reaches for — is specific to this content: large
/// flat regions (the page tone behind the outline rail and the graph) code
/// almost for free unfiltered, and `Adaptive` spends bytes choosing a
/// per-scanline filter a smooth region did not need. That is a property of
/// this picture, not a general rule; a future image dominated by gradients or
/// texture could reasonably compress smaller under `Adaptive`. Nothing here
/// pins that — the choice is re-derived, not assumed, and cheap to redo:
/// swap the two arguments below and compare `ls -la` on the two outputs.
///
/// Deterministic like the rest of the capture path: the same pixels through
/// the same encoder settings write the same bytes on every run, which is
/// what lets a caller pin a SHA-256 of this command's output at all.
///
/// # Errors
/// A message naming `path` on any write failure.
fn write_png_smallest(img: &image::RgbaImage, path: &Path) -> Result<(), String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;

    let file = std::fs::File::create(path)
        .map_err(|e| format!("write cropped {}: {e}", path.display()))?;
    let writer = std::io::BufWriter::new(file);
    PngEncoder::new_with_quality(writer, CompressionType::Best, FilterType::NoFilter)
        .write_image(
            img,
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| format!("write cropped {}: {e}", path.display()))
}

#[cfg(test)]
mod crop_tests {
    use super::{crop_captured_png, parse_crop, Crop};

    #[test]
    fn parse_crop_reads_size_then_offset() {
        assert_eq!(
            parse_crop("1285x815+0+0").unwrap(),
            Crop {
                w: 1285,
                h: 815,
                x: 0,
                y: 0
            }
        );
        assert_eq!(
            parse_crop("10x20+30+40").unwrap(),
            Crop {
                w: 10,
                h: 20,
                x: 30,
                y: 40
            }
        );
    }

    #[test]
    fn parse_crop_rejects_malformed_geometry() {
        assert!(parse_crop("1285x815").is_err(), "missing offset");
        assert!(parse_crop("1285+0+0").is_err(), "missing height");
        assert!(parse_crop("axb+0+0").is_err(), "non-numeric size");
        assert!(parse_crop("").is_err(), "empty");
    }

    /// A 6×4 RGBA image, one flat colour per quadrant split at `x=3`/`y=2` —
    /// deliberately **not** a square split at the image's centre, so a crop's
    /// **position** is provable on both axes independently: an implementation
    /// that swapped its `x`/`y` or its `w`/`h` arguments would read a
    /// different quadrant here, where it would read the same one back out of
    /// a symmetric split by coincidence.
    fn four_quadrant_image() -> image::RgbaImage {
        image::RgbaImage::from_fn(6, 4, |x, y| {
            let colour = match (x < 3, y < 2) {
                (true, true) => [255, 0, 0, 255],     // top-left: red
                (false, true) => [0, 255, 0, 255],    // top-right: green
                (true, false) => [0, 0, 255, 255],    // bottom-left: blue
                (false, false) => [255, 255, 0, 255], // bottom-right: yellow
            };
            image::Rgba(colour)
        })
    }

    #[test]
    fn crop_captured_png_cuts_the_named_rectangle_from_the_named_position() {
        let dir = std::env::temp_dir().join(format!(
            "brightfield-crop-test-{}-{}",
            std::process::id(),
            "quadrant"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("quadrants.png");
        four_quadrant_image().save(&path).unwrap();

        // The top-right quadrant: x=3 (not 0), y=0 (not 3), w=3, h=2 — every
        // one of the four fields is a distinct value, so a mutation that
        // reads any of them in the wrong place changes what comes back.
        let (w, h) = crop_captured_png(
            &path,
            Crop {
                w: 3,
                h: 2,
                x: 3,
                y: 0,
            },
        )
        .expect("crop within bounds succeeds");
        assert_eq!((w, h), (3, 2));

        let cropped = image::open(&path).unwrap().to_rgba8();
        assert_eq!(cropped.dimensions(), (3, 2));
        for y in 0..2 {
            for x in 0..3 {
                assert_eq!(
                    cropped.get_pixel(x, y),
                    &image::Rgba([0, 255, 0, 255]),
                    "the x=3,y=0,w=3,h=2 crop must read back the top-right (green) quadrant, \
                     not another one"
                );
            }
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn crop_captured_png_refuses_a_rectangle_that_does_not_fit() {
        let dir = std::env::temp_dir().join(format!(
            "brightfield-crop-test-{}-{}",
            std::process::id(),
            "oob"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("quadrants.png");
        four_quadrant_image().save(&path).unwrap();

        let err = crop_captured_png(
            &path,
            Crop {
                w: 3,
                h: 5,
                x: 3,
                y: 0,
            },
        )
        .expect_err("a 3x5 crop at (3,0) overruns a 6x4 image by one pixel on the height axis");
        assert!(
            err.contains("does not fit"),
            "error should name the fit problem, got: {err}"
        );
        assert!(
            !path.exists(),
            "a refused crop must remove the full, uncropped capture rather than leave it \
             sitting at the path the caller named as if it were the answer"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

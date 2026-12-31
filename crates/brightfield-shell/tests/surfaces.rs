//! Pixel coverage for the two **live** shell surfaces, as they render today.
//!
//! The sibling `snapshot.rs` tier renders a hand-built chrome sheet — it pins
//! the design→egui bridge (fonts, visuals, widget ink) and nothing else. It
//! never touches [`brightfield_shell::window::MeridianApp`], so before this file
//! a rewrite of either surface could change every pixel a user sees with the
//! whole suite staying green. These tests close that hole: they drive the *real*
//! surfaces and diff the *real* window.
//!
//! # Why the pixel tier, for both
//!
//! Both surfaces present their content through the Vello canvas seam
//! (`render_to_texture` → `register_native_texture`), which reaches egui as an
//! opaque native texture id. AccessKit sees a rectangle with no children: the
//! chart's marks and axes, and the DAG's nodes, edges and selection highlight,
//! carry **zero** structural signal. A kittest accesskit assertion could pin the
//! chrome around them (headings, slider, breadcrumb text) more cheaply and less
//! brittly, and that is worth adding for the chrome-only questions — but it can
//! never answer "did the chart change", which is the question a canvas-host
//! rewrite makes urgent. So the content needs pixels, and once a pixel baseline
//! of the whole window exists it covers the chrome for free.
//!
//! # Why not `Harness::builder().wgpu()`
//!
//! kittest's wgpu harness owns its device and its `egui_wgpu::Renderer`, and
//! exposes neither. The canvas host must register its Vello texture *into the
//! same renderer* that draws the frame, so a kittest-rendered harness would show
//! the two surfaces with a blank hole where their content is — a baseline that
//! pins everything except the thing most likely to break. Instead these tests
//! run the crate's own headless capture path (`capture::capture_png`) — the
//! same code `brightfield-shot` runs and the same code the live window runs —
//! and hand the resulting image to
//! egui_kittest's standalone [`egui_kittest::image_snapshot`], so the comparison,
//! the `kittest.toml` thresholds and the `UPDATE_SNAPSHOTS=1` workflow are
//! identical to the sheet tier's.
//!
//! # Determinism
//!
//! Every input is fixed: checked-in spec fixtures, a fixed logical window size
//! (each surface's own `window_size()`, which is a pure function of the fixture),
//! a fixed `pixels_per_point`, and no wall-clock or randomness anywhere on
//! either path. **No baseline capture moves a pointer**, so the chart's hover
//! crosshair overlay is never armed in one; the only scripted input a baseline
//! takes is one keypress, and it is a keypress with no cursor-position
//! component. The tests here that do move a pointer have no baseline at all:
//! each compares its captures against one another and calls no snapshot, so no
//! pointer position reaches a committed file.
//! The capture path already runs a warm-up frame (font atlas + layout settle),
//! then the scripted frames, then a final settle frame which is the one captured
//! — that is what makes a first-frame layout pass invisible to the baseline.
//!
//! Scale is **1.0** here, against the sheet tier's 2.0. The chart window is
//! 947×396 logical points and the protocol window 1978×1248; at 1.0 the five
//! committed baselines cost 0.87 MB of repo, and the same five captured at 2.0
//! cost 2.4 MB. Both figures are measured, the second by capturing them rather
//! than by scaling the first — PNG compresses the extra pixels far better than
//! the 4× area implies, and every previous version of this sentence carried a
//! projected number that was wrong. The perceptual gate is a per-pixel delta,
//! not a per-image one, so the lower raster does not buy any slack — it just
//! stores less of it.
//! (Measured sensitivity at this scale: deleting one character from a side-panel
//! label reddens the shell baselines by 15 pixels.)
//!
//! Regenerate with: `UPDATE_SNAPSHOTS=1 cargo +1.95.0 test -p brightfield-shell
//! --test gpu surfaces::`. Thresholds come from `kittest.toml` at the workspace root;
//! read the policy comment there before reaching for a per-test override. None
//! of the committed baselines needs one.
//!
//! Seven baselines now, not five: the two added for the CTE fold are the same
//! protocol window with the fold key pressed, and they carry the same
//! did-the-keystroke-land guard the steps-sheet capture does. The 0.87 MB
//! figure above is the measured cost of the original five and has not been
//! re-measured; see [`cte_surface`] for why the two canvas baselines could not
//! simply be re-photographed.

use std::path::PathBuf;

use brightfield_protocol::layout::Flow;
use brightfield_shell::capture::{capture_png, capture_png_prepared, WindowCapture};
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::compose_spec_in_mode;
use brightfield_shell::protocol::load_protocol_offline;
use brightfield_shell::window::{chart_window_size, Boot, MeridianApp};

/// Device pixels per logical point for this tier. See the module note.
const SCALE: f32 = 1.0;

/// A checked-in fixture, addressed from the crate root so the test does not
/// depend on the shell's working directory.
fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

/// Where a capture's intermediate PNG goes, under the target dir (already
/// git-ignored).
///
/// **One path per call, not per name.** A name is not unique to a test: the two
/// modal tests below each open every case in `OVERLAY_CASES` under the same
/// [`OverlayCase::tag`], so under cargo's default test threads one test read a
/// PNG the other was halfway through writing and failed with "unexpected end
/// of file". The process id and a per-process count make every call its own
/// file, whichever test made it and however many binaries run at once, and
/// [`read_rgba`] removes it once it is read so the directory does not fill up
/// across runs.
fn scratch(name: &str) -> PathBuf {
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).ok();
    dir.join(format!("{name}.{}-{call}.capture.png", std::process::id()))
}

/// Read a capture back as RGBA8, and remove the file. PNG is lossless, so this
/// round-trip is pixel-exact — the file is only how `capture_*` hands its
/// result over, and nothing reads it twice.
fn read_rgba(path: &PathBuf) -> image::RgbaImage {
    let image = image::open(path)
        .unwrap_or_else(|e| panic!("read capture {}: {e}", path.display()))
        .to_rgba8();
    let _ = std::fs::remove_file(path);
    image
}

/// Capture the window **booted on the charts view**: the merged top bar, and
/// the dock's two panes (the composited Vello dashboard, and the controls
/// rail), each in the header band `PaneChrome` draws from its `Subject`.
fn shell_capture(mode: Mode, name: &str, script: Vec<Vec<egui::Event>>) -> image::RgbaImage {
    // Pin the developer-diagnostics flag off so a dev shell that has
    // `BRIGHTFIELD_DEVTOOLS` set cannot bake the controls readout or the
    // top-bar renderer string into a regenerated golden. Hermetic capture
    // owns the same class of process env the offline gate does.
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let spec = fixture("examples/dashboard.yaml");
    // Composed IN the mode being photographed. `Boot::charts` is the one-shot
    // boot — it carries no session — so `ChartDoc::set_mode` has no live
    // dashboard here to re-present through, and a light composition
    // photographed under a dark window is exactly the white slab this baseline
    // pair exists to hold.
    let composed = compose_spec_in_mode(spec.to_str().expect("utf-8 fixture path"), mode)
        .unwrap_or_else(|e| panic!("compose {}: {e}", spec.display()));
    let out = scratch(name);
    let (w, h) = capture_png(Boot::charts(composed), mode, SCALE, &out, script)
        .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    read_rgba(&out)
}

/// The same, diffed against the committed baseline.
fn shell_surface(mode: Mode, name: &str) {
    crate::support::gpu_jitter::image_snapshot(&shell_capture(mode, name, Vec::new()), name);
}

/// One frame that moves the pointer to a logical position.
fn move_to(x: f32, y: f32) -> Vec<egui::Event> {
    vec![egui::Event::PointerMoved(egui::pos2(x, y))]
}

/// A rectangle of a capture, in pixels. Half-open: `x0..x1`, `y0..y1`.
#[derive(Clone, Copy, Debug)]
struct Region {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl Region {
    /// The whole of an egui rect, shrunk by `margin` logical points on every
    /// side and rounded inwards — a region strictly *inside* something the
    /// layout gave us, at [`SCALE`] 1.0 where a logical point is a pixel.
    fn inside(rect: egui::Rect, margin: f32) -> Self {
        let r = rect.shrink(margin);
        Self {
            x0: r.min.x.ceil() as u32,
            y0: r.min.y.ceil() as u32,
            x1: r.max.x.floor() as u32,
            y1: r.max.y.floor() as u32,
        }
    }
}

/// How two captures differ over one [`Region`] — a summary a human can read.
///
/// This comparison used to be an `assert_eq!` over two `Vec<u8>` of raw pixels,
/// so any failure printed 614,400 decimal bytes twice: a 5.7 MB panic message
/// whose entire content was "something in here moved". This says how much moved
/// and where it starts, which is the part a reader can act on.
#[derive(PartialEq, Eq)]
struct RegionDiff {
    /// Pixels whose RGBA differs, out of `total`.
    differing: u32,
    total: u32,
    /// The first differing pixel in raster order, in capture coordinates.
    first: (u32, u32),
}

impl std::fmt::Debug for RegionDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}/{} pixels differ, first at ({}, {})",
            self.differing, self.total, self.first.0, self.first.1
        )
    }
}

/// How `a` and `b` differ over `r`, or `None` if they are identical there.
fn region_diff(a: &image::RgbaImage, b: &image::RgbaImage, r: Region) -> Option<RegionDiff> {
    for img in [a, b] {
        assert!(
            r.x1 <= img.width() && r.y1 <= img.height(),
            "region {r:?} is outside a {}×{} capture",
            img.width(),
            img.height()
        );
    }
    let mut differing = 0;
    let mut first = None;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            if a.get_pixel(x, y) != b.get_pixel(x, y) {
                differing += 1;
                first.get_or_insert((x, y));
            }
        }
    }
    first.map(|first| RegionDiff {
        differing,
        total: (r.x1 - r.x0) * (r.y1 - r.y0),
        first,
    })
}

/// The chart pane's content box, as the chart shell's layout produces it at
/// the window size it asks for.
///
/// A real layout pass over a **headless** document — no GPU, no capture — run
/// for the same two frames `capture_png` runs before the one it photographs, so
/// the rect is the settled one. This is how the pixel test below aims, rather
/// than at a coordinate pinned against a layout nothing derived it from: such a
/// coordinate goes on being green while it points at empty rail, the first time
/// a share or a row height moves.
fn chart_layout(mode: Mode) -> egui::Rect {
    settled_chart_app(mode)
        .chart_viewport()
        .expect("the chart pane drew")
}

/// A chart-view window run through a real layout pass over a **headless**
/// document — no GPU, no capture — for the same two frames `capture_png` runs
/// before the one it photographs, so every rect read back off it is settled.
fn settled_chart_app(mode: Mode) -> MeridianApp {
    let spec = fixture("examples/dashboard.yaml");
    let composed = compose_spec_in_mode(spec.to_str().expect("utf-8 fixture path"), mode)
        .unwrap_or_else(|e| panic!("compose {}: {e}", spec.display()));
    let (w, h) = chart_window_size(&composed);
    let mut app = MeridianApp::headless(Boot::charts(composed), mode);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(w, h),
        )),
        ..Default::default()
    };
    for _ in 0..2 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    app
}

/// Where each plot of the composed dashboard landed **in window coordinates**:
/// the placed rect the composition gave it, which is raster-local, offset by
/// where the chart pane put the raster.
///
/// Derived from the same headless pass [`chart_layout`] runs rather than typed
/// in, for the reason recorded there — and a second time over here, because a
/// per-plot rectangle is exactly the kind of coordinate that goes on being
/// green while pointing at empty raster once a margin moves.
fn chart_plot_rects(mode: Mode) -> Vec<egui::Rect> {
    let app = settled_chart_app(mode);
    let doc = app.chart_doc();
    let raster = doc
        .raster_rect
        .expect("the chart pane reserved its raster rect");
    doc.composed
        .plots
        .iter()
        .map(|plot| {
            egui::Rect::from_min_size(
                raster.min + egui::vec2(plot.rect.x as f32, plot.rect.y as f32),
                egui::vec2(plot.rect.width as f32, plot.rect.height as f32),
            )
        })
        .collect()
}

/// A boot on the protocol view over the checked-in fixture, in the default
/// vertical flow, with the boot cursor wherever the nav puts it.
fn protocol_boot() -> Boot {
    protocol_boot_focused(None)
}

/// The same boot with the cursor placed on `focus` — the state
/// `brightfield-shot --focus <dotted-id>` produces, and the state a click on
/// that node produces in the live window.
fn protocol_boot_focused(focus: Option<&str>) -> Boot {
    let spec = fixture("examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = load_protocol_offline(spec.to_str().expect("utf-8 fixture path"))
        .unwrap_or_else(|e| panic!("load {}: {e}", spec.display()));
    Boot::protocol(inputs, Flow::Vertical, focus.map(str::to_string))
}

/// The protocol canvas's body box (below its head band), derived from a
/// headless layout pass at the same window size [`protocol_capture`] uses.
fn protocol_canvas_body(mode: Mode) -> Region {
    let boot = protocol_boot();
    let (w, h) = boot.window_size();
    let mut app = MeridianApp::headless(boot, mode);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(w, h),
        )),
        ..Default::default()
    };
    for _ in 0..2 {
        let _ = ctx.run_ui(raw.clone(), |ui| app.draw(ui));
    }
    let canvas = app
        .region_rect(brightfield_workbench::arrangement::CANVAS)
        .expect("the protocol window drew its canvas region");
    let (_, body) = brightfield_workbench::chrome::rail_split(canvas);
    Region::inside(body, 2.0)
}

/// Capture the window **booted on the protocol view**: the outline rail, the
/// DAG canvas, the inspector rail, the steps sheet tab, and the merged top bar
/// and hint bar around them, in the default vertical flow with the nav's boot
/// cursor selected.
fn protocol_capture(mode: Mode, name: &str, script: Vec<Vec<egui::Event>>) -> image::RgbaImage {
    capture_boot(protocol_boot(), mode, name, script)
}

/// The capture itself, over a boot the caller chose.
fn capture_boot(
    boot: Boot,
    mode: Mode,
    name: &str,
    script: Vec<Vec<egui::Event>>,
) -> image::RgbaImage {
    // Hermetic capture: keep `BRIGHTFIELD_DEVTOOLS` from leaking the top-bar
    // renderer string into this golden (see `shell_capture`).
    std::env::remove_var(brightfield_shell::devtools::DEVTOOLS_VAR);
    let out = scratch(name);
    let (w, h) = capture_png(boot, mode, SCALE, &out, script)
        .unwrap_or_else(|e| panic!("capture {name}: {e}"));
    assert!(w > 0 && h > 0, "{name}: empty capture");
    read_rgba(&out)
}

/// The same, diffed against the committed baseline.
///
/// For a capture with a **scripted keystroke**, do not reach for this: capture
/// with [`protocol_capture`], assert the keystroke landed, and call
/// `image_snapshot` last. Under `UPDATE_SNAPSHOTS=1` this writes whatever it
/// was handed before any guard has run.
fn protocol_surface(mode: Mode, name: &str, script: Vec<Vec<egui::Event>>) {
    let img = protocol_capture(mode, name, script);
    crate::support::gpu_jitter::image_snapshot(&img, name);
}

/// One frame of a keypress, the same event pair `capture::parse_script`
/// synthesises for a `{"key":"…","shift":…}` script line.
fn press(key: egui::Key, shift: bool) -> Vec<egui::Event> {
    let modifiers = egui::Modifiers {
        shift,
        ..Default::default()
    };
    [true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .collect()
}

/// The composed window: the title band, the locator band, the navigator rail,
/// the canvas, the inspector rail, the ledger rail and the status band, in one
/// frame off one fixture with no scripted input.
///
/// # The regression this pair is here for
///
/// The protocol used to be a **peer view** of the chart: a view kind with a
/// variant per document, a tile tree per variant, and a switcher in the title
/// band to move between them. `d17d39c` retired the switcher and `beb84cd`
/// removed the type; what replaced them is one window over one tree, with the
/// protocol as the container the chart sits inside rather than its sibling.
/// This pair is the picture that reddens if that comes back.
///
/// It had not been shown to. Shown by mutation against `0274941`, in both
/// halves of the regression and both themes — the numbers are what those runs
/// measured, not a property anything re-checks:
///
/// - the retired switcher reinstated at the head of the title band, two plain
///   `selectable_label`s over a two-variant view kind drawn where `d17d39c^`
///   drew them. `shell_light` reddened by 3,663 pixels, `shell_dark` by 3,655,
///   the whole difference inside the title band.
/// - the two documents made non-co-resident, by drawing the navigator rail in
///   the protocol's own view alone — which is what handing one view's tree to
///   `Tree::ui` amounted to. `shell_light` reddened by 71,746 pixels,
///   `shell_dark` by 71,814, the rail gone and the canvas widened into it.
///
/// The first of those is the harder case and the reason it is worth running:
/// a switcher is the smallest mark the peer-view model can leave on this
/// window, so a pair that catches it catches the larger shapes a fortiori.
/// `kittest.toml` sets `failed_pixel_count_threshold` to zero, so the gate
/// reddens at one differing pixel and neither figure is near the floor.
///
/// # What it does not catch, said out loud
///
/// A reintroduction that stops at the type — a pane address naming a view
/// again, a tree per document — and draws an identical frame leaves this pair
/// green, because a pixel diff sees the drawing and not the shape behind it.
/// That half is held in `crates/brightfield-workbench/tests/workspace_panes.rs`
/// by `a_pane_in_the_layout_file_is_named_by_its_item_and_nothing_else`, which
/// reads the serialised bytes rather than the type, and by
/// `the_window_holds_one_tree_over_every_pane_it_declares`. Read the two tiers
/// together: this one guards what a user would see, that one guards what the
/// layout file would say.
///
/// It also sees one frame of one boot. [`Boot::charts`] carries
/// `ProtocolInputs::empty()`, so the protocol document behind this window has
/// no assets and no steps and both of its rails draw their empty state. A
/// switcher shown under a condition an empty protocol does not meet would
/// leave the pair green. That is a hole in what a future shape could do rather
/// than in what the retired one did, which drew both of its controls
/// unconditionally — which is why the mutation above lands here at all.
/// Closing it needs a boot with a protocol loaded, and that is a capture and a
/// baseline this test does not have.
#[test]
fn shell_light_surface() {
    shell_surface(Mode::Light, "shell_light");
}

/// The same window in dark, and the same guard — see [`shell_light_surface`]
/// for the regression the pair is here for and the mutation that showed it
/// reddens. The two captures come from one fixture and differ by [`Mode`]
/// alone, so a peer-view switcher would land in both.
#[test]
fn shell_dark_surface() {
    shell_surface(Mode::Dark, "shell_dark");
}

/// The command palette, **open**, over a chart. A gate
/// since removed (the palette opening only where the graph held the
/// canvas) used to make this picture impossible to reach at all. One scripted
/// `space`, then the settle frame, then capture.
///
/// The guard runs *before* the snapshot, for the reason
/// [`protocol_steps_light_surface`] gives: under `UPDATE_SNAPSHOTS=1` a
/// snapshot call writes whatever it is handed, so a guard behind it would
/// author a golden of the closed shell and only complain afterwards. The
/// reference is the plain `shell_light`/`shell_dark` baseline above — same
/// window, same size, differing only by whether `space` opened the overlay.
fn shell_palette_open_surface(mode: Mode, name: &str, baseline: &str) {
    let opened = shell_capture(mode, name, vec![press(egui::Key::Space, false)]);
    let closed = image::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/snapshots")
            .join(format!("{baseline}.png")),
    )
    .unwrap_or_else(|e| panic!("read baseline {baseline}: {e}"))
    .to_rgba8();
    assert_ne!(
        opened.as_raw(),
        closed.as_raw(),
        "{name} is pixel-identical to {baseline} — space did not open the chart \
         palette, so this baseline photographs the closed shell and would pass \
         forever"
    );
    crate::support::gpu_jitter::image_snapshot(&opened, name);
}

#[test]
fn shell_palette_open_light_surface() {
    shell_palette_open_surface(Mode::Light, "shell_palette_open_light", "shell_light");
}

#[test]
fn shell_palette_open_dark_surface() {
    shell_palette_open_surface(Mode::Dark, "shell_palette_open_dark", "shell_dark");
}

#[test]
fn protocol_light_surface() {
    protocol_surface(Mode::Light, "protocol_light", Vec::new());
}

/// The **steps sheet**, which the two graph-canvas baselines above cannot see:
/// the window boots on the graph canvas, so the sheet is not drawn until the
/// steps verb switches the canvas to it. One scripted keypress, then the settle
/// frame, then capture.
///
/// The verb is **shift-S**, not a bare `s`: `key_token` maps `Key::S if
/// mods.shift` and nothing else, so a bare press falls through and this test
/// would silently re-photograph the graph canvas — which is exactly what it did
/// on the first cut. The hint bar reads `S steps`, which is why that is easy to
/// get wrong; the assertion below is what catches it.
///
/// Light only, deliberately. The sheet is pure egui chrome, so its ink comes
/// from the same `semantic(dark)` resolution `chrome_dark` and the dark canvas
/// already cover; a dark twin would cost another full-window image to
/// re-photograph that. Covered here: the surface exists and renders on the
/// canvas. Not covered: this particular sheet in dark. Say so rather than imply
/// otherwise.
///
/// The guard runs **before** the snapshot and compares the **canvas body**
/// region specifically rather than the whole window: under `UPDATE_SNAPSHOTS=1`
/// a snapshot call writes whatever it is handed, and a whole-window diff passes
/// on a status-band change alone even when the canvas still draws the graph.
#[test]
fn protocol_steps_light_surface() {
    let steps = protocol_capture(
        Mode::Light,
        "protocol_steps_light",
        vec![press(egui::Key::S, true)],
    );
    // Guard the guard: compare the canvas body against `protocol_light` so a
    // status-band-only change cannot pass while the canvas still draws the
    // graph.
    let canvas = image::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/protocol_light.png"),
    )
    .expect("protocol_light baseline is committed next to this one")
    .to_rgba8();
    let body = protocol_canvas_body(Mode::Light);
    assert!(
        region_diff(&steps, &canvas, body).is_some(),
        "the canvas body in protocol_steps_light is pixel-identical to protocol_light — \
         shift-S did not draw the steps sheet on the canvas"
    );
    crate::support::gpu_jitter::image_snapshot(&steps, "protocol_steps_light");
}

/// Pins the protocol panel in dark mode, chrome **and** DAG raster.
///
/// This baseline used to pin the panel's dark mode *including what was wrong
/// with it*: `asset_scene` hardcoded `meridian_design::chrome::INK_LIGHT`, so
/// the DAG rendered as a white sheet inside a dark window. Both halves now
/// resolve through `semantic(dark)` — the chrome through
/// `brightfield_workbench::chrome`, the raster through
/// `asset_scene::AssetInk` — and this photograph is the evidence the earlier
/// note asked for.
///
/// What it does **not** cover: the chart side of `brightfield-render` (axis,
/// grid, legend, marks, `scene.rs`) still names light tokens. None of it is on
/// this surface — the protocol panel draws no charts — so a green run here says
/// nothing about it either way.
#[test]
fn protocol_dark_surface() {
    protocol_surface(Mode::Dark, "protocol_dark", Vec::new());
}

/// The node `build_sec_entities` produces — the crosswalk's one relation with
/// CTEs behind it, and therefore the only cursor position on this fixture from
/// which the CTE fold does anything.
const CTE_FOCUS: &str = "asset.edgar_gleif.sec_entities";

/// The **CTE fold open**: the joins inside a SQL step drawn as lineage of their
/// own, rather than folded into the one rectangle that step is by default.
///
/// # Why these are new captures and not a re-photograph of the two above
///
/// The two committed canvas baselines are taken with an empty script and a
/// fold-closed default, so they show the built graph — and a correct
/// implementation leaves them **byte-identical**. Demanding a diff on them
/// would have been a demand that this feature break its own default. So the
/// opened state gets baselines of its own, and the two existing ones are
/// evidence that nothing leaked into the boot canvas.
///
/// # The guard, and why it runs before the snapshot
///
/// A capture of a keystroke that did nothing would be perfectly stable and
/// perfectly green forever — the failure the steps-sheet baseline above had on
/// its first cut. The same guard applies here, against a reference capture of
/// the **same boot** with **no script**: same window, same size, same focused
/// node, differing only by what `za` did. If the chord ever stops dispatching,
/// the two are identical and this fails.
///
/// It is asserted *before* `image_snapshot`. Under `UPDATE_SNAPSHOTS=1` a
/// snapshot call writes whatever it was handed, so a guard that runs after it
/// would author the wrong golden and only complain afterwards. Guard first,
/// then commit the pixels. (The steps-sheet test above had them the other way
/// round until this one arrived; it is now ordered the same way.)
///
/// # What these two baselines constrain: the LAYOUT, not the graph
///
/// **A pixel here is evidence about `layout.positions`, not about
/// `displayed_graph()`.** `render_asset_graph_with_status` walks the layout's
/// positions and looks each id up in the graph, so a graph node with no
/// position is silently skipped — and the window is *sized* from
/// `ProtocolModel::boot_layout`, which always lays out the collapsed graph.
/// A change that puts nodes into the displayed graph without re-laying-out
/// moves nothing on this image, and these two goldens would stay green
/// photographing the picture they were authored against.
///
/// Nothing shipped can reach that today — every fold, drill and flow change
/// calls `recompute_layout` — so this is a note for the next author, not a hole
/// in the current cover. It is live for the per-step explode (one CTE fold per
/// `sql:` step rather than one over the canvas): flipping an id in a set reads
/// like a change to what is drawn, and it is not one until the layout is
/// recomputed. If a new fold ever appears with these two baselines still green,
/// suspect the layout before believing the pixels.
fn cte_surface(mode: Mode, name: &str) {
    let opened = capture_boot(
        protocol_boot_focused(Some(CTE_FOCUS)),
        mode,
        name,
        vec![press(egui::Key::Z, false), press(egui::Key::A, false)],
    );
    let folded = capture_boot(
        protocol_boot_focused(Some(CTE_FOCUS)),
        mode,
        &format!("{name}_folded_reference"),
        Vec::new(),
    );
    assert_ne!(
        opened.as_raw(),
        folded.as_raw(),
        "{name} is pixel-identical to the same window with no keystroke — \
         the fold chord did not dispatch, so this baseline photographs the \
         folded canvas and would pass forever"
    );
    crate::support::gpu_jitter::image_snapshot(&opened, name);
}

#[test]
fn protocol_cte_light_surface() {
    cte_surface(Mode::Light, "protocol_cte_light");
}

#[test]
fn protocol_cte_dark_surface() {
    cte_surface(Mode::Dark, "protocol_cte_dark");
}

/// The hover crosshair still reaches the canvas across the dock.
///
/// The chart pane and the controls rail are two `egui_tiles` panes, and what
/// the pointer does to the chart is drawn by the first over a raster the
/// document between them owns. That is exactly the kind of wiring a
/// re-expression can drop in silence: the crosshair would simply never appear
/// again, and no baseline in this file would notice — none of the seven moves a
/// pointer.
///
/// Two captures, compared over a rectangle **strictly inside the chart raster**
/// so nothing the rail does is in frame:
///
/// - pointer nowhere (the baseline capture's input),
/// - pointer over the chart.
///
/// They must differ, and that difference is the crosshair being drawn. Light
/// only: the plumbing is mode-independent and a dark twin would cost two more
/// GPU captures to re-photograph the same wire.
///
/// # What this test no longer does
///
/// It used to take a **third** capture with a *hover overlay* checkbox clicked
/// off, and assert that one identical to the idle one. There is no such
/// checkbox: the chart answers the pointer, with nothing to arm. The rail-width
/// claim that click carried incidentally — that a settled inspector rail is
/// [`arrangement::INSPECTOR_RAIL_WIDTH`] across and not its floor — is asserted
/// directly in `tests/chart_contract.rs` by
/// `the_settled_inspector_rail_is_as_wide_as_it_declares`, which reads the
/// drawn rect rather than inferring it from where a click landed.
///
/// The rectangle is derived from a headless layout pass ([`chart_layout`])
/// rather than typed in.
#[test]
fn the_hover_crosshair_still_reaches_the_chart_pane() {
    let chart = chart_layout(Mode::Light);
    // Strictly inside the Vello raster, clear of the pane's frame, its header
    // band and the rail beside it.
    let inside_chart = Region::inside(chart, 20.0);
    // The middle of the chart, so both crosshair lines cross `inside_chart`.
    let over_chart = chart.center();

    let idle = shell_capture(Mode::Light, "overlay_idle", Vec::new());
    let hovered = shell_capture(
        Mode::Light,
        "overlay_on",
        vec![move_to(over_chart.x, over_chart.y)],
    );

    assert!(
        region_diff(&idle, &hovered, inside_chart).is_some(),
        "hovering the chart drew nothing — the crosshair no longer reaches the pane"
    );
}

/// One pointer, one crosshair, on the plot the pointer is actually over.
///
/// A dashboard is **one** chart document rendered to **one** raster, and
/// `examples/dashboard.yaml` puts two plots on it side by side. Ink spanning
/// the raster therefore crosses a plot the pointer is nowhere near, and the
/// reading is a crosshair on a plot that has no pointer in it.
///
/// Asked in pixels because that is where the claim lives: the segments are
/// painted through the overlay painter onto the presented texture's rect, so
/// nothing about which plot they cross is visible to an accesskit query or to a
/// layout assertion. `crosshair_segments` in `chart_item.rs` holds the geometry
/// as arithmetic; this holds it as photographs of the shipped surface.
///
/// Four captures of the chart window, compared over rectangles strictly inside
/// each plot's placed rect ([`chart_plot_rects`], derived from a headless
/// layout pass rather than typed in):
///
/// - pointer nowhere — the idle reference,
/// - pointer at the centre of the left plot,
/// - pointer at the centre of the right plot,
/// - pointer at the centre of the left plot, then gone from the window.
///
/// For each hover: the hovered plot must differ from idle (the crosshair drew,
/// so the reading below is not vacuous) and the *other* plot must be byte-
/// identical to idle. Both directions, because a fix that clipped to
/// `plots[0]` rather than to the plot under the pointer passes one of them.
/// Then the departure: with the pointer gone, both plots return to idle.
///
/// Light only, for the reason [`the_hover_crosshair_still_reaches_the_chart_pane`]
/// gives: the geometry is mode-independent and a dark twin would cost four more
/// GPU captures to re-photograph the same arithmetic.
#[test]
fn the_crosshair_is_bounded_by_the_plot_under_the_pointer() {
    let plots = chart_plot_rects(Mode::Light);
    assert_eq!(
        plots.len(),
        2,
        "this test reads one plot against another, so the fixture has to place \
         two — examples/dashboard.yaml is an hconcat of a scatter and a bar chart"
    );
    // Clear of each plot's own boundary, so a segment stopping exactly on the
    // shared edge cannot redden the neighbour through one antialiased pixel,
    // while the rest of the neighbour — including the row the raster-wide line
    // would have crossed — stays inside the region.
    let inside: Vec<Region> = plots.iter().map(|r| Region::inside(*r, 2.0)).collect();

    let idle = shell_capture(Mode::Light, "crosshair_idle", Vec::new());

    for (hovered, other) in [(0usize, 1usize), (1, 0)] {
        let at = plots[hovered].center();
        let over = shell_capture(
            Mode::Light,
            &format!("crosshair_over_plot_{hovered}"),
            vec![move_to(at.x, at.y)],
        );
        assert!(
            region_diff(&idle, &over, inside[hovered]).is_some(),
            "hovering the centre of plot {hovered} at {at:?} drew nothing inside \
             it — the pointer missed the raster or the crosshair is gone, so the \
             neighbour reading below would prove nothing"
        );
        assert_eq!(
            region_diff(&idle, &over, inside[other]),
            None,
            "hovering plot {hovered} changed pixels inside plot {other} (and the \
             hover did land — see above), so the crosshair is drawn across the \
             raster rather than across the plot the pointer is in"
        );
    }

    // The departure. The overlay is painted immediate-mode into the frame, so
    // this cannot regress without a retained layer appearing — which is exactly
    // the mechanism to be told about if one ever does.
    let at = plots[0].center();
    let left = shell_capture(
        Mode::Light,
        "crosshair_pointer_gone",
        vec![move_to(at.x, at.y), vec![egui::Event::PointerGone]],
    );
    for (i, region) in inside.iter().enumerate() {
        assert_eq!(
            region_diff(&idle, &left, *region),
            None,
            "plot {i} still differs from idle after the pointer left the window, \
             so ink from a frame the pointer was in survived it"
        );
    }
}

// ---------------------------------------------------------------------------
// The modal layer — what a capture photographs of an overlay
// ---------------------------------------------------------------------------
//
// These two tests exist because the committed palette baselines spent months
// showing an appearance the product has never had. Every `meridian_egui`
// overlay floats on an `egui::Area`, and an `Area` **fades in**: while the
// fade runs it multiplies the opacity of every shape in its layer — the card's
// fill, its hairline, its shadow and the modal's backdrop scrim together — and
// asks for another frame. The live window gives it one. The capture path used
// to stop one frame after the keystroke, so it photographed the layer at
// roughly a third of its opacity: the chart read straight through the command
// list and the page was barely dimmed. `capture::run_ui_frames` now settles;
// what follows is what stops that from being silently undone, for every modal
// rather than for the one that had a baseline.
//
// Both assertions are exact — no threshold, no tolerance. Neither is a pixel
// baseline, so neither is graded by a picture an agent could regenerate.

/// One modal overlay this window can float, as a test can reach it.
///
/// `area` is the `id_salt` [`MeridianApp`]'s overlay draw hands
/// `meridian_egui::ModalLayer::show`, which `egui::Modal::new` turns into its
/// `Area`'s id — so `Memory::area_rect` under that name gives back the
/// **card**'s rect. The backdrop that fills the rest of the window is a
/// free-floating child ui that never advances the area's cursor, so it is not
/// in that rect; `the_modal_card_rect_is_the_card` pins that rather than
/// trusting it.
///
/// `key` is the keystroke the shell reads off `brightfield_keys::registry()`
/// for that overlay — `space`, `?`, `/`, `cmd-n` and `cmd-,` — so these are
/// spellings of a binding the registry owns, not a second source for it.
struct OverlayCase {
    what: &'static str,
    area: &'static str,
    key: egui::Key,
    /// Whether the keystroke is held with the command key, as `cmd-n` and
    /// `cmd-,` are.
    command: bool,
    /// Whether the card sits on the narrow width rung rather than the default
    /// one. The New Protocol chooser is a short list, so it asks for the
    /// narrow card.
    narrow: bool,
    /// Whether the overlay opens over the protocol graph rather than the
    /// chart. Jump-to-asset is drawn under `graph_on_canvas`.
    protocol: bool,
    /// What opens the overlay instead of `key`, for one no keystroke opens:
    /// the Which Protocol sheet opens when a data file that known Protocols
    /// already read is pushed on the window's open queue, as a double-click in
    /// Finder pushes one. `None` for the keystroke cases.
    prepare: Option<fn(&mut MeridianApp)>,
}

/// Every overlay `MeridianApp::overlay_ui` can draw, on every surface it can
/// draw it on. Kept complete by `every_modal_layer_the_shell_shows_is_covered`,
/// which counts the `ModalLayer::show` call sites in the shell's own source.
const OVERLAY_CASES: &[OverlayCase] = &[
    OverlayCase {
        what: "the command palette over the chart",
        area: "bf-overlay-palette",
        key: egui::Key::Space,
        command: false,
        narrow: false,
        protocol: false,
        prepare: None,
    },
    OverlayCase {
        what: "the Keys sheet over the chart",
        area: "bf-overlay-help",
        key: egui::Key::Questionmark,
        command: false,
        narrow: false,
        protocol: false,
        prepare: None,
    },
    OverlayCase {
        what: "the command palette over the protocol graph",
        area: "bf-overlay-palette",
        key: egui::Key::Space,
        command: false,
        narrow: false,
        protocol: true,
        prepare: None,
    },
    OverlayCase {
        what: "the Keys sheet over the protocol graph",
        area: "bf-overlay-help",
        key: egui::Key::Questionmark,
        command: false,
        narrow: false,
        protocol: true,
        prepare: None,
    },
    OverlayCase {
        what: "quick open over the chart",
        area: "bf-overlay-quick-open",
        key: egui::Key::P,
        command: true,
        narrow: false,
        protocol: false,
        prepare: None,
    },
    OverlayCase {
        what: "quick open over the protocol graph",
        area: "bf-overlay-quick-open",
        key: egui::Key::P,
        command: true,
        narrow: false,
        protocol: true,
        prepare: None,
    },
    OverlayCase {
        what: "the New Protocol location chooser over the chart",
        area: "bf-overlay-new-protocol",
        key: egui::Key::N,
        command: true,
        narrow: true,
        protocol: false,
        prepare: None,
    },
    OverlayCase {
        what: "the New Protocol location chooser over the protocol graph",
        area: "bf-overlay-new-protocol",
        key: egui::Key::N,
        command: true,
        narrow: true,
        protocol: true,
        prepare: None,
    },
    OverlayCase {
        what: "the Preferences sheet over the chart",
        area: "bf-overlay-preferences",
        key: egui::Key::Comma,
        command: true,
        narrow: false,
        protocol: false,
        prepare: None,
    },
    OverlayCase {
        what: "the Preferences sheet over the protocol graph",
        area: "bf-overlay-preferences",
        key: egui::Key::Comma,
        command: true,
        narrow: false,
        protocol: true,
        prepare: None,
    },
    OverlayCase {
        what: "the Which Protocol sheet over the chart",
        area: "bf-overlay-which-protocol",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: false,
        prepare: Some(open_a_file_two_protocols_read),
    },
    OverlayCase {
        what: "the Which Protocol sheet over the protocol graph",
        area: "bf-overlay-which-protocol",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: true,
        prepare: Some(open_a_file_two_protocols_read),
    },
    OverlayCase {
        what: "the Secrets for this run sheet over the chart",
        area: "bf-overlay-secrets-for-run",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: false,
        prepare: Some(ask_for_two_secrets),
    },
    OverlayCase {
        what: "the Secrets for this run sheet over the protocol graph",
        area: "bf-overlay-secrets-for-run",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: true,
        prepare: Some(ask_for_two_secrets),
    },
    OverlayCase {
        what: "the file destination sheet over the chart",
        area: "bf-overlay-destination",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: false,
        prepare: Some(open_file_destination_sheet),
    },
    OverlayCase {
        what: "the file destination sheet over the protocol graph",
        area: "bf-overlay-destination",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: true,
        prepare: Some(open_file_destination_sheet),
    },
    OverlayCase {
        what: "the Add database sheet over the chart",
        area: "bf-overlay-add-database",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: false,
        prepare: Some(open_add_database_sheet),
    },
    OverlayCase {
        what: "the Add database sheet over the protocol graph",
        area: "bf-overlay-add-database",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: true,
        prepare: Some(open_add_database_sheet),
    },
    OverlayCase {
        what: "the reference dataset download confirmation sheet over the chart",
        area: "bf-overlay-reference-join-confirm",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: false,
        prepare: Some(open_reference_join_confirm_sheet),
    },
    OverlayCase {
        what: "the reference dataset download confirmation sheet over the protocol graph",
        area: "bf-overlay-reference-join-confirm",
        key: egui::Key::Enter,
        command: false,
        narrow: false,
        protocol: true,
        prepare: Some(open_reference_join_confirm_sheet),
    },
];

/// Open the Destination sheet over a CSV export step, with no operation behind
/// it: the sheet is drawn from its own state on the Local layer.
fn open_file_destination_sheet(app: &mut MeridianApp) {
    use brightfield_shell::destination_picker::DestinationOptions;
    app.show_destination_sheet(
        DestinationOptions {
            default_ext: "csv",
            allow_directory: false,
            allow_remote: true,
            inside_only: false,
        },
        "orders",
        false,
    );
}

/// Open the Add database sheet, empty, as **Add database** opens it.
fn open_add_database_sheet(app: &mut MeridianApp) {
    app.open_add_database(&egui::Context::default());
}

/// Open the reference-dataset download confirmation sheet over a synthetic
/// dataset above the 100 MB threshold, with no download or cache check behind
/// it: the sheet is drawn from its own state.
fn open_reference_join_confirm_sheet(app: &mut MeridianApp) {
    use brightfield_shell::reference_joins::{
        MatchGrade, MatchVerification, NormalisationRule, ReferenceJoinRequest,
        ReferenceSuggestion, LARGE_REFERENCE_THRESHOLD_BYTES,
    };
    let request = ReferenceJoinRequest {
        suggestion: ReferenceSuggestion {
            source_table: "customers".to_string(),
            source_column: "postcode".to_string(),
            dataset_id: "meridian/gb-postcodes".to_string(),
            dataset_title: "GB Postcodes".to_string(),
            dataset_url: "https://example.invalid/gb-postcodes.parquet".to_string(),
            dataset_sha256: "0".repeat(64),
            target_table_name: "gb_postcodes".to_string(),
            target_key_column: "postcode".to_string(),
            normalisation: NormalisationRule::GbPostcode,
            coarsened: false,
            tidying_note: None,
            sample_distinct: 100,
            matched_distinct: 95,
            overlap: 0.95,
            grade: MatchGrade::Likely,
            verification: MatchVerification::IndexBloom,
            enrichment_columns: vec!["region".to_string(), "country".to_string()],
            licence_spdx: "OGL-UK-3.0".to_string(),
            licence_title: "Open Government Licence v3.0".to_string(),
            attribution: "Contains OS data".to_string(),
            download_bytes: LARGE_REFERENCE_THRESHOLD_BYTES + 20 * 1024 * 1024,
            bundled: false,
            cached_locally: false,
            has_geometry: false,
        },
        source_columns: vec!["postcode".to_string()],
    };
    app.show_reference_join_confirm_sheet(PathBuf::from("/surfaces/protocol"), request);
}

/// Open Secrets for this run over a Protocol that needs two secrets nothing
/// supplies, with no run behind it: the sheet is drawn from its own state.
fn ask_for_two_secrets(app: &mut MeridianApp) {
    use brightfield_shell::secret_check::{CheckConsumer, CheckEntry};
    let entry = |env: &str, slot: &str| CheckEntry {
        env_var: env.to_string(),
        required: true,
        sensitive: true,
        present: false,
        consumers: vec![CheckConsumer {
            where_used: "step:fetch".to_string(),
            slot: slot.to_string(),
            group_hint: None,
        }],
    };
    let (key, token) = (entry("API_KEY", "key"), entry("API_TOKEN", "token"));
    app.show_secrets_run_sheet(PathBuf::from("/surfaces/protocol"), &[&key, &token]);
}

/// Push onto `app`'s open queue a data file two Protocols in the scratch
/// Protocols folder read, which opens the Which Protocol sheet on the next
/// frame. The two are records only, a manifest and the record of their source
/// each, which is all the look for a file's Protocols reads; the file is never
/// opened.
fn open_a_file_two_protocols_read(app: &mut MeridianApp) {
    static FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let file = FILE.get_or_init(|| {
        let data = std::env::temp_dir().join(format!("bf-surf-data-{}", std::process::id()));
        std::fs::create_dir_all(&data).expect("a scratch data folder");
        let file = data.join("readings.csv");
        std::fs::write(&file, "day,reading\n2026-01-05,5\n").expect("the data file");
        let root = brightfield_shell::protocols_dir::root();
        for name in ["readings", "readings-2"] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).expect("a scratch Protocol");
            std::fs::write(
                dir.join("arcform.yaml"),
                format!("name: {name}\nsteps: []\n"),
            )
            .expect("its manifest");
            let record = serde_json::json!({
                "dir": dir.to_string_lossy(),
                "tables": [{
                    "name": "readings",
                    "file": file.to_string_lossy(),
                    "part": null,
                    "schema": null,
                    "reader": "csv",
                }],
                "skipped": [],
            });
            std::fs::write(dir.join(".sources.json"), record.to_string()).expect("its sources");
        }
        file
    });
    app.open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            file.clone(),
        ));
}

impl OverlayCase {
    /// The press that opens this overlay: the key alone, or the key with the
    /// command key held for the chords that carry it.
    fn opening_keystroke(&self) -> Vec<egui::Event> {
        if self.prepare.is_some() {
            return Vec::new();
        }
        if !self.command {
            return press(self.key, false);
        }
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key: self.key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            })
            .collect()
    }

    /// The width the card is meant to have, off the rung it sits on.
    fn card_width(&self) -> f32 {
        let t = &meridian_egui::TOKENS;
        if self.narrow {
            t.modal_width_narrow
        } else {
            t.modal_width_default
        }
    }

    /// A per-case, per-mode capture name. Two tests open the same case under
    /// the same name, so it is [`scratch`] that keeps their PNGs apart.
    fn tag(&self, mode: Mode, state: &str) -> String {
        format!(
            "{}_{}_{}_{state}",
            self.area,
            if self.protocol { "protocol" } else { "chart" },
            if mode.is_dark() { "dark" } else { "light" },
        )
    }

    /// The boot this overlay opens over, composed in the mode being
    /// photographed — the same pairing `shell_capture` and `protocol_capture`
    /// use, so the rects read off it are the rects in the picture.
    fn boot(&self, mode: Mode) -> Boot {
        hermetic_protocols_folder();
        if self.protocol {
            protocol_boot()
        } else {
            let spec = fixture("examples/dashboard.yaml");
            let composed = compose_spec_in_mode(spec.to_str().expect("utf-8 fixture path"), mode)
                .unwrap_or_else(|e| panic!("compose {}: {e}", spec.display()));
            Boot::charts(composed)
        }
    }

    /// The window with this overlay open, the same window with it closed, and
    /// the rect the card was given.
    fn open(&self, mode: Mode) -> OpenOverlay {
        let script = vec![self.opening_keystroke()];
        let (open, closed) = if let Some(prepare) = self.prepare {
            let capture = |state: &str, prepare: fn(&mut MeridianApp)| {
                let boot = self.boot(mode);
                let size = boot.window_size();
                let out = scratch(&self.tag(mode, state));
                capture_png_prepared(
                    WindowCapture {
                        boot,
                        layout: brightfield_shell::startup::default_layout(),
                        mode,
                        scale: SCALE,
                        size,
                        out: &out,
                        script: Vec::new(),
                    },
                    prepare,
                )
                .unwrap_or_else(|e| panic!("capture {}: {e}", self.what));
                read_rgba(&out)
            };
            (capture("open", prepare), capture("closed", |_| {}))
        } else if self.protocol {
            (
                protocol_capture(mode, &self.tag(mode, "open"), script),
                protocol_capture(mode, &self.tag(mode, "closed"), Vec::new()),
            )
        } else {
            (
                shell_capture(mode, &self.tag(mode, "open"), script),
                shell_capture(mode, &self.tag(mode, "closed"), Vec::new()),
            )
        };
        assert_ne!(
            open.as_raw(),
            closed.as_raw(),
            "{}: the capture with the opening keystroke is pixel-identical to \
             the one without it, so the keystroke opened nothing and every \
             assertion below would be about a window with no overlay in it",
            self.what
        );
        let (card, keys_hint) = self.layout(mode);
        OpenOverlay {
            card,
            keys_hint,
            open,
            closed,
        }
    }

    /// The rect the card was given, off a real layout pass over the same frame
    /// schedule `capture::run_ui_frames` runs — a warm-up frame, the script,
    /// then settle frames until the window stops asking for another. No GPU
    /// and no capture, so this is the geometry and nothing else.
    ///
    /// Read out of egui's own area store rather than reconstructed from the
    /// width and padding tokens: a reconstruction agrees with the card right
    /// up until the chrome changes, and then it agrees with nothing. A rect
    /// that pointed anywhere but the card would redden both assertions below
    /// rather than quieten them — each looks *inside* it for card fill.
    fn card_rect(&self, mode: Mode) -> egui::Rect {
        self.layout(mode).0
    }

    /// [`Self::card_rect`], and with it where the closed window's status band
    /// drew its right end, read off the frame before the opening keystroke:
    /// the run status and the line saying where the keys are listed, as one
    /// rect. The band takes that line away under an overlay and the run
    /// status moves into its room, so those pixels are the one place outside
    /// the card where the open window is not the closed one under the scrim.
    fn layout(&self, mode: Mode) -> (egui::Rect, Option<egui::Rect>) {
        let boot = self.boot(mode);
        let (w, h) = boot.window_size();
        let mut app = MeridianApp::headless(boot, mode);
        if let Some(prepare) = self.prepare {
            prepare(&mut app);
        }
        let ctx = egui::Context::default();
        let screen = egui::vec2(w, h);
        let raw = |events: Vec<egui::Event>| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            let id = input.viewport_id;
            input
                .viewports
                .entry(id)
                .or_default()
                .native_pixels_per_point = Some(SCALE);
            input
        };
        // The closed window's own frame, in a window nothing was prepared in:
        // a prepared overlay is open from the first frame.
        let keys_hint = {
            let mut app = MeridianApp::headless(self.boot(mode), mode);
            let _ = egui::Context::default().run_ui(raw(Vec::new()), |ui| app.draw(ui));
            let rail = app.rail();
            let end_of = |id: &str| {
                rail.rects
                    .iter()
                    .find(|(drawn, _)| *drawn == id)
                    .map(|(_, rect)| *rect)
            };
            end_of(brightfield_shell::window::KEYS_HINT_STATUS_ID).map(|hint| {
                end_of(brightfield_shell::window::RUN_STATUS_ID).map_or(hint, |run| hint.union(run))
            })
        };
        let _ = ctx.run_ui(raw(Vec::new()), |ui| app.draw(ui));
        let _ = ctx.run_ui(raw(self.opening_keystroke()), |ui| app.draw(ui));
        for _ in 0..SETTLE_CAP {
            let out = ctx.run_ui(raw(Vec::new()), |ui| app.draw(ui));
            if !out
                .viewport_output
                .values()
                .any(|v| v.repaint_delay.is_zero())
            {
                break;
            }
        }
        let card = ctx
            .memory(|m| m.area_rect(egui::Id::new(self.area)))
            .unwrap_or_else(|| {
                panic!(
                    "{}: no egui Area named {} after the opening keystroke, so \
                     the overlay never opened in the layout pass",
                    self.what, self.area
                )
            });
        (card, keys_hint)
    }
}

/// Point the Protocols folder at an empty scratch folder for this process, so
/// the New Protocol chooser and the Preferences sheet list and name the same
/// folder on every machine rather than reading the home directory. The Which
/// Protocol cases write two record-only Protocols into it
/// (`open_a_file_two_protocols_read`); the New Protocol chooser lists the
/// folder's groups and not its Protocols, so its card is unchanged by them.
fn hermetic_protocols_folder() {
    static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let folder = FOLDER.get_or_init(|| {
        // Deep and long on purpose, as a macOS per-user temp path is: the Preferences sheet must
        // keep its width rung whatever the folder's path, so it elides the path's middle.
        let dir = std::env::temp_dir()
            .join("a-long-folder-name-for-the-surfaces-test")
            .join(format!("bf-surf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch Protocols folder");
        dir
    });
    std::env::set_var(brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR, folder);
}

/// The settle budget the layout passes here use. It mirrors
/// `capture::MAX_SETTLE_FRAMES` in intent rather than sharing the constant,
/// because this is a layout pass with no renderer: what matters is that it is
/// far past `Style::animation_time`, not that it is the same number.
const SETTLE_CAP: usize = 240;

/// A capture of one overlay open, the same window with it closed, and the
/// card's rect.
struct OpenOverlay {
    open: image::RgbaImage,
    closed: image::RgbaImage,
    card: egui::Rect,
    /// Where the closed window's status band drew its right end, the run
    /// status and the line saying where the keys are listed, when it drew
    /// that line.
    keys_hint: Option<egui::Rect>,
}

/// `src`, an egui premultiplied colour, composited over the 8-bit `dst` the
/// way `egui_wgpu` does it: `One` / `OneMinusSrcAlpha` straight into a
/// non-sRGB target, so the arithmetic is `src + dst * (1 - src.a)` on the
/// stored gamma bytes with one rounding at the end.
///
/// Exact, not approximate. Measured against both the offscreen capture and a
/// screenshot of the live window: the scrim over the light page tone is
/// (209, 208, 207) in all three.
fn composited(dst: &image::Rgba<u8>, src: egui::Color32) -> [u8; 3] {
    let keep = 1.0 - f32::from(src.a()) / 255.0;
    let mut out = [0u8; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let premultiplied = f32::from(src.to_array()[i]);
        *o = (premultiplied + f32::from(dst.0[i]) * keep).round() as u8;
    }
    out
}

/// The token scrim a `ModalLayer` backdrop paints, in `mode`.
fn scrim(mode: Mode) -> egui::Color32 {
    brightfield_shell::design::to_color32(meridian_design::semantic(mode.is_dark()).surfaces.scrim)
}

/// The token surface a modal card fills with, in `mode`.
fn overlay_surface(mode: Mode) -> egui::Color32 {
    brightfield_shell::design::to_color32(
        meridian_design::semantic(mode.is_dark()).surfaces.overlay,
    )
}

/// How far the card's modal shadow reaches past its own rect — blur, plus
/// spread, plus however far the offset pushes it — read off the same
/// `Visuals::window_shadow` `card_frame` hands the frame.
fn shadow_reach(mode: Mode) -> f32 {
    let s = brightfield_shell::design::meridian_visuals(mode).window_shadow;
    let offset = s.offset.iter().map(|o| o.unsigned_abs()).max().unwrap_or(0);
    f32::from(s.blur) + f32::from(s.spread) + f32::from(offset)
}

/// The card's three **inner padding bands**: the strip between the hairline and
/// the title row, and the left and right gutters between the hairline and the
/// content, each inset past the hairline and past the card's corner at both
/// ends, so no band reaches the antialiased curve of a corner.
///
/// Blank by construction — `card_frame` opens the card with
/// `Margin::same(modal_padding)` and `chrome_contents` draws the title first —
/// so each of the three is pure card fill whatever the card holds, which
/// `every_modal_card_is_opaque_over_whatever_it_covers` asserts of each in
/// turn.
///
/// **Three rather than one, because no single one of them crosses varying
/// window on every case.** Measured over the five overlay cases in both modes:
/// the palette over the chart has a flat window behind its top band and a
/// varying one behind both gutters; the palette over the protocol graph is the
/// other way round. A test pinned to either band alone is vacuous on one of
/// those two, which is what the caller's own guard says when it fires.
fn card_padding_bands(card: egui::Rect) -> [Region; 3] {
    let t = &meridian_egui::TOKENS;
    let inset = 1.0 + meridian_design::radius::PANEL;
    // Stay 1 px clear of both the outer surface ring and the inner content edge
    // so antialiased glyphs or rules on the 0.5 px frame boundary cannot bleed
    // into the pure-padding opacity check.
    [
        Region {
            x0: (card.min.x + inset).ceil() as u32,
            y0: (card.min.y + 1.0).ceil() as u32,
            x1: (card.max.x - inset).floor() as u32,
            y1: (card.min.y + t.modal_padding - 1.0).floor() as u32,
        },
        Region {
            x0: (card.min.x + 1.0).ceil() as u32,
            y0: (card.min.y + inset).ceil() as u32,
            x1: (card.min.x + t.modal_padding - 1.0).floor() as u32,
            y1: (card.max.y - inset).floor() as u32,
        },
        Region {
            x0: (card.max.x - t.modal_padding + 1.0).ceil() as u32,
            y0: (card.min.y + inset).ceil() as u32,
            x1: (card.max.x - 1.0).floor() as u32,
            y1: (card.max.y - inset).floor() as u32,
        },
    ]
}

/// **The fill half.** Inside a modal card, what is drawn does not depend
/// on what is behind it — which is the whole of what "opaque" means and the
/// exact property the fade-in defect broke.
///
/// Stated without needing a second background: over the card's blank padding
/// band the open capture must be **one colour**, and that colour must be the
/// overlay surface token. A card drawn at any opacity below 1 shows the
/// varying window underneath and is not one colour.
///
/// The guard is what keeps it honest. Light mode's chart surface and its
/// overlay surface are deliberately the same tone (`semantic.rs` says so in
/// those words), so a card sitting over flat background would read as one
/// colour whether it were opaque or absent. So **at least one** of the three
/// bands has to vary in the closed capture, and the test says so when none
/// does; the front-side assertion is then made over all three, because a band
/// that is card fill is card fill whether or not it is the one carrying the
/// guard.
#[test]
fn every_modal_card_is_opaque_over_whatever_it_covers() {
    for mode in [Mode::Light, Mode::Dark] {
        for case in OVERLAY_CASES {
            let shot = case.open(mode);
            let bands = card_padding_bands(shot.card);
            for band in bands {
                assert!(
                    band.x1 > band.x0 && band.y1 > band.y0,
                    "{} in {mode:?}: the padding band {band:?} came out empty \
                     from card rect {:?}",
                    case.what,
                    shot.card
                );
            }

            let behind: Vec<Option<[u8; 4]>> = bands
                .iter()
                .map(|b| uniform_colour(&shot.closed, *b))
                .collect();
            assert!(
                behind.iter().any(Option::is_none),
                "{} in {mode:?}: the window behind every one of the card's \
                 padding bands is one flat colour ({behind:?}), so none of them \
                 can tell an opaque card from a missing one — the bands are \
                 {bands:?} of card {:?}",
                case.what,
                shot.card
            );

            for band in bands {
                let drawn = uniform_colour(&shot.open, band);
                assert_eq!(
                    drawn,
                    Some(overlay_surface(mode).to_array()),
                    "{} in {mode:?}: the card's padding band is not one flat \
                     overlay-surface tone, so the fill is not being drawn \
                     opaque and the window is reading through the card. Band \
                     {band:?} of card {:?}",
                    case.what,
                    shot.card
                );
            }
        }
    }
}

/// The colour the whole of `r` is, or `None` if more than one appears there.
fn uniform_colour(img: &image::RgbaImage, r: Region) -> Option<[u8; 4]> {
    let first = img.get_pixel(r.x0, r.y0).0;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            if img.get_pixel(x, y).0 != first {
                return None;
            }
        }
    }
    Some(first)
}

/// **The backdrop half.** Outside the card, every pixel is the scrim
/// token composited over the pixel the closed window had there — exactly, with
/// no tolerance.
///
/// One part of the closed window is not under the scrim: the status band's
/// right end. The band takes its line saying where the keys are listed away
/// while an overlay holds the keys, and the run status moves into its room,
/// so the pixels of that end are left out of the comparison.
/// `the_keys_hint_is_not_drawn_while_a_field_or_an_overlay_takes_the_keys`
/// holds what the band draws there.
///
/// Three failures redden this and they are the three worth having: a backdrop
/// that stops being painted (the open window equals the closed one), a
/// backdrop painted at a fraction of its opacity (which is what the fade-in
/// defect did, and what a pixel baseline could not tell from a token change),
/// and a scrim token that changes without the pictures being re-shot.
#[test]
fn every_modal_backdrop_is_exactly_the_scrim_token_over_the_page() {
    let mut hints = 0u32;
    for mode in [Mode::Light, Mode::Dark] {
        for case in OVERLAY_CASES {
            let shot = case.open(mode);
            let keep_out = shot.card.expand(shadow_reach(mode) + 1.0);
            let tone = scrim(mode);
            // The band's right end, a pixel wider each way for its glyphs'
            // edges.
            let hint = shot.keys_hint.map(|rect| rect.expand(1.0));
            let mut hint_ink = 0u32;

            let mut looked = 0u32;
            let mut wrong = 0u32;
            let mut changed = 0u32;
            let mut first = None;
            for y in 0..shot.open.height() {
                for x in 0..shot.open.width() {
                    if keep_out.contains(egui::pos2(x as f32, y as f32)) {
                        continue;
                    }
                    let was = shot.closed.get_pixel(x, y);
                    let now = shot.open.get_pixel(x, y);
                    if hint.is_some_and(|rect| rect.contains(egui::pos2(x as f32, y as f32))) {
                        if now.0 != was.0 {
                            hint_ink += 1;
                        }
                        continue;
                    }
                    looked += 1;
                    if now.0 != was.0 {
                        changed += 1;
                    }
                    if now.0[..3] != composited(was, tone) {
                        wrong += 1;
                        first.get_or_insert((x, y, was.0, composited(was, tone), now.0));
                    }
                }
            }

            assert!(
                looked > 0,
                "{} in {mode:?}: the card and its shadow cover the whole \
                 window, so there is nowhere to read the backdrop",
                case.what
            );
            if let Some(rect) = hint {
                assert!(
                    hint_ink > 0,
                    "{} in {mode:?}: no pixel at {rect:?} changed when the overlay \
                     opened, where the status band's right end is recorded, so \
                     the rect left out of the comparison is not that end's",
                    case.what
                );
                hints += 1;
            }
            assert!(
                changed > 0,
                "{} in {mode:?}: not one of {looked} pixels outside the card \
                 changed when the overlay opened, so no backdrop was painted \
                 at all",
                case.what
            );
            assert_eq!(
                wrong, 0,
                "{} in {mode:?}: {wrong} of {looked} pixels outside the card \
                 are not the scrim token {tone:?} composited over the closed \
                 window. First at {first:?} — (x, y, closed, expected, drawn). \
                 A backdrop at partial opacity looks exactly like this",
                case.what
            );
        }
    }
    assert!(
        hints > 0,
        "no closed window's status band said where the keys are listed, so the \
         end this test reads round was never drawn"
    );
}

/// The rect [`OverlayCase::card_rect`] reads back is the card and not the
/// whole window — the assumption both assertions above are built on, pinned
/// rather than trusted.
///
/// `egui::Modal` draws its backdrop into a child ui whose rect it leaves out
/// of the cursor, so the area's own min-rect is the card frame. If a future
/// egui folds that child in, the rect becomes the viewport, the padding band
/// lands on window chrome, and this test says why before the other two fail
/// obscurely.
#[test]
fn the_modal_card_rect_is_the_card() {
    for case in OVERLAY_CASES {
        let card = case.card_rect(Mode::Light);
        let (w, h) = case.boot(Mode::Light).window_size();
        assert!(
            card.width() < w && card.height() < h,
            "{}: the area rect {card:?} is the whole {w}x{h} window, not the \
             card — the backdrop child is being folded into the area's rect",
            case.what
        );
        assert!(
            (card.width() - case.card_width()).abs() <= 2.0,
            "{}: the card is {} wide against its modal width rung of {}, so \
             the rect is not the card frame",
            case.what,
            card.width(),
            case.card_width()
        );
    }
}

/// A modal layer the crate shows that the assertions above deliberately do not
/// reach, and why. An entry here is a disclosed gap, not a covered one.
const UNCHECKED_MODALS: &[(&str, &str)] = &[
    (
        "gallery-modal",
        "the component gallery's own specimen card: the floating half of a demo \
         that rests docked, reached by a control in a dev-flagged pane, on the \
         narrow width rung rather than the default one the two assertions read. \
         It floats on the same egui::Modal as the rest, so the settle in \
         capture::run_ui_frames reaches it; what it has is no baseline of its \
         own — the gallery gate's two goldens pin the docked card, not this",
    ),
    (
        "bf-overlay-close-question",
        "the question a close request raises over a window that carries an \
         unsaved chart edit. It opens from a close request, not a keystroke, \
         and an OverlayCase opens its overlay with its `key` field over a \
         window with no edit to ask about, so this harness cannot drive it. \
         Its baseline pair, light and dark, is close_question_baseline.rs's: \
         a window driven by clicks, with the question opened after the script \
         by capture_png_staged, since no input event carries a close request. \
         What this harness checks of the others and that pair does not is the \
         scrim composited over the window and the card's width rung",
    ),
    (
        "bf-overlay-default-app",
        "the question the first launch from the app asks once, whether to make \
         Brightfield the default app for CSV, Parquet and DuckDB files. It opens \
         at the launch, not from a keystroke, and only when the window is built \
         as a launch that can ask macOS and the Preferences file keeps no answer. \
         An OverlayCase's window is built as neither, and this harness leaves the \
         Preferences file where the Mac keeps it, so a case could not raise the \
         question without reading that file. Its behaviour is preferences.rs's: \
         the_default_app_question_is_asked_once_and_remembered, \
         accepting_the_default_app_question_asks_macos_and_is_remembered, \
         a_launch_not_from_the_app_leaves_the_question_unasked and \
         the_question_waits_out_another_sheet. It is shown through ModalLayer on \
         the narrow rung, so its scrim and width are the layer's; what it has is \
         no baseline of its own",
    ),
    (
        "bf-overlay-sources-browser",
        "the sources browser sheet, opened on ModalLayer's viewport-sized Sheet rung \
         rather than the fixed default rung the overlay-case width check expects. \
         Its four baselines (CSV and folder canvas, light and dark) live in \
         sources_browser_view.rs; it floats on ModalLayer with the token scrim and \
         card_frame",
    ),
    (
        "bf-overlay-adding",
        "the sheet that stands while sources are being added to a Protocol. It is up \
         only while a worker adds them, not from a keystroke, so an OverlayCase, \
         which presses a key over a booted fixture, cannot hold it open. Its \
         behaviour is sources_browser_view.rs's: \
         an_adds_sheet_stays_while_the_window_holds_its_protocol and \
         an_open_that_takes_an_adds_place_lands_though_the_add_ends_first. It is \
         shown through ModalLayer on the narrow rung, so its scrim and width are \
         the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-organise-joins",
        "the organise sheet over a Protocol's joins, opened by `o`. It opens only \
         over a model pane of two tables or more, which only a folder opened and \
         run through arc makes, while an OverlayCase presses its key over a booted \
         chart or Protocol graph that has no model pane; there `o` opens nothing \
         and says so. Its behaviour is organise_joins.rs's, over the retail \
         extract. It is shown through ModalLayer on the default rung, so its scrim \
         and width are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-share-protocol",
        "the Save a copy to share dialog, opened by `share-protocol` (unbound). It \
         opens only over a Protocol folder on disk whose manifest Share can read, \
         while an OverlayCase presses a key over a booted chart or contract fixture \
         with no Protocol folder behind it. Its behaviour is share_protocol_window.rs's. \
         It is shown through ModalLayer on the default rung, so its scrim and width \
         are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-which-chart",
        "the Which chart sheet, raised by Chart over a table that several charts \
         or dashboards read. It opens only over a Protocol folder whose `charts/` \
         or `dashboards/` hold a reader of that table beside its generated \
         dashboard, while an OverlayCase presses a key over a booted chart or \
         contract fixture with no Protocol folder behind it. Its behaviour is \
         which_chart.rs's. It is shown through ModalLayer, so its scrim and width \
         are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-asset-confirm",
        "the Download confirmation sheet, raised by Run or the canvas band's \
         Download & run over a trusted Protocol whose steps read a large \
         downloaded pack the computer lacks. It opens only after arc's check of \
         that Protocol's packs answers, while an OverlayCase presses a key over a \
         booted chart or contract fixture with no Protocol folder behind it. Its \
         behaviour is assets_preflight_flow.rs's. It is shown through ModalLayer, \
         so its scrim and width are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-downloaded-assets",
        "the Downloaded assets sheet, opened by `open-downloaded-assets` \
         (unbound), Preferences Manage…, the app menu, the Download confirmation sheet, \
         the missing-pack banner, or an active download in the title band. It has no \
         dedicated keystroke for an OverlayCase to press. Its behaviour is \
         downloaded_assets_sheet.rs's. It is shown through ModalLayer on the default \
         rung, so its scrim and width are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-credentials",
        "the Credentials sheet, opened by `open-credentials` (unbound), Preferences \
         Manage…, or the app menu (`OpenQueue::ask_credentials`). It has no dedicated \
         keystroke for an OverlayCase to press. Its behaviour is credentials_sheet.rs's. \
         It is shown through ModalLayer on the default rung, so its scrim and width are \
         the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-rename-chart",
        "the Rename chart name field, opened by ⇧F2. It opens only over a draft \
         or a saved chart or dashboard file of a Protocol folder, other than the \
         table's own generated dashboard, while an OverlayCase presses a key over \
         a booted chart or contract fixture with no Protocol folder behind it. \
         Its behaviour is rename_chart.rs's. It is shown through ModalLayer, so \
         its scrim and width are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-add-layer",
        "the table picker behind the shelf's + Add layer, which opens only over an \
         editable chart of a Protocol with a table, while an OverlayCase presses a \
         key over a booted chart or contract fixture with no Protocol behind it. \
         Its behaviour is shelf_own_table_layer.rs's and \
         chart_second_table_layer.rs's. It is shown through ModalLayer, so its scrim and width are the layer's; \
         what it has is no baseline of its own",
    ),
    (
        "bf-overlay-add-to-dashboard",
        "the Add to dashboard list, opened by ⇧⌘D. It opens only over a saved \
         chart file of a Protocol folder, while an OverlayCase presses a key over \
         a booted chart or contract fixture with no Protocol folder behind it. \
         Its behaviour is add_chart_to_dashboard.rs's. It is shown through \
         ModalLayer, so its scrim and width are the layer's; what it has is no \
         baseline of its own",
    ),
    (
        "bf-overlay-export-report-confirm",
        "the failed-premise-check confirmation modal raised by `export-report-pdf` \
         (unbound) over a Protocol whose bound report contains failing or unrun \
         narrative guards. An OverlayCase presses a key over a booted fixture with \
         no failing guarded report. Its behaviour is tested by \
         report_view.rs::export_report_pdf_with_failed_guard_prompts_confirmation_before_writing. \
         It is shown through ModalLayer on the default rung, so its scrim and width \
         are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-paste-table",
        "the Paste a table sheet, raised by a paste or `paste-table`. It opens only \
         over a Protocol of the reader's own with a table on the clipboard, while an \
         OverlayCase presses a key over a booted chart or contract fixture with \
         neither. Its behaviour is paste_a_table.rs's. It is shown through \
         ModalLayer, so its scrim and width are the layer's; what it has is no \
         baseline of its own",
    ),
    (
        "bf-overlay-marks",
        "the list behind `mark-rows-shown` and `show-marked-rows`. It opens only over \
         a loaded table of a Protocol's folder, while an OverlayCase presses a key \
         over a booted chart or contract fixture with no Protocol folder behind it. \
         Its behaviour is row_marks.rs's. It is shown through ModalLayer, so its \
         scrim and width are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-destination",
        "the Destination modal opened to pick a local or remote output path before \
         or while configuring a file-writing operation or operator. It opens only \
         over an editable Protocol folder when starting a sink form or clicking \
         Browse, while an OverlayCase presses a key over a booted chart or contract \
         fixture. Its behaviour is destination_picker.rs's and \
         operator_parquet_export.rs's. It is shown through ModalLayer, so its scrim \
         and width are the layer's; what it has is no baseline of its own",
    ),
    (
        "bf-overlay-reference-join-confirm",
        "the 100 MB reference-dataset download confirmation modal opened when \
         accepting a large hosted reference join suggestion. It opens only over a \
         Protocol with a large candidate reference dataset, while an OverlayCase \
         presses a key over a booted chart or contract fixture. Its behaviour is \
         reference_joins.rs's. It is shown through ModalLayer, so its scrim and \
         width are the layer's; what it has is no baseline of its own",
    ),
];

/// [`OVERLAY_CASES`] plus [`UNCHECKED_MODALS`] account for the
/// `ModalLayer::show` call sites in this crate's whole `src/`.
///
/// **Read at run time from the source directory, not from a list of files.**
/// The first cut of this test read `window.rs` with `include_str!` and was
/// green while `gallery.rs` showed a fourth modal it could not see — an
/// enumeration that names the files it looks in goes stale the day a modal
/// lands in a fifth one. Walking `src/` is immune to that shape: a new call
/// site in a new file reddens this test whichever file it is in.
///
/// The failure being kept out: the palette pair corrected while the next
/// modal's baseline goes on showing the artefact.
#[test]
fn every_modal_layer_the_shell_shows_is_covered() {
    let mut shown: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut files = 0usize;
    let mut stack = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            files += 1;
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            for (i, m) in source.match_indices("ModalLayer::show(") {
                // The id salt is the call's second argument: a string literal,
                // or the name of a `&str` const this file declares.
                let rest = &source[i + m.len()..];
                let salt = rest
                    .split_once(',')
                    .map(|(_, after)| after.trim_start())
                    .unwrap_or_else(|| {
                        panic!(
                            "{}: a ModalLayer::show with no second argument — \
                             this scan reads the id salt to name the layer",
                            path.display()
                        )
                    });
                let name = if let Some(literal) = salt.strip_prefix('"') {
                    literal
                        .split_once('"')
                        .expect("an unterminated id-salt literal")
                        .0
                        .to_owned()
                } else {
                    let ident: String = salt
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    let declared = format!("const {ident}: &str = \"");
                    let at = source.find(&declared).unwrap_or_else(|| {
                        panic!(
                            "{}: a ModalLayer::show whose id salt `{ident}` is \
                             neither a string literal nor a `&str` const of the \
                             same file — this scan reads the salt to name the layer",
                            path.display()
                        )
                    });
                    source[at + declared.len()..]
                        .split_once('"')
                        .expect("an unterminated id-salt const")
                        .0
                        .to_owned()
                };
                shown.insert(name);
            }
        }
    }
    assert!(
        files > 0,
        "the scan read no .rs file at all under src/, so it is not looking \
         where the shell's modals are"
    );

    let mut accounted: std::collections::BTreeSet<String> =
        OVERLAY_CASES.iter().map(|c| (*c.area).to_owned()).collect();
    accounted.extend(UNCHECKED_MODALS.iter().map(|(id, _)| (*id).to_owned()));
    assert_eq!(
        shown, accounted,
        "the modal layers this crate's src/ shows and the ones OVERLAY_CASES \
         checks or UNCHECKED_MODALS excuses have drifted apart. A new overlay \
         belongs in one of the two, and the second needs its reason written \
         down beside it"
    );
}

//! `brightfield-shot` — headless real-UI capture (Tier-2 of the loop).
//!
//! Boots the real egui shell over a spec, renders the whole window through
//! egui_wgpu into an offscreen texture, and writes a PNG — no display required.
//! This is the capability the gpui host never had: an agent edits the UI and
//! sees the actual pixels, including scripted keystrokes driving the view.
//!
//! The window holds both views; the spec decides which of them opens:
//! - a **Mosaic dashboard** (`--spec dashboard.yaml`) → the chart workbench;
//! - a **Protocol manifest** (`arcform.yaml`, with `BRIGHTFIELD_PROTOCOL_OFFLINE=1`)
//!   → the Protocol panel (dock + DAG + outline + inspector + steps).
//!
//! One capture path serves both. This binary used to sniff the spec itself and
//! branch into a second capture function over a second shell — the same fork
//! the live window carried, spelled again.
//!
//! Usage:
//!
//! ```text
//! brightfield-shot --spec S.yaml --out out.png
//!                  [--size WxH] [--scale N] [--theme system|light|dark]
//!                  [--script keys.ndjson] [--force-sample N]
//!                  [--flow vertical|horizontal] [--focus <dotted-id>]
//!                  [--crop WxH+X+Y] [--shelf]
//! brightfield-shot --gallery <component-id> --out out.png
//!                  [--size WxH] [--scale N] [--theme system|light|dark]
//! brightfield-shot --clip <data file> --out out.mp4|out.webm
//!                  [--size WxH] [--scale N] [--theme system|light|dark]
//! ```
//!
//! `--clip` records a video of the first hour over one data file: the file
//! dropped on the front door, its dashboard, a brush, the chart copied
//! ([`brightfield_shell::clip`]). The window is the size `--spec` photographs
//! that file at, so the still fits the clip as its poster. It needs `ffmpeg`,
//! the `brightfield-shell` binary built beside this one, which makes the
//! file's Protocol, and the FineType bundle, without which no column names its
//! type. What the window writes goes to a temporary folder, removed after.
//!
//! `--flow` / `--focus` apply to the Protocol panel: the reading axis (vertical
//! by default) and the boot selection (the dotted asset id a click would target,
//! so a scripted `za`/`Enter` has a cursor to act on).
//!
//! `--shelf` draws the chart shelf, as the live window does. A picture leaves
//! it out otherwise, since it is a control and no part of the chart.
//!
//! `--crop WxH+X+Y` (ImageMagick geometry order: size then offset) trims the
//! written PNG to one rectangle after the capture completes — the whole window
//! is still rendered and read back, only the file on disk is smaller. It exists
//! so a published picture of one region (the protocol frame's title bar,
//! outline rail and graph, say, without the operator rail or the steps band)
//! is a build output rather than a manual crop somebody did once in an image
//! editor. The crop runs against whatever the capture produced, so a rectangle
//! that no longer fits inside a changed layout is a hard error naming the
//! capture's actual size, not a silently wrong picture.
//!
//! `--force-sample N` draws one row in N — a power of two — through the same
//! pushed-down clause the renderer reaches for above its drawable ceiling, and
//! draws the sampling notice in the plot's own ink. It exists so ONE spec can
//! produce a complete PNG and a sampled PNG over the SAME rows: judging the
//! treatment against a different, denser dataset would confound it with the
//! density. Combine with `--vello-only` to see what a chart-only export keeps
//! — the notice is in the scene precisely so it travels with the chart, which
//! a banner would not.
//!
//! A colour channel is sampled like any other: the domain order is the
//! category's own text rather than the order the rows arrived in, and the
//! unsampled query supplies the value set, so a class the sample drops keeps
//! its palette slot for the classes after it.
//!
//! A band axis keeps its order the same way, and a linear, logarithmic or
//! stepped colour scale runs between the ends of the unsampled rows.
//!
//! It still **refuses** a plot when one of those could not be measured, when a
//! sampled mark feeds a quantile colour scale, or when it has an opacity column
//! without `opacityDomain` or a radius column without both `rDomain` and
//! `rRange`, and says which channel. The sampled render would draw a value differently from the complete
//! one, under a notice that says only how many rows were drawn.
//!
//! # A degraded protocol render says so, on stderr
//!
//! A protocol whose models could not all be read draws what it can — one
//! opaque chip in place of the statements inside the step — rather than
//! refusing. That is deliberate, and it is a failure mode an unattended caller
//! could not otherwise see: the picture looks finished, the step count is
//! unchanged, and the node counts settle nothing either — a caller holding one
//! render has nothing telling it what those totals should have been. The
//! figures behind that are in
//! [`brightfield_shell::protocol::ProtocolInputs::degrade_report`], each
//! against the fixture that produced it.
//!
//! So the boot summary carries a `, N degraded` clause, and one line per
//! degraded node precedes it — `N` counts nodes, and a single fault can badge
//! more than one:
//!
//! ```text
//! S.yaml: degraded step tier: unreadable: models/t.sql: Permission denied (os error 13) — …
//! protocol acc (5 collapsed / 5 full nodes, 3 steps, Vertical flow, 1 degraded) from S.yaml
//! ```
//!
//! A degrade raised by the model read leads with its class — `absent`,
//! `unreadable` or `unavailable`. What each one means, and how much it commits
//! to about the cause, is [`brightfield_protocol::Degradation`]; the rest of
//! the line is that class's own guidance. A degrade raised anywhere else carries the
//! underlying message with no class tag; `examples/protocol/degrade.yaml` is
//! one, and its line opens `degraded step transform: SQL parse error`.
//!
//! **The PNG is still written, and the exit code says whether a read was
//! refused.** Exit 1 means *no image was produced* — `report` below maps `Err`
//! to it. A model that is absent, or a statement that did not parse, still
//! exits 0: the degrade is the design, draw what you can, and the stderr line
//! is the channel for it. A model the system *refused* exits 3
//! ([`brightfield_shell::refusal::EXIT_REFUSED`]), after the PNG is written and
//! with one `refused access:` line per path, because that render is the
//! Protocol drawn without its models while looking finished, and a check that
//! reads the exit code must not pass it. The refusal is the reader's to
//! fix, not the Protocol's author's, which is why it is spent on the exit
//! (`the_headless_path_exits_3_on_a_refused_model` and
//! `an_absent_model_still_exits_0` in `tests/refused_access.rs`).
//!
//! `--gallery` renders one design-gallery component solo through the same
//! deterministic capture path — an agent that just changed a primitive can
//! see it without composing a dashboard.
//!
//! # `--size`: the window in logical points
//!
//! Left out, a component is drawn at its own solo size and a document in the
//! window its content asks for. `--size WxH` names the size instead, in points,
//! so the PNG is `W*scale` by `H*scale`. A picture shown small on a page wants
//! this rather than a higher `--scale`: scale adds pixels to the same layout,
//! and only a smaller window makes its text larger beside the whole. It sizes a
//! window, so `--vello-only`, which draws none, refuses it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use brightfield_protocol::layout::Flow;
use brightfield_shell::capture::{
    capture_component, capture_png_prepared, capture_vello_only, crop_captured_png, parse_crop,
    parse_script, Crop, WindowCapture, DEFAULT_SCALE,
};
use brightfield_shell::clip::{
    own_folders, record_first_hour, ClipCapture, VideoWriter, FRAMES_PER_SECOND,
};
use brightfield_shell::design::Mode;
use brightfield_shell::run::Runner;
use brightfield_shell::window::Boot;
use brightfield_sql::ir::SampleRate;

struct Args {
    spec: Option<String>,
    gallery: Option<String>,
    /// `--clip <data file>`: record the first hour over it as a video.
    clip: Option<PathBuf>,
    out: PathBuf,
    scale: f32,
    mode: Mode,
    script: Option<PathBuf>,
    /// `--shelf`: draw the chart shelf the live window has.
    shelf: bool,
    size: Option<(u32, u32)>,
    vello_only: bool,
    flow: Flow,
    focus: Option<String>,
    /// `--force-sample N`: draw one row in N, with the sampling notice, at a
    /// row count the spec did not have to change to produce.
    force_sample: Option<SampleRate>,
    /// `--crop WxH+X+Y`: trim the written PNG to this rectangle after the
    /// capture completes. See the module doc for why this is a post-capture
    /// crop rather than a smaller render, and [`brightfield_shell::capture::Crop`]
    /// for the geometry parse and the crop itself.
    crop: Option<Crop>,
}

fn main() -> ExitCode {
    let code = run();
    brightfield_shell::data_file::remove_generated_specs();
    code
}

fn run() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            eprintln!(
                "usage: brightfield-shot --spec S.yaml --out O.png \
                 [--scale N] [--theme system|light|dark] [--script keys.ndjson] \
                 [--size WxH] [--force-sample N] [--flow vertical|horizontal] \
                 [--focus <dotted-id>] [--crop WxH+X+Y] [--shelf]\n\
                 \x20      brightfield-shot --gallery <component-id> --out O.png \
                 [--scale N] [--theme system|light|dark] [--size WxH]\n\
                 \x20      brightfield-shot --clip <data file> --out O.mp4|O.webm \
                 [--scale N] [--theme system|light|dark] [--size WxH]"
            );
            return ExitCode::from(2);
        }
    };

    if let Some(parent) = args.out.parent() {
        std::fs::create_dir_all(parent).ok();
    }

    if let Some(id) = &args.gallery {
        let size = args.size.map(|(w, h)| (w as f32, h as f32));
        eprintln!("gallery component {id}");
        let result = capture_component(id, args.mode, args.scale, size, &args.out)
            .and_then(|dims| crop_or_keep(&args.out, args.crop, dims));
        return report(result, &args.out);
    }
    if let Some(file) = &args.clip {
        return match record_clip(file, &args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("clip error: {e}");
                ExitCode::from(1)
            }
        };
    }
    // `parse_args` guarantees one of the modes is present.
    let spec = args
        .spec
        .as_deref()
        .expect("--spec, --gallery or --clip is present");

    let script = match &args.script {
        Some(p) => match parse_script(p) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("script error: {e}");
                return ExitCode::from(1);
            }
        },
        None => Vec::new(),
    };

    let boot = match Boot::open_sampled_in_mode(
        spec,
        args.flow,
        args.focus.clone(),
        args.force_sample,
        args.mode,
    ) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let graph_on_canvas = boot.graph_on_canvas();
    eprintln!("{} from {}", boot.describe(), spec);
    if graph_on_canvas {
        // Surface folded tile ids so `--focus` has a target for a scripted `za`.
        let resting = boot.protocol.resting_folded_graph();
        for (id, node) in &resting.graph.nodes {
            if matches!(
                node.kind,
                brightfield_protocol::graph::AssetKind::Family
                    | brightfield_protocol::graph::AssetKind::StageTile
                    | brightfield_protocol::graph::AssetKind::GroupTile
            ) {
                eprintln!("  folded tile: {id}");
            }
        }
    }

    if args.vello_only {
        // The Vello-only raster is the *dashboard* composite with no egui around
        // it, and there is no protocol analogue of it. Collapsing the fork made
        // this combination reachable for the first time, so it gets an answer
        // rather than an empty PNG.
        if graph_on_canvas {
            eprintln!(
                "error: --vello-only renders a composed dashboard; {spec} opens an asset graph"
            );
            return ExitCode::from(2);
        }
        let result = capture_vello_only(boot.composed, args.scale, &args.out)
            .and_then(|dims| crop_or_keep(&args.out, args.crop, dims));
        return report(result, &args.out);
    }
    // Whatever the canvas holds: a Protocol drawn as an agent's panels still read its models,
    // and the window says so.
    let refusals = boot.protocol.refusals();
    let size = args
        .size
        .map_or_else(|| boot.window_size(), |(w, h)| (w as f32, h as f32));
    let window = WindowCapture {
        boot,
        layout: brightfield_shell::startup::default_layout(),
        mode: args.mode,
        scale: args.scale,
        size,
        out: &args.out,
        script,
    };
    let result = capture_png_prepared(window, |app| app.set_shelf_band_drawn(args.shelf))
        .and_then(|dims| crop_or_keep(&args.out, args.crop, dims));
    let wrote = result.is_ok();
    let code = report(result, &args.out);
    if !wrote || refusals.is_empty() {
        return code;
    }
    // The window the capture drew printed one `refused access:` line per path as it opened.
    ExitCode::from(brightfield_shell::refusal::EXIT_REFUSED)
}

/// The folder a clip's window writes into, removed when the clip is done.
struct ScratchHome(PathBuf);

impl ScratchHome {
    fn new() -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("brightfield-clip-{}", std::process::id()));
        std::fs::create_dir(&dir).map_err(|e| format!("make {}: {e}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for ScratchHome {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// Record the first hour over `file` into `args.out`, in a Protocols folder and
/// a set of folders of the clip's own.
fn record_clip(file: &Path, args: &Args) -> Result<(), String> {
    let file = std::fs::canonicalize(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let exe = std::env::current_exe().map_err(|e| format!("where this binary is: {e}"))?;
    let runner = exe.with_file_name("brightfield-shell");
    if !runner.is_file() {
        return Err(format!(
            "{} is not built, and the window makes a file's Protocol with it. Run `cargo build \
             -p brightfield-shell` with this build's profile",
            runner.display()
        ));
    }
    if brightfield_engine::semantic::bundle_beside(&exe).is_none() {
        return Err(
            "there is no FineType bundle beside this binary, so no column would name its type. \
             Run `scripts/stage-finetype-bundle-for-source-run.sh`, with `release` for a \
             --release build"
                .to_string(),
        );
    }

    let home = ScratchHome::new()?;
    // Set before any window or worker starts, so nothing reads them as they change.
    for (name, folder) in own_folders(&home.0) {
        std::env::set_var(name, folder);
    }

    let size = match args.size {
        Some((w, h)) => (w as f32, h as f32),
        // The size `--spec` photographs the file at.
        None => Boot::data_file(&file.to_string_lossy())?.window_size(),
    };
    let px = |points: f32| ((points * args.scale).round() as u32).max(1);
    let size_px = (px(size.0), px(size.1));
    let mut video = VideoWriter::create(&args.out, size_px)?;
    let report = record_first_hour(
        ClipCapture {
            file: &file,
            mode: args.mode,
            scale: args.scale,
            size,
            runner: Runner::at(runner),
            home: home.0.clone(),
        },
        |frame| video.frame(frame),
    )?;
    if report.typed_columns == 0 {
        return Err("FineType named no column's type".to_string());
    }
    video.finish()?;
    let seconds = |frame: usize| frame as f64 / f64::from(FRAMES_PER_SECOND);
    for (beat, frame) in &report.beats {
        eprintln!("  {:>5.2}s {}", seconds(*frame), beat.name());
    }
    eprintln!(
        "wrote {} ({}x{} device px, {:.1}s; {} columns typed, {} charts, {} of {} rows brushed)",
        args.out.display(),
        size_px.0,
        size_px.1,
        seconds(report.frames),
        report.typed_columns,
        report.plots,
        report.rows.1,
        report.rows.0,
    );
    Ok(())
}

/// Apply `crop` to the file just written at `out` if one was asked for,
/// otherwise pass `dims` — the capture's own result — straight through. The
/// one place the `--spec`, `--gallery` and `--vello-only` branches each route
/// their result through before [`report`], so `--crop` composes with the
/// three of them rather than being wired into one.
fn crop_or_keep(
    out: &std::path::Path,
    crop: Option<Crop>,
    dims: (u32, u32),
) -> Result<(u32, u32), String> {
    match crop {
        Some(c) => crop_captured_png(out, c),
        None => Ok(dims),
    }
}

fn report(result: Result<(u32, u32), String>, out: &std::path::Path) -> ExitCode {
    match result {
        Ok((w, h)) => {
            eprintln!("wrote {} ({w}x{h} device px)", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("capture error: {e}");
            ExitCode::from(1)
        }
    }
}

fn parse_args() -> Result<Args, String> {
    let mut spec: Option<String> = None;
    let mut gallery: Option<String> = None;
    let mut clip: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut scale = DEFAULT_SCALE;
    let mut mode = Mode::Light;
    let mut script = None;
    let mut shelf = false;
    let mut size = None;
    let mut vello_only = false;
    let mut flow = Flow::Vertical;
    let mut focus = None;
    let mut force_sample = None;
    let mut crop = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut next = || it.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--spec" => spec = Some(next()?),
            "--gallery" => gallery = Some(next()?),
            "--clip" => clip = Some(PathBuf::from(next()?)),
            "--out" => out = Some(PathBuf::from(next()?)),
            "--scale" => {
                scale = next()?
                    .parse()
                    .map_err(|_| "--scale not a number".to_string())?
            }
            "--theme" => {
                let raw = next()?;
                mode = match brightfield_shell::appearance::Appearance::parse(&raw) {
                    Some(choice) => choice.resolve(brightfield_shell::appearance::system_mode()),
                    None => Mode::Light,
                };
            }
            "--vello-only" => vello_only = true,
            "--force-sample" => {
                let raw: u32 = next()?
                    .parse()
                    .map_err(|_| "--force-sample needs a positive integer".to_string())?;
                force_sample = Some(SampleRate::from_modulus(raw).ok_or_else(|| {
                    format!(
                        "--force-sample {raw} is not a power of two. The modulus must be one, \
                         and it is not a formality: power-of-two moduli NEST, so halving the \
                         rate can only ADD points and a later rate change densifies the picture \
                         instead of redrawing it. Rounding {raw} silently would make that true \
                         while the stated rate was a lie."
                    )
                })?);
            }
            "--shelf" => shelf = true,
            "--script" => script = Some(PathBuf::from(next()?)),
            "--flow" => {
                flow = match next()?.as_str() {
                    "horizontal" | "h" => Flow::Horizontal,
                    "vertical" | "v" => Flow::Vertical,
                    other => return Err(format!("--flow vertical|horizontal, not {other}")),
                }
            }
            "--focus" => focus = Some(next()?),
            "--crop" => crop = Some(parse_crop(&next()?)?),
            "--size" => {
                let v = next()?;
                let (w, h) = v.split_once('x').ok_or_else(|| "--size WxH".to_string())?;
                size = Some((
                    w.parse().map_err(|_| "--size width".to_string())?,
                    h.parse().map_err(|_| "--size height".to_string())?,
                ));
            }
            other => return Err(format!("unknown arg: {other}")),
        }
    }
    match [spec.is_some(), gallery.is_some(), clip.is_some()]
        .iter()
        .filter(|given| **given)
        .count()
    {
        0 => return Err("one of --spec, --gallery or --clip is required".to_string()),
        1 => {}
        _ => {
            return Err(
                "--spec, --gallery and --clip are exclusive: a capture is of a document, of a \
                 component or of the first hour"
                    .to_string(),
            )
        }
    }
    if vello_only && size.is_some() {
        return Err(
            "--size is the window's, and --vello-only draws no window: the chart is drawn at \
             the size its spec declares"
                .to_string(),
        );
    }
    if size.is_some_and(|(w, h)| w == 0 || h == 0) {
        return Err("--size needs a width and a height above zero".to_string());
    }
    Ok(Args {
        spec,
        gallery,
        clip,
        out: out.ok_or("--out is required")?,
        scale: if scale > 0.0 { scale } else { 1.0 },
        mode,
        script,
        shelf,
        size,
        vello_only,
        flow,
        focus,
        force_sample,
        crop,
    })
}

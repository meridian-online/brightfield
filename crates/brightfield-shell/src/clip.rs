//! **A clip of the first hour**: a data file dropped on the front door, its
//! dashboard drawn, a brush that filters it, and the chart copied, written as a
//! video by the real window.
//!
//! The clip is the moving twin of [`crate::capture`]'s still. The same
//! [`MeridianApp`] is driven headless through the same renderer, by the input a
//! person would give it: a dropped file, pointer moves and clicks, and keys.
//! Nothing is composited in afterwards but the pointer, which a window does not
//! draw itself.
//!
//! # It aims at what the window drew
//!
//! No coordinate is written down here. Each beat asks the window where it drew
//! the thing the beat needs (the New chart button, the dashboard's cell, a
//! plot's data area), so a release that moves a control still records.
//!
//! # A beat that did not happen is an error
//!
//! Each beat ends by asking the window whether it did what the beat shows. One
//! that did not stops the recording with an error naming the beat, so a release
//! whose first hour has changed cannot write a clip of something else.
//!
//! # The clock stands still while a worker reads
//!
//! Frames are stepped at [`FRAMES_PER_SECOND`] of the window's own clock, not
//! the machine's. While the window waits on a worker it is drawn again with its
//! clock stopped and nothing is recorded, as a still capture waits, so the clip
//! does not depend on how busy the machine was. **It is therefore no measure of
//! speed**: the time a file takes to open is not in it.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use brightfield_protocol::HistoryStore;
use vello::wgpu;

use crate::capture::{
    frame_input, headless_device, new_egui_renderer, render_shapes, CaptureHost, READY_PATIENCE,
};
use crate::design::Mode;
use crate::protocol::host_on_device;
use crate::run::Runner;
use crate::window::{Boot, MeridianApp};

/// Frames recorded for each second of the window's clock.
pub const FRAMES_PER_SECOND: u32 = 30;

/// The suggestion that is the whole dashboard, the four-square's last cell.
const DASHBOARD_CELL: usize = 3;

/// The four things the clip shows, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beat {
    /// A data file is dropped on the front door and opens on its grid.
    Open,
    /// New chart's suggestions draw, and the dashboard is picked and drawn
    /// beside the grid.
    Dashboard,
    /// A drag across one chart filters the others and the grid.
    Brush,
    /// The chart is copied to the clipboard as a picture.
    Copy,
}

impl Beat {
    /// The beat's name, as an error and the capture's summary say it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Dashboard => "dashboard",
            Self::Brush => "brush",
            Self::Copy => "copy",
        }
    }
}

/// What a clip is recorded of, and at what size.
pub struct ClipCapture<'a> {
    /// The data file dropped on the front door.
    pub file: &'a Path,
    /// Light or dark theme mode.
    pub mode: Mode,
    /// Device pixels per logical point.
    pub scale: f32,
    /// Logical window size `(width, height)` in points.
    pub size: (f32, f32),
    /// The arc the window makes the file's Protocol with.
    pub runner: Runner,
    /// The folder the window and arc write under, whose parts
    /// [`own_folders`] names.
    pub home: PathBuf,
}

/// What a recording held, read off the window as each beat ended.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipReport {
    /// How many frames were recorded.
    pub frames: usize,
    /// The frame each beat starts on, in order: where a caption goes.
    pub beats: Vec<(Beat, usize)>,
    /// How many of the opened table's columns FineType named a type for.
    pub typed_columns: usize,
    /// How many plots the dashboard drew.
    pub plots: usize,
    /// The grid's rows before the brush and after it.
    pub rows: (u64, u64),
}

/// The environment that keeps what a recording writes under `home`: the
/// Protocols folder and settings, and arc's working databases and history,
/// which arc otherwise keeps in the home folder.
#[must_use]
pub fn own_folders(home: &Path) -> [(&'static str, PathBuf); 4] {
    [
        ("BRIGHTFIELD_PROTOCOLS_DIR", home.join("Protocols")),
        (crate::startup::CONFIG_DIR_VAR, home.join("config")),
        ("ARCFORM_DB_DIR", home.join("db")),
        ("ARCFORM_HISTORY_DIR", home.join("history")),
    ]
}

/// Record the first hour over `clip.file`, handing each frame to `sink` in
/// order.
///
/// Opening the file makes a Protocol and runs it, as a drop does, so a caller
/// sets [`own_folders`] in its environment first.
///
/// # Errors
/// Returns a message on GPU failure, when `sink` fails, or naming the beat the
/// window did not reach.
pub fn record_first_hour(
    clip: ClipCapture<'_>,
    sink: impl FnMut(&image::RgbaImage) -> Result<(), String>,
) -> Result<ClipReport, String> {
    let (device, queue) = headless_device()?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let egui_renderer = new_egui_renderer(&device, format);
    let host = || host_on_device(device.clone(), queue.clone(), egui_renderer.clone());
    let app = MeridianApp::with_layout(
        Boot::empty(),
        crate::startup::default_layout(),
        host(),
        host(),
        clip.mode,
    )
    .running_with(Some(clip.runner))
    .keeping_history(Some(HistoryStore::At(clip.home.join("versions"))));
    let ctx = egui::Context::default();
    let mut take = Take {
        app,
        host: CaptureHost {
            ctx: &ctx,
            egui_renderer: &egui_renderer,
            device: &device,
            queue: &queue,
            screen: egui::vec2(clip.size.0, clip.size.1),
            scale: clip.scale,
            system_theme: None,
        },
        format,
        sink,
        time: 0.0,
        frames: 0,
        beats: Vec::new(),
        pointer: None,
        pictures: 0,
        copied: false,
    };

    // The title band words the file's run by the wall clock, which recording
    // outlasts: pinned, a clip of seconds does not read "1 minute ago".
    take.app.set_run_clock(chrono::Local::now().fixed_offset());

    // The fonts and the first layout settle before anything is recorded.
    for _ in 0..3 {
        take.step(Input::default(), Record::No)?;
    }

    take.begin(Beat::Open);
    take.hold(1.0)?;
    take.step(
        Input {
            dropped: Some(clip.file.to_path_buf()),
            ..Input::default()
        },
        Record::Yes,
    )?;
    take.until("the file opened on its grid", |app| {
        !app.front_door_is_live()
            && app.chart_doc().grid_drawn().is_some_and(|g| g.rows > 0)
            && app.new_chart_button_drawn().is_some()
    })?;
    let typed_columns = take.app.protocol_model().source().map_or(0, |s| {
        s.profiles
            .iter()
            .filter(|p| p.semantic.label().is_some())
            .count()
    });
    let all_rows = take.grid_rows();
    take.hold(2.5)?;

    take.begin(Beat::Dashboard);
    let button = take
        .app
        .new_chart_button_drawn()
        .map(|b| b.rect.center())
        .ok_or_else(|| take.missed("the New chart button was drawn"))?;
    take.click(button)?;
    take.until("New chart's suggestions drew", |app| {
        app.four_square_cell_rect(DASHBOARD_CELL).is_some()
    })?;
    take.hold(1.2)?;
    let cell = take
        .app
        .four_square_cell_rect(DASHBOARD_CELL)
        .ok_or_else(|| take.missed("the dashboard's suggestion stayed on screen"))?;
    take.click(cell.center())?;
    take.until(
        "the last suggestion was a dashboard, and it drew all its charts",
        |app| {
            let doc = app.chart_doc();
            app.four_square_cell_rect(DASHBOARD_CELL).is_none()
                && doc.composed.plots.len() > 1
                && doc.composed_plots() == doc.composed.plots.len()
        },
    )?;
    take.hold(1.5)?;
    // The canvas may already be split when the draft opens, and the key would
    // then close it.
    if take.app.split_partner().is_none() {
        take.press(egui::Key::Backslash, COMMAND)?;
    }
    take.until("Split set the grid beside the dashboard", |app| {
        app.split_partner().is_some() && app.chart_doc().grid_drawn().is_some_and(|g| g.rows > 0)
    })?;
    let plots = take.app.chart_doc().composed.plots.len();
    take.hold(1.0)?;

    take.begin(Beat::Brush);
    let area = take
        .brushable_area()
        .ok_or_else(|| take.missed("a chart that takes a brush was on screen"))?;
    let at = |x: f32, y: f32| area.min + area.size() * egui::vec2(x, y);
    take.drag(at(0.5, 0.5), at(0.99, 0.76))?;
    take.until("the brush narrowed the grid", |app| {
        app.chart_doc()
            .grid_drawn()
            .is_some_and(|g| g.rows > 0 && g.rows < all_rows)
    })?;
    let brushed_rows = take.grid_rows();
    take.hold(2.0)?;

    take.begin(Beat::Copy);
    take.glide(at(0.3, 0.25), 0.6)?;
    take.press(
        egui::Key::C,
        egui::Modifiers {
            shift: true,
            ..COMMAND
        },
    )?;
    if !take.copied {
        return Err(take.missed("a picture of the chart reached the clipboard"));
    }
    take.hold(2.0)?;

    Ok(ClipReport {
        frames: take.frames,
        beats: take.beats,
        typed_columns,
        plots,
        rows: (all_rows, brushed_rows),
    })
}

/// ⌘ on a Mac, Ctrl elsewhere.
const COMMAND: egui::Modifiers = egui::Modifiers {
    alt: false,
    ctrl: !cfg!(target_os = "macos"),
    shift: false,
    mac_cmd: cfg!(target_os = "macos"),
    command: true,
};

/// What one frame is given.
#[derive(Default)]
struct Input {
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
    dropped: Option<PathBuf>,
}

/// Whether a frame goes into the clip.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Record {
    Yes,
    No,
}

/// A recording under way: the window, its clock and the frames so far.
struct Take<'a, S> {
    app: MeridianApp,
    host: CaptureHost<'a>,
    format: wgpu::TextureFormat,
    sink: S,
    time: f64,
    frames: usize,
    beats: Vec<(Beat, usize)>,
    /// Where the pointer is, once it has entered the window.
    pointer: Option<egui::Pos2>,
    /// How many suggestions had drawn their picture on the last frame.
    pictures: usize,
    /// Whether a frame has put a picture on the clipboard.
    copied: bool,
}

impl<S: FnMut(&image::RgbaImage) -> Result<(), String>> Take<'_, S> {
    fn begin(&mut self, beat: Beat) {
        self.beats.push((beat, self.frames));
    }

    /// The error for a beat the window did not reach: what should have
    /// happened, and did not.
    fn missed(&self, what: &str) -> String {
        let beat = self.beats.last().map_or("first", |(beat, _)| beat.name());
        format!(
            "the clip's {beat} beat did not happen: expected that {what}. The first hour this \
             clip shows has changed; see crates/brightfield-shell/src/clip.rs"
        )
    }

    /// Draw one frame, a tick of the clock after the last, and then wait out
    /// whatever it left a worker reading.
    fn step(&mut self, input: Input, record: Record) -> Result<(), String> {
        self.time += 1.0 / f64::from(FRAMES_PER_SECOND);
        self.draw(input, record)?;
        let deadline = Instant::now() + READY_PATIENCE;
        while self.waiting() {
            if Instant::now() > deadline {
                return Err(self.missed(&format!(
                    "the window finished reading within {READY_PATIENCE:?}"
                )));
            }
            std::thread::sleep(Duration::from_millis(5));
            self.draw(Input::default(), Record::No)?;
            // The suggestions draw one at a time as a worker finishes each, so
            // each arrival is shown for a moment.
            let pictures = self.app.four_square_pictures_ready();
            if record == Record::Yes && pictures > self.pictures {
                self.pictures = pictures;
                for _ in 0..FRAMES_PER_SECOND / 6 {
                    self.time += 1.0 / f64::from(FRAMES_PER_SECOND);
                    self.draw(Input::default(), Record::Yes)?;
                }
            }
        }
        Ok(())
    }

    /// Whether the window is waiting on a worker for something it will draw.
    fn waiting(&self) -> bool {
        let doc = self.app.chart_doc();
        self.app.pending_open().is_some()
            || self.app.opening_protocol().is_some()
            || self.app.open_writing()
            || self.app.four_square_pending()
            || self.app.grid_rows_profile_under_way()
            || self.app.column_profile_under_way()
            || doc.regions_pending()
            || doc.shelf_page_loading()
    }

    fn draw(&mut self, input: Input, record: Record) -> Result<(), String> {
        let CaptureHost {
            ctx,
            egui_renderer,
            device,
            queue,
            screen,
            scale,
            ..
        } = self.host;
        let mut raw = frame_input(screen, scale, input.events, None);
        raw.time = Some(self.time);
        raw.predicted_dt = 1.0 / FRAMES_PER_SECOND as f32;
        raw.modifiers = input.modifiers;
        raw.dropped_files
            .extend(input.dropped.map(|path| egui::DroppedFile {
                path: Some(path),
                ..Default::default()
            }));
        let (app, pointer) = (&mut self.app, self.pointer);
        let out = ctx.run_ui(raw, |ui| {
            app.draw(ui);
            if let Some(at) = pointer {
                draw_pointer(ui.ctx(), at);
            }
        });
        {
            let mut renderer = egui_renderer.write();
            for (id, delta) in &out.textures_delta.set {
                renderer.update_texture(device, queue, *id, delta);
            }
        }
        self.copied |= out
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyImage(_)));
        if record == Record::Yes {
            let mode = self.app.mode();
            let image = render_shapes(&self.host, out.shapes, mode, self.format)?;
            (self.sink)(&image)?;
            self.frames += 1;
        }
        // Freed after the frame that may still draw them is rendered.
        let mut renderer = egui_renderer.write();
        for id in &out.textures_delta.free {
            renderer.free_texture(id);
        }
        Ok(())
    }

    /// Record `seconds` with no input.
    fn hold(&mut self, seconds: f32) -> Result<(), String> {
        for _ in 0..ticks(seconds) {
            self.step(Input::default(), Record::Yes)?;
        }
        Ok(())
    }

    /// Record frames until `done` holds of the window, for at most two
    /// seconds of its clock.
    fn until(&mut self, what: &str, done: impl Fn(&MeridianApp) -> bool) -> Result<(), String> {
        for _ in 0..ticks(2.0) {
            if done(&self.app) {
                return Ok(());
            }
            self.step(Input::default(), Record::Yes)?;
        }
        if done(&self.app) {
            return Ok(());
        }
        Err(self.missed(what))
    }

    /// Move the pointer to `to` over `seconds`, easing out of rest and into it.
    /// The first move enters from the window's right edge.
    fn glide(&mut self, to: egui::Pos2, seconds: f32) -> Result<(), String> {
        let from = self
            .pointer
            .unwrap_or_else(|| egui::pos2(self.host.screen.x, self.host.screen.y * 0.6));
        let steps = ticks(seconds);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let at = from + (to - from) * (t * t * (3.0 - 2.0 * t));
            self.pointer = Some(at);
            self.step(
                Input {
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Input::default()
                },
                Record::Yes,
            )?;
        }
        Ok(())
    }

    fn button(&mut self, pos: egui::Pos2, pressed: bool) -> Result<(), String> {
        self.step(
            Input {
                events: vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Input::default()
            },
            Record::Yes,
        )
    }

    fn click(&mut self, at: egui::Pos2) -> Result<(), String> {
        self.glide(at, 0.8)?;
        self.hold(0.2)?;
        self.button(at, true)?;
        self.button(at, false)
    }

    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) -> Result<(), String> {
        self.glide(from, 0.8)?;
        self.button(from, true)?;
        self.glide(to, 1.2)?;
        self.button(to, false)
    }

    fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) -> Result<(), String> {
        for pressed in [true, false] {
            self.step(
                Input {
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    }],
                    modifiers,
                    ..Input::default()
                },
                Record::Yes,
            )?;
        }
        Ok(())
    }

    fn grid_rows(&self) -> u64 {
        self.app.chart_doc().grid_drawn().map_or(0, |g| g.rows)
    }

    /// The data area, in the window, of the first chart that takes a brush.
    fn brushable_area(&self) -> Option<egui::Rect> {
        let doc = self.app.chart_doc();
        let page = doc.raster_rect?;
        let plot = doc.composed.plots.iter().find(|p| !p.gestures.is_empty())?;
        let (rect, layout) = (plot.rect, plot.layout);
        #[allow(clippy::cast_possible_truncation)]
        let at = |x: f64, y: f64| {
            egui::pos2(
                page.min.x + (rect.x + x) as f32,
                page.min.y + (rect.y + y) as f32,
            )
        };
        let area = egui::Rect::from_min_max(
            at(layout.plot_x_start(), layout.plot_y_start()),
            at(layout.plot_x_end(), layout.plot_y_end()),
        );
        area.is_positive().then_some(area)
    }
}

/// How many frames `seconds` of the window's clock is.
fn ticks(seconds: f32) -> usize {
    (seconds * FRAMES_PER_SECOND as f32).round() as usize
}

/// The arrow a person would see at `at`. The system draws a window's pointer
/// over it, so a capture of the window has none.
fn draw_pointer(ctx: &egui::Context, at: egui::Pos2) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Debug,
        egui::Id::new("clip-pointer"),
    ));
    let points = |shape: &[(f32, f32)]| -> Vec<egui::Pos2> {
        shape.iter().map(|&(x, y)| at + egui::vec2(x, y)).collect()
    };
    // A head and a tail, each convex, outlined first so the outline runs
    // round the two as one shape.
    let head = points(&[(0.0, 0.0), (0.0, 17.0), (12.0, 12.0)]);
    let tail = points(&[(3.6, 13.0), (6.4, 11.8), (9.6, 19.2), (6.8, 20.4)]);
    let outline = egui::Stroke::new(2.5, egui::Color32::WHITE);
    for shape in [&head, &tail] {
        painter.add(egui::Shape::closed_line(shape.clone(), outline));
    }
    for shape in [head, tail] {
        painter.add(egui::Shape::convex_polygon(
            shape,
            egui::Color32::BLACK,
            egui::Stroke::NONE,
        ));
    }
}

/// A video file being written by `ffmpeg`, a frame at a time.
///
/// It is written beside its place and moved there by [`Self::finish`], so a
/// recording that stops part way leaves whatever clip was there before.
pub struct VideoWriter {
    child: Child,
    size: (u32, u32),
    out: PathBuf,
    part: PathBuf,
}

impl VideoWriter {
    /// Start writing `out`, an `.mp4` (H.264) or `.webm` (VP9), of frames
    /// `size` device pixels across and down.
    ///
    /// # Errors
    /// Returns a message for any other extension, or when `ffmpeg` is not
    /// installed.
    pub fn create(out: &Path, size: (u32, u32)) -> Result<Self, String> {
        Self::create_with(Path::new("ffmpeg"), out, size)
    }

    /// [`Self::create`] with `encoder` run in `ffmpeg`'s place, so a test of
    /// where the file goes needs no `ffmpeg`.
    fn create_with(encoder: &Path, out: &Path, size: (u32, u32)) -> Result<Self, String> {
        let args = ffmpeg_args(out, size)?;
        // The extension stays last, since ffmpeg picks the container by it.
        let name = out.file_name().unwrap_or_default().to_string_lossy();
        let part = out.with_file_name(format!(".part-{}-{name}", std::process::id()));
        let child = Command::new(encoder)
            .args(args)
            .arg(&part)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| {
                format!("could not start ffmpeg, which encodes the clip: {e}. Install it with `brew install ffmpeg`")
            })?;
        Ok(Self {
            child,
            size,
            out: out.to_path_buf(),
            part,
        })
    }

    /// Write one frame.
    ///
    /// # Errors
    /// Returns a message for a frame of another size, or when `ffmpeg` has
    /// stopped.
    pub fn frame(&mut self, image: &image::RgbaImage) -> Result<(), String> {
        if image.dimensions() != self.size {
            return Err(format!(
                "a frame is {:?} device px in a clip of {:?}",
                image.dimensions(),
                self.size
            ));
        }
        self.child
            .stdin
            .as_mut()
            .ok_or("ffmpeg takes no more frames")?
            .write_all(image.as_raw())
            .map_err(|e| format!("ffmpeg stopped taking frames: {e}"))
    }

    /// Close the file and move it into place.
    ///
    /// # Errors
    /// Returns a message when `ffmpeg` could not write it.
    pub fn finish(mut self) -> Result<(), String> {
        drop(self.child.stdin.take());
        let status = self
            .child
            .wait()
            .map_err(|e| format!("could not wait for ffmpeg: {e}"))?;
        if !status.success() {
            return Err(format!(
                "ffmpeg could not write {}: {status}",
                self.out.display()
            ));
        }
        std::fs::rename(&self.part, &self.out)
            .map_err(|e| format!("could not write {}: {e}", self.out.display()))
    }
}

impl Drop for VideoWriter {
    /// Stop an encode that was not finished and take away what it wrote. After
    /// [`Self::finish`] there is neither.
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        self.child.wait().ok();
        std::fs::remove_file(&self.part).ok();
    }
}

/// The arguments that have `ffmpeg` read raw frames from its input and encode
/// them for `out`'s extension, up to the file's own name.
///
/// The frames are sRGB, and the conversion to video names BT.709 at both ends,
/// so a browser shows the clip in the colours of the still it plays over. An
/// odd width or height is padded to even, which 4:2:0 video needs.
fn ffmpeg_args(out: &Path, (width, height): (u32, u32)) -> Result<Vec<String>, String> {
    let codec: &[&str] = match out.extension().and_then(|e| e.to_str()) {
        Some("mp4") => &[
            "-c:v",
            "libx264",
            "-preset",
            "slow",
            "-crf",
            "20",
            "-movflags",
            "+faststart",
        ],
        Some("webm") => &[
            "-c:v",
            "libvpx-vp9",
            "-crf",
            "32",
            "-b:v",
            "0",
            "-row-mt",
            "1",
        ],
        _ => {
            return Err(format!(
                "a clip is written as .mp4 or .webm, not {}",
                out.display()
            ))
        }
    };
    let size = format!("{width}x{height}");
    let rate = FRAMES_PER_SECOND.to_string();
    let mut args: Vec<&str> =
        vec![
        "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &size, "-r",
        &rate, "-i", "-", "-an", "-vf",
        "pad=ceil(iw/2)*2:ceil(ih/2)*2,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
        "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
        "-color_range", "tv",
    ];
    args.extend_from_slice(codec);
    Ok(args.into_iter().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_encoded_for_its_extension_and_refused_for_any_other() {
        let codec = |name: &str| {
            let args = ffmpeg_args(Path::new(name), (640, 480)).expect("a video extension");
            let at = args.iter().position(|a| a == "-c:v").expect("a codec");
            args[at + 1].clone()
        };
        assert_eq!(codec("clip.mp4"), "libx264");
        assert_eq!(codec("clip.webm"), "libvpx-vp9");
        let refused = ffmpeg_args(Path::new("clip.gif"), (640, 480)).expect_err("not a clip");
        assert!(refused.contains("clip.gif"), "{refused}");
    }

    /// The stub writes its input to the path `ffmpeg` is given last.
    #[cfg(unix)]
    #[test]
    fn an_unfinished_encode_leaves_the_clip_that_was_there() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::tempdir().expect("a folder");
        let encoder = home.path().join("encoder");
        std::fs::write(&encoder, "#!/bin/sh\nfor out; do :; done\ncat > \"$out\"\n")
            .expect("the stub writes");
        std::fs::set_permissions(&encoder, std::fs::Permissions::from_mode(0o755))
            .expect("the stub runs");
        let clips = home.path().join("clips");
        std::fs::create_dir(&clips).expect("a folder for clips");
        let out = clips.join("clip.mp4");
        std::fs::write(&out, "the last good clip").expect("the earlier clip writes");
        let frame = image::RgbaImage::from_pixel(2, 2, image::Rgba([7; 4]));
        let files = || std::fs::read_dir(&clips).expect("lists").count();
        let start = || VideoWriter::create_with(&encoder, &out, (2, 2)).expect("the stub starts");

        let mut stopped = start();
        stopped.frame(&frame).expect("a frame is taken");
        drop(stopped);
        // Before the next encode, which would write over what this one left.
        assert_eq!(files(), 1, "a part-written file stayed behind");
        assert_eq!(std::fs::read(&out).expect("reads"), b"the last good clip");

        let mut finished = start();
        finished.frame(&frame).expect("a frame is taken");
        finished.finish().expect("the clip is moved into place");
        assert_eq!(std::fs::read(&out).expect("reads"), [7; 16]);
        assert_eq!(files(), 1, "a part-written file stayed behind");
    }
}

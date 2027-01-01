//! `brightfield-shell` — the live egui/eframe window (Tier-3 of the loop).
//!
//! Opens the real docked window over a spec, rendering the Vello canvases on
//! eframe's shared wgpu device. The window holds **both** documents — the chart
//! workbench and the Protocol panel — with a switcher in the top bar; the spec
//! decides which of them opens first, and a Protocol manifest still needs
//! `BRIGHTFIELD_PROTOCOL_OFFLINE=1` to be rendered without a run. Press F12 to
//! fire a `ViewportCommand::Screenshot` and write a PNG of the live window for
//! on-device sign-off.
//!
//! The positional argument is a **file**, not only a spec: a `.csv`, `.tsv` or
//! `.parquet` opens as the dashboard `brightfield-shell` generates for it — a
//! tile per column — through the same route the front door's picker reaches.
//! `window::Boot::open` classifies the three kinds and says which loader gets
//! the path. That is what makes the generated dashboard scriptable: no native
//! modal stands between a path and a picture, so the `Boot` this window opens
//! is the one `brightfield-shot --spec <file>` photographs with nobody present
//! — `the_generated_dashboard_writes_itself_to_a_png_with_nobody_present` in
//! `tests/scripted_open.rs` holds that capture at the shot's own default
//! scale. `--shot-after` below takes the same positional, but what runs
//! unattended today is `--shot-after` over a *spec*: the release workflow's
//! air-gapped check renders `examples/bars.yaml` and a protocol manifest under
//! it, and nothing exercises it over a data file.
//!
//! Naming a file is optional. With none, the window opens on nothing — which
//! is a real surface rather than a blank one: every pane of both views answers
//! an empty document with an empty state, and the two panes that something
//! shipped in the binary can fill offer it as a button. What stood here
//! instead was a hardcoded `examples/dashboard.yaml`, which opened a dashboard
//! nobody asked for when run from the repo root and exited with a read error
//! from anywhere else.
//!
//! `--shot-after N` is the same screenshot, fired by a countdown instead of a
//! finger: render N frames, capture the live window to `--shot-out`, close.
//! It exists so a *packaged* binary can prove "starts, renders, opens the
//! file" unattended — the air-gapped smoke test runs exactly this under a
//! network-denying sandbox and trusts the exit code, which is only 0 once the
//! PNG is actually on disk.
//!
//! `--version` prints the crate version together with the embedded `arc`
//! version and commit, and `--help` prints usage; both answer on stdout and
//! exit 0 *before* any window, layout read or file boot happens.
//!
//! Usage: `brightfield-shell [FILE] [--theme system|light|dark]
//!         [--reduced-motion] [--shot-out PATH] [--shot-after N]
//!         [--exit-after-first-frame] [--force-sample N]
//!         [--flow vertical|horizontal] [--help] [--version]`
//!
//! Exports, with no window: `brightfield-shell export-pdf <PROTOCOL> [--out PATH] [--allow-failed-guards]`,
//! `brightfield-shell export-png <PROTOCOL> <PANEL> [--out PATH] [--scale N] [--theme light|dark]` and
//! `brightfield-shell export-data <PROTOCOL> <PANEL> [--format csv|parquet|xlsx] [--out PATH]`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use brightfield_protocol::layout::Flow;
use brightfield_render::vello_renderer::VelloRenderer;
use brightfield_shell::appearance::Appearance;
use brightfield_shell::canvas::EguiCanvasHost;
use brightfield_shell::startup;
use brightfield_shell::window::{fit_window_to_display, DisplayFit, MeridianApp};
use brightfield_workbench::persist::SAVE_DEBOUNCE_MS;

struct Args {
    /// The file named on the command line, whichever of the three kinds it is.
    ///
    /// Still called `spec` because that is what reads it — `Boot::open` is
    /// where a path is classified, and a data file is one of the answers it
    /// gives. Deciding here instead would put the classification in front of
    /// the loader that owns it, and the picker's route would then be reaching
    /// through a different door from the command line's.
    spec: Option<String>,
    /// Optional `--theme` override for this launch; `None` reads the persisted
    /// Appearance preference (which defaults to [`Appearance::System`]).
    appearance: Option<Appearance>,
    /// Optional reduced-motion override (`--reduced-motion` forces `Some(true)`;
    /// `None` follows the host OS Reduce Motion preference).
    reduced_motion_override: Option<bool>,
    shot_out: PathBuf,
    flow: Flow,
    /// `Some(n)`: capture the window automatically after `n` frames, write it
    /// to `shot_out`, and close. The scriptable form of F12.
    shot_after: Option<u32>,
    /// `--exit-after-first-frame`: exit cleanly once target launch content has
    /// painted (or after the startup trace safety timeout). Used with
    /// `BRIGHTFIELD_STARTUP_TRACE` for automated cold-launch timing loops.
    exit_after_first_frame: bool,
    /// `--force-sample N`: open the document drawing one row in N through the
    /// pushed-down sampling clause, with the notice in the plot's own ink.
    /// The window's half of the flag `brightfield-shot` carries, so the live
    /// surface and the captures are judged at the same rate.
    ///
    /// A band axis, a list of colours and a linear, logarithmic or stepped
    /// colour scale are drawn as the complete render draws them, from what was
    /// measured over the unsampled rows. A plot is REFUSED before the window
    /// opens when one of those could not be measured, when a sampled mark feeds
    /// a quantile colour scale, or when it has an opacity column without
    /// `opacityDomain` or a radius column without both `rDomain` and `rRange`:
    /// the sampled render would draw a value differently from the complete one.
    force_sample: Option<brightfield_sql::ir::SampleRate>,
}

/// What the command line asked `main` to do, resolved before any window work.
///
/// `--version` and `--help` are answered as their own variants rather than as
/// fields on [`Args`] because they must run *nothing else*: no layout is read,
/// no spec is booted, and `eframe::run_native` is never reached. A query about
/// the binary should never open the binary's window — nor touch the developer's
/// real `workspace-layout.json`, which the window-open path reads on the way in.
enum Invocation {
    /// Open the live window with these settings.
    Run(Args),
    /// `--version`: print the crate version and embedded `arc` version/commit to
    /// stdout and exit 0. No window.
    Version,
    /// `--help`: print usage to stdout and exit 0. No window.
    Help,
    /// `--check-type-source`: bring up the bundled semantic type source and
    /// type one column with it, then exit. No window.
    CheckTypeSource,
    /// `--check-engine`: run the DuckDB CLI staged beside this executable and
    /// compare its version with the DuckDB this binary links, then exit. No
    /// window.
    CheckEngine,
    /// `export-pdf`, `export-png` or `export-data`: write a Protocol panel's
    /// picture or rows and exit. No window.
    Export(brightfield_shell::export::Export),
    /// An export subcommand the command line got wrong: print the message to
    /// stderr and exit 2. No window.
    ExportUsage(String),
}

/// The `--help` body. Mirrors the module-doc usage line and the flag grammar in
/// [`parse_args_from`]; keep the three in step when a flag is added or removed.
const HELP: &str = "\
brightfield — the Meridian live chart and Protocol window.

Usage: brightfield [FILE] [OPTIONS]
       brightfield export-pdf <PROTOCOL> [--out PATH] [--allow-failed-guards]
       brightfield export-png <PROTOCOL> <PANEL> [--out PATH] [--scale N] [--theme light|dark]
       brightfield export-data <PROTOCOL> <PANEL> [--format csv|parquet|xlsx] [--out PATH]

Arguments:
  [FILE]                          A chart spec, a Protocol manifest, or a data
                                  file (.csv, .tsv, .parquet) to open as the
                                  dashboard generated for it. A folder, or an
                                  .xlsx, .duckdb, .db or .sqlite file, opens
                                  as a model of its tables, or on the grid
                                  when it holds one table. With none, opens
                                  on the bundled gallery.

Options:
  --theme <system|light|dark>     Appearance override for this launch
                                  (default: saved preference, or system).
  --reduced-motion                Force reduced-motion snap transitions for this
                                  launch (default: follow system Reduce Motion).
  --flow <vertical|horizontal>    Pane flow for the opening view
                                  (default: vertical).
  --shot-out <PATH>               Where F12 and --shot-after write the PNG
                                  (default: render-proof/live-screenshot.png).
  --force-sample <N>              Draw one row in N (a power of two) through the
                                  pushed-down sampling clause, with the notice
                                  in the plot's own ink. Refuses a quantile colour
                                  scale over the sampled rows, an axis or colour
                                  scale that could not be measured over every
                                  row, an opacity column without opacityDomain,
                                  a radius column without both rDomain and
                                  rRange, and a data file, whose dashboard has
                                  no authored plot to push the rate into.
  --shot-after <N>                Render N frames, capture the window to
                                  --shot-out, then exit. Exit 0 means the PNG
                                  landed; for unattended smoke tests.
  --exit-after-first-frame        Exit cleanly once initial launch content has
                                  painted (or after the 30 s safety timeout);
                                  paired with BRIGHTFIELD_STARTUP_TRACE.
  --check-type-source             Bring up the bundled semantic type source,
                                  type one column with it, and exit. Opens no
                                  window. Exit 0 typed a column, 1 a bundle is
                                  present and did not work, 2 there is none.
  --check-engine                  Run the DuckDB engine staged beside this
                                  executable, which Run uses, and exit. Opens no
                                  window. Exit 0 it ran and is the DuckDB this
                                  binary links, 1 it did not run or is another
                                  version, 2 there is none.
  -h, --help                      Print this help and exit.
  -V, --version                   Print the version and embedded arc commit,
                                  then exit.

Exports (no window; <PROTOCOL> is a Protocol folder or its arcform.yaml, and
<PANEL> is a chart, dashboard or panel: x or x.yaml, looked for in charts/,
dashboards/ and panels/, or either with its folder in front, as charts/x; each
written path is printed, and the Protocol must have run):
  export-pdf                      The Protocol's bound report (report.md or
                                  manifest report:) as a PDF, with inline
                                  bindings, tables, charts, guard callouts, and
                                  provenance (default: <PROTOCOL>/report.pdf;
                                  --allow-failed-guards exports despite failed
                                  premise checks).
  export-png                      One chart, dashboard or panel as a PNG
                                  (default: <PROTOCOL>/exports/<x>.png, at
                                  --scale 2 and --theme light).
  export-data                     The rows a chart, dashboard or panel reads from
                                  the database, one file per table (default:
                                  <PROTOCOL>/exports/<table>.csv). --out is a
                                  directory when it reads several tables.
  Exit 0 wrote the files, 1 an export failed (each problem on stderr), 2 the
  command line is wrong.

Press F12 in the window to capture a screenshot to --shot-out.";

fn parse_args() -> Result<Invocation, String> {
    parse_args_from(std::env::args().skip(1))
}

/// The flag grammar, split from `std::env::args` so a test can feed it.
///
/// `--version`/`-V` and `--help`/`-h` short-circuit the moment they are seen,
/// whatever else is on the line: asking the binary its version or usage is not
/// a request to open it, so it wins over any spec or flag typed alongside.
///
/// Otherwise, unknown flags are reported and ignored — this window would rather
/// open than argue. `--shot-after` is the one exception: a value that does not
/// parse is an error, because the flag only exists for scripts, and a script
/// whose countdown was silently dropped gets a window that never exits instead
/// of a failed check.
fn parse_args_from(it: impl Iterator<Item = String>) -> Result<Invocation, String> {
    let mut it = it.peekable();
    if let Some(name) = it.next_if(|a| brightfield_shell::export::is_export_command(a)) {
        // `--help` still wins over the rest of an export line.
        let rest: Vec<String> = it.collect();
        if rest.iter().any(|a| a == "--help" || a == "-h") {
            return Ok(Invocation::Help);
        }
        return Ok(
            match brightfield_shell::export::parse_export(&name, rest.into_iter()) {
                Ok(export) => Invocation::Export(export),
                Err(message) => Invocation::ExportUsage(message),
            },
        );
    }
    let mut spec: Option<String> = None;
    let mut appearance: Option<Appearance> = None;
    let mut reduced_motion_override: Option<bool> = None;
    let mut shot_out = PathBuf::from("render-proof/live-screenshot.png");
    let mut flow = Flow::Vertical;
    let mut shot_after: Option<u32> = None;
    let mut exit_after_first_frame = false;
    let mut force_sample: Option<brightfield_sql::ir::SampleRate> = None;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--version" | "-V" => return Ok(Invocation::Version),
            "--help" | "-h" => return Ok(Invocation::Help),
            "--check-type-source" => return Ok(Invocation::CheckTypeSource),
            "--check-engine" => return Ok(Invocation::CheckEngine),
            "--theme" => {
                if let Some(v) = it.next() {
                    appearance = Appearance::parse(&v).or(Some(Appearance::Light));
                }
            }
            "--reduced-motion" => {
                reduced_motion_override = Some(true);
            }
            "--shot-out" => {
                if let Some(v) = it.next() {
                    shot_out = PathBuf::from(v);
                }
            }
            "--shot-after" => {
                let v = it.next().ok_or("--shot-after needs a frame count")?;
                shot_after = Some(
                    v.parse()
                        .map_err(|_| format!("--shot-after needs a frame count, not {v}"))?,
                );
            }
            "--exit-after-first-frame" => {
                exit_after_first_frame = true;
            }
            "--force-sample" => {
                let v = it.next().ok_or("--force-sample needs a power of two")?;
                let raw: u32 = v
                    .parse()
                    .map_err(|_| format!("--force-sample needs a positive integer, not {v}"))?;
                force_sample = Some(
                    brightfield_sql::ir::SampleRate::from_modulus(raw).ok_or_else(|| {
                        format!(
                            "--force-sample {raw} is not a power of two. Power-of-two moduli \
                             nest, so halving the rate can only ADD points; rounding {raw} \
                             silently would keep that true while the stated rate was a lie."
                        )
                    })?,
                );
            }
            "--flow" => {
                if let Some(v) = it.next() {
                    flow = if v == "horizontal" {
                        Flow::Horizontal
                    } else {
                        Flow::Vertical
                    };
                }
            }
            other if !other.starts_with("--") => spec = Some(other.to_string()),
            other => eprintln!("ignoring unknown flag {other}"),
        }
    }
    Ok(Invocation::Run(Args {
        spec,
        appearance,
        reduced_motion_override,
        shot_out,
        flow,
        shot_after,
        exit_after_first_frame,
        force_sample,
    }))
}

/// The F12 → live-screenshot latch (request in `ui`, capture next frame).
///
/// With `--shot-after N` the same latch also runs a countdown: N frames of
/// real rendering, then the identical request→capture→save path, then a
/// `ViewportCommand::Close`. The countdown holds `request_repaint` high while
/// it runs, because eframe paints on input and an untouched window would
/// otherwise stop producing the very frames being counted.
struct ShotLatch {
    shot_out: PathBuf,
    pending: bool,
    /// Frames left before the automatic capture fires; `None` once fired, or
    /// when the window is interactive-only.
    countdown: Option<u32>,
    /// Whether this latch was armed by `--shot-after` — i.e. whether a save
    /// should be followed by a close, success or not. A failed save still
    /// closes: the countdown run is a check, and a check that hangs on
    /// failure is not one.
    auto: bool,
    /// Raised only when the automatic capture's PNG is actually on disk; the
    /// exit gate `main` reads after the event loop returns.
    saved: Arc<AtomicBool>,
    /// Raised when this latch sent the `ViewportCommand::Close` that ends a
    /// countdown run. The window reads it and lets that close through without
    /// the question a close over an unsaved chart edit raises: the countdown
    /// run is a check with nobody to answer, and a check that stops at a
    /// question is a hang.
    closing: bool,
}

impl ShotLatch {
    fn new(shot_out: PathBuf, shot_after: Option<u32>, saved: Arc<AtomicBool>) -> Self {
        Self {
            shot_out,
            pending: false,
            countdown: shot_after,
            auto: shot_after.is_some(),
            saved,
            closing: false,
        }
    }

    /// Request on F12 (or countdown expiry), then save the image handed back
    /// on a later frame.
    fn tick(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.key_pressed(egui::Key::F12)) {
            self.request(ctx);
        }
        match self.countdown {
            Some(0) => {
                self.countdown = None;
                self.request(ctx);
            }
            Some(n) => self.countdown = Some(n - 1),
            None => {}
        }
        if self.auto && (self.countdown.is_some() || self.pending) {
            ctx.request_repaint();
        }
        if self.pending {
            let image = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(image) = image {
                self.pending = false;
                match save_color_image(&image, &self.shot_out) {
                    Err(e) => eprintln!("screenshot save failed: {e}"),
                    Ok(()) => {
                        eprintln!("live screenshot written: {}", self.shot_out.display());
                        if self.auto {
                            self.saved.store(true, Ordering::SeqCst);
                        }
                    }
                }
                if self.auto {
                    self.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn request(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        self.pending = true;
    }
}

/// The **one** `eframe::App` in the product.
///
/// It used to be two — one over the chart shell and one over the protocol
/// shell, chosen by sniffing the spec, each opening its own window. Two
/// `eframe::App`s is precisely what made it impossible for the chart and the
/// DAG to share a window, whatever the workbench underneath them could express.
/// What is left here is the window's own business and nothing else: the
/// screenshot latch, and handing the frame to [`MeridianApp`].
struct BrightfieldApp {
    app: MeridianApp,
    shot: ShotLatch,
    /// Where the layout is written, or `None` when this machine has nowhere to
    /// put one.
    ///
    /// Held by the host rather than by [`MeridianApp`] because this is the
    /// only place `startup::layout_path()` is called: `MeridianApp` writes
    /// only to a path it is handed, so nothing the headless tiers construct
    /// can name the developer's real `workspace-layout.json` — the file the
    /// PNG capture tier would otherwise overwrite on every `cargo test`. That
    /// is a property of who calls `layout_path`, checkable with
    /// `git grep -n 'layout_path()' -- crates/`, and **not** a claim that a
    /// headless window cannot write: `poll_layout` and `flush_layout` are
    /// `pub`, take any `&Path`, and `layout_wiring.rs` uses them to write real
    /// files into a scratch directory.
    layout_path: Option<PathBuf>,
    /// The window this launch asked for because of what it loaded, held until
    /// a frame has checked it against the monitor the window landed on — then
    /// `None`, and the user's own resizes are their business.
    ///
    /// `None` from the start for the two launches the cap has no business
    /// touching: one that restored the user's saved geometry, and one that
    /// opened on nothing and took `WindowGeometry`'s default. See the call in
    /// `main` that sets it.
    fit: Option<(f32, f32)>,
    /// The window's open queue, held until a frame routes the app menu's Quit onto it
    /// (`mac_open::route_menu_quit`), with the frames tried so far: the menu is the event loop's,
    /// made after this host is, so each frame tries until it is there. Past [`MENU_QUIT_TRIES`]
    /// a banner says Quit will not ask, and each later frame still tries, without asking for
    /// one, so a menu that arrives late is routed and the banner taken down. `None` once routed,
    /// and on a host with no menu to route.
    menu_quit: Option<(brightfield_shell::open_queue::OpenQueue, u32)>,
    /// Opt-in startup timing recorder (`BRIGHTFIELD_STARTUP_TRACE`), `None` when disabled.
    startup_trace: Option<brightfield_shell::startup_trace::StartupTrace>,
    /// Whether `--exit-after-first-frame` was passed on the command line.
    exit_after_first_frame: bool,
    /// Fallback deadline when `--exit-after-first-frame` runs without `BRIGHTFIELD_STARTUP_TRACE`.
    startup_exit_deadline: Option<std::time::Instant>,
    /// Captures a trace-write error so `main` returns non-zero instead of succeeding silently.
    startup_exit_error: Arc<std::sync::Mutex<Option<String>>>,
    /// Raised once `--exit-after-first-frame` requests window close so close guards let it pass.
    startup_closing: bool,
}

/// How many frames try to route the app menu's Quit, each asking for the next, before a banner
/// says it is not routed.
const MENU_QUIT_TRIES: u32 = 120;

/// Whether a frame reporting `outcome` is the last one that needs to ask.
///
/// One line of logic, lifted out of the frame loop because it is the whole of
/// the display cap's decision and inside `ui` it was reachable only through an
/// `eframe::Frame` — so nothing held it. Retiring on `MonitorUnknown` and never
/// arming the slot are, between them, exactly the two edits that put a window
/// back off the side of the screen, and a review found both with the entire
/// suite green. `window::fit_window_to_display` correctly *reports*
/// `MonitorUnknown`; whether the caller then retries or gives up is what
/// decides if the cap ever fires at all, and that belongs to this side.
const fn retires_the_fit(outcome: &DisplayFit) -> bool {
    match outcome {
        // Not mapped yet, so nothing was decided. Asking again costs one
        // comparison a frame until a monitor appears; giving up costs the cap.
        DisplayFit::MonitorUnknown => false,
        DisplayFit::Fits | DisplayFit::Shrunk(_) => true,
    }
}

/// Whether this launch's window size is the cap's business.
///
/// Only a content-derived size is: a geometry the user themselves dragged out
/// is theirs to have made too big, and the default a bootless launch takes is
/// small by construction. Extracted alongside [`retires_the_fit`] for the same
/// reason — the arming decision is half of the mechanism, and a `main` that
/// never arms is indistinguishable from one that has no cap.
const fn cap_applies(kept_geometry: bool, boot_is_empty: bool) -> bool {
    !kept_geometry && !boot_is_empty
}

impl BrightfieldApp {
    /// One frame of the host: what `eframe::App::ui` does, held here because
    /// that method's `eframe::Frame` is not constructible outside an
    /// operating-system window and this host does not read it.
    fn frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(trace) = self.startup_trace.as_mut() {
            trace.mark_first_frame_begin();
        }

        // Cmd+Q and the app menu's Quit, onto the window's queue, so a quit asks the close
        // question over a draft rather than ending the process unasked.
        if let Some((queue, tried)) = self.menu_quit.take() {
            #[cfg(target_os = "macos")]
            {
                let routed = objc2::MainThreadMarker::new().is_some_and(|main_thread| {
                    brightfield_shell::mac_open::route_menu_quit(main_thread, queue.clone(), || {})
                });
                if routed {
                    if tried >= MENU_QUIT_TRIES {
                        self.app.say_menu_quit_unrouted(false);
                    }
                    // The main menu is there, so the command list's menus go beside the app
                    // menu, read from the rows each frame publishes.
                    let built = objc2::MainThreadMarker::new().is_some_and(|main_thread| {
                        brightfield_shell::mac_menu::install(
                            main_thread,
                            &brightfield_keys::menu_bar(),
                            queue.clone(),
                            self.app.menu_state(),
                        )
                    });
                    if !built {
                        eprintln!("the menu bar's menus were not built: no main menu to add to");
                    }
                } else {
                    let tried = tried.saturating_add(1);
                    if tried < MENU_QUIT_TRIES {
                        ctx.request_repaint();
                    } else if tried == MENU_QUIT_TRIES {
                        eprintln!(
                            "the app menu's Quit could not be routed to the window yet: Cmd+Q \
                             from the menu will quit without asking about unsaved work"
                        );
                        self.app.say_menu_quit_unrouted(true);
                    }
                    self.menu_quit = Some((queue, tried));
                }
            }
            #[cfg(not(target_os = "macos"))]
            drop((queue, tried));
        }

        // The size this window was created at was read outwards from the graph
        // and knows nothing about the screen it landed on. This is the first
        // frame that can say — `window::fit_window_to_display` carries the
        // whole argument for why it cannot be said sooner, and why eframe's own
        // creation-time clamp does not cover this case.
        if let Some(natural) = self.fit {
            let outcome = fit_window_to_display(&ctx, natural);
            if let DisplayFit::Shrunk(size) = outcome {
                eprintln!(
                    "window: this display shows {}x{} of the {}x{} the document asks for — \
                     the canvas scrolls the rest",
                    size.x, size.y, natural.0, natural.1
                );
            }
            if retires_the_fit(&outcome) {
                self.fit = None;
            }
        }

        self.app.draw(ui);
        if let Some(trace) = self.startup_trace.as_mut() {
            if !trace.is_finished() {
                trace.mark_first_frame_end();
                let content_ready = if trace.launch_mode() == "welcome" {
                    true
                } else {
                    !self.app.has_pending_startup_open()
                };
                if content_ready && trace.launch_mode() != "welcome" && !trace.has_engine_ready() {
                    trace.mark_engine_ready();
                }
                match trace.poll_frame_exit(content_ready) {
                    brightfield_shell::startup_trace::StartupExitDecision::Continue => {
                        ctx.request_repaint_after(Duration::from_millis(10));
                    }
                    brightfield_shell::startup_trace::StartupExitDecision::Exit(result) => {
                        if let Err(err) = result {
                            eprintln!("startup trace write failed: {err}");
                            if let Ok(mut slot) = self.startup_exit_error.lock() {
                                *slot = Some(err);
                            }
                        }
                        if self.exit_after_first_frame {
                            self.startup_closing = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    brightfield_shell::startup_trace::StartupExitDecision::AlreadyFinished => {}
                }
            }
        } else if self.exit_after_first_frame && !self.startup_closing {
            let timed_out = self
                .startup_exit_deadline
                .is_some_and(|deadline| std::time::Instant::now() >= deadline);
            if !self.app.has_pending_startup_open() || timed_out {
                self.startup_closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(Duration::from_millis(10));
            }
        }
        self.shot.tick(&ctx);
        // The countdown's close is the host's own and asks nothing: the frame
        // after this one reads it as a close request, and the window has to
        // know by then. See `ShotLatch::closing`.
        if self.shot.closing || self.startup_closing {
            self.app.allow_close();
        }

        // After the draw, so this frame's drags are already in the tree.
        self.app.observe_window(&ctx);
        if let Some(path) = &self.layout_path {
            let now_ms = (ctx.input(|i| i.time) * 1000.0) as u64;
            if let Some(Err(e)) = self.app.poll_layout(now_ms, path) {
                eprintln!("layout save failed: {e}");
            }
            // eframe paints on input, not continuously. Without this, a user
            // who drags a splitter and then leaves the window alone generates
            // no more frames, the countdown never reaches its deadline, and
            // the change survives only as far as `on_exit` — which a crash
            // does not reach, and bounding that loss is what the debounce is
            // for.
            if self.app.layout_armed() {
                ctx.request_repaint_after(Duration::from_millis(SAVE_DEBOUNCE_MS));
            }
        }
    }
}

impl eframe::App for BrightfieldApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }

    /// The frame tone, which is what each band and the ground between
    /// regions are filled with, so nothing of another tone shows where no
    /// region paints.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        brightfield_workbench::chrome::colour(
            meridian_design::semantic(visuals.dark_mode).surfaces.frame,
        )
        .to_normalized_gamma_f32()
    }

    /// Write the layout on the way out, debounce or not.
    ///
    /// `on_exit` and not `App::save`: eframe's `persistence` feature is off in
    /// this build, which makes `save` a no-op the integration never calls —
    /// wiring the flush there would look right, compile, and never run. This
    /// signature is the `#[cfg(not(feature = "glow"))]` arm; enabling glow
    /// would grow a `gl` parameter and break this loudly, which is the right
    /// direction for it to break in.
    fn on_exit(&mut self) {
        if let Some(trace) = self.startup_trace.as_mut() {
            if !trace.is_finished() {
                let timed_out = trace.has_timed_out();
                if let Err(err) = trace.finish_and_write(timed_out) {
                    eprintln!("startup trace write failed: {err}");
                    if let Ok(mut slot) = self.startup_exit_error.lock() {
                        *slot = Some(err);
                    }
                }
            }
        }
        self.app.shutdown_telemetry();
        if let Some(path) = &self.layout_path {
            if let Some(Err(e)) = self.app.flush_layout(path) {
                eprintln!("layout flush failed: {e}");
            }
        }
        brightfield_shell::data_file::remove_generated_specs();
    }
}

fn save_color_image(image: &egui::ColorImage, out: &std::path::Path) -> Result<(), String> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let [w, h] = image.size;
    let mut bytes = Vec::with_capacity(w * h * 4);
    for px in &image.pixels {
        bytes.extend_from_slice(&[px.r(), px.g(), px.b(), px.a()]);
    }
    let img = image::RgbaImage::from_raw(w as u32, h as u32, bytes)
        .ok_or_else(|| "screenshot buffer size mismatch".to_string())?;
    img.save(out).map_err(|e| format!("{}: {e}", out.display()))
}

/// eframe's shared wgpu device/queue/renderer → an [`EguiCanvasHost`].
///
/// Called once per document. Every handle it takes is an `Arc` clone, so a
/// second host costs one `VelloRenderer` and nothing else — which is what lets
/// the two views go on owning their own canvases inside one window.
fn host_from_frame(cc: &eframe::CreationContext<'_>) -> Result<EguiCanvasHost, String> {
    let rs = cc
        .wgpu_render_state
        .as_ref()
        .ok_or_else(|| "eframe did not start on the wgpu backend".to_string())?;
    let device = rs.device.clone();
    let queue = rs.queue.clone();
    let egui_renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>> = rs.renderer.clone();
    let vello = VelloRenderer::from_shared(device.clone(), queue.clone());
    Ok(EguiCanvasHost::new(device, queue, vello, egui_renderer))
}

/// Set by the outer phase of `--check-type-source` on the sealed child, so the
/// child knows it is the child. Not trusted on its own — the child verifies
/// the environment it actually got.
const SEALED_MARKER: &str = "BRIGHTFIELD_TYPE_SOURCE_SEALED";

/// What the outer phase puts back after clearing the environment.
///
/// Not the whole of what the sealed phase may see: [`SEALED_ENV_SELF_SET`] is
/// permitted alongside it, and the two together are what the stowaway check
/// admits.
///
/// An ALLOWLIST, not a list of variables to strip, and that choice is the
/// point. A denylist is a list of the redirections somebody has thought of: it
/// was wrong about `FINETYPE_INJECT_LABEL` before anyone looked, and it will be
/// wrong again the next time FineType, `hf_hub` or DuckDB reads a new one. This
/// is right by construction — a variable nobody has heard of yet is absent
/// because everything is absent.
///
/// Each entry is here because the run needs it, and each is SET by the outer
/// phase rather than inherited, so none of them carries a value the caller
/// chose:
///
/// - `PATH` — a fixed system path. Nothing is resolved through it (the child is
///   exec'd by absolute path); it is set because a process with no `PATH` at
///   all is a strange thing to hand a library.
/// - `HOME`, `TMPDIR` — inside a fresh directory the outer phase creates and
///   deletes. Any cache a dependency reaches for lands there, empty, and is
///   thrown away. This is what closes `hf_hub`'s fallback, which resolves
///   `$HOME/.cache/huggingface` when `HF_HOME` is unset — and `HF_HOME` is
///   unset because it is not on this list.
/// - `LC_ALL`, `LANG` — pinned to `C` so a locale cannot move a comparison.
const SEALED_ENV: &[&str] = &["PATH", "HOME", "TMPDIR", "LC_ALL", "LANG", SEALED_MARKER];

/// Variables the platform or child writes into the process after `execve`,
/// which the clear cannot remove and the outer phase does not set.
///
/// `__CF_USER_TEXT_ENCODING` appears in this binary's sealed child because it
/// links CoreFoundation, which records the account's text encoding in its own
/// environment at initialisation. A bare Rust binary spawning a child with
/// `env_clear` shows an environment of exactly what it set — including when the
/// grandparent exported `__CF_USER_TEXT_ENCODING=HOSTILE`, which does not
/// survive the clear. In the macOS managed edition running inside App Sandbox,
/// the system also populates `APP_SANDBOX_CONTAINER_ID` and
/// `CFFIXED_USER_HOME` after `execve`.
///
/// Anything ELSE a future dependency injects will fail this check loudly rather
/// than pass quietly, which is the direction to fail in.
#[cfg(all(target_os = "macos", feature = "managed-edition"))]
const SEALED_ENV_SELF_SET: &[&str] = &[
    "__CF_USER_TEXT_ENCODING",
    "APP_SANDBOX_CONTAINER_ID",
    "CFFIXED_USER_HOME",
];
#[cfg(not(all(target_os = "macos", feature = "managed-edition")))]
const SEALED_ENV_SELF_SET: &[&str] = &["__CF_USER_TEXT_ENCODING"];

/// `--check-engine`: report whether the DuckDB CLI the Run control would hand
/// to `arc` is staged beside this executable, runs, and is the DuckDB this
/// binary links. `scripts/check-artifact-engine.sh` runs it out of a packaged
/// artefact.
///
/// Asked of this binary rather than read off the artefact from outside,
/// because two of its three answers are known here: where the runner looks
/// ([`brightfield_shell::run::staged_engine_beside`] from this executable's own
/// path) and which DuckDB was linked in.
///
/// Exit `0` the engine ran and matches, `1` it is staged and did not run or is
/// another DuckDB, `2` nothing is staged — a supported local build, as the type
/// source's absence is, and a packaging defect in a release.
fn check_engine() -> i32 {
    use brightfield_shell::run::{check_staged_engine, linked_duckdb_version, EngineCheck};
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("check-engine: cannot locate this executable: {e}");
            return 1;
        }
    };
    let linked = match linked_duckdb_version() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("check-engine: the DuckDB this binary links did not report its version: {e}");
            return 1;
        }
    };
    match check_staged_engine(&exe, &linked) {
        EngineCheck::Matches { engine, version } => {
            println!(
                "check-engine: {} ran and is DuckDB {version}, the DuckDB this binary links",
                engine.display()
            );
            0
        }
        EngineCheck::Broken { engine, reason } => {
            eprintln!("check-engine: the engine at {} {reason}", engine.display());
            1
        }
        EngineCheck::Absent => {
            eprintln!(
                "check-engine: no engine staged beside {}, so Run would use a duckdb on the \
                 search path",
                exe.display()
            );
            2
        }
    }
}

/// `--check-type-source`: run the bundled semantic type source and report what
/// happened, from inside this binary, with no window.
///
/// This exists because the thing worth checking about a packaged Brightfield's
/// type source cannot be seen from outside it. The bundle's FILES can be read
/// off disk by `scripts/check-bundled-extension.sh`; what that cannot say is
/// whether the DuckDB this binary links will load that extension, whether the
/// model beside it is loadable, and whether the pair can actually put a label
/// on a column.
///
/// # What a zero exit does and does not establish
///
/// Read this before quoting the result, because the useful reading is narrower
/// than the obvious one. Exit 0 says:
///
/// - a bundle is present beside this executable and, if it carries a manifest,
///   matches it;
/// - the extension's ABI matches the DuckDB this binary links, and it loaded;
/// - the environment was sealed to [`SEALED_ENV`] and [`SEALED_ENV_SELF_SET`];
/// - a column was typed and its values validated against that label.
///
/// **On its own it does not say the artefact is self-contained.** This process
/// seals the environment and the working directory, not the filesystem. Two
/// routes out of the bundle are known: `config.value_embed_model` in the
/// model's own config is resolved as a path and an absolute one leaves the
/// artefact entirely, and FineType's Model2Vec loader falls back to a
/// cwd-relative `models/model2vec`. The working directory is sealed below,
/// which closes the second; the first is inside FineType's path resolution and
/// nothing in this process can see it.
///
/// So containment is the caller's jail, not this function's.
/// `scripts/verify-airgapped.sh` runs this flag under a macOS sandbox that
/// refuses to read any file outside the unpacked artefact and a named list of
/// system paths (`scripts/airgap-jail.sh`), deny-by-default rather than an
/// enumeration of the ways out, which has been wrong about a code path, an
/// environment variable and a working directory in turn. The sealed directory
/// below is made under [`std::env::temp_dir`], which reads `TMPDIR`, and that
/// is how a jail grants it: the script points `TMPDIR` inside the directory it
/// grants, since the name this process picks is not known until it runs.
///
/// # Why it runs twice
///
/// An earlier version of this check reported success on a bundle whose weights
/// were eighteen bytes of rubbish, whenever `FINETYPE_MODEL_DIR` happened to be
/// exported in the caller's environment: the extension took the model from
/// there, classified perfectly, and the check said the artefact worked. It had
/// asked whether the answer was right without asking where the inputs came
/// from, which is the only question an artefact check exists to answer.
///
/// Refusing that one variable would have been the nearest fix and the wrong
/// shape. So the outer phase re-execs this binary with the environment CLEARED
/// and only [`SEALED_ENV`] put back, and the inner phase refuses to proceed if
/// it sees anything outside that list and [`SEALED_ENV_SELF_SET`]. A re-exec
/// rather than clearing the variables in
/// place, because the dynamic loader reads `DYLD_*` / `LD_*` before `main` runs
/// and a process cannot un-substitute a library that was already interposed
/// into it.
///
/// # Exit codes
///
/// Distinct because the outcomes want different actions:
///
/// - `0` — a bundle was found, came up, and typed a column. Its name, the
///   directory, the label and the value-check result go to stdout.
/// - `1` — a bundle is present and did not work, or the sealed environment
///   could not be established. The reason goes to stderr. A packaging defect.
/// - `2` — there is no bundle beside this executable. Not a defect: a build
///   packaged without one is supported (see `scripts/package.sh`).
fn check_type_source() -> i32 {
    if std::env::var_os(SEALED_MARKER).is_none() {
        return reexec_sealed();
    }
    // The marker is a hint, not a credential — a caller can export it too. What
    // is trusted is the environment actually present.
    let stowaways = unsealed_variables();
    if !stowaways.is_empty() {
        eprintln!(
            "check-type-source: refusing to report on an artefact with {} variable(s) outside \
             the sealed allowlist: {}. Each one can redirect a file the check reads, so a \
             verdict taken here would be about the machine and not the artefact.",
            stowaways.len(),
            stowaways.join(", ")
        );
        return 1;
    }
    sealed_check_type_source()
}

/// Environment variables present that the sealed phase does not permit.
fn unsealed_variables() -> Vec<String> {
    unsealed_among(std::env::vars_os().map(|(k, _)| k.to_string_lossy().into_owned()))
}

/// The allowlist decision itself, over a supplied set of names.
///
/// Split from the live environment so a test can drive it: a test process is
/// full of Cargo's own variables, so a check that reads the real environment
/// can only ever be exercised by the sealed child it is meant to protect.
fn unsealed_among(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut found: Vec<String> = names
        .into_iter()
        .filter(|k| !SEALED_ENV.contains(&k.as_str()) && !SEALED_ENV_SELF_SET.contains(&k.as_str()))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Re-run this binary's `--check-type-source` with a scrubbed environment, and
/// forward its verdict.
///
/// The sandbox a caller has put this process in — `sandbox-exec` on macOS,
/// `unshare -rn` on Linux — applies to the whole process tree, so the child is
/// jailed exactly as the parent was. Neither scrubs the environment, which is
/// why this is needed at all.
fn reexec_sealed() -> i32 {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("check-type-source: cannot locate this executable: {e}");
            return 1;
        }
    };
    // A directory of this run's own, so HOME and TMPDIR point somewhere empty
    // and disposable rather than anywhere the caller chose.
    let sealed_root =
        std::env::temp_dir().join(format!("brightfield-type-source-{}", std::process::id()));
    let home = sealed_root.join("home");
    let tmp = sealed_root.join("tmp");
    if let Err(e) = std::fs::create_dir_all(&home).and_then(|()| std::fs::create_dir_all(&tmp)) {
        eprintln!("check-type-source: cannot make a sealed working directory: {e}");
        return 1;
    }

    // In a Mac App Store bundle, a sandboxed app cannot re-exec its own main
    // executable (`Contents/MacOS/brightfield`) because only helpers carry
    // `com.apple.security.inherit`; `Runner::for_executable` resolves
    // `Contents/Helpers/brightfield-helper` when present (at the same bundle
    // depth as `Contents/MacOS/`) and falls back to `exe` otherwise.
    let runner = brightfield_shell::run::Runner::for_executable(exe);
    let child_exe = runner.program();

    let status = std::process::Command::new(child_exe)
        .arg("--check-type-source")
        // The child inherits the caller's working directory unless told
        // otherwise, and a relative path is an input like any other: FineType's
        // Model2Vec loader falls back to a cwd-relative `models/model2vec`, so
        // running the check from a directory that happens to contain one lets
        // a bundle with its encoder deleted pass. Measured: from a neutral
        // directory that bundle exits 1, from such a directory it exited 0.
        .current_dir(&sealed_root)
        .env_clear()
        .env(SEALED_MARKER, "1")
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("TMPDIR", &tmp)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .status();

    std::fs::remove_dir_all(&sealed_root).ok();

    match status {
        Ok(s) => match s.code() {
            Some(code) => code,
            None => {
                eprintln!(
                    "check-type-source: sealed child {} terminated without an exit code ({s})",
                    child_exe.display()
                );
                1
            }
        },
        Err(e) => {
            eprintln!(
                "check-type-source: cannot re-run {} sealed: {e}",
                child_exe.display()
            );
            1
        }
    }
}

/// The check itself, in a process whose environment has been verified minimal.
///
/// It opens by reporting the seal it is running under — the working directory,
/// `HOME`, and the variables it can see, by name. That line is not decoration:
/// it is how the seal is observable from outside the process, and
/// `crates/brightfield-shell/tests/type_source_seal.rs` reads it to prove that
/// a hostile `HOME` and working directory did not reach here. A seal nothing
/// can observe is a seal nothing can test.
fn sealed_check_type_source() -> i32 {
    use brightfield_engine::semantic::{self, TypeSourceSpec};
    use brightfield_engine::{
        Engine, LoadOptions, NetworkPolicy, ProfileOutcome, SemanticType, ValueCheck,
    };
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_spec::{parse_spec, Format};

    // Deliberately values whose meaning a DuckDB type cannot carry: the point
    // of the check is that something ANSWERED, not that VARCHAR is VARCHAR.
    const FIXTURE: &str = r#"
data:
  probe:
    - { email: "alice@example.com" }
    - { email: "bob@example.org" }
    - { email: "carol@example.net" }
    - { email: "dan@corp.co.uk" }
plot:
  - mark: dot
    data: { from: probe }
"#;

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("?"));
    let home = std::env::var("HOME").unwrap_or_else(|_| "?".to_string());
    // The NAMES, not just a count. A count cannot distinguish a sealed run from
    // one carrying a stowaway of the same size, and the list is short by
    // construction — if it ever is not, that is the thing worth seeing.
    let mut names: Vec<String> = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    names.sort();
    println!(
        "check-type-source: sealed — env [{}], cwd {}, HOME {}",
        names.join(" "),
        cwd.display(),
        home
    );

    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("check-type-source: cannot locate this executable: {e}");
            return 1;
        }
    };
    let Some(bundle) = semantic::bundle_beside(&exe) else {
        println!(
            "check-type-source: no type source bundled beside {}",
            exe.display()
        );
        return 2;
    };

    // THE APPLICATION'S OWN DEFAULT, held against the bundle this function has
    // just located by hand.
    //
    // Opening a data file does not build a `LoadOptions`: it takes
    // `data_file::OpenOptions::type_source`, whose default is
    // `LoadOptions::packaged`'s answer. That default was read nowhere with a
    // bundle in place — the options built below are this function's own,
    // because it needs the seal, and a test binary has `target/debug/deps`
    // beside it rather than a bundle directory. Measured with the default
    // changed to `None`: the `column_header_band`, `data_file` and
    // `one_step_protocol` targets ran 60 tests between them and 60 passed,
    // and this check passed too, over a build whose window would open a file
    // and state its storage type where its meaning belongs. This is the one
    // process that can tell the difference, which is why the question is
    // asked here.
    match brightfield_shell::data_file::OpenOptions::default().type_source {
        Some(TypeSourceSpec::Bundle(ref dir)) if *dir == bundle => {}
        other => {
            eprintln!(
                "check-type-source: a bundle is at {} and \
                 data_file::OpenOptions::default() resolves {other:?} — opening a file in \
                 this build would ask nobody what its columns mean",
                bundle.display()
            );
            return 1;
        }
    }

    let Ok(parsed) = parse_spec(FIXTURE, Format::Yaml) else {
        eprintln!("check-type-source: the built-in fixture does not parse");
        return 1;
    };
    let Ok(analysis) = analyse_spec(&parsed.spec) else {
        eprintln!("check-type-source: the built-in fixture does not analyse");
        return 1;
    };
    // An empty directory of this run's own. `LOAD` takes the bundled extension
    // by absolute path so it could not be redirected here — but DuckDB's
    // extension directory defaults to `~/.duckdb`, and a machine with FineType
    // already installed has one sitting in it. Pointing this at an empty
    // directory means an extension resolved by NAME has nowhere to come from,
    // so a warm cache cannot stand in for the artefact. One route closed, not
    // the filesystem — see this function's caller for what that leaves open.
    let ext_dir = std::env::temp_dir().join("brightfield-type-source-extensions");
    if let Err(e) = std::fs::create_dir_all(&ext_dir) {
        eprintln!("check-type-source: cannot make an empty extension directory: {e}");
        return 1;
    }
    let options = LoadOptions {
        network: NetworkPolicy::Disabled,
        extension_directory: Some(ext_dir),
        type_source: Some(TypeSourceSpec::Bundle(bundle.clone())),
        ..LoadOptions::default()
    };
    let session = match Engine::new().load_spec_with(parsed.spec, analysis, None, &options) {
        Ok(load) => load.session,
        Err(e) => {
            eprintln!("check-type-source: the fixture would not load: {e}");
            return 1;
        }
    };
    if let Some(reason) = session.type_source_error() {
        eprintln!("check-type-source: {bundle:?} did not come up: {reason}");
        return 1;
    }
    let Some(name) = session.type_source_name() else {
        eprintln!("check-type-source: no type source and no reason given — this is a bug");
        return 1;
    };
    println!("check-type-source: {name} at {}", bundle.display());

    let Some(profile) = session
        .profile_sources()
        .into_iter()
        .find(|p| p.name == "probe")
    else {
        eprintln!("check-type-source: the fixture produced no source to profile");
        return 1;
    };
    let ProfileOutcome::Profiled { columns, .. } = profile.outcome else {
        eprintln!("check-type-source: the fixture's source could not be profiled");
        return 1;
    };
    let Some(column) = columns.into_iter().find(|c| c.name == "email") else {
        eprintln!("check-type-source: the fixture's column vanished");
        return 1;
    };

    // A label is required, and so is a check behind it. `Unlabelled` is exactly
    // what a bundle whose model did not load produces, and it is the outcome
    // this whole check exists to refuse.
    match column.semantic {
        SemanticType::Labelled { label, check, .. } => {
            match check {
                ValueCheck::Checked { checked, failed } => println!(
                    "check-type-source: {} typed as {label}, {}/{} values satisfy it",
                    column.type_name,
                    checked - failed,
                    checked
                ),
                other => {
                    eprintln!(
                        "check-type-source: typed as {label}, but nothing checked the values \
                         ({other:?}) — the schema catalogue does not describe what the model \
                         emits"
                    );
                    return 1;
                }
            }
            opened_files_name_what_their_column_means()
        }
        other => {
            eprintln!("check-type-source: the bundle put no usable label on the column: {other:?}");
            1
        }
    }
}

/// The second leg: the application's OWN open, through `data_file::open`.
///
/// **The check above proves the bundle can label a column. This proves the
/// route a person takes does.** They are not the same claim and the gap
/// between them is where two defects sat at once.
///
/// The first is what the options say. The check above builds its own
/// `LoadOptions` because it needs the seal, and what
/// `data_file::OpenOptions::default` resolves or what `data_file::open` passes
/// went unread. Measured with `open` passing `type_source: None`: 839 shell
/// tests green, both bundle-present band tests green, this binary exit 0 — over
/// a build in which a file a reader opens draws its storage type where its
/// meaning belongs.
///
/// The second is the cache. The check above runs `NetworkPolicy::Disabled`,
/// which switches autoloading off; `data_file::open` leaves it on, which is
/// what a Parquet needs. So this leg is the one that runs the type source up
/// with autoload live — and it runs it here, under the sealed `HOME` this
/// process made itself, which is empty. That is the condition a fresh machine
/// is in and a developer's laptop is not: the same code aborted with `SIGABRT`
/// on a cold `HOME` and passed on a warm one, and the checks that existed ran
/// warm.
///
/// The fixtures are written into the sealed temporary directory at run time,
/// because a packaged artefact carries no data files beside the binary. The
/// Parquet's few hundred bytes are compiled in for that reason; it is a probe
/// of the reader, not a dataset, and nothing outside this check reads it.
fn opened_files_name_what_their_column_means() -> i32 {
    // Two columns, and the second is not decoration: an identifying column gets
    // no tile, so a table of just that one leaves the dashboard empty and
    // `data_file::open` refuses it.
    const CSV: &[u8] = b"reply_to,messages\n\
                         alice.a00@example.com,3\n\
                         bob.b01@example.org,10\n\
                         carol.c02@example.net,17\n\
                         dan.d03@example.edu,24\n";
    // The same four rows as a Parquet, so the one difference between the two
    // opens is the reader. See `crates/brightfield-shell/assets/check/README.md`
    // for how it was written.
    const PARQUET: &[u8] = include_bytes!("../assets/check/open-probe.parquet");

    let code = opened_file_names_what_its_column_means("check-type-source-open.csv", CSV);
    if code != 0 {
        return code;
    }
    let code = opened_file_names_what_its_column_means("check-type-source-open.parquet", PARQUET);
    if code != 0 {
        return code;
    }
    #[cfg(feature = "managed-edition")]
    {
        let code = opened_own_csv_names_types_and_surfaces_failed_casts();
        if code != 0 {
            return code;
        }
    }
    nothing_was_acquired_into_the_cold_home()
}

/// The third leg (managed Mac App Store edition): opening a multi-column CSV
/// through `data_file::open_any` (the own-files Protocol path that the window
/// uses), asserting that semantic column types populate in `ColumnFacts` and
/// that failed-cast sentinel rows surface in `airports__failed`.
///
/// Gated to `managed-edition` because the full edition's `scripts/verify-airgapped.sh`
/// runs `--check-type-source` under `scripts/airgap-jail.sh`, whose read-jail
/// allowlist omits `/dev/null` needed by `Stdio::null()` when spawning `arc`.
#[cfg(feature = "managed-edition")]
fn opened_own_csv_names_types_and_surfaces_failed_casts() -> i32 {
    use brightfield_shell::data_file::{self, Opened};
    use brightfield_shell::run::{staged_engine_beside, Runner};

    // 22 rows with coordinates, country names, city/IATA codes, and two `\N`
    // sentinels in `utc_offset` (2/22 = 9.1%, within FineType's 10% usability
    // floor so `utc_offset` is typed and cast, sending both sentinels to
    // `airports__failed`).
    const AIRPORTS_CSV: &str = "\
id,name,city,country,iata,latitude,longitude,utc_offset,opened_date\n\
1,Sydney Kingsford Smith,Sydney,Australia,SYD,-33.9461,151.1772,10,1920-01-09\n\
2,London Heathrow,London,United Kingdom,LHR,51.4700,-0.4543,0,1946-05-31\n\
3,John F Kennedy Intl,New York,United States,JFK,40.6413,-73.7781,-5,1948-07-01\n\
4,Tokyo Haneda,Tokyo,Japan,HND,35.5494,139.7798,9,1931-08-25\n\
5,Paris Charles de Gaulle,Paris,France,CDG,49.0097,2.5479,1,1974-03-08\n\
6,Frankfurt Airport,Frankfurt,Germany,FRA,50.0379,8.5622,1,1936-07-08\n\
7,Toronto Pearson,Toronto,Canada,YYZ,43.6777,-79.6248,-5,1939-08-29\n\
8,Sao Paulo Guarulhos,Sao Paulo,Brazil,GRU,-23.4356,-46.4731,-3,1985-01-20\n\
9,Singapore Changi,Singapore,Singapore,SIN,1.3644,103.9915,8,1981-07-01\n\
10,Auckland Airport,Auckland,New Zealand,AKL,-37.0082,174.7850,12,1966-01-29\n\
11,Amsterdam Schiphol,Amsterdam,Netherlands,AMS,52.3105,4.7683,1,1916-09-16\n\
12,Madrid Barajas,Madrid,Spain,MAD,40.4719,-3.5626,1,1931-04-22\n\
13,Rome Fiumicino,Rome,Italy,FCO,41.8003,12.2389,1,1961-01-15\n\
14,Seoul Incheon,Seoul,South Korea,ICN,37.4602,126.4407,9,2001-03-29\n\
15,Dubai Intl,Dubai,United Arab Emirates,DXB,25.2532,55.3657,4,1960-09-30\n\
16,Zurich Airport,Zurich,Switzerland,ZRH,47.4647,8.5492,1,1948-06-14\n\
17,Dublin Airport,Dublin,Ireland,DUB,53.4213,-6.2701,0,1940-01-19\n\
18,Vienna Intl,Vienna,Austria,VIE,48.1103,16.5697,1,1954-01-01\n\
19,Stockholm Arlanda,Stockholm,Sweden,ARN,59.6519,17.9186,1,1962-04-01\n\
20,Helsinki Vantaa,Helsinki,Finland,HEL,60.3172,24.9633,2,1952-07-10\n\
21,Remote Outpost,Ushuaia,Argentina,USH,-54.8433,-68.2958,\\N,1995-11-27\n\
22,Polar Strip,Longyearbyen,Norway,LYR,78.2461,15.4656,\\N,1975-09-02\n";

    let Ok(exe) = std::env::current_exe() else {
        eprintln!("check-type-source: cannot locate executable for own-files CSV check");
        return 1;
    };
    if staged_engine_beside(&exe).is_none() {
        eprintln!(
            "check-type-source: no DuckDB helper staged beside {} in managed build",
            exe.display()
        );
        return 1;
    }
    let Some(runner) = Runner::this_binary() else {
        eprintln!("check-type-source: cannot locate runner for own-files CSV check");
        return 1;
    };

    let work = std::env::temp_dir().join("check-type-source-own");
    for sub in ["config", "protocols", "history", "db"] {
        if let Err(e) = std::fs::create_dir_all(work.join(sub)) {
            eprintln!("check-type-source: cannot make {sub} dir: {e}");
            return 1;
        }
    }
    std::env::set_var(
        brightfield_shell::startup::CONFIG_DIR_VAR,
        work.join("config"),
    );
    std::env::set_var(
        brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
        work.join("protocols"),
    );
    std::env::set_var("ARCFORM_HISTORY_DIR", work.join("history"));
    std::env::set_var("ARCFORM_DB_DIR", work.join("db"));

    let csv = work.join("airports.csv");
    if let Err(e) = std::fs::write(&csv, AIRPORTS_CSV) {
        eprintln!("check-type-source: cannot write airports.csv: {e}");
        return 1;
    }

    let (opened, protocol) = match data_file::open_any(&csv, &runner) {
        Ok(Opened::OneTable(opened, protocol)) => (opened, protocol),
        Ok(Opened::Model(_)) => {
            eprintln!("check-type-source: opening airports.csv produced a multi-table Model");
            return 1;
        }
        Err(e) => {
            eprintln!("check-type-source: opening airports.csv via open_any failed: {e}");
            return 1;
        }
    };

    let required = [
        "city",
        "country",
        "iata",
        "latitude",
        "longitude",
        "utc_offset",
    ];
    let mut labelled = 0usize;
    for name in required {
        let Some(facts) = opened.protocol.columns.iter().find(|c| c.column == name) else {
            eprintln!("check-type-source: opened airports.csv has no {name} column");
            return 1;
        };
        let Some(label) = facts.label.as_deref() else {
            eprintln!(
                "check-type-source: opening airports.csv left {name} at raw storage type {} with no semantic label",
                facts.storage
            );
            return 1;
        };
        if facts.leaf == facts.storage {
            eprintln!(
                "check-type-source: airports.csv column {name} ({label}) still displays raw storage type {}",
                facts.storage
            );
            return 1;
        }
        labelled += 1;
    }

    let db = match arc::spec::protocol_db_path(&protocol.dir) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("check-type-source: cannot locate Protocol database: {e}");
            return 1;
        }
    };
    let conn = match duckdb::Connection::open_with_flags(
        &db,
        match duckdb::Config::default().access_mode(duckdb::AccessMode::ReadOnly) {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!("check-type-source: read-only DuckDB config failed: {e}");
                return 1;
            }
        },
    ) {
        Ok(conn) => conn,
        Err(e) => {
            eprintln!(
                "check-type-source: cannot open Protocol database {}: {e}",
                db.display()
            );
            return 1;
        }
    };
    let mut stmt = match conn.prepare(
        "SELECT __source_row, \"column\", \"value\" FROM airports__failed ORDER BY __source_row",
    ) {
        Ok(stmt) => stmt,
        Err(e) => {
            eprintln!("check-type-source: airports__failed query failed: {e}");
            return 1;
        }
    };
    let failed: Vec<(i64, String, String)> =
        match stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))) {
            Ok(rows) => match rows.collect::<Result<Vec<_>, _>>() {
                Ok(rows) => rows,
                Err(e) => {
                    eprintln!("check-type-source: reading airports__failed failed: {e}");
                    return 1;
                }
            },
            Err(e) => {
                eprintln!("check-type-source: executing airports__failed query failed: {e}");
                return 1;
            }
        };
    let expected = vec![
        (21_i64, "utc_offset".to_string(), "\\N".to_string()),
        (22_i64, "utc_offset".to_string(), "\\N".to_string()),
    ];
    if failed != expected {
        eprintln!("check-type-source: airports__failed held {failed:?}, expected {expected:?}");
        return 1;
    }

    println!(
        "check-type-source: opening airports.csv via open_any semantically typed {labelled}/{} columns and surfaced {} failed-cast rows in airports__failed",
        required.len(),
        failed.len()
    );
    0
}

/// One open through `data_file::open`, refused unless the file's identifying
/// column comes back with a meaning distinct from its storage type.
///
/// The Parquet call is the one a fresh machine can fail. With a bundle beside
/// this binary the session's connection is the relaxed one — autoinstall off,
/// the extension repository unresolvable — so `read_parquet` has to come from
/// what the binary links. Under the empty `HOME` this sealed process runs in,
/// there is no cached extension to stand in for it. That is the configuration
/// a packaged build opens its first Parquet in, and no test reaches it: the
/// shell's test binaries have no bundle beside them.
fn opened_file_names_what_its_column_means(file_name: &str, bytes: &[u8]) -> i32 {
    const COLUMN: &str = "reply_to";

    let path = std::env::temp_dir().join(file_name);
    if let Err(e) = std::fs::write(&path, bytes) {
        eprintln!("check-type-source: cannot write {file_name} to open: {e}");
        return 1;
    }

    let opened = match brightfield_shell::data_file::open(&path.to_string_lossy()) {
        Ok(opened) => opened,
        Err(e) => {
            eprintln!("check-type-source: opening {file_name} failed: {e}");
            return 1;
        }
    };
    let Some(facts) = opened.protocol.columns.iter().find(|c| c.column == COLUMN) else {
        eprintln!("check-type-source: the opened {file_name} has no {COLUMN} column");
        return 1;
    };

    let Some(label) = facts.label.as_deref() else {
        eprintln!(
            "check-type-source: opening {file_name} put no meaning on {COLUMN} — it is stored \
             as {} and the grid would draw that word twice. The bundle labels this column when \
             asked directly, so what failed is the route: data_file::open passes no type \
             source, or OpenOptions::default resolves none.",
            facts.storage
        );
        return 1;
    };
    if facts.leaf == facts.storage {
        eprintln!(
            "check-type-source: {COLUMN} in {file_name} is labelled {label} and the grid's \
             header would still draw {} on both halves of its row",
            facts.storage
        );
        return 1;
    }
    println!(
        "check-type-source: opening {file_name} names {COLUMN} as {label} ({}), stored as {}",
        facts.leaf, facts.storage
    );
    0
}

/// Refuse the artefact if the opens above left an extension in DuckDB's cache
/// under the sealed `HOME`.
///
/// The relaxed connection cannot install anything, so this should hold by
/// construction. It is asked anyway because a pass that downloaded the reader
/// on its way would look identical from the lines above, and a packaged build
/// with extension downloads off would then fail its first Parquet on a machine
/// that never ran DuckDB.
fn nothing_was_acquired_into_the_cold_home() -> i32 {
    let Some(home) = std::env::var_os("HOME") else {
        eprintln!("check-type-source: the sealed run has no HOME to inspect");
        return 1;
    };
    let cache = PathBuf::from(home).join(".duckdb");
    match std::fs::read_dir(&cache) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            eprintln!("check-type-source: cannot read {}: {e}", cache.display());
            return 1;
        }
        Ok(mut entries) => {
            if entries.next().is_some() {
                eprintln!(
                    "check-type-source: the opens left an extension cache at {} — the \
                     sealed HOME started empty, so this build fetched what it should link",
                    cache.display()
                );
                return 1;
            }
        }
    }
    println!(
        "check-type-source: {} is still empty after the opens",
        cache.display()
    );
    0
}

/// Format `--version`: Brightfield's own crate version, followed on the next
/// line by the embedded `arc` runner's `--version` line (which carries the
/// pinned commit).
///
/// Under Rosetta, `RUNNER_ENV` refuses by design while `--version` itself must
/// still exit 0 (`version_and_help_still_succeed_under_rosetta` in
/// `tests/rosetta_refusal.rs`), so the embedded runner is not spawned there.
fn version_output() -> String {
    let mut out = format!("brightfield {}", env!("CARGO_PKG_VERSION"));
    if !brightfield_shell::rosetta::is_translated_intel_build() {
        match brightfield_shell::run::Runner::this_binary()
            .ok_or_else(|| "cannot locate this executable".to_string())
            .and_then(|runner| brightfield_shell::run::embedded_arc_version(&runner))
        {
            Ok(arc) => {
                out.push('\n');
                out.push_str(&arc);
            }
            Err(e) => {
                eprintln!("warning: could not read embedded arc version: {e}");
            }
        }
    }
    out
}

/// Classify the startup trace's `launch_mode` from the CLI positional argument and resolved boot.
fn classify_launch_mode(
    spec: Option<&str>,
    boot_is_empty: bool,
    boot_open_later: bool,
) -> &'static str {
    let Some(raw) = spec else {
        return if boot_is_empty && !boot_open_later {
            "welcome"
        } else {
            "start"
        };
    };
    let path = std::path::Path::new(raw);
    let is_manifest = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == arc::spec::MANIFEST_FILENAME);
    if path.is_dir() || is_manifest {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        let is_shipped_start = dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|id| brightfield_shell::starts::find(id).is_some());
        if is_shipped_start {
            return "start";
        }
        return "protocol";
    }
    "file"
}

/// The stable application name passed to `eframe::run_native` (which sets `viewport.app_id` and
/// the macOS top-left application menu title via eframe's `AppTitleIconSetter`). The OS window's
/// own title is set per frame via `ViewportCommand::Title` from `MeridianApp::retitle_if_changed`,
/// so opening or restoring a Protocol updates the window title without mutating the macOS
/// application menu title.
const APP_NAME: &str = "Brightfield";

fn main() -> Result<(), String> {
    // First, so each child process below and the window itself have the raised limit.
    brightfield_shell::open_files::raise_limit();
    // Before anything reads the arguments: a child started by the ledger
    // strip's Run control is `arc`, not a window, and `run` is its argument
    // rather than a file to open. `brightfield_shell::run` says why the runner
    // is this binary.
    // Likewise for dovetail, the own-files discoverer, under its own variable.
    if std::env::var_os(brightfield_shell::discovery::DOVETAIL_ENV).is_some()
        || brightfield_shell::run::started_as_runner()
        || std::env::var_os(brightfield_shell::secrets_probe::PROBE_ENV).is_some()
    {
        brightfield_shell::rosetta::refuse_if_translated(false);
    }
    brightfield_shell::discovery::serve_as_dovetail_if_asked();
    brightfield_shell::run::serve_as_runner_if_asked();
    brightfield_shell::secrets_probe::serve_if_asked();
    let mut startup_trace = brightfield_shell::startup_trace::StartupTrace::from_env();
    // Answered before any window work: print to stdout, exit 0, open nothing.
    // Nothing below this match — the layout read, the spec boot, the viewport,
    // `run_native` — is reached for a `--version` or `--help` invocation.
    let args = match parse_args()? {
        Invocation::Version => {
            println!("{}", version_output());
            return Ok(());
        }
        Invocation::Help => {
            println!("{HELP}");
            return Ok(());
        }
        Invocation::CheckTypeSource => {
            brightfield_shell::rosetta::refuse_if_translated(false);
            std::process::exit(check_type_source());
        }
        Invocation::CheckEngine => {
            brightfield_shell::rosetta::refuse_if_translated(false);
            std::process::exit(check_engine());
        }
        Invocation::Export(export) => {
            brightfield_shell::rosetta::refuse_if_translated(false);
            let code = brightfield_shell::export::run_cli(&export);
            brightfield_shell::data_file::remove_generated_specs();
            std::process::exit(code);
        }
        Invocation::ExportUsage(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
        Invocation::Run(args) => args,
    };
    brightfield_shell::rosetta::refuse_if_translated(
        args.shot_after.is_none() && !args.exit_after_first_frame,
    );

    // The layout is read *before* anything else, because two things downstream
    // depend on it: the window's size, which has to be settled before the
    // viewport is built, and what to open when the command line named nothing.
    // `startup::boot_layout` publishes both views' item vocabularies first —
    // see its docs for why the read is invalid without that.
    let path = startup::layout_path();
    let (mut layout, outcome) = startup::boot_layout(path.as_deref());
    if let Some(trace) = startup_trace.as_mut() {
        trace.mark_layout_loaded();
    }
    eprintln!("layout: {}", outcome.reason());

    let appearance = args
        .appearance
        .unwrap_or_else(brightfield_shell::appearance::load);
    let reduced_motion_override = args.reduced_motion_override;
    let initial_system_mode = brightfield_shell::appearance::system_mode();
    let initial_mode = appearance.resolve(initial_system_mode);

    let boot = startup::opening_boot_in_mode(
        args.spec.as_deref(),
        layout.opened.as_deref(),
        args.flow,
        args.force_sample,
        initial_mode,
    )?;
    if let Some(trace) = startup_trace.as_mut() {
        trace.mark_boot_resolved();
        let mode = classify_launch_mode(
            args.spec.as_deref(),
            boot.is_empty(),
            boot.open_later.is_some(),
        );
        trace.set_launch_mode(mode);
        if !boot.is_empty() {
            trace.mark_engine_ready();
        }
    }

    // The size and summary line are answered for whatever the canvas will hold,
    // which the boot derives from the documents it loaded rather than from a
    // recorded choice — see `window::graph_takes_the_canvas`. It used to be
    // resolved here against the saved layout's active view, with a default in
    // the resolution, and the default titled a restored crosswalk "Brightfield"
    // and logged "composed 0x0 dashboard" over a 34-node graph.
    eprintln!("{}", boot.describe());

    // A window size the user chose is authoritative. Otherwise the boot's own
    // budget stands — unless it has no document to derive one from, in which
    // case `WindowGeometry`'s default is already in `layout.window`.
    //
    // A budget derived from content knows what the graph wants and nothing
    // about the screen, so it is also the only case the display cap applies to:
    // a window the *user* sized is theirs to have made too big, and a default
    // is small by construction. `fit` carries that size to the first frame,
    // which is the earliest point a real monitor can be read — see
    // `window::fit_window_to_display` for why it cannot be read before then.
    let mut fit = None;
    if cap_applies(startup::kept_window_geometry(outcome), boot.is_empty()) {
        let [w, h] = brightfield_workbench::at_least_min_window_size(boot.window_size().into());
        layout.window.size = [w, h];
        fit = Some((w, h));
    }
    // A size saved below the window's minimum, by a build that had none, is raised to it.
    layout.window.size = brightfield_workbench::at_least_min_window_size(layout.window.size);
    // An empty icon tells eframe to leave the application icon alone. Without
    // it eframe sets its own egui logo as the app icon once the window opens,
    // which on a Mac replaces Brightfield.icns from the app bundle in the Dock.
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(layout.window.size)
        .with_min_inner_size(brightfield_workbench::MIN_WINDOW_SIZE)
        .with_icon(std::sync::Arc::new(egui::IconData::default()));
    if let Some([x, y]) = layout.window.position {
        viewport = viewport.with_position([x, y]);
    }
    // On macOS the window draws under a hidden title bar, and the title band takes its place:
    // the close, minimise and zoom buttons float over the band's left corner, which the band
    // leaves clear, and the band moves and zooms the window as the title bar did. The OS window's
    // own title is pushed on frame 1 (and on document changes) by
    // `MeridianApp::retitle_if_changed`, because the Window menu and Mission Control read it,
    // while `eframe::run_native` keeps `APP_NAME` ("Brightfield") so eframe's macOS app-menu title
    // setter does not overwrite the bold application menu with a Protocol name.
    if cfg!(target_os = "macos") {
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    }

    // The live window rides eframe's wgpu device — the Vello canvases are built
    // with `VelloRenderer::from_shared` on it — so the ceiling this window draws
    // at is set HERE, not by anything brightfield's own device code does. Left
    // at `Default`, `egui-wgpu` requests `Limits::default()`: the WebGL-friendly
    // floor, whose 128 MiB storage-buffer binding is what an encoded
    // row-per-mark scene runs out of first. Fixing only the in-repo devices
    // would have left a headless capture reporting one ceiling and the window —
    // the one surface an optical sign-off actually judges — dying at another.
    //
    // The adapter's limits are passed through UNMODIFIED, and no floor is
    // raised over them. `required_limits` is a demand, not a wish: wgpu refuses
    // device creation outright when a required limit exceeds what the adapter
    // reports. An earlier version asked for
    // `max_texture_dimension_2d.max(8192)` to "keep egui's 8192 floor" — on any
    // adapter reporting less than 8192 that would have turned a smaller texture
    // ceiling into no window at all, which is the opposite of what the comment
    // beside it claimed. Whatever the adapter has is the most that can be asked
    // for; a surface that needs more than that needs a different adapter.
    //
    // This REPLACES egui-wgpu's own descriptor rather than amending it, so what
    // is given up is worth naming. Its version (setup.rs, 0.35) sets a label,
    // picks downlevel-webgl2 limits on a GL backend and desktop defaults
    // elsewhere, then forces `max_texture_dimension_2d: 8192` — and leaves
    // `required_features` and `memory_hints` at `Default`, exactly as this does.
    // So the only substantive difference is that 8192 floor, and dropping it is
    // strictly safer: `required_limits` is a demand, so egui's version fails
    // device creation outright on an adapter reporting less, where asking the
    // adapter degrades instead. The GL branch is subsumed too, since the
    // adapter's own limits are never below what that backend accepts.
    let mut wgpu_setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    wgpu_setup.device_descriptor =
        std::sync::Arc::new(
            |adapter: &eframe::wgpu::Adapter| eframe::wgpu::DeviceDescriptor {
                label: Some("brightfield-window"),
                required_limits: brightfield_render::vello_renderer::device_limits(adapter),
                ..Default::default()
            },
        );
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport,
        wgpu_options: egui_wgpu::WgpuConfiguration {
            wgpu_setup: wgpu_setup.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let spec = args.spec.clone();
    let shot_out = args.shot_out.clone();
    let shot_after = args.shot_after;
    let exit_after_first_frame = args.exit_after_first_frame;
    let startup_exit_error: Arc<std::sync::Mutex<Option<String>>> =
        Arc::new(std::sync::Mutex::new(None));
    let startup_exit_error_for_app = startup_exit_error.clone();
    let startup_exit_deadline = exit_after_first_frame
        .then(|| std::time::Instant::now() + brightfield_shell::startup_trace::DEFAULT_TIMEOUT);
    let shot_saved = Arc::new(AtomicBool::new(false));
    let saved = shot_saved.clone();
    // The Mac's open events go onto the window's queue, listened for before the event loop starts
    // so the file a launch by double-click delivers lands there; the window takes it on its first
    // frame. The wake does nothing because the queue wakes the window itself once it has drawn,
    // and until then the first frame is still to come.
    //
    // Where they are listened for, the queue waits for the app to finish launching, by which
    // AppKit has delivered the launch's files, before the window decides whether to reopen the
    // Protocol the last launch ended on: see `MeridianApp::restoring_at_launch`.
    // Skip AppKit's saved-state restoration before `NSApplication` starts:
    // Brightfield restores its own layout from `workspace-layout.json`, and
    // leaving AppKit's crash-history prompt enabled can block a launch after a
    // crash on `NSPersistentUIRestorer`'s modal alert.
    brightfield_shell::mac_prefs::ignore_saved_application_state();
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut open_queue = brightfield_shell::open_queue::OpenQueue::default();
    #[cfg(target_os = "macos")]
    if let Some(main_thread) = objc2::MainThreadMarker::new() {
        open_queue = brightfield_shell::open_queue::OpenQueue::awaiting_launch();
        brightfield_shell::mac_open::install(main_thread, open_queue.clone(), || {});
    }
    let menu_quit = Some((open_queue.clone(), 0));
    // The trust store lives in the config folder beside the Preferences, from here on.
    brightfield_shell::trust::use_config_dir();
    // So does the palette's history, which ranks its rows by what was run lately.
    brightfield_shell::palette_history::use_config_dir();
    // The folders the analyst granted, resolved and opened before anything reads a Protocol, so
    // the one the last launch ended on reopens without asking.
    brightfield_shell::grants::load_at_launch();
    // Brightfield names itself on its own HTTP fetches and DuckDB engine reads, regardless of
    // whether usage telemetry is enabled.
    brightfield_shell::user_agent::install_for_engine();
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            if let Some(trace) = startup_trace.as_mut() {
                trace.mark_window_created();
            }
            let chart_host = host_from_frame(cc)?;
            let protocol_host = host_from_frame(cc)?;
            if let Some(trace) = startup_trace.as_mut() {
                trace.mark_wgpu_ready();
            }
            // What an archive's unpack left half-written when the app last quit under it, before
            // this launch starts one.
            brightfield_shell::protocol_archive::sweep_staging(
                &brightfield_shell::protocols_dir::root(),
            );
            // Sample folders left behind if an earlier Brightfield process crashed while a
            // database browsing session was open.
            brightfield_shell::database_session::sweep_orphaned_samples();
            brightfield_shell::apply_mode_without_unaligned_marker(&cc.egui_ctx, initial_mode);
            let (credentials_vault, credentials_load_error) = if shot_after.is_none() {
                brightfield_shell::window::load_production_credentials_vault()
            } else {
                (
                    brightfield_shell::secrets::CredentialsVault::in_memory(std::sync::Arc::new(
                        brightfield_shell::secrets::MemorySecretStore::new(),
                    )),
                    None,
                )
            };
            let (saved_databases, saved_databases_load_error) = if shot_after.is_none() {
                brightfield_shell::databases::load_production_saved_databases()
            } else {
                (
                    brightfield_shell::databases::SavedDatabases::in_memory(),
                    None,
                )
            };
            Ok(Box::new(BrightfieldApp {
                // `allowing_dialogs` here and nowhere else: this is the one
                // construction with an operating-system window behind it and a
                // person in front of it, so it is the one that may raise a file
                // dialog. The capture tiers build the same app without it.
                app: MeridianApp::with_layout(
                    boot,
                    layout,
                    chart_host,
                    protocol_host,
                    initial_mode,
                )
                .with_credentials_vault(credentials_vault)
                .with_credentials_load_error(credentials_load_error)
                .with_saved_databases(saved_databases)
                .with_saved_databases_load_error(saved_databases_load_error)
                .with_appearance(appearance)
                .with_reduce_motion_override(reduced_motion_override)
                .with_ambient_field(brightfield_shell::preferences::load_ambient_field())
                .with_initial_system_mode(initial_system_mode)
                .with_system_mode_reader(brightfield_shell::appearance::system_mode)
                .persisting_appearance()
                .on_menu_host(brightfield_shell::menu_bar::MenuHost::of_this_build())
                .allowing_dialogs()
                // A saved Protocol's open reads its data and runs its chart's marks, which
                // the window does not wait for: it draws while a worker does both.
                .opening_protocols_on_a_worker()
                // A column changed on the shelf loads its page off the window's thread too.
                .loading_shelf_pages_on_a_worker()
                .opening_from(open_queue)
                .recording_older_protocols_once()
                // Asked once, and only where macOS can be asked: a build run from the repo
                // leaves the question for the app's first launch.
                .offering_default_app(brightfield_shell::default_app::available().is_ok())
                .with_telemetry(if shot_after.is_none() {
                    brightfield_shell::telemetry::Telemetry::for_app_launch()
                } else {
                    brightfield_shell::telemetry::Telemetry::inactive()
                })
                .with_reference_index_auto_refresh(shot_after.is_none() && !exit_after_first_frame)
                .restoring_at_launch(spec.as_deref())
                .running_with(brightfield_shell::run::Runner::this_binary())
                .keeping_history(Some(brightfield_protocol::HistoryStore::Arcform)),
                shot: ShotLatch::new(shot_out, shot_after, saved),
                layout_path: path,
                fit,
                menu_quit,
                startup_trace,
                exit_after_first_frame,
                startup_exit_deadline,
                startup_exit_error: startup_exit_error_for_app,
                startup_closing: false,
            }) as Box<dyn eframe::App>)
        }),
    )
    .map_err(|e| format!("eframe run failed: {e}"))?;

    if let Some(err) = startup_exit_error
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
    {
        return Err(err);
    }

    // The countdown run's contract: exit 0 *means* the PNG landed. The window
    // closing is not that — a failed save also closes (see `ShotLatch`), and
    // an exit code that can't tell the two apart is no use to the script that
    // asked.
    if args.shot_after.is_some() && !shot_saved.load(Ordering::SeqCst) {
        return Err(format!(
            "--shot-after capture never landed at {}",
            args.shot_out.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Result<Invocation, String> {
        parse_args_from(list.iter().map(|s| (*s).to_string()))
    }

    /// The frame that reports no monitor must not be the last one that asks.
    ///
    /// This is the arm a review disarmed with the whole suite green: a window
    /// is not mapped on its first frames, so retiring here retires the cap
    /// before it has ever seen a screen, and the window stays at the size the
    /// graph asked for — which is the exact defect the cap exists to prevent,
    /// restored invisibly.
    #[test]
    fn an_unmapped_frame_keeps_the_cap_waiting() {
        assert!(
            !retires_the_fit(&DisplayFit::MonitorUnknown),
            "a frame with no monitor retired the display cap — it would never \
             fire, and a window larger than the screen would open with every \
             test still green"
        );
    }

    /// Both decided outcomes are final: there is no second monitor to wait for,
    /// and re-asking every frame would re-send an `InnerSize` the user may have
    /// since dragged away from.
    #[test]
    fn a_decided_frame_retires_the_cap() {
        assert!(
            retires_the_fit(&DisplayFit::Fits),
            "a fitting window asked again"
        );
        assert!(
            retires_the_fit(&DisplayFit::Shrunk(egui::Vec2::new(800.0, 600.0))),
            "a shrunk window asked again, so it would fight a later resize"
        );
    }

    /// The other half of the mechanism. A `main` that never arms the slot is
    /// indistinguishable from one with no cap at all, and the two together are
    /// what the review removed to restore the original defect.
    #[test]
    fn only_a_content_derived_window_is_capped() {
        assert!(
            cap_applies(false, false),
            "a content-sized window was not armed, so the cap never runs"
        );
        assert!(
            !cap_applies(true, false),
            "a geometry the user dragged out was capped — theirs to have made too big"
        );
        assert!(
            !cap_applies(false, true),
            "a bootless launch was capped, and its default is small by construction"
        );
    }

    /// The `Run` arguments, or a panic — for the cases that are meant to open a
    /// window rather than short-circuit on `--version`/`--help`.
    fn run_args(list: &[&str]) -> Args {
        match parse(list) {
            Ok(Invocation::Run(a)) => a,
            Ok(Invocation::Version) => panic!("expected Run, got Version"),
            Ok(Invocation::Help) => panic!("expected Run, got Help"),
            Ok(Invocation::CheckTypeSource) => panic!("expected Run, got CheckTypeSource"),
            Ok(Invocation::CheckEngine) => panic!("expected Run, got CheckEngine"),
            Ok(Invocation::Export(_) | Invocation::ExportUsage(_)) => {
                panic!("expected Run, got an export")
            }
            Err(e) => panic!("expected Run, got Err: {e}"),
        }
    }

    #[test]
    fn bare_invocation_stays_interactive() {
        let a = run_args(&[]);
        assert!(a.spec.is_none());
        assert!(a.shot_after.is_none());
    }

    #[test]
    fn shot_after_parses_a_frame_count() {
        let a = run_args(&["examples/bars.yaml", "--shot-after", "30"]);
        assert_eq!(a.spec.as_deref(), Some("examples/bars.yaml"));
        assert_eq!(a.shot_after, Some(30));
    }

    /// A data file and a countdown are one invocation — the whole point of
    /// routing a path to the generator rather than to a dialog.
    ///
    /// Asserted through `names_a_data_file` rather than against the string, so
    /// this fails if the classifier ever stops recognising the extension this
    /// line names: what has to hold is that the same argument the countdown is
    /// carried alongside is one the boot will open as data, and a `.csv`
    /// nothing routes is exactly the state this replaced.
    #[test]
    fn a_data_file_and_a_countdown_are_one_invocation() {
        let a = run_args(&[
            "harbour-readings.csv",
            "--shot-after",
            "45",
            "--shot-out",
            "out.png",
        ]);
        let named = a.spec.as_deref().expect("the path is the positional");
        assert!(
            brightfield_shell::window::names_a_data_file(named),
            "{named} has to reach the data-file loader, not the spec parser"
        );
        assert_eq!(
            a.shot_after,
            Some(45),
            "the countdown has to survive alongside it — an unattended capture \
             of a generated dashboard is the whole reason this route exists"
        );
        assert_eq!(a.shot_out, PathBuf::from("out.png"));
    }

    /// `--help` names every extension this build opens, read off the list that
    /// decides it rather than off a memory of what was written here.
    ///
    /// The help text is unchecked prose — `cargo doc` never reads this file,
    /// and no gate compares usage to behaviour — so the one claim in it that
    /// can be pinned is pinned. Widening `OPENABLE_EXTENSIONS` without saying
    /// so here reddens.
    #[test]
    fn the_help_names_every_extension_this_build_opens() {
        for ext in brightfield_shell::data_file::OPENABLE_EXTENSIONS {
            assert!(
                HELP.contains(&format!(".{ext}")),
                "--help has to name .{ext} as openable: {HELP}"
            );
        }
    }

    #[test]
    fn shot_after_rejects_a_missing_or_bad_count() {
        assert!(parse(&["--shot-after"]).is_err());
        assert!(parse(&["--shot-after", "soon"]).is_err());
    }

    #[test]
    fn unknown_flags_are_still_ignored() {
        let a = run_args(&["--wobble", "--theme", "dark"]);
        assert_eq!(a.appearance, Some(Appearance::Dark));
    }

    #[test]
    fn theme_flag_defaults_to_none_and_accepts_system_light_dark() {
        assert_eq!(run_args(&[]).appearance, None);
        assert_eq!(
            run_args(&["--theme", "system"]).appearance,
            Some(Appearance::System)
        );
        assert_eq!(
            run_args(&["--theme", "light"]).appearance,
            Some(Appearance::Light)
        );
        assert_eq!(
            run_args(&["--theme", "dark"]).appearance,
            Some(Appearance::Dark)
        );
    }

    #[test]
    fn version_flag_short_circuits() {
        assert!(matches!(parse(&["--version"]), Ok(Invocation::Version)));
        assert!(matches!(parse(&["-V"]), Ok(Invocation::Version)));
        // Wins over anything else on the line, and opens no window.
        assert!(matches!(
            parse(&["examples/bars.yaml", "--version"]),
            Ok(Invocation::Version)
        ));
    }

    /// `--check-type-source` short-circuits like `--version` and `--help`.
    ///
    /// Nothing else on the line can turn it back into a window: it exists to be
    /// run unattended by `scripts/verify-airgapped.sh`, and a flag that
    /// sometimes opened a window would hang that script on a build machine
    /// rather than fail it.
    #[test]
    fn check_type_source_flag_short_circuits() {
        assert!(matches!(
            parse(&["--check-type-source"]),
            Ok(Invocation::CheckTypeSource)
        ));
        assert!(matches!(
            parse(&["spec.yaml", "--check-type-source", "--shot-after", "45"]),
            Ok(Invocation::CheckTypeSource)
        ));
    }

    #[test]
    fn check_engine_flag_short_circuits() {
        assert!(matches!(
            parse(&["--check-engine"]),
            Ok(Invocation::CheckEngine)
        ));
        assert!(matches!(
            parse(&["spec.yaml", "--check-engine", "--shot-after", "45"]),
            Ok(Invocation::CheckEngine)
        ));
    }

    /// The sealed phase admits what the outer phase put back, and what the
    /// platform writes into it after `execve`, and refuses everything else.
    ///
    /// An allowlist, asserted as one: the named intruders below are the
    /// redirections that were actually found or looked for — a model path, a
    /// label override, three HuggingFace cache homes, a DuckDB extension
    /// directory, and the two dynamic-loader families — but the case that
    /// matters is `SOMETHING_INVENTED_TOMORROW`, which nobody enumerated and
    /// which is refused anyway.
    #[test]
    fn the_sealed_environment_admits_the_allowlist_and_what_the_platform_adds() {
        let permitted = ["PATH", "HOME", "TMPDIR", "LC_ALL", "LANG", SEALED_MARKER];
        assert!(
            unsealed_among(permitted.iter().map(|s| (*s).to_string())).is_empty(),
            "the sealed phase rejected the environment the outer phase builds for it"
        );
        assert!(
            unsealed_among(SEALED_ENV_SELF_SET.iter().map(|s| (*s).to_string())).is_empty(),
            "a variable the child writes into itself was treated as a stowaway"
        );

        for intruder in [
            "FINETYPE_MODEL_DIR",
            "FINETYPE_INJECT_LABEL",
            "RHH_DISABLE_HINTS",
            "HF_HOME",
            "HF_HUB_CACHE",
            "HUGGINGFACE_HUB_CACHE",
            "XDG_CACHE_HOME",
            "DUCKDB_EXTENSION_DIRECTORY",
            "DYLD_INSERT_LIBRARIES",
            "DYLD_LIBRARY_PATH",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "SOMETHING_INVENTED_TOMORROW",
        ] {
            let mut env: Vec<String> = permitted.iter().map(|s| (*s).to_string()).collect();
            env.push(intruder.to_string());
            assert_eq!(
                unsealed_among(env),
                vec![intruder.to_string()],
                "{intruder} was admitted to the sealed environment"
            );
        }
    }

    #[test]
    fn help_flag_short_circuits() {
        assert!(matches!(parse(&["--help"]), Ok(Invocation::Help)));
        assert!(matches!(parse(&["-h"]), Ok(Invocation::Help)));
        assert!(matches!(
            parse(&["--theme", "dark", "--help"]),
            Ok(Invocation::Help)
        ));
    }

    /// The countdown fires the request exactly once, holds repaint high while
    /// it runs, and goes quiet after — checked against a real `egui::Context`
    /// so the frame arithmetic is exercised, not restated.
    #[test]
    fn countdown_fires_once_then_goes_quiet() {
        let ctx = egui::Context::default();
        let saved = Arc::new(AtomicBool::new(false));
        let mut latch = ShotLatch::new(PathBuf::from("unused.png"), Some(2), saved.clone());

        // Ticks run inside a frame so `ctx.input` sees a real (empty) state.
        for _ in 0..2 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ctx| latch.tick(ctx));
            assert!(!latch.pending, "countdown still running");
        }
        let _ = ctx.run_ui(egui::RawInput::default(), |ctx| latch.tick(ctx));
        assert!(latch.pending, "expiry requests the capture");
        assert!(latch.countdown.is_none(), "the countdown does not re-arm");
        assert!(!saved.load(Ordering::SeqCst), "nothing saved yet");

        // With no Screenshot event ever delivered, further ticks keep the
        // request pending rather than inventing a second one.
        let _ = ctx.run_ui(egui::RawInput::default(), |ctx| latch.tick(ctx));
        assert!(latch.pending);
    }

    /// **The countdown's close asks no question**, over a window that carries
    /// the unsaved mark.
    ///
    /// Driven through the host's own frame, because the exemption is a
    /// hand-off between two of its parts: the latch sends `Close` and the
    /// window has to know by the frame that reads it back as a request. The
    /// frames are the three a countdown run has — the request, the capture
    /// arriving, the close returning — and the window is the housing file with
    /// one chart edit thrown, the state the operating system's close button
    /// would be stopped in (`tests/chart_save_close_asks.rs`).
    #[test]
    fn the_countdown_closes_a_marked_window_with_no_question() {
        let dir = std::env::temp_dir().join(format!("bf-shot-close-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let data = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv");
        let boot = brightfield_shell::window::Boot::data_file(data.to_str().expect("utf-8"))
            .expect("the housing file opens");
        let mut app = BrightfieldApp {
            app: MeridianApp::headless(boot, brightfield_shell::design::Mode::Light),
            shot: ShotLatch::new(
                dir.join("shot.png"),
                Some(0),
                Arc::new(AtomicBool::new(false)),
            ),
            layout_path: None,
            fit: None,
            menu_quit: None,
            startup_trace: None,
            exit_after_first_frame: false,
            startup_exit_deadline: None,
            startup_exit_error: Arc::new(std::sync::Mutex::new(None)),
            startup_closing: false,
        };
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
        let frame = |app: &mut BrightfieldApp, events: Vec<egui::Event>, close: bool| {
            let mut raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            if close {
                raw.viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .events
                    .push(egui::ViewportEvent::Close);
            }
            let out = ctx.run_ui(raw, |ui| app.frame(ui));
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone()
        };
        // The document is composed at open, so its first plot is there for the
        // edit, and the countdown is armed at zero: it fires on the first tick.
        assert!(app.app.chart_doc_mut().set_plot_scale(
            0,
            brightfield_spec::layout::PlotAxis::Y,
            brightfield_spec::layout::ScaleType::Log
        ));
        assert!(app.app.carries_unsaved_mark(), "the window is not marked");

        // Frame one: the countdown requests the capture.
        frame(&mut app, Vec::new(), false);
        assert!(
            app.shot.pending,
            "the countdown did not request the capture"
        );
        // Frame two: the capture arrives, is written, and the latch closes.
        let image = std::sync::Arc::new(egui::ColorImage::filled([4, 4], egui::Color32::WHITE));
        let sent = frame(
            &mut app,
            vec![egui::Event::Screenshot {
                viewport_id: egui::ViewportId::ROOT,
                user_data: egui::UserData::default(),
                image,
            }],
            false,
        );
        assert!(
            sent.contains(&egui::ViewportCommand::Close),
            "the countdown did not close the window: {sent:?}"
        );
        // Frame three: eframe hands the close back as a request.
        let sent = frame(&mut app, Vec::new(), true);
        assert!(
            !sent.contains(&egui::ViewportCommand::CancelClose),
            "the countdown's own close was stopped by the question"
        );
        assert_eq!(app.app.open_overlay(), None, "the countdown's close asked");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An interactive latch (no `--shot-after`) never counts, never requests.
    #[test]
    fn interactive_latch_is_inert_without_f12() {
        let ctx = egui::Context::default();
        let saved = Arc::new(AtomicBool::new(false));
        let mut latch = ShotLatch::new(PathBuf::from("unused.png"), None, saved);
        for _ in 0..5 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ctx| latch.tick(ctx));
        }
        assert!(!latch.pending);
        assert!(latch.countdown.is_none());
    }

    #[test]
    fn exit_after_first_frame_flag_parses_and_defaults_false() {
        assert!(!run_args(&[]).exit_after_first_frame);
        let a = run_args(&["--exit-after-first-frame"]);
        assert!(a.exit_after_first_frame);
        assert!(a.spec.is_none());
        let with_file = run_args(&["sample.csv", "--exit-after-first-frame"]);
        assert!(with_file.exit_after_first_frame);
        assert_eq!(with_file.spec.as_deref(), Some("sample.csv"));
    }

    #[test]
    fn reduced_motion_flag_parses_and_defaults_none() {
        assert_eq!(run_args(&[]).reduced_motion_override, None);
        let flag_only = run_args(&["--reduced-motion"]);
        assert_eq!(flag_only.reduced_motion_override, Some(true));
        assert!(flag_only.spec.is_none());
        let with_file = run_args(&["sample.csv", "--reduced-motion"]);
        assert_eq!(with_file.reduced_motion_override, Some(true));
        assert_eq!(with_file.spec.as_deref(), Some("sample.csv"));
    }

    #[test]
    fn launch_mode_classifies_welcome_file_start_and_protocol() {
        assert_eq!(classify_launch_mode(None, true, false), "welcome");
        assert_eq!(classify_launch_mode(None, false, false), "start");
        assert_eq!(
            classify_launch_mode(Some("sample.csv"), false, false),
            "file"
        );
        assert_eq!(
            classify_launch_mode(
                Some("/tmp/usgs-earthquakes-2025/arcform.yaml"),
                false,
                false
            ),
            "start"
        );
        assert_eq!(
            classify_launch_mode(Some("/tmp/custom-protocol/arcform.yaml"), false, false),
            "protocol"
        );
    }

    #[test]
    fn eframe_app_name_is_brightfield_not_document_title() {
        assert_eq!(APP_NAME, "Brightfield");
        #[cfg(target_os = "macos")]
        assert_eq!(APP_NAME, brightfield_shell::mac_open::APP_MENU_TITLE);
    }
}

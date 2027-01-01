//! The first screen runs the Protocol a data file opened as, and every surface
//! that reports a run reads the run it just took.
//!
//! # What was wrong
//!
//! A data file opens as a Protocol of one SQL step, and the ledger's Log and
//! Quality panes said their content appears *once the Protocol runs* — with
//! nothing on the screen that ran it. A reader was left asking what step they
//! had not taken.
//!
//! # What these tests drive
//!
//! **A real run.** The window is given the `brightfield-shell` binary cargo
//! built for this suite as its runner, so taking the control starts that binary
//! as `arc` over the spec it wrote, and what the assertions read back is the
//! record `arc` wrote — not a fixture shaped like one. The data is the California
//! Housing Parquet the front door's start ships, written into a directory each
//! test owns: the start's click lands on the same `Boot::data_file` route with
//! the same bytes, and a directory of the test's own keeps a developer's real
//! datasets directory out of it.
//!
//! **The engine is inherited.** The runner binary cargo builds has no DuckDB
//! CLI staged beside it, so the child runs whichever one the test process's
//! `ARC_DUCKDB_BIN` names, else `duckdb` on the search path. `test.yml`
//! installs the pinned v2.0.1 CLI and names it in that variable, with none on
//! the runner's search path; with neither, every test here that takes Run
//! fails with arc's own "not found" message.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::support::harness::{runner, ConsoleTab};
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::run::{self, Runner};
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{
    Boot, Filled, MeridianApp, ACTIVITY_CONTROL_NAME, NOT_RUN_YET, RUN_LABEL, RUN_PROTOCOL,
    RUN_STATUS_ID, RUN_STATUS_RUNNING,
};
use brightfield_workbench::arrangement::{LEDGER_RAIL, TITLE_BAND};

/// How long a run may take before the test calls it hung. A run here is a
/// debug build of this binary starting, DuckDB reading a 20,640-row Parquet
/// and a contract written; the ceiling is for a loaded CI runner, not a
/// prediction of the time.
const PATIENCE: Duration = Duration::from_secs(180);

/// The step the housing file's Protocol runs, as the spine names it.
const STEP: &str = "load";

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-run-control-{name}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// The housing start's own bytes, under the start's own file name.
    fn housing(&self) -> PathBuf {
        let path = self.0.join(starts::HOUSING_FILE);
        std::fs::write(&path, include_bytes!("data/california_housing.parquet"))
            .expect("the housing file writes");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A window under test, with one `egui::Context` for its whole life.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    /// A window over the data file at `path`, given `runner`.
    fn over_file(path: &Path, runner: Option<Runner>) -> Self {
        let boot = Boot::data_file(&path.to_string_lossy()).expect("the housing file opens");
        Self::over(boot, runner)
    }

    fn over(boot: Boot, runner: Option<Runner>) -> Self {
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(runner),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
        };
        win.settle();
        win
    }

    /// Draw one frame with `events`, and hand back every text it drew with the
    /// rect the text landed in.
    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(egui::Rect, String)> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut text = Vec::new();
        for clipped in &out.shapes {
            collect_placed_text(&clipped.shape, &mut text);
        }
        text
    }

    /// Three frames, for the reason `protocol_run_start.rs` gives: a resizable
    /// panel reports the size it settled at on the frame after.
    fn settle(&mut self) -> Vec<(egui::Rect, String)> {
        self.frame(Vec::new());
        self.frame(Vec::new());
        self.frame(Vec::new())
    }

    /// Click at `at`, the way a pointer does: move, press, release, in one
    /// frame.
    fn click(&mut self, at: egui::Pos2) -> Vec<(egui::Rect, String)> {
        self.frame(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ])
    }

    /// Take the title band's Run control where the last frame drew it.
    fn take_run_control(&mut self) {
        let at = self
            .app
            .run_control_rect()
            .expect("the title band drew no Run control to take")
            .center();
        // Hover first: a button a pointer arrives on and clicks within the
        // same frame is still a click, but the frame before settles hover.
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.click(at);
    }

    /// Draw frames until the run this window started has landed, and say how
    /// many frames were drawn while it was outstanding, with the longest of
    /// them, every text those frames drew inside the activity area, and what
    /// Run's availability read on them.
    fn drive_until_landed(&mut self) -> Driven {
        let deadline = Instant::now() + PATIENCE;
        let mut driven = Driven::default();
        while self.app.run_in_progress() {
            assert!(
                Instant::now() < deadline,
                "the run did not land inside {PATIENCE:?} — this test is hung, not slow"
            );
            let started = Instant::now();
            let text = self.frame(Vec::new());
            let took = started.elapsed();
            if self.app.run_in_progress() {
                driven.frames += 1;
                driven.longest = driven.longest.max(took);
                if let Some(area) = self.app.activity_area_rect() {
                    driven.activity_words.extend(
                        text.iter()
                            .filter(|(rect, _)| area.expand(1.0).contains_rect(*rect))
                            .map(|(_, t)| t.clone()),
                    );
                }
                driven
                    .run_reasons
                    .extend(match self.app.availability_of(RUN_PROTOCOL) {
                        Some(brightfield_keys::Availability::Missing(reason)) => Some(reason),
                        _ => None,
                    });
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle();
        driven
    }

    /// The texts the next frame draws inside the activity area.
    fn activity_words(&mut self) -> Vec<String> {
        self.frame(Vec::new());
        let area = self
            .app
            .activity_area_rect()
            .expect("the title band drew the activity area");
        self.text_in(area)
    }

    /// The texts the last settled frame drew inside `rect`.
    fn text_in(&mut self, rect: egui::Rect) -> Vec<String> {
        self.frame(Vec::new())
            .into_iter()
            .filter(|(r, _)| rect.expand(1.0).contains_rect(*r))
            .map(|(_, t)| t)
            .collect()
    }

    /// What the status band's run status reads on the next frame.
    fn run_status(&mut self) -> Vec<String> {
        self.frame(Vec::new());
        let at = self.run_status_rect();
        self.text_in(at)
    }

    /// Where the last frame drew the status band's run status.
    fn run_status_rect(&self) -> egui::Rect {
        self.app
            .rail()
            .rects
            .iter()
            .find(|(id, _)| *id == RUN_STATUS_ID)
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| {
                panic!(
                    "the status band drew no run status: {:?}",
                    self.app.rail().drawn
                )
            })
    }

    /// What the console's strip reads at its trailing end on the next frame,
    /// with the console opened first where it is put away: the strip is drawn
    /// only while the console is open.
    fn strip_summary(&mut self) -> Vec<String> {
        crate::support::harness::open_console(
            self,
            |w| &w.app,
            |w, e| {
                w.frame(e);
            },
        );
        self.frame(Vec::new());
        let summary = self
            .app
            .rail_summary_rect(LEDGER_RAIL)
            .expect("the ledger's strip drew a summary");
        self.text_in(summary)
    }

    /// The state mark the spine's step row for [`STEP`] drew.
    fn step_row_mark(&mut self) -> Option<meridian_egui::StepMark> {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.app.open_queue().ask_verb("cycle-spine-width");
            self.settle();
        }
        self.frame(Vec::new());
        self.app
            .spine_rows()
            .iter()
            .find(|row| row.matches_step(STEP))
            .map(|row| row.mark)
            .unwrap_or_else(|| panic!("the spine drew no step row for {STEP}"))
    }

    /// Open the console on `tab`, and hand back what the rail drew.
    fn open_ledger_pane(&mut self, tab: ConsoleTab) -> Vec<String> {
        crate::support::harness::open_console_tab(
            self,
            tab,
            |w| &w.app,
            |w, e| {
                w.frame(e);
            },
        );
        self.settle();
        let rail = self
            .app
            .region_rect(LEDGER_RAIL)
            .expect("the ledger rail drew");
        // By where each text starts, not by its whole box: the run's log is one
        // galley of many lines inside a scroll area, taller than the rail, so
        // its box is never inside the rail's even though it is drawn there.
        self.frame(Vec::new())
            .into_iter()
            .filter(|(r, _)| rail.contains(r.min))
            .map(|(_, t)| t)
            .collect()
    }
}

/// What [`Window::drive_until_landed`] saw.
#[derive(Default)]
struct Driven {
    frames: usize,
    longest: Duration,
    activity_words: Vec<String>,
    run_reasons: Vec<String>,
}

fn button_at(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Every text in `shape`, with where it was drawn — `protocol_run_start.rs`'s
/// walk, for its reason: the claim is about what a particular control or strip
/// drew, not about the words appearing somewhere on the window.
fn collect_placed_text(shape: &egui::epaint::Shape, into: &mut Vec<(egui::Rect, String)>) {
    match shape {
        egui::epaint::Shape::Text(t) => {
            into.push((
                t.galley.rect.translate(t.pos.to_vec2()),
                t.galley.text().to_string(),
            ));
        }
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_placed_text(s, into);
            }
        }
        _ => {}
    }
}

/// The run records under `dir`, newest first.
fn records(dir: &Path) -> Vec<PathBuf> {
    run::record_paths_newest_first(dir)
}

// ---------------------------------------------------------------------------
// A control a stranger can read without the palette
// ---------------------------------------------------------------------------

/// **The housing file's first screen carries Run in the title band, and the
/// verb behind it is bound and labelled.**
///
/// The control is read off the frame: the band recorded a rect for it, and the
/// words drawn inside that rect include [`RUN_LABEL`]. The verb is read off the
/// registry: built, bound, with a help line for the palette. And the binding is
/// driven — the keystroke the registry declares starts a run — because a bound
/// verb the window does not consume is a binding only on paper.
#[test]
fn the_housing_file_offers_run_in_the_title_band() {
    let verb = brightfield_keys::registry()
        .into_iter()
        .find(|v| v.longname == RUN_PROTOCOL)
        .expect("run-protocol is in the registry");
    assert!(!verb.is_reserved(), "run-protocol is still reserved");
    assert_eq!(
        verb.primary_key(),
        Some("cmd-enter"),
        "run-protocol carries no binding"
    );
    assert!(
        !verb.help.is_empty(),
        "run-protocol has no palette label to read"
    );

    let dir = TempDir::new("offers");
    let path = dir.housing();
    let mut win = Window::over_file(&path, Some(runner()));
    let control = win
        .app
        .run_control_rect()
        .expect("the title band drew no Run control on the housing file");
    let band = win.app.region_rect(TITLE_BAND).expect("the title band");
    assert!(
        band.contains_rect(control),
        "Run at {control:?} lies outside the title band {band:?}"
    );
    let words = win.text_in(control);
    assert!(
        words.iter().any(|w| w == RUN_LABEL),
        "the title band's control at {control:?} reads {words:?}"
    );
    assert_eq!(
        win.app.rail_action_rect(LEDGER_RAIL),
        None,
        "the ledger strip still carries a Run control"
    );

    // The binding, driven: cmd-enter starts a run.
    let modifiers = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    win.frame(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]);
    assert!(
        win.app.run_in_progress(),
        "the registry's cmd-enter did not start a run"
    );
    win.drive_until_landed();
}

/// **A Protocol with no spec behind it offers no Run it can take** — a shipped
/// start whose Protocol came off a bundled record rather than a file.
///
/// Run is drawn there, greyed with the sentence its needs declare, so the
/// control is in the same place whatever the window holds; taking it, by the
/// control or by the window's own entry point, starts nothing.
#[test]
fn a_protocol_with_no_spec_behind_it_offers_no_run_to_take() {
    let boot = Boot::start(starts::CROSSWALK_RUN, Flow::Vertical).expect("the run start loads");
    let mut win = Window::over(boot, Some(runner()));
    assert!(
        matches!(
            win.app.availability_of(RUN_PROTOCOL),
            Some(brightfield_keys::Availability::Missing(_))
        ),
        "Run can act over a shipped start"
    );
    win.take_run_control();
    assert!(!win.app.run_in_progress(), "a greyed Run started a run");
    assert!(
        !win.app.run_protocol(&win.ctx.clone()),
        "run_protocol started a run over a Protocol with no spec"
    );
}

// ---------------------------------------------------------------------------
// The run writes the record, and the shell reads it in the session
// ---------------------------------------------------------------------------

/// **Taking Run writes the record where `arc run` writes it, and the strip, the
/// step row, Log and Quality read it in the same session.**
///
/// Before the click: no record, the strip reads *not run*, the step row reads
/// *not run*. After the run lands: one contract under
/// `<dir>/build/.arcform/runs/`, the strip reads *last run · success*, the step
/// row reads `ok`, and both run panes head with the record's own run id rather
/// than the not-run empty state.
///
/// Watched redden, one mutation: `poll_run`'s reload opening `source.inputs()`
/// instead of `inputs_with_last_run()` leaves the strip reading
/// `["last run · not run"]` after the run.
#[test]
fn taking_run_writes_the_record_where_arc_writes_it() {
    let dir = TempDir::new("writes");
    let path = dir.housing();
    let mut win = Window::over_file(&path, Some(runner()));

    assert!(records(dir.path()).is_empty(), "a record before any run");
    assert_eq!(
        win.run_status(),
        [NOT_RUN_YET],
        "the status band's run status before any run"
    );
    let before = win.strip_summary();
    assert!(
        before.iter().any(|t| t.contains("not run")),
        "the strip reads {before:?} before any run"
    );
    assert_eq!(
        win.step_row_mark(),
        Some(meridian_egui::StepMark::NotRun),
        "the step row reads a state before any run"
    );

    win.take_run_control();
    win.drive_until_landed();

    let written = records(dir.path());
    assert_eq!(
        written.len(),
        1,
        "the run wrote {written:?} under {}",
        run::runs_dir(dir.path()).display()
    );
    assert_eq!(
        written[0].parent(),
        Some(dir.path().join("build/.arcform/runs").as_path()),
        "the record is not where `arc run` writes one"
    );
    let run_id = written[0]
        .file_stem()
        .and_then(|s| s.to_str())
        .expect("a run id")
        .to_string();

    // The status band says the run ran, inside its first minute, and how long
    // it took: the sum of its steps' recorded times.
    let foot = win.run_status();
    let took = win
        .app
        .last_run()
        .and_then(|last| last.duration_ms)
        .expect("the run's record holds its steps' times");
    assert_eq!(
        foot,
        [format!("Ran just now, {}", run::run_duration_words(took))],
        "the status band's run status after the run"
    );
    let after = win.strip_summary();
    assert!(
        after
            .iter()
            .any(|t| t.contains("last run") && t.contains("success")),
        "after the run the strip reads {after:?}"
    );
    assert!(
        after.iter().all(|t| !t.contains("not run")),
        "after the run the strip still reads not run: {after:?}"
    );
    let mark = win.step_row_mark();
    assert_eq!(
        mark,
        Some(meridian_egui::StepMark::Ok),
        "after the run the step row is marked {mark:?}"
    );

    for (tab, pane) in [
        (ConsoleTab::RunLog, "Run log"),
        (ConsoleTab::Problems, "Problems"),
    ] {
        let drawn = win.open_ledger_pane(tab);
        assert!(
            drawn
                .iter()
                .any(|t| t.contains(&run_id) && t.contains("success")),
            "{pane} drew {drawn:?}, which does not head with run {run_id}"
        );
        assert!(
            !drawn.iter().any(|t| t == "Not run"),
            "{pane} still draws the not-run empty state after the run: {drawn:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The window draws while the run executes
// ---------------------------------------------------------------------------

/// **Frames go by while the run is under way, the control says so on them, and
/// no one of them is held for the run.**
///
/// The frame count is the remote start's own budget: more than one frame drawn
/// with the work outstanding, which a run taken inside the click cannot
/// produce — it returns with the run already landed. The control's words are
/// read off those frames. And the longest frame is held under the run's own
/// wall time, which is the frame a synchronous run would have had to draw.
///
/// While the run is under way the activity area counts its steps and Run says
/// why it cannot be taken again.
#[test]
fn the_window_keeps_drawing_while_the_run_executes() {
    let dir = TempDir::new("draws");
    let path = dir.housing();
    let mut win = Window::over_file(&path, Some(runner()));

    let clicked = Instant::now();
    win.take_run_control();
    assert!(
        win.app.run_in_progress(),
        "the run was not under way when the click's frame returned"
    );
    let driven = win.drive_until_landed();
    let whole_run = clicked.elapsed();

    assert!(
        driven.frames > 1,
        "only {} frame(s) were drawn while the run was outstanding",
        driven.frames
    );
    assert!(
        driven.activity_words.iter().any(|w| w.ends_with("of 1")),
        "while the run was under way the activity area read {:?}",
        driven.activity_words
    );
    assert!(
        !driven.run_reasons.is_empty()
            && driven
                .run_reasons
                .iter()
                .all(|r| r == "The Protocol is running. Wait for the run to finish."),
        "while the run was under way Run read {:?}",
        driven.run_reasons
    );
    assert!(
        driven.longest < whole_run,
        "a frame took {:?} of a run that took {whole_run:?}",
        driven.longest
    );
    assert_eq!(
        win.app.availability_of(RUN_PROTOCOL),
        Some(brightfield_keys::Availability::Available),
        "Run cannot be taken again after the run landed"
    );
}

// ---------------------------------------------------------------------------
// A failed step reads failed, and the Log carries the error
// ---------------------------------------------------------------------------

/// **A step whose SQL fails leaves the strip reading *last run · failed*, the
/// Log pane carrying the error, and the window up.**
///
/// The SQL fails for real: the file the step reads is overwritten, after the
/// window has opened it, with bytes that are not a Parquet, so DuckDB refuses
/// `read_parquet` inside the step and `arc` records the outcome `error`.
///
/// Watched redden, one mutation: `LogPane::ui` reading no log — the Log pane
/// draws `last run · failed` and no error text.
#[test]
fn a_step_whose_sql_fails_reads_failed_and_the_log_says_why() {
    let dir = TempDir::new("fails");
    let path = dir.housing();
    let mut win = Window::over_file(&path, Some(runner()));
    std::fs::write(&path, b"these bytes are not a parquet file\n").expect("the file is spoiled");

    win.take_run_control();
    win.drive_until_landed();

    assert_eq!(
        records(dir.path()).len(),
        1,
        "the failed run wrote no record"
    );
    let after = win.strip_summary();
    assert!(
        after
            .iter()
            .any(|t| t.contains("last run") && t.contains("failed")),
        "after a failed run the strip reads {after:?}"
    );
    assert!(
        !after.iter().any(|t| t.contains("success")),
        "a failed run reads success: {after:?}"
    );
    let log = win.open_ledger_pane(ConsoleTab::RunLog).join("\n");
    assert!(
        log.contains("step 'load' failed"),
        "the Log pane drew no error text for the failed step:\n{log}"
    );
    // Still drawing: the failure closed nothing.
    assert!(win.app.run_control_rect().is_some());
}

// ---------------------------------------------------------------------------
// A second launch reads the record the first run wrote
// ---------------------------------------------------------------------------

/// **A second window on the same file reads the last run without running.**
///
/// The second window is built the way a relaunch builds one — a fresh
/// `Boot::data_file` over the path — and is given **no runner**, so a run it
/// shows cannot have come from a run of its own. Its strip reads *last run ·
/// success* and its step row `ok`, and no second record appears.
///
/// Watched redden, one mutation: `Boot::of_opened_file` building its inputs
/// with `protocol.inputs()` instead of `inputs_with_last_run()` — the second
/// window reads `["last run · not run"]`.
#[test]
fn a_second_launch_reads_the_record_the_first_run_wrote() {
    let dir = TempDir::new("relaunch");
    let path = dir.housing();
    {
        let mut first = Window::over_file(&path, Some(runner()));
        first.take_run_control();
        first.drive_until_landed();
    }
    assert_eq!(records(dir.path()).len(), 1);

    let mut second = Window::over_file(&path, None);
    let summary = second.strip_summary();
    assert!(
        summary
            .iter()
            .any(|t| t.contains("last run") && t.contains("success")),
        "a second launch on the same file reads {summary:?}"
    );
    let mark = second.step_row_mark();
    assert_eq!(
        mark,
        Some(meridian_egui::StepMark::Ok),
        "a second launch's step row is marked {mark:?}"
    );
    assert_eq!(
        records(dir.path()).len(),
        1,
        "the second launch ran the Protocol again"
    );
}

// ---------------------------------------------------------------------------
// The engine the child is handed, and the two refusals a landing run passes
// ---------------------------------------------------------------------------

/// **A runner laid out the way the tarball ships hands its child the DuckDB
/// staged beside it.**
///
/// The layout is built from parts: `pkg/brightfield` is a link to the binary
/// cargo built for this suite, and `pkg/engine/duckdb` — the path
/// `scripts/package.sh` stages the CLI at — is a two-line script that marks a
/// file and then runs the real CLI (the one an inherited
/// [`run::ENGINE_ENV`] names, else `duckdb` on the search path). The run must
/// land as a success AND the mark must be there: an inherited engine completes
/// the run just as well, so the success alone says nothing about which engine
/// the child was told.
///
/// Watched redden, one mutation: the `command.env(ENGINE_ENV, engine)` in
/// `run_to_completion` removed — the run still succeeds on the inherited
/// engine and the mark is absent.
#[cfg(unix)]
#[test]
fn a_packaged_runner_hands_its_child_the_engine_staged_beside_it() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("staged-engine");
    let path = dir.housing();
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(pkg.join("engine")).expect("the package layout");
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_brightfield-shell"),
        pkg.join("brightfield"),
    )
    .expect("the runner links into the layout");
    let mark = dir.path().join("staged-engine-ran");
    let real = std::env::var_os(run::ENGINE_ENV).map_or_else(
        || "duckdb".to_string(),
        |p| p.to_string_lossy().into_owned(),
    );
    let engine = pkg.join("engine").join("duckdb");
    std::fs::write(
        &engine,
        format!(
            "#!/bin/sh\n: > '{}'\nexec '{}' \"$@\"\n",
            mark.display(),
            real
        ),
    )
    .expect("the staged engine writes");
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755))
        .expect("the staged engine is executable");

    let mut win = Window::over_file(&path, Some(Runner::at(pkg.join("brightfield"))));
    win.take_run_control();
    win.drive_until_landed();

    let summary = win.strip_summary();
    assert!(
        summary
            .iter()
            .any(|t| t.contains("last run") && t.contains("success")),
        "the run through the packaged layout reads {summary:?}"
    );
    assert!(
        mark.is_file(),
        "the run succeeded without the engine staged at {} — the child was not told it",
        engine.display()
    );
}

/// **A record that names this Protocol but not its steps is not this
/// Protocol's run.**
///
/// The crosswalk's contract fixture is a real `arc` record of four steps. Its
/// protocol name is rewritten to the housing file's, and it is written where a
/// run of the housing file would be. The name matches, so the name filter in
/// [`run::records_newest_first`] passes it; the step set does not — the housing
/// Protocol is one step — so the window must read no run at all.
///
/// Watched redden, one mutation: `|| declared != recorded` dropped from
/// `ProtocolInputs::adopt_run` — the strip reads the fixture's *success*.
#[test]
fn a_record_whose_steps_are_not_this_protocols_is_not_read_as_its_run() {
    let dir = TempDir::new("foreign-steps");
    let path = dir.housing();
    let name = Path::new(starts::HOUSING_FILE)
        .file_stem()
        .and_then(|s| s.to_str())
        .expect("the housing file has a stem");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../brightfield-protocol/fixtures/edgar_gleif.contract.json");
    let mut contract: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&fixture).expect("the crosswalk contract fixture reads"),
    )
    .expect("the fixture is JSON");
    contract["run"]["protocol"]["name"] = serde_json::Value::from(name);
    assert_eq!(
        contract["run"]["outcome"], "success",
        "the fixture no longer records a success, so the strip could not tell adopted from refused"
    );
    let runs = run::runs_dir(dir.path());
    std::fs::create_dir_all(&runs).expect("the runs directory");
    std::fs::write(
        runs.join("foreign-steps.json"),
        serde_json::to_string_pretty(&contract).expect("the contract serialises"),
    )
    .expect("the record writes");
    assert_eq!(
        run::records_newest_first(dir.path(), name).count(),
        1,
        "the rewritten record does not carry the housing Protocol's name, so the step-set \
         refusal is never reached"
    );

    let mut win = Window::over_file(&path, None);
    let summary = win.strip_summary();
    assert!(
        summary.iter().any(|t| t.contains("not run"))
            && !summary.iter().any(|t| t.contains("success")),
        "a record of other steps was read as this Protocol's run: the strip reads {summary:?}"
    );
    assert_eq!(
        win.step_row_mark(),
        Some(meridian_egui::StepMark::NotRun),
        "a record of other steps set the step row"
    );
}

/// **A run that finishes after the reader opened another file lands on
/// nothing.**
///
/// The housing file's run is taken in one directory, and before it lands a CSV
/// in a second directory is opened into the same window. Frames are drawn until
/// the run has provably been taken ([`MeridianApp::run_outstanding`] clears)
/// and its record is on disk. The CSV's window must then read as it opened:
/// the strip *not run*, the Log pane its not-run empty state, and no record in
/// its directory.
///
/// Watched redden, one mutation: `poll_run`'s `if !self.holds_protocol(…)`
/// replaced with `if false` — the housing run's log lands on the CSV's Log
/// pane.
#[test]
fn a_run_that_lands_after_another_file_opened_lands_on_nothing() {
    let first = TempDir::new("lands-first");
    let housing = first.housing();
    let second = TempDir::new("lands-second");
    let csv = second.path().join("tiny.csv");
    std::fs::write(&csv, "a,b\n1,2\n3,4\n").expect("the CSV writes");

    let mut win = Window::over_file(&housing, Some(runner()));
    win.take_run_control();
    assert!(win.app.run_outstanding(), "taking Run started no run");
    win.app.open_data_file(&win.ctx, &csv.to_string_lossy());
    win.settle();
    assert!(
        !win.app.run_in_progress(),
        "the CSV's window reads the housing run as its own"
    );

    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() {
        assert!(
            Instant::now() < deadline,
            "the run did not land inside {PATIENCE:?} — this test is hung, not slow"
        );
        win.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
    assert_eq!(
        records(first.path()).len(),
        1,
        "the housing run left no record, so nothing landed for the guard to refuse"
    );

    let summary = win.strip_summary();
    assert!(
        summary.iter().any(|t| t.contains("not run")),
        "the CSV's strip reads {summary:?} after another file's run landed"
    );
    let log = win.open_ledger_pane(ConsoleTab::RunLog);
    assert!(
        log.iter().any(|t| t == "Not run"),
        "the CSV's Log pane drew {log:?}, not its not-run empty state"
    );
    assert!(
        records(second.path()).is_empty(),
        "a record appeared beside the CSV"
    );
}

// ---------------------------------------------------------------------------
// Run progress, read from arc's live stream, and when the Protocol last ran
// ---------------------------------------------------------------------------

/// Draw frames until `until` holds of the window, or fail after [`PATIENCE`].
fn frames_until(win: &mut Window, what: &str, until: impl Fn(&MeridianApp) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !until(&win.app) {
        assert!(
            Instant::now() < deadline,
            "{what} did not happen inside {PATIENCE:?}"
        );
        win.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// **A run under way counts its steps off the stream it writes, and not off an earlier run's.**
///
/// The runner is a script standing in for `arc`, so each moment of the run is the test's to
/// choose: it waits for one mark, writes the stream line `arc` writes as the Protocol's one step
/// finishes, waits for a second mark, and exits having written no record. An earlier run's stream
/// is already in the runs folder, written moments before this run began, and names the same step
/// done, so a window that read it would count the step before the script wrote its line.
///
/// Watched redden, two mutations, each alone: `live_stream`'s `!earlier.contains(path)` filter
/// dropped (the first count reads 1), and `poll_run`'s `follow_stream` loop removed (the count stays
/// at 0).
#[cfg(unix)]
#[test]
fn a_run_under_way_counts_its_steps_on_its_own_stream() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("progress");
    let path = dir.housing();
    let runs = run::runs_dir(dir.path());
    std::fs::create_dir_all(&runs).expect("the runs folder");
    let earlier = runs.join("earlier.jsonl");
    std::fs::write(
        &earlier,
        format!("{{\"step\":\"{STEP}\",\"state\":\"success\"}}\n"),
    )
    .expect("an earlier run's stream writes");

    let first = dir.path().join("write-the-line");
    let second = dir.path().join("finish");
    let script = dir.path().join("stand-in-arc");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" != \"run\" ]; then exit 1; fi\n\
             n=0; while [ ! -e '{first}' ] && [ \"$n\" -lt 3000 ]; do sleep 0.01; n=$((n+1)); done\n\
             printf '{{\"step\":\"{STEP}\",\"state\":\"success\",\"ts\":\"t\"}}\\n' > '{stream}'\n\
             n=0; while [ ! -e '{second}' ] && [ \"$n\" -lt 3000 ]; do sleep 0.01; n=$((n+1)); done\n\
             echo 'the stand-in wrote no record' >&2\n\
             exit 1\n",
            first = first.display(),
            second = second.display(),
            stream = runs.join("this-run.jsonl").display(),
        ),
    )
    .expect("the stand-in runner writes");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("the stand-in runner is executable");

    let mut win = Window::over_file(&path, Some(Runner::at(&script)));
    assert_eq!(win.app.run_progress(), None, "no run, so no progress");
    let run_at_rest = win
        .app
        .run_control_rect()
        .expect("the title band drew Run at rest");
    win.take_run_control();
    for _ in 0..5 {
        win.frame(Vec::new());
    }
    assert_eq!(
        win.app.run_progress(),
        Some(run::RunProgress {
            running: None,
            done: 0,
            total: 1
        }),
        "before the run wrote its stream, none of its one step is done"
    );

    std::fs::write(&first, b"").expect("the first mark");
    frames_until(&mut win, "the stream's step counting as done", |app| {
        app.run_progress().is_some_and(|p| p.done == 1)
    });
    assert_eq!(win.app.run_progress().map(|p| p.total), Some(1));
    // The readout counts it, and stands where Run stood: Run is not drawn during the run.
    assert!(
        win.activity_words().iter().any(|w| w == "1 of 1"),
        "the readout does not count the step done"
    );
    let area = win
        .app
        .activity_area_rect()
        .expect("the band draws the readout during a run");
    assert_eq!(
        win.app.run_control_rect(),
        None,
        "Run is drawn beside the readout that stands in its place"
    );
    assert!(
        (area.right() - run_at_rest.right()).abs() < 0.5
            && (area.center().y - run_at_rest.center().y).abs() < 0.5,
        "the readout at {area:?} does not end where Run stood, at {run_at_rest:?}"
    );
    assert_eq!(
        win.run_status(),
        [RUN_STATUS_RUNNING],
        "the status band does not say the run is under way"
    );
    // A click on the readout opens the ledger on its Log, where the run is written out.
    assert!(
        win.app
            .named_controls()
            .iter()
            .any(|c| c.name == ACTIVITY_CONTROL_NAME && c.rect == area),
        "the readout is not among the band's named controls"
    );
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "the ledger is open already, so the click below would show nothing"
    );
    win.click(area.center());
    assert!(
        !win.app.rail_is_collapsed(LEDGER_RAIL),
        "a click on the readout left the ledger closed"
    );
    let title = win.app.rail_pane_title(LEDGER_RAIL);
    assert!(
        title
            .as_deref()
            .is_some_and(|t| t.to_lowercase().contains("log")),
        "the ledger opened on {title:?}"
    );
    // Run's key, pressed during the run, is refused, and the sentence that says why is drawn
    // under the readout, where Run stands at rest.
    win.frame(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
    }]);
    let said = win.frame(Vec::new());
    assert!(
        said.iter()
            .any(|(_, t)| t.contains("The Protocol is running. Wait for the run to finish.")),
        "Run's key during the run did not say why it is refused"
    );
    let area = win
        .app
        .activity_area_rect()
        .expect("the band draws the readout during a run");
    let reason = win
        .app
        .ribbon_reason_rect()
        .expect("the refused key's sentence was drawn");
    assert!(
        reason.top() >= area.bottom() - 0.5
            && reason.left() < area.right()
            && area.left() < reason.right(),
        "the sentence at {reason:?} is not under the readout at {area:?}"
    );

    std::fs::write(&second, b"").expect("the second mark");
    win.drive_until_landed();
    assert_eq!(
        win.app.run_progress(),
        None,
        "a landed run leaves no progress"
    );
    // Run returns where it stood, and the readout is gone.
    win.frame(Vec::new());
    assert_eq!(
        win.app.activity_area_rect(),
        None,
        "the band still draws the readout after the run ended"
    );
    assert_eq!(
        win.app.run_control_rect().map(|r| r.right()),
        Some(run_at_rest.right()),
        "Run did not return to the band's right end after the run"
    );
}

/// **A click on the status band's run status opens the console on the run log.**
///
/// The housing file opens with its console put away, which draws nothing, so the run status is
/// the pointer's way to it. The click is aimed at the rect the band recorded for it.
#[test]
fn a_click_on_the_run_status_opens_the_console_on_the_run_log() {
    let dir = TempDir::new("foot-opens-log");
    let path = dir.housing();
    let mut win = Window::over_file(&path, None);
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "the console is open already, so the click below would show nothing"
    );
    assert_eq!(win.app.region_rect(LEDGER_RAIL), None);
    assert_eq!(win.run_status(), [NOT_RUN_YET]);
    let at = win.run_status_rect();
    assert!(
        win.app
            .named_controls()
            .iter()
            .any(|c| c.name == ACTIVITY_CONTROL_NAME && c.rect == at),
        "the run status is not among the window's named controls"
    );
    win.frame(vec![egui::Event::PointerMoved(at.center())]);
    win.click(at.center());
    win.settle();
    assert!(
        !win.app.rail_is_collapsed(LEDGER_RAIL),
        "a click on the run status left the console put away"
    );
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Run log"),
        "the run status did not open the console on the run log"
    );
    assert!(
        win.app.region_rect(LEDGER_RAIL).is_some(),
        "the console is open and drew no rect"
    );
}

/// **A run that ends before its step loop leaves no progress standing, and the last run reads
/// failed.**
///
/// The runner is a path with no program at it, so the run ends without starting, as a manifest
/// `arc` refuses ends it: no record and no stream. The window has a record of nothing, so it is
/// the window that says the run failed. The Protocol refused before a run starts, untrusted, is
/// held the same way by `keep_editing_after_untrusting_refuses_a_run`.
///
/// Watched redden, one mutation: `note_run_landed`'s insert without a record removed, so
/// `last_run` reads no run.
#[test]
fn a_run_refused_before_its_step_loop_leaves_no_progress_standing() {
    let dir = TempDir::new("refused");
    let path = dir.housing();
    let mut win = Window::over_file(&path, Some(Runner::at(dir.path().join("no-runner-here"))));
    assert_eq!(win.app.last_run(), None, "a file never run has no last run");
    assert_eq!(
        win.app.activity_area_rect(),
        None,
        "at rest the band tells of no run"
    );
    win.take_run_control();
    win.drive_until_landed();

    assert_eq!(win.app.run_progress(), None);
    let last = win.app.last_run().expect("the refused run is the last run");
    assert_eq!(last.state, brightfield_workbench::RunState::Failed);
    assert_eq!(last.age, "just now");
    // The band stops telling of the run once it has ended.
    assert_eq!(
        win.app.activity_area_rect(),
        None,
        "the band still draws the activity area after the run ended"
    );
    assert!(
        records(dir.path()).is_empty(),
        "the refused run wrote a record"
    );
    // The banner quotes the line that says why, then points to the Run log by the key the
    // registry binds to opening it on this host.
    let body = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title == "The run did not start")
        .and_then(|n| n.body.clone())
        .expect("no banner says the run did not start");
    let key = brightfield_keys::registry()
        .iter()
        .find(|v| v.longname == "open-run-log")
        .and_then(brightfield_keys::VerbEntry::primary_key)
        .map(|keys| brightfield_keys::keys_label(keys, brightfield_keys::KeyPlatform::host()))
        .expect("the registry binds a key to the Run log");
    let lines: Vec<&str> = body.lines().collect();
    assert_eq!(lines.len(), 2, "{body}");
    assert!(
        lines[0].starts_with("Brightfield could not start its background engine: "),
        "{body}"
    );
    assert_eq!(
        lines[1],
        format!("Open the Run log ({key}) for full details.")
    );
}

/// **After a run, the Protocol says the day it ran and how long ago.**
///
/// A real run of the housing file: its record's finish time is read back as today's date and
/// "just now", in the state the strip draws.
#[test]
fn after_a_run_the_last_run_says_when_and_how_long_ago() {
    let dir = TempDir::new("last-run");
    let path = dir.housing();
    let mut win = Window::over_file(&path, Some(runner()));
    win.take_run_control();
    win.drive_until_landed();

    let last = win.app.last_run().expect("the run landed a record");
    assert_eq!(last.state, brightfield_workbench::RunState::Fresh);
    assert_eq!(last.age, "just now");
    assert_eq!(
        last.when,
        chrono::Local::now().format("ran %-d %b").to_string()
    );
    assert_eq!(
        win.app.activity_area_rect(),
        None,
        "the band still draws the activity area after the run landed"
    );
}

/// **A run that records clears its folder's unrecorded failure, and a run that does not sets it,
/// whichever document is open when it lands, and leaves every other folder's alone.**
///
/// The runner is a script that refuses a run of whichever folder the test's mark names, writing
/// no record, and hands every other run to the real runner, so a file's own run on its open is
/// refused only when the test means it to be. The housing file is run four times, refused and
/// recorded in turn: twice landing while it is open, and twice while a CSV in another folder is,
/// the housing file opened again after each. Last, the housing file's run is refused while it is
/// open, and then a refused run of the CSV lands while the housing file is open again.
///
/// Watched redden, three mutations, each alone: `note_run_landed`'s removal on a record dropped
/// (the second run reads failed); its call in `land_run` moved back after the `holds_protocol`
/// return (the third run reads fresh); and one failure kept for the window rather than one a
/// folder (the CSV's refusal takes the housing file's).
#[cfg(unix)]
#[test]
fn the_last_run_follows_the_folders_runs_whichever_document_is_open() {
    use brightfield_workbench::RunState;
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("follows");
    let housing = dir.housing();
    let elsewhere = TempDir::new("follows-elsewhere");
    let csv = elsewhere.path().join("tiny.csv");
    std::fs::write(&csv, "a,b\n1,2\n3,4\n").expect("the CSV writes");
    let tools = TempDir::new("follows-tools");
    let mark = tools.path().join("refuse");
    let script = tools.path().join("refuse-the-marked-folder");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             if [ -e '{mark}' ] && [ \"$(pwd -P)\" = \"$(cat '{mark}')\" ]; then\n\
               echo 'refused by the test' >&2; exit 1\n\
             fi\n\
             exec '{real}' \"$@\"\n",
            mark = mark.display(),
            real = env!("CARGO_BIN_EXE_brightfield-shell"),
        ),
    )
    .expect("the script writes");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("the script is executable");
    let refuse = |folder: Option<&Path>| match folder {
        Some(folder) => std::fs::write(
            &mark,
            std::fs::canonicalize(folder)
                .expect("the folder resolves")
                .to_string_lossy()
                .as_bytes(),
        )
        .expect("the mark writes"),
        None => {
            let _ = std::fs::remove_file(&mark);
        }
    };
    let state = |win: &Window| win.app.last_run().map(|last| last.state);
    let open = |win: &mut Window, file: &Path| {
        win.app
            .open_data_file(&win.ctx.clone(), &file.to_string_lossy());
        win.settle();
        assert_eq!(
            win.app.held_protocol_dir().as_deref(),
            file.parent(),
            "{} did not open",
            file.display()
        );
    };
    let run = |win: &mut Window, which: &str| {
        assert!(
            win.app.run_protocol(&win.ctx.clone()),
            "the {which} run did not start"
        );
    };

    let mut win = Window::over_file(&housing, Some(Runner::at(&script)));
    refuse(Some(dir.path()));
    run(&mut win, "first");
    win.drive_until_landed();
    assert_eq!(
        state(&win),
        Some(RunState::Failed),
        "the first run, refused"
    );
    refuse(None);
    run(&mut win, "second");
    win.drive_until_landed();
    assert_eq!(
        state(&win),
        Some(RunState::Fresh),
        "the second run, recorded"
    );

    for (which, refused, expected) in [
        ("third", true, RunState::Failed),
        ("fourth", false, RunState::Fresh),
    ] {
        refuse(refused.then_some(dir.path()));
        run(&mut win, which);
        open(&mut win, &csv);
        frames_until(&mut win, "the run landing", |app| !app.run_outstanding());
        refuse(None);
        open(&mut win, &housing);
        assert_eq!(
            state(&win),
            Some(expected),
            "the {which} run, landed while another file was open"
        );
    }

    refuse(Some(dir.path()));
    run(&mut win, "fifth");
    win.drive_until_landed();
    assert_eq!(
        state(&win),
        Some(RunState::Failed),
        "the fifth run, refused"
    );
    refuse(None);
    open(&mut win, &csv);
    refuse(Some(elsewhere.path()));
    run(&mut win, "CSV's");
    open(&mut win, &housing);
    frames_until(&mut win, "the CSV's run landing", |app| {
        !app.run_outstanding()
    });
    assert_eq!(
        state(&win),
        Some(RunState::Failed),
        "the CSV's refused run, landed while the housing file was open, took its failure"
    );
}

/// **One button is filled, and Run is it only when a saved step is owed a run.**
///
/// The housing file just opened has a step no run has made, and no manifest on disk: the step
/// opening a file makes does not count, so nothing is filled and Run draws no key. Saved, the
/// Protocol holds a saved step that has not run: Run is filled and draws its key. A change not
/// yet saved comes before a run, so Run is quiet again while one stands. And once the run lands
/// no run is owed, so Run is quiet and Share is filled.
#[test]
fn run_is_filled_only_while_a_saved_step_is_owed_a_run() {
    let dir = TempDir::new("filled");
    let path = dir.housing();
    let mut win = Window::over_file(&path, Some(runner()));
    let key = brightfield_keys::keys_label("cmd-enter", brightfield_keys::KeyPlatform::host());
    let run_words = |win: &mut Window| {
        let run = win.app.run_control_rect().expect("the band drew Run");
        win.text_in(run)
    };

    assert_eq!(win.app.last_run(), None, "the file has not run");
    assert_eq!(
        win.app.filled_button(),
        Filled::None,
        "a file just opened fills a button"
    );
    let words = run_words(&mut win);
    assert!(
        words.iter().any(|w| w == RUN_LABEL) && !words.contains(&key),
        "Run at rest reads {words:?}"
    );

    let ctx = win.ctx.clone();
    let saved = win.app.save_protocol(&ctx);
    assert!(matches!(saved, Some(Ok(_))), "the Save failed: {saved:?}");
    win.settle();
    assert!(!win.app.has_unsaved_work(), "the Save left work unsaved");
    assert_eq!(
        win.app.filled_button(),
        Filled::Run,
        "a saved Protocol not yet run does not fill Run"
    );
    let words = run_words(&mut win);
    assert!(
        words.iter().any(|w| w == "Run 1 step") && words.contains(&key),
        "the filled Run says no count or shows no {key}: {words:?}"
    );

    // A view of the rows not yet saved is a step the person made.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("1 = 1".to_string()),
            order: None,
        });
    win.settle();
    assert!(win.app.has_unsaved_work(), "the view is not unsaved work");
    assert_eq!(
        win.app.filled_button(),
        Filled::Save,
        "an unsaved step does not come before the run"
    );
    let words = run_words(&mut win);
    assert!(
        words.iter().any(|w| w == RUN_LABEL) && !words.contains(&key),
        "Run is filled over an unsaved step: {words:?}"
    );
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView::default());
    win.settle();
    assert_eq!(win.app.filled_button(), Filled::Run);

    win.take_run_control();
    assert!(win.app.run_in_progress(), "the filled Run started no run");
    assert_eq!(
        win.app.filled_button(),
        Filled::None,
        "Run is filled while it cannot be taken"
    );
    win.drive_until_landed();
    let last = win.app.last_run().expect("the run landed a record");
    assert_eq!(last.state, brightfield_workbench::RunState::Fresh);
    assert_eq!(
        win.app.filled_button(),
        Filled::Share,
        "a finished run does not fill Share"
    );
    let words = run_words(&mut win);
    assert!(
        words.iter().any(|w| w == RUN_LABEL) && !words.contains(&key),
        "Run after a run reads {words:?}"
    );
}

/// **The number on Run is the Protocol's own count of steps, however its graph is folded.** The
/// Protocol opened here has run nothing, and one of its three steps is a check, which the graph
/// draws no card for. Run is filled and says three with every step in view, back at the compact
/// drawing, and with every stage folded to a tile.
#[test]
fn run_counts_every_step_however_the_graph_is_folded() {
    let dir = TempDir::new("folded");
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder is made");
        std::fs::write(path, text).expect("the file is written");
    };
    write(
        "arcform.yaml",
        "name: quakes\nsteps:\n\
         \x20 - name: load\n    sql: models/load.sql\n\
         \x20 - name: strong\n    sql: models/strong.sql\n\
         \x20 - name: strong_has_rows\n    check: models/strong_has_rows.sql\n\
         \x20   risk: an empty table reads as no strong quakes\n",
    );
    write(
        "models/load.sql",
        "CREATE OR REPLACE TABLE quakes AS SELECT 7 AS mag;\n",
    );
    write(
        "models/strong.sql",
        "CREATE OR REPLACE TABLE strong AS SELECT * FROM quakes WHERE mag > 6;\n",
    );
    write(
        "models/strong_has_rows.sql",
        "SELECT 1 WHERE (SELECT count(*) FROM strong) = 0;\n",
    );
    write(
        "report.md",
        "---\ntitle: Strong quakes\n---\n\nStrongest: {{ tables.strong.mag }}.\n",
    );
    let manifest = dir.path().join("arcform.yaml");
    let boot =
        Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None).expect("the Protocol opens");
    let mut win = Window::over(boot, Some(runner()));

    type Fold = fn(&mut MeridianApp);
    let folds: [(&str, Fold); 3] = [
        ("expanded", |app| {
            app.protocol_model_mut().expand_all_folds()
        }),
        ("compact", |app| app.protocol_model_mut().reset_compact()),
        ("every stage folded", |app| {
            let model = app.protocol_model_mut();
            model.expand_all_folds();
            let stages: Vec<_> = model.folded.bands.iter().map(|b| b.id.clone()).collect();
            for stage in stages {
                model.toggle_stage_fold(&stage);
            }
            let nodes = model.displayed_graph().nodes.values();
            assert!(
                nodes.into_iter().all(|n| n.step.is_none()),
                "a step is still drawn on a card of its own"
            );
        }),
    ];
    for (drawing, fold) in folds {
        fold(&mut win.app);
        win.settle();
        assert_eq!(
            win.app.filled_button(),
            Filled::Run,
            "{drawing}: {:?}",
            win.app.filled_screen()
        );
        let run = win.app.run_control_rect().expect("the band drew Run");
        let words = win.text_in(run);
        assert!(
            words.iter().any(|w| w == "Run 3 steps"),
            "{drawing}: Run reads {words:?}"
        );
    }
}

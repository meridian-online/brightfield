//! **Closing a window that carries the unsaved mark asks first.**
//!
//! The shell read no close request, so a window with a chart edit its file
//! did not hold closed on the first click of its close button and the edit went
//! with it. The window now reads the request in its frame, cancels the close,
//! and asks in its one modal slot: save and close, close without saving, or
//! keep editing. What the question says and what a close without saving keeps
//! are `close_question_keeps_unsaved.rs`'s.
//!
//! A close request is raised the way the operating system raises it: a
//! `ViewportEvent::Close` in the root viewport's input for one frame, which is
//! `ViewportInfo::close_requested`. The window answers a request it wants to
//! stop by sending `ViewportCommand::CancelClose` — eframe closes the root
//! viewport unless the frame sends it — and closes itself by sending
//! `ViewportCommand::Close`, which comes back the next frame as a request like
//! the first. So each test reads the commands the frames sent, and each test
//! that ends in a close feeds that request back, as eframe does.
//!
//! The answers are given the way a person gives them: a click on the button
//! the frame drew, found by the text it painted. Save is compared with the
//! Save verb's own write, which is driven through the chart palette, so
//! "writes the chart as the Save verb does" is two windows writing to two
//! folders and the bytes compared.
//!
//! # What is covered and what is not
//!
//! Covered: the question and its three answers; each answer; a window with no
//! mark, before any edit and after a Save, closing with no question; a write
//! that fails, for the chart and for the Protocol, and a window that has no
//! Protocol to write. Not covered here: the screenshot countdown, which lives
//! in the binary and is held by its own test in `src/main.rs`; and the
//! editor pane's unsaved text, which is not this question's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::support::harness::housing;
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp, UNSAVED_MARK};
use brightfield_spec::layout::{PlotAxis, ScaleType};

const HOUSING_FILE: &str = "california_housing_sample.csv";

/// The chart file's name: the Protocol's name, which is the data file's stem.
const CHART_FILE: &str = "california_housing_sample.yaml";

/// The overlay's name for the question, as `MeridianApp::open_overlay` says it.
const QUESTION: &str = "close-question";

/// The banner's headline when the chart could not be written.
const CHART_BANNER: &str = "Could not save this chart";

/// The banner's headline when the Protocol could not be written.
const PROTOCOL_BANNER: &str = "Could not save this Protocol";

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-close-asks-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Puts a directory's permissions back when dropped, so a test that made one
/// read-only leaves a folder its `TempDir` can remove even when an assertion
/// fails.
#[cfg(unix)]
struct Restore(PathBuf);

#[cfg(unix)]
impl Drop for Restore {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// The log arc keeps beside the Protocol, which records every version it
/// stores: the one file a close without saving adds to.
const LOG: &str = arc::spec::VERSIONS_FILENAME;

/// What a close without saving leaves in `folder`: every file but the log as
/// it was in `before`, and the log one line longer than `logged`, that line an
/// `unsaved` version of the chart file `chart` (relative to the folder).
fn assert_only_an_unsaved_version_was_logged(
    folder: &Path,
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
    logged: &[arc::spec::VersionLine],
    chart: &str,
) {
    let without_log = |files: &BTreeMap<String, Vec<u8>>| {
        let mut files = files.clone();
        files.remove(LOG);
        files
    };
    assert_eq!(
        without_log(after),
        without_log(before),
        "closing without saving changed a file other than the log"
    );
    let now = arc::spec::read_versions(folder).expect("the log reads");
    assert_eq!(now.len(), logged.len() + 1, "not one more line in the log");
    assert_eq!(
        &now[..logged.len()],
        logged,
        "a line already in the log changed"
    );
    let line = now.last().expect("a newest line");
    assert_eq!(line.kind, "unsaved", "{line:?}");
    assert_eq!(line.file, chart, "{line:?}");
}

/// Every file under `dir`, path relative to it, with its bytes.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, base: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).expect("a readable folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, into);
            } else {
                into.insert(
                    path.strip_prefix(base)
                        .expect("under the folder")
                        .to_string_lossy()
                        .into_owned(),
                    std::fs::read(&path).expect("a readable file"),
                );
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(dir, dir, &mut found);
    found
}

/// What the frames sent the operating system, since it was last taken.
#[derive(Default, Debug, PartialEq, Eq)]
struct Sent {
    cancel_close: bool,
    close: bool,
}

/// A window over the housing file copied into a folder of its own, kept alive
/// with one `egui::Context` because a click is resolved against the widget id
/// a *previous* frame registered.
struct Session {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    /// The data file's folder: where `arcform.yaml` and `dashboards/` land.
    folder: PathBuf,
    sent: Sent,
    /// Held last so the folder outlives the window.
    _root: TempDir,
}

impl Session {
    fn open(name: &str) -> Self {
        let root = TempDir::new(name);
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("the data file's folder");
        let data = folder.join(HOUSING_FILE);
        std::fs::copy(housing(), &data).expect("the housing fixture copies");
        let boot = Boot::data_file(data.to_str().expect("utf-8 path"))
            .unwrap_or_else(|e| panic!("open {}: {e}", data.display()));
        let mut session = Self {
            // The store is outside the data folder, as arcform's is, so a
            // close without saving records into it and leaves the folder be.
            app: MeridianApp::headless(boot, Mode::Light).keeping_history(Some(
                brightfield_protocol::HistoryStore::At(root.0.join("history")),
            )),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
            folder,
            sent: Sent::default(),
            _root: root,
        };
        session.settle();
        if session.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            session.app.open_queue().ask_verb("show-chart");
            session.settle();
        }
        session
    }

    /// A window over an already-saved Protocol whose manifest exists on disk
    /// (so closing over unsaved edits prompts) while `dashboards/` has not been
    /// written yet, with one chart edit thrown.
    fn open_saved_manifest_and_marked(name: &str) -> Self {
        let root = TempDir::new(name);
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("the data file's folder");
        let data = folder.join(HOUSING_FILE);
        std::fs::copy(housing(), &data).expect("the housing fixture copies");
        std::fs::write(
            folder.join("arcform.yaml"),
            "name: california_housing_sample\ndb: local.duckdb\n",
        )
        .expect("seed saved Protocol manifest");
        let boot = Boot::data_file(data.to_str().expect("utf-8 path"))
            .unwrap_or_else(|e| panic!("open {}: {e}", data.display()));
        let mut session = Self {
            app: MeridianApp::headless(boot, Mode::Light).keeping_history(Some(
                brightfield_protocol::HistoryStore::At(root.0.join("history")),
            )),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
            folder,
            sent: Sent::default(),
            _root: root,
        };
        session.settle();
        if session.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            session.app.open_queue().ask_verb("show-chart");
            session.settle();
        }
        session.throw("population", ScaleType::Log);
        assert!(session.carries_mark());
        session
    }

    /// A window over an already-saved Protocol for the housing file with one
    /// chart edit thrown, so the title carries the mark and closing prompts.
    fn saved_and_marked(name: &str) -> Self {
        let mut session = Self::open(name);
        session.save_verb();
        assert!(session.chart_file().exists() && session.arcform_file().exists());
        session.throw("population", ScaleType::Log);
        assert!(session.carries_mark());
        session
    }

    /// A window over the housing file with one chart edit thrown before any
    /// Save (casual exploration of an unsaved dropped file).
    fn marked(name: &str) -> Self {
        let mut session = Self::open(name);
        session.throw("population", ScaleType::Log);
        assert!(session.carries_mark());
        session
    }

    fn chart_file(&self) -> PathBuf {
        self.folder.join("dashboards").join(CHART_FILE)
    }

    fn arcform_file(&self) -> PathBuf {
        self.folder.join("arcform.yaml")
    }

    /// What a file this session wrote says, with this session's own folder
    /// written as `<folder>`: the two windows a comparison holds are in two
    /// folders, and the generated text spells the folder it was made in.
    fn written(&self, file: &Path) -> String {
        let text = std::fs::read_to_string(file)
            .unwrap_or_else(|e| panic!("{} was not written: {e}", file.display()));
        let root = self._root.0.to_string_lossy().into_owned();
        text.replace(&root, "<folder>")
    }

    fn carries_mark(&self) -> bool {
        self.app.title().contains(UNSAVED_MARK)
    }

    /// Run one frame with `events`, `close` raising a close request in it, and
    /// note what the frame sent the operating system.
    fn frame(&mut self, events: Vec<egui::Event>, close: bool) -> Vec<String> {
        let mut raw = egui::RawInput {
            screen_rect: Some(self.screen),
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
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        if let Some(root) = out.viewport_output.get(&egui::ViewportId::ROOT) {
            for command in &root.commands {
                match command {
                    egui::ViewportCommand::CancelClose => self.sent.cancel_close = true,
                    egui::ViewportCommand::Close => self.sent.close = true,
                    _ => {}
                }
            }
        }
        let mut text = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        text.into_iter().map(|(_, t)| t).collect()
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.frame(events, false);
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    /// Raise a close request, as the close button does, and let the frames
    /// after it draw what it opened.
    fn request_close(&mut self) {
        self.frame(Vec::new(), true);
        self.settle();
    }

    /// Take what the frames have sent since the last take.
    fn take_sent(&mut self) -> Sent {
        std::mem::take(&mut self.sent)
    }

    /// A close the question's answer made shows the front door, and a close
    /// request on the door is the app ending: it goes through unasked.
    fn feed_the_close_back(&mut self) -> Sent {
        assert!(
            self.app.front_door_is_live(),
            "the answer did not go to the door"
        );
        self.take_sent();
        self.request_close();
        self.take_sent()
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }]);
        self.run(Vec::new());
    }

    /// Press and release the primary button over `pos`, as five frames.
    fn click(&mut self, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![egui::Event::PointerMoved(pos), button(true)],
            vec![egui::Event::PointerMoved(pos), button(false)],
            Vec::new(),
            Vec::new(),
        ] {
            self.run(events);
        }
    }

    /// Where the frame painted `label`, the topmost of them: the question is
    /// drawn over the window, so the last text with these words is the
    /// question's.
    fn painted(&mut self, label: &str) -> Option<egui::Pos2> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut text = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        text.into_iter()
            .filter(|(_, t)| t == label)
            .map(|(rect, _)| rect.center())
            .next_back()
    }

    /// Answer the question by clicking the button labelled `label`.
    fn answer(&mut self, label: &str) {
        assert_eq!(self.app.open_overlay(), Some(QUESTION), "no question is up");
        let at = self
            .painted(label)
            .unwrap_or_else(|| panic!("the question drew no {label:?} button"));
        self.click(at);
    }

    /// Write `xScale: <kind>` onto `column`'s tile via the document's scale entry point.
    fn throw(&mut self, column: &str, kind: ScaleType) {
        let plot = crate::support::harness::tile_plot(self.app.chart_doc(), column);
        assert!(self.app.chart_doc_mut().set_plot_scale(
            plot,
            brightfield_spec::layout::PlotAxis::X,
            kind
        ));
        self.settle();
        assert!(
            self.carries_mark(),
            "setting {column}'s x scale left the title unmarked: {:?}",
            self.app.title()
        );
    }

    /// **Save, through the gesture a person has**: the chart palette on
    /// `space`, the verb typed, confirmed with enter — the Save verb.
    fn save_verb(&mut self) {
        self.key(egui::Key::Space);
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.settle();
        self.run(vec![egui::Event::Text("save-protocol".to_owned())]);
        self.run(Vec::new());
        self.key(egui::Key::Enter);
        assert_eq!(self.app.open_overlay(), None);
        self.settle();
    }

    /// The headline and body of every banner the window is showing.
    fn banners(&self) -> Vec<(String, String)> {
        self.app
            .notifications()
            .iter()
            .map(|n| (n.title.clone(), n.body.clone().unwrap_or_default()))
            .collect()
    }

    fn banner(&self, headline: &str) -> Option<String> {
        self.banners()
            .into_iter()
            .find(|(title, _)| title == headline)
            .map(|(_, body)| body)
    }
}

/// Every string a shape paints, with the rect it is painted in.
fn collect_text(shape: &egui::epaint::Shape, into: &mut Vec<(egui::Rect, String)>) {
    match shape {
        egui::epaint::Shape::Text(t) => {
            let rect = egui::Rect::from_min_size(t.pos, t.galley.size());
            into.push((rect, t.galley.text().to_string()));
        }
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text(s, into);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// AC1 — the question
// ---------------------------------------------------------------------------

/// **AC1.** A close request on a window that carries the mark leaves the window
/// open — `CancelClose` sent, no `Close` — and shows the question with its
/// three answers.
#[test]
fn a_close_request_over_the_mark_leaves_the_window_open_and_asks() {
    let mut session = Session::saved_and_marked("ac1");
    session.take_sent();

    session.request_close();

    let sent = session.take_sent();
    assert!(
        sent.cancel_close,
        "the close request was not cancelled, so eframe closes the window: {sent:?}"
    );
    assert!(!sent.close, "the window closed itself over the edit");
    assert_eq!(session.app.open_overlay(), Some(QUESTION));
    let text = session.frame(Vec::new(), false);
    for expected in [
        brightfield_shell::overlays::CLOSE_QUESTION_TITLE,
        "Save and close",
        "Close without saving",
        "Keep editing",
    ] {
        assert!(
            text.iter().any(|t| t == expected),
            "the question drew no {expected:?}: {text:?}"
        );
    }
    assert!(session.carries_mark(), "asking cleared the mark");
}

// ---------------------------------------------------------------------------
// AC2 — save
// ---------------------------------------------------------------------------

/// **AC2.** Save writes the chart and `arcform.yaml` exactly as the Save verb
/// does, and then the window goes to the front door, where a close request is
/// not asked about again.
#[test]
fn save_writes_the_chart_as_the_save_verb_does_and_closes() {
    // The Save verb's own write, in a window of its own, is the reference.
    let mut reference = Session::saved_and_marked("ac2-verb");
    reference.save_verb();
    assert!(
        reference.chart_file().exists(),
        "the Save verb wrote no chart"
    );
    let verb_chart = reference.written(&reference.chart_file());
    let verb_arcform = reference.written(&reference.arcform_file());

    let mut session = Session::saved_and_marked("ac2-question");
    session.take_sent();
    session.request_close();
    session.answer("Save and close");

    assert_eq!(
        session.written(&session.chart_file()),
        verb_chart,
        "the chart the question wrote is not the chart the Save verb writes"
    );
    assert_eq!(
        session.written(&session.arcform_file()),
        verb_arcform,
        "arcform.yaml the question wrote is not the one the Save verb writes"
    );
    assert!(
        !session.carries_mark(),
        "the chart is in and the mark stayed"
    );
    assert!(
        session.app.front_door_is_live(),
        "the window did not go to the door after the save"
    );
    let back = session.feed_the_close_back();
    assert!(
        !back.cancel_close && session.app.open_overlay().is_none(),
        "the close the save asked for was asked about again: {back:?}"
    );
}

// ---------------------------------------------------------------------------
// AC3 — close without saving
// ---------------------------------------------------------------------------

/// **AC3.** Close without saving goes to the front door and writes nothing of its
/// own in the data folder: the chart file and `arcform.yaml`, both there from
/// an earlier Save, are byte-identical, and no file was added. arc's log gains
/// the one line it writes for the unsaved version the close keeps. A close
/// request on the door it lands on is not asked about again.
#[test]
fn close_without_saving_closes_and_leaves_the_files_byte_identical() {
    let mut session = Session::marked("ac3");
    session.save_verb();
    assert!(session.chart_file().exists() && session.arcform_file().exists());
    // A second edit, unsaved: the window carries the mark again.
    session.throw("median_income", ScaleType::Log);
    let before = snapshot(&session.folder);
    let logged = arc::spec::read_versions(&session.folder).expect("the log reads");
    session.take_sent();
    assert!(
        session.carries_mark(),
        "the edit was not pending: this test discarded nothing"
    );

    session.request_close();
    assert_eq!(session.app.open_overlay(), Some(QUESTION));
    session.answer("Close without saving");

    assert!(
        session.app.front_door_is_live(),
        "closing without saving did not go to the door"
    );
    let after = snapshot(&session.folder);
    assert_only_an_unsaved_version_was_logged(
        &session.folder,
        &before,
        &after,
        &logged,
        &format!("dashboards/{CHART_FILE}"),
    );
    let back = session.feed_the_close_back();
    assert!(
        !back.cancel_close && session.app.open_overlay().is_none(),
        "the close it asked for was asked about again: {back:?}"
    );
    assert_eq!(snapshot(&session.folder), after, "the close fed back wrote");
}

/// **AC3, before any Save.** Casual exploration of an unsaved dropped file
/// with no chart file and no `arcform.yaml` yet closes straight to the front
/// door without prompting and writes no file in the data folder.
#[test]
fn close_without_saving_before_any_save_writes_no_file() {
    let mut session = Session::marked("ac3-first");
    assert!(!session.chart_file().exists() && !session.arcform_file().exists());
    let before = snapshot(&session.folder);

    session.request_close();

    assert_eq!(session.app.open_overlay(), None);
    assert!(session.app.front_door_is_live());
    assert_eq!(snapshot(&session.folder), before);
}

// ---------------------------------------------------------------------------
// AC4 — cancel
// ---------------------------------------------------------------------------

/// **AC4.** Keep editing returns to the window with the edit still drawn and the
/// mark still in the title, and the next close request asks again. Escape and a
/// click outside the card are cancel too.
#[test]
fn keep_editing_returns_to_the_window_with_the_edit_and_the_mark() {
    for how in ["button", "escape", "backdrop"] {
        let mut session = Session::saved_and_marked(&format!("ac4-{how}"));
        let before = snapshot(&session.folder);
        let title = session.app.title();
        session.take_sent();

        session.request_close();
        assert_eq!(session.app.open_overlay(), Some(QUESTION));
        session.take_sent();
        match how {
            "button" => session.answer("Keep editing"),
            "escape" => session.key(egui::Key::Escape),
            _ => session.click(egui::pos2(4.0, 4.0)),
        }

        assert_eq!(
            session.app.open_overlay(),
            None,
            "{how}: the question stayed up"
        );
        assert!(!session.sent.close, "{how}: cancel closed the window");
        assert!(session.carries_mark(), "{how}: cancel cleared the mark");
        assert_eq!(session.app.title(), title, "{how}: the title changed");
        assert_eq!(
            crate::support::harness::tile_x_scale(session.app.chart_doc(), "population"),
            ScaleType::Log,
            "{how}: the edit is no longer drawn"
        );
        assert_eq!(
            snapshot(&session.folder),
            before,
            "{how}: cancel wrote a file"
        );

        session.request_close();
        assert_eq!(
            session.app.open_overlay(),
            Some(QUESTION),
            "{how}: the next close request did not ask again"
        );
    }
}

// ---------------------------------------------------------------------------
// AC5 — no mark, no question
// ---------------------------------------------------------------------------

/// **AC5.** A close request on a window without the mark goes to the front
/// door with no question: no overlay opens, and the app does not end — on a
/// window that was never edited, and on one whose edit a Save wrote.
#[test]
fn a_close_request_without_the_mark_closes_with_no_question() {
    let mut clean = Session::open("ac5-clean");
    assert!(!clean.carries_mark());
    clean.take_sent();
    clean.request_close();
    assert!(
        clean.app.front_door_is_live(),
        "a window with nothing to lose did not go to the door"
    );
    assert!(!clean.take_sent().close);
    assert_eq!(clean.app.open_overlay(), None);

    let mut saved = Session::marked("ac5-saved");
    saved.save_verb();
    assert!(!saved.carries_mark());
    saved.take_sent();
    saved.request_close();
    assert!(
        saved.app.front_door_is_live(),
        "a window whose edit was saved did not go to the door"
    );
    assert!(!saved.take_sent().close);
    assert_eq!(saved.app.open_overlay(), None);
}

// ---------------------------------------------------------------------------
// AC7 — a save that fails
// ---------------------------------------------------------------------------

/// **AC7, the chart's write refused.** The Protocol is written and the chart's
/// folder refuses the chart: the window stays open, the mark stays, and the
/// banner says why. A close request after the fault is mended asks again and
/// the save then closes.
#[cfg(unix)]
#[test]
fn a_save_whose_chart_write_fails_keeps_the_window_open_and_says_why() {
    use std::os::unix::fs::PermissionsExt;

    let mut session = Session::open_saved_manifest_and_marked("ac7-chart");
    let dashboards = session.folder.join("dashboards");
    std::fs::create_dir_all(&dashboards).expect("dashboards/");
    let _restore = Restore(dashboards.clone());
    std::fs::set_permissions(&dashboards, std::fs::Permissions::from_mode(0o555))
        .expect("dashboards/ is made read-only");
    if std::fs::write(dashboards.join(".probe"), "").is_ok() {
        let _ = std::fs::remove_file(dashboards.join(".probe"));
        eprintln!("this process ignores directory permissions; the write cannot be refused");
        return;
    }
    session.take_sent();

    session.request_close();
    session.answer("Save and close");

    assert!(
        !session.sent.close,
        "the window closed over a chart that was not written"
    );
    assert!(session.carries_mark(), "the failed write cleared the mark");
    let said = session
        .banner(CHART_BANNER)
        .unwrap_or_else(|| panic!("no banner says why: {:?}", session.banners()));
    assert!(
        said.contains("dashboards"),
        "the banner does not say where the write failed: {said:?}"
    );
    assert!(!session.chart_file().exists());
    assert_eq!(
        session.app.open_overlay(),
        None,
        "the question stayed over the banner"
    );

    std::fs::set_permissions(&dashboards, std::fs::Permissions::from_mode(0o755))
        .expect("dashboards/ is made writable again");
    session.take_sent();
    session.request_close();
    assert_eq!(
        session.app.open_overlay(),
        Some(QUESTION),
        "the window did not ask again"
    );
    session.answer("Save and close");
    assert!(
        session.app.front_door_is_live(),
        "the mended save did not go to the door"
    );
    assert!(session.chart_file().exists());
}

/// **AC7, the Protocol's write refused.** The data file's folder refuses
/// `arcform.yaml`: the window stays open with the Protocol's banner.
#[cfg(unix)]
#[test]
fn a_save_whose_protocol_write_fails_keeps_the_window_open_and_says_why() {
    use std::os::unix::fs::PermissionsExt;

    let mut session = Session::saved_and_marked("ac7-protocol");
    std::fs::remove_file(session.arcform_file()).expect("remove arcform.yaml so Save rewrites it");
    let _restore = Restore(session.folder.clone());
    std::fs::set_permissions(&session.folder, std::fs::Permissions::from_mode(0o555))
        .expect("the folder is made read-only");
    if std::fs::write(session.folder.join(".probe"), "").is_ok() {
        let _ = std::fs::remove_file(session.folder.join(".probe"));
        eprintln!("this process ignores directory permissions; the write cannot be refused");
        return;
    }
    session.take_sent();

    session.request_close();
    session.answer("Save and close");

    assert!(
        !session.sent.close,
        "the window closed over an unwritten Protocol"
    );
    assert!(session.carries_mark());
    assert!(
        session.banner(PROTOCOL_BANNER).is_some(),
        "no banner says the Protocol was not saved: {:?}",
        session.banners()
    );
}

/// **AC7, a window with no Protocol to write into.** A chart spec opened
/// directly has no folder for a Save to write beside, and the Save verb does
/// nothing there. Choosing save must not close over an edit nothing kept: the
/// window stays open and the banner says there is no Protocol.
#[test]
fn a_save_in_a_window_with_no_protocol_keeps_it_open_and_says_why() {
    let spec = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/rect-bin-count-grouped-shares.yaml");
    let boot = Boot::open(
        spec.to_str().expect("utf-8 example path"),
        brightfield_protocol::layout::Flow::Vertical,
        None,
    )
    .expect("the example opens");
    let mut session = Session {
        app: MeridianApp::headless(boot, Mode::Light),
        ctx: egui::Context::default(),
        screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
        folder: PathBuf::new(),
        sent: Sent::default(),
        _root: TempDir::new("ac7-no-protocol"),
    };
    session.settle();
    session.y_log_first_plot();
    assert!(session.carries_mark());
    assert!(!session.app.has_protocol_to_save());
    session.take_sent();

    session.request_close();
    assert_eq!(session.app.open_overlay(), Some(QUESTION));
    session.answer("Save and close");

    assert!(
        !session.sent.close,
        "the window closed over an edit nothing kept"
    );
    assert!(session.carries_mark());
    let said = session
        .banner(CHART_BANNER)
        .unwrap_or_else(|| panic!("no banner says why: {:?}", session.banners()));
    assert!(said.contains("Protocol"), "the banner is {said:?}");
}

impl Session {
    /// Write `yScale: log` onto the first plot of a chart-spec window.
    fn y_log_first_plot(&mut self) {
        assert!(self
            .app
            .chart_doc_mut()
            .set_plot_scale(0, PlotAxis::Y, ScaleType::Log));
        self.settle();
    }
}

//! **Changing the map's colour column leaves the window drawing.**
//!
//! A column put on a channel from the shelf draws the hero from a page loaded
//! again: a DuckDB session opened over the chart's data and every mark run. Over
//! a file of some thousands of rows that load held the window's thread for each
//! column the list's cursor moved onto, long enough for macOS to show the wait
//! cursor. A window that loads the shelf's pages on a worker, as the one `main`
//! builds does, draws the page it has until the new one lands.
//!
//! The fixture is a table shaped like a year of earthquakes: 14,132 rows with a
//! coordinate pair, so the generated dashboard's hero is a point map of every
//! row. Every assertion reads what the window's frames drew: the hero's
//! composition, the window title, or the chart file a Save wrote.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use crate::support::harness::key_down;
use brightfield_render::channel::Channel;
use brightfield_shell::app::CHART;
use brightfield_shell::data_grid::DATA;
use brightfield_shell::design::Mode;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp, UNSAVED_MARK};
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::PaneKey;

/// The rows the map draws: the count the slow colour change was seen on.
const ROWS: usize = 14_132;
const FILE: &str = "earthquakes.csv";
const MAG: &str = "mag";
const DEPTH: &str = "depth";
const NET: &str = "net";

/// The most frames a test draws waiting for a page to land, at a few
/// milliseconds a frame: far longer than any load of this table takes.
const FRAME_LIMIT: usize = 20_000;

/// A directory of this test's own, removed when the test ends.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-shelf-page-worker-{name}-{}-{}",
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

/// The table: a coordinate pair spread over the globe, two measures and a
/// category, each row its own values.
fn csv() -> String {
    let mut out = format!("longitude,latitude,{DEPTH},{MAG},{NET}\n");
    let nets = ["us", "ak", "nc", "ci", "hv"];
    for row in 0..ROWS {
        let r = row as f64;
        let lon = -180.0 + (r * 7.31) % 360.0;
        let lat = -60.0 + (r * 3.17) % 130.0;
        let depth = (r * 1.93) % 660.0;
        let mag = 4.5 + (r * 0.37) % 3.5;
        let _ = writeln!(
            out,
            "{lon:.4},{lat:.4},{depth:.3},{mag:.1},{}",
            nets[row % nets.len()]
        );
    }
    out
}

/// What the frames drawn while a page loaded measured.
struct Driven {
    /// Frames drawn with the page still loading.
    frames: usize,
    /// The longest frame from the key that asked for the page to its landing.
    longest: Duration,
    /// From the key that asked for the page to the frame it was drawn on.
    whole: Duration,
}

/// One headless window over the table, its shelf loading pages on a worker as
/// the window `main` builds does, the hero's pane focused.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    folder: std::path::PathBuf,
    /// Held last, so the folder outlives the window.
    _root: TempDir,
}

impl Window {
    fn open(name: &str) -> Self {
        let root = TempDir::new(name);
        let folder = root.0.join("data");
        std::fs::create_dir_all(&folder).expect("the data file's folder");
        let data = folder.join(FILE);
        std::fs::write(&data, csv()).expect("the table writes");
        let boot = Boot::data_file(data.to_str().expect("utf-8 path")).expect("the table opens");
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .loading_shelf_pages_on_a_worker();
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)),
            folder,
            _root: root,
        };
        win.settle();
        if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
            win.app.open_queue().ask_verb("show-chart");
            win.settle();
        }
        if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            win.app.open_queue().ask_verb("cycle-spine-width");
            win.settle();
        }
        assert!(
            win.app.focus_pane(PaneKey::new(CHART)),
            "the dashboard's pane takes focus"
        );
        win.settle();
        assert!(
            win.hero_is_a_map(),
            "fixture check: the generated hero is not the point map"
        );
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    /// Press a letter as a keyboard brings it: the key, then its text.
    fn letter_events(key: egui::Key, text: &str) -> Vec<egui::Event> {
        vec![key_down(key), egui::Event::Text(text.to_owned())]
    }

    fn type_letter(&mut self, key: egui::Key, text: &str) {
        self.run(Self::letter_events(key, text));
        self.run(Vec::new());
    }

    /// Whether a shelf page is loading on the worker.
    fn loading(&self) -> bool {
        self.app.chart_doc().shelf_page_loading()
    }

    /// Draw frames, each timed, until no page is loading.
    fn drive_until_landed(&mut self, began: Instant, first: Duration) -> Driven {
        let mut driven = Driven {
            frames: 0,
            longest: first,
            whole: Duration::ZERO,
        };
        while self.loading() {
            assert!(
                driven.frames < FRAME_LIMIT,
                "the page did not land in {FRAME_LIMIT} frames"
            );
            std::thread::sleep(Duration::from_millis(2));
            let t = Instant::now();
            self.run(Vec::new());
            driven.longest = driven.longest.max(t.elapsed());
            driven.frames += 1;
        }
        driven.whole = began.elapsed();
        driven
    }

    /// Press `events` on one timed frame, and draw frames until the page it
    /// asked for lands.
    fn press_and_drive(&mut self, events: Vec<egui::Event>) -> Driven {
        let began = Instant::now();
        self.run(events);
        let first = began.elapsed();
        self.drive_until_landed(began, first)
    }

    /// The column under the open list's cursor.
    fn cursor(&self) -> Option<String> {
        self.app
            .protocol_model()
            .column_list()
            .and_then(|l| l.cursor().map(str::to_owned))
    }

    /// The column the open list marks as its channel's.
    fn held(&self) -> Option<String> {
        self.app
            .protocol_model()
            .column_list()
            .and_then(|l| l.held_name().map(str::to_owned))
    }

    /// Keep the column after the cursor while its page loads (`j` and `Enter`
    /// on one frame), then open colour's list again with `c` before it lands.
    /// Returns where a list of colour opened before the keep.
    fn keep_then_reopen(&mut self, column: &str) -> Option<String> {
        self.open_colour_list();
        let opened_on = self.cursor();
        self.walk_to_before(column);
        let mut events = Self::letter_events(egui::Key::J, "j");
        events.push(key_down(egui::Key::Enter));
        self.run(events);
        assert!(self.loading(), "the page was not loading when it was kept");
        self.type_letter(egui::Key::C, "c");
        assert!(
            self.loading(),
            "fixture check: the kept page landed before colour's list was opened again"
        );
        assert!(
            self.app.protocol_model().column_list().is_some(),
            "`c` did not open colour's list again"
        );
        assert_eq!(
            self.cursor(),
            opened_on,
            "fixture check: the list opened while the page loaded does not read the page drawn"
        );
        opened_on
    }

    /// Move the open list's cursor down by `j` to the row before `column`,
    /// letting each page land, so the next `j` is the one onto `column`.
    fn walk_to_before(&mut self, column: &str) {
        for _ in 0..12 {
            if self.next_is(column) {
                return;
            }
            self.type_letter(egui::Key::J, "j");
            self.drive_until_landed(Instant::now(), Duration::ZERO);
        }
        panic!(
            "the list's cursor did not reach the row before {column}: it is on {:?}",
            self.cursor()
        );
    }

    /// Whether the row under the cursor's next `j` is `column`.
    fn next_is(&self, column: &str) -> bool {
        let Some(list) = self.app.protocol_model().column_list() else {
            return false;
        };
        let rows = list.display();
        let at = list
            .cursor()
            .and_then(|c| rows.iter().position(|r| *r == c));
        at.and_then(|i| rows.get(i + 1)).copied() == Some(column)
    }

    /// The column the hero's top layer draws on `channel`.
    fn hero_column(&self, channel: Channel) -> Option<String> {
        self.app
            .chart_doc()
            .composed
            .plots
            .first()
            .expect("the page composed its hero")
            .hover
            .as_ref()
            .and_then(|layer| layer.column(channel).map(str::to_owned))
    }

    fn hero_is_a_map(&self) -> bool {
        self.app
            .chart_doc()
            .composed
            .plots
            .first()
            .expect("the page composed its hero")
            .scales
            .projection()
            .is_some()
    }

    /// `e`, then `c`: colour's list open on the hero.
    fn open_colour_list(&mut self) {
        self.type_letter(egui::Key::E, "e");
        self.type_letter(egui::Key::C, "c");
        assert!(
            self.app.protocol_model().column_list().is_some(),
            "`c` did not open colour's list"
        );
    }
}

/// **A column moved onto and kept on the map's colour draws without one frame
/// held for its load.**
///
/// The cursor's `j` onto the column asks for its page, and `Enter` on the next
/// frame keeps it. Frames go by while the page loads, which a load taken inside
/// the key's frame cannot produce: it returns with the page already drawn. And
/// the longest of the frames from the key to the page drawn is held under the
/// whole change, which is the one frame a load on the window's thread would
/// have drawn. Once it lands the map wears the column and the window is marked
/// unsaved.
///
/// Watched redden, one mutation: the window built without
/// `loading_shelf_pages_on_a_worker`, so the page loads inside the key's frame:
/// no frame is drawn with it loading.
#[test]
fn a_colour_column_changed_on_the_map_draws_frames_while_its_page_loads() {
    let mut win = Window::open("frames");
    win.open_colour_list();
    win.walk_to_before(MAG);

    let driven = win.press_and_drive(Window::letter_events(egui::Key::J, "j"));
    assert_eq!(
        win.cursor().as_deref(),
        Some(MAG),
        "`j` did not move onto mag"
    );
    assert!(
        driven.frames > 1,
        "only {} frame(s) were drawn while the colour's page loaded",
        driven.frames
    );
    assert!(
        driven.longest < driven.whole,
        "a frame took {:?} of a colour change that took {:?}",
        driven.longest,
        driven.whole
    );
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(MAG),
        "the page that landed does not draw mag on colour"
    );

    win.run(vec![key_down(egui::Key::Enter)]);
    win.drive_until_landed(Instant::now(), Duration::ZERO);
    win.settle();
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(MAG),
        "Enter did not keep mag on colour"
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "a kept colour did not mark the window unsaved"
    );
}

/// **A column kept before its page lands is kept when it does**: `j` onto the
/// column and `Enter` on the same frame, so the keep is asked for while the page
/// loads. The window is marked unsaved at once, since an edit is under way, and
/// once the page lands the map wears the column.
#[test]
fn a_colour_kept_while_its_page_loads_is_kept_when_it_lands() {
    let mut win = Window::open("keep");
    win.open_colour_list();
    win.walk_to_before(DEPTH);

    let mut events = Window::letter_events(egui::Key::J, "j");
    events.push(key_down(egui::Key::Enter));
    let began = Instant::now();
    win.run(events);
    assert!(
        win.loading(),
        "the page was not loading on the frame the column was kept"
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "a column kept while its page loads did not mark the window unsaved"
    );
    win.drive_until_landed(began, Duration::ZERO);
    win.settle();
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(DEPTH),
        "the column kept while its page loaded is not drawn on colour"
    );
}

/// **A Save asked for while a kept column's page loads writes the column**: the
/// Save waits for the page rather than writing the chart without it.
#[test]
fn a_save_while_a_kept_columns_page_loads_writes_the_column() {
    let mut win = Window::open("save");
    win.open_colour_list();
    win.walk_to_before(NET);

    let mut events = Window::letter_events(egui::Key::J, "j");
    events.push(key_down(egui::Key::Enter));
    win.run(events);
    assert!(
        win.loading(),
        "the page was not loading on the frame the column was kept"
    );
    let ctx = win.ctx.clone();
    let saved = win
        .app
        .save_protocol(&ctx)
        .expect("a data file's window has a Protocol to save")
        .expect("the Protocol saves");
    let text = std::fs::read_to_string(&saved)
        .ok()
        .filter(|t| t.contains("fill"))
        .or_else(|| {
            // The path Save returns is the Protocol's; the chart's file is under it.
            walk_yaml(&win.folder)
                .into_iter()
                .find(|t| t.contains("fill"))
        })
        .unwrap_or_default();
    assert!(
        text.contains(&format!("fill: {NET}")),
        "the Save did not write net on the map's colour:\n{text}"
    );
}

/// The text of every YAML file under `dir`.
fn walk_yaml(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk_yaml(&path));
        } else if path.extension().is_some_and(|e| e == "yaml") {
            if let Ok(text) = std::fs::read_to_string(&path) {
                out.push(text);
            }
        }
    }
    out
}

/// **A column kept while its page loads survives the keys leaving the hero.**
/// With the hero's pane no longer focused the window lets go of the shelf on
/// every frame, backing out of any preview; a keep is an edit made, not a
/// preview, so it still lands and draws.
#[test]
fn a_colour_kept_while_its_page_loads_survives_the_keys_leaving_the_hero() {
    let mut win = Window::open("leave");
    win.open_colour_list();
    win.walk_to_before(DEPTH);

    let mut events = Window::letter_events(egui::Key::J, "j");
    events.push(key_down(egui::Key::Enter));
    let began = Instant::now();
    win.run(events);
    assert!(win.loading(), "the page was not loading when it was kept");
    assert!(
        win.app.focus_pane(PaneKey::new(DATA)),
        "the grid's pane takes focus"
    );
    win.drive_until_landed(began, Duration::ZERO);
    win.settle();
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(DEPTH),
        "the column kept before the keys left the hero is not drawn on colour"
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the kept column's edit was lost when the keys left the hero"
    );
}

/// **A column kept while its page loads, then another channel's list opened
/// and a column kept there, leaves both on the map.** The second column is
/// put on the spec the first was kept onto, not on the one before it.
#[test]
fn a_second_channel_changed_before_the_first_keep_lands_keeps_both() {
    let mut win = Window::open("both");
    win.open_colour_list();
    win.walk_to_before(MAG);

    let mut events = Window::letter_events(egui::Key::J, "j");
    events.push(key_down(egui::Key::Enter));
    win.run(events);
    assert!(win.loading(), "the page was not loading when it was kept");

    win.type_letter(egui::Key::Y, "y");
    let mut events = Window::letter_events(egui::Key::J, "j");
    events.push(key_down(egui::Key::Enter));
    win.run(events);
    win.drive_until_landed(Instant::now(), Duration::ZERO);
    win.settle();

    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(MAG),
        "the colour kept first is not drawn once y was changed after it"
    );
    let y = win.hero_column(Channel::Y);
    assert!(
        y.as_deref().is_some_and(|c| c != "latitude"),
        "the column kept on y is not drawn: y reads {y:?}"
    );
}

/// **A column asked for again while its kept page loads is not waited for.** A
/// chip clicked while its page loads is kept, and the pointer still on the chip
/// asks for the same column on the next frame; that request returns with the
/// page still loading, and the column is kept once it lands.
#[test]
fn a_column_asked_for_again_while_its_kept_page_loads_does_not_wait() {
    let mut win = Window::open("again");
    win.open_colour_list();
    win.walk_to_before(DEPTH);

    let mut events = Window::letter_events(egui::Key::J, "j");
    events.push(key_down(egui::Key::Enter));
    let began = Instant::now();
    win.run(events);
    assert!(win.loading(), "the page was not loading when it was kept");

    // No table is handed over: a request for the column already loading
    // returns before the table is read. One that waited would land the keep
    // first, and the page would no longer be loading.
    win.app
        .chart_doc_mut()
        .preview_shelf_column(0, ShelfChannel::Colour, DEPTH, &[]);
    assert!(
        win.loading(),
        "asking for the column again waited for its kept page to land"
    );

    win.drive_until_landed(began, Duration::ZERO);
    win.settle();
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(DEPTH),
        "the column kept is not drawn on colour"
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the kept column did not mark the window unsaved"
    );
}

/// **Columns passed while a page loads are not each loaded.** Four `j`s on four
/// frames, the first page still loading under the last: the page under way runs
/// to its end and the last column's page loads next, and the two between are
/// never loaded. The map then wears the column the cursor stopped on.
#[test]
fn columns_passed_while_a_page_loads_load_only_the_last() {
    let mut win = Window::open("burst");
    win.open_colour_list();
    let before = win.app.chart_doc().shelf_pages_begun();

    for _ in 0..4 {
        win.run(Window::letter_events(egui::Key::J, "j"));
    }
    // At most one: the worker may not yet have taken the first request.
    assert!(
        win.app.chart_doc().shelf_pages_begun() - before <= 1,
        "fixture check: a second load began before the fourth `j`, so the first had landed"
    );
    let stopped_on = win.cursor().expect("the list has a cursor");
    win.drive_until_landed(Instant::now(), Duration::ZERO);
    win.settle();

    let loads = win.app.chart_doc().shelf_pages_begun() - before;
    assert!(
        loads <= 2,
        "four columns passed while a page loaded began {loads} loads"
    );
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(stopped_on.as_str()),
        "the map does not wear the column the cursor stopped on"
    );
}

/// **A column kept while its page loads survives the window resizing.** The
/// pane writes its new size into the page's spec as it reflows; the kept page
/// still lands, drawn at the new size.
#[test]
fn a_colour_kept_while_its_page_loads_survives_a_resize() {
    let mut win = Window::open("resize");
    win.open_colour_list();
    win.walk_to_before(MAG);

    let mut events = Window::letter_events(egui::Key::J, "j");
    events.push(key_down(egui::Key::Enter));
    let began = Instant::now();
    win.run(events);
    assert!(win.loading(), "the page was not loading when it was kept");
    let before = win.app.composed_plot_rects()[0];
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 760.0));
    win.settle();
    assert!(
        win.loading(),
        "fixture check: the page landed before the resize was drawn"
    );
    win.drive_until_landed(began, Duration::ZERO);
    win.settle();

    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(MAG),
        "the column kept before the resize is not drawn on colour"
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the kept column's edit was lost when the window resized"
    );
    assert_ne!(
        win.app.composed_plot_rects()[0],
        before,
        "fixture check: the resize did not move the hero"
    );
}

/// **A list opened while a kept column's page loads reads the kept column once
/// it lands.** `j` onto the column and `Enter` on the same frame keep it while
/// its page loads, and `c` opens colour's list again before it lands: the list
/// reads the page drawn, which does not yet wear the column. When the page
/// lands the list is rebound to it, so its cursor rests on the column kept.
///
/// Watched redden, one mutation: the window's frame head not rebinding the
/// shelf when a kept page lands, which leaves the cursor on the column before.
#[test]
fn a_list_opened_while_a_kept_columns_page_loads_reads_it_once_it_lands() {
    let mut win = Window::open("reopen");
    let began = Instant::now();
    win.keep_then_reopen(DEPTH);

    win.drive_until_landed(began, Duration::ZERO);
    win.settle();
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(DEPTH),
        "fixture check: the column kept is not drawn on colour"
    );
    assert_eq!(
        win.cursor().as_deref(),
        Some(DEPTH),
        "the list opened while the kept page loaded was not rebound when it landed"
    );
}

/// **A Save asked for while a reopened list's kept page loads rebinds the
/// list.** The Save lands the keep without waiting for a frame, and the list
/// still reads the column kept, its cursor on it.
///
/// Watched redden, one mutation: `settle_shelf_keep` not recording the keep it
/// lands, which leaves the list on the column before.
#[test]
fn a_save_while_a_reopened_lists_kept_page_loads_rebinds_the_list() {
    let mut win = Window::open("reopen-save");
    win.keep_then_reopen(NET);
    let ctx = win.ctx.clone();
    win.app
        .save_protocol(&ctx)
        .expect("a data file's window has a Protocol to save")
        .expect("the Protocol saves");
    assert!(
        !win.loading(),
        "fixture check: the Save did not land the keep"
    );
    win.run(Vec::new());
    assert_eq!(
        win.held().as_deref(),
        Some(NET),
        "the list does not hold the column the Save kept"
    );
    assert_eq!(
        win.cursor().as_deref(),
        Some(NET),
        "the list's cursor is not on the column the Save kept"
    );
}

/// **A column previewed over a kept page still loading leaves the cursor on
/// the preview.** `j` in the reopened list asks for another column, which
/// lands the keep first; the list then holds the column kept and its cursor
/// stays where `j` put it.
///
/// Watched redden, one mutation: the rebind after the keep moving the cursor
/// back to the column kept.
#[test]
fn a_column_previewed_over_a_kept_page_keeps_the_cursor_on_the_preview() {
    let mut win = Window::open("reopen-preview");
    win.keep_then_reopen(DEPTH);
    win.type_letter(egui::Key::J, "j");
    let moved_to = win.cursor().expect("the list has a cursor");
    win.drive_until_landed(Instant::now(), Duration::ZERO);
    win.settle();
    assert_ne!(
        moved_to, DEPTH,
        "fixture check: `j` moved onto the column kept"
    );
    assert_eq!(
        win.cursor().as_deref(),
        Some(moved_to.as_str()),
        "the rebind after the keep moved the cursor off the column previewed"
    );
    assert_eq!(
        win.held().as_deref(),
        Some(DEPTH),
        "the list does not hold the column kept under the preview"
    );
}

/// **A preview that lands before the keep under it is rebound leaves the list
/// holding the column kept.** `j` in the reopened list lands the keep and asks
/// for another column's page; that page lands before the next frame's head
/// rebinds the shelf, so the page on screen is the preview's. The list still
/// holds the column kept, read from the page the preview replaced, and its
/// cursor stays on the preview.
///
/// Watched redden, one mutation: the rebind reading the page drawn in place of
/// the kept page, which marks the previewed column as held.
#[test]
fn a_preview_landing_before_the_rebind_leaves_the_kept_column_held() {
    let mut win = Window::open("reopen-preview-lands");
    win.keep_then_reopen(DEPTH);
    win.run(Window::letter_events(egui::Key::J, "j"));
    let moved_to = win.cursor().expect("the list has a cursor");
    assert_ne!(
        moved_to, DEPTH,
        "fixture check: `j` moved onto the column kept"
    );
    assert!(
        win.app.chart_doc().shelf_keep_landed(),
        "fixture check: the preview did not land the keep under it"
    );
    // Land the preview's page outside a frame, as a worker that finishes
    // before the next frame's head would.
    let mut frames = 0;
    while !win.app.chart_doc_mut().poll_shelf_load() {
        frames += 1;
        assert!(frames < FRAME_LIMIT, "the preview's page did not land");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(moved_to.as_str()),
        "fixture check: the page on screen is not the preview's"
    );
    win.run(Vec::new());
    assert_eq!(
        win.held().as_deref(),
        Some(DEPTH),
        "the list holds the previewed column, not the column kept"
    );
    assert_eq!(
        win.cursor().as_deref(),
        Some(moved_to.as_str()),
        "the rebind moved the cursor off the column previewed"
    );
}

/// **A mark moved onto over a kept page still loading keeps the mark list's
/// cursor on that mark.** `j` on the mark cell's list asks for the next mark,
/// which lands the keep first whether or not the mark can be drawn. The mark
/// list hands its cursor to the mark the plot holds whenever its marks are
/// set; a keep rebound after the reader moved sets them without that.
///
/// Watched redden, one mutation: `ColumnList::rehold` leaving a moved cursor
/// where setting the marks put it, on the mark held.
#[test]
fn a_mark_previewed_over_a_kept_page_keeps_the_cursor_on_the_mark() {
    let mut win = Window::open("reopen-mark");
    win.open_colour_list();
    win.walk_to_before(DEPTH);
    let mut events = Window::letter_events(egui::Key::J, "j");
    events.push(key_down(egui::Key::Enter));
    win.run(events);
    assert!(win.loading(), "the page was not loading when it was kept");
    win.type_letter(egui::Key::M, "m");
    assert!(
        win.loading(),
        "fixture check: the kept page landed before the mark list opened"
    );
    let held_mark = win.held().expect("the mark list holds the plot's mark");
    win.type_letter(egui::Key::J, "j");
    let moved_to = win.cursor().expect("the mark list has a cursor");
    assert_ne!(
        moved_to, held_mark,
        "fixture check: `j` did not move off the mark held"
    );
    win.drive_until_landed(Instant::now(), Duration::ZERO);
    win.settle();
    assert_eq!(
        win.hero_column(Channel::Fill).as_deref(),
        Some(DEPTH),
        "fixture check: the column kept is not on the kept page"
    );
    assert_eq!(
        win.cursor().as_deref(),
        Some(moved_to.as_str()),
        "the rebind after the keep moved the mark list's cursor off the mark moved onto"
    );
}

/// **An axis-row edit in worker mode draws frames while loading, lands its
/// label, and settles cleanly on Save.**
#[test]
fn an_axis_row_edit_draws_frames_while_loading_and_saves_cleanly() {
    use brightfield_shell::shelf::{RowEdit, SettingValue, TITLE_ROW};

    let mut win = Window::open("axis-row-worker");
    let began = Instant::now();
    let accepted = win.app.chart_doc_mut().set_axis_row(
        0,
        &RowEdit {
            channel: ShelfChannel::X,
            row: TITLE_ROW,
            value: SettingValue::Text("Longitude (deg)".to_string()),
        },
    );
    let first = began.elapsed();
    assert!(accepted, "set_axis_row must accept the title edit");
    assert!(
        win.loading(),
        "set_axis_row must load off the main thread when worker mode is enabled"
    );
    assert!(
        win.app.chart_doc().has_unsaved_edit(),
        "worker-backed set_axis_row marks the document unsaved immediately"
    );

    let driven = win.drive_until_landed(began, first);
    assert!(
        driven.frames >= 1,
        "frames must run while the axis-row page loads on the worker"
    );
    assert!(
        driven.longest < driven.whole,
        "longest frame ({:?}) must stay below whole edit time ({:?})",
        driven.longest,
        driven.whole
    );
    win.settle();
    let spec = win
        .app
        .chart_doc()
        .live_dashboard()
        .expect("live dashboard")
        .spec();
    let hero_path = &win.app.chart_doc().composed.plots[0].path;
    let plot = brightfield_spec::edit::plot_at_path(spec, hero_path).expect("hero plot");
    assert_eq!(
        plot.attributes.get("xLabel"),
        Some(&brightfield_spec::ast::SpecValue::String(
            "Longitude (deg)".to_string()
        )),
        "landed axis-row edit must update xLabel on the live spec"
    );

    // A second axis-row edit saved immediately while loading must settle and
    // persist the new title to disk.
    let second = win.app.chart_doc_mut().set_axis_row(
        0,
        &RowEdit {
            channel: ShelfChannel::X,
            row: TITLE_ROW,
            value: SettingValue::Text("Saved Longitude".to_string()),
        },
    );
    assert!(second);
    assert!(
        win.loading(),
        "second axis-row edit must queue onto the worker"
    );
    let ctx = win.ctx.clone();
    let saved = win
        .app
        .save_protocol(&ctx)
        .expect("a data file's window has a Protocol to save")
        .expect("the Protocol saves");
    let text = std::fs::read_to_string(&saved)
        .ok()
        .filter(|t| t.contains("Saved Longitude"))
        .or_else(|| {
            walk_yaml(&win.folder)
                .into_iter()
                .find(|t| t.contains("Saved Longitude"))
        })
        .unwrap_or_default();
    assert!(
        text.contains("Saved Longitude"),
        "Save while an axis-row edit is loading must settle and write the new title:\n{text}"
    );
}

/// **Pressing `l` twice rapidly on a settings row in worker mode reflects each
/// step immediately in the open settings list and lands two steps ahead**,
/// rather than losing the second step against a stale list rebind.
#[test]
fn two_rapid_axis_row_steps_in_worker_mode_advance_two_steps() {
    let mut win = Window::open("axis-row-rapid-steps");
    // Open x cell, switch to Settings tab, and walk to a steppable row (`format` or `grid` or `ticks`).
    win.type_letter(egui::Key::E, "e");
    win.type_letter(egui::Key::X, "x");
    win.run(vec![key_down(egui::Key::Tab)]);
    win.run(Vec::new());
    // Find the `format` row (which has multiple discrete presets to step through).
    for _ in 0..12 {
        let on_format = win
            .app
            .protocol_model()
            .column_list()
            .and_then(|l| l.setting_cursor())
            .is_some_and(|r| r.name == brightfield_shell::shelf::FORMAT_ROW);
        if on_format {
            break;
        }
        win.type_letter(egui::Key::J, "j");
    }
    let initial_row = win
        .app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor())
        .expect("cursor on format row");
    assert_eq!(
        initial_row.name,
        brightfield_shell::shelf::FORMAT_ROW,
        "walk loop must land on the format row"
    );
    let initial = initial_row.value.clone();

    // First `l` step: worker begins loading and the open list updates immediately.
    win.run(Window::letter_events(egui::Key::L, "l"));
    assert!(
        win.loading(),
        "fixture check: first `l` step should still be loading on the worker"
    );
    let after_first = win
        .app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor())
        .expect("cursor on format row")
        .value
        .clone();
    assert_ne!(
        after_first, initial,
        "first `l` step must update the open settings row immediately before the worker lands"
    );

    // Second `l` step while the first is still loading: stacks onto the pending spec.
    assert!(
        win.loading(),
        "fixture check: first `l` step must still be loading when second `l` is pressed"
    );
    win.run(Window::letter_events(egui::Key::L, "l"));
    let after_second = win
        .app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor())
        .expect("cursor on format row")
        .value
        .clone();
    assert_ne!(
        after_second, after_first,
        "second `l` step must advance past the first step immediately"
    );
    assert_ne!(
        after_second, initial,
        "two `l` steps must not land back on the initial format"
    );

    win.drive_until_landed(Instant::now(), Duration::ZERO);
    win.settle();

    let settled = win
        .app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor())
        .expect("cursor on format row")
        .value
        .clone();
    assert_eq!(
        settled, after_second,
        "settled settings row must match the second step"
    );

    // Undoing once returns to the first step, and undoing a second time
    // returns to the initial value.
    win.run(Window::letter_events(egui::Key::U, "u"));
    win.settle();
    let after_one_undo = win
        .app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor())
        .expect("cursor on format row")
        .value
        .clone();
    assert_eq!(
        after_one_undo, after_first,
        "first undo must step back from step 2 to step 1"
    );

    win.run(Window::letter_events(egui::Key::U, "u"));
    win.settle();
    let after_two_undos = win
        .app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor())
        .expect("cursor on format row")
        .value
        .clone();
    assert_eq!(
        after_two_undos, initial,
        "second undo must step back from step 1 to the initial value"
    );
}

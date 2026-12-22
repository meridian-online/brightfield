//! The status rail, drawn by the window at last — and the file watcher that
//! gives it something true to say.
//!
//! GPU-free throughout: `MeridianApp::headless_with_layout` lays out real
//! frames through `egui::Context::run_ui`, the documents report what they
//! hold without a texture, and the rail records what it drew
//! ([`MeridianApp::rail`]) the way the switcher records where it drew. The
//! external changes are real files with real mtimes, moved with
//! `set_modified` rather than sleeps wherever a sleep is not the thing being
//! tested — the one sleep each test keeps is the poll cadence or the honesty
//! line itself.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::{compose_spec, spec_data_files};
use brightfield_shell::startup::default_layout;
use brightfield_shell::watch::{WatchRole, WATCH_POLL};
use brightfield_shell::window::{Boot, MeridianApp, STATUS_LEAD_ID};
use brightfield_spec::{parse_spec, Format};
use brightfield_workbench::{Activity, ActivityIndicator, HONESTY_LINE_MS};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A directory unique to one test in this process.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("bf-status-rail-{}", std::process::id()))
        .join(test);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// The shipped dashboard example, copied to a temp path the test may write —
/// inline data, so it composes from anywhere and watches only its spec.
fn temp_dashboard(test: &str) -> PathBuf {
    let path = scratch(test).join("spec.yaml");
    fs::write(&path, include_str!("../../../examples/dashboard.yaml")).expect("copy spec");
    path
}

/// Move `path`'s mtime `secs_ago` into the past — a *different* mtime from
/// any the watcher has seen, without sleeping through filesystem timestamp
/// granularity.
fn touch_past(path: &std::path::Path, secs_ago: u64) {
    let f = fs::File::options()
        .write(true)
        .open(path)
        .expect("open for touch");
    f.set_modified(SystemTime::now() - Duration::from_secs(secs_ago))
        .expect("set mtime");
}

/// A window under test: the app and one `egui::Context` for its whole life —
/// the `front_door.rs` harness, for the `front_door.rs` reason.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn open(boot: Boot) -> Self {
        Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
        }
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new()]);
    }

    /// Focus the chart pane the way a person does: press inside it, where
    /// the last frame recorded it.
    fn focus_chart_pane(&mut self) {
        let target = self
            .app
            .chart_doc()
            .viewport
            .expect("a settled frame recorded the chart pane's box");
        let pos = target.center();
        let mut events = vec![egui::Event::PointerMoved(pos)];
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        self.run(vec![events, Vec::new()]);
    }
}

/// The idle rail entry's id — `window::IDLE_STATUS_ID`, not exported, so this
/// is the same literal-id convention `"watch-spec"` already uses below.
const IDLE_STATUS_ID: &str = "chart-idle";

/// A booted window over the dashboard spec at `path`, chart pane focused,
/// rail settled to the idle line and nothing louder.
fn dashboard_window(path: &std::path::Path) -> Window {
    let composed = compose_spec(path.to_str().expect("utf-8 temp path")).expect("compose");
    let mut boot = Boot::charts(composed);
    boot.spec_path = Some(path.to_path_buf());
    let mut w = Window::open(boot);
    w.settle();
    w.focus_chart_pane();
    assert_eq!(
        w.app.rail().drawn,
        vec![STATUS_LEAD_ID, IDLE_STATUS_ID],
        "at rest the status band says where the window is and the idle count — \
         quiet of everything louder is still the default"
    );
    w
}

// ---------------------------------------------------------------------------
// The watcher, through the window
// ---------------------------------------------------------------------------

/// An external edit to the open spec reaches the rail: the watcher sees the
/// mtime move on its own cadence, the chart pane's subject carries the
/// notice, and the window rails it — with no input in between, because a
/// change nobody typed is exactly the change the watcher exists for.
#[test]
fn an_external_spec_change_reaches_the_rail() {
    let path = temp_dashboard("external-spec");
    let mut w = dashboard_window(&path);

    // The external edit. The mtime moves into the past — any value the
    // baseline cannot share.
    touch_past(&path, 100);

    // Let the poll cadence elapse, then one frame: the poll runs at the top
    // of the frame and the rail draws at the bottom of the same one.
    std::thread::sleep(WATCH_POLL + Duration::from_millis(20));
    w.run(vec![Vec::new()]);

    assert!(
        w.app.rail().drawn.contains(&"watch-spec"),
        "the rail says the spec changed; it drew {:?}",
        w.app.rail().drawn
    );
    let entries = w.app.chart_doc().watch.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].text, "spec changed on disk",
        "a fact about a file — not a staleness verdict, which stays the \
         engine's to compute"
    );
}

/// The notice stands across frames until something resolves it — a fact does
/// not expire because the user did not look at it fast enough.
#[test]
fn the_notice_stands_until_resolved() {
    let path = temp_dashboard("standing");
    let mut w = dashboard_window(&path);

    touch_past(&path, 100);
    std::thread::sleep(WATCH_POLL + Duration::from_millis(20));
    w.run(vec![Vec::new()]);
    assert!(w.app.rail().drawn.contains(&"watch-spec"));

    w.settle();
    assert!(
        w.app.rail().drawn.contains(&"watch-spec"),
        "two frames later the fact still stands"
    );
}

// ---------------------------------------------------------------------------
// The indicator, through the window
// ---------------------------------------------------------------------------

/// In-flight work reaches the rail as **one** indicator entry: the pane's
/// typed activity reports are collected, merged, and said once — never
/// railed per-pane beside the merged line.
#[test]
fn activity_reaches_the_rail_as_the_one_indicator() {
    let path = temp_dashboard("activity");
    let mut w = dashboard_window(&path);

    w.app.chart_doc_mut().activity.begin(Activity::EngineQuery);
    std::thread::sleep(Duration::from_millis(
        u64::try_from(HONESTY_LINE_MS).expect("small") + 20,
    ));
    w.run(vec![Vec::new()]);

    let drawn = &w.app.rail().drawn;
    assert!(
        drawn.contains(&ActivityIndicator::ID),
        "the indicator drew; the rail drew {drawn:?}"
    );
    assert!(
        !drawn.contains(&Activity::EngineQuery.id()),
        "the pane's own activity entry is folded into the indicator, not \
         drawn beside it"
    );
    assert!(
        !drawn.contains(&IDLE_STATUS_ID),
        "AC2: live activity takes precedence over the idle line — the two \
         must never draw for the same subject at once; the rail drew \
         {drawn:?}"
    );

    // A second kind joins the same entry rather than adding one.
    w.app.chart_doc_mut().activity.begin(Activity::FileWatch);
    w.run(vec![Vec::new()]);
    let drawn = &w.app.rail().drawn;
    assert_eq!(
        drawn
            .iter()
            .filter(|id| **id == ActivityIndicator::ID)
            .count(),
        1,
        "two kinds of work, one indicator; the rail drew {drawn:?}"
    );

    // Work resolves, the rail falls back to the idle line — quiet of
    // activity, never quiet outright. AC2's "takes precedence" is now
    // proved in both directions in this one test: live activity excludes
    // the idle line (asserted above), and resolved activity restores it
    // (asserted below).
    w.app.chart_doc_mut().activity.end(Activity::EngineQuery);
    w.app.chart_doc_mut().activity.end(Activity::FileWatch);
    w.settle();
    assert_eq!(
        w.app.rail().drawn,
        vec![STATUS_LEAD_ID, IDLE_STATUS_ID],
        "resolved work leaves only the lead and idle lines on the status band"
    );
}

// ---------------------------------------------------------------------------
// The idle line
// ---------------------------------------------------------------------------

/// AC1: an idle window with a chart open still has a rail to read. No
/// activity, no watcher notice, no navigation refusal — the only thing
/// standing between "nothing running" and an empty rail is the idle line.
///
/// This is the test AC4 asks the builder to break on purpose: short-circuit
/// `idle_status_entry` back to always returning `None` (its pre-fix
/// behaviour) and this reddens — see the PR body for the pasted failure.
#[test]
fn an_idle_chart_window_names_what_it_loaded() {
    let path = temp_dashboard("idle-load");
    let w = dashboard_window(&path);
    assert!(
        w.app.rail().drawn.contains(&IDLE_STATUS_ID),
        "an idle window with a chart open should say what it loaded; it drew \
         {:?}",
        w.app.rail().drawn
    );
}

// ---------------------------------------------------------------------------
// Focus scoping — AC6 and AC7
// ---------------------------------------------------------------------------

/// AC6: a status entry declared by a pane is drawn without the user first
/// clicking inside that pane — this test never calls `focus_chart_pane`,
/// only `settle`, and the watcher's own notice still reaches the rail.
///
/// AC7: this checks `app.rail().drawn`, populated by
/// `chrome::status_rail`'s real draw pass through `egui::Context::run_ui`
/// (see the module doc) — not `ChartItem::new().subject(doc).status`, which
/// only proves the entry was *declared*. A window that collected entries from
/// the focused pane only would leave `drawn` without `"watch-spec"` here,
/// because nothing in this test ever focuses a pane.
#[test]
fn a_panes_notice_reaches_the_rail_before_anything_is_focused() {
    let path = temp_dashboard("unfocused-notice");
    let composed = compose_spec(path.to_str().expect("utf-8 temp path")).expect("compose");
    let mut boot = Boot::charts(composed);
    boot.spec_path = Some(path.to_path_buf());
    let mut w = Window::open(boot);
    w.settle(); // no click anywhere — nothing holds focus

    touch_past(&path, 100);
    std::thread::sleep(WATCH_POLL + Duration::from_millis(20));
    w.run(vec![Vec::new()]);

    assert!(
        w.app.rail().drawn.contains(&"watch-spec"),
        "a pane's own notice reaches the rail even though nothing has been \
         clicked; it drew {:?}",
        w.app.rail().drawn
    );
}

// ---------------------------------------------------------------------------
// The watch list
// ---------------------------------------------------------------------------

/// The watcher's data list comes off the spec's own `file:` sources: local
/// paths resolved against the spec's directory, URLs skipped — they are not
/// files an mtime poll can watch.
#[test]
fn the_watch_list_is_the_specs_local_file_sources() {
    let source = "\
data:
  local: { file: rows.csv }
  remote: { file: \"https://example.org/rows.csv\" }
";
    let parsed = parse_spec(source, Format::Yaml).expect("a bare data spec parses");
    let dir = PathBuf::from("/specs/here");
    let files = spec_data_files(&parsed.spec, Some(&dir));
    assert_eq!(files, vec![PathBuf::from("/specs/here/rows.csv")]);
}

/// `path`, spelled **relative to the process's working directory** by climbing
/// out of it with `..` as far as the two share a prefix and no further. Read,
/// never set: `std::env::set_current_dir` is process-wide and this binary's
/// tests run on parallel threads.
fn spelled_from_the_working_directory(path: &std::path::Path) -> PathBuf {
    let cwd = fs::canonicalize(std::env::current_dir().expect("a working directory"))
        .expect("the working directory canonicalizes");
    let target =
        fs::canonicalize(path).unwrap_or_else(|e| panic!("{} canonicalizes: {e}", path.display()));
    let shared = cwd
        .components()
        .zip(target.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = PathBuf::new();
    for _ in cwd.components().skip(shared) {
        out.push("..");
    }
    for part in target.components().skip(shared) {
        out.push(part);
    }
    out
}

/// **A data file opened by a relative path is watched where the first load
/// found it**, and an edit to it reaches the rail as `watch-data`.
///
/// Read back through the watcher `ChartDoc::wire_watch` armed, not through a
/// directory the test hands `spec_data_files` — the test above is that half,
/// and it cannot see which directory the window chose. The window's choice is
/// the one that goes wrong: the document behind a data file is a spec the
/// open GENERATED into a scratch directory, and a watch list resolved against
/// that spec's parent names the relative source underneath the scratch
/// directory, where no file was ever written. The reader then edits the CSV
/// and the chart never says so.
///
/// The copy lives under cargo's per-target scratch directory, beside the
/// working directory's tree, so its relative spelling climbs a couple of
/// levels rather than to `/` — and the test asserts that spelling names no
/// file under the generated spec's directory, since a spelling that happened
/// to reach the same file from both places could not tell the two bases apart.
#[test]
fn a_data_file_opened_by_a_relative_path_is_watched_where_it_was_read() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("status-rail-relative-watch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    let copy = dir.join("housing.csv");
    fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv"),
        &copy,
    )
    .expect("copy the housing fixture");
    let relative = spelled_from_the_working_directory(&copy);
    assert!(
        relative.is_relative() && relative.parent() != Some(std::path::Path::new("")),
        "{} is not a relative spelling from another directory",
        relative.display()
    );

    let boot = Boot::data_file(relative.to_str().expect("utf-8 scratch path"))
        .unwrap_or_else(|e| panic!("open {}: {e}", relative.display()));
    let mut w = Window::open(boot);
    w.settle();

    let generated = w
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("an opened data file carries the spec generated for it");
    let beside_generated = generated
        .parent()
        .expect("the generated spec sits in a directory")
        .join(&relative);
    assert!(
        fs::canonicalize(&beside_generated).ok() != fs::canonicalize(&copy).ok(),
        "{} names the data file from the generated spec's directory too, so \
         this test cannot tell the two bases apart",
        relative.display()
    );

    touch_past(&copy, 100);
    std::thread::sleep(WATCH_POLL + Duration::from_millis(20));
    w.run(vec![Vec::new()]);

    assert!(
        w.app.rail().drawn.contains(&"watch-data"),
        "the data file was edited on disk and the rail did not say so; it drew \
         {:?}",
        w.app.rail().drawn
    );
    let watched: Vec<_> = w
        .app
        .chart_doc()
        .watch
        .changes()
        .iter()
        .filter(|c| c.role == WatchRole::Data)
        .map(|c| c.path.clone())
        .collect();
    assert_eq!(
        watched.len(),
        1,
        "one data file changed, and the watcher reported {watched:?}"
    );
    assert_eq!(
        fs::canonicalize(&watched[0]).ok(),
        fs::canonicalize(&copy).ok(),
        "the watch reported {} and the file the first load read is {}",
        watched[0].display(),
        copy.display()
    );
}

// ---------------------------------------------------------------------------
// The standing status band
// ---------------------------------------------------------------------------

/// Collect every text galley painted inside `region` on one frame, in paint
/// order, with its bounding rect.
fn status_band_galleys(w: &mut Window) -> (egui::Rect, Vec<(egui::Rect, String)>) {
    fn walk(shape: &egui::Shape, out: &mut Vec<(egui::Rect, String)>) {
        match shape {
            egui::Shape::Text(text) => {
                let rect = text.galley.rect.translate(text.pos.to_vec2());
                out.push((rect, text.galley.text().to_owned()));
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    walk(shape, out);
                }
            }
            _ => {}
        }
    }

    let raw = egui::RawInput {
        screen_rect: Some(w.screen),
        ..Default::default()
    };
    let output = w.ctx.run_ui(raw, |ui| w.app.draw(ui));
    let band = w
        .app
        .region_rect(brightfield_workbench::arrangement::STATUS_BAND)
        .expect("the status band drew");
    let mut all = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, &mut all);
    }
    let inside = all
        .into_iter()
        .filter(|(rect, _)| band.contains(rect.center()))
        .collect();
    (band, inside)
}

#[test]
fn the_status_band_always_names_the_node_the_activity_and_the_selection() {
    let csv = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path")).expect("open fixture");
    let mut w = Window::open(boot);
    w.settle();
    w.app.chart_doc_mut().select_column("house_age");
    w.settle();

    let lead = w.app.status_lead();
    assert!(
        lead.contains("california_housing_sample")
            && lead.contains("Grid")
            && lead.contains("column house_age"),
        "status_lead() on a data file's grid must name node, activity and selection; got {lead:?}"
    );
    let (_, galleys) = status_band_galleys(&mut w);
    let texts: Vec<&str> = galleys.iter().map(|(_, t)| t.as_str()).collect();
    assert!(
        texts.contains(&lead.as_str()),
        "the status band did not draw status_lead {lead:?}; drew {texts:?}"
    );

    w.app.open_queue().ask_verb("show-chart");
    w.settle();
    let lead = w.app.status_lead();
    assert!(
        lead.contains("dashboard")
            && lead.contains("Chart")
            && lead.contains("column house_age"),
        "status_lead() on a data file's dashboard must name node, activity and selection; got {lead:?}"
    );
    let (_, galleys) = status_band_galleys(&mut w);
    let texts: Vec<&str> = galleys.iter().map(|(_, t)| t.as_str()).collect();
    assert!(
        texts.contains(&lead.as_str()),
        "the status band did not draw status_lead {lead:?}; drew {texts:?}"
    );
}

#[test]
fn the_status_bands_right_end_says_the_count_and_whether_the_engine_is_idle() {
    let csv = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path")).expect("open fixture");
    let mut w = Window::open(boot);
    w.settle();

    let (band, galleys) = status_band_galleys(&mut w);
    let right_texts: Vec<&str> = galleys
        .iter()
        .filter(|(rect, _)| rect.center().x > band.center().x)
        .map(|(_, t)| t.as_str())
        .collect();
    assert!(
        right_texts.iter().any(|t| t.contains("240 rows · idle")),
        "at rest the status band's right end says '240 rows · idle'; right={right_texts:?}, all={galleys:?}, band={band:?}, drawn={:?}",
        w.app.rail().drawn
    );

    w.app.chart_doc_mut().activity.begin(Activity::EngineQuery);
    std::thread::sleep(Duration::from_millis(
        u64::try_from(HONESTY_LINE_MS).expect("small") + 20,
    ));
    let (band, galleys) = status_band_galleys(&mut w);
    let right_texts: Vec<&str> = galleys
        .iter()
        .filter(|(rect, _)| rect.center().x > band.center().x)
        .map(|(_, t)| t.as_str())
        .collect();
    assert!(
        right_texts.iter().any(|t| t.contains("working")),
        "while a query runs the status band's right end says 'working'; drew {right_texts:?}"
    );
    assert!(
        !right_texts.iter().any(|t| t.contains("idle")),
        "while working, the status band does not also say 'idle'; drew {right_texts:?}"
    );

    w.app.chart_doc_mut().activity.end(Activity::EngineQuery);
    w.settle();
    let (band, galleys) = status_band_galleys(&mut w);
    let right_texts: Vec<&str> = galleys
        .iter()
        .filter(|(rect, _)| rect.center().x > band.center().x)
        .map(|(_, t)| t.as_str())
        .collect();
    assert!(
        right_texts.iter().any(|t| t.contains("240 rows · idle")),
        "once the query ends the right end returns to '240 rows · idle'; drew {right_texts:?}"
    );
}

#[test]
fn the_graphs_key_grammar_sits_in_the_status_bands_centre() {
    let spec = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/protocol/edgar_gleif/arcform.yaml");
    let inputs = brightfield_shell::protocol::load_protocol_offline(
        spec.to_str().expect("utf-8 fixture path"),
    )
    .expect("load offline protocol");
    let boot = Boot::protocol(inputs, brightfield_protocol::layout::Flow::Vertical, None);
    let mut w = Window::open(boot);
    w.settle();

    let (band, galleys) = status_band_galleys(&mut w);
    let grammar = galleys
        .iter()
        .find(|(_, t)| t.contains("producer·consumer"))
        .unwrap_or_else(|| {
            panic!(
                "the graph's key grammar did not draw in the status band; drew {:?}",
                galleys.iter().map(|(_, t)| t).collect::<Vec<_>>()
            )
        });
    assert!(
        (grammar.0.center().x - band.center().x).abs() < band.width() * 0.2,
        "the key grammar at {:?} is not centred in the status band {band:?}",
        grammar.0
    );
}

#[test]
fn a_grid_view_reports_the_grids_rows_not_a_stale_chart_selection_count() {
    let csv = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path")).expect("open fixture");
    let mut w = Window::open(boot);
    w.settle();

    // Simulate a chart composition whose row count differs from the grid's 240 rows,
    // then switch the canvas to the table's Grid view.
    w.app.chart_doc_mut().composed.rows = Some(brightfield_shell::pipeline::RowCount {
        selected: 17,
        total: 999,
    });
    w.run(vec![
        vec![egui::Event::Key {
            key: egui::Key::G,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                alt: true,
                command: true,
                mac_cmd: true,
                ..Default::default()
            },
        }],
        Vec::new(),
        Vec::new(),
    ]);

    let (band, galleys) = status_band_galleys(&mut w);
    let right_texts: Vec<&str> = galleys
        .iter()
        .filter(|(rect, _)| rect.center().x > band.center().x)
        .map(|(_, t)| t.as_str())
        .collect();
    assert!(
        right_texts.iter().any(|t| t == &"240 rows · idle"),
        "Grid view must show the grid's 240 rows rather than the chart's stale 17 of 999; drew {right_texts:?}"
    );
}

/// The band's figure is of what the canvas shows, at both layouts of a data
/// file. Over the grid it is the grid's rows. Over the generated dashboard,
/// with no row count to lead with, it is the marks of the plots drawn: the
/// page composes its hero alone, and the column tiles it skipped still stand
/// in the composition with their marks.
#[test]
fn the_mark_count_leaves_out_the_tiles_drawn_nowhere() {
    fn right_end(w: &mut Window) -> Vec<String> {
        // The row count is taken away on each frame read, so the band has
        // only the marks to count.
        w.app.chart_doc_mut().composed.rows = None;
        let (band, galleys) = status_band_galleys(w);
        galleys
            .into_iter()
            .filter(|(rect, _)| rect.center().x > band.center().x)
            .map(|(_, t)| t)
            .collect()
    }

    let csv = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/california_housing_sample.csv");
    let boot = Boot::data_file(csv.to_str().expect("utf-8 fixture path")).expect("open fixture");
    let mut w = Window::open(boot);
    w.settle();
    let drew = right_end(&mut w);
    assert!(
        drew.iter().any(|t| t == "240 rows · idle"),
        "over the grid the band counts the grid's rows; drew {drew:?}"
    );

    w.app.open_queue().ask_verb("show-chart");
    w.settle();
    let drew = right_end(&mut w);
    let doc = w.app.chart_doc();
    assert!(
        doc.composed.rows.is_none(),
        "fixture check: the frame read had no row count"
    );
    let (drawn, skipped): (Vec<_>, Vec<_>) = doc
        .composed
        .plots
        .iter()
        .partition(|plot| plot.rect.width > 0.0 && plot.rect.height > 0.0);
    assert!(
        skipped.iter().any(|plot| !plot.marks.is_empty()),
        "fixture check: a tile with marks is drawn nowhere"
    );
    let marks: usize = drawn.iter().map(|plot| plot.marks.len()).sum();
    assert!(marks > 1, "fixture check: the hero drew its marks");
    assert!(
        drew.contains(&format!("{marks} marks · idle")),
        "over the dashboard the band counts the {marks} marks drawn; drew {drew:?}"
    );
}

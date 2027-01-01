//! A start that opens a shipped Protocol writes its folder, runs it with the
//! embedded arc runner when it has not run, and lands on its first panel
//! beside its grid.
//!
//! The Protocol is a small committed fixture (`tests/data/shipped-protocol/`:
//! one bundled CSV, one SQL step, one panel), handed to the window and to
//! `Boot` as a start's own would be. The runs are real: `arc` through the
//! `brightfield-shell` binary cargo built, with its stores in a temp root
//! (`support/agent_protocol.rs`). Nothing here leaves the loopback interface:
//! the start that fetches is pointed at a port with nothing listening, the way
//! `remote_start.rs` points a fetch.

use crate::support::agent_protocol;
use crate::support::shipped_protocol;

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::support::harness::runner;
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::earlier_examples::{folder_hash, SHIPPED_FOLDER_HASHES};
use brightfield_shell::run::{Run, Runner};
use brightfield_shell::run_lock;
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

/// The id the tests take the fixture's start under. Not a shipped start's.
const ID: &str = "shipped-sample";

/// How long a run may take before a test calls it hung.
const PATIENCE: Duration = Duration::from_secs(180);

/// The config directory, and with it the datasets directory, is
/// process-wide: tests take turns with it.
static CONFIG: Mutex<()> = Mutex::new(());

/// Point the datasets directory at a scratch directory of this test's own,
/// emptied first, for as long as the guard is held.
#[must_use = "the directory is only this test's while the guard is held"]
fn datasets_into_scratch(test: &str) -> MutexGuard<'static, ()> {
    let held = CONFIG.lock().unwrap_or_else(PoisonError::into_inner);
    agent_protocol::arc_stores();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("shipped_protocol_start")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch config directory");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &dir);
    held
}

#[cfg(unix)]
/// A runner that can find no DuckDB CLI: the `brightfield-shell` binary
/// started with `ARC_DUCKDB_BIN` unset and an empty directory as its search
/// path.
fn runner_without_duckdb(scratch: &Path) -> Runner {
    use std::os::unix::fs::PermissionsExt;
    let empty = scratch.join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    let script = scratch.join("runner-without-duckdb");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nexec /usr/bin/env -u {} PATH={} {} \"$@\"\n",
            brightfield_shell::run::ENGINE_ENV,
            empty.display(),
            env!("CARGO_BIN_EXE_brightfield-shell")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    Runner::at(script)
}

/// A loopback server that answers every request for `path` with `body`, but
/// holds each answer until the sender it hands back is sent to or dropped:
/// a fetch that stays under way for as long as a test needs it to.
fn held_server(path: &str, body: Vec<u8>) -> (String, std::sync::mpsc::Sender<()>) {
    use std::io::{Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let url = format!(
        "http://{}/{path}",
        listener.local_addr().expect("the address")
    );
    let (release, held) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let mut released = false;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            if !released {
                let _ = held.recv();
                released = true;
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/csv\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            if !request.starts_with(b"HEAD") {
                let _ = stream.write_all(&body);
            }
        }
    });
    (url, release)
}

/// A URL on the loopback interface with nothing listening: a connection to
/// it is refused rather than routed off the machine.
fn nothing_listening(path: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let addr = listener.local_addr().expect("the bound address");
    drop(listener);
    format!("http://{addr}/{path}")
}

fn collect_text(shape: &egui::Shape, out: &mut Vec<(egui::Rect, String)>) {
    match shape {
        egui::Shape::Text(text) => {
            out.push((text.visual_bounding_rect(), text.galley.text().to_owned()))
        }
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

/// A device-free window over the front door, with a runner, and the text
/// its last frame painted.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    texts: Vec<String>,
    /// The same text, with where each was drawn.
    placed: Vec<(egui::Rect, String)>,
}

impl Window {
    fn open(runner: Runner) -> Self {
        Self::over(Boot::empty(), runner)
    }

    /// A window over `boot`, with a runner.
    fn over(boot: Boot, runner: Runner) -> Self {
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner)),
            ctx: egui::Context::default(),
            texts: Vec::new(),
            placed: Vec::new(),
        };
        win.settle();
        win
    }

    fn frame(&mut self) {
        self.input(Vec::new());
    }

    /// One frame that hears `events`.
    fn input(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        self.placed.clear();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut self.placed);
        }
        self.texts = self.placed.iter().map(|(_, t)| t.clone()).collect();
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.frame();
        }
    }

    /// Take the start over `protocol`, and drive frames until its run lands.
    fn take_and_land(&mut self, protocol: &'static starts::ShippedProtocol) {
        let ctx = self.ctx.clone();
        self.app.open_shipped_protocol(&ctx, ID, protocol);
        let deadline = Instant::now() + PATIENCE;
        while self.app.run_outstanding() || self.app.panel_tiles_reloading() {
            assert!(Instant::now() < deadline, "the start's run never landed");
            std::thread::sleep(Duration::from_millis(50));
            self.frame();
        }
        self.settle();
    }

    /// Each raised banner, as its title and body.
    fn banners(&self) -> Vec<String> {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{} {}", n.title, n.body.clone().unwrap_or_default()))
            .collect()
    }
}

/// Whether the Protocol in `dir` has a database on disk.
fn has_database(dir: &Path) -> bool {
    arc::spec::protocol_db_path(dir).is_ok_and(|db| db.is_file())
}

/// **The first click runs the Protocol and lands on its panel beside its
/// grid**, not on the tiles: the folder is written where the start keeps it,
/// the run is under way after the click with the window drawing, and when it
/// lands the first panel is the chart document with the Data pane beside it
/// listing the table its marks read.
#[test]
fn a_shipped_protocol_start_runs_and_lands_on_its_panel_beside_its_grid() {
    let _config = datasets_into_scratch("lands");
    let protocol = shipped_protocol::fixture("shipped-sample", 1);
    let mut win = Window::open(runner());
    let ctx = win.ctx.clone();
    win.app.open_shipped_protocol(&ctx, ID, protocol);
    assert!(
        win.app.run_outstanding(),
        "a Protocol that has not run was not run"
    );
    let dir = starts::protocol_path(protocol);
    assert!(
        dir.join("arcform.yaml").is_file(),
        "the folder was not written"
    );

    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(Instant::now() < deadline, "the run never landed");
        std::thread::sleep(Duration::from_millis(50));
        win.frame();
    }
    win.settle();

    assert!(win.banners().is_empty(), "{:?}", win.banners());
    assert_eq!(
        win.app.panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "the run landed on the tiles rather than on the first panel"
    );
    let panes = win.app.canvas_panes();
    assert!(
        panes.pane("map").is_some() && panes.pane("grid").is_none(),
        "a shipped start should open full-width without the split grid"
    );
    assert!(!win.app.split_is_open());

    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    let panes = win.app.canvas_panes();
    assert!(
        panes.pane("map").is_some() && panes.pane("grid").is_some(),
        "Split did not open the panel beside its grid"
    );
    let drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the grid drew a table");
    assert_eq!(
        (drawn.rows, drawn.columns),
        (12, 3),
        "the grid lists another table"
    );
    assert!(has_database(&dir), "the run made no database");
    assert!(!starts::needs_run(&dir), "a landed run reads as not run");

    // A second click finds the run and opens the panel at once, with no run.
    let mut again = Window::open(runner());
    let ctx = again.ctx.clone();
    again.app.open_shipped_protocol(&ctx, ID, protocol);
    assert!(
        !again.app.run_outstanding(),
        "a Protocol that has run was run again"
    );
    again.settle();
    assert_eq!(again.app.panel_tiles().and_then(|t| t.selected()), Some(0));
}

/// **A boot of a shipped Protocol start opens full-width on its panel**,
/// where a click on its card lands, rather than on the tiles: the route a
/// relaunch that remembers the start takes, and the one its card's
/// thumbnail is drawn through. Split (`⌘\`) opens its grid beside it.
#[test]
fn a_boot_of_a_shipped_protocol_start_opens_on_its_panel_beside_its_grid() {
    let _config = datasets_into_scratch("boot_panel");
    let protocol = shipped_protocol::fixture("shipped-sample", 1);
    let boot = Boot::shipped_protocol(ID, protocol, Flow::Vertical, Some(&runner()))
        .expect("the start boots");
    let mut win = Window::over(boot, runner());
    assert_eq!(
        win.app.panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "the boot opened on the tiles rather than on the first panel"
    );
    let panes = win.app.canvas_panes();
    assert!(
        panes.pane("map").is_some() && panes.pane("grid").is_none(),
        "the boot should open the panel full-width without the split grid"
    );
    assert!(!win.app.split_is_open());

    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    let panes = win.app.canvas_panes();
    assert!(
        panes.pane("map").is_some() && panes.pane("grid").is_some(),
        "Split did not open the panel beside its grid"
    );
    let drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the grid drew a table");
    assert_eq!((drawn.rows, drawn.columns), (12, 3));
}

/// **A changed revision is written afresh**, beside the older folder rather
/// than over it, and its first open runs it rather than reopening the older
/// folder's files or the database the older run made. A second write of the
/// same revision leaves the folder alone.
#[test]
fn a_shipped_protocol_of_a_new_revision_is_written_afresh() {
    let _config = datasets_into_scratch("revision");
    let older = shipped_protocol::fixture("shipped-sample", 1);
    let older_dir = starts::write_protocol(older).expect("the older revision writes");
    Boot::shipped_protocol(ID, older, Flow::Vertical, Some(&runner()))
        .expect("the older revision runs and opens");
    assert!(has_database(&older_dir));

    // The same revision again: the folder, and what its run left, stay.
    let marker = older_dir.join("panels/overview.yaml");
    std::fs::write(&marker, "title: written by an earlier open\n").unwrap();
    assert_eq!(starts::write_protocol(older).unwrap(), older_dir);
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        "title: written by an earlier open\n",
        "a second write of the same revision replaced the folder"
    );

    // A new revision, whose panel says something else.
    let mut files = shipped_protocol::files_of(older);
    for (path, bytes) in &mut files {
        if path == "panels/overview.yaml" {
            let text = String::from_utf8(bytes.clone()).unwrap();
            *bytes = text
                .replace(
                    "Body mass against flipper length",
                    "Revised: mass by flipper",
                )
                .into_bytes();
        }
    }
    let newer = shipped_protocol::shipped("shipped-sample", 2, files);
    let newer_dir = starts::write_protocol(newer).expect("the new revision writes");
    assert_ne!(
        newer_dir, older_dir,
        "the new revision was written over the older one"
    );
    assert!(
        std::fs::read_to_string(newer_dir.join("panels/overview.yaml"))
            .unwrap()
            .contains("Revised: mass by flipper"),
        "the new revision's folder holds the older files"
    );
    assert!(
        starts::needs_run(&newer_dir),
        "the new revision read as run off the older revision's database"
    );
    let boot = Boot::shipped_protocol(ID, newer, Flow::Vertical, Some(&runner()))
        .expect("the new revision runs and opens");
    let panels = boot
        .panels
        .as_ref()
        .expect("the new revision opened on its panels");
    assert!(panels.tiles[0].source.contains("Revised: mass by flipper"));
    assert_ne!(panels.db, arc::spec::protocol_db_path(&older_dir).unwrap());
}

/// Palmer Penguins as it shipped at revision 4, from the committed copy of
/// that folder: an earlier version whose hash is on record.
fn penguins_v4() -> &'static starts::ShippedProtocol {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/earlier-example")
        .join(starts::PALMER_PENGUINS);
    let files = files_under(&dir)
        .into_iter()
        .map(|file| {
            let bytes = std::fs::read(dir.join(&file)).expect("a fixture file");
            (file, bytes)
        })
        .collect();
    shipped_protocol::shipped(starts::PALMER_PENGUINS, 4, files)
}

/// **Clear removes an earlier version that was only opened and run**, with
/// the working database the run made. The current version stays.
#[test]
fn clearing_earlier_examples_removes_one_that_was_opened_and_run_and_its_database() {
    let _config = datasets_into_scratch("earlier_clear");
    let older = penguins_v4();
    let older_dir = starts::write_protocol(older).expect("the older version writes");
    Boot::shipped_protocol(
        starts::PALMER_PENGUINS,
        older,
        Flow::Vertical,
        Some(&runner()),
    )
    .expect("the older version runs and opens");
    let db = arc::spec::protocol_db_path(&older_dir).unwrap();
    assert!(db.is_file(), "the run made no database");

    let current = starts::find(starts::PALMER_PENGUINS)
        .and_then(|start| start.protocol.as_ref())
        .expect("the start ships a Protocol");
    let current_dir = starts::write_protocol(current).expect("the current version writes");

    brightfield_shell::earlier_examples::clear(None).expect("the clear finishes");
    assert!(!older_dir.exists(), "the earlier version is still there");
    assert!(
        !db.exists(),
        "the earlier version's database is still there"
    );
    assert_eq!(
        std::fs::read_dir(older_dir.parent().unwrap())
            .unwrap()
            .count(),
        0,
        "the clear left something beside the folder"
    );
    assert!(
        current_dir.join("arcform.yaml").is_file(),
        "the clear took the current version"
    );
}

/// **Clear keeps an earlier version the analyst changed, has open or is
/// running.** A changed step, an added chart, the window's own folder and one
/// whose run lock is held are each kept.
#[test]
fn clearing_earlier_examples_keeps_one_that_was_changed_or_is_open() {
    let _config = datasets_into_scratch("earlier_kept");
    let dir = starts::write_protocol(penguins_v4()).expect("the older version writes");
    let clear = brightfield_shell::earlier_examples::clear;

    let step = dir.join("models/02_penguins.sql");
    let shipped = std::fs::read_to_string(&step).unwrap();
    std::fs::write(&step, format!("{shipped}-- mine\n")).unwrap();
    clear(None).unwrap();
    assert!(step.is_file(), "a changed step was cleared");
    std::fs::write(&step, shipped).unwrap();

    let chart = dir.join("charts/mine.yaml");
    std::fs::create_dir_all(chart.parent().unwrap()).unwrap();
    std::fs::write(&chart, "title: Mine\n").unwrap();
    clear(None).unwrap();
    assert!(chart.is_file(), "a saved chart was cleared");
    std::fs::remove_file(&chart).unwrap();

    clear(Some(&dir)).unwrap();
    assert!(step.is_file(), "the open Protocol was cleared");

    let running = run_lock::try_take(&dir).expect("no run holds the folder");
    let refused = clear(None).expect_err("a folder a run holds was cleared");
    assert!(refused.contains("another Brightfield"), "{refused}");
    assert!(step.is_file(), "a folder a run holds was cleared");
    drop(running);

    // Each of those was the only thing keeping it.
    clear(None).unwrap();
    assert!(!dir.exists(), "the unchanged folder was kept");
}

/// **No network on the first click of a fetched Protocol start**: the banner
/// names the network and the URL, the window stays up on the door, and the
/// failed run leaves no database, so the next open runs it again rather than
/// reopening what a failed run left.
#[test]
fn a_fetched_protocol_start_with_no_network_raises_a_banner_naming_the_url_and_leaves_nothing_to_reopen(
) {
    let _config = datasets_into_scratch("no_network");
    let url = nothing_listening("measures.csv");
    let protocol = shipped_protocol::fetching_fixture("shipped-fetching", &url);
    assert_eq!(
        starts::fetch_urls(
            std::str::from_utf8(
                protocol
                    .files
                    .iter()
                    .find(|f| f.0 == "arcform.yaml")
                    .unwrap()
                    .1
            )
            .unwrap()
        ),
        vec![url.clone()]
    );
    let mut win = Window::open(runner());
    win.take_and_land(protocol);

    let banners = win.banners();
    assert_eq!(banners.len(), 1, "{banners:?}");
    assert!(banners[0].contains("network"), "{}", banners[0]);
    assert!(banners[0].contains(&url), "{}", banners[0]);
    assert!(
        win.app.front_door_is_live(),
        "the window did not go back to the door over the refusal"
    );
    let dir = starts::protocol_path(protocol);
    assert!(!has_database(&dir), "the failed run left its database");
    assert!(
        starts::needs_run(&dir),
        "the next open would trust what the failed run left"
    );
    assert!(
        !dir.join(shipped_protocol::DATA_FILE).exists(),
        "the failed fetch left a data file"
    );
}

/// **The runner cannot find a DuckDB CLI**: the start fails with a banner that
/// says so, over the door, rather than leaving a Protocol at *not run*.
#[cfg(unix)]
#[test]
fn a_shipped_protocol_start_with_no_duckdb_cli_says_so() {
    let _config = datasets_into_scratch("no_duckdb");
    let scratch = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("shipped_protocol_start")
        .join("no_duckdb");
    let protocol = shipped_protocol::fixture("shipped-sample", 1);
    let mut win = Window::open(runner_without_duckdb(&scratch));
    win.take_and_land(protocol);

    let banners = win.banners();
    assert_eq!(banners.len(), 1, "{banners:?}");
    // arc's own words for an engine the search path cannot find.
    assert!(
        banners[0].contains("engine 'duckdb' not found"),
        "the banner does not say DuckDB could not be found: {}",
        banners[0]
    );
    assert!(
        win.app.front_door_is_live(),
        "the window was left on the tiles"
    );
    assert!(win.app.panel_tiles().is_none());
    assert!(!has_database(&starts::protocol_path(protocol)));
}

/// **A fetched Protocol start boots offline from its stand-in**: `Boot` runs
/// the variant whose `http_fetch` steps are replaced by committed copies to
/// completion, and draws its panels, while the URL's port is closed.
#[test]
fn a_fetched_protocol_start_boots_from_its_stand_in_with_no_network() {
    let _config = datasets_into_scratch("stand_in");
    let url = nothing_listening("measures.csv");
    let protocol = shipped_protocol::fetching_fixture("shipped-fetching", &url);
    let copy = shipped_protocol::fixture_dir().join(shipped_protocol::DATA_FILE);
    let offline = shipped_protocol::stand_in(protocol, &[(url.as_str(), copy.as_path())]);
    let boot = Boot::shipped_protocol(ID, offline, Flow::Vertical, Some(&runner()))
        .expect("the stand-in runs and opens");
    let panels = boot
        .panels
        .as_ref()
        .expect("the stand-in opened on its panels");
    assert_eq!(panels.tiles.len(), 1);
    assert!(panels.tiles[0].outcome.is_ok(), "the panel did not draw");
}

/// **`Boot` of a Protocol whose run fails is an error, not the not-run
/// state**: a thumbnail or a hermetic test that boots it fails by name.
#[test]
fn a_boot_of_a_protocol_whose_run_fails_says_why() {
    let _config = datasets_into_scratch("boot_fails");
    let url = nothing_listening("measures.csv");
    let protocol = shipped_protocol::fetching_fixture("shipped-fetching", &url);
    let Err(e) = Boot::shipped_protocol(ID, protocol, Flow::Vertical, Some(&runner())) else {
        panic!("a Protocol whose fetch could not connect booted");
    };
    assert!(e.contains(&url) && e.contains("network"), "{e}");
    assert!(!has_database(&starts::protocol_path(protocol)));
}

/// The fixture with `step` (a name) and its SQL added as the last step.
fn with_step(dir_name: &str, step: &str, sql: &str) -> &'static starts::ShippedProtocol {
    let mut files = shipped_protocol::files_of(shipped_protocol::fixture(dir_name, 1));
    for (path, bytes) in &mut files {
        if path == "arcform.yaml" {
            let mut text = String::from_utf8(bytes.clone()).unwrap();
            text.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
            *bytes = text.into_bytes();
        }
    }
    files.push((format!("models/{step}.sql"), sql.as_bytes().to_vec()));
    shipped_protocol::shipped(dir_name, 1, files)
}

/// **A folder whose newest run failed is run again from nothing**: its record
/// does not say `success`, so the tables in its database are not a finished run's, and
/// the database is removed rather than reopened.
#[test]
fn a_shipped_protocol_whose_last_run_failed_is_run_again_from_nothing() {
    let _config = datasets_into_scratch("last_run_failed");
    let protocol = with_step(
        "shipped-broken",
        "broken",
        "CREATE OR REPLACE TABLE \"broken\" AS SELECT * FROM no_such_table\n",
    );
    let dir = starts::write_protocol(protocol).expect("the folder writes");
    let out = brightfield_shell::run::arc_with_args(&runner(), &dir, &["run"]);
    assert!(!out.succeeded, "the broken step ran");
    assert!(has_database(&dir), "the failed run made no database");
    let newest = brightfield_shell::run::records_newest_first(&dir, "shipped_sample")
        .next()
        .expect("the failed run wrote a record");
    // arc records a run with one good step and one failed one as partial.
    assert_ne!(
        newest.run.outcome,
        brightfield_protocol::contract::Outcome::Success,
        "the broken step ran, so this test proves nothing"
    );

    assert!(
        starts::needs_run(&dir),
        "a folder whose newest run failed reads as run"
    );
    assert!(
        !has_database(&dir),
        "the failed run's database was kept for the next open"
    );
}

/// **A second click while the first click's run is going lands on the panel**:
/// it does not remove the database that run is writing, and when the run
/// lands the window opens its first panel.
#[test]
fn a_second_click_while_the_run_is_going_lands_on_the_panel() {
    let _config = datasets_into_scratch("second_click");
    // A step slow enough for the second click to come while it runs.
    let protocol = with_step(
        "shipped-slow",
        "slow",
        "CREATE OR REPLACE TABLE \"slow\" AS SELECT sum(i) AS s FROM range(3000000000) t(i)\n",
    );
    let dir = starts::protocol_path(protocol);
    let mut win = Window::open(runner());
    let ctx = win.ctx.clone();
    win.app.open_shipped_protocol(&ctx, ID, protocol);
    assert!(win.app.run_outstanding());
    // Wait, drawing no frame so the run cannot land, until the run has made
    // its database and not yet written its record.
    let deadline = Instant::now() + PATIENCE;
    while !has_database(&dir) {
        assert!(Instant::now() < deadline, "the run never made its database");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        brightfield_shell::run::record_paths_newest_first(&dir).is_empty(),
        "the run finished before the second click, so this test proves nothing"
    );
    win.app.open_shipped_protocol(&ctx, ID, protocol);
    assert!(
        has_database(&dir),
        "the second click removed the database the run is writing"
    );
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(Instant::now() < deadline, "the run never landed");
        std::thread::sleep(Duration::from_millis(50));
        win.frame();
    }
    win.settle();
    assert!(win.banners().is_empty(), "{:?}", win.banners());
    assert_eq!(
        win.app.panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "the run landed somewhere other than the first panel"
    );
}

/// The records of the runs of the Protocol in `dir`.
fn records(dir: &Path) -> Vec<PathBuf> {
    brightfield_shell::run::record_paths_newest_first(dir)
}

/// **A database another process is writing is left alone**: while the folder's
/// run lock is held, neither the look that finds no finished run nor the end of
/// a failed run removes the database, which has no record yet because its run
/// has not finished.
#[test]
fn a_database_another_process_is_writing_is_left_alone() {
    let _config = datasets_into_scratch("database_in_use");
    let dir = starts::write_protocol(shipped_protocol::fixture("shipped-sample", 1))
        .expect("the folder writes");
    let db = arc::spec::protocol_db_path(&dir).expect("arc says where the database is");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(&db, "half written").unwrap();
    let failed = brightfield_shell::run::Finished {
        record: None,
        log: "error: stopped".into(),
        succeeded: false,
    };

    let other = run_lock::try_take(&dir).expect("nothing else holds the folder");
    assert_eq!(starts::first_run(&dir), starts::FirstRun::UnderWay);
    assert!(starts::settle_run(&dir, &failed).is_err());
    assert!(has_database(&dir), "a run's database was removed under it");

    drop(other);
    assert!(starts::settle_run(&dir, &failed).is_err());
    assert!(!has_database(&dir), "a failed run's database was kept");
    assert_eq!(starts::first_run(&dir), starts::FirstRun::Needed);
}

/// **Two first runs of a shipped Protocol at once run it once**: the later
/// waits for the earlier and answers with the record that one made.
#[test]
fn two_first_runs_of_a_shipped_protocol_at_once_run_it_once() {
    let _config = datasets_into_scratch("first_runs_at_once");
    let dir = starts::write_protocol(shipped_protocol::fixture("shipped-sample", 1))
        .expect("the folder writes");
    let begin = || Run::begin_first(&runner(), &dir, BTreeMap::new(), || {});
    let (one, two) = (begin(), begin());
    let (one, two) = (one.wait(), two.wait());
    assert!(one.succeeded && two.succeeded, "{}\n{}", one.log, two.log);
    assert_eq!(records(&dir).len(), 1, "the Protocol was run twice");
    assert_eq!(one.record, two.record);
}

/// **Two runs of one folder take turns**: a run asked for while another holds
/// the folder starts nothing until that one lets go, and then runs.
#[test]
fn a_run_waits_for_the_folder_and_then_runs() {
    let _config = datasets_into_scratch("runs_take_turns");
    let dir = starts::write_protocol(shipped_protocol::fixture("shipped-sample", 1))
        .expect("the folder writes");
    let other = run_lock::try_take(&dir).expect("nothing else holds the folder");
    let mut run = Run::begin(&runner(), &dir, || {});
    std::thread::sleep(Duration::from_secs(2));
    assert!(run.take().is_none(), "the run did not wait");
    assert!(run.earlier_streams().is_none(), "the run began");
    assert!(!has_database(&dir), "the run wrote the database");
    drop(other);
    let finished = run.wait();
    assert!(finished.succeeded, "{}", finished.log);
    assert_eq!(records(&dir).len(), 1);
}

/// **A start another process is running lands on what that run makes**: the
/// window opens none of its database meanwhile, runs nothing itself, and opens
/// the first panel once the other run has finished.
#[test]
fn a_start_another_process_is_running_lands_on_that_run() {
    let _config = datasets_into_scratch("run_elsewhere");
    let protocol = shipped_protocol::fixture("shipped-sample", 1);
    let dir = starts::write_protocol(protocol).expect("the folder writes");
    let other = run_lock::try_take(&dir).expect("nothing else holds the folder");
    let mut win = Window::open(runner());
    let ctx = win.ctx.clone();
    win.app.open_shipped_protocol(&ctx, ID, protocol);
    win.frame();
    assert!(win.app.run_in_progress(), "the window is not waiting");

    // The other process's run, which holds the folder until it has its record.
    let out = brightfield_shell::run::arc_with_args(&runner(), &dir, &["run"]);
    assert!(out.succeeded, "{}", out.stderr);
    win.frame();
    assert!(win.app.run_in_progress(), "the window did not wait");
    drop(other);

    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(Instant::now() < deadline, "the start never landed");
        std::thread::sleep(Duration::from_millis(50));
        win.frame();
    }
    win.settle();
    assert!(win.banners().is_empty(), "{:?}", win.banners());
    assert_eq!(win.app.panel_tiles().and_then(|t| t.selected()), Some(0));
    assert_eq!(records(&dir).len(), 1, "the window ran the Protocol again");
}

/// **A start opens no database until its folder has a finished run**: a
/// database that is there after the look found no finished run, as when
/// another process begins its run straight after that look, is left unopened,
/// and the window runs or waits rather than landing on its tables. The folder
/// refuses the database's removal, which leaves it there for the open to meet.
#[cfg(unix)]
#[test]
fn a_start_does_not_open_a_database_no_finished_run_made() {
    use std::os::unix::fs::PermissionsExt;
    let _config = datasets_into_scratch("unfinished_database");
    let protocol = shipped_protocol::fixture("shipped-sample", 1);
    let dir = starts::write_protocol(protocol).expect("the folder writes");
    let out = brightfield_shell::run::arc_with_args(&runner(), &dir, &["run"]);
    assert!(out.succeeded, "{}", out.stderr);
    for record in records(&dir) {
        std::fs::remove_file(record).unwrap();
    }
    let db = arc::spec::protocol_db_path(&dir).expect("arc says where the database is");
    let build = db.parent().unwrap().to_path_buf();
    let allow = |mode| {
        std::fs::set_permissions(&build, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o555);
    let mut win = Window::open(runner());
    let ctx = win.ctx.clone();
    win.app.open_shipped_protocol(&ctx, ID, protocol);
    let kept = has_database(&dir);
    let opened = win.app.panel_tiles().is_some_and(|t| t.panels().is_some());
    let running = win.app.run_in_progress();
    allow(0o755);

    // The run ends, however it ends, while this test still holds the config folder's variable.
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(Instant::now() < deadline, "the run never ended");
        std::thread::sleep(Duration::from_millis(50));
        win.frame();
    }

    assert!(
        kept,
        "the database was removed, so this test proves nothing"
    );
    assert!(!opened, "the window opened a database no finished run made");
    assert!(running, "the window neither ran the Protocol nor waited");
}

/// **A landing does not open the panel over unsaved edits**: a grid order the
/// reader applied while the run was going is still there when it lands, the
/// tiles stay, and the panel-unsaved warning says why.
#[test]
fn a_landing_over_unsaved_edits_keeps_them_and_says_so() {
    let _config = datasets_into_scratch("unsaved");
    let protocol = shipped_protocol::fixture("shipped-sample", 1);
    let mut win = Window::open(runner());
    let ctx = win.ctx.clone();
    win.app.open_shipped_protocol(&ctx, ID, protocol);
    assert!(win.app.run_outstanding());
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: None,
            order: Some("mass_g".into()),
        });
    assert!(win.app.chart_doc().has_unsaved_work());
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(Instant::now() < deadline, "the run never landed");
        std::thread::sleep(Duration::from_millis(50));
        win.frame();
    }
    win.settle();
    assert!(
        win.app.chart_doc().has_unsaved_work(),
        "the landing dropped the reader's edits"
    );
    assert_eq!(win.app.panel_tiles().and_then(|t| t.selected()), None);
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Save or undo your chart edits first"),
        "no banner says why the panel did not open: {:?}",
        win.banners()
    );
    assert_ne!(
        win.app.layout().opened.as_deref(),
        Some(ID),
        "the start was recorded as landed on a panel it did not open"
    );
}

/// **A folder an earlier write left part-made is written again**: a target
/// with no manifest is replaced rather than failing every later open, and a
/// staging folder a stopped write left behind is swept.
#[test]
fn a_folder_left_without_its_manifest_is_written_again() {
    let _config = datasets_into_scratch("part_made");
    let protocol = shipped_protocol::fixture("shipped-sample", 1);
    let dir = starts::protocol_path(protocol);
    std::fs::create_dir_all(dir.join("panels")).unwrap();
    std::fs::write(dir.join("panels/stray.yaml"), "title: stray\n").unwrap();
    // A staging folder another process left an hour ago, one another
    // process is writing now, and an old one of a different folder whose
    // name starts with this one's.
    let stale = dir.with_file_name("shipped-sample.123-0.part");
    let in_flight = dir.with_file_name("shipped-sample.124-0.part");
    let other = dir.with_file_name("shipped-sample.bar.125-0.part");
    for folder in [&stale, &in_flight, &other] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let an_hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
    for folder in [&stale, &other] {
        std::fs::File::open(folder)
            .and_then(|f| f.set_modified(an_hour_ago))
            .unwrap_or_else(|e| panic!("age {}: {e}", folder.display()));
    }

    assert_eq!(
        starts::write_protocol(protocol).expect("the folder writes"),
        dir
    );
    assert!(dir.join("arcform.yaml").is_file());
    assert!(
        !dir.join("panels/stray.yaml").exists(),
        "the part-made folder's files were kept"
    );
    assert!(!stale.exists(), "the stale staging folder was left");
    assert!(
        in_flight.exists(),
        "a staging folder another process is writing now was swept"
    );
    assert!(
        other.exists(),
        "another folder's staging folder was swept as this one's"
    );
}

/// **`Boot` with no runner refuses a Protocol that has not run**, rather than
/// running it: the runner `Boot::start` hands a run to is none, so a test
/// harness that boots every start is never started as `arc`.
#[test]
fn a_boot_with_no_runner_refuses_a_protocol_that_has_not_run() {
    let _config = datasets_into_scratch("no_runner");
    let protocol = shipped_protocol::fixture("shipped-sample", 1);
    let Err(e) = Boot::shipped_protocol(ID, protocol, Flow::Vertical, None) else {
        panic!("a Protocol that has not run booted with no runner");
    };
    assert!(e.contains("cannot run Protocols in this window"), "{e}");
    let dir = starts::protocol_path(protocol);
    assert!(
        brightfield_shell::run::record_paths_newest_first(&dir).is_empty(),
        "a run was made with no runner given"
    );
}

/// **A click on the start while the tiles' own Run is going lands on the
/// panel**: the run the reader started from the tiles is not a start's run,
/// and the click still keeps the database it is writing, takes that run as
/// the start's, and opens the first panel when it lands.
#[test]
fn a_click_while_the_tiles_own_run_is_going_lands_on_the_panel() {
    let _config = datasets_into_scratch("tiles_run_then_click");
    let protocol = with_step(
        "shipped-slow",
        "slow",
        "CREATE OR REPLACE TABLE \"slow\" AS SELECT sum(i) AS s FROM range(3000000000) t(i)\n",
    );
    let dir = starts::write_protocol(protocol).expect("the folder writes");
    let manifest = dir.join("arcform.yaml");
    let boot = Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None)
        .expect("the folder opens as its tiles");
    let mut win = Window::over(boot, runner());
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the tiles' Run did not start");
    let deadline = Instant::now() + PATIENCE;
    while !has_database(&dir) {
        assert!(Instant::now() < deadline, "the run never made its database");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        brightfield_shell::run::record_paths_newest_first(&dir).is_empty(),
        "the run finished before the click, so this test proves nothing"
    );
    win.app.open_shipped_protocol(&ctx, ID, protocol);
    assert!(
        has_database(&dir),
        "the click removed the database the tiles' run is writing"
    );
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(Instant::now() < deadline, "the run never landed");
        std::thread::sleep(Duration::from_millis(50));
        win.frame();
    }
    win.settle();
    assert!(win.banners().is_empty(), "{:?}", win.banners());
    assert_eq!(
        win.app.panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "the run did not land on the first panel through the start's landing"
    );
}

/// **While a shipped start runs, its tiles say so**: they name what the run
/// fetches and from where, offer no Run, and print no path on this machine,
/// rather than saying the Protocol has not run and offering a Run that
/// would do nothing.
#[test]
fn a_running_start_says_what_it_fetches_and_offers_no_run() {
    let config = datasets_into_scratch("running_tiles");
    let body = std::fs::read(shipped_protocol::fixture_dir().join(shipped_protocol::DATA_FILE))
        .expect("the fixture's data");
    let (url, release) = held_server("measures.csv", body);
    let protocol = shipped_protocol::fetching_fixture("shipped-fetching", &url);
    let mut win = Window::open(runner());
    let ctx = win.ctx.clone();
    win.app.open_shipped_protocol(&ctx, ID, protocol);
    assert!(win.app.run_outstanding(), "the start's run did not begin");
    win.settle();

    assert!(
        win.texts
            .iter()
            .any(|t| t == brightfield_shell::panel_tiles::RUNNING_TITLE),
        "the tiles do not say the Protocol is running: {:?}",
        win.texts
    );
    let fetching = brightfield_shell::panel_tiles::running_body(std::slice::from_ref(&url));
    assert!(
        fetching.contains(&url) && win.texts.contains(&fetching),
        "the tiles do not name what the run fetches: {:?}",
        win.texts
    );
    // The title band's Run stands greyed while the run goes; the tiles offer none of their own.
    let title_run = win
        .app
        .run_control_rect()
        .expect("the title band draws Run over a shipped start");
    let tiles_run: Vec<_> = win
        .placed
        .iter()
        // The console's own "Run log" tab label is not a tile control.
        .filter(|(at, t)| {
            (t == "Run" || t.starts_with("Run ")) && t != "Run log" && !title_run.contains_rect(*at)
        })
        .collect();
    assert!(
        tiles_run.is_empty(),
        "the tiles offer a Run while the run is going: {tiles_run:?}"
    );
    assert!(
        !win.texts.iter().any(|t| t.contains("has not run")),
        "the tiles say a running Protocol has not run: {:?}",
        win.texts
    );
    let datasets = starts::datasets_dir();
    let datasets = datasets.to_string_lossy();
    assert!(
        !win.texts.iter().any(|t| t.contains(datasets.as_ref())),
        "the tiles print a path on this machine: {:?}",
        win.texts
    );

    drop(release);
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(Instant::now() < deadline, "the run never landed");
        std::thread::sleep(Duration::from_millis(50));
        win.frame();
    }
    win.settle();
    assert!(win.banners().is_empty(), "{:?}", win.banners());
    assert_eq!(win.app.panel_tiles().and_then(|t| t.selected()), Some(0));
    drop(config);
}

/// **A start whose panel does not open is not recorded as landed**, on
/// either route: the click that runs it, and a later click that finds its
/// run. Its panel reads a column the table does not have, so the tile holds
/// that problem rather than a chart, and the next launch must not restore a
/// start as opened on a panel that never opened. The banner an earlier failed
/// attempt at the same start raised goes all the same: the folder opened.
#[test]
fn a_start_whose_panel_does_not_open_is_not_recorded_as_landed() {
    let _config = datasets_into_scratch("panel_does_not_open");
    let mut files = shipped_protocol::files_of(shipped_protocol::fixture("shipped-unopened", 1));
    for (path, bytes) in &mut files {
        if path == "panels/overview.yaml" {
            let text = String::from_utf8(bytes.clone()).unwrap();
            assert!(
                text.contains("y: mass_g"),
                "the fixture's panel reads mass_g"
            );
            *bytes = text.replace("y: mass_g", "y: no_such_column").into_bytes();
        }
    }
    let protocol = shipped_protocol::shipped("shipped-unopened", 1, files);
    let url = nothing_listening("measures.csv");
    let unreachable = shipped_protocol::fetching_fixture("shipped-unreachable", &url);
    // An earlier attempt at the start failed, and its banner names the URL.
    let failed_first = |win: &mut Window| {
        win.take_and_land(unreachable);
        assert!(
            win.banners().iter().any(|b| b.contains(&url)),
            "the failed fetch raised no banner, so this test proves nothing: {:?}",
            win.banners()
        );
    };

    let mut win = Window::open(runner());
    failed_first(&mut win);
    win.take_and_land(protocol);
    assert!(
        win.banners().is_empty(),
        "the earlier attempt's banner outlived a run that succeeded: {:?}",
        win.banners()
    );
    assert!(
        win.app
            .panel_tiles()
            .is_some_and(|t| t.selected().is_none()),
        "a panel that cannot draw was opened"
    );
    assert_ne!(
        win.app.layout().opened.as_deref(),
        Some(ID),
        "the run's landing recorded a start whose panel did not open"
    );

    let mut again = Window::open(runner());
    failed_first(&mut again);
    let ctx = again.ctx.clone();
    again.app.open_shipped_protocol(&ctx, ID, protocol);
    assert!(
        !again.app.run_outstanding(),
        "a folder that has run was run again"
    );
    again.settle();
    assert!(
        again.banners().is_empty(),
        "the earlier attempt's banner outlived opening a folder that has run: {:?}",
        again.banners()
    );
    assert_ne!(
        again.app.layout().opened.as_deref(),
        Some(ID),
        "a click on a run folder recorded a start whose panel did not open"
    );
}

/// **A second shipped start does not orphan the first's run.** Taking start B
/// while start A runs leaves A's run tracked: coming back to A finds that run
/// rather than deleting the database it is writing and starting a second run
/// of the same folder, and A lands on its panel when its one run finishes.
#[test]
fn coming_back_to_a_start_whose_run_another_start_interrupted_keeps_its_run() {
    let _config = datasets_into_scratch("two_starts");
    let slow = with_step(
        "shipped-slow",
        "slow",
        "CREATE OR REPLACE TABLE \"slow\" AS SELECT sum(i) AS s FROM range(3000000000) t(i)\n",
    );
    let other = shipped_protocol::fixture("shipped-other", 1);
    let slow_dir = starts::protocol_path(slow);
    let other_dir = starts::protocol_path(other);
    let mut win = Window::open(runner());
    let ctx = win.ctx.clone();

    win.app.open_shipped_protocol(&ctx, ID, slow);
    let deadline = Instant::now() + PATIENCE;
    while !has_database(&slow_dir) {
        assert!(Instant::now() < deadline, "the run never made its database");
        std::thread::sleep(Duration::from_millis(20));
    }
    win.app.open_shipped_protocol(&ctx, "shipped-other", other);
    assert!(
        brightfield_shell::run::record_paths_newest_first(&slow_dir).is_empty(),
        "the slow run finished before the reader came back, so this test proves nothing"
    );
    win.app.open_shipped_protocol(&ctx, ID, slow);
    assert!(
        has_database(&slow_dir),
        "coming back removed the database the first run is writing"
    );

    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() || win.app.panel_tiles_reloading() {
        assert!(Instant::now() < deadline, "the runs never landed");
        std::thread::sleep(Duration::from_millis(50));
        win.frame();
    }
    win.settle();
    assert!(win.banners().is_empty(), "{:?}", win.banners());
    assert_eq!(
        brightfield_shell::run::record_paths_newest_first(&slow_dir).len(),
        1,
        "the folder was run more than once"
    );
    assert_eq!(
        win.app.panel_tiles().map(|t| t.dir().to_path_buf()),
        Some(slow_dir.clone()),
        "the window is not on the start the reader came back to"
    );
    assert_eq!(
        win.app.panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "the start the reader came back to did not land on its panel"
    );
    assert!(
        has_database(&other_dir) && !starts::needs_run(&other_dir),
        "the start left in the background did not finish its run"
    );
}

/// Every file under `dir`, as a path relative to it with `/` between parts.
fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display())) {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path.strip_prefix(dir).expect("under the folder");
                let parts: Vec<String> = relative
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                out.push(parts.join("/"));
            }
        }
    }
    out.sort();
    out
}

/// **Each shipped Protocol start ships its whole folder, and a change to it
/// raises its revision.** The files a start writes are listed by hand beside
/// the folder under `examples/starts/`, so a file added to the folder and not
/// to the list, or listed and since removed, would ship a different
/// Protocol from the one reviewed: the two are compared both ways. And a
/// reader's machine keeps the folder it wrote for a revision and never
/// writes it again, so a changed file shipped under the same revision would
/// never reach a reader who had taken the start: the folder's hash is
/// recorded per revision, and a change without a bump fails here.
#[test]
fn every_shipped_protocol_folder_ships_whole_and_bumps_its_revision_when_it_changes() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/starts");
    let mut shipped = Vec::new();
    for start in starts::STARTS {
        let Some(protocol) = start.protocol.as_ref() else {
            continue;
        };
        shipped.push(start.id);
        let dir = examples.join(start.id);
        let on_disk = files_under(&dir);
        let mut listed: Vec<String> = protocol
            .files
            .iter()
            .map(|(path, _)| (*path).to_string())
            .collect();
        listed.sort();
        let unlisted: Vec<&String> = on_disk.iter().filter(|f| !listed.contains(f)).collect();
        let missing: Vec<&String> = listed.iter().filter(|f| !on_disk.contains(f)).collect();
        assert!(
            unlisted.is_empty(),
            "{}: {unlisted:?} are in {} and not in the start's files",
            start.id,
            dir.display()
        );
        assert!(
            missing.is_empty(),
            "{}: {missing:?} are in the start's files and not in {}",
            start.id,
            dir.display()
        );
        let hash = folder_hash(protocol.files);
        let recorded = SHIPPED_FOLDER_HASHES
            .iter()
            .find(|(id, revision, _)| *id == start.id && *revision == protocol.revision);
        match recorded {
            Some((_, _, want)) => assert_eq!(
                hash,
                *want,
                "{}'s folder changed and its revision is still {}: bump the revision in \
                 `starts::STARTS` so readers who took it get the new folder, and record \
                 ({:?}, {}, {hash:?}) in SHIPPED_FOLDER_HASHES",
                start.id,
                protocol.revision,
                start.id,
                protocol.revision + 1
            ),
            None => panic!(
                "{} ships revision {} with no hash recorded: record ({:?}, {}, {hash:?}) in \
                 SHIPPED_FOLDER_HASHES",
                start.id, protocol.revision, start.id, protocol.revision
            ),
        }
    }
    for (id, _, _) in SHIPPED_FOLDER_HASHES {
        assert!(
            shipped.contains(id),
            "SHIPPED_FOLDER_HASHES records {id}, which ships no Protocol"
        );
    }
}

// ---------------------------------------------------------------------------
// The three fetched gallery starts
// ---------------------------------------------------------------------------

/// The columns of `table` in the database the Protocol in `dir` made, in order.
fn columns_of(dir: &Path, table: &str) -> Vec<String> {
    let db = arc::spec::protocol_db_path(dir).expect("the Protocol names its database");
    let conn = duckdb::Connection::open_with_flags(
        &db,
        duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .expect("a read-only config"),
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", db.display()));
    let mut stmt = conn
        .prepare("SELECT column_name FROM information_schema.columns WHERE table_name = ? ORDER BY ordinal_position")
        .expect("prepare the column query");
    let names = stmt
        .query_map([table], |row| row.get::<_, String>(0))
        .expect("query the columns")
        .collect::<Result<Vec<_>, _>>()
        .expect("read the columns");
    names
}

/// How many rows `table` holds in the database the Protocol in `dir` made.
fn rows_of(dir: &Path, table: &str) -> i64 {
    let db = arc::spec::protocol_db_path(dir).expect("the Protocol names its database");
    let conn = duckdb::Connection::open_with_flags(
        &db,
        duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .expect("a read-only config"),
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", db.display()));
    conn.query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |row| {
        row.get(0)
    })
    .unwrap_or_else(|e| panic!("count {table}: {e}"))
}

/// The columns of Epoch AI's `models` table, which its panel reads.
const EPOCH_MODELS_COLUMNS: [&str; 10] = [
    "model",
    "organization",
    "publication_date",
    "publication_year",
    "training_compute_flop",
    "training_compute_log10",
    "domain",
    "organization_type",
    "access",
    "compute_record",
];

/// Take the shipped start `id` over the network, as a click does, and return
/// the folder its run wrote once the run has landed on its panel.
fn land_fetched_start(id: &str) -> PathBuf {
    let start = starts::find(id).expect("the shipped set has it");
    assert!(start.remote, "{id} is meant to reach the network");
    let protocol = start.protocol.as_ref().expect("it is a Protocol start");
    let mut win = Window::open(runner());
    win.take_and_land(protocol);
    assert!(win.banners().is_empty(), "{id}: {:?}", win.banners());
    assert_eq!(
        win.app.panel_tiles().and_then(|t| t.selected()),
        Some(0),
        "{id}'s run did not land on its panel"
    );
    drop(win);
    starts::protocol_path(protocol)
}

/// The taxi start fetches the TLC's month and makes the `trips` table its
/// panel reads, with rows in it. Columns and shape only: the TLC may revise
/// the month.
///
/// `cargo test -p brightfield-shell --test shell shipped_protocol_start:: -- --ignored`.
#[test]
#[ignore = "network: fetches January 2026's yellow taxi trips from the TLC, about 64 MB"]
fn the_nyc_yellow_taxi_protocol_fetches_and_produces_the_columns_its_panel_reads() {
    let _config = datasets_into_scratch("network_taxi");
    let dir = land_fetched_start(starts::NYC_YELLOW_TAXI);
    assert_eq!(
        columns_of(&dir, "trips"),
        [
            "pickup_time",
            "pickup_date",
            "pickup_hour",
            "weekday",
            "trip_miles",
            "pickup_place",
            "trip_record"
        ],
        "the trips table no longer has the columns the panel reads"
    );
    assert!(rows_of(&dir, "trips") > 0, "the month made no trips");
}

/// The Online Retail start fetches UCI's archive, reads both sheets of the
/// workbook inside it, and makes the `retail_orders` table its panel reads.
/// No table it makes holds the Customer ID.
///
/// `cargo test -p brightfield-shell --test shell shipped_protocol_start:: -- --ignored`.
#[test]
#[ignore = "network: fetches Online Retail II from the UCI Machine Learning Repository, about 45 MB"]
fn the_online_retail_ii_protocol_fetches_and_produces_the_columns_its_panel_reads() {
    let _config = datasets_into_scratch("network_retail");
    let dir = land_fetched_start(starts::ONLINE_RETAIL);
    assert_eq!(
        columns_of(&dir, "retail_orders"),
        [
            "invoice",
            "invoice_time",
            "month",
            "month_number",
            "country",
            "lines",
            "order_value",
            "customer",
            "customer_order_number",
            "customer_record"
        ],
        "the retail_orders table no longer has the columns the panel reads"
    );
    assert!(
        rows_of(&dir, "retail_orders") > 0,
        "the archive made no orders"
    );
    for table in ["retail_lines", "retail_orders"] {
        assert!(
            !columns_of(&dir, table).iter().any(|c| c == "Customer ID"),
            "{table} holds the Customer ID, which no table may"
        );
    }
}

/// The Epoch AI start fetches Epoch AI's file and makes the `models` table its
/// panel reads. No table it makes holds the Authors or Abstract columns.
/// Columns and shape only: the file grows as models are released.
///
/// `cargo test -p brightfield-shell --test shell shipped_protocol_start:: -- --ignored`.
#[test]
#[ignore = "network: fetches Epoch AI's notable models, about 2 MB"]
fn the_epoch_ai_models_protocol_fetches_and_produces_the_columns_its_panel_reads() {
    let _config = datasets_into_scratch("network_epoch");
    let dir = land_fetched_start(starts::EPOCH_AI_MODELS);
    assert_eq!(
        columns_of(&dir, "models"),
        EPOCH_MODELS_COLUMNS,
        "the models table no longer has the columns the panel reads"
    );
    assert!(rows_of(&dir, "models") > 0, "the file made no models");
    for table in ["raw_models", "models"] {
        let columns = columns_of(&dir, table);
        assert!(
            !columns.iter().any(|c| c == "Authors" || c == "Abstract"),
            "{table} holds Authors or Abstract, which no table may: {columns:?}"
        );
    }
}

/// The reduced copies the three fetched starts are drawn from offline hold
/// none of the columns those starts may not show, and each is the copy its
/// provenance file records, which names the issuer, terms and credit.
#[test]
fn the_fetched_starts_reduced_copies_hold_no_forbidden_column_and_match_their_provenance() {
    use sha2::{Digest, Sha256};
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    for id in [
        starts::NYC_YELLOW_TAXI,
        starts::ONLINE_RETAIL,
        starts::EPOCH_AI_MODELS,
    ] {
        let copy = data.join(format!("{id}-reduced.parquet"));
        let conn = duckdb::Connection::open_in_memory().expect("open DuckDB");
        let mut stmt = conn
            .prepare("SELECT name FROM parquet_schema(?) WHERE num_children IS NULL")
            .expect("prepare the schema query");
        let columns = stmt
            .query_map([copy.display().to_string()], |row| row.get::<_, String>(0))
            .expect("read the schema")
            .collect::<Result<Vec<_>, _>>()
            .expect("read the column names");
        for forbidden in ["Authors", "Abstract", "Customer ID"] {
            assert!(
                !columns.iter().any(|c| c == forbidden),
                "{} holds {forbidden}: {columns:?}",
                copy.display()
            );
        }
        let provenance: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(data.join(format!("{id}-reduced.json")))
                .unwrap_or_else(|e| panic!("{id}'s provenance file: {e}")),
        )
        .expect("the provenance file parses");
        let bytes = std::fs::read(&copy).expect("read the copy");
        assert_eq!(
            provenance["fixture"]["sha256"].as_str(),
            Some(format!("{:x}", Sha256::digest(&bytes)).as_str()),
            "{} is not the copy its provenance file records: re-cut it with \
             scripts/cut-start-fixtures.sh, which writes both",
            copy.display()
        );
        for key in ["issuer", "credit"] {
            assert!(
                provenance[key].as_str().is_some_and(|s| !s.is_empty()),
                "{id}'s provenance file names no {key}"
            );
        }
        assert!(
            provenance["terms"]["title"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "{id}'s provenance file names no terms"
        );
    }
}

/// Epoch AI's shipped load step leaves out `Authors` and `Abstract`, checked
/// with no network: the start's Protocol runs over the synthetic CSV in
/// `PROTOCOL_FETCH_COPIES`, which has the file's real columns with those two
/// as placeholders, so the step's own `EXCLUDE` is what removes them.
#[test]
fn the_epoch_ai_models_load_step_leaves_out_authors_and_abstract_offline() {
    let _config = datasets_into_scratch("epoch_load_step");
    let start = starts::find(starts::EPOCH_AI_MODELS).expect("the shipped set has it");
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let copies: Vec<(&str, PathBuf)> = shipped_protocol::PROTOCOL_FETCH_COPIES
        .iter()
        .map(|(url, file)| (*url, crate_dir.join(file)))
        .collect();
    let synthetic = &copies
        .iter()
        .find(|(url, _)| url.starts_with("https://epoch.ai/"))
        .expect("Epoch AI's URL has a fetch copy")
        .1;
    let header = std::fs::read_to_string(synthetic).expect("read the synthetic CSV");
    let header = header.lines().next().expect("the CSV has a header");
    assert!(
        header.contains("Authors") && header.contains("Abstract"),
        "the synthetic CSV lacks the columns the load step must leave out, so \
         this test would pass without the step doing anything"
    );
    let borrowed: Vec<(&str, &Path)> = copies
        .iter()
        .map(|(url, path)| (*url, path.as_path()))
        .collect();
    let offline = shipped_protocol::stand_in(
        start.protocol.as_ref().expect("it is a Protocol start"),
        &borrowed,
    );
    let mut win = Window::open(runner());
    win.take_and_land(offline);
    assert!(win.banners().is_empty(), "{:?}", win.banners());
    drop(win);
    let dir = starts::protocol_path(offline);
    for table in ["raw_models", "models"] {
        let columns = columns_of(&dir, table);
        assert!(
            !columns.iter().any(|c| c == "Authors" || c == "Abstract"),
            "{table} holds Authors or Abstract: {columns:?}"
        );
    }
    assert!(
        columns_of(&dir, "raw_models").iter().any(|c| c == "Model"),
        "the load step made no raw_models table to check"
    );
    assert_eq!(columns_of(&dir, "models"), EPOCH_MODELS_COLUMNS);
    assert_eq!(rows_of(&dir, "models"), 1000, "the 1,000 synthetic models");
}

// ---------------------------------------------------------------------------
// The maps the starts draw over the world's countries
// ---------------------------------------------------------------------------

/// The first value of the first row `sql` answers over the database the
/// Protocol in `dir` made, read as a float.
fn one_number(dir: &Path, sql: &str) -> f64 {
    let db = arc::spec::protocol_db_path(dir).expect("the Protocol names its database");
    let conn = duckdb::Connection::open_with_flags(
        &db,
        duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .expect("a read-only config"),
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", db.display()));
    conn.query_row(sql, [], |row| row.get(0))
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

/// The layers of the first plot of the panel `panel`, as the spec states them.
fn first_plot_layers(panel: &str) -> Vec<serde_yaml::Value> {
    let spec: serde_yaml::Value = serde_yaml::from_str(panel).expect("the panel parses");
    let mut at = &spec;
    loop {
        if let Some(plot) = at.get("plot") {
            return plot.as_sequence().expect("a plot's layers").clone();
        }
        at = ["hconcat", "vconcat"]
            .iter()
            .find_map(|key| at.get(*key))
            .and_then(|list| list.get(0))
            .expect("the panel's first entry is a plot or a concat");
    }
}

/// **The earthquake start's map draws its points over the world's
/// countries**: the panel's map plot opens with a `geo` layer over the
/// bundled `countries` the start's Protocol now reads, drawn before both
/// layers of points, and the start lands with no banner, no diagnostic and no
/// mark the engine refused. Antarctica is kept, or filtered out, as the
/// generated point map decides it: by whether the start's own quakes reach
/// south of 60°S.
#[test]
fn the_earthquake_map_draws_over_countries() {
    let _config = datasets_into_scratch("earthquake_countries");
    let start = starts::find(starts::USGS_EARTHQUAKES).expect("the shipped set has it");
    let protocol = start.protocol.as_ref().expect("it is a Protocol start");
    let mut win = Window::open(runner());
    win.take_and_land(protocol);
    // One of the first dashboards a newcomer opens, so nothing on it may raise a
    // banner, a chart check included.
    let banners = win.banners();
    assert!(banners.is_empty(), "the start opened with {banners:?}");
    let composed = &win.app.chart_doc().composed;
    assert!(
        composed.diagnostics.diagnostics.is_empty(),
        "{:?}",
        composed.diagnostics.lines()
    );
    assert!(
        composed.mark_faults.is_empty(),
        "{:?}",
        composed.mark_faults
    );
    assert_eq!(
        composed.plots[0].marks,
        [
            brightfield_spec::MarkKind::Geo,
            brightfield_spec::MarkKind::Dot,
            brightfield_spec::MarkKind::Hexbin
        ],
        "the map draws the countries first, under its two layers of points"
    );
    drop(win);

    let dir = starts::protocol_path(protocol);
    let panel = std::fs::read_to_string(dir.join("panels/dashboard.yaml")).expect("the panel");
    let backdrop = &first_plot_layers(&panel)[0];
    assert_eq!(backdrop["mark"].as_str(), Some("geo"));
    assert_eq!(backdrop["data"]["from"].as_str(), Some("countries"));
    let south = one_number(&dir, "SELECT min(latitude) FROM earthquakes");
    assert_eq!(
        backdrop["data"].get("filter").is_none(),
        south < -60.0,
        "the quakes reach {south}°, so Antarctica is kept only when that is south of 60°S"
    );
}

/// **The earthquake map's mark cell names the hexbin a reader sees**, not the
/// grey dots drawn behind it, and the list switches it to points and back: the
/// hexbin alone is retyped, over the ghost dots and countries it leaves as they
/// were, and choosing `hexbin` again,
/// or undoing, puts it back.
#[test]
fn the_earthquake_maps_shelf_names_its_hexbin_and_switches_it_to_points() {
    use brightfield_spec::MarkKind;
    let _config = datasets_into_scratch("earthquake_shelf_mark");
    let start = starts::find(starts::USGS_EARTHQUAKES).expect("the shipped set has it");
    let protocol = start.protocol.as_ref().expect("it is a Protocol start");
    let mut win = Window::open(runner());
    win.take_and_land(protocol);
    assert_eq!(
        win.app.shelf_band().expect("the shelf").channels().mark,
        "hexbin"
    );

    let doc = win.app.chart_doc_mut();
    assert!(doc.preview_shelf_mark(0, MarkKind::Dot, &[]));
    assert!(doc.chart_fault().is_none(), "{:?}", doc.chart_fault());
    assert_eq!(
        doc.composed.plots[0].marks,
        [MarkKind::Geo, MarkKind::Dot, MarkKind::Dot]
    );
    assert!(doc.composed.mark_faults.is_empty());
    assert!(doc.keep_shelf_mark(0, MarkKind::Dot, &[]));
    assert!(doc.keep_shelf_mark(0, MarkKind::Hexbin, &[]));
    assert_eq!(
        doc.composed.plots[0].marks,
        [MarkKind::Geo, MarkKind::Dot, MarkKind::Hexbin],
        "choosing the hexbin again leaves the grey dots behind it"
    );
    assert!(doc.undo_shelf_edit().is_some());
    assert!(doc.undo_shelf_edit().is_some());
    assert_eq!(
        doc.composed.plots[0].marks,
        [MarkKind::Geo, MarkKind::Dot, MarkKind::Hexbin]
    );
}

/// The countries a Protocol's `retail_orders` holds that no name of the
/// bundled `country_names` matches, each with its rows, counted from the
/// Protocol's own tables with the folding the join applies.
fn unmatched_countries(dir: &Path) -> Vec<(String, u64)> {
    let db = arc::spec::protocol_db_path(dir).expect("the Protocol names its database");
    let conn = duckdb::Connection::open_with_flags(
        &db,
        duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .expect("a read-only config"),
    )
    .unwrap_or_else(|e| panic!("open {}: {e}", db.display()));
    let mut stmt = conn
        .prepare(
            "SELECT country, count(*) FROM retail_orders AS r WHERE NOT EXISTS (\
               SELECT 1 FROM country_names AS n JOIN countries AS c ON c.iso_a3 = n.iso_a3 \
               WHERE n.name_key = strip_accents(lower(trim(r.country)))) \
             GROUP BY country ORDER BY count(*) DESC, country",
        )
        .expect("prepare the unmatched query");
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .expect("count the unmatched rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("read the unmatched rows");
    rows.into_iter()
        .map(|(c, n)| (c, u64::try_from(n).expect("a count")))
        .collect()
}

/// How many of `retail_orders`'s rows name `country`.
fn orders_in(dir: &Path, country: &str) -> f64 {
    one_number(
        dir,
        &format!(
            "SELECT count(*)::DOUBLE FROM retail_orders WHERE country = '{}'",
            country.replace('\'', "''")
        ),
    )
}

/// Take the retail start's Protocol `protocol` and hold its page to the
/// choropleth beside its country bar: see
/// `the_retail_start_has_a_choropleth_beside_its_country_bar`.
fn assert_retail_choropleth(protocol: &'static starts::ShippedProtocol) {
    use brightfield_spec::MarkKind;
    let mut win = Window::open(runner());
    win.take_and_land(protocol);
    assert!(win.banners().is_empty(), "{:?}", win.banners());
    let composed = &win.app.chart_doc().composed;
    assert!(
        composed.diagnostics.is_empty(),
        "{:?}",
        composed.diagnostics.lines()
    );
    assert!(
        composed.mark_faults.is_empty(),
        "{:?}",
        composed.mark_faults
    );
    let bar = composed
        .plots
        .iter()
        .position(|p| p.marks == [MarkKind::BarX] && p.y_column.as_deref() == Some("country"))
        .unwrap_or_else(|| {
            let seen: Vec<_> = composed
                .plots
                .iter()
                .map(|p| (&p.path, &p.marks, &p.x_column, &p.y_column))
                .collect();
            panic!("the page has no bar of orders by country: {seen:?}")
        });
    let map = composed
        .plots
        .iter()
        .position(|p| {
            p.shapes
                .as_ref()
                .is_some_and(|s| s.table.as_deref() == Some("retail_orders_countries"))
        })
        .expect("the page has a map over the orders joined to the countries");
    assert_eq!(
        composed.plots[map].marks,
        [MarkKind::Geo, MarkKind::Geo],
        "the map draws every country, then the ones with orders over them"
    );
    let parent = |path: &str| path.rsplit_once('/').map(|(p, _)| p.to_string());
    assert!(
        map == bar + 1 && parent(&composed.plots[map].path) == parent(&composed.plots[bar].path),
        "the map sits next to the country bar: bar {}, map {}",
        composed.plots[bar].path,
        composed.plots[map].path
    );
    let unmatched = composed.plots[map]
        .shapes
        .as_ref()
        .and_then(|s| s.unmatched.clone())
        .expect("the map counts the rows that matched no country");
    drop(win);

    let dir = starts::protocol_path(protocol);
    for alias in ["EIRE", "RSA", "USA"] {
        assert!(
            orders_in(&dir, alias) > 0.0,
            "the orders name no {alias}, so its match is not held here"
        );
    }
    let truly = unmatched_countries(&dir);
    for alias in ["EIRE", "RSA", "USA"] {
        assert!(
            !truly.iter().any(|(c, _)| c == alias),
            "{alias} matches no country: {truly:?}"
        );
        assert!(
            !unmatched.top.iter().any(|(c, _)| c == alias),
            "the note lists {alias}, which matches a country through the aliases: {unmatched:?}"
        );
    }
    assert!(
        !unmatched.top.is_empty(),
        "the orders hold values no country matches"
    );
    for listed in &unmatched.top {
        assert!(
            truly.contains(listed),
            "the note lists {listed:?}, which the orders do not leave unmatched: {truly:?}"
        );
    }
    assert_eq!(
        unmatched.rows,
        truly.iter().map(|(_, n)| n).sum::<u64>(),
        "the note counts every unmatched row: {truly:?}"
    );
}

/// The retail start's `retail_lines` load step, stood in for by a cut of
/// `rows` rows of its committed reduced copy: the first order of each
/// country in `countries`, then United Kingdom orders up to `rows`.
fn retail_cut(rows: usize, countries: &[&str]) -> PathBuf {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let reduced = crate_dir.join("tests/data/online-retail-ii-reduced.parquet");
    let cut = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("shipped_protocol_start")
        .join("online-retail-ii-cut.parquet");
    std::fs::create_dir_all(cut.parent().expect("a folder")).expect("a scratch folder");
    let listed: Vec<String> = countries
        .iter()
        .map(|c| format!("'{}'", c.replace('\'', "''")))
        .collect();
    let conn = duckdb::Connection::open_in_memory().expect("open DuckDB");
    conn.execute_batch(&format!(
        "COPY (WITH lines AS (SELECT * FROM read_parquet('{reduced}') \
                  WHERE invoice NOT LIKE 'C%' AND quantity * price > 0), \
              firsts AS (SELECT * FROM lines WHERE country IN ({listed}) \
                  QUALIFY row_number() OVER (PARTITION BY country ORDER BY invoice) = 1), \
              home AS (SELECT * FROM lines WHERE country = 'United Kingdom' ORDER BY invoice \
                  LIMIT {rest}) \
              SELECT * FROM firsts UNION ALL SELECT * FROM home ORDER BY invoice) \
         TO '{cut}' (FORMAT parquet)",
        reduced = reduced.display(),
        listed = listed.join(", "),
        rest = rows - countries.len(),
        cut = cut.display(),
    ))
    .expect("cut the reduced copy");
    cut
}

/// **The retail start has a choropleth of its orders by country beside its
/// country bar**, over a 20-row cut of its orders, with no network: the map
/// sits next to "Orders, by country (top eight)", the page composes with no
/// warning, and the note under the map lists only values the orders really
/// leave unmatched. "EIRE", "RSA" and "USA" match through the aliases, so the
/// note names none of them; which values are left over is counted from the
/// Protocol's own rows against `country_names`.
#[test]
fn the_retail_start_has_a_choropleth_beside_its_country_bar_over_a_cut_of_its_orders() {
    let _config = datasets_into_scratch("retail_choropleth_cut");
    let offline = retail_over_a_cut();
    assert_retail_choropleth(offline);
    assert_eq!(
        rows_of(&starts::protocol_path(offline), "retail_orders"),
        20,
        "the cut makes twenty orders"
    );
}

/// **The retail start's join is the step a choropleth records**: its model file is the statement
/// `add_country_join` writes for the orders' country names, a table that holds each order's code
/// and no copy of its country's outline.
#[test]
fn the_retail_starts_join_is_the_recorded_step() {
    use brightfield_shell::boundaries::{country_join_statement, CountryForm};
    let start = starts::find(starts::ONLINE_RETAIL).expect("the shipped set has it");
    let protocol = start.protocol.as_ref().expect("a shipped Protocol");
    let (_, bytes) = protocol
        .files
        .iter()
        .find(|(path, _)| *path == "models/05_retail_orders_countries.sql")
        .expect("the start ships its join");
    assert_eq!(
        std::str::from_utf8(bytes).expect("text"),
        format!(
            "{}\n",
            country_join_statement("retail_orders", "country", CountryForm::Name)
        )
    );
}

/// **The retail start's folder, opened again, opens on its panels**, by its folder or by its
/// manifest, through the window's own open, once trusted: the model file its country join holds
/// does not make it an own-files Protocol, which would open in the model pane.
#[test]
fn the_retail_starts_folder_reopens_on_its_panels() {
    let _config = datasets_into_scratch("retail_reopen");
    let offline = retail_over_a_cut();
    let dir = starts::protocol_path(offline);
    let mut win = Window::open(runner());
    win.take_and_land(offline);
    assert!(
        dir.join("model.ossie.yaml").is_file(),
        "the join's model is there"
    );
    // Trusted, as a reader who trusts the folder has it, so the open takes the route its shape
    // decides rather than the restricted one every untrusted folder takes.
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("the folder is trusted");
    for path in [dir.clone(), dir.join("arcform.yaml")] {
        let ctx = win.ctx.clone();
        win.app.open_protocol_path(&ctx, &path.to_string_lossy());
        win.settle();
        assert!(
            win.banners().is_empty(),
            "{}: {:?}",
            path.display(),
            win.banners()
        );
        assert!(
            win.app.model_pane().is_none(),
            "{} opened in the model pane",
            path.display()
        );
        assert!(
            win.app
                .panel_tiles()
                .is_some_and(|t| t.panels().is_some_and(|p| p.dir == dir)),
            "{} did not open on its panels",
            path.display()
        );
    }
}

/// The retail start, its `retail_lines` load stood in for by a 20-row cut of its reduced copy:
/// see [`retail_cut`].
fn retail_over_a_cut() -> &'static starts::ShippedProtocol {
    let start = starts::find(starts::ONLINE_RETAIL).expect("the shipped set has it");
    // Cut once, so tests running side by side do not write the file over each other.
    static CUT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let cut = CUT.get_or_init(|| {
        retail_cut(
            20,
            &[
                "EIRE",
                "RSA",
                "USA",
                "France",
                "Channel Islands",
                "European Community",
                "Unspecified",
                "Singapore",
                "Hong Kong",
            ],
        )
    });
    let url = shipped_protocol::PROTOCOL_LOAD_COPIES
        .iter()
        .find(|(_, step, _)| *step == "retail_lines")
        .expect("the retail start's load step has a copy")
        .0;
    shipped_protocol::stand_in_with_loads(
        start.protocol.as_ref().expect("it is a Protocol start"),
        &[],
        &[(url, "retail_lines", cut.as_path())],
    )
}

/// The same, over UCI's own workbook: every value the note lists is one the
/// shop's two years of orders really leave unmatched, and none is "EIRE",
/// "RSA" or "USA".
///
/// `cargo test -p brightfield-shell --test shell shipped_protocol_start:: -- --ignored`.
#[test]
#[ignore = "network: fetches Online Retail II from the UCI Machine Learning Repository, about 45 MB"]
fn the_retail_start_has_a_choropleth_beside_its_country_bar() {
    let _config = datasets_into_scratch("retail_choropleth");
    let start = starts::find(starts::ONLINE_RETAIL).expect("the shipped set has it");
    assert_retail_choropleth(start.protocol.as_ref().expect("it is a Protocol start"));
}

/// **A press on a backdrop country under the earthquake map's axis is the axis's.** The countries
/// drawn behind the points answer no press, with no tip and no selection of their own, so a click
/// where x's line reaches into the data area over Antarctica, with no earthquake under it, opens
/// what x could become, as it does over open sea.
#[test]
fn a_press_on_a_backdrop_country_under_the_axis_is_the_axis() {
    use brightfield_shell::outcomes::Part;
    let _config = datasets_into_scratch("earthquake_axis_press");
    let start = starts::find(starts::USGS_EARTHQUAKES).expect("the shipped set has it");
    let protocol = start.protocol.as_ref().expect("it is a Protocol start");
    let mut win = Window::open(runner());
    win.take_and_land(protocol);
    let origin = win
        .app
        .composed_plot_rects()
        .first()
        .expect("the map drew")
        .min;
    let (shapes, axis, rect) = {
        let doc = win.app.chart_doc();
        assert!(doc.axis_targets_live, "fixture check: the axes are targets");
        let map = &doc.composed.plots[0];
        let shapes = map
            .shapes
            .clone()
            .expect("fixture check: the map draws countries");
        assert!(!shapes.tip, "fixture check: the backdrop has no tip");
        (shapes, map.axes.x.expect("x drew an axis"), map.rect)
    };
    // Along x's line, 3 px inside the data area, a point over a country with no earthquake near.
    let y = axis.line.y1 - 5.0 - 3.0;
    let mut on_land = None;
    let mut x = axis.line.x0 + 2.0;
    while x < axis.line.x1 && on_land.is_none() {
        let local = kurbo::Point::new(x, y);
        if shapes
            .row_at(&rect, kurbo::Point::new(rect.x + x, rect.y + y))
            .is_some()
        {
            let at = origin + egui::vec2(local.x as f32, local.y as f32);
            win.input(vec![egui::Event::PointerMoved(at)]);
            win.settle();
            if win.app.chart_doc().hover_readout.is_none() {
                on_land = Some(at);
            }
        }
        x += 4.0;
    }
    let at = on_land.expect("fixture check: Antarctica lies under x's line, away from the points");
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    win.input(vec![button(true)]);
    win.input(vec![button(false)]);
    win.settle();
    assert_eq!(
        win.app.change_section().map(|change| change.part()),
        Some(Part::X),
        "a click on a backdrop country in x's line reach at {at:?}"
    );
}

/// **The retail start's two columns end together**: the plots of its right-hand column, the bars
/// and the map, are declared as tall in all as the hero beside them, so its first screen drawn at
/// its own size has no column running past the other.
#[test]
fn the_retail_starts_two_columns_end_together() {
    let start = starts::find(starts::ONLINE_RETAIL).expect("the shipped set has it");
    let protocol = start.protocol.as_ref().expect("a shipped Protocol");
    let (_, bytes) = protocol
        .files
        .iter()
        .find(|(path, _)| *path == "panels/dashboard.yaml")
        .expect("the start ships its panel");
    let panel: serde_yaml::Value = serde_yaml::from_slice(bytes).expect("the panel parses");
    let heights: Vec<u64> = panel["hconcat"]
        .as_sequence()
        .expect("two columns")
        .iter()
        .map(|column| {
            column["vconcat"]
                .as_sequence()
                .expect("a column of plots")
                .iter()
                .map(|plot| {
                    plot["height"]
                        .as_u64()
                        .expect("each plot declares its height")
                })
                .sum()
        })
        .collect();
    assert_eq!(heights.len(), 2, "{heights:?}");
    assert_eq!(heights[0], heights[1], "the columns' heights: {heights:?}");
}

/// **Half-width gallery dashboards stay inside the chart pane beside the grid**:
/// every shipped dashboard start opened beside its grid at half width composes
/// to the chart pane's width rather than widening by a hidden tile column,
/// keeps every plot and right-hand legend/colourbar inside the chart pane, and
/// leaves every plot with a positive, uninverted data area.
#[test]
fn half_width_gallery_dashboards_fit_inside_chart_pane_without_right_clipping() {
    let _config = datasets_into_scratch("half_width_gallery_fit");
    for id in [
        starts::PALMER_PENGUINS,
        starts::EPOCH_AI_MODELS,
        starts::ONLINE_RETAIL,
        starts::NYC_YELLOW_TAXI,
        starts::USGS_EARTHQUAKES,
    ] {
        let start = starts::find(id).unwrap_or_else(|| panic!("missing gallery start {id}"));
        let boot = shipped_protocol::boot_start(start)
            .unwrap_or_else(|e| panic!("{id} failed to boot offline: {e}"));
        let mut win = Window::over(boot, runner());
        assert!(
            !win.app.split_is_open(),
            "{id}: gallery start should open full-width by default"
        );
        assert!(
            win.app.canvas_panes().pane("grid").is_none(),
            "{id}: gallery start should not draw a split grid before Split is asked for"
        );
        win.app.open_queue().ask_verb("split-canvas");
        win.settle();
        let panes = win.app.canvas_panes();
        let map_body = panes
            .pane("map")
            .unwrap_or_else(|| panic!("{id}: chart pane did not draw"))
            .body;
        assert!(
            panes.pane("grid").is_some(),
            "{id}: grid pane did not draw beside the dashboard after Split"
        );
        let doc = win.app.chart_doc();
        assert!(
            doc.composed.width as f32 <= map_body.width() + 1.0,
            "{id}: composed page width {} overflowed half-width chart pane {}",
            doc.composed.width,
            map_body.width()
        );
        let plot_rects = win.app.composed_plot_rects();
        assert!(
            plot_rects.len() >= 2,
            "{id}: expected multi-plot gallery dashboard, got {} plot(s)",
            plot_rects.len()
        );
        for (idx, rect) in plot_rects.iter().enumerate() {
            assert!(
                rect.right() <= map_body.right() + 1.0,
                "{id}: plot {idx} right edge {:.1} clipped past chart pane right {:.1}",
                rect.right(),
                map_body.right()
            );
        }
        let page = panes
            .page
            .unwrap_or_else(|| panic!("{id}: composed page rect missing"));
        for (idx, plot) in doc.composed.plots.iter().enumerate() {
            assert!(
                plot.layout.plot_width() > 20.0 && plot.layout.plot_height() > 15.0,
                "{id}: plot {idx} ({}) collapsed or inverted data area ({:.1} x {:.1})",
                plot.path,
                plot.layout.plot_width(),
                plot.layout.plot_height()
            );
            if let Some(band) = plot.legend_right {
                let band_right = page.left() + (band.x + band.width) as f32;
                assert!(
                    band_right <= map_body.right() + 1.0,
                    "{id}: plot {idx} right legend/colourbar edge {:.1} clipped past chart pane right {:.1}",
                    band_right,
                    map_body.right()
                );
            }
        }
    }
}

/// **A gallery dashboard opens with no banner**: these are the first pictures a
/// newcomer meets, so none may raise a chart check, or any other diagnostic,
/// against itself. The earthquake start's own test,
/// `the_earthquake_map_draws_over_countries`, holds what that one opens with.
#[test]
fn gallery_dashboards_open_with_no_banner() {
    let _config = datasets_into_scratch("gallery_no_banner");
    for id in [
        starts::PALMER_PENGUINS,
        starts::NYC_YELLOW_TAXI,
        starts::ONLINE_RETAIL,
        starts::EPOCH_AI_MODELS,
    ] {
        let start = starts::find(id).unwrap_or_else(|| panic!("missing gallery start {id}"));
        let boot = shipped_protocol::boot_start(start)
            .unwrap_or_else(|e| panic!("{id} failed to boot offline: {e}"));
        let mut win = Window::over(boot, runner());
        win.settle();
        let banners = win.banners();
        assert!(banners.is_empty(), "{id} opened with {banners:?}");
        let composed = &win.app.chart_doc().composed;
        assert!(
            composed.plots.len() >= 2,
            "{id} did not land on its dashboard"
        );
        assert!(
            composed.diagnostics.diagnostics.is_empty(),
            "{id}: {:?}",
            composed.diagnostics.lines()
        );
    }
}

/// **Every shipped gallery dashboard draws its headline once**: its panel spec
/// carries it under `meta.title`, which the pane draws as the page's claim, and
/// neither a concat-level `title:` nor any chart's own title says it again. The
/// first chart's title says what that chart plots, and carries the data's
/// credit where its licence asks for one, since a picture of the chart holds
/// the chart's title and not the page's claim.
#[test]
fn every_gallery_dashboard_draws_its_headline_once() {
    let mut checked = 0;
    for start in starts::STARTS {
        let Some(protocol) = start.protocol.as_ref() else {
            continue;
        };
        let (_, bytes) = protocol
            .files
            .iter()
            .find(|(path, _)| *path == "panels/dashboard.yaml")
            .unwrap_or_else(|| panic!("{}: missing panels/dashboard.yaml", start.id));
        let source = std::str::from_utf8(bytes).expect("dashboard yaml is utf-8");
        let parsed = brightfield_spec::parse_spec(source, brightfield_spec::Format::Yaml)
            .unwrap_or_else(|e| panic!("{}: failed to parse panel: {e}", start.id));
        let concat_titles = brightfield_spec::layout::placed_concat_titles(
            &parsed.spec,
            brightfield_spec::layout::Rect::new(0.0, 0.0, 0.0, 0.0),
        );
        assert!(
            concat_titles.is_empty(),
            "{}: gallery dashboard must not declare a concat title above its hero plot: {concat_titles:?}",
            start.id
        );
        let meta_title = parsed
            .spec
            .meta
            .as_ref()
            .and_then(|meta| meta.title.as_deref());
        assert!(
            meta_title.is_some_and(|t| !t.is_empty()),
            "{}: gallery dashboard should preserve its document title under meta.title",
            start.id
        );
        let plots = brightfield_spec::layout::collect_plot_nodes(&parsed.spec);
        let hero_title = plots
            .first()
            .and_then(|(_, plot)| plot.attributes.get("title"))
            .and_then(|v| match v {
                brightfield_spec::ast::SpecValue::String(s) => Some(s.as_str()),
                _ => None,
            });
        assert!(
            hero_title.is_some_and(|t| !t.is_empty()),
            "{}: hero plot should say what it plots",
            start.id
        );
        if matches!(start.id, starts::ONLINE_RETAIL | starts::EPOCH_AI_MODELS) {
            assert!(
                hero_title.is_some_and(|t| t.contains("CC BY 4.0")),
                "{}: a picture of the first chart needs the data's credit",
                start.id
            );
        }
        let claim = meta_title.unwrap_or_default();
        for (_, plot) in &plots {
            if let Some(brightfield_spec::ast::SpecValue::String(title)) =
                plot.attributes.get("title")
            {
                assert!(
                    !title.starts_with(claim),
                    "{}: a chart repeats the claim: {title:?}",
                    start.id
                );
            }
        }
        checked += 1;
    }
    assert_eq!(checked, 5, "expected all five shipped gallery dashboards");
}

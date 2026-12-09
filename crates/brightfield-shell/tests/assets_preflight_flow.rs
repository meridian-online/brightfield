//! A Protocol whose steps need a downloaded asset pack the machine does not have yet: the window
//! opens it calmly, asks before a large download, shows a small one's progress in the title band,
//! and runs once the pack is in.
//!
//! Each test drives a headless window whose runner is the `brightfield-shell` binary cargo built
//! for this suite, so the preflight, the download and the run are real `arc` calls. The packs
//! are served by a local HTTP server from a fixture catalogue (`ARCFORM_ASSETS_CATALOGUE`) into
//! an asset store of the test's own (`ARCFORM_ASSETS_DIR`), and the steps that need them use
//! arc's test-only `pack_probe` operator, which the suite turns on with `ARCFORM_TEST_PACK_PROBE`.
//! Nothing here reaches the network beyond `127.0.0.1`.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use brightfield_shell::asset_confirm::AssetConfirmAction;
use brightfield_shell::design::Mode;
use brightfield_shell::run::Runner;
use brightfield_shell::window::{Boot, MeridianApp};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// How long a preflight, a download and a run may take together before a test calls it hung: a
/// debug build of this binary starting three or four times on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(120);

/// Serialises the tests here: each points the `arc` children at its own catalogue, store and
/// threshold through the process environment.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

/// The configuration folder the trust store reads, set once for the process before any window
/// is built.
fn config_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-assets-flow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        let root = std::fs::canonicalize(&root).expect("the scratch folder resolves");
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        root
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn pack_sha256(file: &str, file_sha: &str) -> String {
    let mut buf = Vec::new();
    buf.extend_from_slice(file.as_bytes());
    buf.push(0);
    buf.extend_from_slice(file_sha.as_bytes());
    buf.push(b'\n');
    sha256_hex(&buf)
}

/// A catalogue entry for a rolling pack of one file served at `url`.
fn pack(url: String, id: &str, bytes: &[u8]) -> Value {
    let file_sha = sha256_hex(bytes);
    json!({
        "id": id,
        "name": format!("Fixture {id}"),
        "description": "Flow test pack",
        "operators": ["pack_probe"],
        "policy": "rolling",
        "revisions": [{
            "rev": "2026-01",
            "released_at": "2026-01-01",
            "source": {
                "Files": [{
                    "rel_path": "data.bin",
                    "url": url,
                    "sha256": file_sha,
                    "download_bytes": bytes.len(),
                }]
            },
            "pack_sha256": pack_sha256("data.bin", &file_sha),
            "licence": "MIT",
            "attribution_url": "https://example.invalid/pack",
        }]
    })
}

/// A Protocol whose `pack_probe` step reads `packs`, then a SQL step making the table its one
/// panel draws: an operator step's Protocol the window runs from its panels.
fn probe_manifest(packs: &[&str]) -> String {
    format!(
        "name: packs\nengine: duckdb\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [{}]\n      out: build/probe.tsv\n  - name: tally\n    sql: models/tally.sql\n",
        packs.join(", ")
    )
}

/// The SQL step's file and the panel, by path in the Protocol's folder.
const PROTOCOL_FILES: &[(&str, &str)] = &[
    (
        "models/tally.sql",
        "CREATE OR REPLACE TABLE \"tally\" AS\nSELECT * FROM (VALUES (1, 2), (2, 4)) AS t(n, m)\n",
    ),
    (
        "panels/tally.yaml",
        "title: Tally\nplot:\n  - mark: dot\n    data: { from: tally }\n    x: n\n    y: m\n",
    ),
];

/// Serves each route's body whole, counting the requests it answers.
struct Server {
    base: String,
    requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Server {
    /// A server answering `routes`; a route's body is sent `slow` (a first chunk, then 512 bytes
    /// every 120 ms) when its flag is set, so a download lasts long enough to be watched.
    fn start(routes: Vec<(String, Vec<u8>, bool)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local server");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicUsize::new(0));
        let (flag, count) = (Arc::clone(&stop), Arc::clone(&requests));
        let routes = Arc::new(routes);
        let handle = thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        count.fetch_add(1, Ordering::SeqCst);
                        let (routes, flag) = (Arc::clone(&routes), Arc::clone(&flag));
                        thread::spawn(move || serve(stream, &routes, &flag));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base: format!("http://{addr}"),
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, route: &str) -> String {
        format!("{}{route}", self.base)
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve(mut stream: TcpStream, routes: &[(String, Vec<u8>, bool)], stop: &AtomicBool) {
    let mut buf = [0u8; 4096];
    let Ok(n) = stream.read(&mut buf) else {
        return;
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let target = req
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    let Some((_, body, slow)) = routes.iter().find(|(path, _, _)| path == target) else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }
    if !slow {
        let _ = stream.write_all(body);
        let _ = stream.flush();
        return;
    }
    let first = body.len().min(4096);
    if stream.write_all(&body[..first]).is_err() {
        return;
    }
    let _ = stream.flush();
    let mut offset = first;
    while offset < body.len() && !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(120));
        let end = (offset + 512).min(body.len());
        if stream.write_all(&body[offset..end]).is_err() {
            return;
        }
        let _ = stream.flush();
        offset = end;
    }
}

/// Holds [`ENV_LOCK`] and puts back each variable it changed when dropped.
struct ScopedEnv {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}

impl ScopedEnv {
    fn lock() -> Self {
        Self {
            _lock: ENV_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            saved: Vec::new(),
        }
    }

    fn set(&mut self, key: &str, value: impl AsRef<std::ffi::OsStr>) {
        if !self.saved.iter().any(|(k, _)| k == key) {
            self.saved.push((key.to_string(), std::env::var_os(key)));
        }
        std::env::set_var(key, value);
    }

    fn remove(&mut self, key: &str) {
        if !self.saved.iter().any(|(k, _)| k == key) {
            self.saved.push((key.to_string(), std::env::var_os(key)));
        }
        std::env::remove_var(key);
    }
}

impl Drop for ScopedEnv {
    fn drop(&mut self) {
        for (key, value) in self.saved.iter().rev() {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

/// A trusted Protocol needing packs, an empty asset store and a catalogue, for one test.
struct Fixture {
    _root: tempfile::TempDir,
    _env: ScopedEnv,
    proto: PathBuf,
    assets: PathBuf,
}

impl Fixture {
    /// `threshold` is the auto-download limit in bytes, `None` for arc's default.
    fn new(catalogue: &Value, packs: &[&str], threshold: Option<u64>) -> Self {
        config_root();
        let mut env = ScopedEnv::lock();
        let root = tempfile::tempdir().expect("tempdir");
        let proto = root.path().join("proto");
        let assets = root.path().join("assets");
        let catalogue_path = root.path().join("catalogue.json");
        std::fs::create_dir_all(&proto).unwrap();
        std::fs::write(&catalogue_path, serde_json::to_vec(catalogue).unwrap()).unwrap();
        std::fs::write(proto.join("arcform.yaml"), probe_manifest(packs)).unwrap();
        for (path, text) in PROTOCOL_FILES {
            let file = proto.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        env.set("ARCFORM_ASSETS_DIR", &assets);
        env.set("ARCFORM_ASSETS_CATALOGUE", &catalogue_path);
        env.set("ARCFORM_DB_DIR", root.path().join("db"));
        env.set("ARCFORM_FETCH_CACHE", root.path().join("fetch-cache"));
        env.set("ARCFORM_TEST_PACK_PROBE", "1");
        env.remove("ARCFORM_OFFLINE");
        match threshold {
            Some(bytes) => env.set("ARCFORM_AUTO_DOWNLOAD_MAX_BYTES", bytes.to_string()),
            None => env.remove("ARCFORM_AUTO_DOWNLOAD_MAX_BYTES"),
        }
        let proto = std::fs::canonicalize(&proto).unwrap();
        brightfield_shell::trust::Store::current()
            .trust(&proto)
            .expect("the Protocol is trusted");
        Self {
            _root: root,
            _env: env,
            proto,
            assets,
        }
    }

    /// A second trusted Protocol beside the first, named `name`, whose one SQL step needs no pack.
    fn another(&self, name: &str) -> PathBuf {
        let dir = self.proto.parent().unwrap().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("arcform.yaml"),
            format!("name: {name}\nengine: duckdb\nsteps:\n  - name: tally\n    sql: models/tally.sql\n"),
        )
        .unwrap();
        for (path, text) in PROTOCOL_FILES {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        brightfield_shell::trust::Store::current()
            .trust(&dir)
            .expect("the second Protocol is trusted");
        dir
    }

    /// Whether the store holds an installed revision of `pack_id`.
    fn installed(&self, pack_id: &str) -> bool {
        std::fs::read_dir(self.assets.join("packs").join(pack_id))
            .is_ok_and(|mut entries| entries.next().is_some())
    }
}

/// A headless window over the fixture's Protocol, given this suite's runner.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    /// Every line of text the title band area drew on any frame so far.
    seen: Vec<String>,
}

impl Window {
    fn open(fixture: &Fixture) -> Self {
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            seen: Vec::new(),
        };
        win.frame();
        win.app
            .open_protocol_path(&win.ctx, &fixture.proto.to_string_lossy());
        win.frame();
        win
    }

    fn frame(&mut self) {
        self.frame_with(Vec::new());
    }

    /// One frame with Escape pressed.
    fn escape(&mut self) {
        self.frame_with(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
    }

    fn frame_with(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut self.seen);
        }
    }

    /// Draw frames until `done` holds, failing after [`PATIENCE`].
    fn until(&mut self, what: &str, mut done: impl FnMut(&MeridianApp) -> bool) {
        let start = Instant::now();
        loop {
            self.frame();
            if done(&self.app) {
                return;
            }
            assert!(
                start.elapsed() < PATIENCE,
                "timed out waiting for {what}; notifications: {:?}",
                self.notes()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn notes(&self) -> Vec<String> {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect()
    }

    fn saw(&self, needle: &str) -> bool {
        self.seen.iter().any(|t| t.contains(needle))
    }
}

fn collect_text(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
    match shape {
        egui::epaint::Shape::Text(text) => out.push(text.galley.text().to_string()),
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text(s, out);
            }
        }
        _ => {}
    }
}

/// Whether nothing the window started for assets or a run is still going.
fn settled(app: &MeridianApp) -> bool {
    !app.asset_work_pending() && !app.run_outstanding()
}

#[test]
fn opening_trusted_protocol_with_missing_large_pack_shows_calm_banner_and_no_modal() {
    let bytes = vec![b'L'; 2048];
    let server = Server::start(vec![("/large.bin".into(), bytes.clone(), false)]);
    let catalogue = json!([pack(server.url("/large.bin"), "large", &bytes)]);
    // A 1 KB threshold makes the 2 KB pack one the analyst is asked about.
    let fixture = Fixture::new(&catalogue, &["large"], Some(1024));
    let mut win = Window::open(&fixture);

    win.until("the open's pack check", |app| {
        !app.asset_work_pending() && app.missing_packs_banner().is_some()
    });

    assert_eq!(
        win.app.open_overlay(),
        None,
        "opening a Protocol never raises a sheet"
    );
    assert_eq!(
        win.app.held_protocol_dir().as_deref(),
        Some(fixture.proto.as_path())
    );
    assert!(win.app.restricted().is_none(), "the Protocol opens trusted");
    let banner = win.app.missing_packs_banner().unwrap();
    assert!(
        banner.contains("Fixture large") && banner.contains("2.0 KB"),
        "the banner names the pack and its size: {banner}"
    );
    win.frame();
    assert!(
        win.saw(&banner),
        "the banner is drawn over the canvas: {banner}"
    );
    assert!(
        win.saw("Download & run"),
        "the banner offers Download & run"
    );
    assert_eq!(server.requests(), 0, "opening downloads nothing");
    assert!(!fixture.installed("large"));
    assert!(!win.app.run_in_progress(), "opening runs nothing");
}

#[test]
fn clicking_run_or_banner_opens_batched_confirm_sheet_and_download_and_run_chains_into_run() {
    let first = vec![b'A'; 2048];
    let second = vec![b'B'; 16 * 1024];
    let server = Server::start(vec![
        ("/first.bin".into(), first.clone(), false),
        ("/second.bin".into(), second.clone(), true),
    ]);
    let catalogue = json!([
        pack(server.url("/first.bin"), "first", &first),
        pack(server.url("/second.bin"), "second", &second),
    ]);
    let fixture = Fixture::new(&catalogue, &["first", "second"], Some(1024));
    let mut win = Window::open(&fixture);
    win.until("the open's pack check", |app| !app.asset_work_pending());

    assert!(win.app.run_protocol(&win.ctx), "Run is taken");
    win.until("the confirmation sheet", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    assert_eq!(server.requests(), 0, "nothing downloads before the answer");
    let sheet = win.app.asset_confirm_sheet().expect("the sheet is open");
    let ids: Vec<&str> = sheet.packs.iter().map(|p| p.pack_id.as_str()).collect();
    assert_eq!(ids, ["first", "second"], "one sheet lists both packs");
    assert_eq!(sheet.download_bytes(), (first.len() + second.len()) as u64);
    assert_eq!(sheet.protocol_dir, fixture.proto);
    assert_eq!(sheet.assets_root, fixture.assets);
    assert!(sheet.free_bytes > 0, "the sheet knows the free space");
    win.frame();
    for words in [
        "Fixture first",
        "Fixture second",
        "SHA-256 verified",
        "Download & run",
    ] {
        assert!(win.saw(words), "the sheet says {words}");
    }

    win.app
        .answer_asset_confirm(&win.ctx, AssetConfirmAction::DownloadAndRun);
    win.until("the download to show", |app| app.asset_download().is_some());
    assert_eq!(win.app.open_overlay(), None, "the sheet closes");
    win.until("the run after the download", settled);

    assert!(
        win.saw("Downloading Fixture"),
        "the title band showed the download"
    );
    assert!(fixture.installed("first") && fixture.installed("second"));
    assert!(
        fixture.proto.join("build/probe.tsv").is_file(),
        "the run went on once the packs were in: {:?}",
        win.notes()
    );
    assert!(
        win.app.missing_packs_banner().is_none(),
        "nothing is missing now"
    );
}

#[test]
fn missing_small_pack_auto_downloads_with_title_band_progress_and_no_modal() {
    let bytes = vec![b's'; 16 * 1024];
    let server = Server::start(vec![("/small.bin".into(), bytes.clone(), true)]);
    let catalogue = json!([pack(server.url("/small.bin"), "small", &bytes)]);
    let fixture = Fixture::new(&catalogue, &["small"], None);
    let mut win = Window::open(&fixture);
    win.until("the open's pack check", |app| !app.asset_work_pending());
    assert!(
        win.app.missing_packs_banner().is_none(),
        "a pack under the threshold needs no banner"
    );
    assert_eq!(server.requests(), 0, "opening downloads nothing");

    assert!(win.app.run_protocol(&win.ctx));
    win.until("the download to show", |app| {
        assert_ne!(app.open_overlay(), Some("asset-confirm"), "no sheet asks");
        app.asset_download().is_some()
    });
    let shown = win.app.asset_download().unwrap();
    assert_eq!(shown.name, "Fixture small");
    win.until("the run after the download", |app| {
        assert_ne!(app.open_overlay(), Some("asset-confirm"), "no sheet asks");
        settled(app)
    });

    assert!(
        win.saw("Downloading Fixture small"),
        "the title band showed the download"
    );
    assert!(fixture.installed("small"));
    assert!(
        fixture.proto.join("build/probe.tsv").is_file(),
        "the run went on once the pack was in: {:?}",
        win.notes()
    );
}

#[test]
fn cancelling_active_download_stops_transfer_and_leaves_protocol_unrun() {
    // Large enough to trickle for several seconds.
    let bytes = vec![b'c'; 64 * 1024];
    let server = Server::start(vec![("/slow.bin".into(), bytes.clone(), true)]);
    let catalogue = json!([pack(server.url("/slow.bin"), "slow", &bytes)]);
    let fixture = Fixture::new(&catalogue, &["slow"], Some(1024));
    let mut win = Window::open(&fixture);
    win.until("the open's pack check", |app| {
        !app.asset_work_pending() && app.missing_packs_banner().is_some()
    });

    assert!(
        win.app.download_and_run(&win.ctx),
        "the banner's Download & run is taken"
    );
    win.until("the confirmation sheet", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    win.app
        .answer_asset_confirm(&win.ctx, AssetConfirmAction::DownloadAndRun);
    win.until("some of the download", |app| {
        app.asset_download().is_some_and(|d| d.downloaded > 0)
    });
    assert!(
        win.app.missing_packs_banner().is_none(),
        "the progress replaces the banner while it downloads"
    );

    win.app.cancel_asset_download(&win.ctx);
    win.until("the cancel to land", |app| app.asset_download().is_none());
    win.until("everything to stop", settled);

    assert!(
        !fixture.installed("slow"),
        "nothing half-downloaded is kept"
    );
    assert!(
        !fixture.proto.join("build/probe.tsv").exists(),
        "the Protocol stays unrun"
    );
    assert!(
        win.app.missing_packs_banner().is_some(),
        "the banner comes back"
    );
    assert!(
        win.app
            .notifications()
            .iter()
            .all(|n| n.severity != meridian_egui::Severity::Error
                && n.severity != meridian_egui::Severity::Warning),
        "a cancel is not an error: {:?}",
        win.notes()
    );
}

#[test]
fn a_sheet_replaced_without_an_answer_lets_the_next_run_ask_again() {
    let bytes = vec![b'R'; 2048];
    let server = Server::start(vec![("/replaced.bin".into(), bytes.clone(), false)]);
    let catalogue = json!([pack(server.url("/replaced.bin"), "replaced", &bytes)]);
    let fixture = Fixture::new(&catalogue, &["replaced"], Some(1024));
    let mut win = Window::open(&fixture);
    win.until("the open's pack check", |app| !app.asset_work_pending());

    assert!(win.app.run_protocol(&win.ctx));
    win.until("the confirmation sheet", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    // Another sheet takes the modal slot, as the close question does, and is closed.
    win.app.open_preferences();
    win.frame();
    win.escape();
    win.until("the slot to empty", |app| app.open_overlay().is_none());

    assert!(win.app.run_protocol(&win.ctx), "Run is taken again");
    win.until("the sheet to ask again", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    assert_eq!(server.requests(), 0, "nothing downloaded unanswered");
}

#[test]
fn a_held_run_that_starts_after_another_protocol_opens_leaves_that_protocol_alone() {
    // Large enough to trickle for several seconds, while the other Protocol runs.
    let bytes = vec![b'H'; 64 * 1024];
    let server = Server::start(vec![("/held.bin".into(), bytes.clone(), true)]);
    let catalogue = json!([pack(server.url("/held.bin"), "held", &bytes)]);
    let fixture = Fixture::new(&catalogue, &["held"], None);
    let other = fixture.another("other");
    let mut win = Window::open(&fixture);
    win.until("the open's pack check", |app| !app.asset_work_pending());

    assert!(win.app.run_protocol(&win.ctx));
    win.until("the download to show", |app| app.asset_download().is_some());
    win.app
        .open_protocol_path(&win.ctx, &other.to_string_lossy());
    win.until("the other Protocol to open", |app| {
        app.held_protocol_dir().as_deref() == Some(other.as_path())
    });
    // The other Protocol runs, and its run's log is what its console shows.
    assert!(win.app.run_protocol(&win.ctx));
    win.until("the other Protocol's run", |app| !app.run_in_progress());
    assert!(
        other.join("build").exists() || win.app.last_run().is_some(),
        "the other Protocol ran: {:?}",
        win.notes()
    );
    let said = (
        win.app.protocol_model().run_log().map(str::to_owned),
        win.app.protocol_model().step_lines().to_vec(),
    );
    assert!(
        said.0.is_some() || !said.1.is_empty(),
        "the other Protocol's run left a log to keep"
    );
    win.until("the first Protocol's run", settled);

    assert!(
        fixture.proto.join("build/probe.tsv").is_file(),
        "the first Protocol ran once its pack was in: {:?}",
        win.notes()
    );
    assert_eq!(
        win.app.held_protocol_dir().as_deref(),
        Some(other.as_path()),
        "the window still holds the other Protocol"
    );
    assert_eq!(
        (
            win.app.protocol_model().run_log().map(str::to_owned),
            win.app.protocol_model().step_lines().to_vec(),
        ),
        said,
        "the first Protocol's run starting left the other Protocol's log alone"
    );
}

#[test]
fn opening_another_protocol_under_the_sheet_closes_it() {
    let bytes = vec![b'O'; 2048];
    let server = Server::start(vec![("/over.bin".into(), bytes.clone(), false)]);
    let catalogue = json!([pack(server.url("/over.bin"), "over", &bytes)]);
    let fixture = Fixture::new(&catalogue, &["over"], Some(1024));
    let other = fixture.another("elsewhere");
    let mut win = Window::open(&fixture);
    win.until("the open's pack check", |app| !app.asset_work_pending());

    assert!(win.app.run_protocol(&win.ctx));
    win.until("the confirmation sheet", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    // An open that does not pass through the sheet, as a Finder open or a dropped file does.
    win.app
        .open_protocol_path(&win.ctx, &other.to_string_lossy());
    win.until("the other Protocol to open", |app| {
        app.held_protocol_dir().as_deref() == Some(other.as_path())
    });
    win.frame();
    assert_eq!(
        win.app.open_overlay(),
        None,
        "the sheet about the Protocol left behind is closed"
    );
    assert_eq!(server.requests(), 0);
}

//! The Downloaded assets sheet and all five entry points into it.
//!
//! Each test drives a headless [`MeridianApp`] whose runner is the compiled
//! `brightfield-shell` binary against a local `127.0.0.1` HTTP fixture server,
//! a fixture catalogue (`ARCFORM_ASSETS_CATALOGUE`), and an isolated asset store
//! (`ARCFORM_ASSETS_DIR`). Nothing reaches the network beyond `127.0.0.1`.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::support::harness::runner;
use brightfield_shell::asset_confirm::AssetConfirmAction;
use brightfield_shell::design::Mode;
use brightfield_shell::downloaded_assets::{
    visible_runtime_bytes, visible_runtime_items, DownloadedAssetsAction,
};
use brightfield_shell::edition::Edition;
use brightfield_shell::window::{Boot, MeridianApp, OPEN_DOWNLOADED_ASSETS};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Generous timeout for debug-build child-process invocations on loaded runners.
const PATIENCE: Duration = Duration::from_secs(120);

/// Serialises tests in this binary because each sets `ARCFORM_*` environment
/// variables inherited by child `arc` processes.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn config_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-downloaded-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "protocols"] {
            std::fs::create_dir_all(root.join(sub)).expect("scratch folder");
        }
        let root = std::fs::canonicalize(&root).expect("canonical scratch");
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

fn revision(url: String, rev: &str, released_at: &str, bytes: &[u8]) -> Value {
    let file_sha = sha256_hex(bytes);
    json!({
        "rev": rev,
        "released_at": released_at,
        "source": {
            "Files": [{
                "rel_path": "data.bin",
                "url": url,
                "sha256": file_sha,
                "download_bytes": bytes.len(),
            }]
        },
        "pack_sha256": pack_sha256("data.bin", &file_sha),
        "licence": "Apache-2.0",
        "attribution_url": "https://example.invalid/pack",
    })
}

fn pack_with_revisions(id: &str, name: &str, policy: &str, revisions: Vec<Value>) -> Value {
    json!({
        "id": id,
        "name": name,
        "description": format!("Fixture pack {id}"),
        "operators": ["pack_probe"],
        "policy": policy,
        "revisions": revisions,
    })
}

struct Server {
    base: String,
    requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start(routes: Vec<(String, Vec<u8>, bool)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local server");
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

struct Fixture {
    _root: tempfile::TempDir,
    _env: ScopedEnv,
    proto: PathBuf,
    assets: PathBuf,
    fetch_cache: PathBuf,
    db_dir: PathBuf,
}

impl Fixture {
    fn new(catalogue: &Value, manifest: &str, threshold: Option<u64>) -> Self {
        config_root();
        let mut env = ScopedEnv::lock();
        let root = tempfile::tempdir().expect("tempdir");
        let home = root.path().join("home");
        let proto = root.path().join("proto");
        let assets = root.path().join("assets");
        let fetch_cache = root.path().join("fetch-cache");
        let db_dir = root.path().join("db");
        let catalogue_path = root.path().join("catalogue.json");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proto).unwrap();
        std::fs::create_dir_all(&fetch_cache).unwrap();
        std::fs::create_dir_all(&db_dir).unwrap();
        std::fs::write(&catalogue_path, serde_json::to_vec(catalogue).unwrap()).unwrap();
        std::fs::write(proto.join("arcform.yaml"), manifest).unwrap();
        for (path, text) in PROTOCOL_FILES {
            let file = proto.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        env.set("HOME", &home);
        env.set("ARCFORM_ASSETS_DIR", &assets);
        env.set("ARCFORM_ASSETS_CATALOGUE", &catalogue_path);
        env.set("ARCFORM_DB_DIR", &db_dir);
        env.set("ARCFORM_FETCH_CACHE", &fetch_cache);
        env.set("ARCFORM_TEST_PACK_PROBE", "1");
        env.remove("ARCFORM_OFFLINE");
        match threshold {
            Some(bytes) => env.set("ARCFORM_AUTO_DOWNLOAD_MAX_BYTES", bytes.to_string()),
            None => env.remove("ARCFORM_AUTO_DOWNLOAD_MAX_BYTES"),
        }
        let proto = std::fs::canonicalize(&proto).unwrap();
        brightfield_shell::trust::Store::current()
            .trust(&proto)
            .expect("trust fixture Protocol");
        Self {
            _root: root,
            _env: env,
            proto,
            assets,
            fetch_cache,
            db_dir,
        }
    }

    /// Populate `fetch_cache` with `count` synthetic cached dataset files so
    /// tests can verify collapsed-by-default presentation and Clear.
    fn seed_fetch_cache(&self, count: usize, bytes_each: usize) {
        let mut index = Vec::new();
        for i in 0..count {
            let payload = vec![b'C'; bytes_each];
            let hash = sha256_hex(&payload);
            let url = format!("https://data.example.invalid/dataset-{i:03}.csv");
            std::fs::write(self.fetch_cache.join(&hash), &payload).unwrap();
            index.push(json!({
                "url": url,
                "sha256": hash,
                "bytes": bytes_each,
                "fetched_at": "2026-12-01T00:00:00Z",
            }));
        }
        std::fs::write(
            self.fetch_cache.join("index.json"),
            serde_json::to_vec(&index).unwrap(),
        )
        .unwrap();
    }

    /// Seed a working database file so Runtime artefacts reports non-zero bytes.
    fn seed_working_db(&self, bytes: usize) {
        std::fs::write(self.db_dir.join("sample.duckdb"), vec![b'D'; bytes]).unwrap();
    }
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    /// How wide the window is drawn.
    width: f32,
    /// Text drawn on the most recent frame.
    frame_text: Vec<String>,
    /// Visual bounding rect + text drawn on the most recent frame.
    frame_rects: Vec<(egui::Rect, String)>,
}

impl Window {
    fn open(fixture: &Fixture) -> Self {
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            width: 1440.0,
            frame_text: Vec::new(),
            frame_rects: Vec::new(),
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

    fn frame_with(&mut self, events: Vec<egui::Event>) {
        self.frame_text.clear();
        self.frame_rects.clear();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width, 900.0),
            )),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut self.frame_text, &mut self.frame_rects);
        }
    }

    fn rect_of(&self, exact: &str) -> egui::Rect {
        self.frame_rects
            .iter()
            .rev()
            .find(|(_, text)| text == exact)
            .map(|(rect, _)| *rect)
            .unwrap_or_else(|| {
                panic!(
                    "expected drawn label {exact:?}; drew: {:?}",
                    self.frame_text
                )
            })
    }

    /// The centre of the lowest drawn `exact` whose centre is above `limit`.
    fn lowest(&self, exact: &str, limit: f32) -> egui::Pos2 {
        self.frame_rects
            .iter()
            .filter(|(rect, text)| text == exact && rect.center().y < limit)
            .map(|(rect, _)| rect.center())
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap_or_else(|| panic!("no {exact:?} above {limit}: {:?}", self.frame_text))
    }

    fn click(&mut self, pos: egui::Pos2) {
        self.frame_with(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.frame();
    }

    fn escape(&mut self) {
        self.frame_with(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.frame();
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&MeridianApp) -> bool) {
        let start = Instant::now();
        loop {
            self.frame();
            if done(&self.app) {
                return;
            }
            assert!(
                start.elapsed() < PATIENCE,
                "timed out waiting for {what}; overlay={:?}; text={:?}",
                self.app.open_overlay(),
                self.frame_text
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn shows(&self, needle: &str) -> bool {
        self.frame_text.iter().any(|t| t.contains(needle))
    }
}

fn collect_text(
    shape: &egui::epaint::Shape,
    out: &mut Vec<String>,
    rects: &mut Vec<(egui::Rect, String)>,
) {
    match shape {
        egui::epaint::Shape::Text(text) => {
            let s = text.galley.text().to_string();
            rects.push((text.visual_bounding_rect(), s.clone()));
            out.push(s);
        }
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text(s, out, rects);
            }
        }
        _ => {}
    }
}

#[test]
fn downloaded_assets_sheet_renders_three_categories_with_operator_packs_expanded_and_caches_collapsed(
) {
    let bytes = vec![b'A'; 4096];
    let server = Server::start(vec![("/pack.bin".into(), bytes.clone(), false)]);
    let catalogue = json!([pack_with_revisions(
        "addr",
        "International addresses",
        "rolling",
        vec![revision(
            server.url("/pack.bin"),
            "2026-01",
            "2026-01-01",
            &bytes
        )],
    )]);
    let manifest =
        "name: packs\nengine: duckdb\nsteps:\n  - name: tally\n    sql: models/tally.sql\n";
    let fixture = Fixture::new(&catalogue, manifest, None);
    // Seed 25 cached datasets and a working DB to verify collapsed-by-default summary.
    fixture.seed_fetch_cache(25, 1024);
    fixture.seed_working_db(2048);

    let mut win = Window::open(&fixture);
    win.app.open_downloaded_assets(&win.ctx);
    win.until("Downloaded assets summary", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.summary.is_some() && !s.loading)
    });
    win.frame();

    assert_eq!(win.app.open_overlay(), Some("downloaded-assets"));
    assert!(win.shows("Downloaded assets"), "title drawn");
    assert!(win.shows("Operator packs"), "Operator packs section shown");
    assert!(
        win.shows("International addresses"),
        "Operator packs expanded by default with pack row"
    );
    assert!(win.shows("Not downloaded"), "pack status shown");
    assert!(
        win.frame_text.iter().any(|t| t == "Download"),
        "primary Download button shown; drew: {:?}",
        win.frame_text
    );
    assert!(
        win.frame_text.iter().any(|t| t == "..."),
        "per-pack overflow menu shown"
    );
    assert!(
        win.shows("Cached datasets"),
        "Cached datasets section shown"
    );
    assert!(
        win.shows("Runtime artefacts"),
        "Runtime artefacts section shown"
    );

    // Collapsed by default: never flood the first view with cached dataset URLs
    // or individual runtime rows.
    let sheet = win.app.downloaded_assets_sheet().unwrap();
    assert!(!sheet.cached_datasets_expanded);
    assert!(!sheet.runtime_artefacts_expanded);
    assert!(
        !win.shows("dataset-000.csv"),
        "collapsed Cached datasets must not list individual cache files on first view"
    );
    assert!(
        !win.shows("Working databases"),
        "collapsed Runtime artefacts must not expand rows on first view"
    );

    // Managed edition omits uv_cache and duckdb_extensions rows.
    let summary = sheet.summary.as_ref().unwrap();
    let managed_ids: Vec<&str> = visible_runtime_items(summary, Edition::Managed)
        .into_iter()
        .map(|i| i.id.as_str())
        .collect();
    assert!(!managed_ids.contains(&"uv_cache"));
    assert!(!managed_ids.contains(&"duckdb_extensions"));
    assert!(
        visible_runtime_bytes(summary, Edition::Managed)
            <= visible_runtime_bytes(summary, Edition::Full)
    );
}

#[test]
fn inspect_reveals_sha256_licence_path_and_per_revision_remove_when_multiple_revisions_installed() {
    let v1 = vec![b'1'; 2048];
    let v2 = vec![b'2'; 3072];
    let v1_sha = pack_sha256("data.bin", &sha256_hex(&v1));
    let v2_sha = pack_sha256("data.bin", &sha256_hex(&v2));
    let server = Server::start(vec![
        ("/v1.bin".into(), v1.clone(), false),
        ("/v2.bin".into(), v2.clone(), false),
    ]);
    let catalogue = json!([pack_with_revisions(
        "weights",
        "Text embeddings",
        "pinned",
        vec![
            revision(server.url("/v2.bin"), "2026-02", "2026-02-01", &v2),
            revision(server.url("/v1.bin"), "2026-01", "2026-01-01", &v1),
        ],
    )]);
    let manifest = format!(
        "name: pinned\nengine: duckdb\npacks:\n  weights:\n    rev: \"2026-01\"\n    sha256: \"{v1_sha}\"\nsteps:\n  - name: tally\n    sql: models/tally.sql\n"
    );
    let fixture = Fixture::new(&catalogue, &manifest, None);

    // Pre-install two pinned revisions via the bridge so multi-revision Inspect and Remove apply.
    for target in ["weights@2026-01", "weights@2026-02"] {
        let mut transfer =
            brightfield_shell::assets::AssetTransfer::pull(&runner(), target, false, || {});
        let deadline = Instant::now() + PATIENCE;
        while transfer.is_active() {
            assert!(Instant::now() < deadline, "pre-install {target} timed out");
            for u in transfer.poll() {
                if let brightfield_shell::assets::AssetTransferUpdate::Failed(msg) = u {
                    panic!("pre-install {target} failed: {msg}");
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    let mut win = Window::open(&fixture);
    win.app.open_downloaded_assets(&win.ctx);
    win.until("summary loaded", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.summary.is_some() && !s.loading)
    });

    // Request row-level Remove when >1 revision is installed: must ask for confirmation first.
    win.app.request_remove_pack(&win.ctx, "weights");
    win.frame();
    let sheet = win.app.downloaded_assets_sheet().unwrap();
    assert_eq!(
        sheet.confirm_remove_pack.as_deref(),
        Some("weights"),
        "row-level Remove confirms when >1 revision is installed"
    );
    assert!(win.shows("Remove all 2 installed revisions"));

    // Expand Inspect for `weights` and wait for inspect report.
    win.app.toggle_inspect_pack(&win.ctx, "weights");
    win.until("inspect report loaded", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.inspect_report.as_ref().is_some_and(|r| r.id == "weights"))
    });
    win.frame();

    for expected in [
        v1_sha.as_str(),
        v2_sha.as_str(),
        "Apache-2.0",
        "pack_probe",
        "2026-01",
        "2026-02",
    ] {
        assert!(
            win.shows(expected),
            "Inspect view must show {expected}; drew: {:?}",
            win.frame_text
        );
    }

    // Per-revision Remove removes only 2026-02, leaving 2026-01 installed.
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::RemoveRevision {
            pack_id: "weights".into(),
            rev: "2026-02".into(),
        },
    );
    win.until("single revision remaining", |app| {
        !app.downloaded_assets_work_pending()
            && app.downloaded_assets_sheet().is_some_and(|s| {
                s.summary.as_ref().is_some_and(|sum| {
                    sum.operator_packs[0].installed_revisions.len() == 1
                        && sum.operator_packs[0].installed_revisions[0].rev == "2026-01"
                })
            })
    });
}

#[test]
fn downloaded_assets_never_edits_open_protocol_yaml() {
    let v1 = vec![b'1'; 2048];
    let v2 = vec![b'2'; 2048];
    let v1_sha = pack_sha256("data.bin", &sha256_hex(&v1));
    let server = Server::start(vec![
        ("/v1.bin".into(), v1.clone(), false),
        ("/v2.bin".into(), v2.clone(), false),
    ]);
    let catalogue = json!([pack_with_revisions(
        "weights",
        "Text embeddings",
        "pinned",
        vec![
            revision(server.url("/v2.bin"), "2026-02", "2026-02-01", &v2),
            revision(server.url("/v1.bin"), "2026-01", "2026-01-01", &v1),
        ],
    )]);
    let manifest = format!(
        "name: pinned\nengine: duckdb\npacks:\n  weights:\n    rev: \"2026-01\"\n    sha256: \"{v1_sha}\"\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [weights]\n      out: build/probe.tsv\n  - name: tally\n    sql: models/tally.sql\n"
    );
    let fixture = Fixture::new(&catalogue, &manifest, None);
    let yaml_path = fixture.proto.join("arcform.yaml");
    let before_bytes = std::fs::read(&yaml_path).unwrap();

    // Pre-install older revision 2026-01 so Update is available.
    let mut transfer =
        brightfield_shell::assets::AssetTransfer::pull(&runner(), "weights@2026-01", false, || {});
    let deadline = Instant::now() + PATIENCE;
    while transfer.is_active() {
        assert!(Instant::now() < deadline);
        let _ = transfer.poll();
        thread::sleep(Duration::from_millis(10));
    }

    let mut win = Window::open(&fixture);
    win.app.open_downloaded_assets(&win.ctx);
    win.until("summary loaded", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.summary.is_some() && !s.loading)
    });

    // Update `weights` through Downloaded assets sheet.
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::Update("weights".into()),
    );
    win.until("update finished", |app| {
        !app.downloaded_assets_work_pending()
            && app.downloaded_assets_sheet().is_some_and(|s| {
                s.summary.as_ref().is_some_and(|sum| {
                    sum.operator_packs[0]
                        .installed_revisions
                        .iter()
                        .any(|r| r.rev == "2026-02")
                })
            })
    });
    assert_eq!(
        std::fs::read(&yaml_path).unwrap(),
        before_bytes,
        "Update in Downloaded assets must never mutate open arcform.yaml"
    );

    // Remove `weights` through Downloaded assets sheet.
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::RemovePack("weights".into()),
    );
    win.until("remove finished", |app| {
        !app.downloaded_assets_work_pending()
            && app.downloaded_assets_sheet().is_some_and(|s| {
                s.summary
                    .as_ref()
                    .is_some_and(|sum| sum.operator_packs[0].installed_revisions.is_empty())
            })
    });
    assert_eq!(
        std::fs::read(&yaml_path).unwrap(),
        before_bytes,
        "Remove in Downloaded assets must never mutate open arcform.yaml"
    );
}

#[test]
fn all_entry_points_open_downloaded_assets_sheet() {
    let bytes = vec![b'S'; 64 * 1024];
    let server = Server::start(vec![("/slow.bin".into(), bytes.clone(), true)]);
    let catalogue = json!([pack_with_revisions(
        "slow",
        "Slow pack",
        "rolling",
        vec![revision(
            server.url("/slow.bin"),
            "2026-01",
            "2026-01-01",
            &bytes
        )],
    )]);
    let manifest = "name: packs\nengine: duckdb\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [slow]\n      out: build/probe.tsv\n  - name: tally\n    sql: models/tally.sql\n";
    // 1 KB threshold makes the 64 KB pack trigger the calm banner and confirm sheet.
    let fixture = Fixture::new(&catalogue, manifest, Some(1024));
    let mut win = Window::open(&fixture);
    win.until("open pack check", |app| {
        !app.asset_work_pending() && app.missing_packs_banner().is_some()
    });

    // 1. Preferences sheet `Manage…` (clicked directly by pointer)
    win.app.open_preferences();
    win.frame();
    win.frame();
    assert_eq!(win.app.open_overlay(), Some("preferences"));
    assert!(
        win.shows("Downloaded assets") && win.shows("Manage\u{2026}"),
        "Preferences shows Downloaded assets summary and Manage… button; drew: {:?}",
        win.frame_text
    );
    let assets_heading = win.rect_of("Downloaded assets");
    let manage_rect = win
        .frame_rects
        .iter()
        .filter(|(rect, text)| text == "Manage\u{2026}" && rect.top() >= assets_heading.top() - 2.0)
        .min_by(|(a, _), (b, _)| a.top().total_cmp(&b.top()))
        .map(|(rect, _)| *rect)
        .expect("Manage… button below Downloaded assets");
    win.click(manage_rect.center());
    assert_eq!(
        win.app.open_overlay(),
        Some("downloaded-assets"),
        "Clicking Preferences Manage… opens Downloaded assets sheet"
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // Missing-pack canvas banner `Manage downloaded assets` (clicked directly by pointer)
    win.frame();
    let banner_manage_rect = win.rect_of("Manage downloaded assets");
    win.click(banner_manage_rect.center());
    assert_eq!(
        win.app.open_overlay(),
        Some("downloaded-assets"),
        "Clicking missing-pack banner Manage downloaded assets opens Downloaded assets sheet"
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // 2. Command palette verb `open-downloaded-assets`
    win.app.open_queue().ask_verb(OPEN_DOWNLOADED_ASSETS);
    win.frame();
    assert_eq!(
        win.app.open_overlay(),
        Some("downloaded-assets"),
        "Command palette verb opens Downloaded assets sheet"
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // 3. macOS App menu via `OpenQueue::ask_downloaded_assets()`
    win.app.open_queue().ask_downloaded_assets();
    win.frame();
    assert_eq!(
        win.app.open_overlay(),
        Some("downloaded-assets"),
        "OpenQueue::ask_downloaded_assets() opens Downloaded assets sheet"
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // 4. Download confirmation sheet `Manage downloaded assets`
    assert!(win.app.run_protocol(&win.ctx));
    win.until("confirm sheet", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    win.frame();
    win.frame();
    assert!(
        win.shows("Manage downloaded assets"),
        "Confirmation sheet offers Manage downloaded assets; drew: {:?}",
        win.frame_text
    );
    win.app
        .answer_asset_confirm(&win.ctx, AssetConfirmAction::ManageAssets);
    win.frame();
    assert_eq!(
        win.app.open_overlay(),
        Some("downloaded-assets"),
        "Confirmation sheet Manage downloaded assets opens Downloaded assets sheet"
    );
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // 5. Title-band active-download click opens Downloaded assets sheet (instead of run log)
    assert!(win.app.run_protocol(&win.ctx));
    win.until("confirm sheet again", |app| {
        app.open_overlay() == Some("asset-confirm")
    });
    win.app
        .answer_asset_confirm(&win.ctx, AssetConfirmAction::DownloadAndRun);
    win.until("active download in title band", |app| {
        app.asset_download().is_some() && app.activity_area_rect().is_some()
    });
    // The readout stands where Run does at rest, with its Cancel at its right end, and Run is
    // not drawn while the download is under way.
    let rect = win.app.activity_area_rect().expect("activity rect");
    assert_eq!(
        win.app.run_control_rect(),
        None,
        "Run is drawn beside the download readout that stands in its place"
    );
    let cancel = win
        .app
        .named_controls()
        .iter()
        .find(|c| c.name == brightfield_shell::window::CANCEL_DOWNLOAD_LABEL)
        .map(|c| c.rect)
        .expect("the download readout keeps its Cancel");
    assert!(
        rect.contains_rect(cancel) && (rect.right() - cancel.right()).abs() < 0.5,
        "Cancel at {cancel:?} is not the right end of the readout at {rect:?}"
    );
    // On a narrow window the readout gives way and covers neither the name nor Share: at each
    // width the three stand in a row, and at the narrowest the readout has shortened.
    let wide = rect.width();
    let mut narrowest = wide;
    for width in [960.0, 640.0, 520.0, 440.0] {
        win.width = width;
        win.frame();
        win.frame();
        let name = win.app.title_name_rect().expect("the name");
        let share = win.app.share_control_rect().expect("Share");
        assert!(
            name.right() <= share.left(),
            "at {width}pt Share at {share:?} covers the name at {name:?}"
        );
        if let Some(readout) = win.app.activity_area_rect() {
            assert!(
                share.right() <= readout.left() && readout.right() <= width,
                "at {width}pt the readout at {readout:?} covers Share at {share:?}"
            );
            narrowest = narrowest.min(readout.width());
        } else {
            narrowest = 0.0;
        }
    }
    assert!(
        narrowest < wide,
        "the readout kept its {wide}pt on a window too narrow for it"
    );
    win.width = 1440.0;
    win.frame();
    win.frame();
    let rect = win.app.activity_area_rect().expect("activity rect");
    // Click on the left/label portion of the title-band activity rect (clear of Cancel).
    win.click(egui::pos2(rect.left() + 40.0, rect.center().y));
    assert_eq!(
        win.app.open_overlay(),
        Some("downloaded-assets"),
        "Clicking title-band active download opens Downloaded assets sheet"
    );

    // Cancel the slow transfer cleanly before dropping.
    win.app.cancel_asset_download(&win.ctx);
    win.until("transfer cancelled", |app| app.asset_download().is_none());
}

#[test]
fn run_waits_for_active_sheet_download_without_duplicating_pull() {
    // Small enough to finish quickly, large enough to be in flight while Run is pressed.
    let bytes = vec![b'W'; 12 * 1024];
    let server = Server::start(vec![("/wait.bin".into(), bytes.clone(), true)]);
    let catalogue = json!([pack_with_revisions(
        "wait",
        "Wait pack",
        "rolling",
        vec![revision(
            server.url("/wait.bin"),
            "2026-01",
            "2026-01-01",
            &bytes
        )],
    )]);
    let manifest = "name: packs\nengine: duckdb\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [wait]\n      out: build/probe.tsv\n  - name: tally\n    sql: models/tally.sql\n";
    let fixture = Fixture::new(&catalogue, manifest, Some(1024));
    let mut win = Window::open(&fixture);
    win.until("open pack check", |app| !app.asset_work_pending());

    // Start a download from the Downloaded assets sheet and close the sheet with Esc.
    win.app.open_downloaded_assets(&win.ctx);
    win.until("summary loaded", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.summary.is_some() && !s.loading)
    });
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::Download("wait".into()),
    );
    win.until("sheet download started", |app| {
        app.asset_download().is_some()
    });
    win.escape();
    assert_eq!(win.app.open_overlay(), None);

    // Press Run while the sheet download is still in flight: Run must wait for
    // the sheet download rather than popping a confirm sheet or spawning a
    // second `arc assets pull`.
    assert!(win.app.run_protocol(&win.ctx));
    // While the run waits, the sheet's transfer holds it back as its own download would, so
    // the readout stands in Run's place. A frame is read only where the run waited on a
    // transfer still under way both before and after it, so the band it drew is the waiting
    // one: once the transfer lands there is nothing to read out, and Run comes back.
    let (mut waited_before, mut waiting_frames) = (false, 0);
    win.until("run completes after single download", |app| {
        assert_ne!(
            app.open_overlay(),
            Some("asset-confirm"),
            "Run must not ask to download a pack already downloading from the sheet"
        );
        let waits = app.run_waits_on_sheet_download() && app.asset_download().is_some();
        if waits && waited_before {
            waiting_frames += 1;
            assert_eq!(
                app.run_control_rect(),
                None,
                "Run gives its place to the readout while its run waits on the transfer"
            );
            assert!(
                app.activity_area_rect().is_some(),
                "the readout is drawn while the run waits"
            );
        }
        waited_before = waits;
        !app.asset_work_pending() && !app.downloaded_assets_work_pending() && !app.run_outstanding()
    });

    assert!(
        waiting_frames > 0,
        "the run was seen waiting on the sheet's transfer"
    );
    assert_eq!(
        server.requests(),
        1,
        "only one HTTP pull must be issued for the pack"
    );
    assert!(
        fixture.proto.join("build/probe.tsv").is_file(),
        "Protocol ran cleanly once the sheet download landed"
    );
}

#[test]
fn cancelling_sheet_download_drops_waiting_run_without_restarting_pull() {
    // Under the default 100 MB auto-download threshold, so if Cancel failed to
    // drop the waiting run it would immediately start a second pull unasked.
    let bytes = vec![b'X'; 64 * 1024];
    let server = Server::start(vec![("/cancel.bin".into(), bytes.clone(), true)]);
    let catalogue = json!([pack_with_revisions(
        "cancel",
        "Cancel pack",
        "rolling",
        vec![revision(
            server.url("/cancel.bin"),
            "2026-01",
            "2026-01-01",
            &bytes
        )],
    )]);
    let manifest = "name: packs\nengine: duckdb\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [cancel]\n      out: build/probe.tsv\n  - name: tally\n    sql: models/tally.sql\n";
    let fixture = Fixture::new(&catalogue, manifest, None);
    let mut win = Window::open(&fixture);
    win.until("open pack check", |app| !app.asset_work_pending());

    // Start a sheet download, close the sheet, press Run while downloading, then Cancel.
    win.app.open_downloaded_assets(&win.ctx);
    win.until("summary loaded", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.summary.is_some() && !s.loading)
    });
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::Download("cancel".into()),
    );
    win.until("sheet download started", |app| {
        app.asset_download().is_some_and(|d| d.downloaded > 0)
    });
    win.escape();

    assert!(win.app.run_protocol(&win.ctx));
    win.frame();
    win.app.cancel_asset_download(&win.ctx);
    win.until("cancel settles", |app| {
        app.asset_download().is_none()
            && !app.asset_work_pending()
            && !app.downloaded_assets_work_pending()
            && !app.run_outstanding()
    });

    assert_eq!(
        server.requests(),
        1,
        "cancelling the sheet download must not let the waiting run start a second pull"
    );
    assert!(
        !fixture.proto.join("build/probe.tsv").exists(),
        "Protocol must stay unrun after Cancel"
    );
}

#[test]
fn sheet_sees_in_flight_run_download_after_switching_protocols() {
    let bytes = vec![b'M'; 64 * 1024];
    let server = Server::start(vec![("/moved.bin".into(), bytes.clone(), true)]);
    let catalogue = json!([pack_with_revisions(
        "moved",
        "Moved pack",
        "rolling",
        vec![revision(
            server.url("/moved.bin"),
            "2026-01",
            "2026-01-01",
            &bytes
        )],
    )]);
    let manifest = "name: packs\nengine: duckdb\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [moved]\n      out: build/probe.tsv\n  - name: tally\n    sql: models/tally.sql\n";
    let fixture = Fixture::new(&catalogue, manifest, None);

    // A second trusted Protocol with no operator steps.
    let other = fixture.proto.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(
        other.join("arcform.yaml"),
        "name: other\nengine: duckdb\nsteps:\n  - name: tally\n    sql: models/tally.sql\n",
    )
    .unwrap();
    for (path, text) in PROTOCOL_FILES {
        let file = other.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    brightfield_shell::trust::Store::current()
        .trust(&other)
        .unwrap();

    let mut win = Window::open(&fixture);
    win.until("open pack check", |app| !app.asset_work_pending());

    // Start Run on Protocol A (auto-downloads `moved`), then switch to Protocol B.
    assert!(win.app.run_protocol(&win.ctx));
    win.until("run download started", |app| {
        app.asset_download().is_some_and(|d| d.downloaded > 0)
    });
    win.app
        .open_protocol_path(&win.ctx, &other.to_string_lossy());
    win.until("switched to Protocol B", |app| {
        app.held_protocol_dir().as_deref() == Some(other.as_path())
    });

    // Open Downloaded assets while Protocol A's download is still in flight:
    // the sheet must show Cancel/inline progress and refuse a duplicate Download.
    win.app.open_downloaded_assets(&win.ctx);
    win.until("summary loaded over Protocol B", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.summary.is_some() && !s.loading)
    });
    win.frame();
    assert!(
        win.shows("Downloading") && win.shows("Cancel"),
        "sheet shows the in-flight download even after switching Protocols; drew: {:?}",
        win.frame_text
    );
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::Download("moved".into()),
    );
    win.frame();
    assert!(
        win.app.asset_download().is_none(),
        "Protocol B must not have acquired a new sheet transfer while Protocol A is downloading"
    );
    assert!(
        !win.app.downloaded_assets_work_pending(),
        "start_sheet_transfer must refuse to spawn a sheet transfer while a run download is active"
    );
    assert_eq!(
        server.requests(),
        1,
        "sheet must not start a duplicate pull for a pack already downloading in another Protocol"
    );

    // Cancel Protocol A's transfer through the sheet's CancelTransfer action.
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::CancelTransfer("moved".into()),
    );
    win.until("background run download cancelled", |app| {
        !app.asset_work_pending() && !app.run_outstanding()
    });
}

#[test]
fn unrelated_protocol_runs_immediately_during_sheet_download_and_survives_cancel() {
    let slow_x = vec![b'X'; 64 * 1024];
    let fast_y = vec![b'Y'; 512];
    let server = Server::start(vec![
        ("/pack_x.bin".into(), slow_x.clone(), true),
        ("/pack_y.bin".into(), fast_y.clone(), false),
    ]);
    let catalogue = json!([
        pack_with_revisions(
            "pack-x",
            "Pack X",
            "rolling",
            vec![revision(
                server.url("/pack_x.bin"),
                "2026-01",
                "2026-01-01",
                &slow_x
            )],
        ),
        pack_with_revisions(
            "pack-y",
            "Pack Y",
            "rolling",
            vec![revision(
                server.url("/pack_y.bin"),
                "2026-01",
                "2026-01-01",
                &fast_y
            )],
        ),
    ]);
    let manifest = "name: packs\nengine: duckdb\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [pack-y]\n      out: build/probe.tsv\n  - name: tally\n    sql: models/tally.sql\n";
    let fixture = Fixture::new(&catalogue, manifest, None);

    // Pre-install `pack-y` so this Protocol needs only an already-installed pack
    // (unrelated to `pack-x`).
    let mut pre = brightfield_shell::assets::AssetTransfer::pull(&runner(), "pack-y", false, || {});
    let deadline = Instant::now() + PATIENCE;
    while pre.is_active() {
        assert!(Instant::now() < deadline, "pre-install pack-y timed out");
        let _ = pre.poll();
        thread::sleep(Duration::from_millis(10));
    }

    let mut win = Window::open(&fixture);
    win.until("open pack check", |app| !app.asset_work_pending());

    // Start a slow sheet download of unrelated `pack-x` and close the sheet.
    win.app.open_downloaded_assets(&win.ctx);
    win.until("summary loaded", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.summary.is_some() && !s.loading)
    });
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::Download("pack-x".into()),
    );
    win.until("sheet download of pack-x started", |app| {
        app.asset_download()
            .is_some_and(|d| d.pack_id == "pack-x" && d.downloaded > 0)
    });
    win.escape();

    // The sheet's download holds no run back, so Run stays drawn at the band's right end, and
    // the download's readout stands left of it with Share left of that.
    win.until("the readout beside Run", |app| {
        app.activity_area_rect().is_some()
    });
    let run = win
        .app
        .run_control_rect()
        .expect("Run is drawn during a download that holds no run back");
    let readout = win.app.activity_area_rect().expect("the readout");
    let share = win.app.share_control_rect().expect("Share");
    assert!(
        share.right() <= readout.left() && readout.right() <= run.left(),
        "Share at {share:?}, the readout at {readout:?} and Run at {run:?} are not in a row"
    );
    assert!(
        win.app.named_controls().iter().any(|c| c.name
            == brightfield_shell::window::CANCEL_DOWNLOAD_LABEL
            && readout.contains_rect(c.rect)),
        "the readout beside Run lost its Cancel"
    );

    // Press Run on the Protocol needing only `pack-y`, then immediately cancel
    // the unrelated `pack-x` sheet download while `pack-y`'s preflight is in
    // flight: the unrelated Protocol must survive the cancel and still run to
    // completion, with no second pull of `pack-x`.
    let requests_before_cancel = server.requests();
    assert!(win.app.run_protocol(&win.ctx));
    win.app.cancel_asset_download(&win.ctx);
    win.until(
        "unrelated Protocol finishes and pack-x cancel settles",
        |app| {
            app.asset_download().is_none()
                && !app.asset_work_pending()
                && !app.downloaded_assets_work_pending()
                && !app.run_outstanding()
        },
    );
    assert!(
        fixture.proto.join("build/probe.tsv").is_file(),
        "Protocol needing pack-y ran to completion despite cancelling unrelated pack-x"
    );
    assert_eq!(
        server.requests(),
        requests_before_cancel,
        "cancelling pack-x must not trigger another download"
    );
}

#[test]
fn remove_and_clear_are_refused_while_a_run_is_in_progress() {
    let installed_bytes = vec![b'I'; 2048];
    let slow_bytes = vec![b'R'; 64 * 1024];
    let server = Server::start(vec![
        ("/installed.bin".into(), installed_bytes.clone(), false),
        ("/slow_run.bin".into(), slow_bytes.clone(), true),
    ]);
    let catalogue = json!([
        pack_with_revisions(
            "installed-pack",
            "Installed pack",
            "rolling",
            vec![revision(
                server.url("/installed.bin"),
                "2026-01",
                "2026-01-01",
                &installed_bytes
            )],
        ),
        pack_with_revisions(
            "slow-run",
            "Slow run pack",
            "rolling",
            vec![revision(
                server.url("/slow_run.bin"),
                "2026-01",
                "2026-01-01",
                &slow_bytes
            )],
        ),
    ]);
    let manifest = "name: packs\nengine: duckdb\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [slow-run]\n      out: build/probe.tsv\n  - name: tally\n    sql: models/tally.sql\n";
    let fixture = Fixture::new(&catalogue, manifest, None);
    fixture.seed_fetch_cache(2, 1024);

    // Pre-install `installed-pack` before starting the run.
    let mut pre =
        brightfield_shell::assets::AssetTransfer::pull(&runner(), "installed-pack", false, || {});
    let deadline = Instant::now() + PATIENCE;
    while pre.is_active() {
        assert!(
            Instant::now() < deadline,
            "pre-install installed-pack timed out"
        );
        let _ = pre.poll();
        thread::sleep(Duration::from_millis(10));
    }
    let installed_dir = fixture.assets.join("packs").join("installed-pack");
    assert!(installed_dir.is_dir(), "pre-installed pack exists on disk");

    let mut win = Window::open(&fixture);
    win.until("open pack check", |app| !app.asset_work_pending());

    // Start a Run whose auto-download holds the run in progress.
    assert!(win.app.run_protocol(&win.ctx));
    win.until("held run downloading", |app| {
        app.asset_download()
            .is_some_and(|d| d.pack_id == "slow-run" && d.downloaded > 0)
    });

    // Open Downloaded assets while the run is in progress.
    win.app.open_downloaded_assets(&win.ctx);
    win.until("summary loaded during run", |app| {
        app.downloaded_assets_sheet()
            .is_some_and(|s| s.summary.is_some() && !s.loading)
    });
    let installed_rev_path = win
        .app
        .downloaded_assets_sheet()
        .and_then(|s| s.summary.as_ref())
        .and_then(|sum| sum.operator_packs.iter().find(|p| p.id == "installed-pack"))
        .and_then(|p| p.installed_revisions.first())
        .map(|r| r.path.clone())
        .expect("pre-installed revision path present in summary");
    assert!(
        installed_rev_path.is_dir(),
        "pre-installed revision dir exists on disk: {}",
        installed_rev_path.display()
    );

    // All destructive actions must be refused while a run is outstanding.
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::RemovePack("installed-pack".into()),
    );
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::RemoveRevision {
            pack_id: "installed-pack".into(),
            rev: "2026-01".into(),
        },
    );
    win.app.perform_downloaded_assets_action(
        &win.ctx,
        DownloadedAssetsAction::ClearCategory("cached-datasets".into()),
    );
    win.frame();

    assert!(
        !win.app.downloaded_assets_work_pending(),
        "no remove or clear job must start while a run is outstanding"
    );
    assert!(
        installed_rev_path.is_dir(),
        "installed pack files must stay intact on disk: {}",
        installed_rev_path.display()
    );
    assert!(
        fixture.fetch_cache.join("index.json").is_file(),
        "cached datasets must stay intact on disk"
    );
    let summary = win
        .app
        .downloaded_assets_sheet()
        .and_then(|s| s.summary.as_ref())
        .expect("summary present");
    assert_eq!(
        summary
            .operator_packs
            .iter()
            .find(|p| p.id == "installed-pack")
            .unwrap()
            .installed_revisions
            .len(),
        1
    );

    // Cancel the held run cleanly.
    win.app.cancel_asset_download(&win.ctx);
    win.until("held run cancelled", |app| {
        app.asset_download().is_none() && !app.asset_work_pending() && !app.run_outstanding()
    });
}

/// **An earlier version of an example is a row under Runtime artefacts**, and
/// a click on its Clear removes the unchanged folder and keeps the changed
/// one, which the row then says.
#[test]
fn earlier_examples_are_listed_and_cleared_from_the_sheet() {
    let fixture = Fixture::new(
        &json!([]),
        "name: packs\nengine: duckdb\nsteps:\n  - name: tally\n    sql: models/tally.sql\n",
        None,
    );
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/earlier-example");
    let examples = brightfield_shell::starts::datasets_dir().join("protocols");
    let _ = std::fs::remove_dir_all(&examples);
    let untouched = examples.join("v4/palmer-penguins");
    let changed = examples.join("v1/palmer-penguins");
    for dir in [&untouched, &changed] {
        copy_tree(&source.join("palmer-penguins"), dir);
    }

    let mut win = Window::open(&fixture);
    win.app.open_downloaded_assets(&win.ctx);
    win.until("the summary", |app| !app.downloaded_assets_work_pending());
    assert!(
        !win.shows("Earlier versions of examples"),
        "collapsed at first"
    );

    let row = |app: &MeridianApp| {
        let summary = app.downloaded_assets_sheet()?.summary.as_ref()?;
        let items = &summary.runtime_artefacts.items;
        items.iter().find(|i| i.id == "earlier_examples").cloned()
    };
    assert!(row(&win.app).expect("the row").bytes > 0);

    // Runtime artefacts is the last category, so its Expand is the lowest.
    let expand = win.lowest("Expand", f32::INFINITY);
    win.click(expand);
    let name = win.rect_of("Earlier versions of examples");
    assert!(
        win.shows("1 is kept because it is open or may hold your changes."),
        "{:?}",
        win.frame_text
    );
    // The row's own Clear is the one level with its name and note.
    let clear = win.lowest("Clear", name.bottom() + 20.0);
    assert!(
        (clear.y - name.center().y).abs() < 20.0,
        "no Clear on the row"
    );
    win.click(clear);
    win.until("the clear", |app| !app.downloaded_assets_work_pending());

    assert!(!untouched.exists(), "the unchanged folder is still there");
    assert!(
        changed.join("arcform.yaml").is_file(),
        "the changed one went"
    );
    let left = row(&win.app).expect("the kept folder still has its row");
    assert_eq!(left.bytes, 0);
    assert!(left.note.is_some());
    let _ = std::fs::remove_dir_all(&examples);
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

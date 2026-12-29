//! End-to-end tests for the `BRIGHTFIELD_RUN_AS_ARC` local downloaded assets
//! bridge, the managed edition's sandbox asset directory, and the
//! `--no-download-assets` guard on [`brightfield_shell::run::Run::begin`].
//!
//! Each integration test drives the compiled `brightfield-shell` binary as
//! `arc` against a local `TcpListener` HTTP server, an isolated `ARCFORM_ASSETS_DIR`,
//! and a fixture catalogue via `ARCFORM_ASSETS_CATALOGUE` — zero external network.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::support::harness::runner;
use brightfield_shell::assets::{
    managed_assets_dir_from, run_asset_action, AssetTransfer, AssetTransferUpdate, AssetsListJob,
    DownloadEvent, OperatorPackStatus, PackInspectReport, PreflightJob, RemoveReport,
};
use brightfield_shell::edition::Edition;
use brightfield_shell::run::Run;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Serialises tests in this binary that temporarily adjust process environment
/// variables inherited by the `arc` child process.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn compute_pack_sha256(files: &[(&str, &str)]) -> String {
    let mut sorted = files.to_vec();
    sorted.sort_unstable();
    let mut buf = Vec::new();
    for (path, sha) in sorted {
        buf.extend_from_slice(path.as_bytes());
        buf.push(0);
        buf.extend_from_slice(sha.as_bytes());
        buf.push(b'\n');
    }
    sha256_hex(&buf)
}

/// Holds [`ENV_LOCK`] and restores modified environment variables on drop.
struct ScopedEnv {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}

impl ScopedEnv {
    fn lock() -> Self {
        let lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self {
            _lock: lock,
            saved: Vec::new(),
        }
    }

    fn record(&mut self, key: &str) {
        if !self.saved.iter().any(|(k, _)| k == key) {
            self.saved.push((key.to_string(), std::env::var_os(key)));
        }
    }

    fn set(&mut self, key: &str, value: impl AsRef<std::ffi::OsStr>) {
        self.record(key);
        std::env::set_var(key, value);
    }

    fn remove(&mut self, key: &str) {
        self.record(key);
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

/// Static-route local HTTP fixture server that counts every request it serves.
struct LocalHttpServer {
    base_url: String,
    requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LocalHttpServer {
    fn start(routes: Vec<(String, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local HTTP fixture server");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicUsize::new(0));
        let stop_flag = Arc::clone(&stop);
        let counter = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        counter.fetch_add(1, Ordering::SeqCst);
                        serve_static(stream, &routes);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url: format!("http://{addr}"),
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, route: &str) -> String {
        format!("{}{route}", self.base_url)
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

impl Drop for LocalHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve_static(mut stream: TcpStream, routes: &[(String, Vec<u8>)]) {
    let mut buf = [0u8; 4096];
    let Ok(n) = stream.read(&mut buf) else {
        return;
    };
    if n == 0 {
        return;
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let target = req
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    if let Some((_, body)) = routes.iter().find(|(path, _)| path == target) {
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body);
    } else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
    let _ = stream.flush();
}

/// Local HTTP server that streams a body slowly so a test can observe live
/// `PackProgress` events and cancel the transfer mid-flight.
struct SlowHttpServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl SlowHttpServer {
    fn start(route: String, body: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind slow HTTP fixture server");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut req_buf = [0u8; 4096];
                        let Ok(n) = stream.read(&mut req_buf) else {
                            continue;
                        };
                        if n == 0 {
                            continue;
                        }
                        let req = String::from_utf8_lossy(&req_buf[..n]);
                        let target = req
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/");
                        if target != route {
                            let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                            continue;
                        }
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        if stream.write_all(header.as_bytes()).is_err() {
                            continue;
                        }
                        let _ = stream.flush();
                        // Send an initial chunk promptly so the first PackProgress arrives,
                        // then trickle slowly until either the client disconnects (cancelled)
                        // or the server stops.
                        let mut offset = 0usize;
                        let first = body.len().min(4096);
                        if stream.write_all(&body[..first]).is_err() {
                            continue;
                        }
                        let _ = stream.flush();
                        offset += first;
                        while offset < body.len() && !stop_flag.load(Ordering::Relaxed) {
                            thread::sleep(Duration::from_millis(120));
                            let end = (offset + 512).min(body.len());
                            if stream.write_all(&body[offset..end]).is_err() {
                                break;
                            }
                            let _ = stream.flush();
                            offset = end;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url: format!("http://{addr}"),
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, route: &str) -> String {
        format!("{}{route}", self.base_url)
    }
}

impl Drop for SlowHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn single_file_pack(
    url: String,
    id: &str,
    policy: &str,
    rev: &str,
    file: &str,
    bytes: &[u8],
) -> Value {
    let file_sha = sha256_hex(bytes);
    let pack_sha = compute_pack_sha256(&[(file, &file_sha)]);
    json!({
        "id": id,
        "name": format!("Fixture {id}"),
        "description": "Integration test pack",
        "operators": ["pack_probe"],
        "policy": policy,
        "revisions": [{
            "rev": rev,
            "released_at": "2026-01-01",
            "source": {
                "Files": [{
                    "rel_path": file,
                    "url": url,
                    "sha256": file_sha,
                    "download_bytes": bytes.len(),
                }]
            },
            "pack_sha256": pack_sha,
            "licence": "MIT",
            "attribution_url": "https://example.invalid/pack",
        }]
    })
}

fn probe_manifest(packs: &str, pins: &str) -> String {
    format!(
        "name: packs\nengine: duckdb\n{pins}steps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [{packs}]\n      out: build/probe.tsv\n"
    )
}

/// Isolated directories and environment for one bridge test.
struct FixtureWorkspace {
    _root: tempfile::TempDir,
    _env: ScopedEnv,
    proto: PathBuf,
    assets_dir: PathBuf,
}

impl FixtureWorkspace {
    fn new(catalogue: &Value, manifest: Option<&str>) -> Self {
        let mut env = ScopedEnv::lock();
        let root = tempfile::tempdir().expect("tempdir");
        let home = root.path().join("home");
        let proto = root.path().join("proto");
        let assets_dir = root.path().join("assets");
        let db_dir = root.path().join("db");
        let fetch_cache = root.path().join("fetch-cache");
        let catalogue_path = root.path().join("catalogue.json");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proto).unwrap();
        std::fs::write(
            &catalogue_path,
            serde_json::to_vec_pretty(catalogue).unwrap(),
        )
        .unwrap();
        if let Some(yaml) = manifest {
            std::fs::write(proto.join("arcform.yaml"), yaml).unwrap();
        }
        env.set("HOME", &home);
        env.set("ARCFORM_ASSETS_DIR", &assets_dir);
        env.set("ARCFORM_ASSETS_CATALOGUE", &catalogue_path);
        env.set("ARCFORM_DB_DIR", &db_dir);
        env.set("ARCFORM_FETCH_CACHE", &fetch_cache);
        env.set("ARCFORM_TEST_PACK_PROBE", "1");
        env.remove("ARCFORM_OFFLINE");
        env.remove("ARCFORM_AUTO_DOWNLOAD_MAX_BYTES");
        Self {
            _root: root,
            _env: env,
            proto,
            assets_dir,
        }
    }

    fn set_env(&mut self, key: &str, value: &str) {
        self._env.set(key, value);
    }
}

#[test]
fn managed_edition_assets_dir_resolves_inside_application_support_container() {
    let container = Path::new("/Users/example/Library/Containers/online.meridian.brightfield/Data");
    assert_eq!(
        managed_assets_dir_from(Edition::Managed, Some(container)),
        Some(container.join("Library/Application Support/Brightfield/assets"))
    );
    assert_eq!(managed_assets_dir_from(Edition::Managed, None), None);
    assert_eq!(
        managed_assets_dir_from(Edition::Managed, Some(Path::new(""))),
        None
    );
    assert_eq!(
        managed_assets_dir_from(Edition::Full, Some(container)),
        None
    );
}

#[test]
fn run_begin_always_passes_no_download_assets_and_never_downloads_silently() {
    // A tiny 64-byte pack sits well below the 100 MB auto-download threshold,
    // so an `arc run` without `--no-download-assets` would fetch it silently.
    let bytes = vec![b'a'; 64];
    let server = LocalHttpServer::start(vec![("/tiny.bin".to_string(), bytes.clone())]);
    let catalogue = json!([single_file_pack(
        server.url("/tiny.bin"),
        "tiny-pack",
        "rolling",
        "2026-01",
        "tiny.bin",
        &bytes,
    )]);
    let manifest = probe_manifest("tiny-pack", "");
    let ws = FixtureWorkspace::new(&catalogue, Some(&manifest));

    let finished = Run::begin(&runner(), &ws.proto, || {}).wait();

    assert!(
        !finished.succeeded,
        "Run::begin must refuse a missing pack rather than downloading it silently:\n{}",
        finished.log
    );
    assert_eq!(
        server.requests(),
        0,
        "Run::begin touched the network despite --no-download-assets:\n{}",
        finished.log
    );
    assert!(
        finished.log.contains("tiny-pack"),
        "missing-pack refusal must name the missing pack:\n{}",
        finished.log
    );
    assert!(
        finished.log.contains("arc assets pull"),
        "missing-pack refusal must guide the reader to `arc assets pull`:\n{}",
        finished.log
    );
}

/// A preview reads this refusal by its words and by the record it does not leave
/// (`preview_writes::past_a_missing_pack`), so both are held to what the pinned arc does.
#[test]
fn a_run_arc_refuses_for_a_missing_pack_says_so_in_these_words() {
    let bytes = vec![b'a'; 64];
    let server = LocalHttpServer::start(vec![("/tiny.bin".to_string(), bytes.clone())]);
    let catalogue = json!([single_file_pack(
        server.url("/tiny.bin"),
        "tiny-pack",
        "rolling",
        "2026-01",
        "tiny.bin",
        &bytes,
    )]);
    let manifest = probe_manifest("tiny-pack", "");
    let ws = FixtureWorkspace::new(&catalogue, Some(&manifest));

    let finished = Run::begin(&runner(), &ws.proto, || {}).wait();

    assert!(!finished.succeeded, "{}", finished.log);
    assert!(
        finished
            .log
            .contains(brightfield_shell::preview_writes::ARC_REFUSES_A_DOWNLOAD),
        "arc's refusal is worded otherwise:\n{}",
        finished.log
    );
    assert_eq!(finished.record, None, "arc refuses before its first step");
}

#[test]
fn preflight_job_parses_missing_packs_and_free_bytes() {
    let small = vec![b's'; 512];
    let big = vec![b'b'; 2048];
    let have = b"already-installed".to_vec();
    let pinned = b"model-weights".to_vec();
    let server = LocalHttpServer::start(vec![
        ("/small.bin".to_string(), small.clone()),
        ("/big.bin".to_string(), big.clone()),
        ("/have.bin".to_string(), have.clone()),
        ("/pinned.bin".to_string(), pinned.clone()),
    ]);
    let catalogue = json!([
        single_file_pack(
            server.url("/small.bin"),
            "small",
            "rolling",
            "2026-01",
            "a.bin",
            &small
        ),
        single_file_pack(
            server.url("/big.bin"),
            "big",
            "rolling",
            "2026-01",
            "a.bin",
            &big
        ),
        single_file_pack(
            server.url("/have.bin"),
            "have",
            "rolling",
            "2026-01",
            "a.bin",
            &have
        ),
        single_file_pack(
            server.url("/pinned.bin"),
            "weights",
            "pinned",
            "2026-01",
            "a.bin",
            &pinned
        ),
    ]);
    let unknown_sha = "f".repeat(64);
    let manifest = probe_manifest(
        "small, big, have, weights",
        &format!("packs:\n  weights:\n    rev: \"2099-01\"\n    sha256: \"{unknown_sha}\"\n"),
    );
    let mut ws = FixtureWorkspace::new(&catalogue, Some(&manifest));
    ws.set_env("ARCFORM_AUTO_DOWNLOAD_MAX_BYTES", "1024");

    // Pre-install `have` through the bridge so preflight classifies it as satisfied.
    let mut pull = AssetTransfer::pull(&runner(), "have", false, || {});
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut completed = false;
    while pull.is_active() {
        assert!(Instant::now() < deadline, "pre-install pull timed out");
        for update in pull.poll() {
            if matches!(update, AssetTransferUpdate::Finished) {
                completed = true;
            } else if let AssetTransferUpdate::Failed(msg) = update {
                panic!("pre-install pull failed: {msg}");
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(completed, "pre-install pull did not report Finished");

    let requests_before = server.requests();
    let woken = Arc::new(AtomicUsize::new(0));
    let woken_cb = Arc::clone(&woken);
    let report = PreflightJob::begin(&runner(), &ws.proto, move || {
        woken_cb.fetch_add(1, Ordering::SeqCst);
    })
    .wait()
    .expect("PreflightJob should succeed");

    assert_eq!(
        server.requests(),
        requests_before,
        "preflight must not touch the network"
    );
    assert!(
        woken.load(Ordering::SeqCst) >= 1,
        "wake callback did not fire"
    );
    assert_eq!(report.threshold_bytes, 1024);
    assert!(
        report.free_bytes > 0,
        "expected non-zero free_bytes, got {}",
        report.free_bytes
    );
    assert_eq!(
        report
            .satisfied
            .iter()
            .map(|p| p.pack_id.as_str())
            .collect::<Vec<_>>(),
        vec!["have"]
    );
    assert_eq!(
        report
            .auto_download
            .iter()
            .map(|p| p.pack_id.as_str())
            .collect::<Vec<_>>(),
        vec!["small"]
    );
    assert_eq!(
        report
            .confirm_required
            .iter()
            .map(|p| p.pack_id.as_str())
            .collect::<Vec<_>>(),
        vec!["big"]
    );
    assert_eq!(report.unknown_pins.len(), 1);
    assert_eq!(report.unknown_pins[0].pack_id, "weights");
    assert_eq!(report.unknown_pins[0].rev, "2099-01");
}

#[test]
fn asset_transfer_streams_ndjson_progress_and_cancel_kills_child_cleanly() {
    let body = vec![b'z'; 64 * 1024];
    let server = SlowHttpServer::start("/slow.bin".to_string(), body.clone());
    let catalogue = json!([single_file_pack(
        server.url("/slow.bin"),
        "slow-pack",
        "rolling",
        "2026-01",
        "slow.bin",
        &body,
    )]);
    let ws = FixtureWorkspace::new(&catalogue, None);

    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_cb = Arc::clone(&wakes);
    let mut transfer = AssetTransfer::pull(&runner(), "slow-pack", false, move || {
        wakes_cb.fetch_add(1, Ordering::SeqCst);
    });

    let mut saw_start = false;
    let mut saw_progress = false;
    let progress_deadline = Instant::now() + Duration::from_secs(30);
    while !saw_progress {
        assert!(
            Instant::now() < progress_deadline,
            "timed out waiting for PackProgress (saw_start={saw_start})"
        );
        for update in transfer.poll() {
            match update {
                AssetTransferUpdate::Event(DownloadEvent::PackStart { pack_id, .. }) => {
                    assert_eq!(pack_id, "slow-pack");
                    saw_start = true;
                }
                AssetTransferUpdate::Event(DownloadEvent::PackProgress {
                    pack_id,
                    downloaded_bytes,
                    total_bytes,
                    ..
                }) => {
                    assert_eq!(pack_id, "slow-pack");
                    assert!(downloaded_bytes > 0);
                    assert_eq!(total_bytes, body.len() as u64);
                    saw_progress = true;
                }
                AssetTransferUpdate::Failed(msg) => {
                    panic!("slow transfer failed before cancel: {msg}");
                }
                AssetTransferUpdate::Finished => {
                    panic!("slow transfer finished before cancel could fire");
                }
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(saw_start, "PackStart should precede PackProgress");
    assert!(
        wakes.load(Ordering::SeqCst) >= 1,
        "wake callback did not fire"
    );

    let cancel_started = Instant::now();
    transfer.cancel();

    let mut saw_cancelled = false;
    let cancel_deadline = Instant::now() + Duration::from_secs(5);
    while transfer.is_active() {
        assert!(
            Instant::now() < cancel_deadline,
            "cancelled AssetTransfer child did not exit promptly"
        );
        for update in transfer.poll() {
            if matches!(update, AssetTransferUpdate::Cancelled) {
                saw_cancelled = true;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        saw_cancelled,
        "cancel must emit AssetTransferUpdate::Cancelled"
    );
    assert!(
        cancel_started.elapsed() < Duration::from_secs(5),
        "cancel took {:?}",
        cancel_started.elapsed()
    );

    let packs_dir = ws.assets_dir.join("packs").join("slow-pack");
    assert!(
        !packs_dir.exists()
            || std::fs::read_dir(&packs_dir)
                .map(|mut d| d.next().is_none())
                .unwrap_or(true),
        "cancelled download must leave packs/ clean, found {}",
        packs_dir.display()
    );
}

#[test]
fn assets_list_and_action_jobs_round_trip_install_inspect_and_remove() {
    let body = b"round-trip-pack-payload".to_vec();
    let server = LocalHttpServer::start(vec![("/pack.bin".to_string(), body.clone())]);
    let catalogue = json!([single_file_pack(
        server.url("/pack.bin"),
        "demo-pack",
        "rolling",
        "2026-01",
        "demo.bin",
        &body,
    )]);
    let manifest = probe_manifest("demo-pack", "");
    let ws = FixtureWorkspace::new(&catalogue, Some(&manifest));

    // Before pull: AssetsListJob reports NotDownloaded.
    let before = AssetsListJob::begin(&runner(), Some(&ws.proto), || {})
        .wait()
        .expect("AssetsListJob before pull");
    assert_eq!(before.operator_packs.len(), 1);
    assert_eq!(before.operator_packs[0].id, "demo-pack");
    assert_eq!(
        before.operator_packs[0].status,
        OperatorPackStatus::NotDownloaded
    );
    assert!(
        before.operator_packs[0].protocol_pin_status.is_some(),
        "expected protocol_pin_status when --protocol is passed"
    );

    // Pull via AssetTransfer and observe PackStart -> PackComplete -> Finished.
    let mut transfer = AssetTransfer::pull(&runner(), "demo-pack", false, || {});
    let mut saw_complete = false;
    let mut saw_finished = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    while transfer.is_active() {
        assert!(Instant::now() < deadline, "pull timed out");
        for update in transfer.poll() {
            match update {
                AssetTransferUpdate::Event(DownloadEvent::PackComplete {
                    pack_id, rev, ..
                }) => {
                    assert_eq!(pack_id, "demo-pack");
                    assert_eq!(rev, "2026-01");
                    saw_complete = true;
                }
                AssetTransferUpdate::Finished => saw_finished = true,
                AssetTransferUpdate::Failed(msg) => panic!("pull failed: {msg}"),
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(saw_complete && saw_finished);

    // Inspect via run_asset_action.
    let inspect_json = run_asset_action(&runner(), &["inspect", "demo-pack", "--json"], || {})
        .wait()
        .expect("inspect action should succeed");
    let inspect: PackInspectReport =
        serde_json::from_str(&inspect_json).expect("inspect JSON parses");
    assert_eq!(inspect.id, "demo-pack");
    assert_eq!(inspect.status, OperatorPackStatus::InstalledCurrent);
    assert_eq!(inspect.installed_revisions.len(), 1);
    assert!(inspect.installed_revisions[0].healthy);

    // Remove via run_asset_action.
    let remove_json = run_asset_action(&runner(), &["remove", "demo-pack", "--json"], || {})
        .wait()
        .expect("remove action should succeed");
    let removed: RemoveReport = serde_json::from_str(&remove_json).expect("remove JSON parses");
    assert_eq!(removed.pack_id, "demo-pack");
    assert_eq!(removed.removed_revisions, vec!["2026-01"]);

    // After remove: AssetsListJob reports NotDownloaded again.
    let after = AssetsListJob::begin(&runner(), None, || {})
        .wait()
        .expect("AssetsListJob after remove");
    assert_eq!(
        after.operator_packs[0].status,
        OperatorPackStatus::NotDownloaded
    );
}

#[test]
fn tests_run_preflights_packs_without_downloading_and_catches_removal_after_run() {
    use brightfield_shell::protocol_tests::{TestOutcome, TestsRun};

    let body = b"pack-preflight-test-payload".to_vec();
    let server = LocalHttpServer::start(vec![("/pack.bin".to_string(), body.clone())]);
    let catalogue = json!([single_file_pack(
        server.url("/pack.bin"),
        "demo-pack",
        "rolling",
        "2026-01",
        "demo.bin",
        &body,
    )]);
    let manifest = probe_manifest("demo-pack", "");
    let ws = FixtureWorkspace::new(&catalogue, Some(&manifest));
    std::fs::write(
        ws.proto.join("tests.yaml"),
        "- name: probe_smoke\n  risk: Probe step fails when pack is installed\n  checks:\n    - SELECT 1 WHERE 1 = 0\n",
    )
    .expect("write tests.yaml");

    // 1. Before pack is installed: TestsRun refuses without touching HTTP.
    let before = TestsRun::begin(&runner(), &ws.proto, None, || {}).wait();
    assert!(
        !before.succeeded,
        "TestsRun must refuse when pack is missing"
    );
    assert_eq!(
        server.requests(),
        0,
        "TestsRun must not let arc test download missing packs unseen"
    );
    let err = before
        .error
        .as_deref()
        .expect("missing pack refusal must populate error");
    assert!(
        err.contains("Fixture demo-pack") || err.contains("demo-pack"),
        "refusal should name the missing pack: {err}"
    );

    // 2. Install pack via AssetTransfer and run both `Run` (populates build/ cache) and `TestsRun`.
    let mut transfer = AssetTransfer::pull(&runner(), "demo-pack", false, || {});
    let deadline = Instant::now() + Duration::from_secs(30);
    while transfer.is_active() {
        assert!(Instant::now() < deadline, "pull timed out");
        let _ = transfer.poll();
        thread::sleep(Duration::from_millis(10));
    }
    let pulls_after_install = server.requests();
    assert!(pulls_after_install > 0, "AssetTransfer should fetch pack");

    let run_done = Run::begin(&runner(), &ws.proto, || {}).wait();
    assert!(
        run_done.succeeded,
        "Run should succeed with pack installed: {}",
        run_done.log
    );

    let passed = TestsRun::begin(&runner(), &ws.proto, None, || {}).wait();
    assert!(
        passed.error.is_none() && passed.succeeded,
        "TestsRun should succeed once pack is installed: error={:?} log={}",
        passed.error,
        passed.log
    );
    assert_eq!(passed.results.len(), 1);
    assert_eq!(passed.results[0].outcome, TestOutcome::Passed);

    // 3. Remove the pack AFTER a cached Protocol run exists in build/:
    // TestsRun must still catch the missing pack and refuse with zero new HTTP requests.
    let _ = run_asset_action(&runner(), &["remove", "demo-pack", "--json"], || {})
        .wait()
        .expect("remove pack");
    let after_remove = TestsRun::begin(&runner(), &ws.proto, None, || {}).wait();
    assert!(
        !after_remove.succeeded && after_remove.error.is_some(),
        "TestsRun must refuse after pack removal even when build/ has a prior run"
    );
    assert_eq!(
        server.requests(),
        pulls_after_install,
        "TestsRun must not re-download removed pack unseen"
    );
}

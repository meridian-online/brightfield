//! End-to-end event-wiring and zero-private-data-leakage tests for opt-in
//! telemetry driven through a real `MeridianApp` against a local capture server.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Value};

use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::{OpenQueue, OpenRequest};
use brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR;
use brightfield_shell::run::Runner;
use brightfield_shell::telemetry::{Telemetry, TelemetryConfig};
use brightfield_shell::window::{Boot, MeridianApp};

struct CaptureServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    events: Arc<Mutex<Vec<Value>>>,
    bodies: Arc<Mutex<Vec<String>>>,
    handle: Option<JoinHandle<()>>,
}

impl CaptureServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local capture server");
        listener.set_nonblocking(true).expect("set_nonblocking");
        let addr = listener.local_addr().expect("local_addr");
        let stop = Arc::new(AtomicBool::new(false));
        let events = Arc::new(Mutex::new(Vec::new()));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let stop_bg = Arc::clone(&stop);
        let events_bg = Arc::clone(&events);
        let bodies_bg = Arc::clone(&bodies);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => serve_one(&mut stream, &events_bg, &bodies_bg),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            addr,
            stop,
            events,
            bodies,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn events(&self) -> Vec<Value> {
        self.events.lock().unwrap().clone()
    }

    fn bodies(&self) -> Vec<String> {
        self.bodies.lock().unwrap().clone()
    }
}

impl Drop for CaptureServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn serve_one(
    stream: &mut TcpStream,
    events: &Arc<Mutex<Vec<Value>>>,
    bodies: &Arc<Mutex<Vec<String>>>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut raw = Vec::new();
    let mut header_end = None;
    let mut buf = [0u8; 4096];
    while header_end.is_none() {
        let Ok(n) = stream.read(&mut buf) else { return };
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = Some(pos + 4);
        }
    }
    let header_end = header_end.unwrap();
    let headers_str = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let content_len: usize = headers_str
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while raw.len() < header_end + content_len {
        let Ok(n) = stream.read(&mut buf) else { return };
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let body = String::from_utf8_lossy(&raw[header_end..raw.len().min(header_end + content_len)])
        .to_string();
    bodies.lock().unwrap().push(body.clone());

    let mut results = serde_json::Map::new();
    if let Ok(parsed) = serde_json::from_str::<Value>(&body) {
        if let Some(batch) = parsed.get("batch").and_then(Value::as_array) {
            let mut guard = events.lock().unwrap();
            for ev in batch {
                if let Some(uuid) = ev.get("uuid").and_then(Value::as_str) {
                    results.insert(uuid.to_string(), json!({"result": "ok"}));
                }
                guard.push(ev.clone());
            }
        }
    }
    let resp_body = json!({"results": results}).to_string();
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        resp_body.len(),
        resp_body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn telemetry_for(config_dir: &Path, server_url: String) -> Telemetry {
    Telemetry::open(TelemetryConfig {
        config_dir: config_dir.to_path_buf(),
        api_key: Some("phc_test_events_key".to_string()),
        host: server_url,
        app_version: "0.1.9".to_string(),
        edition: "full",
        arch: "aarch64",
        region: Some("AU".to_string()),
        managed_off: false,
        request_timeout_secs: 2,
        poll_interval: Duration::from_secs(60),
    })
}

struct WindowHarness {
    app: MeridianApp,
    queue: OpenQueue,
    ctx: egui::Context,
    time: f64,
}

impl WindowHarness {
    fn new(telemetry: Telemetry, root: &Path) -> Self {
        let exports_dir = root.join("exports");
        let protocols_dir = root.join("protocols");
        let db_dir = root.join("arcform-db");
        let history_dir = root.join("arcform-history");
        for d in [&exports_dir, &protocols_dir, &db_dir, &history_dir] {
            let _ = std::fs::create_dir_all(d);
        }
        std::env::set_var(PROTOCOLS_DIR_VAR, &protocols_dir);
        std::env::set_var("ARCFORM_DB_DIR", &db_dir);
        std::env::set_var("ARCFORM_HISTORY_DIR", &history_dir);

        let queue = OpenQueue::default();
        let app = MeridianApp::headless(Boot::empty(), Mode::Light)
            .opening_from(queue.clone())
            .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
            .exporting_pictures_to(exports_dir)
            .with_telemetry(telemetry);
        let mut h = Self {
            app,
            queue,
            ctx: egui::Context::default(),
            time: 0.0,
        };
        h.step();
        h
    }

    fn step(&mut self) {
        for _ in 0..3 {
            self.time += 0.016;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 820.0),
                )),
                time: Some(self.time),
                ..Default::default()
            };
            let _ = self.ctx.run_ui(input, |ui| {
                self.app.draw(ui);
            });
        }
    }

    fn click(&mut self, pos: egui::Pos2) {
        for pressed in [true, false] {
            self.time += 0.016;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 820.0),
                )),
                time: Some(self.time),
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let _ = self.ctx.run_ui(input, |ui| {
                self.app.draw(ui);
            });
        }
        self.step();
    }

    fn wait_for_run(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        while self.app.run_in_progress() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for Protocol run"
            );
            thread::sleep(Duration::from_millis(15));
            self.step();
        }
        self.step();
    }

    fn wait_for_report_export(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        while self.app.report_export_in_progress() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for report PDF export"
            );
            thread::sleep(Duration::from_millis(15));
            self.step();
        }
        self.step();
    }

    fn press_key(&mut self, key: egui::Key) {
        self.time += 0.016;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            time: Some(self.time),
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = self.ctx.run_ui(input, |ui| {
            self.app.draw(ui);
        });
        self.step();
    }
}

fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn undecided_window_emits_zero_requests_when_opening_file_and_chart() {
    let _guard = serial();
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("sample.csv");
    std::fs::write(&csv, "x,y\n1,10\n2,20\n3,30\n").unwrap();

    let t = telemetry_for(&dir.path().join("cfg"), server.url());
    let mut win = WindowHarness::new(t, dir.path());
    win.queue.push(OpenRequest::Path(csv));
    win.step();
    win.app.telemetry().flush();
    assert!(server.events().is_empty());
    win.app.shutdown_telemetry();
}

#[test]
fn enabled_window_emits_expected_events_and_leaks_no_private_sentinels() {
    let _guard = serial();
    const SENTINEL_FOLDER: &str = "SECRET_FOLDER_X9";
    const SENTINEL_FILE: &str = "secret_file_q7.csv";
    const SENTINEL_COL: &str = "SECRET_COL_Z4";
    const SENTINEL_VAL: &str = "SECRET_VAL_K2";

    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let secret_dir = dir.path().join(SENTINEL_FOLDER);
    std::fs::create_dir_all(&secret_dir).unwrap();
    let secret_csv = secret_dir.join(SENTINEL_FILE);
    std::fs::write(
        &secret_csv,
        format!("{SENTINEL_COL},amount\n{SENTINEL_VAL},10\n{SENTINEL_VAL}_2,25\n"),
    )
    .unwrap();
    let missing_file = secret_dir.join("missing_secret_q7.parquet");

    let cfg_dir = dir.path().join("cfg");
    let t = telemetry_for(&cfg_dir, server.url());
    t.opt_in().unwrap();
    let mut win = WindowHarness::new(t, dir.path());

    // 1. Trigger a refused menu command on the front door (Export chart picture requires a chart).
    win.queue.ask_verb("export-chart-picture");
    win.step();

    // 2. Open a missing file to trigger file_open_failed without leaking path/name.
    win.queue.push(OpenRequest::Path(missing_file));
    win.step();

    // 3. Open the real CSV carrying distinctive sentinel names & cell values.
    win.queue.push(OpenRequest::Path(secret_csv));
    win.step();

    // 4. Reloading the already-open data file must not emit a duplicate file_opened or chart_made.
    win.queue.ask_verb("reload-data");
    win.step();

    // 5. Switch to the generated chart, switch stages via ribbon verbs, and export as a PNG.
    win.queue.ask_verb("show-chart");
    win.step();
    win.queue
        .ask_verb(brightfield_keys::ribbon::Stage::Publish.tab_verb());
    win.step();
    win.queue.ask_verb("export-chart-picture");
    win.step();

    win.app.telemetry().flush();

    let captured = server.events();
    let event_names: Vec<&str> = captured
        .iter()
        .filter_map(|e| e["event"].as_str())
        .collect();

    assert!(
        event_names.contains(&"command_refused"),
        "expected command_refused in {event_names:?}"
    );
    assert!(
        event_names.contains(&"file_open_failed"),
        "expected file_open_failed in {event_names:?}"
    );
    let file_opened_events: Vec<&Value> = captured
        .iter()
        .filter(|e| e["event"].as_str() == Some("file_opened"))
        .collect();
    assert_eq!(
        file_opened_events.len(),
        1,
        "expected exactly one file_opened (reload must not duplicate), got {file_opened_events:#?}"
    );
    assert_eq!(
        file_opened_events[0]["properties"]["format"].as_str(),
        Some("csv"),
        "file_opened must report the explorer's CSV, not the internal .grid/*.parquet copy"
    );
    assert_eq!(
        file_opened_events[0]["properties"]["how"].as_str(),
        Some("finder"),
    );
    assert_eq!(
        file_opened_events[0]["properties"]["size_band"].as_str(),
        Some("<1mb"),
    );
    let chart_made_count = captured
        .iter()
        .filter(|e| e["event"].as_str() == Some("chart_made"))
        .count();
    assert_eq!(
        chart_made_count, 1,
        "expected exactly one chart_made (reload must not duplicate), got {captured:#?}"
    );
    assert!(
        event_names.contains(&"stage_opened"),
        "expected stage_opened in {event_names:?}"
    );
    assert!(
        event_names.contains(&"chart_exported"),
        "expected chart_exported in {event_names:?}"
    );

    // Verify zero sentinel strings leaked into ANY captured HTTP body or telemetry.log line.
    let log_text = std::fs::read_to_string(win.app.telemetry().log_path().unwrap()).unwrap();
    let all_payloads: Vec<String> = server
        .bodies()
        .into_iter()
        .chain(std::iter::once(log_text))
        .collect();
    for sentinel in [SENTINEL_FOLDER, SENTINEL_FILE, SENTINEL_COL, SENTINEL_VAL] {
        for payload in &all_payloads {
            assert!(
                !payload.contains(sentinel),
                "private sentinel {sentinel:?} leaked into telemetry payload:\n{payload}"
            );
        }
    }

    win.app.shutdown_telemetry();
}

#[test]
fn which_protocol_sheet_preserves_picker_open_how() {
    let _guard = serial();
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();

    // Create a two-table folder so opening it makes a multi-table Protocol reading `left.csv`.
    let pair = dir.path().join("pair");
    std::fs::create_dir_all(&pair).unwrap();
    let left = pair.join("left.csv");
    std::fs::write(&left, "id,name\n1,Ada\n2,Bo\n").unwrap();
    std::fs::write(pair.join("right.csv"), "id,left_id\n10,1\n11,2\n").unwrap();

    let cfg_dir = dir.path().join("cfg");
    let t = telemetry_for(&cfg_dir, server.url());
    t.opt_in().unwrap();
    let mut win = WindowHarness::new(t, dir.path());

    // First open the folder (registers the multi-table Protocol in recents).
    win.queue.push(OpenRequest::Path(pair));
    win.step();
    if win.app.sources_browser().is_some() {
        win.press_key(egui::Key::Enter);
    }

    // Now open `left.csv` tagged as Picker: because it belongs to a multi-table
    // Protocol, Brightfield raises the Which Protocol sheet.
    win.queue.push_with_how(
        OpenRequest::Path(left),
        brightfield_shell::telemetry::events::OpenHow::Picker,
    );
    win.step();
    assert_eq!(
        win.app.open_overlay(),
        Some("which-protocol"),
        "expected Which Protocol sheet to open for a file in a multi-table Protocol"
    );

    // Choose "New Protocol" (the last row) and press Enter.
    win.press_key(egui::Key::ArrowDown);
    win.press_key(egui::Key::Enter);
    win.app.telemetry().flush();

    let captured = server.events();
    let picker_csv_opens: Vec<&Value> = captured
        .iter()
        .filter(|e| {
            e["event"].as_str() == Some("file_opened")
                && e["properties"]["how"].as_str() == Some("picker")
                && e["properties"]["format"].as_str() == Some("csv")
        })
        .collect();
    assert_eq!(
        picker_csv_opens.len(),
        1,
        "expected Which Protocol sheet answer to preserve how='picker', got {captured:#?}"
    );

    win.app.shutdown_telemetry();
}

#[test]
fn model_pane_whole_run_emits_protocol_run() {
    let _guard = serial();
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();

    let pair = dir.path().join("model_pair");
    std::fs::create_dir_all(&pair).unwrap();
    std::fs::write(pair.join("alpha.csv"), "a_code,a_val\nA1,10\nA2,20\n").unwrap();
    std::fs::write(pair.join("beta.csv"), "b_code,b_val\nB1,30\nB2,40\n").unwrap();

    let cfg_dir = dir.path().join("cfg");
    let t = telemetry_for(&cfg_dir, server.url());
    t.opt_in().unwrap();
    let mut win = WindowHarness::new(t, dir.path());

    // Open the two-CSV folder into the model pane, wait for discovery, then trigger a whole run.
    win.queue.push(OpenRequest::Path(pair));
    win.step();
    if win.app.sources_browser().is_some() {
        win.press_key(egui::Key::Enter);
    }
    win.app
        .model_pane_mut()
        .expect("the folder opens into the model pane")
        .finish_discovery();
    win.step();
    win.queue.ask_verb("run-protocol");
    win.step();
    assert!(
        win.app.model_pane_run().is_some(),
        "expected model pane whole run to land (overlay={:?})",
        win.app.open_overlay()
    );
    win.app.telemetry().flush();

    let captured = server.events();
    let runs: Vec<&Value> = captured
        .iter()
        .filter(|e| e["event"].as_str() == Some("protocol_run"))
        .collect();
    assert_eq!(
        runs.len(),
        1,
        "expected model pane whole run to emit exactly one protocol_run, got {captured:#?}"
    );
    assert_eq!(runs[0]["properties"]["outcome"].as_str(), Some("succeeded"));
    assert_eq!(runs[0]["properties"]["rerun"].as_bool(), Some(false));

    win.app.shutdown_telemetry();
}

#[test]
fn launch_restore_emits_no_file_opened() {
    let _guard = serial();
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("restore_me.csv");
    std::fs::write(&csv, "k,v\na,1\nb,2\n").unwrap();
    let layout_file = dir.path().join("layout.json");
    let cfg_dir = dir.path().join("cfg");

    // First session: open the CSV and save the layout remembering its Protocol.
    let server1 = CaptureServer::start();
    let t1 = telemetry_for(&cfg_dir, server1.url());
    t1.opt_in().unwrap();
    let mut win1 = WindowHarness::new(t1, dir.path());
    win1.queue.push(OpenRequest::Path(csv));
    win1.step();
    assert!(win1.app.open_protocol_dir().is_some());
    if let Some(Err(e)) = win1.app.flush_layout(&layout_file) {
        panic!("layout flush failed: {e}");
    }
    win1.app.shutdown_telemetry();

    // Second session: relaunch restoring the remembered Protocol automatically.
    let server2 = CaptureServer::start();
    let t2 = telemetry_for(&cfg_dir, server2.url());
    let (layout, _) = brightfield_shell::startup::boot_layout(Some(&layout_file));
    let queue2 = OpenQueue::default();
    let mut app2 = MeridianApp::headless_with_layout(Boot::empty(), layout, Mode::Light)
        .opening_from(queue2)
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
        .restoring_at_launch(None)
        .with_telemetry(t2);
    let ctx2 = egui::Context::default();
    for frame in 1..=4 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            time: Some(f64::from(frame) * 0.016),
            ..Default::default()
        };
        let _ = ctx2.run_ui(input, |ui| {
            app2.draw(ui);
        });
    }
    assert!(
        app2.open_protocol_dir().is_some(),
        "expected launch restore to reopen the saved Protocol"
    );
    app2.telemetry().flush();

    let captured = server2.events();
    assert!(
        !captured
            .iter()
            .any(|e| e["event"].as_str() == Some("file_opened")),
        "automatic launch restore must not emit file_opened, got {captured:#?}"
    );
    app2.shutdown_telemetry();
}

#[test]
fn launch_restore_of_hand_authored_protocol_opens_once_without_file_opened() {
    let _guard = serial();
    let dir = tempfile::tempdir().unwrap();
    let proto_dir = dir.path().join("hand_authored");
    std::fs::create_dir_all(proto_dir.join("models")).unwrap();
    std::fs::write(
        proto_dir.join("models/hello.sql"),
        "CREATE OR REPLACE TABLE hello AS SELECT 1 AS id, 'ok' AS label;\n",
    )
    .unwrap();
    let manifest = proto_dir.join("arcform.yaml");
    std::fs::write(
        &manifest,
        "name: hand_authored\nengine: duckdb\nengine_version: \">=1.2\"\ndb: build/hand.db\nsteps:\n  - name: hello\n    sql: models/hello.sql\n",
    )
    .unwrap();
    brightfield_shell::trust::Store::current()
        .trust(&proto_dir)
        .expect("trust hand-authored protocol");

    let layout_file = dir.path().join("layout_hand.json");
    let cfg_dir = dir.path().join("cfg");

    // First session: open the hand-authored manifest offline and persist the layout.
    std::env::set_var("BRIGHTFIELD_PROTOCOL_OFFLINE", "1");
    let server1 = CaptureServer::start();
    let t1 = telemetry_for(&cfg_dir, server1.url());
    t1.opt_in().unwrap();
    let mut win1 = WindowHarness::new(t1, dir.path());
    win1.queue.push(OpenRequest::Path(manifest.clone()));
    win1.step();
    assert!(!win1.app.front_door_is_live());
    if let Some(Err(e)) = win1.app.flush_layout(&layout_file) {
        panic!("layout flush failed: {e}");
    }
    let recents_before: Vec<String> = brightfield_shell::startup::boot_layout(Some(&layout_file))
        .0
        .recents
        .iter()
        .map(|r| r.id.clone())
        .collect();
    win1.app.shutdown_telemetry();

    // Second session: restore the hand-authored Protocol at launch.
    let server2 = CaptureServer::start();
    let t2 = telemetry_for(&cfg_dir, server2.url());
    let (layout, _) = brightfield_shell::startup::boot_layout(Some(&layout_file));
    let queue2 = OpenQueue::default();
    let mut app2 = MeridianApp::headless_with_layout(Boot::empty(), layout, Mode::Light)
        .opening_from(queue2.clone())
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
        .restoring_at_launch(None)
        .with_telemetry(t2);
    let ctx2 = egui::Context::default();
    for frame in 1..=4 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            time: Some(f64::from(frame) * 0.016),
            ..Default::default()
        };
        let _ = ctx2.run_ui(input, |ui| {
            app2.draw(ui);
        });
    }
    assert!(
        !app2.front_door_is_live(),
        "hand-authored Protocol must reopen directly at launch"
    );
    assert!(
        queue2.is_empty(),
        "restore must not re-queue the Protocol folder as a CLI open"
    );
    if let Some(Err(e)) = app2.flush_layout(&layout_file) {
        panic!("layout flush failed after restore: {e}");
    }
    let recents_after: Vec<String> = brightfield_shell::startup::boot_layout(Some(&layout_file))
        .0
        .recents
        .iter()
        .map(|r| r.id.clone())
        .collect();
    assert_eq!(
        recents_after, recents_before,
        "restore must not add a duplicate folder entry to Recents"
    );

    app2.telemetry().flush();
    let captured = server2.events();
    assert!(
        !captured
            .iter()
            .any(|e| e["event"].as_str() == Some("file_opened")),
        "hand-authored Protocol launch restore must not emit file_opened, got {captured:#?}"
    );
    app2.shutdown_telemetry();
    std::env::remove_var("BRIGHTFIELD_PROTOCOL_OFFLINE");
}

#[test]
fn share_actions_emit_share_used_with_closed_properties_and_no_private_sentinels() {
    let _guard = serial();
    const SENTINEL_PROTO: &str = "secret_proto_s8";
    const SENTINEL_FILE: &str = "secret_metrics_m4.csv";
    const SENTINEL_COL: &str = "SECRET_COL_W3";
    const SENTINEL_VAL: &str = "SECRET_VAL_P9";
    const SENTINEL_REPORT: &str = "SECRET_REPORT_TITLE_R5";

    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let proto_dir = dir.path().join(SENTINEL_PROTO);
    std::fs::create_dir_all(proto_dir.join("data")).unwrap();
    std::fs::create_dir_all(proto_dir.join("models")).unwrap();
    std::fs::write(
        proto_dir.join("data").join(SENTINEL_FILE),
        format!("{SENTINEL_COL},amount\n{SENTINEL_VAL},42\nother,18\n"),
    )
    .unwrap();
    std::fs::write(
        proto_dir.join("models/01_metrics.sql"),
        format!(
            "CREATE OR REPLACE TABLE metrics AS SELECT * FROM read_csv('data/{SENTINEL_FILE}');\n"
        ),
    )
    .unwrap();
    std::fs::write(
        proto_dir.join("report.md"),
        format!("# {SENTINEL_REPORT}\n\nSummary body.\n"),
    )
    .unwrap();
    let manifest = proto_dir.join("arcform.yaml");
    std::fs::write(
        &manifest,
        format!(
            "name: \"{SENTINEL_PROTO}\"\nengine: duckdb\nsteps:\n  - name: metrics\n    sql: models/01_metrics.sql\n"
        ),
    )
    .unwrap();
    brightfield_shell::trust::Store::current()
        .trust(&proto_dir)
        .expect("trust fixture protocol");

    let cfg_dir = dir.path().join("cfg");
    let t = telemetry_for(&cfg_dir, server.url());
    t.opt_in().unwrap();
    let mut win = WindowHarness::new(t, dir.path());
    let exports_dir = dir.path().join("exports");

    win.queue.push(OpenRequest::Path(manifest));
    win.step();
    assert!(
        !win.app.front_door_is_live(),
        "fixture Protocol should have opened"
    );

    // Focus the `metrics` step row in the spine so table export targets it.
    let metrics_row = win
        .app
        .spine_rows()
        .iter()
        .find(|row| row.label == "metrics")
        .expect("metrics step row drew in spine")
        .rect;
    win.click(metrics_row.center());

    // Refused table export before a run must not emit share_used.
    win.queue.ask_verb("save-rows-csv");
    win.step();
    win.app.telemetry().flush();
    assert!(
        !server
            .events()
            .iter()
            .any(|e| e["event"].as_str() == Some("share_used")),
        "refused save-rows-csv before a run must not emit share_used"
    );

    // Run the Protocol so all three Share/export paths succeed.
    win.queue.ask_verb("run-protocol");
    win.step();
    win.wait_for_run();

    // 1. Export table rows as CSV.
    if win
        .app
        .node_in_focus()
        .as_ref()
        .and_then(|f| f.table())
        .is_none()
    {
        let metrics_row = win
            .app
            .spine_rows()
            .iter()
            .find(|row| row.label == "metrics")
            .expect("metrics step row drew in spine")
            .rect;
        win.click(metrics_row.center());
    }
    win.queue.ask_verb("show-grid");
    win.step();
    win.queue.ask_verb("save-rows-csv");
    win.step();
    assert!(
        exports_dir.join("metrics.csv").is_file(),
        "expected save-rows-csv to write metrics.csv"
    );

    // 2. Save a Protocol archive (.zip) via the Share dialog.
    win.queue.ask_verb("share-protocol");
    win.step();
    assert_eq!(
        win.app.open_overlay(),
        Some("share-protocol"),
        "share-protocol should open the Share dialog"
    );
    let drawn = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew")
        .clone();
    assert_eq!(
        drawn.save_unavailable, None,
        "Save should be available on a fresh Protocol"
    );
    let save_rect = drawn.save_rect.expect("Save button drew");
    win.click(save_rect.center());
    assert_eq!(
        win.app.open_overlay(),
        None,
        "saving closes the Share dialog"
    );
    assert!(
        exports_dir.join(format!("{SENTINEL_PROTO}.zip")).is_file(),
        "expected share-protocol to write the .zip archive"
    );

    // 3. Export the bound report as PDF.
    win.queue.ask_verb("export-report-pdf");
    win.step();
    win.wait_for_report_export();
    let pdf = std::fs::read(exports_dir.join("report.pdf"))
        .expect("expected export-report-pdf to write report.pdf");
    assert!(pdf.starts_with(b"%PDF"), "expected %PDF header");

    win.app.telemetry().flush();

    let captured = server.events();
    let share_events: Vec<(&str, &str)> = captured
        .iter()
        .filter(|e| e["event"].as_str() == Some("share_used"))
        .map(|e| {
            (
                e["properties"]["action"].as_str().unwrap_or("<missing>"),
                e["properties"]["format"].as_str().unwrap_or("<missing>"),
            )
        })
        .collect();
    assert_eq!(
        share_events,
        vec![
            ("table_export", "csv"),
            ("protocol_archive", "zip"),
            ("pdf_report", "pdf"),
        ],
        "expected share_used events for table export, Protocol archive, and PDF report; got {captured:#?}"
    );

    // Every property key on every share_used event must be allowlisted.
    for ev in captured
        .iter()
        .filter(|e| e["event"].as_str() == Some("share_used"))
    {
        let props = ev["properties"].as_object().expect("properties object");
        for key in props.keys() {
            assert!(
                brightfield_shell::telemetry::events::COMMON_PROPERTY_KEYS.contains(&key.as_str())
                    || brightfield_shell::telemetry::events::EVENT_PROPERTY_KEYS
                        .contains(&key.as_str()),
                "unlisted property key {key:?} on share_used: {ev:#?}"
            );
        }
    }

    // Zero private sentinels may appear in any captured HTTP body or telemetry.log.
    let log_text = std::fs::read_to_string(win.app.telemetry().log_path().unwrap()).unwrap();
    let all_payloads: Vec<String> = server
        .bodies()
        .into_iter()
        .chain(std::iter::once(log_text))
        .collect();
    for sentinel in [
        SENTINEL_PROTO,
        SENTINEL_FILE,
        SENTINEL_COL,
        SENTINEL_VAL,
        SENTINEL_REPORT,
    ] {
        for payload in &all_payloads {
            assert!(
                !payload.contains(sentinel),
                "private sentinel {sentinel:?} leaked into telemetry payload:\n{payload}"
            );
        }
    }

    win.app.shutdown_telemetry();
}

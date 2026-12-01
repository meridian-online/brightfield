//! End-to-end delivery proofs for opt-in PostHog telemetry against a local
//! capture HTTP server (PostHog Capture V1 `/i/v1/analytics/events`).

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Value};

use brightfield_shell::telemetry::events::{
    FileFormat, OpenHow, SizeBand, StageName, UsageEvent, COMMON_PROPERTY_KEYS, EVENT_PROPERTY_KEYS,
};
use brightfield_shell::telemetry::log::LOG_HEADER;
use brightfield_shell::telemetry::state::{
    save_state, ActiveSessionSentinel, ConsentChoice, PersistedTelemetry,
};
use brightfield_shell::telemetry::{ConsentState, Telemetry, TelemetryConfig, TELEMETRY_DIR_NAME};

struct CaptureServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    events: Arc<Mutex<Vec<Value>>>,
    requests: Arc<Mutex<Vec<String>>>,
    handle: Option<JoinHandle<()>>,
}

impl CaptureServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local capture server");
        listener
            .set_nonblocking(true)
            .expect("set_nonblocking listener");
        let addr = listener.local_addr().expect("local_addr");
        let stop = Arc::new(AtomicBool::new(false));
        let events = Arc::new(Mutex::new(Vec::new()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop_bg = Arc::clone(&stop);
        let events_bg = Arc::clone(&events);
        let requests_bg = Arc::clone(&requests);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        handle_connection(&mut stream, &events_bg, &requests_bg);
                    }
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
            requests,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn captured_events(&self) -> Vec<Value> {
        self.events.lock().unwrap().clone()
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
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

fn handle_connection(
    stream: &mut TcpStream,
    events: &Arc<Mutex<Vec<Value>>>,
    requests: &Arc<Mutex<Vec<String>>>,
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

    let body_bytes = &raw[header_end..raw.len().min(header_end + content_len)];
    let body_str = String::from_utf8_lossy(body_bytes).to_string();
    requests.lock().unwrap().push(body_str.clone());

    let mut results = serde_json::Map::new();
    if let Ok(parsed) = serde_json::from_str::<Value>(&body_str) {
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

fn test_config(dir: &Path, host: String, managed_off: bool) -> TelemetryConfig {
    TelemetryConfig {
        config_dir: dir.to_path_buf(),
        api_key: Some("phc_test_local_capture_key".to_string()),
        host,
        app_version: "0.1.9".to_string(),
        edition: "store",
        arch: "aarch64",
        region: Some("AU".to_string()),
        managed_off,
        request_timeout_secs: 2,
        poll_interval: Duration::from_secs(60),
    }
}

fn read_log_lines(telemetry: &Telemetry) -> Vec<String> {
    let path = telemetry.log_path().expect("log path");
    std::fs::read_to_string(path)
        .expect("read telemetry.log")
        .lines()
        .map(ToOwned::to_owned)
        .collect()
}

#[test]
fn undecided_and_declined_send_zero_requests_and_write_no_log() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let t = Telemetry::open(test_config(dir.path(), server.url(), false));
    assert_eq!(t.consent_state(), ConsentState::Undecided);
    assert!(t.shows_front_door_card());

    t.start_after_first_frame();
    t.record(UsageEvent::FileOpened {
        format: FileFormat::Csv,
        how: OpenHow::Picker,
        size_band: SizeBand::Under1Mb,
    });
    t.record(UsageEvent::ChartMade { mark_type: "barY" });
    t.flush();
    assert_eq!(server.request_count(), 0);
    assert!(!t.has_log());

    t.decline().unwrap();
    assert_eq!(t.consent_state(), ConsentState::Disabled);
    assert!(!t.shows_front_door_card());
    t.record(UsageEvent::ChartExported);
    t.flush();
    assert_eq!(server.request_count(), 0);
    assert!(!t.has_log());
    t.shutdown();
}

#[test]
fn opt_in_sends_allowlisted_events_matching_log_line_for_line() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let t = Telemetry::open(test_config(dir.path(), server.url(), false));
    t.opt_in().unwrap();
    let install_id = t.install_id().expect("install id created at opt_in");
    assert_eq!(t.consent_state(), ConsentState::Enabled);
    assert!(!t.shows_front_door_card());

    t.record(UsageEvent::FileOpened {
        format: FileFormat::Parquet,
        how: OpenHow::Drop,
        size_band: SizeBand::From1To10Mb,
    });
    t.record(UsageEvent::StageOpened {
        stage: StageName::Model,
    });
    t.flush();

    let captured = server.captured_events();
    assert_eq!(captured.len(), 2);

    let log_lines = read_log_lines(&t);
    assert_eq!(log_lines[0], LOG_HEADER);
    assert_eq!(log_lines.len(), 3);

    let allowed_keys: HashSet<&str> = COMMON_PROPERTY_KEYS
        .iter()
        .chain(EVENT_PROPERTY_KEYS.iter())
        .copied()
        .collect();

    for (idx, wire) in captured.iter().enumerate() {
        let logged: Value = serde_json::from_str(&log_lines[idx + 1]).expect("valid log json");
        assert_eq!(wire["event"], logged["event"]);
        assert_eq!(wire["uuid"], logged["uuid"]);
        assert_eq!(wire["distinct_id"], logged["distinct_id"]);
        assert_eq!(wire["distinct_id"].as_str(), Some(install_id.as_str()));
        assert_eq!(wire["timestamp"], logged["timestamp"]);
        assert_eq!(wire["options"], logged["options"]);
        assert_eq!(
            wire["options"]["process_person_profile"],
            Value::Bool(false)
        );
        assert_eq!(wire["properties"], logged["properties"]);

        let props = wire["properties"].as_object().expect("properties object");
        assert_eq!(props["app"], json!("brightfield"));
        assert_eq!(props["app_version"], json!("0.1.9"));
        assert_eq!(props["edition"], json!("store"));
        assert_eq!(props["arch"], json!("aarch64"));
        assert_eq!(props["region"], json!("AU"));
        assert_eq!(props["$geoip_disable"], json!(true));
        if let Some(os_ver) = props.get("$os_version").and_then(Value::as_str) {
            assert!(
                !os_ver.contains('.'),
                "$os_version should be trimmed to major version, got {os_ver:?}"
            );
        }
        assert!(!props.contains_key("$lib_version__major"));
        assert!(!props.contains_key("$is_server"));
        for key in props.keys() {
            assert!(
                allowed_keys.contains(key.as_str()),
                "wire property {key:?} not in public allowlist"
            );
        }
    }

    t.shutdown();

    // Relaunch keeps the exact same install ID.
    let t2 = Telemetry::open(test_config(dir.path(), server.url(), false));
    assert_eq!(t2.install_id().as_deref(), Some(install_id.as_str()));
    t2.start_after_first_frame();
    t2.flush();
    let all = server.captured_events();
    assert_eq!(all.len(), 3);
    assert_eq!(all[2]["event"], json!("app_launched"));
    assert_eq!(all[2]["distinct_id"], json!(install_id));
    t2.shutdown();
}

#[test]
fn offline_events_survive_quit_and_deliver_on_relaunch() {
    let dir = tempfile::tempdir().unwrap();
    // Point at an unreachable port (bind then drop to get an unused port).
    let unused = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let t1 = Telemetry::open(test_config(dir.path(), format!("http://{unused}"), false));
    t1.opt_in().unwrap();
    let install_id = t1.install_id().unwrap();
    t1.record(UsageEvent::ChartMade { mark_type: "dot" });
    t1.flush();
    // Even offline, telemetry.log already lists the waiting event.
    let log_before = read_log_lines(&t1);
    assert_eq!(log_before.len(), 2);
    assert!(log_before[1].contains("\"chart_made\""));
    t1.shutdown();

    // Relaunch with a reachable capture server.
    let server = CaptureServer::start();
    let t2 = Telemetry::open(test_config(dir.path(), server.url(), false));
    t2.start_after_first_frame();
    t2.flush();
    let captured = server.captured_events();
    assert!(
        captured
            .iter()
            .any(|e| e["event"] == json!("chart_made") && e["distinct_id"] == json!(install_id)),
        "expected offline chart_made to arrive on relaunch, got {captured:#?}"
    );
    t2.shutdown();
}

#[test]
fn opt_out_deletes_unsent_events_writes_marker_after_sent_and_rotates_id() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let t = Telemetry::open(test_config(dir.path(), server.url(), false));
    t.opt_in().unwrap();
    let first_id = t.install_id().unwrap();
    t.record(UsageEvent::ChartExported);
    t.flush();
    assert_eq!(server.captured_events().len(), 1);

    t.opt_out().unwrap();
    assert_eq!(t.consent_state(), ConsentState::Disabled);
    assert_eq!(t.install_id(), None);
    assert!(!dir.path().join(TELEMETRY_DIR_NAME).join("queue").exists());

    let lines = read_log_lines(&t);
    assert_eq!(lines[0], LOG_HEADER);
    let opt_out_idx = lines
        .iter()
        .position(|l| l.starts_with("# sending turned off at "))
        .expect("opt-out line written");
    let received_uuid = server.captured_events()[0]["uuid"]
        .as_str()
        .unwrap()
        .to_string();
    let event_idx = lines
        .iter()
        .position(|l| l.contains(&received_uuid))
        .expect("received event logged");
    assert!(
        event_idx < opt_out_idx,
        "every received event must appear above the opt-out line"
    );

    // Re-enabling creates a brand-new random install ID.
    t.opt_in().unwrap();
    let second_id = t.install_id().unwrap();
    assert_ne!(first_id, second_id);
    t.shutdown();
}

#[test]
fn managed_preference_overrides_saved_enabled_state_and_sends_nothing() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    save_state(
        dir.path(),
        &PersistedTelemetry {
            consent: ConsentChoice::Enabled,
            install_id: Some(uuid::Uuid::new_v4().to_string()),
        },
    )
    .unwrap();

    let t = Telemetry::open(test_config(dir.path(), server.url(), true));
    assert_eq!(t.consent_state(), ConsentState::ManagedOff);
    assert!(!t.shows_front_door_card());
    assert_eq!(t.install_id(), None);

    t.start_after_first_frame();
    t.opt_in().unwrap();
    t.record(UsageEvent::ChartExported);
    t.flush();
    assert_eq!(server.request_count(), 0);
    assert!(!t.has_log());
    t.shutdown();
}

#[test]
fn command_refused_burst_cap_collapses_held_key_but_keeps_distinct_commands() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let t = Telemetry::open(test_config(dir.path(), server.url(), false));
    t.opt_in().unwrap();

    for _ in 0..5 {
        t.record_command_refused(
            "export-chart-picture",
            Some(StageName::Publish),
            "front-door",
        );
    }
    t.record_command_refused("copy-chart-picture", Some(StageName::Publish), "front-door");
    t.flush();

    let captured = server.captured_events();
    assert_eq!(captured.len(), 2);
    assert_eq!(
        captured[0]["properties"]["command_id"],
        json!("export-chart-picture")
    );
    assert_eq!(
        captured[1]["properties"]["command_id"],
        json!("copy-chart-picture")
    );
    t.shutdown();
}

#[test]
fn crash_sentinel_reports_crashed_session_and_not_clean_exit() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    save_state(
        dir.path(),
        &PersistedTelemetry {
            consent: ConsentChoice::Enabled,
            install_id: Some(uuid::Uuid::new_v4().to_string()),
        },
    )
    .unwrap();

    // Simulate an earlier process that crashed without calling clean_exit().
    let telemetry_dir = dir.path().join(TELEMETRY_DIR_NAME);
    let crashed = ActiveSessionSentinel::acquire(&telemetry_dir, "0.1.8").unwrap();
    drop(crashed);

    let t = Telemetry::open(test_config(dir.path(), server.url(), false));
    t.start_after_first_frame();
    t.flush();

    let captured = server.captured_events();
    assert!(
        captured
            .iter()
            .any(|e| e["event"] == json!("last_session_crashed")
                && e["properties"]["previous_version"] == json!("0.1.8")),
        "expected last_session_crashed(0.1.8), got {captured:#?}"
    );
    t.shutdown();

    // After clean shutdown, next launch reports no crash.
    let server2 = CaptureServer::start();
    let t2 = Telemetry::open(test_config(dir.path(), server2.url(), false));
    t2.start_after_first_frame();
    t2.flush();
    let captured2 = server2.captured_events();
    assert!(
        !captured2
            .iter()
            .any(|e| e["event"] == json!("last_session_crashed")),
        "clean exit must not emit last_session_crashed"
    );
    t2.shutdown();
}

#[test]
fn concurrent_windows_share_folder_without_false_crash_and_honor_sibling_opt_out() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let w1 = Telemetry::open(test_config(dir.path(), server.url(), false));
    w1.opt_in().unwrap();
    w1.start_after_first_frame();

    let w2 = Telemetry::open(test_config(dir.path(), server.url(), false));
    w2.start_after_first_frame();
    w2.flush();

    let before_opt_out = server.captured_events();
    assert!(
        !before_opt_out
            .iter()
            .any(|e| e["event"] == json!("last_session_crashed")),
        "live sibling window must not trigger last_session_crashed"
    );

    // Turning sending off in w1 immediately stops w2 from recording or sending.
    w1.opt_out().unwrap();
    let count_at_opt_out = server.captured_events().len();
    w2.record(UsageEvent::ChartExported);
    w2.flush();
    assert_eq!(server.captured_events().len(), count_at_opt_out);
    w2.shutdown();
}

#[test]
fn unkeyed_dev_build_sends_nothing_even_when_enabled() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = test_config(dir.path(), server.url(), false);
    cfg.api_key = None;
    let dev = Telemetry::open(cfg);
    dev.opt_in().unwrap();
    dev.start_after_first_frame();
    dev.record(UsageEvent::ChartExported);
    dev.flush();
    assert_eq!(server.request_count(), 0);
    assert!(!dev.has_log());
    dev.shutdown();

    // A later keyed release build on the same config dir must not find any
    // queued events left behind by the unkeyed dev build.
    let keyed = Telemetry::open(test_config(dir.path(), server.url(), false));
    keyed.flush();
    assert_eq!(server.request_count(), 0);
    keyed.shutdown();
}

#[test]
fn opt_out_does_not_block_ui_thread_while_request_is_stalled() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stall listener");
    let addr = listener.local_addr().expect("local_addr");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    // Accept one connection and hold it open without replying.
    let held = thread::spawn(move || {
        let mut streams = Vec::new();
        let _ = listener.set_nonblocking(true);
        while !stop_bg.load(Ordering::Relaxed) {
            if let Ok((s, _)) = listener.accept() {
                streams.push(s);
            }
            thread::sleep(Duration::from_millis(5));
        }
        drop(streams);
    });

    let dir = tempfile::tempdir().unwrap();
    let mut cfg = test_config(dir.path(), format!("http://{addr}"), false);
    cfg.request_timeout_secs = 5;
    let t = Telemetry::open(cfg);
    t.opt_in().unwrap();
    t.record(UsageEvent::ChartExported);
    // Give the worker a moment to enter the stalled HTTP POST.
    thread::sleep(Duration::from_millis(50));

    let start = std::time::Instant::now();
    t.opt_out().unwrap();
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "opt_out blocked for {elapsed:?} while request was stalled"
    );
    assert_eq!(t.consent_state(), ConsentState::Disabled);
    assert_eq!(t.install_id(), None);

    stop.store(true, Ordering::Relaxed);
    let _ = held.join();
}

#[test]
fn unreadable_preferences_keeps_consent_unchanged_and_returns_error() {
    let server = CaptureServer::start();
    let dir = tempfile::tempdir().unwrap();
    let prefs_path = dir.path().join("preferences.json");
    std::fs::write(&prefs_path, "{ not valid json").unwrap();

    let t = Telemetry::open(test_config(dir.path(), server.url(), false));
    assert_eq!(t.cached_consent_state(), ConsentState::Undecided);
    assert!(t.opt_in().is_err());
    assert_eq!(t.cached_consent_state(), ConsentState::Undecided);
    assert!(!t.is_recording());

    assert!(t.decline().is_err());
    assert_eq!(t.cached_consent_state(), ConsentState::Undecided);
    assert_eq!(
        std::fs::read_to_string(&prefs_path).unwrap(),
        "{ not valid json"
    );
    t.shutdown();

    // When preferences.json becomes unreadable after opt_in, opt_out returns
    // Err, keeps cached consent Enabled, and writes no opt-out line to the log.
    let dir2 = tempfile::tempdir().unwrap();
    let t2 = Telemetry::open(test_config(dir2.path(), server.url(), false));
    t2.opt_in().unwrap();
    t2.record(UsageEvent::ChartExported);
    t2.flush();
    std::fs::write(dir2.path().join("preferences.json"), "{ corrupted").unwrap();

    assert!(t2.opt_out().is_err());
    assert_eq!(t2.cached_consent_state(), ConsentState::Enabled);
    let log_text = std::fs::read_to_string(t2.log_path().unwrap()).unwrap();
    assert!(
        !log_text.contains("# sending turned off at "),
        "failed opt_out must not write an opt-out marker to telemetry.log:\n{log_text}"
    );
    t2.shutdown();
}

#[test]
fn sibling_decline_after_opt_in_runs_full_opt_out_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let unused = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let w1 = Telemetry::open(test_config(dir.path(), format!("http://{unused}"), false));
    let w2 = Telemetry::open(test_config(dir.path(), format!("http://{unused}"), false));

    // Window 1 opts in and queues an event while offline; Window 2 still holds
    // a stale Undecided front-door card and clicks Don't send.
    w1.opt_in().unwrap();
    w1.record(UsageEvent::ChartExported);
    assert!(dir.path().join(TELEMETRY_DIR_NAME).join("queue").exists());

    w2.decline().unwrap();
    assert_eq!(w2.consent_state(), ConsentState::Disabled);
    assert_eq!(w2.install_id(), None);
    assert!(
        !dir.path().join(TELEMETRY_DIR_NAME).join("queue").exists(),
        "stale sibling decline must clear queued events under the old install ID"
    );
    let log_text = std::fs::read_to_string(w2.log_path().unwrap()).unwrap();
    assert!(
        log_text.contains("# sending turned off at "),
        "stale sibling decline must append the opt-out marker to telemetry.log:\n{log_text}"
    );

    w1.shutdown();
    w2.shutdown();
}

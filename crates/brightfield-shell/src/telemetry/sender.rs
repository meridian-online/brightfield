//! Background PostHog delivery worker backed by [`DiskQueue`].
//!
//! Posts PostHog Capture V1 batches (`/i/v1/analytics/events`) over `ureq`
//! using Brightfield's User-Agent, matching the exact event payloads written
//! to `telemetry.log` field for field.

use std::collections::{BTreeMap, HashMap};
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::telemetry::queue::{DiskQueue, QueuedEvent};
use crate::telemetry::state::{load_state, ConsentChoice};

/// Maximum number of queued events sent in one PostHog batch request.
const MAX_BATCH_SIZE: usize = 50;

/// Safety cap on the Capture V1 JSON response body read from the server.
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;

/// Initial backoff after a transient network error.
const INITIAL_BACKOFF: Duration = Duration::from_secs(2);

/// Maximum backoff between offline retries.
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Default PostHog EU ingestion host.
pub const EU_POSTHOG_HOST: &str = "https://eu.i.posthog.com";

/// PostHog US ingestion host mapped from app/us hosts.
const US_POSTHOG_HOST: &str = "https://us.i.posthog.com";

/// Path of PostHog's Capture V1 analytics events endpoint.
const CAPTURE_PATH: &str = "/i/v1/analytics/events";

/// Library name recorded in `$lib` and `posthog-sdk-info`.
const TELEMETRY_LIB_NAME: &str = "brightfield";

/// Runtime context values attached to every event (`$os`, trimmed
/// `$os_version`, `$lib`, `$lib_version`).
#[derive(Debug, Clone)]
pub struct SdkRuntimeProps {
    pub os: String,
    pub os_version: String,
    pub lib: String,
    pub lib_version: String,
}

static SDK_RUNTIME_PROPS: OnceLock<SdkRuntimeProps> = OnceLock::new();

/// Trim a dotted version string such as `"15.4.1"` to its major component (`"15"`).
pub fn trim_os_major_version(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .split(['.', '-', ' '])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

/// Format an instant as RFC 3339 UTC keeping the fewest fractional digits
/// (3, 6, or 9) that preserve every non-zero sub-second digit.
pub fn wire_timestamp(ts: DateTime<Utc>) -> String {
    let nanos = ts.timestamp_subsec_nanos();
    let precision = if nanos.is_multiple_of(1_000_000) {
        SecondsFormat::Millis
    } else if nanos.is_multiple_of(1_000) {
        SecondsFormat::Micros
    } else {
        SecondsFormat::Nanos
    };
    ts.to_rfc3339_opts(precision, true)
}

fn runtime_os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "Mac OS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    }
}

/// Runtime context properties (`$os`, `$os_version`, `$lib`, `$lib_version`)
/// cached once per process without touching the network or spawning a child.
pub fn sdk_runtime_props() -> &'static SdkRuntimeProps {
    SDK_RUNTIME_PROPS.get_or_init(|| SdkRuntimeProps {
        os: runtime_os_name().to_string(),
        os_version: crate::mac_prefs::system_os_major_version()
            .map(|v| trim_os_major_version(&v))
            .unwrap_or_default(),
        lib: TELEMETRY_LIB_NAME.to_string(),
        lib_version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

/// Configuration for the background delivery worker.
#[derive(Debug, Clone)]
pub struct SenderConfig {
    pub config_dir: PathBuf,
    pub api_key: String,
    pub host: String,
    pub managed_off: bool,
    pub request_timeout_secs: u64,
    pub poll_interval: Duration,
}

#[derive(Default)]
struct WakeState {
    stop: bool,
    flush_requested: u64,
    flush_completed: u64,
    enqueued: bool,
}

/// Handle to the running background delivery thread.
pub struct SenderWorker {
    wake: Arc<(Mutex<WakeState>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

/// Cloneable handle that triggers and awaits one drain pass on a [`SenderWorker`].
#[derive(Clone)]
pub struct WorkerFlusher {
    wake: Arc<(Mutex<WakeState>, Condvar)>,
}

impl WorkerFlusher {
    pub fn flush(&self) {
        let (lock, cvar) = &*self.wake;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.stop {
            return;
        }
        state.flush_requested = state.flush_requested.saturating_add(1);
        let target = state.flush_requested;
        cvar.notify_all();
        while !state.stop && state.flush_completed < target {
            state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl SenderWorker {
    /// Start the background worker thread draining `queue` to PostHog.
    pub fn spawn(config: SenderConfig, queue: DiskQueue) -> Self {
        let wake = Arc::new((Mutex::new(WakeState::default()), Condvar::new()));
        let wake_bg = Arc::clone(&wake);
        let handle = thread::Builder::new()
            .name("brightfield-telemetry".into())
            .spawn(move || run_worker(config, queue, wake_bg))
            .ok();
        Self { wake, handle }
    }

    /// Wake the worker so a newly queued event is sent promptly.
    pub fn notify_enqueued(&self) {
        let (lock, cvar) = &*self.wake;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.enqueued = true;
        cvar.notify_all();
    }

    /// Clone a lightweight handle that can trigger and await a flush without
    /// holding the caller's mutex.
    pub fn flusher(&self) -> WorkerFlusher {
        WorkerFlusher {
            wake: Arc::clone(&self.wake),
        }
    }

    /// Trigger one immediate drain pass and wait until that pass finishes.
    pub fn flush(&self) {
        self.flusher().flush();
    }

    /// Signal the worker to stop without blocking the calling thread on an
    /// in-flight HTTP request. Used from the UI thread (`opt_out`, `shutdown`).
    pub fn stop_nonblocking(mut self) {
        {
            let (lock, cvar) = &*self.wake;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.stop = true;
            cvar.notify_all();
        }
        // Detach the handle so Drop does not block the UI thread.
        let _ = self.handle.take();
    }

    /// Signal the worker to stop and join its thread cleanly (for tests).
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        {
            let (lock, cvar) = &*self.wake;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.stop = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SenderWorker {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

struct CaptureClient {
    agent: ureq::Agent,
    url: String,
    api_key: String,
    sdk_info: String,
}

#[derive(Serialize)]
struct CaptureBatchRequest<'a> {
    created_at: &'a str,
    batch: &'a [QueuedEvent],
}

#[derive(Deserialize)]
struct CaptureResponse {
    #[serde(default)]
    results: HashMap<Uuid, EventResult>,
}

#[derive(Deserialize)]
struct EventResult {
    result: EventStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum EventStatus {
    Ok,
    Drop,
    Warning,
    Retry,
    #[serde(other)]
    Unknown,
}

enum BatchOutcome {
    Processed { done: Vec<Uuid>, retry_any: bool },
    RetryBatch,
    DropBatch,
}

/// Normalise a PostHog host URL to its Capture V1 endpoint URL.
fn normalize_capture_url(host: &str) -> Option<String> {
    let trimmed = host.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let base = match trimmed {
        "https://app.posthog.com" | "https://us.posthog.com" => US_POSTHOG_HOST,
        "https://eu.posthog.com" => EU_POSTHOG_HOST,
        other => other,
    };
    Some(format!("{base}{CAPTURE_PATH}"))
}

fn build_capture_client(config: &SenderConfig) -> Option<CaptureClient> {
    let api_key = config.api_key.trim();
    if api_key.is_empty() {
        return None;
    }
    let url = normalize_capture_url(&config.host)?;
    let timeout = Duration::from_secs(config.request_timeout_secs.max(1));
    let agent = ureq::AgentBuilder::new()
        .user_agent(&crate::user_agent::brightfield_user_agent())
        .timeout_connect(timeout)
        .timeout(timeout)
        .redirects(0)
        .build();
    Some(CaptureClient {
        agent,
        url,
        api_key: api_key.to_string(),
        sdk_info: format!("{TELEMETRY_LIB_NAME}/{}", env!("CARGO_PKG_VERSION")),
    })
}

fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

fn send_batch(client: &CaptureClient, batch: &[QueuedEvent]) -> BatchOutcome {
    let now_ts = wire_timestamp(Utc::now());
    let request = CaptureBatchRequest {
        created_at: &now_ts,
        batch,
    };
    let Ok(payload) = serde_json::to_vec(&request) else {
        return BatchOutcome::DropBatch;
    };
    let request_id = Uuid::now_v7();

    let response = client
        .agent
        .post(&client.url)
        .set("Content-Type", "application/json")
        .set("Authorization", &format!("Bearer {}", client.api_key))
        .set("posthog-sdk-info", &client.sdk_info)
        .set("posthog-attempt", "1")
        .set("posthog-request-id", &request_id.to_string())
        .set("posthog-request-timestamp", &now_ts)
        .send_bytes(&payload);

    match response {
        Ok(resp) => {
            if !(200..=299).contains(&resp.status()) {
                // `redirects(0)` returns 3xx as `Ok`; keep queued rather than
                // dropping or forwarding the Bearer key to another host.
                return BatchOutcome::RetryBatch;
            }
            let mut body = Vec::new();
            if resp
                .into_reader()
                .take(MAX_RESPONSE_BYTES)
                .read_to_end(&mut body)
                .is_err()
            {
                return BatchOutcome::RetryBatch;
            }
            let Ok(parsed) = serde_json::from_slice::<CaptureResponse>(&body) else {
                return BatchOutcome::DropBatch;
            };
            let mut done = Vec::with_capacity(batch.len());
            let mut retry_any = false;
            for ev in batch {
                match parsed.results.get(&ev.uuid).map(|r| r.result) {
                    Some(EventStatus::Retry) => retry_any = true,
                    _ => done.push(ev.uuid),
                }
            }
            BatchOutcome::Processed { done, retry_any }
        }
        Err(ureq::Error::Status(status, _)) => {
            if is_retryable_status(status) {
                BatchOutcome::RetryBatch
            } else {
                BatchOutcome::DropBatch
            }
        }
        Err(ureq::Error::Transport(_)) => BatchOutcome::RetryBatch,
    }
}

fn is_still_enabled(config: &SenderConfig) -> bool {
    if config.managed_off {
        return false;
    }
    let persisted = load_state(&config.config_dir);
    persisted.consent == ConsentChoice::Enabled && persisted.install_id.is_some()
}

fn run_worker(config: SenderConfig, queue: DiskQueue, wake: Arc<(Mutex<WakeState>, Condvar)>) {
    let Some(client) = build_capture_client(&config) else {
        let (lock, cvar) = &*wake;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.stop = true;
        cvar.notify_all();
        return;
    };

    let mut backoff: Option<Duration> = None;

    loop {
        let (flush_target, should_stop) = {
            let (lock, cvar) = &*wake;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !state.stop && !state.enqueued && state.flush_requested <= state.flush_completed {
                let wait = backoff.unwrap_or(config.poll_interval);
                let (next, _) = cvar
                    .wait_timeout(state, wait)
                    .unwrap_or_else(|e| e.into_inner());
                state = next;
            }
            state.enqueued = false;
            (state.flush_requested, state.stop)
        };

        if should_stop {
            break;
        }

        let succeeded = drain_once(&client, &config, &queue);
        backoff = if succeeded {
            None
        } else {
            Some(match backoff {
                None => INITIAL_BACKOFF,
                Some(prev) => (prev * 2).min(MAX_BACKOFF),
            })
        };

        let (lock, cvar) = &*wake;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if flush_target > state.flush_completed {
            state.flush_completed = flush_target;
            cvar.notify_all();
        }
    }
}

/// Drain queued batches until the queue is empty, consent turns off, another
/// process holds the drain lease, or a transient failure occurs. Returns `true`
/// when no transient failure occurred.
fn drain_once(client: &CaptureClient, config: &SenderConfig, queue: &DiskQueue) -> bool {
    if !is_still_enabled(config) {
        return true;
    }
    let Some(_lease) = queue.try_lock_drain() else {
        return true;
    };

    loop {
        if !is_still_enabled(config) {
            return true;
        }
        let batch = queue.peek_batch(MAX_BATCH_SIZE);
        if batch.is_empty() {
            return true;
        }
        let ids: Vec<_> = batch.iter().map(|e| e.uuid).collect();

        match send_batch(client, &batch) {
            BatchOutcome::Processed { done, retry_any } => {
                if !done.is_empty() {
                    queue.remove(&done);
                }
                if retry_any {
                    return false;
                }
            }
            BatchOutcome::RetryBatch => {
                // Transient network error or rate limit / 5xx: keep queued for retry.
                return false;
            }
            BatchOutcome::DropBatch => {
                // Terminal client rejection (400/401/402/403/413/serialization): drop batch
                // so a bad batch or rotated key does not wedge newer events forever.
                queue.remove(&ids);
            }
        }
    }
}

/// Render a [`QueuedEvent`] into the canonical wire-matching JSON line written
/// to `telemetry.log`.
pub fn format_log_json_line(record: &QueuedEvent) -> String {
    #[derive(Serialize)]
    struct WireLine<'a> {
        event: &'a str,
        uuid: Uuid,
        distinct_id: &'a str,
        timestamp: &'a str,
        options: &'a BTreeMap<String, Value>,
        properties: &'a BTreeMap<String, Value>,
    }
    serde_json::to_string(&WireLine {
        event: &record.event,
        uuid: record.uuid,
        distinct_id: &record.distinct_id,
        timestamp: &record.timestamp,
        options: &record.options,
        properties: &record.properties,
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    fn sample_queued(name: &str) -> QueuedEvent {
        let mut options = BTreeMap::new();
        options.insert("process_person_profile".into(), Value::Bool(false));
        let mut properties = BTreeMap::new();
        properties.insert("app".into(), Value::String("brightfield".into()));
        QueuedEvent {
            event: name.to_string(),
            uuid: Uuid::now_v7(),
            distinct_id: Uuid::new_v4().to_string(),
            timestamp: "2026-12-21T00:00:00.000Z".to_string(),
            options,
            properties,
        }
    }

    fn one_shot_server(status_line: &'static str, body: String) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut raw = Vec::new();
            let mut header_end = None;
            let mut buf = [0u8; 4096];
            while header_end.is_none() {
                let n = stream.read(&mut buf).expect("read headers");
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = Some(pos + 4);
                }
            }
            if let Some(end) = header_end {
                let headers = String::from_utf8_lossy(&raw[..end]).to_string();
                let content_len = headers
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while raw.len() < end + content_len {
                    let n = stream.read(&mut buf).expect("read body");
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                }
            }
            let resp = format!(
                "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            String::from_utf8_lossy(&raw).to_string()
        });
        (format!("http://{addr}"), handle)
    }

    fn client_for(host: String) -> CaptureClient {
        build_capture_client(&SenderConfig {
            config_dir: PathBuf::from("."),
            api_key: "phc_unit_test_key".to_string(),
            host,
            managed_off: false,
            request_timeout_secs: 2,
            poll_interval: Duration::from_secs(60),
        })
        .expect("capture client")
    }

    #[test]
    fn normalizes_posthog_app_hosts_to_capture_v1_endpoints() {
        assert_eq!(
            normalize_capture_url("https://eu.posthog.com/").as_deref(),
            Some("https://eu.i.posthog.com/i/v1/analytics/events")
        );
        assert_eq!(
            normalize_capture_url("https://eu.i.posthog.com").as_deref(),
            Some("https://eu.i.posthog.com/i/v1/analytics/events")
        );
        assert_eq!(
            normalize_capture_url("https://us.posthog.com").as_deref(),
            Some("https://us.i.posthog.com/i/v1/analytics/events")
        );
        assert_eq!(
            normalize_capture_url("https://app.posthog.com").as_deref(),
            Some("https://us.i.posthog.com/i/v1/analytics/events")
        );
        assert_eq!(
            normalize_capture_url("http://127.0.0.1:9000/").as_deref(),
            Some("http://127.0.0.1:9000/i/v1/analytics/events")
        );
        assert_eq!(normalize_capture_url("   "), None);
    }

    #[test]
    fn trim_os_major_version_keeps_leading_major_component() {
        assert_eq!(trim_os_major_version("15.4.1"), "15");
        assert_eq!(trim_os_major_version(" 14 "), "14");
        assert_eq!(trim_os_major_version("26.0-beta"), "26");
    }

    #[test]
    fn send_batch_posts_capture_v1_headers_and_handles_partial_retry() {
        let ev_ok = sample_queued("chart_exported");
        let ev_retry = sample_queued("app_launched");
        let resp_body = serde_json::json!({
            "results": {
                ev_ok.uuid.to_string(): { "result": "ok" },
                ev_retry.uuid.to_string(): { "result": "retry" }
            }
        })
        .to_string();
        let (host, server) = one_shot_server("HTTP/1.1 200 OK", resp_body);
        let client = client_for(host);

        let outcome = send_batch(&client, &[ev_ok.clone(), ev_retry.clone()]);
        match outcome {
            BatchOutcome::Processed { done, retry_any } => {
                assert_eq!(done, vec![ev_ok.uuid]);
                assert!(retry_any);
            }
            _ => panic!("expected Processed outcome"),
        }

        let raw_req = server.join().expect("server thread");
        let (head, body) = raw_req.split_once("\r\n\r\n").expect("http framing");
        assert!(
            head.starts_with("POST /i/v1/analytics/events HTTP/1.1\r\n"),
            "unexpected request line:\n{head}"
        );
        let lower_head = head.to_ascii_lowercase();
        assert!(lower_head.contains("authorization: bearer phc_unit_test_key"));
        assert!(lower_head.contains("content-type: application/json"));
        let expected_ua = format!(
            "user-agent: {}",
            crate::user_agent::brightfield_user_agent().to_ascii_lowercase()
        );
        assert!(
            lower_head.contains(&expected_ua),
            "expected User-Agent {expected_ua:?} in:\n{head}"
        );
        assert!(lower_head.contains("posthog-attempt: 1"));
        assert!(lower_head.contains("posthog-request-id: "));
        assert!(lower_head.contains("posthog-request-timestamp: "));

        let parsed: Value = serde_json::from_str(body).expect("valid json body");
        assert!(parsed.get("created_at").and_then(Value::as_str).is_some());
        assert_eq!(parsed["batch"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn send_batch_classifies_retryable_terminal_and_redirect_statuses() {
        let ev = sample_queued("chart_exported");

        let (host_503, s503) = one_shot_server("HTTP/1.1 503 Service Unavailable", "{}".into());
        assert!(matches!(
            send_batch(&client_for(host_503), std::slice::from_ref(&ev)),
            BatchOutcome::RetryBatch
        ));
        let _ = s503.join();

        let (host_429, s429) = one_shot_server("HTTP/1.1 429 Too Many Requests", "{}".into());
        assert!(matches!(
            send_batch(&client_for(host_429), std::slice::from_ref(&ev)),
            BatchOutcome::RetryBatch
        ));
        let _ = s429.join();

        let (host_401, s401) = one_shot_server("HTTP/1.1 401 Unauthorized", "{}".into());
        assert!(matches!(
            send_batch(&client_for(host_401), std::slice::from_ref(&ev)),
            BatchOutcome::DropBatch
        ));
        let _ = s401.join();

        let (host_302, s302) = one_shot_server(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/leak",
            String::new(),
        );
        assert!(matches!(
            send_batch(&client_for(host_302), std::slice::from_ref(&ev)),
            BatchOutcome::RetryBatch
        ));
        let _ = s302.join();
    }
}

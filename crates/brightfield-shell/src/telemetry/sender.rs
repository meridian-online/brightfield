//! Background PostHog delivery worker backed by [`DiskQueue`].
//!
//! Uses PostHog's `posthog` blocking client (`default-features = false`, `tls`)
//! with `disable_geoip(true)`, `is_server(false)`, and a `before_send` hook
//! that trims `$os_version` to its major version and strips redundant
//! `$lib_version__*` parts so wire payloads match `telemetry.log` field for field.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use posthog::{ClientOptionsBuilder, Event, EventStatus};
use serde_json::Value;

use crate::telemetry::queue::{DiskQueue, QueuedEvent};
use crate::telemetry::state::{load_state, ConsentChoice};

/// Maximum number of queued events sent in one PostHog batch request.
const MAX_BATCH_SIZE: usize = 50;

/// Initial backoff after a transient network error.
const INITIAL_BACKOFF: Duration = Duration::from_secs(2);

/// Maximum backoff between offline retries.
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Default PostHog EU ingestion host.
pub const EU_POSTHOG_HOST: &str = "https://eu.i.posthog.com";

/// Runtime context values added by `posthog`'s own enrichment layer (`$os`,
/// trimmed `$os_version`, `$lib`, `$lib_version`).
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

/// Format an instant using the same RFC 3339 UTC precision rule `posthog` 1.9
/// uses on the wire (3, 6, or 9 fractional digits).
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

/// Probe `posthog`'s own enrichment (`$os`, `$os_version`, `$lib`, `$lib_version`)
/// once without sending any network request by dropping the probe event in
/// `before_send`.
pub fn sdk_runtime_props() -> &'static SdkRuntimeProps {
    SDK_RUNTIME_PROPS.get_or_init(|| {
        let captured: Arc<Mutex<Option<SdkRuntimeProps>>> = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&captured);
        let options = ClientOptionsBuilder::default()
            .api_key("phc_probe_local".to_string())
            .host("http://127.0.0.1:9")
            .disable_geoip(true)
            .is_server(false)
            .max_capture_attempts(1)
            .before_send(move |event| {
                let props = event.properties();
                let os = props
                    .get("$os")
                    .and_then(Value::as_str)
                    .unwrap_or("Unknown")
                    .to_string();
                let os_version = props
                    .get("$os_version")
                    .and_then(Value::as_str)
                    .map(trim_os_major_version)
                    .unwrap_or_default();
                let lib = props
                    .get("$lib")
                    .and_then(Value::as_str)
                    .unwrap_or("posthog-rs")
                    .to_string();
                let lib_version = props
                    .get("$lib_version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if let Ok(mut slot) = sink.lock() {
                    *slot = Some(SdkRuntimeProps {
                        os,
                        os_version,
                        lib,
                        lib_version,
                    });
                }
                // Returning None drops the probe before any HTTP request is constructed.
                None
            })
            .build();
        if let Ok(opts) = options {
            let client = posthog::client(opts);
            let _ = client.capture_immediate(Event::new("_probe", "_probe"));
            drop(client);
        }
        let found = captured.lock().ok().and_then(|mut s| s.take());
        found.unwrap_or_else(|| SdkRuntimeProps {
            os: std::env::consts::OS.to_string(),
            os_version: String::new(),
            lib: "posthog-rs".to_string(),
            lib_version: String::new(),
        })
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

fn build_posthog_client(config: &SenderConfig) -> Option<posthog::Client> {
    let options = ClientOptionsBuilder::default()
        .api_key(config.api_key.clone())
        .host(config.host.clone())
        .disable_geoip(true)
        .is_server(false)
        .max_capture_attempts(1)
        .request_timeout_seconds(config.request_timeout_secs.max(1))
        .before_send(|mut event| {
            if let Some(version) = event
                .properties()
                .get("$os_version")
                .and_then(Value::as_str)
                .map(trim_os_major_version)
            {
                let _ = event.insert_prop("$os_version", version);
            }
            // Strip redundant version-part breakdown so wire keys match `docs/telemetry.md`.
            event.remove_prop("$lib_version__major");
            event.remove_prop("$lib_version__minor");
            event.remove_prop("$lib_version__patch");
            Some(event)
        })
        .build()
        .ok()?;
    if options.is_disabled() {
        return None;
    }
    Some(posthog::client(options))
}

fn to_posthog_event(record: &QueuedEvent) -> Option<Event> {
    let mut event = Event::new(record.event.clone(), record.distinct_id.clone());
    event.set_uuid(record.uuid);
    if let Ok(ts) = DateTime::parse_from_rfc3339(&record.timestamp) {
        let _ = event.set_timestamp(ts.with_timezone(&Utc));
    }
    for (k, v) in &record.options {
        let _ = event.insert_option(k.clone(), v.clone());
    }
    for (k, v) in &record.properties {
        let _ = event.insert_prop(k.clone(), v.clone());
    }
    Some(event)
}

fn is_still_enabled(config: &SenderConfig) -> bool {
    if config.managed_off {
        return false;
    }
    let persisted = load_state(&config.config_dir);
    persisted.consent == ConsentChoice::Enabled && persisted.install_id.is_some()
}

fn run_worker(config: SenderConfig, queue: DiskQueue, wake: Arc<(Mutex<WakeState>, Condvar)>) {
    let Some(client) = build_posthog_client(&config) else {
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

    drop(client);
}

/// Drain queued batches until the queue is empty, consent turns off, another
/// process holds the drain lease, or a transient failure occurs. Returns `true`
/// when no transient failure occurred.
fn drain_once(client: &posthog::Client, config: &SenderConfig, queue: &DiskQueue) -> bool {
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
        let events: Vec<Event> = batch.iter().filter_map(to_posthog_event).collect();
        if events.is_empty() {
            queue.remove(&ids);
            continue;
        }

        match client.capture_batch_immediate(events, false) {
            Ok(summary) => {
                let mut done = Vec::with_capacity(ids.len());
                let mut retry_any = false;
                for id in ids {
                    match summary.event_results().get(&id).map(|r| &r.result) {
                        Some(EventStatus::Retry) => {
                            retry_any = true;
                        }
                        _ => done.push(id),
                    }
                }
                if !done.is_empty() {
                    queue.remove(&done);
                }
                if retry_any {
                    return false;
                }
            }
            Err(err) => {
                if is_retryable_error(&err) {
                    // Transient network error or rate limit / 5xx: keep queued for retry.
                    return false;
                }
                // Terminal client rejection (400/401/402/413/serialization): drop batch
                // so a bad batch or rotated key does not wedge newer events forever.
                queue.remove(&ids);
            }
        }
    }
}

fn is_retryable_error(err: &posthog::Error) -> bool {
    matches!(
        err,
        posthog::Error::Connection(_)
            | posthog::Error::RateLimit
            | posthog::Error::ServerError { .. }
    )
}

/// Render a [`QueuedEvent`] into the canonical wire-matching JSON line written
/// to `telemetry.log`.
pub fn format_log_json_line(record: &QueuedEvent) -> String {
    #[derive(serde::Serialize)]
    struct WireLine<'a> {
        event: &'a str,
        uuid: uuid::Uuid,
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

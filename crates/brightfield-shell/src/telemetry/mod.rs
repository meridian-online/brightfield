//! Opt-in usage telemetry sent to Meridian's EU PostHog project only after
//! explicit consent.
//!
//! Callers interact with [`Telemetry`], a cheap-to-clone handle held by
//! `MeridianApp`. Before the explorer chooses **Send usage**, Brightfield keeps
//! no usage record and starts no background worker. When enabled, events are
//! written to `<config_dir>/telemetry/telemetry.log` and a disk-backed FIFO
//! outbox `<config_dir>/telemetry/queue/` before a background worker delivers
//! them through PostHog's `posthog` crate.

pub mod events;
pub mod log;
pub mod queue;
pub mod sender;
pub mod state;
pub mod ui;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;

use crate::edition::{self, Edition};
use crate::mac_prefs;
use crate::telemetry::events::{StageName, UsageEvent};
use crate::telemetry::log::{TransparencyLog, LOG_FILE_NAME};
use crate::telemetry::queue::{DiskQueue, QueuedEvent, QUEUE_DIR_NAME};
use crate::telemetry::sender::{
    format_log_json_line, sdk_runtime_props, wire_timestamp, SenderConfig, SenderWorker,
    EU_POSTHOG_HOST,
};
use crate::telemetry::state::{
    clear_install_id_and_disable, load_state, new_install_id, reap_crashed_sessions,
    remove_unlocked_sentinels, save_state, ActiveSessionSentinel, ConsentChoice,
    PersistedTelemetry,
};

/// Subdirectory inside `<config_dir>` holding the transparency log, queue, and
/// crash sentinels.
pub const TELEMETRY_DIR_NAME: &str = "telemetry";

/// Public documentation URL opened by "See what's sent".
pub const TELEMETRY_DOCS_URL: &str =
    "https://github.com/meridian-online/brightfield/blob/main/docs/telemetry.md";

/// Minimum spacing between identical `(command_id, context)` `command_refused`
/// events so holding a key down does not flood the log or queue.
const COMMAND_REFUSED_COOLDOWN: Duration = Duration::from_secs(1);

/// Compile-time PostHog project capture key injected only by tag-triggered
/// release and Store workflows. Development and CI builds resolve to `None`.
pub const RELEASE_POSTHOG_KEY: Option<&'static str> = option_env!("BRIGHTFIELD_POSTHOG_KEY");

/// Effective telemetry consent state after applying managed preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentState {
    Undecided,
    Enabled,
    Disabled,
    ManagedOff,
}

/// Configuration used to construct a [`Telemetry`] controller.
#[derive(Debug, Clone)]
pub struct TelemetryConfig {
    pub config_dir: PathBuf,
    pub api_key: Option<String>,
    pub host: String,
    pub app_version: String,
    pub edition: &'static str,
    pub arch: &'static str,
    pub region: Option<String>,
    pub managed_off: bool,
    pub request_timeout_secs: u64,
    pub poll_interval: Duration,
}

impl TelemetryConfig {
    /// Production configuration for a real app launch, reading `config_dir`,
    /// the release-only project key, edition, architecture, system region, and
    /// macOS managed preferences.
    pub fn for_app_launch() -> Option<Self> {
        let config_dir = crate::startup::config_dir()?;
        let edition = match edition::current() {
            Edition::Full => "full",
            Edition::Managed => "store",
        };
        Some(Self {
            config_dir,
            api_key: RELEASE_POSTHOG_KEY
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(ToOwned::to_owned),
            host: EU_POSTHOG_HOST.to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            edition,
            arch: std::env::consts::ARCH,
            region: mac_prefs::system_region(),
            managed_off: mac_prefs::managed_telemetry_disabled(),
            request_timeout_secs: 10,
            poll_interval: Duration::from_secs(30),
        })
    }
}

struct Inner {
    config: Option<TelemetryConfig>,
    log: Option<TransparencyLog>,
    queue: Option<DiskQueue>,
    runtime: Mutex<RuntimeState>,
}

#[derive(Default)]
struct RuntimeState {
    started: bool,
    worker: Option<SenderWorker>,
    sentinel: Option<ActiveSessionSentinel>,
    last_refused: HashMap<(&'static str, &'static str), Instant>,
    /// True once `app_launched` has been emitted for this process.
    launch_emitted: bool,
    /// In-memory cache of consent and log presence for per-frame UI reads,
    /// refreshed on door entry, Preferences open, and local mutations.
    cached_consent: Option<ConsentState>,
    cached_has_log: bool,
}

/// Thread-safe, cloneable controller for opt-in usage telemetry.
#[derive(Clone)]
pub struct Telemetry {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Telemetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Telemetry")
            .field("active", &self.inner.config.is_some())
            .field("consent", &self.consent_state())
            .finish()
    }
}

impl Telemetry {
    /// Inactive controller used in unit/kittest harnesses that do not test
    /// telemetry: hides the front-door card, touches no disk, and sends nothing.
    pub fn inactive() -> Self {
        Self {
            inner: Arc::new(Inner {
                config: None,
                log: None,
                queue: None,
                runtime: Mutex::new(RuntimeState::default()),
            }),
        }
    }

    /// Open a live telemetry controller from `config`. Does not start any
    /// background thread or touch the network until [`Self::start_after_first_frame`]
    /// is called and consent is enabled.
    pub fn open(config: TelemetryConfig) -> Self {
        let telemetry_dir = config.config_dir.join(TELEMETRY_DIR_NAME);
        let log = TransparencyLog::new(telemetry_dir.join(LOG_FILE_NAME));
        let initial_has_log = log.exists();
        let initial_consent = if config.managed_off {
            ConsentState::ManagedOff
        } else {
            match load_state(&config.config_dir).consent {
                ConsentChoice::Undecided => ConsentState::Undecided,
                ConsentChoice::Enabled => ConsentState::Enabled,
                ConsentChoice::Disabled => ConsentState::Disabled,
            }
        };
        let queue = DiskQueue::open(telemetry_dir.join(QUEUE_DIR_NAME)).ok();
        Self {
            inner: Arc::new(Inner {
                config: Some(config),
                log: Some(log),
                queue,
                runtime: Mutex::new(RuntimeState {
                    cached_consent: Some(initial_consent),
                    cached_has_log: initial_has_log,
                    ..RuntimeState::default()
                }),
            }),
        }
    }

    /// Construct the controller for a real desktop launch, falling back to
    /// [`Self::inactive`] if the host reports no config directory.
    pub fn for_app_launch() -> Self {
        TelemetryConfig::for_app_launch()
            .map(Self::open)
            .unwrap_or_else(Self::inactive)
    }

    /// Whether this controller is backed by a real configuration (as opposed to
    /// [`Self::inactive`]).
    pub fn is_configured(&self) -> bool {
        self.inner.config.is_some()
    }

    /// Cheap check from cached state used by callers to skip extra file reads
    /// when usage telemetry is off, undecided, managed off, or built without a
    /// capture key.
    pub fn is_recording(&self) -> bool {
        let Some(cfg) = &self.inner.config else {
            return false;
        };
        if cfg.managed_off || cfg.api_key.is_none() {
            return false;
        }
        self.cached_consent_state() == ConsentState::Enabled
    }

    /// Current effective consent state, re-read from `preferences.json` so a
    /// change in a sibling Brightfield window takes effect immediately.
    pub fn consent_state(&self) -> ConsentState {
        let Some(cfg) = &self.inner.config else {
            return ConsentState::Disabled;
        };
        if cfg.managed_off {
            return ConsentState::ManagedOff;
        }
        match load_state(&cfg.config_dir).consent {
            ConsentChoice::Undecided => ConsentState::Undecided,
            ConsentChoice::Enabled => ConsentState::Enabled,
            ConsentChoice::Disabled => ConsentState::Disabled,
        }
    }

    /// Current install ID when consent is enabled and not managed off.
    pub fn install_id(&self) -> Option<String> {
        let cfg = self.inner.config.as_ref()?;
        if cfg.managed_off {
            return None;
        }
        let persisted = load_state(&cfg.config_dir);
        if persisted.consent == ConsentChoice::Enabled {
            persisted.install_id
        } else {
            None
        }
    }

    /// Refresh the in-memory consent and log-existence cache from disk. Called
    /// when the front door becomes visible or Preferences opens, avoiding disk
    /// I/O on every frame repaint.
    pub fn refresh_cache(&self) {
        let state = self.consent_state();
        let has_log = self.has_log();
        let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.cached_consent = Some(state);
        rt.cached_has_log = has_log;
    }

    /// Cached consent state for per-frame UI rendering (no disk I/O).
    pub fn cached_consent_state(&self) -> ConsentState {
        if self.inner.config.is_none() {
            return ConsentState::Disabled;
        }
        let rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.cached_consent.unwrap_or(ConsentState::Disabled)
    }

    /// Cached `telemetry.log` presence for per-frame UI rendering (no disk I/O).
    pub fn cached_has_log(&self) -> bool {
        let rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.cached_has_log
    }

    /// Whether the front-door opt-in card should be shown (reads in-memory cache).
    pub fn shows_front_door_card(&self) -> bool {
        self.inner.config.is_some() && self.cached_consent_state() == ConsentState::Undecided
    }

    /// Path to `<config_dir>/telemetry/telemetry.log`, if configured.
    pub fn log_path(&self) -> Option<&Path> {
        self.inner.log.as_ref().map(TransparencyLog::path)
    }

    /// Whether `telemetry.log` exists on disk and can be opened.
    pub fn has_log(&self) -> bool {
        self.inner.log.as_ref().is_some_and(TransparencyLog::exists)
    }

    /// Called after the first window frame draws so nothing touches disk or
    /// spawns threads on the start path. When consent is already `Enabled`,
    /// reaps any crashed sibling sentinels (`last_session_crashed`), acquires
    /// this session's crash sentinel, starts the delivery worker, and emits
    /// `app_launched`.
    pub fn start_after_first_frame(&self) {
        let Some(cfg) = &self.inner.config else {
            return;
        };
        let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if rt.started {
            return;
        }
        rt.started = true;
        drop(rt);

        if self.consent_state() != ConsentState::Enabled || cfg.api_key.is_none() {
            return;
        }

        // Ensure an enabled install always has a valid UUID v4 install ID.
        if self.install_id().is_none() {
            let _ = save_state(
                &cfg.config_dir,
                &PersistedTelemetry {
                    consent: ConsentChoice::Enabled,
                    install_id: Some(new_install_id()),
                },
            );
        }

        let telemetry_dir = cfg.config_dir.join(TELEMETRY_DIR_NAME);
        let crashed_versions = reap_crashed_sessions(&telemetry_dir);

        {
            let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if rt.sentinel.is_none() {
                rt.sentinel = ActiveSessionSentinel::acquire(&telemetry_dir, &cfg.app_version);
            }
            self.ensure_worker_locked(&mut rt);
        }

        for previous_version in crashed_versions {
            self.record(UsageEvent::LastSessionCrashed { previous_version });
        }
        let should_emit_launch = {
            let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if rt.launch_emitted {
                false
            } else {
                rt.launch_emitted = true;
                true
            }
        };
        if should_emit_launch {
            self.record(UsageEvent::AppLaunched);
        }
    }

    /// Explorer chose **Send usage**: generate a fresh random UUID v4 install
    /// ID, persist consent, acquire this session's crash sentinel, and start
    /// the background sender. Ignored under `ManagedOff`. Returns an error and
    /// leaves cached consent unchanged if `preferences.json` cannot be written
    /// (`unreadable_preferences_keeps_consent_unchanged_and_returns_error`).
    pub fn opt_in(&self) -> Result<(), String> {
        let Some(cfg) = &self.inner.config else {
            return Ok(());
        };
        if cfg.managed_off {
            return Ok(());
        }
        let existing = load_state(&cfg.config_dir);
        let install_id = if existing.consent == ConsentChoice::Enabled {
            existing.install_id.unwrap_or_else(new_install_id)
        } else {
            new_install_id()
        };
        save_state(
            &cfg.config_dir,
            &PersistedTelemetry {
                consent: ConsentChoice::Enabled,
                install_id: Some(install_id),
            },
        )?;
        let telemetry_dir = cfg.config_dir.join(TELEMETRY_DIR_NAME);
        let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.started = true;
        rt.cached_consent = Some(ConsentState::Enabled);
        if rt.sentinel.is_none() {
            rt.sentinel = ActiveSessionSentinel::acquire(&telemetry_dir, &cfg.app_version);
        }
        self.ensure_worker_locked(&mut rt);
        Ok(())
    }

    /// Explorer chose **Don't send** on the front-door card: record `Disabled`
    /// with no install ID, keeping capture off and closing the card for good.
    /// If a sibling window already opted in while this card was on screen,
    /// delegates to [`Self::opt_out`] so unsent queued events are deleted and
    /// the opt-out marker is written (`sibling_decline_after_opt_in_runs_full_opt_out_cleanup`).
    /// Leaves cached consent unchanged if `preferences.json` cannot be written
    /// (`unreadable_preferences_keeps_consent_unchanged_and_returns_error`).
    pub fn decline(&self) -> Result<(), String> {
        let Some(cfg) = &self.inner.config else {
            return Ok(());
        };
        if cfg.managed_off {
            return Ok(());
        }
        if load_state(&cfg.config_dir).consent == ConsentChoice::Enabled {
            return self.opt_out();
        }
        clear_install_id_and_disable(&cfg.config_dir)?;
        let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.cached_consent = Some(ConsentState::Disabled);
        Ok(())
    }

    /// Explorer turned usage sending off: persist `Disabled` (clearing the
    /// install ID), stop the sender worker without blocking the UI thread on
    /// an in-flight request, delete unsent queued events and crash sentinels,
    /// and append the timestamped opt-out line to `telemetry.log`. Returns an
    /// error without mutating state or appending an opt-out line if
    /// `preferences.json` cannot be written
    /// (`unreadable_preferences_keeps_consent_unchanged_and_returns_error`).
    pub fn opt_out(&self) -> Result<(), String> {
        let Some(cfg) = &self.inner.config else {
            return Ok(());
        };
        clear_install_id_and_disable(&cfg.config_dir)?;

        let worker = {
            let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.cached_consent = Some(ConsentState::Disabled);
            if let Some(sentinel) = rt.sentinel.take() {
                sentinel.clean_exit();
            }
            rt.worker.take()
        };
        if let Some(w) = worker {
            w.stop_nonblocking();
        }

        let telemetry_dir = cfg.config_dir.join(TELEMETRY_DIR_NAME);
        remove_unlocked_sentinels(&telemetry_dir);
        if let Some(queue) = &self.inner.queue {
            let _ = queue.clear_all();
        }
        if let Some(log) = &self.inner.log {
            if log.append_opt_out(Utc::now()).is_ok() {
                let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.cached_has_log = true;
            }
        }
        Ok(())
    }

    /// Record one allowlisted usage event if consent is currently `Enabled` and
    /// this build carries a capture key. Unkeyed development/CI builds return
    /// early without writing to `telemetry.log` or the disk outbox
    /// (`unkeyed_dev_build_sends_nothing_even_when_enabled`).
    pub fn record(&self, event: UsageEvent) {
        let Some(cfg) = &self.inner.config else {
            return;
        };
        if cfg.managed_off
            || cfg.api_key.is_none()
            || self.cached_consent_state() != ConsentState::Enabled
        {
            return;
        }
        // Re-check disk only when cached consent is Enabled so opt-out in a
        // sibling window stops recording immediately without paying disk I/O
        // for undecided or declined users.
        let persisted = load_state(&cfg.config_dir);
        if persisted.consent != ConsentChoice::Enabled {
            return;
        }
        let Some(install_id) = persisted.install_id else {
            return;
        };

        let sdk = sdk_runtime_props();
        let mut properties = BTreeMap::new();
        properties.insert("app".to_string(), Value::String("brightfield".to_string()));
        properties.insert(
            "app_version".to_string(),
            Value::String(cfg.app_version.clone()),
        );
        properties.insert(
            "edition".to_string(),
            Value::String(cfg.edition.to_string()),
        );
        properties.insert("arch".to_string(), Value::String(cfg.arch.to_string()));
        if let Some(region) = &cfg.region {
            properties.insert("region".to_string(), Value::String(region.clone()));
        }
        properties.insert("$geoip_disable".to_string(), Value::Bool(true));
        properties.insert("$os".to_string(), Value::String(sdk.os.clone()));
        properties.insert(
            "$os_version".to_string(),
            Value::String(sdk.os_version.clone()),
        );
        properties.insert("$lib".to_string(), Value::String(sdk.lib.clone()));
        properties.insert(
            "$lib_version".to_string(),
            Value::String(sdk.lib_version.clone()),
        );
        for (k, v) in event.properties() {
            properties.insert(k, v);
        }

        let mut options = BTreeMap::new();
        options.insert("process_person_profile".to_string(), Value::Bool(false));

        let record = QueuedEvent {
            event: event.name().to_string(),
            uuid: Uuid::now_v7(),
            distinct_id: install_id,
            timestamp: wire_timestamp(Utc::now()),
            options,
            properties,
        };

        if let Some(log) = &self.inner.log {
            if log
                .append_event_json(&format_log_json_line(&record))
                .is_ok()
            {
                let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.cached_has_log = true;
            }
        }
        if let Some(queue) = &self.inner.queue {
            let _ = queue.push(&record);
        }

        let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure_worker_locked(&mut rt);
        if let Some(worker) = &rt.worker {
            worker.notify_enqueued();
        }
    }

    /// Record a `command_refused` event with a 1-second cooldown per
    /// `(command_id, context)` so a held key produces at most one event per
    /// second while distinct commands record immediately.
    pub fn record_command_refused(
        &self,
        command_id: &'static str,
        stage: Option<StageName>,
        context: &'static str,
    ) {
        let now = Instant::now();
        {
            let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(&prev) = rt.last_refused.get(&(command_id, context)) {
                if now.duration_since(prev) < COMMAND_REFUSED_COOLDOWN {
                    return;
                }
            }
            rt.last_refused.insert((command_id, context), now);
        }
        self.record(UsageEvent::CommandRefused {
            command_id,
            stage,
            context,
        });
    }

    /// Block until the background worker completes one drain pass (for tests).
    pub fn flush(&self) {
        let flusher = {
            let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if self.consent_state() == ConsentState::Enabled {
                self.ensure_worker_locked(&mut rt);
            }
            rt.worker.as_ref().map(SenderWorker::flusher)
        };
        if let Some(flusher) = flusher {
            flusher.flush();
        }
    }

    /// Clean exit: remove this process's crash sentinel and signal the
    /// background delivery worker to stop without blocking the UI thread on
    /// an in-flight network request. Any unsent events stay in the disk outbox
    /// for the next launch.
    pub fn shutdown(&self) {
        let worker = {
            let mut rt = self.inner.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(sentinel) = rt.sentinel.take() {
                sentinel.clean_exit();
            }
            rt.worker.take()
        };
        if let Some(w) = worker {
            w.stop_nonblocking();
        }
    }

    fn ensure_worker_locked(&self, rt: &mut RuntimeState) {
        if rt.worker.is_some() {
            return;
        }
        let Some(cfg) = &self.inner.config else {
            return;
        };
        if cfg.managed_off {
            return;
        }
        let Some(api_key) = &cfg.api_key else {
            return;
        };
        let Some(queue) = self.inner.queue.clone() else {
            return;
        };
        let sender_cfg = SenderConfig {
            config_dir: cfg.config_dir.clone(),
            api_key: api_key.clone(),
            host: cfg.host.clone(),
            managed_off: cfg.managed_off,
            request_timeout_secs: cfg.request_timeout_secs,
            poll_interval: cfg.poll_interval,
        };
        rt.worker = Some(SenderWorker::spawn(sender_cfg, queue));
    }
}

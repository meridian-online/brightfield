//! Studio `arc extensions ensure --json` bridge, vetted extension policy, and
//! preview extension collection.
//!
//! `arcform` owns extension vetting, Query.Farm's pinned RSA keys, installation,
//! and SHA-256 pin verification. `brightfield-engine` stays free of any `arc`
//! Cargo dependency and receives plain [`PreviewExtensionRequest`] and
//! [`VettedPolicy`] values from this module:
//!
//! - [`vetted_policy`] builds the engine's read-only [`VettedPolicy`] directly
//!   from `arc::spec::{vetted_extensions, QUERY_FARM_PREFIX, QUERY_FARM_KEY_FINGERPRINTS}`
//!   without duplicating key material or extension allowlists.
//! - [`collect_preview_extensions`] gathers declared `step.extensions`, legacy
//!   SQL `LOAD` fallbacks, manifest SHA-256 pins resolved for the linked DuckDB
//!   version and platform, and `"json"` whenever non-empty extension requests
//!   accompany a [`FileReader::Json`] source (because pre-lock extension
//!   checking disables `autoinstall_known_extensions` before loading files).
//! - [`ExtensionEnsureCoordinator`] spawns cancellable
//!   `BRIGHTFIELD_RUN_AS_ARC extensions ensure --json` children on trusted
//!   Studio Protocols (`protocol_trusted && edition.allows(Capability::ExtensionInstall)`),
//!   deduplicating concurrent installs per `(runner, dir, extension)`, keeping an
//!   install alive across a short grace window (`CANCEL_GRACE`) when its last
//!   waiter cancels via [`PreviewStop`] so a follow-up edit can reattach, and
//!   killing the child if no waiter reattaches before that window elapses
//!   (`concurrent_requests_deduplicate_and_partial_cancel_keeps_install_running`,
//!   `reattaching_within_grace_window_reuses_in_flight_install`,
//!   `cancelling_all_waiters_kills_child_cleanly`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use brightfield_engine::{
    Extensions, FileReader, PreviewExtensionRequest, PreviewExtensions, PreviewOp, PreviewRefusal,
    PreviewStop, VettedPolicy, VettedSource,
};
use serde::Deserialize;

use crate::edition::{Capability, Edition};
use crate::run::{arc_command, hold_for, without_colour_codes, Runner};

/// Top-level `extensions:` SHA-256 pin map from `arcform.yaml`:
/// `extension -> duckdb_version -> platform -> sha256`.
pub type ExtensionPins = BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>;

/// Calm status text shown while Studio installs a missing DuckDB extension.
#[must_use]
pub fn installing_status(extension: &str) -> String {
    format!("Installing {extension}\u{2026}")
}

/// Pure, read-only vetted-extension policy built once from `arc::spec`.
#[must_use]
pub fn vetted_policy() -> &'static VettedPolicy {
    static POLICY: OnceLock<VettedPolicy> = OnceLock::new();
    POLICY.get_or_init(|| {
        let entries = arc::spec::vetted_extensions()
            .iter()
            .filter_map(|info| {
                let source = match info.source {
                    arc::spec::ExtensionSource::Core => return None,
                    arc::spec::ExtensionSource::Community => VettedSource::Community,
                    arc::spec::ExtensionSource::QueryFarm => VettedSource::QueryFarm,
                };
                Some((info.name.to_string(), source))
            })
            .collect();
        let query_farm_key_fingerprints = arc::spec::QUERY_FARM_KEY_FINGERPRINTS
            .iter()
            .map(|fp| (*fp).to_string())
            .collect();
        VettedPolicy {
            entries,
            query_farm_prefix: arc::spec::QUERY_FARM_PREFIX.to_string(),
            query_farm_key_fingerprints,
        }
    })
}

/// DuckDB `(version, platform)` reported by the linked in-memory DuckDB library
/// (for example `("v2.0.1", "osx_arm64")`), queried once per process.
#[must_use]
pub fn linked_duckdb_version_and_platform() -> Option<&'static (String, String)> {
    static INFO: OnceLock<Option<(String, String)>> = OnceLock::new();
    INFO.get_or_init(|| {
        let conn = duckdb::Connection::open_in_memory().ok()?;
        let version: String = conn.query_row("SELECT version()", [], |r| r.get(0)).ok()?;
        let platform: String = conn
            .query_row("SELECT platform FROM pragma_platform()", [], |r| r.get(0))
            .ok()?;
        Some((version, platform))
    })
    .as_ref()
}

/// Look up the pinned SHA-256 hex digest for `name` under `(version, platform)`
/// in `pins`, matching `name` ASCII case-insensitively.
#[must_use]
pub fn resolve_pin_for(
    pins: &ExtensionPins,
    name: &str,
    version: &str,
    platform: &str,
) -> Option<String> {
    pins.iter()
        .find(|(ext, _)| ext.eq_ignore_ascii_case(name))
        .and_then(|(_, by_ver)| by_ver.get(version))
        .and_then(|by_plat| by_plat.get(platform))
        .cloned()
}

/// Look up the pinned SHA-256 hex digest for `name` matching the linked DuckDB
/// library's version and platform.
#[must_use]
pub fn resolve_pin(pins: &ExtensionPins, name: &str) -> Option<String> {
    if pins.is_empty() {
        return None;
    }
    let (version, platform) = linked_duckdb_version_and_platform()?;
    resolve_pin_for(pins, name, version, platform)
}

/// Preview extension mode: follows the linked DuckDB library
/// ([`Extensions::linked`]) rather than the edition switch, because "built in"
/// is a fact about the linked library (`docs/managed-duckdb.md`). Whether
/// non-built-in extensions may be loaded or installed is gated on
/// `edition.allows(Capability::ExtensionInstall)` in
/// [`check_edition_allows_requests`] and
/// [`ExtensionEnsureCoordinator::ensure_extensions`].
#[must_use]
pub fn preview_mode(_edition: Edition) -> Extensions {
    Extensions::linked()
}

/// Refuse any requested DuckDB extension outside
/// [`brightfield_engine::extensions::BUILT_IN`] when `edition` does not allow
/// [`Capability::ExtensionInstall`]
/// (`managed_edition_refuses_non_built_in_extension_requests_before_attempt`).
pub(crate) fn check_edition_allows_requests(
    edition: Edition,
    requests: &[PreviewExtensionRequest],
) -> Result<(), PreviewRefusal> {
    if edition.allows(Capability::ExtensionInstall) {
        return Ok(());
    }
    for req in requests {
        let name = req.name.trim();
        let lower = name.to_ascii_lowercase();
        if !brightfield_engine::extensions::is_built_in(&lower) {
            return Err(PreviewRefusal::ExtensionRefused(format!(
                "This edition cannot load the DuckDB extension {name}: it runs only the DuckDB \
                 extensions built into it."
            )));
        }
    }
    Ok(())
}

/// Extract extension targets named in standalone SQL `LOAD` statements,
/// lowercased and deduplicated in statement order, for backwards compatibility
/// with hand-authored SQL steps that predate `step.extensions`.
#[must_use]
pub fn sql_loaded_extensions(sql: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for stmt in brightfield_engine::extensions::statements(sql) {
        if stmt.verb == brightfield_engine::extensions::Verb::Load && !stmt.target.is_empty() {
            let lower = stmt.target.to_ascii_lowercase();
            if seen.insert(lower.clone()) {
                out.push(lower);
            }
        }
    }
    out
}

/// Collect deduplicated [`PreviewExtensionRequest`] entries for a preview chain
/// from:
/// - explicitly declared `step.extensions` (plus any draft `DraftModel.extensions`),
/// - SQL `LOAD` statements inside the chain's models/statements and `extra_sql`,
/// - `"json"` when the resulting list is non-empty and `root_reader` or any
///   [`PreviewOp::ReadFile`] step uses [`FileReader::Json`].
#[must_use]
pub fn collect_preview_extensions(
    declared: impl IntoIterator<Item = String>,
    chain: &[(String, PreviewOp)],
    extra_sql: Option<&str>,
    root_reader: Option<FileReader>,
    pins: &ExtensionPins,
) -> Vec<PreviewExtensionRequest> {
    let mut seen = BTreeSet::new();
    let mut names = Vec::new();
    {
        let mut push = |raw: &str| {
            let lower = raw.trim().to_ascii_lowercase();
            if !lower.is_empty() && seen.insert(lower.clone()) {
                names.push(lower);
            }
        };
        for ext in declared {
            push(&ext);
        }
        for (_, op) in chain {
            match op {
                PreviewOp::Model(sql)
                | PreviewOp::Statement(sql)
                | PreviewOp::Ddl { model: sql, .. }
                | PreviewOp::ReadColumnar { model: sql, .. }
                | PreviewOp::ReadLocal { model: sql, .. }
                | PreviewOp::Sink {
                    preview_sql: sql, ..
                } => {
                    for ext in sql_loaded_extensions(sql) {
                        push(&ext);
                    }
                }
                _ => {}
            }
        }
        if let Some(sql) = extra_sql {
            for ext in sql_loaded_extensions(sql) {
                push(&ext);
            }
        }
    }
    // When any extension is passed to preview, `load_preview_extensions` sets
    // `autoinstall_known_extensions = false` before loading files, so a JSON
    // source names `json` explicitly for pre-lock readiness. The engine links
    // `json`, so its own build always finds it ready.
    let uses_json = root_reader == Some(FileReader::Json)
        || chain.iter().any(|(_, op)| {
            matches!(
                op,
                PreviewOp::ReadFile {
                    reader: FileReader::Json,
                    ..
                }
            )
        });
    if uses_json && !names.is_empty() && seen.insert("json".to_string()) {
        names.push("json".to_string());
    }
    names
        .into_iter()
        .map(|name| {
            let pin_sha256 = resolve_pin(pins, &name);
            PreviewExtensionRequest { name, pin_sha256 }
        })
        .collect()
}

/// Extension preview configuration threaded through [`crate::typed_sql::TypedSource`]
/// and [`crate::data_grid::PreviewRequest`].
///
/// [`Default`] fails closed with `protocol_trusted: false` so no caller can
/// accidentally trigger `arc extensions ensure` on an untrusted Protocol.
#[derive(Clone, Debug)]
pub struct PreviewExtensionConfig {
    /// Top-level `extensions:` SHA-256 pins from `arcform.yaml`.
    pub pins: ExtensionPins,
    /// Whether the Protocol is trusted (required before Studio auto-installs).
    pub protocol_trusted: bool,
    /// Active Brightfield edition (`Full` vs `Managed`).
    pub edition: Edition,
    /// Shared coordinator deduplicating concurrent extension installs.
    pub coordinator: ExtensionEnsureCoordinator,
}

impl Default for PreviewExtensionConfig {
    fn default() -> Self {
        Self {
            pins: ExtensionPins::new(),
            protocol_trusted: false,
            edition: crate::edition::current(),
            coordinator: shared_coordinator(),
        }
    }
}

impl PartialEq for PreviewExtensionConfig {
    fn eq(&self, other: &Self) -> bool {
        self.pins == other.pins
            && self.protocol_trusted == other.protocol_trusted
            && self.edition == other.edition
            && self.coordinator == other.coordinator
    }
}

impl Eq for PreviewExtensionConfig {}

/// One NDJSON event line emitted by `arc extensions ensure --json`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EnsureEvent {
    Checking {
        extension: String,
        source: String,
    },
    Installing {
        extension: String,
        source: String,
    },
    Ready {
        extension: String,
        source: String,
        status: String,
        #[serde(default)]
        install_path: Option<String>,
        #[serde(default)]
        pinned: bool,
        #[serde(default)]
        sha256: Option<String>,
    },
    Refused {
        extension: String,
        code: String,
        message: String,
    },
    Done {
        ok: bool,
    },
}

/// Outcome error returned by [`ExtensionEnsureCoordinator::ensure_extensions`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnsureError {
    /// The waiter's [`PreviewStop`] fired before the install finished.
    Cancelled,
    /// Refused by the trust/edition guard or by `arc extensions ensure`
    /// (`unvetted`, `pin_mismatch`, `offline_missing`, `install_failed`, or
    /// subprocess failure).
    Refused {
        code: Option<String>,
        message: String,
    },
}

/// Caller context governing whether and how `arc extensions ensure` may run.
#[derive(Clone, Copy, Debug)]
pub struct EnsureContext<'a> {
    pub runner: Option<&'a Runner>,
    pub protocol_dir: Option<&'a Path>,
    pub protocol_trusted: bool,
    pub edition: Edition,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct JobKey {
    program: PathBuf,
    protocol_dir: Option<PathBuf>,
    extension: String,
}

struct EnsureJobState {
    waiters: usize,
    reap_gen: u64,
    cancelled: bool,
    status: Option<String>,
    status_seq: u64,
    outcome: Option<Result<(), EnsureError>>,
}

struct EnsureJob {
    state: Mutex<EnsureJobState>,
    condvar: Condvar,
    child: Mutex<Option<Child>>,
}

impl EnsureJob {
    fn new() -> Self {
        Self {
            state: Mutex::new(EnsureJobState {
                waiters: 1,
                reap_gen: 0,
                cancelled: false,
                status: None,
                status_seq: 0,
                outcome: None,
            }),
            condvar: Condvar::new(),
            child: Mutex::new(None),
        }
    }

    fn kill_child(&self) {
        let mut slot = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(child) = slot.as_mut() {
            let _ = child.kill();
        }
    }
}

/// Process-wide coordinator deduplicating in-flight `arc extensions ensure --json`
/// installs per `(runner, protocol_dir, extension)`.
///
/// Each in-flight install tracks active waiters so stopping one waiter's
/// [`PreviewStop`] cancels that waiter and keeps the install alive across a
/// short edit handoff window (`reattaching_within_grace_window_reuses_in_flight_install`),
/// killing the child process once the grace window elapses with no waiters
/// (`cancelling_all_waiters_kills_child_cleanly`).
#[derive(Clone, Default)]
pub struct ExtensionEnsureCoordinator {
    in_flight: Arc<Mutex<BTreeMap<JobKey, Arc<EnsureJob>>>>,
}

impl std::fmt::Debug for ExtensionEnsureCoordinator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtensionEnsureCoordinator")
            .finish_non_exhaustive()
    }
}

impl PartialEq for ExtensionEnsureCoordinator {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.in_flight, &other.in_flight)
    }
}

impl Eq for ExtensionEnsureCoordinator {}

/// The shared process-wide [`ExtensionEnsureCoordinator`].
#[must_use]
pub fn shared_coordinator() -> ExtensionEnsureCoordinator {
    static SHARED: LazyLock<ExtensionEnsureCoordinator> =
        LazyLock::new(ExtensionEnsureCoordinator::default);
    SHARED.clone()
}

fn neutral_dir() -> PathBuf {
    let tmp = std::env::temp_dir();
    if tmp.is_dir() {
        tmp
    } else {
        PathBuf::from(".")
    }
}

/// Poll cadence while waiting on a [`Condvar`] so a [`PreviewStop`] signal
/// cancels within ~10 ms (matching `Watchdog` in `brightfield-engine`).
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Grace period an in-flight `arc extensions ensure` child stays alive after
/// its last waiter cancels so a rapid follow-up edit on the same form or query
/// line reattaches to the running install instead of restarting the download.
const CANCEL_GRACE: Duration = Duration::from_millis(500);

impl ExtensionEnsureCoordinator {
    /// Construct an isolated coordinator (for tests).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Ensure each extension in `extensions` is installed and pin-verified via
    /// `BRIGHTFIELD_RUN_AS_ARC extensions ensure --json`.
    ///
    /// Enforces `ctx.protocol_trusted && ctx.edition.allows(Capability::ExtensionInstall)`
    /// before spawning any child process.
    ///
    /// # Errors
    ///
    /// Returns [`EnsureError::Cancelled`] if `stop` fires while waiting, or
    /// [`EnsureError::Refused`] if disallowed by edition/trust or refused by `arc`.
    pub fn ensure_extensions(
        &self,
        ctx: &EnsureContext<'_>,
        extensions: &[String],
        stop: &PreviewStop,
        on_status: &mut dyn FnMut(&str),
    ) -> Result<(), EnsureError> {
        let mut unique = Vec::new();
        let mut seen = BTreeSet::new();
        for ext in extensions {
            let lower = ext.trim().to_ascii_lowercase();
            if !lower.is_empty() && seen.insert(lower.clone()) {
                unique.push(lower);
            }
        }
        if unique.is_empty() {
            return Ok(());
        }
        if stop.is_stopped() {
            return Err(EnsureError::Cancelled);
        }
        if !ctx.edition.allows(Capability::ExtensionInstall) {
            let names = unique.join(", ");
            return Err(EnsureError::Refused {
                code: Some("edition_restricted".to_string()),
                message: format!(
                    "This edition cannot install the DuckDB extension {names}: it runs only the \
                     DuckDB extensions built into it."
                ),
            });
        }
        if !ctx.protocol_trusted {
            let names = unique.join(", ");
            return Err(EnsureError::Refused {
                code: Some("untrusted_protocol".to_string()),
                message: format!(
                    "This Protocol is not trusted; trust it before installing the DuckDB \
                     extension {names}."
                ),
            });
        }
        let Some(runner) = ctx.runner else {
            let names = unique.join(", ");
            return Err(EnsureError::Refused {
                code: Some("no_runner".to_string()),
                message: format!(
                    "Cannot install the DuckDB extension {names}: this window was started \
                     without arc."
                ),
            });
        };

        for ext in &unique {
            self.ensure_one(runner, ctx.protocol_dir, ext, stop, on_status)?;
        }
        Ok(())
    }

    fn ensure_one(
        &self,
        runner: &Runner,
        protocol_dir: Option<&Path>,
        ext: &str,
        stop: &PreviewStop,
        on_status: &mut dyn FnMut(&str),
    ) -> Result<(), EnsureError> {
        let key = JobKey {
            program: runner.program().to_path_buf(),
            protocol_dir: protocol_dir.map(Path::to_path_buf),
            extension: ext.to_string(),
        };

        let job = {
            let mut map = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if stop.is_stopped() {
                return Err(EnsureError::Cancelled);
            }
            let attached = map.get(&key).and_then(|existing| {
                let mut state = existing
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !state.cancelled && state.outcome.is_none() {
                    state.waiters += 1;
                    Some(Arc::clone(existing))
                } else {
                    None
                }
            });
            if let Some(existing) = attached {
                existing
            } else {
                let fresh = Arc::new(EnsureJob::new());
                map.insert(key.clone(), Arc::clone(&fresh));
                spawn_ensure_worker(
                    Arc::clone(&self.in_flight),
                    key.clone(),
                    Arc::clone(&fresh),
                    runner.program().to_path_buf(),
                    protocol_dir.map(Path::to_path_buf),
                    ext.to_string(),
                );
                fresh
            }
        };

        let mut last_status_seq = 0u64;
        loop {
            let (status_to_emit, finished, stopped_now) = {
                let mut state = job
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut emit = None;
                if state.status_seq != last_status_seq {
                    last_status_seq = state.status_seq;
                    emit = state.status.clone();
                }
                if let Some(outcome) = state.outcome.clone() {
                    state.waiters = state.waiters.saturating_sub(1);
                    (emit, Some(outcome), false)
                } else if stop.is_stopped() {
                    (emit, None, true)
                } else if emit.is_some() {
                    (emit, None, false)
                } else {
                    let (mut state, _) = job
                        .condvar
                        .wait_timeout(state, STOP_POLL_INTERVAL)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let mut emit = None;
                    if state.status_seq != last_status_seq {
                        last_status_seq = state.status_seq;
                        emit = state.status.clone();
                    }
                    if let Some(outcome) = state.outcome.clone() {
                        state.waiters = state.waiters.saturating_sub(1);
                        (emit, Some(outcome), false)
                    } else if stop.is_stopped() {
                        (emit, None, true)
                    } else {
                        (emit, None, false)
                    }
                }
            };

            if let Some(status) = status_to_emit {
                on_status(&status);
            }
            if let Some(outcome) = finished {
                return outcome;
            }
            if stopped_now {
                // Consistent lock order: `in_flight` -> `job.state` -> `job.child`.
                let map = self
                    .in_flight
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut state = job
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if state.outcome.is_none() {
                    state.waiters = state.waiters.saturating_sub(1);
                    if state.waiters == 0 {
                        state.reap_gen = state.reap_gen.wrapping_add(1);
                        let expected_gen = state.reap_gen;
                        drop(state);
                        drop(map);
                        spawn_cancel_reaper(
                            Arc::clone(&self.in_flight),
                            key.clone(),
                            Arc::clone(&job),
                            expected_gen,
                        );
                    }
                }
                return Err(EnsureError::Cancelled);
            }
        }
    }
}

fn spawn_cancel_reaper(
    in_flight: Arc<Mutex<BTreeMap<JobKey, Arc<EnsureJob>>>>,
    key: JobKey,
    job: Arc<EnsureJob>,
    expected_gen: u64,
) {
    let _ = std::thread::Builder::new()
        .name(format!("ext-ensure-reap-{}", key.extension))
        .spawn(move || {
            let deadline = std::time::Instant::now() + CANCEL_GRACE;
            loop {
                {
                    let mut map = in_flight
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let mut state = job
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if state.outcome.is_some()
                        || state.waiters > 0
                        || state.reap_gen != expected_gen
                    {
                        return;
                    }
                    let Some(left) = deadline.checked_duration_since(std::time::Instant::now())
                    else {
                        state.cancelled = true;
                        if map.get(&key).is_some_and(|j| Arc::ptr_eq(j, &job)) {
                            map.remove(&key);
                        }
                        job.kill_child();
                        job.condvar.notify_all();
                        return;
                    };
                    drop(state);
                    drop(map);
                    std::thread::sleep(left.min(STOP_POLL_INTERVAL));
                }
            }
        });
}

fn spawn_ensure_worker(
    in_flight: Arc<Mutex<BTreeMap<JobKey, Arc<EnsureJob>>>>,
    key: JobKey,
    job: Arc<EnsureJob>,
    program: PathBuf,
    protocol_dir: Option<PathBuf>,
    extension: String,
) {
    let _ = std::thread::Builder::new()
        .name(format!("ext-ensure-{extension}"))
        .spawn(move || {
            let outcome = run_ensure_child(&job, &program, protocol_dir.as_deref(), &extension);
            let mut map = in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut state = job
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if map.get(&key).is_some_and(|j| Arc::ptr_eq(j, &job)) {
                map.remove(&key);
            }
            state.outcome = Some(outcome);
            job.condvar.notify_all();
        });
}

fn run_ensure_child(
    job: &EnsureJob,
    program: &Path,
    protocol_dir: Option<&Path>,
    extension: &str,
) -> Result<(), EnsureError> {
    let work_dir = protocol_dir
        .filter(|d| d.is_dir())
        .map_or_else(neutral_dir, Path::to_path_buf);
    let _hold = protocol_dir.map(hold_for);

    let mut args: Vec<OsString> = vec![OsString::from("extensions"), OsString::from("ensure")];
    if let Some(dir) = protocol_dir {
        args.push(OsString::from("--dir"));
        args.push(dir.as_os_str().to_os_string());
    }
    args.push(OsString::from("--ext"));
    args.push(OsString::from(extension));
    args.push(OsString::from("--json"));

    let mut cmd = arc_command(program, &work_dir, &args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Err(EnsureError::Refused {
                code: Some("spawn_failed".to_string()),
                message: format!("Brightfield could not start its background engine: {e}"),
            });
        }
    };

    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(EnsureError::Refused {
            code: Some("protocol_error".to_string()),
            message: "extension ensure stdout pipe was unavailable".to_string(),
        });
    };
    let stderr = child.stderr.take();

    // Register the child while holding `job.state` so a concurrent cancel
    // cannot miss a just-spawned process.
    {
        let state = job
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut slot = job
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.cancelled {
            let _ = child.kill();
            let _ = child.wait();
            return Err(EnsureError::Cancelled);
        }
        *slot = Some(child);
    }

    // Drain stderr concurrently so the child never blocks on a full pipe.
    let stderr_handle = stderr.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = pipe.read_to_string(&mut buf);
            buf
        })
    });

    let mut last_refused: Option<(String, String)> = None;
    let mut done_ok: Option<bool> = None;
    let mut parse_error: Option<String> = None;

    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        match line {
            Ok(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<EnsureEvent>(trimmed) {
                    Ok(EnsureEvent::Installing { extension, .. }) => {
                        let mut state = job
                            .state
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        state.status = Some(installing_status(&extension));
                        state.status_seq += 1;
                        job.condvar.notify_all();
                    }
                    Ok(EnsureEvent::Checking { .. } | EnsureEvent::Ready { .. }) => {}
                    Ok(EnsureEvent::Refused { code, message, .. }) => {
                        last_refused = Some((code, message));
                    }
                    Ok(EnsureEvent::Done { ok }) => {
                        done_ok = Some(ok);
                    }
                    Err(e) => {
                        if parse_error.is_none() {
                            parse_error = Some(format!(
                                "arc extensions ensure emitted unreadable JSON: {e}"
                            ));
                        }
                    }
                }
            }
            Err(e) => {
                let cancelled = job
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .cancelled;
                if !cancelled && parse_error.is_none() {
                    parse_error = Some(format!("failed reading extension ensure output: {e}"));
                }
                break;
            }
        }
    }

    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .map(|raw| without_colour_codes(&raw))
        .unwrap_or_default();

    let child = {
        let mut slot = job
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.take()
    };
    let status = child.and_then(|mut c| c.wait().ok());

    let cancelled = job
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .cancelled;
    if cancelled {
        return Err(EnsureError::Cancelled);
    }

    if let Some((code, message)) = last_refused {
        return Err(EnsureError::Refused {
            code: Some(code),
            message,
        });
    }

    if let Some(err) = parse_error {
        return Err(EnsureError::Refused {
            code: Some("protocol_error".to_string()),
            message: err,
        });
    }

    let succeeded = status.is_some_and(|s| s.success());
    if succeeded && done_ok == Some(true) {
        return Ok(());
    }

    let trimmed = stderr_text.trim();
    let message = if !trimmed.is_empty() {
        trimmed
            .strip_prefix("error: ")
            .unwrap_or(trimmed)
            .to_string()
    } else if done_ok == Some(false) {
        format!("DuckDB extension {extension} could not be installed.")
    } else if let Some(s) = status {
        format!("arc extensions ensure exited with {s}")
    } else {
        "arc extensions ensure exited without reporting a reason".to_string()
    };
    Err(EnsureError::Refused {
        code: Some("install_failed".to_string()),
        message,
    })
}

/// Run a DuckDB preview closure with `requests`; if it returns
/// [`PreviewRefusal::ExtensionsMissing`], invoke `coordinator` to install the
/// missing extensions (subject to trust and edition) and retry once.
///
/// # Errors
///
/// Returns the underlying [`PreviewRefusal`], mapping cancellation to
/// [`PreviewRefusal::Superseded`] and ensure refusal to
/// [`PreviewRefusal::ExtensionRefused`].
pub fn run_with_extension_ensure<T>(
    coordinator: &ExtensionEnsureCoordinator,
    ctx: &EnsureContext<'_>,
    requests: &[PreviewExtensionRequest],
    stop: &PreviewStop,
    on_status: &mut dyn FnMut(&str),
    mut attempt: impl FnMut(PreviewExtensions<'_>) -> Result<T, PreviewRefusal>,
) -> Result<T, PreviewRefusal> {
    check_edition_allows_requests(ctx.edition, requests)?;
    let preview_exts = PreviewExtensions {
        requests,
        vetted: vetted_policy(),
        mode: preview_mode(ctx.edition),
    };
    match attempt(preview_exts) {
        Err(PreviewRefusal::ExtensionsMissing(missing)) => {
            if stop.is_stopped() {
                return Err(PreviewRefusal::Superseded);
            }
            match coordinator.ensure_extensions(ctx, &missing, stop, on_status) {
                Ok(()) => {
                    if stop.is_stopped() {
                        return Err(PreviewRefusal::Superseded);
                    }
                    attempt(preview_exts)
                }
                Err(EnsureError::Cancelled) => Err(PreviewRefusal::Superseded),
                Err(EnsureError::Refused { message, .. }) => {
                    Err(PreviewRefusal::ExtensionRefused(message))
                }
            }
        }
        other => other,
    }
}

/// Outcome of [`run_inside_gate_with_ensure_flag`].
pub(crate) enum GatedEnsure<T> {
    /// DuckDB attempt or refusal settled with an answer.
    Done(Result<T, PreviewRefusal>),
    /// Stopped before entering the gate.
    Stopped,
    /// Extension install succeeded while detached; post-install DuckDB read skipped.
    Detached,
}

/// Like [`run_with_extension_ensure`], running each DuckDB preview attempt
/// inside `hooks`'s preview gate while releasing the gate during
/// `arc extensions ensure` so concurrent preview workers deduplicate in
/// `coordinator` instead of blocking behind the gate.
pub(crate) fn run_inside_gate_with_ensure<T>(
    hooks: &crate::data_grid::PreviewHooks,
    coordinator: &ExtensionEnsureCoordinator,
    ctx: &EnsureContext<'_>,
    requests: &[PreviewExtensionRequest],
    stop: &PreviewStop,
    on_status: &mut dyn FnMut(&str),
    attempt: impl FnMut(PreviewExtensions<'_>) -> Result<T, PreviewRefusal>,
) -> Option<Result<T, PreviewRefusal>> {
    match run_inside_gate_with_ensure_flag(
        hooks,
        coordinator,
        ctx,
        requests,
        stop,
        None,
        None,
        on_status,
        attempt,
    ) {
        GatedEnsure::Done(result) => Some(result),
        GatedEnsure::Stopped | GatedEnsure::Detached => None,
    }
}

/// Like [`run_inside_gate_with_ensure`], setting `ensuring` to `true` while
/// waiting inside `coordinator.ensure_extensions` so callers such as
/// `PreviewReads` can detect an in-progress install even before the child emits
/// its first status line. If `detached` is `true` when `ensure_extensions`
/// finishes, the post-install DuckDB retry is skipped ([`GatedEnsure::Detached`])
/// so a background download does not compete for the preview gate once the user
/// navigated away.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_inside_gate_with_ensure_flag<T>(
    hooks: &crate::data_grid::PreviewHooks,
    coordinator: &ExtensionEnsureCoordinator,
    ctx: &EnsureContext<'_>,
    requests: &[PreviewExtensionRequest],
    stop: &PreviewStop,
    ensuring: Option<&std::sync::atomic::AtomicBool>,
    detached: Option<&std::sync::atomic::AtomicBool>,
    on_status: &mut dyn FnMut(&str),
    mut attempt: impl FnMut(PreviewExtensions<'_>) -> Result<T, PreviewRefusal>,
) -> GatedEnsure<T> {
    struct EnsuringGuard<'a>(Option<&'a std::sync::atomic::AtomicBool>);
    impl Drop for EnsuringGuard<'_> {
        fn drop(&mut self) {
            if let Some(flag) = self.0 {
                flag.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    if let Err(refused) = check_edition_allows_requests(ctx.edition, requests) {
        return GatedEnsure::Done(Err(refused));
    }
    let preview_exts = PreviewExtensions {
        requests,
        vetted: vetted_policy(),
        mode: preview_mode(ctx.edition),
    };
    let Some(first) = hooks.read_inside_until(|| stop.is_stopped(), || attempt(preview_exts))
    else {
        return GatedEnsure::Stopped;
    };
    match first {
        Err(PreviewRefusal::ExtensionsMissing(missing)) => {
            if stop.is_stopped() {
                return GatedEnsure::Done(Err(PreviewRefusal::Superseded));
            }
            if let Some(flag) = ensuring {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            let _guard = EnsuringGuard(ensuring);
            let ensured = coordinator.ensure_extensions(ctx, &missing, stop, on_status);
            drop(_guard);
            match ensured {
                Ok(()) => {
                    if stop.is_stopped() {
                        return GatedEnsure::Done(Err(PreviewRefusal::Superseded));
                    }
                    if detached.is_some_and(|d| d.load(std::sync::atomic::Ordering::SeqCst)) {
                        return GatedEnsure::Detached;
                    }
                    match hooks.read_inside_until(|| stop.is_stopped(), || attempt(preview_exts)) {
                        Some(result) => GatedEnsure::Done(result),
                        None => GatedEnsure::Stopped,
                    }
                }
                Err(EnsureError::Cancelled) => GatedEnsure::Done(Err(PreviewRefusal::Superseded)),
                Err(EnsureError::Refused { message, .. }) => {
                    GatedEnsure::Done(Err(PreviewRefusal::ExtensionRefused(message)))
                }
            }
        }
        other => GatedEnsure::Done(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "bf-ext-ensure-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn write_stub_script(dir: &Path, name: &str, body: &str) -> Runner {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write stub script");
        let mut perms = std::fs::metadata(&path).expect("stat stub").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).expect("chmod stub");
        Runner::at(path)
    }

    #[test]
    fn vetted_policy_matches_arc_spec_without_duplication() {
        let policy = vetted_policy();
        assert_eq!(policy.query_farm_prefix, arc::spec::QUERY_FARM_PREFIX);
        let expected_fps: Vec<String> = arc::spec::QUERY_FARM_KEY_FINGERPRINTS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        assert_eq!(policy.query_farm_key_fingerprints, expected_fps);
        assert!(policy
            .entries
            .iter()
            .any(|(n, s)| n == "webbed" && *s == VettedSource::Community));
        assert!(policy
            .entries
            .iter()
            .any(|(n, s)| n == "textplot" && *s == VettedSource::QueryFarm));
        assert!(!policy.entries.iter().any(|(n, _)| n == "anofox_forecast"));
    }

    #[test]
    fn collect_preview_extensions_includes_json_only_when_non_empty_and_json_source() {
        let pins = ExtensionPins::new();

        // Empty requests over a JSON root stay empty so `load_preview_extensions`
        // keeps its fast path untouched.
        let empty_json =
            collect_preview_extensions(Vec::new(), &[], None, Some(FileReader::Json), &pins);
        assert!(empty_json.is_empty());

        // Non-empty declared extension over a JSON root adds `json`.
        let with_ext_json = collect_preview_extensions(
            vec!["fts".to_string()],
            &[],
            None,
            Some(FileReader::Json),
            &pins,
        );
        let names: Vec<&str> = with_ext_json.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["fts", "json"]);

        // Non-empty SQL `LOAD` fallback with a `ReadFile` JSON step also adds `json`.
        let chain = vec![
            (
                "extra".to_string(),
                PreviewOp::ReadFile {
                    path: PathBuf::from("extra.json"),
                    reader: FileReader::Json,
                },
            ),
            (
                "step1".to_string(),
                PreviewOp::Model("LOAD webbed; CREATE TABLE step1 AS SELECT 1;".to_string()),
            ),
        ];
        let with_read_file_json =
            collect_preview_extensions(Vec::new(), &chain, None, Some(FileReader::Csv), &pins);
        let names: Vec<&str> = with_read_file_json
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, vec!["webbed", "json"]);

        // CSV root without JSON `ReadFile` does not add `json`.
        let csv_only = collect_preview_extensions(
            vec!["fts".to_string()],
            &[],
            Some("LOAD fts; SELECT 1"),
            Some(FileReader::Csv),
            &pins,
        );
        let names: Vec<&str> = csv_only.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["fts"]);

        // A kept file-reader step's `LOAD` is collected from its model, so its
        // extension is loaded before the read runs.
        let reader_chain = vec![(
            "table_yaml".to_string(),
            PreviewOp::ReadLocal {
                reader: brightfield_engine::LocalReader::Yaml,
                path: PathBuf::from("/protocols/p/items.yaml"),
                model: "LOAD yaml;\nCREATE OR REPLACE TABLE \"table_yaml\" AS\nSELECT *\nFROM read_yaml('/protocols/p/items.yaml');\n".to_string(),
            },
        )];
        let reader_exts = collect_preview_extensions(
            Vec::new(),
            &reader_chain,
            None,
            Some(FileReader::Csv),
            &pins,
        );
        let names: Vec<&str> = reader_exts.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["yaml"]);
    }

    #[test]
    fn resolve_pin_for_matches_case_insensitively() {
        let mut pins = ExtensionPins::new();
        pins.entry("webbed".to_string())
            .or_default()
            .entry("v2.0.1".to_string())
            .or_default()
            .insert("osx_arm64".to_string(), "a".repeat(64));

        assert_eq!(
            resolve_pin_for(&pins, "WEBBED", "v2.0.1", "osx_arm64"),
            Some("a".repeat(64))
        );
        assert_eq!(
            resolve_pin_for(&pins, "webbed", "v2.0.1", "linux_amd64"),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn studio_trusted_preview_auto_installs_streams_status_and_retries() {
        let dir = TempDir::new("auto-install");
        let args_log = dir.path().join("args.txt");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, sys\n\
             assert os.environ.get('BRIGHTFIELD_RUN_AS_ARC') == '1'\n\
             with open({log:?}, 'w') as f:\n\
             \x20   f.write(' '.join(sys.argv[1:]))\n\
             print(json.dumps({{'event':'checking','extension':'webbed','source':'community'}}), flush=True)\n\
             print(json.dumps({{'event':'installing','extension':'webbed','source':'community'}}), flush=True)\n\
             print(json.dumps({{'event':'ready','extension':'webbed','source':'community','status':'installed','pinned':False}}), flush=True)\n\
             print(json.dumps({{'event':'done','ok':True}}), flush=True)\n",
            log = args_log.to_string_lossy(),
        );
        let runner = write_stub_script(dir.path(), "stub-arc", &script);
        let coord = ExtensionEnsureCoordinator::new();
        let stop = PreviewStop::default();
        let ctx = EnsureContext {
            runner: Some(&runner),
            protocol_dir: Some(dir.path()),
            protocol_trusted: true,
            edition: Edition::Full,
        };
        let reqs = vec![PreviewExtensionRequest {
            name: "webbed".to_string(),
            pin_sha256: None,
        }];
        let mut statuses = Vec::new();
        let mut attempts = 0usize;

        let outcome = run_with_extension_ensure(
            &coord,
            &ctx,
            &reqs,
            &stop,
            &mut |s| statuses.push(s.to_string()),
            |_exts| {
                attempts += 1;
                if attempts == 1 {
                    Err(PreviewRefusal::ExtensionsMissing(
                        vec!["webbed".to_string()],
                    ))
                } else {
                    Ok("preview-rows")
                }
            },
        );

        assert_eq!(outcome, Ok("preview-rows"));
        assert_eq!(attempts, 2, "preview should retry once after ensure");
        assert_eq!(statuses, vec!["Installing webbed\u{2026}".to_string()]);
        let recorded_args = std::fs::read_to_string(&args_log).expect("read args log");
        assert_eq!(
            recorded_args,
            format!(
                "extensions ensure --dir {} --ext webbed --json",
                dir.path().display()
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_requests_deduplicate_and_partial_cancel_keeps_install_running() {
        let dir = TempDir::new("dedup-partial-cancel");
        let invocations = dir.path().join("invocations.txt");
        let gate = dir.path().join("release.flag");
        let started = dir.path().join("started.flag");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, time\n\
             with open({inv:?}, 'a') as f:\n\
             \x20   f.write('1\\n')\n\
             print(json.dumps({{'event':'installing','extension':'webbed','source':'community'}}), flush=True)\n\
             open({started:?}, 'w').close()\n\
             deadline = time.time() + 60\n\
             while not os.path.exists({gate:?}) and time.time() < deadline:\n\
             \x20   time.sleep(0.02)\n\
             print(json.dumps({{'event':'ready','extension':'webbed','source':'community','status':'installed','pinned':False}}), flush=True)\n\
             print(json.dumps({{'event':'done','ok':True}}), flush=True)\n",
            inv = invocations.to_string_lossy(),
            started = started.to_string_lossy(),
            gate = gate.to_string_lossy(),
        );
        let runner = write_stub_script(dir.path(), "stub-arc", &script);
        let coord = ExtensionEnsureCoordinator::new();

        let stop1 = PreviewStop::default();
        let stop2 = PreviewStop::default();
        let status1 = Arc::new(Mutex::new(Vec::<String>::new()));
        let status2 = Arc::new(Mutex::new(Vec::<String>::new()));

        let c1 = coord.clone();
        let r1 = runner.clone();
        let d1 = dir.path().to_path_buf();
        let s1 = stop1.clone();
        let st1 = Arc::clone(&status1);
        let t1 = std::thread::spawn(move || {
            let ctx = EnsureContext {
                runner: Some(&r1),
                protocol_dir: Some(&d1),
                protocol_trusted: true,
                edition: Edition::Full,
            };
            c1.ensure_extensions(&ctx, &["webbed".to_string()], &s1, &mut |msg| {
                st1.lock().unwrap().push(msg.to_string());
            })
        });

        let start_deadline = Instant::now() + Duration::from_secs(15);
        while !started.exists() {
            assert!(Instant::now() < start_deadline, "stub never started");
            std::thread::sleep(Duration::from_millis(10));
        }

        let c2 = coord.clone();
        let r2 = runner.clone();
        let d2 = dir.path().to_path_buf();
        let s2 = stop2.clone();
        let st2 = Arc::clone(&status2);
        let t2 = std::thread::spawn(move || {
            let ctx = EnsureContext {
                runner: Some(&r2),
                protocol_dir: Some(&d2),
                protocol_trusted: true,
                edition: Edition::Full,
            };
            c2.ensure_extensions(&ctx, &["webbed".to_string()], &s2, &mut |msg| {
                st2.lock().unwrap().push(msg.to_string());
            })
        });

        // Wait until waiter 2 has attached and observed the Installing status.
        let attach_deadline = Instant::now() + Duration::from_secs(15);
        while status2.lock().unwrap().is_empty() {
            assert!(
                Instant::now() < attach_deadline,
                "waiter 2 never saw Installing status"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // Cancelling waiter 1 must return Cancelled promptly while keeping the
        // install alive for waiter 2.
        stop1.stop();
        assert_eq!(t1.join().unwrap(), Err(EnsureError::Cancelled));

        // Release the stub so waiter 2 completes cleanly.
        std::fs::write(&gate, "go").expect("write gate");
        assert_eq!(t2.join().unwrap(), Ok(()));

        let count = std::fs::read_to_string(&invocations)
            .expect("read invocations")
            .lines()
            .count();
        assert_eq!(count, 1, "concurrent requests must spawn the stub once");
        assert_eq!(
            *status1.lock().unwrap(),
            vec!["Installing webbed\u{2026}".to_string()]
        );
        assert_eq!(
            *status2.lock().unwrap(),
            vec!["Installing webbed\u{2026}".to_string()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_all_waiters_kills_child_cleanly() {
        let dir = TempDir::new("cancel-all");
        let pid_file = dir.path().join("child.pid");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, time\n\
             with open({pid:?}, 'w') as f:\n\
             \x20   f.write(str(os.getpid()))\n\
             print(json.dumps({{'event':'installing','extension':'webbed','source':'community'}}), flush=True)\n\
             time.sleep(30)\n",
            pid = pid_file.to_string_lossy(),
        );
        let runner = write_stub_script(dir.path(), "stub-arc", &script);
        let coord = ExtensionEnsureCoordinator::new();
        let stop1 = PreviewStop::default();
        let stop2 = PreviewStop::default();

        let spawn_waiter = |stop: PreviewStop| {
            let c = coord.clone();
            let r = runner.clone();
            let d = dir.path().to_path_buf();
            std::thread::spawn(move || {
                let ctx = EnsureContext {
                    runner: Some(&r),
                    protocol_dir: Some(&d),
                    protocol_trusted: true,
                    edition: Edition::Full,
                };
                c.ensure_extensions(&ctx, &["webbed".to_string()], &stop, &mut |_| {})
            })
        };

        let t1 = spawn_waiter(stop1.clone());
        let deadline = Instant::now() + Duration::from_secs(15);
        while !pid_file.exists() {
            assert!(Instant::now() < deadline, "stub never wrote pid");
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid = std::fs::read_to_string(&pid_file)
            .expect("read pid")
            .trim()
            .to_string();

        let t2 = spawn_waiter(stop2.clone());
        // Let waiter 2 attach before cancelling both.
        std::thread::sleep(Duration::from_millis(30));

        stop1.stop();
        stop2.stop();
        assert_eq!(t1.join().unwrap(), Err(EnsureError::Cancelled));
        assert_eq!(t2.join().unwrap(), Err(EnsureError::Cancelled));

        // Verify the child process was actually killed (not left running for 30s).
        let kill_deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let alive = std::process::Command::new("kill")
                .args(["-0", &pid])
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !alive {
                break;
            }
            assert!(
                Instant::now() < kill_deadline,
                "stub process {pid} survived cancellation of all waiters"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[test]
    fn untrusted_protocol_and_managed_edition_never_invoke_ensure() {
        let dir = TempDir::new("refuse-untrusted-managed");
        let invoked = dir.path().join("invoked.flag");
        let script = format!(
            "#!/usr/bin/env python3\n\
             open({inv:?}, 'w').close()\n",
            inv = invoked.to_string_lossy(),
        );
        let runner = write_stub_script(dir.path(), "stub-arc", &script);
        let coord = ExtensionEnsureCoordinator::new();
        let stop = PreviewStop::default();

        let untrusted = EnsureContext {
            runner: Some(&runner),
            protocol_dir: Some(dir.path()),
            protocol_trusted: false,
            edition: Edition::Full,
        };
        let err = coord
            .ensure_extensions(&untrusted, &["webbed".to_string()], &stop, &mut |_| {})
            .expect_err("untrusted protocol must be refused");
        match err {
            EnsureError::Refused { code, message } => {
                assert_eq!(code.as_deref(), Some("untrusted_protocol"));
                assert!(message.contains("webbed"), "unexpected message: {message}");
            }
            EnsureError::Cancelled => panic!("unexpected cancel"),
        }

        let managed = EnsureContext {
            runner: Some(&runner),
            protocol_dir: Some(dir.path()),
            protocol_trusted: true,
            edition: Edition::Managed,
        };
        let err = coord
            .ensure_extensions(&managed, &["webbed".to_string()], &stop, &mut |_| {})
            .expect_err("managed edition must be refused");
        match err {
            EnsureError::Refused { code, message } => {
                assert_eq!(code.as_deref(), Some("edition_restricted"));
                assert!(
                    message.contains("built into"),
                    "unexpected message: {message}"
                );
            }
            EnsureError::Cancelled => panic!("unexpected cancel"),
        }

        assert!(
            !invoked.exists(),
            "stub must never be invoked for untrusted Protocol or Managed edition"
        );
    }

    #[cfg(unix)]
    #[test]
    fn structured_refusal_codes_surface_calmly() {
        let dir = TempDir::new("structured-refusals");
        for (code, msg, exit_code) in [
            (
                "pin_mismatch",
                "DuckDB extension webbed pin mismatch; run `arc upgrade webbed`.",
                2,
            ),
            (
                "offline_missing",
                "DuckDB extension webbed is not installed and offline mode forbids network downloads.",
                1,
            ),
            (
                "unvetted",
                "DuckDB extension anofox_forecast is not on the vetted allowlist.",
                2,
            ),
        ] {
            let script = format!(
                "#!/usr/bin/env python3\n\
                 import json, sys\n\
                 print(json.dumps({{'event':'refused','extension':'webbed','code':{code:?},'message':{msg:?}}}), flush=True)\n\
                 print(json.dumps({{'event':'done','ok':False}}), flush=True)\n\
                 sys.exit({exit_code})\n"
            );
            let runner = write_stub_script(dir.path(), &format!("stub-{code}"), &script);
            let coord = ExtensionEnsureCoordinator::new();
            let stop = PreviewStop::default();
            let ctx = EnsureContext {
                runner: Some(&runner),
                protocol_dir: Some(dir.path()),
                protocol_trusted: true,
                edition: Edition::Full,
            };
            let reqs = vec![PreviewExtensionRequest {
                name: "webbed".to_string(),
                pin_sha256: None,
            }];
            let err = run_with_extension_ensure::<()>(
                &coord,
                &ctx,
                &reqs,
                &stop,
                &mut |_| {},
                |_| {
                    Err(PreviewRefusal::ExtensionsMissing(vec![
                        "webbed".to_string(),
                    ]))
                },
            )
            .expect_err("refused ensure must return ExtensionRefused");
            assert_eq!(err, PreviewRefusal::ExtensionRefused(msg.to_string()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn run_inside_gate_with_ensure_releases_preview_gate_during_install() {
        let dir = TempDir::new("gate-release");
        let started = dir.path().join("started.flag");
        let release = dir.path().join("release.flag");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, time\n\
             print(json.dumps({{'event':'installing','extension':'webbed','source':'community'}}), flush=True)\n\
             open({started:?}, 'w').close()\n\
             deadline = time.time() + 60\n\
             while not os.path.exists({release:?}) and time.time() < deadline:\n\
             \x20   time.sleep(0.01)\n\
             print(json.dumps({{'event':'ready','extension':'webbed','source':'community','status':'installed','pinned':False}}), flush=True)\n\
             print(json.dumps({{'event':'done','ok':True}}), flush=True)\n",
            started = started.to_string_lossy(),
            release = release.to_string_lossy(),
        );
        let runner = write_stub_script(dir.path(), "stub-arc", &script);
        let hooks = crate::data_grid::PreviewHooks::isolated();
        let sibling = hooks.beside_the_grid();
        let coord = ExtensionEnsureCoordinator::new();
        let stop = PreviewStop::default();
        let statuses: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        let worker_hooks = hooks.clone();
        let worker_coord = coord.clone();
        let worker_stop = stop.clone();
        let worker_statuses = Arc::clone(&statuses);
        let worker_dir = dir.path().to_path_buf();
        let worker = std::thread::spawn(move || {
            let ctx = EnsureContext {
                runner: Some(&runner),
                protocol_dir: Some(&worker_dir),
                protocol_trusted: true,
                edition: Edition::Full,
            };
            let reqs = vec![PreviewExtensionRequest {
                name: "webbed".to_string(),
                pin_sha256: None,
            }];
            let attempts = AtomicUsize::new(0);
            let mut on_status = |msg: &str| {
                worker_statuses.lock().unwrap().push(msg.to_string());
            };
            run_inside_gate_with_ensure(
                &worker_hooks,
                &worker_coord,
                &ctx,
                &reqs,
                &worker_stop,
                &mut on_status,
                |_| {
                    if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        Err(PreviewRefusal::ExtensionsMissing(
                            vec!["webbed".to_string()],
                        ))
                    } else {
                        Ok(42_u32)
                    }
                },
            )
        });

        let deadline = Instant::now() + Duration::from_secs(15);
        while !started.exists() {
            assert!(Instant::now() < deadline, "stub never started");
            std::thread::sleep(Duration::from_millis(10));
        }

        // While the worker is blocked in `arc extensions ensure`, the preview
        // gate must be released so another reader on the same gate proceeds.
        assert_eq!(
            hooks.gate_live_count(),
            0,
            "preview gate must not be held during arc extensions ensure"
        );
        let sibling_answer = sibling.read_inside_until(|| false, || 99_u32);
        assert_eq!(sibling_answer, Some(99));

        std::fs::write(&release, "go").expect("release stub");
        let outcome = worker.join().expect("worker join");
        assert_eq!(outcome, Some(Ok(42)));
        assert_eq!(
            *statuses.lock().unwrap(),
            vec!["Installing webbed\u{2026}".to_string()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn reattaching_within_grace_window_reuses_in_flight_install() {
        let dir = TempDir::new("grace-reattach");
        let started = dir.path().join("started.flag");
        let release = dir.path().join("release.flag");
        let invocations = dir.path().join("invocations.log");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, time\n\
             with open({inv:?}, 'a') as f:\n\
             \x20   f.write('1\\n')\n\
             print(json.dumps({{'event':'installing','extension':'webbed','source':'community'}}), flush=True)\n\
             open({started:?}, 'w').close()\n\
             deadline = time.time() + 60\n\
             while not os.path.exists({release:?}) and time.time() < deadline:\n\
             \x20   time.sleep(0.01)\n\
             print(json.dumps({{'event':'ready','extension':'webbed','source':'community','status':'installed','pinned':False}}), flush=True)\n\
             print(json.dumps({{'event':'done','ok':True}}), flush=True)\n",
            inv = invocations.to_string_lossy(),
            started = started.to_string_lossy(),
            release = release.to_string_lossy(),
        );
        let runner = write_stub_script(dir.path(), "stub-arc", &script);
        let coord = ExtensionEnsureCoordinator::new();
        let stop1 = PreviewStop::default();
        let stop2 = PreviewStop::default();

        let c1 = coord.clone();
        let r1 = runner.clone();
        let d1 = dir.path().to_path_buf();
        let s1 = stop1.clone();
        let t1 = std::thread::spawn(move || {
            let ctx = EnsureContext {
                runner: Some(&r1),
                protocol_dir: Some(&d1),
                protocol_trusted: true,
                edition: Edition::Full,
            };
            c1.ensure_extensions(&ctx, &["webbed".to_string()], &s1, &mut |_| {})
        });

        let deadline = Instant::now() + Duration::from_secs(15);
        while !started.exists() {
            assert!(Instant::now() < deadline, "stub never started");
            std::thread::sleep(Duration::from_millis(10));
        }

        // Cancel the first waiter (simulating a quick form edit), then
        // immediately join with a second waiter within the grace window.
        stop1.stop();
        assert_eq!(t1.join().unwrap(), Err(EnsureError::Cancelled));

        let statuses2: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let c2 = coord.clone();
        let r2 = runner.clone();
        let d2 = dir.path().to_path_buf();
        let s2 = stop2.clone();
        let st2 = Arc::clone(&statuses2);
        let t2 = std::thread::spawn(move || {
            let ctx = EnsureContext {
                runner: Some(&r2),
                protocol_dir: Some(&d2),
                protocol_trusted: true,
                edition: Edition::Full,
            };
            c2.ensure_extensions(&ctx, &["webbed".to_string()], &s2, &mut |msg| {
                st2.lock().unwrap().push(msg.to_string());
            })
        });

        // Wait briefly past half the grace window to confirm the reaper did
        // not kill the child after waiter 2 attached.
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&release, "go").expect("release stub");
        assert_eq!(t2.join().unwrap(), Ok(()));
        assert_eq!(
            *statuses2.lock().unwrap(),
            vec!["Installing webbed\u{2026}".to_string()]
        );
        let lines: Vec<String> = std::fs::read_to_string(&invocations)
            .expect("read invocations")
            .lines()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            lines.len(),
            1,
            "second waiter must reuse the same arc child instead of spawning a second one"
        );
    }

    #[test]
    fn preview_mode_follows_linked_duckdb_library() {
        assert_eq!(preview_mode(Edition::Full), Extensions::linked());
        assert_eq!(preview_mode(Edition::Managed), Extensions::linked());
    }

    #[test]
    fn managed_edition_refuses_non_built_in_extension_requests_before_attempt() {
        let dir = TempDir::new("managed-req-gate");
        let coordinator = ExtensionEnsureCoordinator::new();
        let stop = PreviewStop::default();
        let ctx = EnsureContext {
            protocol_dir: Some(&dir.0),
            runner: None,
            protocol_trusted: true,
            edition: Edition::Managed,
        };
        let reqs = [PreviewExtensionRequest {
            name: "h3".to_string(),
            pin_sha256: None,
        }];
        let mut attempted = false;
        let err = run_with_extension_ensure(&coordinator, &ctx, &reqs, &stop, &mut |_| {}, |_| {
            attempted = true;
            Ok(())
        })
        .expect_err("managed edition must refuse h3 before touching DuckDB");
        assert!(!attempted, "attempt must not run for a refused extension");
        assert!(
            matches!(&err, PreviewRefusal::ExtensionRefused(msg) if msg.contains("h3") && msg.contains("built into")),
            "expected ExtensionRefused naming h3, got {err:?}"
        );

        // Built-in extensions (such as spatial) pass the edition check.
        let spatial = [PreviewExtensionRequest {
            name: "spatial".to_string(),
            pin_sha256: None,
        }];
        assert!(check_edition_allows_requests(Edition::Managed, &spatial).is_ok());
        assert!(check_edition_allows_requests(Edition::Full, &reqs).is_ok());
    }
}

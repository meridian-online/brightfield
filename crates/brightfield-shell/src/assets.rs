//! Local downloaded assets bridge over `arc` (`BRIGHTFIELD_RUN_AS_ARC`).
//!
//! `arcform` owns the compiled-in pack catalogue, atomic verified asset store,
//! storage inspector, and download/verification logic. Brightfield drives those
//! operations through the same child-process bridge as [`crate::run`]:
//!
//! - [`PreflightJob`] runs `arc run --preflight-assets --json` so callers can
//!   classify which packs are satisfied, auto-downloadable, or require
//!   confirmation without touching the network.
//! - [`AssetTransfer`] runs `arc assets pull|update --json` on a background
//!   worker, streaming [`DownloadEvent`] NDJSON updates to callers and killing
//!   the child cleanly on [`AssetTransfer::cancel`].
//! - [`AssetsListJob`] runs `arc assets list [--protocol <dir>] --json` to load
//!   the three-category [`StorageSummary`].
//! - [`run_asset_action`] runs single-shot `arc assets <args...>` commands
//!   (`remove`, `inspect`, `clear`, `verify`) on a background worker.
//! - [`managed_assets_dir`] resolves the Mac App Store sandbox container path
//!   passed to `arc` via [`crate::run::ASSETS_DIR_ENV`] in [`Edition::Managed`].

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::edition::Edition;
use crate::run::{arc_command, arc_with_args, hold_for, without_colour_codes, ArcOutput, Runner};

/// Default pinning policy for a local asset pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackPolicy {
    /// Reference packs float on the active installed revision by default and
    /// may also be pinned explicitly in `packs:`.
    Rolling,
    /// Model and embedding weight packs require an explicit pin in `packs:`.
    Pinned,
}

/// How an installed revision entered the local store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstalledVia {
    Rolling,
    Pinned,
}

/// High-level installation status for one operator pack row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorPackStatus {
    NotDownloaded,
    InstalledCurrent,
    UpdateAvailable,
    Corrupt,
}

/// How an open Protocol relates to a pack when `--protocol <dir>` is passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolPinState {
    Unused,
    Floating,
    PinnedCurrent,
    PinnedOlder,
    PinnedUnknown,
}

/// Protocol-relative pin details attached to an [`OperatorPackSummary`] when
/// `arc assets list --protocol <dir> --json` is invoked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolPinStatus {
    pub used: bool,
    pub state: ProtocolPinState,
    #[serde(default)]
    pub pinned_rev: Option<String>,
    #[serde(default)]
    pub pinned_sha256: Option<String>,
    pub pinned_installed: bool,
    pub update_available: bool,
}

/// One installed revision of an operator pack in the local store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledRevision {
    pub rev: String,
    pub pack_sha256: String,
    pub installed_bytes: u64,
    pub installed_at: String,
    pub installed_via: InstalledVia,
    pub path: PathBuf,
}

/// Summary row for one operator pack (one row per pack in the catalogue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorPackSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub operators: Vec<String>,
    pub policy: PackPolicy,
    pub status: OperatorPackStatus,
    #[serde(default)]
    pub active_rev: Option<String>,
    #[serde(default)]
    pub latest_rev: Option<String>,
    #[serde(default)]
    pub installed_revisions: Vec<InstalledRevision>,
    pub total_installed_bytes: u64,
    pub download_bytes: u64,
    pub unpacked_bytes: u64,
    pub licence: String,
    #[serde(default)]
    pub protocol_pin_status: Option<ProtocolPinStatus>,
}

/// One cached remote file in `arc`'s shared HTTP fetch cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedFetchEntry {
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
    #[serde(default)]
    pub fetched_at: Option<String>,
}

/// Summary of the shared HTTP fetch cache (`cached_datasets`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedDatasetsSummary {
    #[serde(default)]
    pub path: Option<PathBuf>,
    pub file_count: usize,
    pub bytes: u64,
    #[serde(default)]
    pub entries: Vec<CachedFetchEntry>,
}

/// One aggregate row under [`RuntimeArtefactsSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeArtefactItem {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    #[serde(default)]
    pub path: Option<PathBuf>,
    pub clearable: bool,
    #[serde(default)]
    pub clear_category: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// Summary of runtime-managed stores (`runtime_artefacts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeArtefactsSummary {
    pub bytes: u64,
    #[serde(default)]
    pub items: Vec<RuntimeArtefactItem>,
}

/// Complete three-category storage report returned by `arc assets list --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageSummary {
    pub assets_root: PathBuf,
    pub free_bytes: u64,
    pub total_bytes: u64,
    #[serde(default)]
    pub operator_packs: Vec<OperatorPackSummary>,
    pub cached_datasets: CachedDatasetsSummary,
    pub runtime_artefacts: RuntimeArtefactsSummary,
}

/// Catalogue revision metadata returned by `arc assets inspect <pack-id> --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRevisionInfo {
    pub rev: String,
    pub released_at: String,
    pub pack_sha256: String,
    pub download_bytes: u64,
    pub unpacked_bytes: u64,
    pub licence: String,
    pub attribution_url: String,
    #[serde(default)]
    pub urls: Vec<String>,
    pub file_count: usize,
    pub installed: bool,
}

/// Installed revision detail returned by `arc assets inspect <pack-id> --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledRevisionInspect {
    pub rev: String,
    pub pack_sha256: String,
    pub installed_bytes: u64,
    pub installed_at: String,
    pub installed_via: InstalledVia,
    pub path: PathBuf,
    pub data_dir: PathBuf,
    pub file_count: usize,
    pub healthy: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// Detailed single-pack inspection report returned by `arc assets inspect <pack-id> --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackInspectReport {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub operators: Vec<String>,
    pub policy: PackPolicy,
    pub status: OperatorPackStatus,
    #[serde(default)]
    pub active_rev: Option<String>,
    #[serde(default)]
    pub latest_rev: Option<String>,
    pub total_installed_bytes: u64,
    pub licence: String,
    pub attribution_url: String,
    #[serde(default)]
    pub installed_revisions: Vec<InstalledRevisionInspect>,
    #[serde(default)]
    pub available_revisions: Vec<PackRevisionInfo>,
}

/// Result returned by `arc assets remove <pack-id>[@<rev>] --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveReport {
    pub pack_id: String,
    #[serde(default)]
    pub rev: Option<String>,
    #[serde(default)]
    pub removed_revisions: Vec<String>,
    pub reclaimed_bytes: u64,
}

/// Result returned by `arc assets clear --category <cat> --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearReport {
    pub category: String,
    #[serde(default)]
    pub path: Option<PathBuf>,
    pub reclaimed_bytes: u64,
}

/// Per-revision verification outcome returned by `arc assets verify --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyRevisionResult {
    pub pack_id: String,
    pub rev: String,
    pub pack_sha256: String,
    pub path: PathBuf,
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// Aggregate verification report returned by `arc assets verify [<pack-id>] --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyReport {
    pub ok: bool,
    pub checked: usize,
    pub failed: usize,
    #[serde(default)]
    pub results: Vec<VerifyRevisionResult>,
}

/// One pack required by steps that would run in [`PreflightReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightPack {
    pub pack_id: String,
    pub name: String,
    pub policy: String,
    pub rev: String,
    pub pack_sha256: String,
    pub download_bytes: u64,
    pub unpacked_bytes: u64,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub reasons: Vec<String>,
    /// The `arc assets pull` argument that installs this revision: `<id>@<rev>`
    /// for a pinned pack, or the bare `<id>` for an unpinned rolling pack.
    pub pull: String,
}

/// A pin under `packs:` naming a revision not in this binary's catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnknownPin {
    pub pack_id: String,
    pub rev: String,
    pub sha256: String,
    #[serde(default)]
    pub steps: Vec<String>,
}

/// Report returned by `arc run --preflight-assets --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub assets_root: PathBuf,
    pub free_bytes: u64,
    pub threshold_bytes: u64,
    #[serde(default)]
    pub satisfied: Vec<PreflightPack>,
    #[serde(default)]
    pub auto_download: Vec<PreflightPack>,
    #[serde(default)]
    pub confirm_required: Vec<PreflightPack>,
    #[serde(default)]
    pub corrupt: Vec<PreflightPack>,
    #[serde(default)]
    pub unknown_pins: Vec<UnknownPin>,
}

/// Structured lifecycle events emitted on stdout by `arc assets pull|update --json`.
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DownloadEvent {
    PackStart {
        pack_id: String,
        rev: String,
        download_bytes: u64,
        unpacked_bytes: u64,
    },
    PackProgress {
        pack_id: String,
        downloaded_bytes: u64,
        total_bytes: u64,
        bytes_per_sec: u64,
    },
    PackVerifying {
        pack_id: String,
    },
    PackExtracting {
        pack_id: String,
    },
    PackComplete {
        pack_id: String,
        rev: String,
        pack_sha256: String,
        installed_bytes: u64,
        path: PathBuf,
    },
    PackError {
        pack_id: String,
        code: String,
        message: String,
    },
}

/// Updates yielded by [`AssetTransfer::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetTransferUpdate {
    /// One structured NDJSON lifecycle event from `arc assets pull|update --json`.
    Event(DownloadEvent),
    /// All requested transfers finished cleanly (exit status 0).
    Finished,
    /// The transfer was cancelled via [`AssetTransfer::cancel`].
    Cancelled,
    /// The transfer failed (spawn error, non-zero exit, or malformed NDJSON).
    Failed(String),
}

/// Pure resolver for [`managed_assets_dir`]: returns
/// `<home>/Library/Application Support/Brightfield/assets` in
/// [`Edition::Managed`] when `home` is non-empty, and `None` in
/// [`Edition::Full`] (where `arc` resolves `$ARCFORM_ASSETS_DIR` or
/// `~/.arcform/assets`).
#[must_use]
pub fn managed_assets_dir_from(edition: Edition, home: Option<&Path>) -> Option<PathBuf> {
    match edition {
        Edition::Managed => home.filter(|h| !h.as_os_str().is_empty()).map(|h| {
            h.join("Library")
                .join("Application Support")
                .join("Brightfield")
                .join("assets")
        }),
        Edition::Full => None,
    }
}

/// The asset store root for [`Edition::Managed`] inside the App Sandbox
/// container (`<container>/Library/Application Support/Brightfield/assets`),
/// or `None` in [`Edition::Full`].
///
/// Under macOS App Sandbox, `HOME` points to the app's container `Data`
/// directory (`~/Library/Containers/<bundle id>/Data`), so this path stays
/// inside the sandbox container without requiring user folder grants.
#[must_use]
pub fn managed_assets_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir);
    managed_assets_dir_from(crate::edition::current(), home.as_deref())
}

/// Whether a child `arc` process should receive an injected `ARCFORM_ASSETS_DIR`:
/// returns `None` when `current_env` is already set and non-empty (honouring
/// explicit overrides), otherwise [`managed_assets_dir_from`].
#[must_use]
pub(crate) fn managed_assets_dir_override(
    edition: Edition,
    current_env: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if current_env.is_some_and(|v| !v.is_empty()) {
        return None;
    }
    managed_assets_dir_from(edition, home)
}

/// A neutral working directory for `arc assets` calls that read no Protocol.
fn neutral_dir() -> PathBuf {
    std::env::temp_dir()
}

/// Best human-readable failure message from a failed [`ArcOutput`].
fn refusal_from_output(out: &ArcOutput, fallback: &str) -> String {
    let stderr = out.stderr.trim();
    if !stderr.is_empty() {
        return stderr.strip_prefix("error: ").unwrap_or(stderr).to_string();
    }
    let stdout = out.stdout.trim();
    if !stdout.is_empty() {
        return stdout.to_string();
    }
    fallback.to_string()
}

/// Background worker running `arc run --preflight-assets --json` for one Protocol.
pub struct PreflightJob {
    dir: PathBuf,
    outcome: Receiver<Result<PreflightReport, String>>,
    done: bool,
}

impl PreflightJob {
    /// Start an async preflight check for the Protocol in `dir`.
    #[must_use]
    pub fn begin(runner: &Runner, dir: &Path, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, outcome) = mpsc::channel();
        let runner = runner.clone();
        let worker_dir = dir.to_path_buf();
        std::thread::spawn(move || {
            crate::protocol_panels::wait_for_db_reads(&worker_dir);
            let params = crate::run_params::args(&worker_dir);
            let mut args = vec!["run", "--preflight-assets", "--json"];
            args.extend(params.iter().map(String::as_str));
            let out = arc_with_args(&runner, &worker_dir, &args);
            let result = if out.succeeded {
                serde_json::from_str::<PreflightReport>(&out.stdout)
                    .map_err(|e| format!("arc preflight output did not read as JSON: {e}"))
            } else {
                Err(refusal_from_output(
                    &out,
                    "arc preflight exited without reporting a reason",
                ))
            };
            tx.send(result).ok();
            wake();
        });
        Self {
            dir: dir.to_path_buf(),
            outcome,
            done: false,
        }
    }

    /// The directory of the Protocol being preflighted.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Poll for the preflight result without blocking.
    pub fn take(&mut self) -> Option<Result<PreflightReport, String>> {
        if self.done {
            return None;
        }
        match self.outcome.try_recv() {
            Ok(res) => {
                self.done = true;
                Some(res)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.done = true;
                Some(Err(format!(
                    "preflight for {} stopped without an answer",
                    self.dir.display()
                )))
            }
        }
    }

    /// Block until the preflight worker finishes.
    ///
    /// # Errors
    ///
    /// Returns the error message if `arc run --preflight-assets --json` fails,
    /// its stdout is not valid JSON, or the worker thread stops unexpectedly.
    pub fn wait(mut self) -> Result<PreflightReport, String> {
        if let Some(res) = self.take() {
            return res;
        }
        self.outcome.recv().unwrap_or_else(|_| {
            Err(format!(
                "preflight for {} stopped without an answer",
                self.dir.display()
            ))
        })
    }
}

/// Background worker running `arc assets list [--protocol <dir>] --json`.
pub struct AssetsListJob {
    outcome: Receiver<Result<StorageSummary, String>>,
    done: bool,
}

impl AssetsListJob {
    /// Start an async storage-summary query, optionally annotated with pin
    /// status for `protocol_dir`.
    #[must_use]
    pub fn begin(
        runner: &Runner,
        protocol_dir: Option<&Path>,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, outcome) = mpsc::channel();
        let program = runner.program().to_path_buf();
        let protocol_dir = protocol_dir.map(Path::to_path_buf);
        std::thread::spawn(move || {
            let work_dir = protocol_dir.clone().unwrap_or_else(neutral_dir);
            let _hold = protocol_dir.as_deref().map(hold_for);
            let mut args: Vec<OsString> = vec![OsString::from("assets"), OsString::from("list")];
            if let Some(proto) = &protocol_dir {
                args.push(OsString::from("--protocol"));
                args.push(proto.as_os_str().to_os_string());
            }
            args.push(OsString::from("--json"));
            let output = arc_command(&program, &work_dir, &args).output();
            let result = match output {
                Ok(out) => {
                    let parsed_out = ArcOutput {
                        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                        stderr: without_colour_codes(&String::from_utf8_lossy(&out.stderr)),
                        succeeded: out.status.success(),
                    };
                    if parsed_out.succeeded {
                        serde_json::from_str::<StorageSummary>(&parsed_out.stdout)
                            .map(|mut summary| {
                                crate::earlier_examples::add_row(
                                    &mut summary,
                                    protocol_dir.as_deref(),
                                );
                                summary
                            })
                            .map_err(|e| {
                                format!("arc assets list output did not read as JSON: {e}")
                            })
                    } else {
                        Err(refusal_from_output(
                            &parsed_out,
                            "arc assets list exited without reporting a reason",
                        ))
                    }
                }
                Err(e) => Err(format!(
                    "Brightfield could not start its background engine: {e}"
                )),
            };
            tx.send(result).ok();
            wake();
        });
        Self {
            outcome,
            done: false,
        }
    }

    /// Poll for the storage summary without blocking.
    pub fn take(&mut self) -> Option<Result<StorageSummary, String>> {
        if self.done {
            return None;
        }
        match self.outcome.try_recv() {
            Ok(res) => {
                self.done = true;
                Some(res)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.done = true;
                Some(Err("assets list stopped without an answer".to_string()))
            }
        }
    }

    /// Block until the storage-summary worker finishes.
    ///
    /// # Errors
    ///
    /// Returns the error message if `arc assets list --json` fails, its stdout
    /// is not valid JSON, or the worker thread stops unexpectedly.
    pub fn wait(mut self) -> Result<StorageSummary, String> {
        if let Some(res) = self.take() {
            return res;
        }
        self.outcome
            .recv()
            .unwrap_or_else(|_| Err("assets list stopped without an answer".to_string()))
    }
}

/// Background worker running a single-shot `arc assets <args...>` action
/// (`remove`, `inspect`, `clear`, `verify`).
pub struct AssetActionJob {
    outcome: Receiver<Result<String, String>>,
    done: bool,
}

impl AssetActionJob {
    /// Poll for the action's stdout (on success) or failure message without blocking.
    pub fn take(&mut self) -> Option<Result<String, String>> {
        if self.done {
            return None;
        }
        match self.outcome.try_recv() {
            Ok(res) => {
                self.done = true;
                Some(res)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.done = true;
                Some(Err("asset action stopped without an answer".to_string()))
            }
        }
    }

    /// Block until the action completes.
    ///
    /// # Errors
    ///
    /// Returns stripped stderr if the `arc assets` command exits non-zero, or
    /// an error message if the runner cannot start or the worker stops early.
    pub fn wait(mut self) -> Result<String, String> {
        if let Some(res) = self.take() {
            return res;
        }
        self.outcome
            .recv()
            .unwrap_or_else(|_| Err("asset action stopped without an answer".to_string()))
    }
}

/// Run one `arc assets <args...>` command asynchronously (such as `remove`,
/// `inspect`, `clear`, or `verify`) and return its stdout on exit 0 or stripped
/// stderr on failure.
#[must_use]
pub fn run_asset_action(
    runner: &Runner,
    args: &[&str],
    wake: impl Fn() + Send + 'static,
) -> AssetActionJob {
    let (tx, outcome) = mpsc::channel();
    let runner = runner.clone();
    let mut full_args: Vec<String> = Vec::with_capacity(args.len() + 1);
    full_args.push("assets".to_string());
    full_args.extend(args.iter().map(|s| (*s).to_string()));
    std::thread::spawn(move || {
        let arg_refs: Vec<&str> = full_args.iter().map(String::as_str).collect();
        let out = arc_with_args(&runner, &neutral_dir(), &arg_refs);
        let result = if out.succeeded {
            Ok(out.stdout)
        } else {
            Err(refusal_from_output(
                &out,
                "arc assets command exited without reporting a reason",
            ))
        };
        tx.send(result).ok();
        wake();
    });
    AssetActionJob {
        outcome,
        done: false,
    }
}

/// Inspect one pack from the pinned `arc` binary's catalogue synchronously
/// (`arc assets inspect <pack_id> --json`). Reads no network; honours
/// `$ARCFORM_ASSETS_CATALOGUE`.
///
/// # Errors
///
/// Returns arc's refusal if `pack_id` is unknown or the JSON cannot be parsed.
pub fn inspect_pack(runner: &Runner, pack_id: &str) -> Result<PackInspectReport, String> {
    let out = arc_with_args(
        runner,
        &neutral_dir(),
        &["assets", "inspect", pack_id, "--json"],
    );
    if !out.succeeded {
        return Err(refusal_from_output(
            &out,
            "arc assets inspect exited without reporting a reason",
        ));
    }
    serde_json::from_str(&out.stdout)
        .map_err(|e| format!("could not read arc's pack details for {pack_id}: {e}"))
}

/// Clear the unchanged earlier versions of the examples on a worker, keeping
/// the Protocol in `open` ([`crate::earlier_examples::clear`]). arc is not
/// asked: the examples' folders are Brightfield's own.
#[must_use]
pub fn clear_earlier_examples(
    open: Option<PathBuf>,
    wake: impl Fn() + Send + 'static,
) -> AssetActionJob {
    let (tx, outcome) = mpsc::channel();
    std::thread::spawn(move || {
        let result = crate::earlier_examples::clear(open.as_deref()).map(|()| String::new());
        tx.send(result).ok();
        wake();
    });
    AssetActionJob {
        outcome,
        done: false,
    }
}

/// Background worker streaming NDJSON progress events from one or more
/// `arc assets pull|update --json` invocations, with clean child cancellation.
pub struct AssetTransfer {
    updates: Receiver<AssetTransferUpdate>,
    cancelled: Arc<AtomicBool>,
    active_child: Arc<Mutex<Option<Child>>>,
    active: bool,
}

impl AssetTransfer {
    /// Start an async `arc assets pull <pack> [--force] --json` transfer.
    #[must_use]
    pub fn pull(
        runner: &Runner,
        pack: &str,
        force: bool,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        Self::pull_many(runner, vec![pack.to_string()], force, wake)
    }

    /// Start a sequential batch of `arc assets pull <pack> [--force] --json`
    /// transfers on one worker thread, stopping immediately on cancel or error.
    #[must_use]
    pub fn pull_many(
        runner: &Runner,
        packs: Vec<String>,
        force: bool,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let commands: Vec<Vec<String>> = packs
            .into_iter()
            .map(|pack| {
                let mut args = vec!["assets".to_string(), "pull".to_string(), pack];
                if force {
                    args.push("--force".to_string());
                }
                args.push("--json".to_string());
                args
            })
            .collect();
        Self::spawn(runner, commands, wake)
    }

    /// Start an async `arc assets update <pack-id|--all> --json` transfer.
    #[must_use]
    pub fn update(
        runner: &Runner,
        pack_id: Option<&str>,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let mut args = vec!["assets".to_string(), "update".to_string()];
        match pack_id {
            Some(id) => args.push(id.to_string()),
            None => args.push("--all".to_string()),
        }
        args.push("--json".to_string());
        Self::spawn(runner, vec![args], wake)
    }

    fn spawn(
        runner: &Runner,
        commands: Vec<Vec<String>>,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, updates) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let active_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let program = runner.program().to_path_buf();
        let cancel_flag = Arc::clone(&cancelled);
        let child_slot = Arc::clone(&active_child);

        std::thread::spawn(move || {
            let emit = |update: AssetTransferUpdate| {
                let _ = tx.send(update);
                wake();
            };

            if commands.is_empty() {
                emit(AssetTransferUpdate::Finished);
                return;
            }

            let work_dir = neutral_dir();
            for args in commands {
                if cancel_flag.load(Ordering::SeqCst) {
                    emit(AssetTransferUpdate::Cancelled);
                    return;
                }

                let mut cmd = arc_command(&program, &work_dir, &args);
                cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
                let mut child = match cmd.spawn() {
                    Ok(child) => child,
                    Err(e) => {
                        emit(AssetTransferUpdate::Failed(format!(
                            "Brightfield could not start its background engine: {e}"
                        )));
                        return;
                    }
                };

                let Some(stdout) = child.stdout.take() else {
                    let _ = child.kill();
                    let _ = child.wait();
                    emit(AssetTransferUpdate::Failed(
                        "asset transfer stdout pipe was unavailable".to_string(),
                    ));
                    return;
                };
                let stderr = child.stderr.take();

                // Register the child under the lock while checking cancellation
                // atomically so cancel() can never miss a just-spawned process.
                {
                    let mut slot = child_slot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if cancel_flag.load(Ordering::SeqCst) {
                        let _ = child.kill();
                        let _ = child.wait();
                        drop(slot);
                        emit(AssetTransferUpdate::Cancelled);
                        return;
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

                let mut last_pack_error: Option<String> = None;
                let mut parse_error: Option<String> = None;
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    match line {
                        Ok(text) => {
                            let trimmed = text.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            match serde_json::from_str::<DownloadEvent>(trimmed) {
                                Ok(ev) => {
                                    if let DownloadEvent::PackError { message, .. } = &ev {
                                        last_pack_error = Some(message.clone());
                                    }
                                    emit(AssetTransferUpdate::Event(ev));
                                }
                                Err(e) => {
                                    if parse_error.is_none() {
                                        parse_error = Some(format!(
                                            "asset transfer emitted unreadable JSON: {e}"
                                        ));
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            if !cancel_flag.load(Ordering::SeqCst) && parse_error.is_none() {
                                parse_error =
                                    Some(format!("failed reading asset transfer output: {e}"));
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
                    let mut slot = child_slot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    slot.take()
                };
                let status = child.and_then(|mut c| c.wait().ok());

                if cancel_flag.load(Ordering::SeqCst) {
                    emit(AssetTransferUpdate::Cancelled);
                    return;
                }

                if let Some(err) = parse_error {
                    emit(AssetTransferUpdate::Failed(err));
                    return;
                }

                let succeeded = status.is_some_and(|s| s.success());
                if !succeeded {
                    let message = if !stderr_text.trim().is_empty() {
                        let trimmed = stderr_text.trim();
                        trimmed
                            .strip_prefix("error: ")
                            .unwrap_or(trimmed)
                            .to_string()
                    } else if let Some(msg) = last_pack_error {
                        msg
                    } else if let Some(s) = status {
                        format!("asset transfer exited with {s}")
                    } else {
                        "asset transfer exited without status".to_string()
                    };
                    emit(AssetTransferUpdate::Failed(message));
                    return;
                }
            }

            emit(AssetTransferUpdate::Finished);
        });

        Self {
            updates,
            cancelled,
            active_child,
            active: true,
        }
    }

    /// Drain all queued updates without blocking.
    pub fn poll(&mut self) -> Vec<AssetTransferUpdate> {
        let mut drained = Vec::new();
        loop {
            match self.updates.try_recv() {
                Ok(update) => {
                    if matches!(
                        update,
                        AssetTransferUpdate::Finished
                            | AssetTransferUpdate::Cancelled
                            | AssetTransferUpdate::Failed(_)
                    ) {
                        self.active = false;
                    }
                    drained.push(update);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.active {
                        self.active = false;
                        drained.push(if self.cancelled.load(Ordering::SeqCst) {
                            AssetTransferUpdate::Cancelled
                        } else {
                            AssetTransferUpdate::Failed(
                                "asset transfer stopped without reporting completion".to_string(),
                            )
                        });
                    }
                    break;
                }
            }
        }
        drained
    }

    /// Cancel the transfer and kill the active child process without blocking
    /// the calling thread. The worker reaps the child and emits
    /// [`AssetTransferUpdate::Cancelled`].
    pub fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let mut slot = self
            .active_child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(child) = slot.as_mut() {
            let _ = child.kill();
        }
    }

    /// Whether the transfer is still running (has not yet delivered a terminal
    /// [`AssetTransferUpdate::Finished`], [`AssetTransferUpdate::Cancelled`],
    /// or [`AssetTransferUpdate::Failed`] update).
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }
}

impl Drop for AssetTransfer {
    fn drop(&mut self) {
        if self.active {
            self.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_assets_dir_override_respects_edition_and_explicit_env() {
        let home = Path::new("/Users/example/Library/Containers/online.meridian.brightfield/Data");
        let expected = home.join("Library/Application Support/Brightfield/assets");

        assert_eq!(
            managed_assets_dir_override(Edition::Managed, None, Some(home)),
            Some(expected.clone())
        );
        assert_eq!(
            managed_assets_dir_override(Edition::Managed, Some(OsStr::new("")), Some(home)),
            Some(expected)
        );
        assert_eq!(
            managed_assets_dir_override(
                Edition::Managed,
                Some(OsStr::new("/tmp/custom-assets")),
                Some(home)
            ),
            None
        );
        assert_eq!(
            managed_assets_dir_override(Edition::Full, None, Some(home)),
            None
        );
    }
}

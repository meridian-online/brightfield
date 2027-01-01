//! `StepPane`: vertical split editor and live DuckDB query inspection pane
//! rendered when `CanvasHolds::Step { step }` holds the canvas.
//!
//! Manages per-step SQL buffers (`StepSqlBuffer`), non-blocking background
//! `WarmPreview` execution coordinated through `ProtocolDbGate` and
//! `own_files::try_database_lock`, CTE cursor/chip switching,
//! multi-output tabs, `op:` `step_values` display, `check:` pass/fail view,
//! `measure:` delta display, two-writer `Cmd+S` rewrite/record, and Disk
//! reload.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use brightfield_engine::{
    analyse_cursor, lex_sql, CursorAnalysis, PreviewRefusal, PreviewStop, ProtocolDbGate,
    ProtocolPreviewOpen, StepPreviewResult, WarmPreview, WarmSchema,
};
use brightfield_protocol::graph::{AssetId, SeamKind, StepId};
use brightfield_workbench::chrome;
use brightfield_workbench::subject::Tone;
use meridian_design::{control, radius, semantic, spacing, typography};
use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::column_header::{ColumnBandFacts, GridDensity};
use crate::data_grid::{
    self, CellText, ColumnWidths, GridColumn, HeaderStyle, RowSource, TableOptions,
    PREVIEW_STATISTICS,
};
use crate::design::{to_color32, Mode};
use crate::editor::Access;
use crate::one_step::facts_of_column;
use crate::protocol::{mono_font, ui_font, StepValuesView};
use crate::step_editor::{draw_step_sql_editor, StepEditorInput, StepEditorState};

use super::{CanvasHolds, MeridianApp};

/// Default share of the split height given to the top editor pane.
const DEFAULT_SPLIT_RATIO: f32 = 0.42;

/// The most of the pane the SQL takes before it scrolls, until the split is
/// dragged: what the step makes keeps the larger part.
const MOST_SQL_SHARE: f32 = 0.4;

/// The room Reload from disk takes at the end of the SQL's foot.
const RELOAD_WIDTH: f32 = 112.0;

/// Minimum logical height allocated to either half of the vertical split.
const MIN_PANE_HEIGHT: f32 = 120.0;

/// Drag hit-zone half-thickness around the horizontal split divider.
const SPLIT_GRAB_HALF: f32 = 4.0;

/// Debounce delay after a SQL text edit before launching a preview query.
const EDIT_DEBOUNCE: Duration = Duration::from_millis(50);

/// Maximum rows fetched per live preview page.
const PREVIEW_ROW_LIMIT: usize = 500;

/// Maximum local file bytes pre-loaded for literal file-reader calls.
const PREVIEW_FILE_LIMIT: u64 = 128 * 1024 * 1024;

/// Notification id for step SQL save / conflict errors.
const STEP_SQL_BANNER: &str = "step-sql-save";

/// The banner that says a sort was saved as SQL alone.
const SORT_KEPT_AS_SQL: &str = "sort-kept-as-sql";

/// Editable in-memory buffer for one step's SQL file or pending `TypedStep`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepSqlBuffer {
    /// Bytes last read from disk or written by `arc sql rewrite` / `record`.
    pub saved: String,
    /// Current editor buffer contents.
    pub current: String,
    /// Whether `current` differs from `saved`.
    pub dirty: bool,
    /// Armed after a first `Cmd+S` detects an external disk edit; a second
    /// consecutive `Cmd+S` overwrites disk. Cleared by any edit or reload.
    pub conflict_armed: bool,
    /// Whether this buffer may be edited and saved (false on restricted or
    /// read-only Protocols, model-written steps, and steps inside a block).
    pub writable: bool,
    /// Enclosing block name when this step sits inside a block (so it opens
    /// read-only until block SQL rewrites are supported).
    pub in_block: Option<String>,
    /// Relative or absolute path to the backing SQL file on disk, or `None`
    /// for an unsaved `TypedStep`.
    pub path: Option<PathBuf>,
}

/// What a step the model writes says above its SQL, which is read-only there.
pub const MODEL_WRITES_THIS_STEP: &str =
    "Read-only: the model writes this step. Change the model to change it.";

/// Live preview state shown in the bottom pane of `StepPane`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepPreviewStatus {
    /// Nothing queried yet.
    Idle,
    /// Waiting on debounce or worker execution.
    Pending,
    /// Fresh rows (or 0-row passing check) are ready.
    Ready,
    /// Last query failed; prior valid rows remain visible faded beneath the error.
    ErrorStaleRows(String),
    /// One or more upstream steps have not run yet and have no table in DB.
    MissingUpstream(Vec<String>),
    /// A Protocol run holds the DB gate or lock; preview declined without blocking.
    RunInProgress,
    /// Refused because the script reads or mutates an in-place table.
    InPlaceMutation(String),
    /// Protocol is untrusted; preview does not run.
    NeedsTrust,
    /// Step file could not be read from disk.
    Unreadable(String),
}

/// Read-only snapshot of `StepPane` state exposed for UI assertions and tests.
#[derive(Clone, Debug)]
pub struct StepPaneSnapshot {
    pub step: Option<String>,
    pub buffer: Option<StepSqlBuffer>,
    pub status: StepPreviewStatus,
    pub status_lead: String,
    pub error_line: Option<String>,
    pub active_cte: Option<String>,
    pub ctes: Vec<String>,
    pub cte_chips: Vec<(String, egui::Rect)>,
    pub final_chip: Option<egui::Rect>,
    pub output_tabs: Vec<(AssetId, egui::Rect)>,
    pub reload_button: Option<egui::Rect>,
    pub preview_rows: u64,
    pub preview_columns: Vec<String>,
    pub preview_cell_sample: Vec<Vec<String>>,
    pub preview_is_stale_faded: bool,
    pub has_statistics_band: bool,
    pub recognised_badge: Option<String>,
    pub conflict_notice: Option<String>,
    pub save_error: Option<String>,
    pub completion_open: bool,
    pub completions: Vec<String>,
    pub split_ratio: f32,
    pub is_read_only: bool,
    pub is_op_step: bool,
    pub is_check_step: bool,
    pub check_pass_line: Option<String>,
}

/// Converted preview table snapshot held on the UI thread across errors.
struct LastValidPreview {
    step: StepId,
    columns: Vec<GridColumn>,
    rows: Vec<Vec<CellText>>,
    total_rows: u64,
    band_facts: Option<ColumnBandFacts>,
    measure_value: Option<f64>,
    previous_measure: Option<f64>,
    /// The CTE these rows are of, or `None` for the step's own query.
    active_cte: Option<String>,
    /// Whether they were read from the filter or sort arc wrote with only its
    /// clause changed, which keeps every column the step reads.
    keeps_columns: bool,
}

/// Minimal `RowSource` over a [`LastValidPreview`] snapshot for `data_grid`.
struct SnapshotRowSource<'a> {
    columns: &'a [GridColumn],
    rows: &'a [Vec<CellText>],
    total_rows: u64,
}

impl RowSource for SnapshotRowSource<'_> {
    fn prepare(&mut self, _visible: std::ops::Range<u64>) {}

    fn total_rows(&self) -> u64 {
        self.total_rows
    }

    fn columns(&self) -> &[GridColumn] {
        self.columns
    }

    fn cell_text(&self, row: u64, col: usize) -> Option<CellText> {
        let idx = usize::try_from(row).ok()?;
        self.rows.get(idx)?.get(col).cloned()
    }
}

/// Debounced preview request queued on the UI thread.
struct PendingPreviewAsk {
    step: StepId,
    due: Instant,
    force_cursor_byte: Option<usize>,
}

/// File metadata fingerprint `(mtime_nanos, byte_len)` for cache invalidation.
type FileStamp = (Option<u128>, u64);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    Some((mtime, meta.len()))
}

fn wal_path_for(db_path: &Path) -> PathBuf {
    let mut wal = db_path.as_os_str().to_os_string();
    wal.push(".wal");
    PathBuf::from(wal)
}

/// Build `ARC_PARAM_<NAME_UPPERCASED>` substitution values for a `StepPane`
/// preview: manifest defaults, overlaid with the last run's non-CLI recorded
/// values (or any last-run value when the manifest declares no default), and
/// finally overlaid with the values typed in the Inspector's Run parameters
/// section ([`crate::run_params::given`]). Keys are uppercased to match how
/// `arc` injects `ARC_PARAM_*` environment variables.
fn load_step_preview_params(
    dir: &Path,
    last_run_params: &[(String, String)],
    last_run_param_sources: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let mut raw = BTreeMap::new();
    if let Ok(manifest) = crate::unknown_operator::load_manifest(dir) {
        for (key, param) in manifest.params {
            if let Some(default) = param.default {
                raw.insert(key, default);
            }
        }
    }
    for (key, raw_json) in last_run_params {
        // Not a value: what the record holds in place of one it leaves out.
        if brightfield_protocol::checks::is_redacted(raw_json) {
            continue;
        }
        // A value from a past run's `--param` (`cli`) must not shadow a
        // manifest default once the Run parameters field is cleared; the next
        // Run will use the default (or a newly typed value overlaid below).
        let from_cli = last_run_param_sources
            .and_then(|sources| sources.get(key))
            .is_some_and(|source| source == "cli");
        if from_cli && raw.contains_key(key) {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(raw_json) {
            Ok(serde_json::Value::String(s)) => {
                raw.insert(key.clone(), s);
            }
            Ok(serde_json::Value::Null) => {}
            Ok(other) => {
                raw.insert(key.clone(), other.to_string());
            }
            Err(_) => {
                raw.insert(key.clone(), raw_json.clone());
            }
        }
    }
    for (key, value) in crate::run_params::given(dir) {
        raw.insert(key, value);
    }
    raw.into_iter()
        .map(|(key, value)| (key.to_uppercase(), value))
        .collect()
}

/// Key deciding whether a live `WarmPreview` connection can be reused.
#[derive(Clone, Debug, PartialEq, Eq)]
struct WarmConnectionKey {
    db_path: Option<PathBuf>,
    db_stamp: Option<FileStamp>,
    wal_stamp: Option<FileStamp>,
    snapshot_revision: u64,
    required_tables: Vec<String>,
    later_in_place_tables: BTreeSet<String>,
    granted_paths: Vec<PathBuf>,
    params: BTreeMap<String, String>,
    local_file_signature: String,
    local_file_stamps: Vec<(PathBuf, Option<u128>, u64)>,
}

/// One request handed to the background `WarmPreview` worker thread.
struct WorkerRequest {
    seq: u64,
    step: StepId,
    sql: String,
    cursor_byte: usize,
    db_path: Option<PathBuf>,
    protocol_dir: PathBuf,
    /// `(table_label, producer_step)` pairs required from the Protocol DB.
    upstream_tables: Vec<(String, String)>,
    later_in_place_tables: BTreeSet<String>,
    granted_paths: Vec<PathBuf>,
    params: BTreeMap<String, String>,
    snapshot_revision: u64,
    can_execute: bool,
    stop: PreviewStop,
}

/// Control slot shared between UI thread and background preview worker.
enum WorkerCommand {
    Run(Box<WorkerRequest>),
    Reset,
    Shutdown,
}

/// Result produced by the background preview worker for one sequence number.
struct WorkerReply {
    seq: u64,
    step: StepId,
    sql: String,
    cursor_byte: usize,
    analysis: CursorAnalysis,
    schema: Option<WarmSchema>,
    outcome: WorkerOutcome,
}

enum WorkerOutcome {
    Ready {
        columns: Vec<GridColumn>,
        rows: Vec<Vec<CellText>>,
        total_rows: u64,
        band_facts: Option<ColumnBandFacts>,
        measure_value: Option<f64>,
    },
    Error(String),
    MissingUpstream(Vec<String>),
    RunInProgress,
    InPlaceMutation(String),
    NeedsTrust,
    Superseded,
}

/// Shared latest-wins slot for the preview worker thread.
struct WorkerSlot {
    command: Mutex<Option<WorkerCommand>>,
    cv: Condvar,
}

/// Single background thread owning `Option<WarmPreview>` and a lightweight
/// DuckDB parser connection for `analyse_cursor`.
struct StepPreviewWorker {
    slot: Arc<WorkerSlot>,
    replies: Receiver<WorkerReply>,
    active_stop: Option<PreviewStop>,
    next_seq: u64,
    latest_sent_seq: u64,
    wake: Option<egui::Context>,
    has_warm: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Default for StepPreviewWorker {
    fn default() -> Self {
        let slot = Arc::new(WorkerSlot {
            command: Mutex::new(None),
            cv: Condvar::new(),
        });
        let (_tx, rx) = mpsc::channel();
        Self {
            slot,
            replies: rx,
            active_stop: None,
            next_seq: 1,
            latest_sent_seq: 0,
            wake: None,
            has_warm: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            thread: None,
        }
    }
}

impl StepPreviewWorker {
    fn ensure_started(&mut self, ctx: &egui::Context) {
        self.wake = Some(ctx.clone());
        if self.thread.is_some() {
            return;
        }
        let slot = Arc::clone(&self.slot);
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let has_warm = Arc::clone(&self.has_warm);
        self.replies = rx;
        let handle = std::thread::Builder::new()
            .name("step-pane-preview".to_owned())
            .stack_size(super::WORKER_STACK_BYTES)
            .spawn(move || preview_worker_loop(slot, tx, wake, has_warm))
            .ok();
        self.thread = handle;
    }

    fn send(&mut self, ctx: &egui::Context, mut req: WorkerRequest) -> u64 {
        self.ensure_started(ctx);
        if let Some(old) = self.active_stop.replace(req.stop.clone()) {
            old.stop();
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        req.seq = seq;
        self.latest_sent_seq = seq;
        let mut guard = self
            .slot
            .command
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = Some(WorkerCommand::Run(Box::new(req)));
        self.slot.cv.notify_one();
        seq
    }

    fn reset(&mut self) {
        if let Some(old) = self.active_stop.take() {
            old.stop();
        }
        let mut guard = self
            .slot
            .command
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = Some(WorkerCommand::Reset);
        self.slot.cv.notify_one();
        self.latest_sent_seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
    }

    fn poll(&self) -> Vec<WorkerReply> {
        let mut out = Vec::new();
        while let Ok(reply) = self.replies.try_recv() {
            out.push(reply);
        }
        out
    }

    fn has_warm_preview(&self) -> bool {
        self.has_warm.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn stop(&mut self) {
        if let Some(old) = self.active_stop.take() {
            old.stop();
        }
        let mut guard = self
            .slot
            .command
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = Some(WorkerCommand::Shutdown);
        self.slot.cv.notify_one();
    }
}

impl Drop for StepPreviewWorker {
    fn drop(&mut self) {
        self.stop();
        crate::data_grid::join_preview_workers(self.thread.take());
    }
}

fn preview_worker_loop(
    slot: Arc<WorkerSlot>,
    tx: Sender<WorkerReply>,
    wake: egui::Context,
    has_warm: Arc<std::sync::atomic::AtomicBool>,
) {
    let parse_conn = duckdb::Connection::open_in_memory().ok();
    let mut warm: Option<WarmPreview> = None;
    let mut warm_key: Option<WarmConnectionKey> = None;
    let mut last_schema: Option<WarmSchema> = None;

    loop {
        let cmd = {
            let mut guard = slot.command.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(next) = guard.take() {
                    break next;
                }
                guard = slot.cv.wait(guard).unwrap_or_else(PoisonError::into_inner);
            }
        };

        match cmd {
            WorkerCommand::Shutdown => {
                drop(warm);
                has_warm.store(false, std::sync::atomic::Ordering::Relaxed);
                break;
            }
            WorkerCommand::Reset => {
                warm = None;
                warm_key = None;
                last_schema = None;
                has_warm.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            WorkerCommand::Run(req) => loop {
                let reply = handle_worker_request(
                    &req,
                    parse_conn.as_ref(),
                    &mut warm,
                    &mut warm_key,
                    &mut last_schema,
                    &has_warm,
                );
                let busy = matches!(reply.outcome, WorkerOutcome::RunInProgress);
                let interrupted = WorkerReply {
                    seq: reply.seq,
                    step: reply.step.clone(),
                    sql: reply.sql.clone(),
                    cursor_byte: reply.cursor_byte,
                    analysis: reply.analysis.clone(),
                    schema: None,
                    outcome: WorkerOutcome::Superseded,
                };
                let _ = tx.send(reply);
                wake.request_repaint();
                let Some(db) = req.db_path.as_deref().filter(|_| busy) else {
                    break;
                };
                if !database_frees(db, &req.stop) {
                    // The window drops this for a preview it has replaced, and
                    // asks again for one a write stopped.
                    let _ = tx.send(interrupted);
                    wake.request_repaint();
                    break;
                }
            },
        }
    }
}

/// Wait for the database at `db` to be free of a run, another write and the
/// window's other readers, and say whether that came before `stop` was
/// signalled (`a_preview_waits_for_another_reader_and_for_a_run`). A run is
/// waited out because a rename, or dropping a table left out of a model, holds
/// the run's gate too and asks for no preview when it ends
/// (`a_preview_refused_by_a_write_that_is_no_run_comes_once_the_write_ends`
/// in `tests/step_pane.rs`).
fn database_frees(db: &Path, stop: &PreviewStop) -> bool {
    let gate = ProtocolDbGate::for_db(db);
    while !stop.is_stopped() {
        if gate.is_run_active() {
            // A run can take minutes, so it is looked at less often.
            std::thread::sleep(Duration::from_millis(50));
        } else if crate::own_files::try_database_lock(db).is_some() {
            return true;
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    false
}

fn handle_worker_request(
    req: &WorkerRequest,
    parse_conn: Option<&duckdb::Connection>,
    warm: &mut Option<WarmPreview>,
    warm_key: &mut Option<WarmConnectionKey>,
    last_schema: &mut Option<WarmSchema>,
    has_warm: &Arc<std::sync::atomic::AtomicBool>,
) -> WorkerReply {
    let analysis = match parse_conn {
        Some(conn) => analyse_cursor(conn, &req.sql, req.cursor_byte),
        None => {
            return WorkerReply {
                seq: req.seq,
                step: req.step.clone(),
                sql: req.sql.clone(),
                cursor_byte: req.cursor_byte,
                analysis: empty_analysis(&req.sql),
                schema: last_schema.clone(),
                outcome: WorkerOutcome::Error("Could not initialise SQL parser".to_owned()),
            };
        }
    };

    if !req.can_execute {
        return WorkerReply {
            seq: req.seq,
            step: req.step.clone(),
            sql: req.sql.clone(),
            cursor_byte: req.cursor_byte,
            analysis,
            schema: last_schema.clone(),
            outcome: WorkerOutcome::NeedsTrust,
        };
    }

    let required_tables = unique_upstream_tables(&req.upstream_tables);
    let db_path = req.db_path.as_ref();
    if !required_tables.is_empty() && db_path.is_none_or(|p| !p.exists()) {
        return WorkerReply {
            seq: req.seq,
            step: req.step.clone(),
            sql: req.sql.clone(),
            cursor_byte: req.cursor_byte,
            analysis,
            schema: last_schema.clone(),
            outcome: WorkerOutcome::MissingUpstream(unique_upstream_producers(
                &req.upstream_tables,
            )),
        };
    }

    let local_sig = extract_local_file_signature(&req.sql);
    let local_file_stamps = brightfield_engine::local_reader_file_stamps(
        parse_conn,
        &req.sql,
        Some(&req.protocol_dir),
        &req.granted_paths,
    );
    let desired_key = WarmConnectionKey {
        db_path: db_path.cloned(),
        db_stamp: db_path.map(PathBuf::as_path).and_then(file_stamp),
        wal_stamp: db_path
            .map(PathBuf::as_path)
            .map(wal_path_for)
            .and_then(|p| file_stamp(&p)),
        snapshot_revision: req.snapshot_revision,
        required_tables: required_tables.clone(),
        later_in_place_tables: req.later_in_place_tables.clone(),
        granted_paths: req.granted_paths.clone(),
        params: req.params.clone(),
        local_file_signature: local_sig,
        local_file_stamps,
    };

    let warm_covers = warm
        .as_ref()
        .is_some_and(|w| warm_covers_reads(&analysis, w.loaded_tables(), w.unpreviewable_views()));

    let can_reuse = warm.is_some() && warm_key.as_ref() == Some(&desired_key) && warm_covers;

    if can_reuse {
        if let Some(existing) = warm.as_ref() {
            if let Some(msg) = unpreviewable_view_error(
                &req.upstream_tables,
                &analysis,
                existing.unpreviewable_views(),
            ) {
                return WorkerReply {
                    seq: req.seq,
                    step: req.step.clone(),
                    sql: req.sql.clone(),
                    cursor_byte: req.cursor_byte,
                    analysis,
                    schema: last_schema.clone(),
                    outcome: WorkerOutcome::Error(msg),
                };
            }
            let missing =
                missing_upstream_producers(&req.upstream_tables, existing.loaded_tables());
            if !missing.is_empty() {
                return WorkerReply {
                    seq: req.seq,
                    step: req.step.clone(),
                    sql: req.sql.clone(),
                    cursor_byte: req.cursor_byte,
                    analysis,
                    schema: last_schema.clone(),
                    outcome: WorkerOutcome::MissingUpstream(missing),
                };
            }
        }
    }

    if !can_reuse {
        let db_gate = match db_path {
            Some(path) => ProtocolDbGate::for_db(path),
            None => Arc::new(ProtocolDbGate::new()),
        };
        let _db_guard = if let Some(path) = db_path {
            // Non-blocking lock discipline: never wait on `protocol_database_lock`
            // while a run holds it; report `RunInProgress` immediately instead
            // (`run_auto_saves_dirty_sql_or_aborts_on_refusal_and_hands_off_db_lock`
            // in `tests/step_pane.rs`).
            if db_gate.is_run_active() {
                return WorkerReply {
                    seq: req.seq,
                    step: req.step.clone(),
                    sql: req.sql.clone(),
                    cursor_byte: req.cursor_byte,
                    analysis,
                    schema: last_schema.clone(),
                    outcome: WorkerOutcome::RunInProgress,
                };
            }
            let Some(guard) = crate::own_files::try_database_lock(path) else {
                return WorkerReply {
                    seq: req.seq,
                    step: req.step.clone(),
                    sql: req.sql.clone(),
                    cursor_byte: req.cursor_byte,
                    analysis,
                    schema: last_schema.clone(),
                    outcome: WorkerOutcome::RunInProgress,
                };
            };
            Some(guard)
        } else {
            None
        };

        let mut needed: Vec<String> = required_tables.clone();
        for read in script_db_reads(&analysis) {
            if !needed.iter().any(|n| n.eq_ignore_ascii_case(&read)) {
                needed.push(read);
            }
        }

        let open_res = WarmPreview::open_from_protocol_db(ProtocolPreviewOpen {
            db_path: db_path.map(PathBuf::as_path),
            tables: &needed,
            later_in_place_tables: &req.later_in_place_tables,
            protocol_dir: Some(&req.protocol_dir),
            granted_paths: &req.granted_paths,
            params: &req.params,
            step_sql: &req.sql,
            upstream: &[],
            file_limit: PREVIEW_FILE_LIMIT,
            stop: &req.stop,
            extensions: brightfield_engine::PreviewExtensions::none(),
            db_gate: &db_gate,
            snapshot_revision: req.snapshot_revision,
        });
        drop(_db_guard);

        match open_res {
            Ok(opened) => {
                if let Some(msg) = unpreviewable_view_error(
                    &req.upstream_tables,
                    &analysis,
                    opened.unpreviewable_views(),
                ) {
                    *last_schema = Some(opened.introspect_schema());
                    *warm = Some(opened);
                    *warm_key = Some(desired_key);
                    has_warm.store(true, std::sync::atomic::Ordering::Relaxed);
                    return WorkerReply {
                        seq: req.seq,
                        step: req.step.clone(),
                        sql: req.sql.clone(),
                        cursor_byte: req.cursor_byte,
                        analysis,
                        schema: last_schema.clone(),
                        outcome: WorkerOutcome::Error(msg),
                    };
                }
                let missing =
                    missing_upstream_producers(&req.upstream_tables, opened.loaded_tables());
                if !missing.is_empty() {
                    return WorkerReply {
                        seq: req.seq,
                        step: req.step.clone(),
                        sql: req.sql.clone(),
                        cursor_byte: req.cursor_byte,
                        analysis,
                        schema: last_schema.clone(),
                        outcome: WorkerOutcome::MissingUpstream(missing),
                    };
                }
                *last_schema = Some(opened.introspect_schema());
                *warm = Some(opened);
                *warm_key = Some(desired_key);
                has_warm.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            Err(PreviewRefusal::RunInProgress) => {
                return WorkerReply {
                    seq: req.seq,
                    step: req.step.clone(),
                    sql: req.sql.clone(),
                    cursor_byte: req.cursor_byte,
                    analysis,
                    schema: last_schema.clone(),
                    outcome: WorkerOutcome::RunInProgress,
                };
            }
            Err(PreviewRefusal::Superseded) => {
                return WorkerReply {
                    seq: req.seq,
                    step: req.step.clone(),
                    sql: req.sql.clone(),
                    cursor_byte: req.cursor_byte,
                    analysis,
                    schema: last_schema.clone(),
                    outcome: WorkerOutcome::Superseded,
                };
            }
            Err(PreviewRefusal::InPlaceMutation { table }) => {
                return WorkerReply {
                    seq: req.seq,
                    step: req.step.clone(),
                    sql: req.sql.clone(),
                    cursor_byte: req.cursor_byte,
                    analysis,
                    schema: last_schema.clone(),
                    outcome: WorkerOutcome::InPlaceMutation(table),
                };
            }
            Err(err) => {
                return WorkerReply {
                    seq: req.seq,
                    step: req.step.clone(),
                    sql: req.sql.clone(),
                    cursor_byte: req.cursor_byte,
                    analysis,
                    schema: last_schema.clone(),
                    outcome: WorkerOutcome::Error(preview_refusal_message(&err)),
                };
            }
        }
    }

    let Some(preview) = warm.as_mut() else {
        return WorkerReply {
            seq: req.seq,
            step: req.step.clone(),
            sql: req.sql.clone(),
            cursor_byte: req.cursor_byte,
            analysis,
            schema: last_schema.clone(),
            outcome: WorkerOutcome::Error("Warm preview unavailable".to_owned()),
        };
    };

    let run_res = preview.preview_step_script(
        &analysis.prefix_statements,
        &analysis.preview_sql,
        &analysis.query_read_tables,
        &analysis.script_in_place_tables,
        PREVIEW_ROW_LIMIT,
        &req.stop,
    );
    *last_schema = Some(preview.introspect_schema());

    let outcome = match run_res {
        Ok(res) => convert_preview_result(&res),
        Err(PreviewRefusal::Superseded) => WorkerOutcome::Superseded,
        Err(PreviewRefusal::RunInProgress) => WorkerOutcome::RunInProgress,
        Err(PreviewRefusal::InPlaceMutation { table }) => WorkerOutcome::InPlaceMutation(table),
        Err(err) => WorkerOutcome::Error(preview_refusal_message(&err)),
    };

    WorkerReply {
        seq: req.seq,
        step: req.step.clone(),
        sql: req.sql.clone(),
        cursor_byte: req.cursor_byte,
        analysis,
        schema: last_schema.clone(),
        outcome,
    }
}

fn script_db_reads(analysis: &CursorAnalysis) -> Vec<String> {
    let mut prefix_created: BTreeSet<String> = BTreeSet::new();
    let mut reads = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for stmt in &analysis.prefix_statements {
        for read in &stmt.read_tables {
            let lower = read.to_lowercase();
            if !prefix_created.contains(&lower) && seen.insert(lower) {
                reads.push(read.clone());
            }
        }
        if let Some(target) = &stmt.target_table {
            prefix_created.insert(target.to_lowercase());
        }
    }
    let cte_names: BTreeSet<String> = analysis
        .ctes
        .iter()
        .map(|c| c.name.to_lowercase())
        .collect();
    for read in &analysis.query_read_tables {
        let lower = read.to_lowercase();
        if !cte_names.contains(&lower) && !prefix_created.contains(&lower) && seen.insert(lower) {
            reads.push(read.clone());
        }
    }
    reads
}

fn unpreviewable_view_error(
    upstream_tables: &[(String, String)],
    analysis: &CursorAnalysis,
    unpreviewable: &BTreeSet<String>,
) -> Option<String> {
    if unpreviewable.is_empty() {
        return None;
    }
    for (tbl, _) in upstream_tables {
        if unpreviewable.contains(&tbl.to_lowercase()) {
            return Some(format!("Reads view {tbl}; live preview is not available"));
        }
    }
    for tbl in script_db_reads(analysis) {
        if unpreviewable.contains(&tbl.to_lowercase()) {
            return Some(format!("Reads view {tbl}; live preview is not available"));
        }
    }
    None
}

fn warm_covers_reads(
    analysis: &CursorAnalysis,
    loaded: &BTreeSet<String>,
    unpreviewable: &BTreeSet<String>,
) -> bool {
    script_db_reads(analysis).iter().all(|t| {
        let lower = t.to_lowercase();
        loaded.contains(&lower) || unpreviewable.contains(&lower)
    })
}

fn convert_preview_result(res: &StepPreviewResult) -> WorkerOutcome {
    let empty_hidden = BTreeSet::new();
    let empty_shown = BTreeMap::new();
    let (columns, rows) = data_grid::tabulate(&res.page.batches, &empty_hidden, &empty_shown);
    let coord_pair = crate::dashboard::coordinate_pair(&res.profiles);
    let facts: Vec<_> = res
        .profiles
        .iter()
        .enumerate()
        .map(|(idx, profile)| {
            let mut f = facts_of_column(profile);
            if coord_pair.is_some_and(|(lon, lat, _)| lon == idx || lat == idx) {
                f.coordinate = true;
            }
            f
        })
        .collect();
    let band_facts = (!facts.is_empty()).then(|| ColumnBandFacts::new(&facts));
    let measure_value = (res.total_rows == 1)
        .then(|| {
            rows.first()
                .and_then(|r| r.first())
                .and_then(|c| c.text.replace(',', "").parse::<f64>().ok())
        })
        .flatten();
    WorkerOutcome::Ready {
        columns,
        rows,
        total_rows: res.total_rows,
        band_facts,
        measure_value,
    }
}

/// Build the [`crate::column_mark::ColumnMarkIndex`] for the step SQL editor:
/// retains per-table marks from `schema` (`ws.tables`) so qualified references
/// (`a.id` vs `b.id`) and scoped completions resolve per table, overlays
/// preview output columns (`preview_facts`, keeping cast/computed storage
/// types), and enriches columns with FineType labels and coordinate-pair
/// metadata from `doc_facts` when the table originates from `doc_table` (or
/// when neither schema nor preview has landed yet).
fn step_editor_column_marks(
    schema: Option<&WarmSchema>,
    preview_facts: Option<&ColumnBandFacts>,
    doc_facts: &ColumnBandFacts,
    doc_table: Option<&str>,
) -> crate::column_mark::ColumnMarkIndex {
    let mut index = crate::column_mark::ColumnMarkIndex::new();
    let mut unqualified: BTreeMap<String, Option<crate::column_mark::ColumnMark>> = BTreeMap::new();
    let mut schema_contains_doc_table = false;

    if let Some(ws) = schema {
        for (table_name, cols) in &ws.tables {
            let is_doc_table = doc_table.is_some_and(|dt| table_name.eq_ignore_ascii_case(dt));
            if is_doc_table {
                schema_contains_doc_table = true;
            }
            for (name, ty) in cols {
                let mut mark = crate::column_mark::ColumnMark::from_storage(name, ty);
                if is_doc_table {
                    if let Some(fact) = doc_facts.get(name) {
                        let doc_storage_kind =
                            crate::column_mark::kind_for_storage(Some(&fact.storage));
                        if doc_storage_kind == mark.kind {
                            mark = crate::column_mark::ColumnMark::from_facts_bare(fact);
                        }
                    }
                }
                index.insert_for_table(table_name, mark.clone());
                let key = name.to_ascii_lowercase();
                match unqualified.get(&key) {
                    None => {
                        unqualified.insert(key, Some(mark));
                    }
                    Some(Some(prev))
                        if prev.kind == mark.kind && prev.glyph.name() == mark.glyph.name() => {}
                    Some(_) => {
                        unqualified.insert(key, None);
                    }
                }
            }
        }
    }
    for mark in unqualified.values().flatten() {
        index.insert(mark.clone());
    }

    if let Some(facts) = preview_facts {
        let enrich_preview = schema_contains_doc_table
            || (schema.is_none_or(|ws| ws.tables.is_empty()) && doc_table.is_some());
        for fact in facts.columns() {
            let key = fact.column.to_ascii_lowercase();
            // Do not overwrite an ambiguous multi-table column name with a
            // single unqualified entry; qualified references resolve per table.
            if matches!(unqualified.get(&key), Some(None)) {
                continue;
            }
            let preview_storage_kind = crate::column_mark::kind_for_storage(Some(&fact.storage));
            let mark = if enrich_preview {
                doc_facts
                    .get(&fact.column)
                    .filter(|doc_fact| {
                        crate::column_mark::kind_for_storage(Some(&doc_fact.storage))
                            == preview_storage_kind
                    })
                    .map_or_else(
                        || crate::column_mark::ColumnMark::from_facts_bare(fact),
                        crate::column_mark::ColumnMark::from_facts_bare,
                    )
            } else {
                crate::column_mark::ColumnMark::from_facts_bare(fact)
            };
            index.insert(mark);
        }
    }

    if index.is_empty() {
        for fact in doc_facts.columns() {
            let mark = crate::column_mark::ColumnMark::from_facts_bare(fact);
            if let Some(table) = doc_table {
                index.insert_for_table(table, mark.clone());
            }
            index.insert(mark);
        }
    }
    index
}

fn preview_refusal_message(err: &PreviewRefusal) -> String {
    match err {
        PreviewRefusal::Engine(msg) => msg.clone(),
        PreviewRefusal::TookTooLong { .. } => "Preview timed out".to_owned(),
        PreviewRefusal::TooLarge { .. } => "Preview exceeded size limit".to_owned(),
        PreviewRefusal::RunInProgress => "Run in progress".to_owned(),
        PreviewRefusal::InPlaceMutation { table } => {
            format!("In-place mutation on {table} cannot be previewed before Run")
        }
        PreviewRefusal::Superseded => "Superseded".to_owned(),
        PreviewRefusal::ExtensionsMissing(names) => {
            format!("Missing DuckDB extensions: {}", names.join(", "))
        }
        PreviewRefusal::ExtensionRefused(reason) => {
            format!("Could not load a DuckDB extension: {reason}")
        }
    }
}

fn floor_char_boundary(s: &str, byte: usize) -> usize {
    let mut idx = byte.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn unique_upstream_tables(pairs: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (tbl, _) in pairs {
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(tbl))
        {
            out.push(tbl.clone());
        }
    }
    out
}

fn unique_upstream_producers(pairs: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (_, producer) in pairs {
        if !out.contains(producer) {
            out.push(producer.clone());
        }
    }
    out
}

fn missing_upstream_producers(
    upstream_tables: &[(String, String)],
    loaded_tables: &BTreeSet<String>,
) -> Vec<String> {
    let mut missing = Vec::new();
    for (tbl, producer) in upstream_tables {
        if !loaded_tables.contains(&tbl.to_lowercase()) && !missing.contains(producer) {
            missing.push(producer.clone());
        }
    }
    missing
}

fn find_statement_cursor_for_output(sql: &str, target_label: &str) -> Option<usize> {
    let needle = target_label.to_ascii_lowercase();
    for range in brightfield_engine::split_statements(sql) {
        let stmt = &sql[range.clone()];
        let tokens = lex_sql(stmt);
        for (i, tok) in tokens.iter().enumerate() {
            let word = &stmt[tok.span.clone()];
            if word.eq_ignore_ascii_case("table") || word.eq_ignore_ascii_case("view") {
                if let Some(name_tok) = tokens.get(i + 1).filter(|t| {
                    matches!(
                        t.kind,
                        brightfield_engine::SqlTokenKind::Identifier
                            | brightfield_engine::SqlTokenKind::QuotedIdentifier
                    )
                }) {
                    let raw = stmt[name_tok.span.clone()].trim_matches('"');
                    if raw.to_ascii_lowercase() == needle {
                        return Some(range.start + name_tok.span.start);
                    }
                }
            }
        }
    }
    None
}

/// What a step's preview may read outside its Protocol folder `dir`: the folders
/// access is allowed to, and the data files the Protocol was made from, which
/// its load steps read where they are. Each of those is allowed as that one
/// file, never the folder it is in. The worker reads nothing for a Protocol that
/// is not trusted, whatever its record of sources names.
fn paths_a_preview_may_read(dir: &Path) -> Vec<PathBuf> {
    let mut paths = crate::grants::store().folders();
    // A record may name a file from the Protocol's folder.
    let sources = crate::own_files::source_files(dir).unwrap_or_default();
    paths.extend(sources.iter().map(|file| dir.join(file)));
    paths
}

fn extract_local_file_signature(sql: &str) -> String {
    let lower = sql.to_ascii_lowercase();
    let mut parts = Vec::new();
    for needle in ["read_csv", "read_parquet", "read_json_auto", "read_xlsx"] {
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(needle) {
            let start = floor_char_boundary(sql, from + rel);
            let fallback = floor_char_boundary(sql, start.saturating_add(120));
            let end = lower[start..]
                .find(')')
                .map_or(fallback, |o| floor_char_boundary(sql, start + o + 1));
            let end = end.max(start);
            parts.push(sql[start..end].to_owned());
            from = if end > start {
                end
            } else {
                floor_char_boundary(sql, start.saturating_add(1).max(start))
                    .max(start + sql[start..].chars().next().map_or(0, char::len_utf8))
            };
            if from >= lower.len() {
                break;
            }
        }
    }
    parts.join("|")
}

fn empty_analysis(sql: &str) -> CursorAnalysis {
    CursorAnalysis {
        active_statement_index: 0,
        prefix_statements: Vec::new(),
        active_select_span: None,
        active_expr_span: None,
        active_cte: None,
        ctes: Vec::new(),
        preview_sql: sql.to_owned(),
        target_table: None,
        query_read_tables: BTreeSet::new(),
        script_in_place_tables: BTreeSet::new(),
        completion_scope: brightfield_engine::CompletionScope::Expression {
            tables_in_scope: Vec::new(),
            ctes_in_scope: Vec::new(),
        },
        prefix_span: 0..0,
        aliases: BTreeMap::new(),
    }
}

/// Quiet background worker asking arc's library what valid statements are read as.
#[derive(Default)]
struct RecogniseWorker {
    tx: Option<Sender<(StepId, String)>>,
    rx: Option<Receiver<(StepId, String, Option<String>)>>,
    last_sent: Option<(StepId, String)>,
}

impl RecogniseWorker {
    fn ask(&mut self, ctx: &egui::Context, step: &str, sql: &str) {
        let trimmed = sql.trim();
        if trimmed.is_empty()
            || self
                .last_sent
                .as_ref()
                .is_some_and(|(s, prev)| s == step && prev == trimmed)
        {
            return;
        }
        if self.tx.is_none() {
            let (req_tx, req_rx) = mpsc::channel::<(StepId, String)>();
            let (res_tx, res_rx) = mpsc::channel::<(StepId, String, Option<String>)>();
            let wake = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("step-sql-recognise".to_owned())
                .stack_size(super::WORKER_STACK_BYTES)
                .spawn(move || {
                    while let Ok((step_id, stmt)) = req_rx.recv() {
                        let badge = match crate::operation::recognise(&stmt) {
                            Ok(crate::operation::Recognised::FilterRows { .. }) => {
                                Some("Recognised: filter-rows".to_owned())
                            }
                            _ => None,
                        };
                        let _ = res_tx.send((step_id, stmt, badge));
                        wake.request_repaint();
                    }
                });
            self.tx = Some(req_tx);
            self.rx = Some(res_rx);
        }
        self.last_sent = Some((step.to_owned(), trimmed.to_owned()));
        if let Some(tx) = &self.tx {
            let _ = tx.send((step.to_owned(), trimmed.to_owned()));
        }
    }

    fn poll(&mut self) -> Option<(StepId, String, Option<String>)> {
        let rx = self.rx.as_ref()?;
        let mut latest = None;
        while let Ok(item) = rx.try_recv() {
            latest = Some(item);
        }
        latest
    }

    fn clear(&mut self) {
        self.last_sent = None;
    }
}

/// Persistent window state for `StepPane`.
pub(super) struct StepPaneState {
    pub(super) buffers: BTreeMap<StepId, StepSqlBuffer>,
    /// Steps with unsaved SQL that the open document no longer lists and the manifest on disk has
    /// not ruled out ([`MeridianApp::reconcile_step_buffers_with_model`]).
    kept_unlisted: BTreeSet<StepId>,
    pub(super) last_protocol_dir: Option<PathBuf>,
    /// Where the split was dragged to, as a share of the pane. Until then the
    /// SQL takes the height of its own lines.
    pub(super) split_ratio: Option<f32>,
    /// The share the SQL took on the last frame.
    drawn_split: f32,
    pub(super) editor: BTreeMap<StepId, StepEditorState>,
    pub(super) pending_trust_restore: Option<(PathBuf, StepId)>,
    pub(super) last_analysis: Option<(StepId, String, usize, CursorAnalysis)>,
    pub(super) last_schema: Option<WarmSchema>,
    last_valid: Option<LastValidPreview>,
    pub(super) status: StepPreviewStatus,
    pub(super) status_step: Option<StepId>,
    pub(super) error_line: Option<String>,
    pub(super) conflict_notice: Option<(StepId, String)>,
    pub(super) save_error: Option<(StepId, String)>,
    /// Scoped recognition badge: `(step_id, preview_sql_trimmed, label)`.
    pub(super) recognised_badge: Option<(StepId, String, String)>,
    debounce: Option<PendingPreviewAsk>,
    worker: StepPreviewWorker,
    recognise_worker: RecogniseWorker,
    pub(super) snap_revision: u64,
    /// The condition of the saved filter the Step section describes.
    pub(super) condition: Option<super::filter_condition::ConditionRead>,
    /// By step, the last text of its condition that read as one.
    pub(super) edited_conditions: BTreeMap<String, String>,
    pub(super) drawn_cte_chips: Vec<(String, egui::Rect)>,
    pub(super) drawn_final_chip: Option<egui::Rect>,
    pub(super) drawn_output_tabs: Vec<(AssetId, egui::Rect)>,
    pub(super) drawn_reload_btn: Option<egui::Rect>,
    pub(super) last_step_drawn: Option<StepId>,
}

impl Default for StepPaneState {
    fn default() -> Self {
        Self {
            buffers: BTreeMap::new(),
            kept_unlisted: BTreeSet::new(),
            last_protocol_dir: None,
            split_ratio: None,
            drawn_split: DEFAULT_SPLIT_RATIO,
            editor: BTreeMap::new(),
            pending_trust_restore: None,
            last_analysis: None,
            last_schema: None,
            last_valid: None,
            status: StepPreviewStatus::Idle,
            status_step: None,
            error_line: None,
            conflict_notice: None,
            save_error: None,
            recognised_badge: None,
            debounce: None,
            worker: StepPreviewWorker::default(),
            recognise_worker: RecogniseWorker::default(),
            snap_revision: 1,
            condition: None,
            edited_conditions: BTreeMap::new(),
            drawn_cte_chips: Vec::new(),
            drawn_final_chip: None,
            drawn_output_tabs: Vec::new(),
            drawn_reload_btn: None,
            last_step_drawn: None,
        }
    }
}

impl StepPaneState {
    /// What is known of the columns of the rows last previewed for `step`.
    pub(super) fn previewed_facts(&self, step: &str) -> Option<&ColumnBandFacts> {
        self.last_valid
            .as_ref()
            .filter(|valid| valid.step == step)
            .and_then(|valid| valid.band_facts.as_ref())
    }

    /// The column facts of the rows last previewed for `step`, where its SQL
    /// kept every column the step reads.
    pub(super) fn kept_facts(&self, step: &str) -> Option<&ColumnBandFacts> {
        let keeps = self.last_valid.as_ref().is_some_and(|v| v.keeps_columns);
        self.previewed_facts(step).filter(|_| keeps)
    }

    /// Signal the background DuckDB preview worker to stop without waiting yet.
    pub(super) fn stop_preview_worker(&mut self) {
        self.worker.stop();
    }

    /// Drop the preview an edit asked for, and have the pane ask again when it
    /// is next drawn.
    pub(super) fn hold_preview_until_drawn(&mut self) {
        self.debounce = None;
        self.last_step_drawn = None;
    }

    pub(super) fn is_step_dirty(&self, step: &str) -> bool {
        self.buffers.get(step).is_some_and(|b| b.dirty)
    }
}

/// Step-kind flags passed to `MeridianApp::draw_step_bottom_pane`.
#[derive(Clone, Copy)]
struct BottomPaneKind {
    is_check: bool,
    is_measure: bool,
    is_command_or_opaque: bool,
}

/// Actions emitted by one frame of `StepPane` drawing.
#[derive(Clone, Debug, Default)]
pub(super) struct StepPaneAction {
    pub(super) run_requested: bool,
    pub(super) reload_step: Option<StepId>,
    pub(super) select_output: Option<(StepId, AssetId)>,
}

fn canonical_dir_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn resolve_manifest_step_sql_path(
    dir: &Path,
    step: &str,
) -> Option<(PathBuf, String, Option<String>)> {
    let manifest_text = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).ok()?;
    let manifest: arc::spec::Manifest = serde_yaml::from_str(&manifest_text).ok()?;
    let entry = manifest.leaves().into_iter().find(|s| s.name == step)?;
    let block = manifest.block_of(step).map(|b| b.name.clone());
    let rel = entry
        .sql
        .as_deref()
        .or(entry.check.as_deref())
        .or(entry.measure.as_deref())?;
    let abs = dir.join(rel);
    let text = std::fs::read_to_string(&abs).ok()?;
    Some((PathBuf::from(rel), text, block))
}

fn verified_step_file_in_dir(dir: &Path, rel_or_abs: &Path) -> Result<PathBuf, String> {
    let canon_dir = std::fs::canonicalize(dir)
        .map_err(|e| format!("could not resolve Protocol directory: {e}"))?;
    let candidate = if rel_or_abs.is_absolute() {
        rel_or_abs.to_path_buf()
    } else {
        dir.join(rel_or_abs)
    };
    let canon_file = std::fs::canonicalize(&candidate)
        .map_err(|e| format!("could not resolve step file {}: {e}", rel_or_abs.display()))?;
    if !canon_file.starts_with(&canon_dir) {
        return Err(format!(
            "refusing to write outside Protocol directory: {}",
            rel_or_abs.display()
        ));
    }
    Ok(canon_file)
}

impl MeridianApp {
    /// Directory of the open Protocol across source-backed, manifest-opened,
    /// own-files, and restricted Protocols.
    pub(super) fn step_protocol_dir(&self) -> Option<PathBuf> {
        self.open_protocol_dir()
            .or_else(|| self.protocol.doc.model.source().map(|s| s.dir.clone()))
            .or_else(|| self.protocol.doc.model.manifest_dir().map(PathBuf::from))
            .or_else(|| self.restricted.as_ref().map(|r| r.dir.clone()))
    }

    /// Whether step SQL buffers for the currently open Protocol may be edited and saved.
    pub(super) fn step_sql_writable(&self) -> bool {
        self.restricted.is_none()
            && self.held_untrusted().is_none()
            && (self.model.is_some() || self.editable_protocol_dir().is_some())
    }

    /// Whether the model writes `step`'s SQL: a silver or failed step of a Protocol of several
    /// files, which each run and each save of the model writes afresh, so an edit to it would not
    /// last. True of the pane's own Protocol and of the grid opened from it.
    fn model_writes_step(&self, step: &str) -> bool {
        self.over_a_model() && crate::own_files::is_model_step(step)
    }

    fn over_a_model(&self) -> bool {
        self.model.is_some()
            || self
                .protocol
                .doc
                .model
                .source()
                .is_some_and(|source| source.model_grid.is_some())
    }

    /// The enclosing block name when `step` sits inside a block in the open Protocol.
    ///
    /// Reads from the in-memory `ProtocolReading` whenever it lists `step` (including `None` for
    /// top-level steps), falling back to `arcform.yaml` when no reading is held yet.
    pub(super) fn step_enclosing_block(&self, step: &str) -> Option<String> {
        if let Some(reading) = self.protocol.doc.model.reading() {
            if let Some(found) = reading.steps.iter().find(|s| s.name == step) {
                return found.block.clone();
            }
        }
        let dir = self.step_protocol_dir()?;
        let text = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).ok()?;
        let manifest: arc::spec::Manifest = serde_yaml::from_str(&text).ok()?;
        manifest.block_of(step).map(|b| b.name.clone())
    }

    /// Why `step`'s SQL buffer cannot be edited here, or `None` when it may be
    /// edited and saved. Shared by [`Self::step_writable`], `StepPane`, and the
    /// Inspector's Condition field so a read-only step's condition is drawn as
    /// text with its reason rather than a live field
    /// (`a_model_named_filter_in_a_multi_file_protocol_is_text_while_an_ordinary_filter_stays_editable`
    /// and `a_filter_inside_a_block_is_text_with_its_reason` in
    /// `tests/filter_condition_edit.rs`).
    pub(super) fn step_sql_refusal(&self, step: &str) -> Option<String> {
        if !self.step_sql_writable() {
            return Some(self.edit_step_refusal().unwrap_or_else(|| {
                "This Protocol is open read-only, so its steps cannot be edited here.".to_string()
            }));
        }
        if self.model_writes_step(step) {
            return Some(MODEL_WRITES_THIS_STEP.to_string());
        }
        let buf = self.step_pane.buffers.get(step);
        let in_block = match buf {
            Some(buf) => buf.in_block.clone(),
            None => self.step_enclosing_block(step),
        };
        if let Some(block) = in_block {
            let file = buf
                .and_then(|buf| buf.path.as_ref())
                .map_or_else(|| "its SQL file".to_string(), |p| p.display().to_string());
            return Some(format!(
                "Read-only: {step} sits inside block {block}. Edit {file} directly."
            ));
        }
        None
    }

    /// Whether `step`'s SQL may be edited and saved here.
    pub(super) fn step_writable(&self, step: &str) -> bool {
        self.step_sql_refusal(step).is_none()
    }

    /// Run `swap`, which replaces the window's document with one of the same Protocol by way of
    /// an empty one, and keep the steps' unsaved SQL across it: between the two the window holds
    /// no Protocol, which would drop it. A preview under way is stopped, and the next step drawn
    /// asks for its own.
    pub(super) fn keeping_step_sql<T>(&mut self, swap: impl FnOnce(&mut Self) -> T) -> T {
        let mut held = std::mem::take(&mut self.step_pane);
        held.worker.reset();
        held.debounce = None;
        held.last_step_drawn = None;
        let out = swap(self);
        self.step_pane = held;
        out
    }

    /// Put `step` on the canvas to answer for its unsaved SQL, over the model pane when the
    /// window holds one.
    fn show_step_to_settle(&mut self, ctx: &egui::Context, step: &str) {
        if self.model.is_some() {
            self.open_model_step(ctx, step);
            return;
        }
        self.canvas_holds = CanvasHolds::Step {
            step: step.to_owned(),
        };
        self.protocol.doc.model.select_step(step.to_owned());
    }

    fn step_exists_in_protocol_or_typed(&self, step: &str) -> bool {
        self.protocol.doc.model.knows_step(step)
            || self.step_pane.kept_unlisted.contains(step)
            || self.charts.doc.typed_steps().iter().any(|t| t.name == step)
            // The pane's own list answers while the pane is shown. Behind the grid, the grid's
            // document lists the steps, and a run or a save reads that again first.
            || self
                .model
                .as_ref()
                .is_some_and(|m| m.shown() && m.knows_step(step))
    }

    /// Whether the manifest on disk rules `step` out: it parses and does not list it. One that is
    /// missing or does not parse, as while another program writes it, rules nothing out.
    fn manifest_rules_out(&self, step: &str) -> bool {
        let Some(dir) = self.step_protocol_dir() else {
            return true;
        };
        arc::spec::Manifest::load(&dir)
            .is_ok_and(|m| m.in_run_order().into_iter().all(|s| s.name != step))
    }

    /// Drop buffers and side-state for steps absent from both the Protocol
    /// manifest and pending `TypedStep` list. Dirty manifest-backed drafts push
    /// a warning toast; dropped pending `TypedStep` drafts clear quietly.
    ///
    /// Unsaved SQL is kept until the manifest on disk rules its step out
    /// ([`Self::manifest_rules_out`]). Until then the step counts as one the Protocol has, so the
    /// unsaved marks and the close question still speak for it.
    pub(super) fn reconcile_step_buffers_with_model(&mut self) {
        self.step_pane.kept_unlisted.clear();
        let mut removed: Vec<(String, bool, bool)> = self
            .step_pane
            .buffers
            .iter()
            .filter(|(step, _)| !self.step_exists_in_protocol_or_typed(step))
            .map(|(step, buf)| (step.clone(), buf.dirty, buf.path.is_some()))
            .collect();
        removed.retain(|(step, dirty, had_path)| {
            let kept = *dirty && *had_path && !self.manifest_rules_out(step);
            if kept {
                self.step_pane.kept_unlisted.insert(step.clone());
            }
            !kept
        });
        for (step, dirty, had_path) in removed {
            self.step_pane.buffers.remove(&step);
            self.step_pane.editor.remove(&step);
            self.step_pane.conflict_notice.take_if(|(s, _)| s == &step);
            self.step_pane.save_error.take_if(|(s, _)| s == &step);
            self.step_pane
                .recognised_badge
                .take_if(|(s, _, _)| s == &step);
            if self
                .step_pane
                .last_valid
                .as_ref()
                .is_some_and(|v| v.step == step)
            {
                self.step_pane.last_valid = None;
            }
            if dirty && had_path {
                self.toasts.push(Toast::new(
                    Severity::Warning,
                    format!(
                        "{step} was removed from the Protocol; its unsaved SQL draft was dropped."
                    ),
                ));
            }
        }
        let stale_editors: Vec<String> = self
            .step_pane
            .editor
            .keys()
            .filter(|step| !self.step_exists_in_protocol_or_typed(step))
            .cloned()
            .collect();
        for step in stale_editors {
            self.step_pane.editor.remove(&step);
        }
        if let Some((step, _)) = &self.step_pane.conflict_notice {
            if !self.step_exists_in_protocol_or_typed(step) {
                self.step_pane.conflict_notice = None;
            }
        }
        if let Some((step, _)) = &self.step_pane.save_error {
            if !self.step_exists_in_protocol_or_typed(step) {
                self.step_pane.save_error = None;
            }
        }
        if let Some((step, _, _)) = &self.step_pane.recognised_badge {
            if !self.step_exists_in_protocol_or_typed(step) {
                self.step_pane.recognised_badge = None;
            }
        }
        if self
            .step_pane
            .last_valid
            .as_ref()
            .is_some_and(|v| !self.step_exists_in_protocol_or_typed(&v.step))
        {
            self.step_pane.last_valid = None;
        }
    }

    /// True when any step SQL buffer for an existing step holds unsaved edits.
    #[must_use]
    pub fn has_dirty_step_sql(&self) -> bool {
        self.step_pane
            .buffers
            .iter()
            .any(|(step, b)| b.dirty && self.step_exists_in_protocol_or_typed(step))
    }

    /// Names of all existing steps currently holding unsaved SQL edits.
    #[must_use]
    pub fn dirty_step_sql_names(&self) -> BTreeSet<String> {
        self.step_pane
            .buffers
            .iter()
            .filter(|(step, b)| b.dirty && self.step_exists_in_protocol_or_typed(step))
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Whether `StepPane` currently shows a saved `op:` step (so `sync_step_values`
    /// keeps `step_values` fetched for the top pane even if the Inspector is shut).
    pub(super) fn showing_op_step_in_step_pane(&self) -> bool {
        let CanvasHolds::Step { step } = &self.canvas_holds else {
            return false;
        };
        matches!(
            self.protocol.doc.model.step_seam_kind(step),
            Some(SeamKind::Op { .. })
        )
    }

    /// Read-only access to a step's SQL buffer if loaded.
    #[must_use]
    pub fn step_sql_buffer(&self, step: &str) -> Option<&StepSqlBuffer> {
        self.step_pane.buffers.get(step)
    }

    /// Whether the background worker currently holds an open `WarmPreview`.
    #[must_use]
    pub fn step_pane_has_warm_preview(&self) -> bool {
        self.step_pane.worker.has_warm_preview()
    }

    /// Clear all `StepPane` buffers, worker preview connection, prefix cache,
    /// and `Pick::Step` when switching to a different Protocol or the front door
    /// (`cmd_w_keeps_dirty_sql_across_in_place_reload_and_document_swap_clears`
    /// in `tests/step_pane.rs`).
    pub(super) fn reset_step_pane_state(&mut self, incoming_dir: Option<PathBuf>) {
        self.step_pane.buffers.clear();
        self.step_pane.kept_unlisted.clear();
        self.step_pane.editor.clear();
        self.step_pane.last_analysis = None;
        self.step_pane.last_schema = None;
        self.step_pane.last_valid = None;
        self.step_pane.status = StepPreviewStatus::Idle;
        self.step_pane.status_step = None;
        self.step_pane.error_line = None;
        self.step_pane.conflict_notice = None;
        self.step_pane.save_error = None;
        self.step_pane.recognised_badge = None;
        self.step_pane.condition = None;
        self.step_pane.edited_conditions.clear();
        self.step_pane.debounce = None;
        self.step_pane.drawn_cte_chips.clear();
        self.step_pane.drawn_final_chip = None;
        self.step_pane.drawn_output_tabs.clear();
        self.step_pane.drawn_reload_btn = None;
        self.step_pane.last_step_drawn = None;
        self.step_pane.recognise_worker.clear();
        self.step_pane.worker.reset();
        self.step_pane.snap_revision = self.step_pane.snap_revision.wrapping_add(1);
        if self
            .step_pane
            .pending_trust_restore
            .as_ref()
            .is_some_and(|(p, _)| {
                incoming_dir
                    .as_ref()
                    .is_none_or(|inc| canonical_dir_key(inc) != canonical_dir_key(p))
            })
        {
            self.step_pane.pending_trust_restore = None;
        }
        if self.protocol.doc.model.picked_step().is_some() {
            self.protocol.doc.model.restore_pick((None, false));
        }
        self.notifications
            .dismiss(NotificationId::new(SORT_KEPT_AS_SQL));
        self.step_pane.last_protocol_dir = incoming_dir;
    }

    /// Synchronise `StepPane` state inside `documents_changed_inner`.
    ///
    /// Whenever the incoming Protocol directory differs from `last_protocol_dir`
    /// (including `back_to_the_door` transitioning to `None`), reset all buffers,
    /// warm preview connections, prefix caches, and `Pick::Step`
    /// (`cmd_w_keeps_dirty_sql_across_in_place_reload_and_document_swap_clears`
    /// in `tests/step_pane.rs`). Only when
    /// reopening the exact same Protocol directory preserve dirty buffers and
    /// refresh clean buffers' disk text and `writable` flag.
    pub(super) fn sync_step_pane_on_documents_changed(&mut self) {
        let incoming = self.step_protocol_dir();
        let same_protocol = match (&self.step_pane.last_protocol_dir, &incoming) {
            (Some(a), Some(b)) => canonical_dir_key(a) == canonical_dir_key(b),
            (None, None) => true,
            _ => false,
        };
        if !same_protocol {
            self.reset_step_pane_state(incoming);
            return;
        }
        self.step_pane.last_protocol_dir = incoming.clone();
        self.restore_step_pick_after_open();
        self.refresh_clean_step_buffers();
        self.step_pane.snap_revision = self.step_pane.snap_revision.wrapping_add(1);

        if let Some((pending_dir, step)) = self.step_pane.pending_trust_restore.clone() {
            let matches_dir = incoming
                .as_ref()
                .is_some_and(|inc| canonical_dir_key(inc) == canonical_dir_key(&pending_dir));
            if matches_dir && self.restricted.is_none() {
                self.step_pane.pending_trust_restore = None;
                if self.protocol.doc.model.knows_step(&step) {
                    self.canvas_holds = CanvasHolds::Step { step: step.clone() };
                    self.protocol.doc.model.select_step(step.clone());
                    self.step_pane.status = StepPreviewStatus::Idle;
                    self.step_pane.error_line = None;
                    self.step_pane.debounce = Some(PendingPreviewAsk {
                        step,
                        due: Instant::now(),
                        force_cursor_byte: None,
                    });
                }
            }
        }
    }

    /// Refresh clean (`!dirty`) buffers' disk bytes and update every buffer's
    /// `writable` flag after a reload, run, save, or trust change.
    pub(super) fn refresh_clean_step_buffers(&mut self) {
        self.reconcile_step_buffers_with_model();
        let writable = self.step_sql_writable();
        let over_a_model = self.over_a_model();
        let Some(dir) = self.step_protocol_dir() else {
            return;
        };
        let typed: BTreeMap<String, String> = self
            .charts
            .doc
            .typed_steps()
            .iter()
            .map(|t| (t.name.clone(), t.statement.clone()))
            .collect();
        let manifest_blocks = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
            .ok()
            .and_then(|text| serde_yaml::from_str::<arc::spec::Manifest>(&text).ok());
        for (step, buf) in &mut self.step_pane.buffers {
            let in_block = manifest_blocks
                .as_ref()
                .and_then(|m| m.block_of(step).map(|b| b.name.clone()));
            buf.in_block = in_block;
            buf.writable = writable
                && !(over_a_model && crate::own_files::is_model_step(step))
                && buf.in_block.is_none();
            if buf.dirty {
                continue;
            }
            if let Some((rel, disk, block)) = resolve_manifest_step_sql_path(&dir, step) {
                buf.in_block = block;
                buf.writable = writable
                    && !(over_a_model && crate::own_files::is_model_step(step))
                    && buf.in_block.is_none();
                buf.path = Some(rel);
                buf.saved = disk.clone();
                buf.current = disk;
                buf.conflict_armed = false;
            } else if let Some(stmt) = typed.get(step) {
                buf.path = None;
                buf.saved = stmt.clone();
                buf.current = stmt.clone();
                buf.conflict_armed = false;
            }
        }
    }

    /// Discard unsaved SQL edits when the user chooses Close without saving.
    pub(super) fn discard_dirty_step_sql_buffers(&mut self) {
        self.step_pane.conflict_notice = None;
        self.step_pane.save_error = None;
        for buf in self.step_pane.buffers.values_mut() {
            if buf.dirty {
                buf.current = buf.saved.clone();
                buf.dirty = false;
                buf.conflict_armed = false;
            }
        }
    }

    /// Whether `step` is a kept step, not yet saved, that holds no SQL: one
    /// that runs an operator or a command.
    fn is_kept_without_sql(&self, step: &str) -> bool {
        self.charts
            .doc
            .typed_steps()
            .iter()
            .any(|t| t.name == step && t.holds_no_sql())
    }

    /// What the pane draws for `step` when it is a kept operator step, from
    /// the step the window holds: its name and operator, its description, its
    /// `with:` values in their order, and what it reads and writes. `None` for
    /// a saved step, whose values arc describes.
    fn kept_operator_summary(&self, step: &str) -> Option<KeptOperatorSummary> {
        let typed = self
            .charts
            .doc
            .typed_steps()
            .iter()
            .find(|t| t.name == step)?;
        let operator = typed.operator.as_ref()?;
        let mut lines = Vec::new();
        if let Some(with) = operator.with.as_object() {
            for (key, value) in with {
                let value = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                lines.push(format!("{key}: {value}"));
            }
        }
        let names = |assets: &[crate::typed_sql::TypedAsset]| {
            assets
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !operator.reads.is_empty() {
            lines.push(format!("Reads: {}", names(&operator.reads)));
        }
        if !operator.produces.is_empty() {
            lines.push(format!("Writes: {}", names(&operator.produces)));
        }
        Some(KeptOperatorSummary {
            title: format!("{step} \u{b7} {}", operator.op_ref),
            description: operator
                .description
                .clone()
                .filter(|d| !d.trim().is_empty()),
            lines,
        })
    }

    /// Ensure `step` has a buffer loaded from disk or pending `TypedStep`. A
    /// kept operator or command step is given no buffer.
    pub(super) fn ensure_step_buffer(&mut self, step: &str) -> Option<&mut StepSqlBuffer> {
        let base_writable = self.step_sql_writable() && !self.model_writes_step(step);
        if !self.step_pane.buffers.contains_key(step) {
            let loaded = if let Some(typed) = self
                .charts
                .doc
                .typed_steps()
                .iter()
                .find(|t| t.name == step)
            {
                // A kept operator or command step holds no SQL, so it is given no
                // buffer a Save could record as a SQL step under its name
                // (`a_kept_command_step_opens_as_its_summary_with_no_sql_to_edit`,
                // `a_kept_operator_step_opens_as_its_values_with_no_sql_to_edit`).
                if typed.holds_no_sql() {
                    return None;
                }
                Some(StepSqlBuffer {
                    saved: typed.statement.clone(),
                    current: typed.statement.clone(),
                    dirty: false,
                    conflict_armed: false,
                    writable: base_writable,
                    in_block: None,
                    path: None,
                })
            } else if let Some(dir) = self.step_protocol_dir() {
                resolve_manifest_step_sql_path(&dir, step).map(|(rel, text, in_block)| {
                    StepSqlBuffer {
                        saved: text.clone(),
                        current: text,
                        dirty: false,
                        conflict_armed: false,
                        writable: base_writable && in_block.is_none(),
                        in_block,
                        path: Some(rel),
                    }
                })
            } else {
                None
            };
            if let Some(buf) = loaded {
                self.step_pane.buffers.insert(step.to_owned(), buf);
            } else {
                return None;
            }
        }
        let buf = self.step_pane.buffers.get_mut(step)?;
        buf.writable = base_writable && buf.in_block.is_none();
        Some(buf)
    }

    /// Programmatically update a step's SQL buffer (matching user typing) and
    /// schedule a debounced live preview.
    pub fn set_step_sql_text(&mut self, ctx: &egui::Context, step: &str, sql: &str) {
        if self.ensure_step_buffer(step).is_none() {
            return;
        }
        let buf = self.step_pane.buffers.get_mut(step).expect("buffer exists");
        if !buf.writable {
            return;
        }
        buf.current = sql.to_owned();
        buf.dirty = buf.current != buf.saved;
        buf.conflict_armed = false;
        self.step_pane.conflict_notice.take_if(|(s, _)| s == step);
        self.step_pane.save_error.take_if(|(s, _)| s == step);
        self.step_pane
            .recognised_badge
            .take_if(|(s, _, _)| s == step);
        let editor = self.step_pane.editor.entry(step.to_owned()).or_default();
        editor.last_text = sql.to_owned();
        self.schedule_preview_ask(ctx, step, EDIT_DEBOUNCE, None);
    }

    /// Move a step editor's cursor to `byte` and trigger an immediate (0 ms)
    /// preview update for CTE cursor inspection.
    pub fn set_step_cursor_byte(&mut self, ctx: &egui::Context, step: &str, byte: usize) {
        let editor = self.step_pane.editor.entry(step.to_owned()).or_default();
        editor.cursor_byte = byte;
        editor.pending_cursor_byte = Some(byte);
        self.schedule_preview_ask(ctx, step, Duration::ZERO, Some(byte));
    }

    /// Refresh `StepPane`'s live preview after a Run parameter changes.
    ///
    /// While a previewable SQL, check, or measure step holds the canvas,
    /// schedule a debounced preview immediately; otherwise drop
    /// `last_step_drawn` so the next time `StepPane` is drawn it re-queries
    /// with the updated values.
    pub(super) fn refresh_step_preview_for_params(&mut self, ctx: &egui::Context) {
        if let CanvasHolds::Step { step } = self.canvas_holds() {
            let step = step.clone();
            if !matches!(
                self.protocol.doc.model.step_seam_kind(&step),
                Some(SeamKind::Command | SeamKind::Opaque | SeamKind::Op { .. })
            ) {
                self.schedule_preview_ask(ctx, &step, EDIT_DEBOUNCE, None);
            }
        } else {
            self.step_pane.hold_preview_until_drawn();
        }
    }

    /// Ask for the open step's rows again once a run has let its database go,
    /// or as soon as a step is next drawn where none is open.
    pub(super) fn refresh_step_preview_after_run(&mut self, ctx: &egui::Context) {
        if let CanvasHolds::Step { step } = self.canvas_holds.clone() {
            self.schedule_preview_ask(ctx, &step, Duration::ZERO, None);
        } else {
            self.step_pane.hold_preview_until_drawn();
        }
    }

    /// Force an immediate preview request bypassing debounce for `step`.
    pub fn step_pane_trigger_preview_now(&mut self, ctx: &egui::Context, step: &str) {
        self.schedule_preview_ask(ctx, step, Duration::ZERO, None);
        self.poll_step_preview(ctx);
    }

    pub(super) fn schedule_preview_ask(
        &mut self,
        ctx: &egui::Context,
        step: &str,
        delay: Duration,
        force_cursor_byte: Option<usize>,
    ) {
        self.step_pane.debounce = Some(PendingPreviewAsk {
            step: step.to_owned(),
            due: Instant::now() + delay,
            force_cursor_byte,
        });
        if delay.is_zero() {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(delay);
        }
    }

    /// Poll debounced preview asks, worker replies, and recognition replies at
    /// the head of `MeridianApp::draw`.
    pub(super) fn poll_step_preview(&mut self, ctx: &egui::Context) {
        self.reconcile_step_buffers_with_model();
        if let Some((step_id, stmt, badge)) = self.step_pane.recognise_worker.poll() {
            self.step_pane.recognised_badge = badge.map(|b| (step_id, stmt, b));
        }

        if let Some(ask) = self
            .step_pane
            .debounce
            .as_ref()
            .filter(|a| Instant::now() >= a.due)
            .map(|a| (a.step.clone(), a.force_cursor_byte))
        {
            self.step_pane.debounce = None;
            self.dispatch_step_preview(ctx, &ask.0, ask.1);
        } else if let Some(ask) = &self.step_pane.debounce {
            let wait = ask.due.saturating_duration_since(Instant::now());
            ctx.request_repaint_after(wait);
        }

        let latest_seq = self.step_pane.worker.latest_sent_seq;
        for reply in self.step_pane.worker.poll() {
            if reply.seq != latest_seq {
                continue;
            }
            let target_table = reply.analysis.target_table.clone();
            let preview_sql = reply.analysis.preview_sql.clone();
            let active_cte = reply.analysis.active_cte.clone();
            self.step_pane.last_analysis = Some((
                reply.step.clone(),
                reply.sql.clone(),
                reply.cursor_byte,
                reply.analysis,
            ));
            if let Some(schema) = reply.schema {
                self.step_pane.last_schema = Some(schema);
            }
            self.step_pane.status_step = Some(reply.step.clone());

            // Auto-follow the cursor statement's output tab in multi-output steps.
            if let Some(target) = target_table.as_deref() {
                let outputs = self.protocol.doc.model.step_tabular_outputs(&reply.step);
                if outputs.len() > 1 {
                    if let Some(matched) = outputs.into_iter().find(|id| {
                        self.protocol
                            .doc
                            .model
                            .label_of(id)
                            .is_some_and(|lbl| lbl.eq_ignore_ascii_case(target))
                    }) {
                        self.step_output_pick = Some((reply.step.clone(), matched));
                    }
                }
            }

            match reply.outcome {
                WorkerOutcome::Ready {
                    columns,
                    rows,
                    total_rows,
                    band_facts,
                    measure_value,
                } => {
                    let previous_measure =
                        self.protocol.doc.model.step_previous_measure(&reply.step);
                    let keeps_columns =
                        active_cte.is_none() && self.reads_as_clause(&reply.step, &reply.sql);
                    self.step_pane.last_valid = Some(LastValidPreview {
                        step: reply.step.clone(),
                        columns,
                        rows,
                        total_rows,
                        band_facts,
                        measure_value,
                        previous_measure,
                        active_cte,
                        keeps_columns,
                    });
                    self.step_pane.status = StepPreviewStatus::Ready;
                    self.step_pane.error_line = None;
                    self.step_pane
                        .recognise_worker
                        .ask(ctx, &reply.step, &preview_sql);
                }
                WorkerOutcome::Error(msg) => {
                    self.step_pane.error_line = Some(msg.clone());
                    self.step_pane.status = StepPreviewStatus::ErrorStaleRows(msg);
                }
                WorkerOutcome::MissingUpstream(steps) => {
                    self.step_pane.status = StepPreviewStatus::MissingUpstream(steps);
                    self.step_pane.error_line = None;
                }
                WorkerOutcome::RunInProgress => {
                    self.step_pane.status = StepPreviewStatus::RunInProgress;
                    self.step_pane.error_line = None;
                }
                WorkerOutcome::InPlaceMutation(table) => {
                    self.step_pane.status = StepPreviewStatus::InPlaceMutation(table.clone());
                    self.step_pane.error_line = Some(format!(
                        "In-place mutation on {table} cannot be previewed before Run"
                    ));
                }
                WorkerOutcome::NeedsTrust => {
                    self.step_pane.status = StepPreviewStatus::NeedsTrust;
                    self.step_pane.error_line = None;
                }
                // The newest preview was not replaced by the window, so a write
                // to the database stopped it while it was opening
                // (`a_preview_stopped_by_a_write_is_asked_for_again` in
                // `tests/step_pane.rs`).
                WorkerOutcome::Superseded => {
                    let shown = matches!(
                        &self.canvas_holds,
                        CanvasHolds::Step { step } if *step == reply.step
                    );
                    if !shown {
                        self.step_pane.hold_preview_until_drawn();
                    } else if self.step_pane.debounce.is_none() {
                        self.schedule_preview_ask(
                            ctx,
                            &reply.step,
                            Duration::ZERO,
                            Some(reply.cursor_byte),
                        );
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn dispatch_step_preview(
        &mut self,
        ctx: &egui::Context,
        step: &str,
        force_cursor_byte: Option<usize>,
    ) {
        let Some(dir) = self.step_protocol_dir() else {
            return;
        };
        let seam_kind = self.protocol.doc.model.step_seam_kind(step);
        if matches!(seam_kind, Some(SeamKind::Command | SeamKind::Opaque)) {
            return;
        }

        let is_op = matches!(seam_kind, Some(SeamKind::Op { .. }));
        let sql = if is_op {
            let output_table = self
                .step_active_output(step)
                .and_then(|id| self.protocol.doc.model.label_of(&id).map(str::to_owned));
            let Some(table) = output_table else {
                self.step_pane.status = StepPreviewStatus::Idle;
                return;
            };
            format!("SELECT * FROM \"{}\"", table.replace('"', "\"\""))
        } else {
            let Some(buf) = self.ensure_step_buffer(step) else {
                self.step_pane.status =
                    StepPreviewStatus::Unreadable(format!("Could not read SQL for {step}"));
                return;
            };
            buf.current.clone()
        };

        let cursor_byte = force_cursor_byte
            .unwrap_or_else(|| self.step_pane.editor.get(step).map_or(0, |e| e.cursor_byte));
        let can_execute = self.restricted.is_none() && self.held_untrusted().is_none();
        let db_path = arc::spec::protocol_db_path(&dir).ok();

        let upstream_tables = if is_op {
            self.step_active_output(step)
                .and_then(|id| self.protocol.doc.model.label_of(&id).map(str::to_owned))
                .into_iter()
                .map(|tbl| (tbl, step.to_owned()))
                .collect::<Vec<_>>()
        } else {
            self.protocol.doc.model.step_upstream_tables(step)
        };

        let missing_up_front = (!upstream_tables.is_empty()
            && db_path.as_deref().is_none_or(|p| !p.exists()))
        .then(|| unique_upstream_producers(&upstream_tables));
        let later_in_place_tables = self.protocol.doc.model.step_later_in_place_tables(step);
        self.step_pane.status_step = Some(step.to_owned());
        if !can_execute {
            self.step_pane.status = StepPreviewStatus::NeedsTrust;
        } else if let Some(missing) = missing_up_front {
            self.step_pane.status = StepPreviewStatus::MissingUpstream(missing);
        } else {
            self.step_pane.status = StepPreviewStatus::Pending;
        }

        let (last_run_params, last_run_param_sources) =
            self.protocol.doc.model.run().map_or((&[][..], None), |r| {
                (r.params.as_slice(), Some(&r.param_sources))
            });
        let params = load_step_preview_params(&dir, last_run_params, last_run_param_sources);
        let granted_paths = paths_a_preview_may_read(&dir);
        let req = WorkerRequest {
            seq: 0,
            step: step.to_owned(),
            sql,
            cursor_byte,
            db_path,
            protocol_dir: dir,
            upstream_tables,
            later_in_place_tables,
            granted_paths,
            params,
            snapshot_revision: self.step_pane.snap_revision,
            can_execute,
            stop: PreviewStop::default(),
        };
        // The preview waits for the database's other readers, so a count of
        // what a step lost is not to hold it up.
        self.step_loss.give_way();
        self.step_pane.worker.send(ctx, req);
    }

    /// Save all dirty step SQL buffers via `arc sql rewrite` (recorded steps)
    /// or `arc sql record` (pending `TypedStep`s), enforcing the two-writer
    /// conflict guard on disk bytes
    /// (`cmd_s_rewrites_sql_check_and_measure_steps_and_handles_two_writer_conflict`
    /// and `typed_step_opens_editable_in_step_pane_and_records_on_save` in
    /// `tests/step_pane.rs`). Returns `true` when clean or saved.
    pub(super) fn save_dirty_step_sql_buffers(&mut self, ctx: &egui::Context) -> bool {
        self.reconcile_step_buffers_with_model();
        let dirty_steps: Vec<String> = self
            .step_pane
            .buffers
            .iter()
            .filter(|(step, b)| b.dirty && self.step_exists_in_protocol_or_typed(step))
            .map(|(k, _)| k.clone())
            .collect();
        if dirty_steps.is_empty() {
            return true;
        }
        if !self.step_sql_writable() {
            return false;
        }
        let Some(dir) = self.step_protocol_dir() else {
            return false;
        };
        let Some(runner) = self.runner.clone() else {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(STEP_SQL_BANNER),
                    Severity::Error,
                    "Could not save step SQL",
                )
                .body("Brightfield cannot run Protocols in this window."),
            );
            return false;
        };

        let mut saved_steps = Vec::new();
        let mut failed_step: Option<(String, bool, String)> = None;
        // The sorts arc would not write as sorts, and why.
        let mut kept_as_sql: Vec<(String, String)> = Vec::new();
        for step in dirty_steps {
            let Some(buf) = self.step_pane.buffers.get(&step).cloned() else {
                continue;
            };
            if let Some(rel_path) = buf.path.clone() {
                let abs_path = match verified_step_file_in_dir(&dir, &rel_path) {
                    Ok(p) => p,
                    Err(err) => {
                        failed_step = Some((step, false, err));
                        break;
                    }
                };
                let disk = match std::fs::read_to_string(&abs_path) {
                    Ok(text) => text,
                    Err(e) => {
                        failed_step = Some((
                            step,
                            false,
                            format!("Could not read {} before saving: {e}", rel_path.display()),
                        ));
                        break;
                    }
                };
                if disk != buf.saved && !buf.conflict_armed {
                    let msg = format!(
                        "{step} changed on disk since you opened it. {} again to overwrite it, \
                         or click Reload from disk.",
                        crate::inspector::save_words()
                    );
                    if let Some(live) = self.step_pane.buffers.get_mut(&step) {
                        live.conflict_armed = true;
                    }
                    failed_step = Some((step, true, msg));
                    break;
                }
                // `arc sql rewrite` reads a filter back from its SQL and not a
                // sort, which it would keep as SQL alone.
                let sorted = super::filter_condition::edited_sort(&step, &buf.saved, &buf.current)
                    .map(|request| {
                        let keep = crate::operation::SecretsUpdate::Keep;
                        crate::operation::update_step(&runner, &dir, &step, &request, keep)
                    });
                let written = match sorted {
                    Some(Ok(done)) => Ok(done.said),
                    // arc refuses an order its sort cannot hold, and a sort another
                    // arc version wrote. The edit is kept as SQL, and the banner
                    // below says so.
                    Some(Err(why)) => {
                        let kept =
                            crate::operation::rewrite_sql(&runner, &dir, &step, &buf.current);
                        if kept.is_ok() {
                            kept_as_sql.push((step.clone(), why));
                        }
                        kept
                    }
                    None => crate::operation::rewrite_sql(&runner, &dir, &step, &buf.current),
                };
                match written {
                    Ok(_) => {
                        let actual = std::fs::read_to_string(&abs_path).unwrap_or(buf.current);
                        if let Some(live) = self.step_pane.buffers.get_mut(&step) {
                            live.saved = actual.clone();
                            live.current = actual;
                            live.dirty = false;
                            live.conflict_armed = false;
                        }
                        self.step_pane.conflict_notice.take_if(|(s, _)| s == &step);
                        self.step_pane.save_error.take_if(|(s, _)| s == &step);
                        saved_steps.push(step);
                    }
                    Err(err) => {
                        if let Some(live) = self.step_pane.buffers.get_mut(&step) {
                            live.conflict_armed = false;
                        }
                        failed_step = Some((step, false, err));
                        break;
                    }
                }
            } else {
                // Pending TypedStep: record through `arc sql record`.
                match crate::operation::record_sql(&runner, &dir, &buf.current, &step) {
                    Ok(_) => {
                        self.charts.doc.mark_typed_recorded(&step);
                        if let Some(live) = self.step_pane.buffers.get_mut(&step) {
                            live.saved = buf.current.clone();
                            live.dirty = false;
                            live.conflict_armed = false;
                        }
                        self.step_pane.conflict_notice.take_if(|(s, _)| s == &step);
                        self.step_pane.save_error.take_if(|(s, _)| s == &step);
                        saved_steps.push(step);
                    }
                    Err(err) => {
                        failed_step = Some((step, false, err));
                        break;
                    }
                }
            }
        }

        // Always reload/invalidate steps that already landed on disk even when
        // a later dirty buffer failed or armed a conflict.
        if !saved_steps.is_empty() {
            self.bump_step_values_revision();
            self.step_pane.snap_revision = self.step_pane.snap_revision.wrapping_add(1);
            self.reload_manifest_after_step_sql_save(&saved_steps);
        }

        if !saved_steps.is_empty() {
            self.notifications
                .dismiss(NotificationId::new(SORT_KEPT_AS_SQL));
        }
        if let Some((title, body)) = kept_as_sql_words(&kept_as_sql) {
            self.notifications.raise(
                Notification::new(NotificationId::new(SORT_KEPT_AS_SQL), Severity::Info, title)
                    .body(body),
            );
        }

        if let Some((step, is_conflict, msg)) = failed_step {
            if is_conflict {
                self.step_pane.conflict_notice = Some((step.clone(), msg.clone()));
                self.notifications.raise(
                    Notification::new(
                        NotificationId::new(STEP_SQL_BANNER),
                        Severity::Warning,
                        format!("{step} changed on disk"),
                    )
                    .body(msg),
                );
                self.show_step_to_settle(ctx, &step);
                ctx.request_repaint();
            } else {
                self.focus_step_with_save_error(ctx, &step, msg);
            }
            return false;
        }

        if !saved_steps.is_empty() {
            self.notifications
                .dismiss(NotificationId::new(STEP_SQL_BANNER));
            self.toasts.push(Toast::new(
                Severity::Success,
                if saved_steps.len() == 1 {
                    format!("Saved {}", saved_steps[0])
                } else {
                    format!("Saved {} steps", saved_steps.len())
                },
            ));
            ctx.request_repaint();
        }
        true
    }

    fn focus_step_with_save_error(&mut self, ctx: &egui::Context, step: &str, err: String) {
        self.step_pane.save_error = Some((step.to_owned(), err.clone()));
        self.show_step_to_settle(ctx, step);
        self.notifications.raise(
            Notification::new(
                NotificationId::new(STEP_SQL_BANNER),
                Severity::Error,
                format!("Could not save {step}"),
            )
            .body(err),
        );
        ctx.request_repaint();
    }

    fn reload_manifest_after_step_sql_save(&mut self, saved_steps: &[String]) {
        if let Some(model) = self.model.as_mut() {
            model.invalidate_spine();
            // The pane on the canvas lays its steps out itself, over no document of the grid's.
            if model.shown() {
                return;
            }
        }
        let source = self.protocol.doc.model.source().cloned();
        let Some(dir) = self.step_protocol_dir() else {
            return;
        };
        let typed = self.charts.doc.typed_steps();
        let reloaded = match &source {
            Some(source) => source.inputs_with_typed(typed),
            None => crate::protocol::load_protocol_through_arc_with_typed(
                &dir,
                crate::run::reading_duckdb().as_deref(),
                typed,
            ),
        };
        if let Ok(inputs) = reloaded {
            // Laying the Protocol out again selects its first source, so what
            // was selected is put back, and a filter saved from the grid keeps
            // its Step section
            // (`an_unrun_filters_condition_previews_in_the_grid_and_saves_in_place`
            // in `tests/filter_condition_edit.rs`).
            let held = self.protocol.doc.model.selected().cloned();
            let held_step = self.protocol.doc.model.selected_step().cloned();
            let mut chosen = self.protocol.doc.model.has_choice();
            self.protocol.doc.open_for_reload(inputs, false);
            self.charts.doc.versions_mut().invalidate();
            // The Editor reads the rewritten file again beside a grid the save
            // left in front (the same test).
            self.step_sql_read = None;
            // A node inside a closed fold is still selected.
            if let Some(id) = held.filter(|id| self.protocol.doc.model.label_of(id).is_some()) {
                self.protocol.doc.model.select_id(id);
            } else if let Some(step) =
                held_step.filter(|step| self.protocol.doc.model.knows_step(step))
            {
                self.protocol.doc.model.select_step(step);
            } else {
                // The edit took away what was selected, so the first source
                // stands selected and the reader did not choose it
                // (`a_step_edit_that_drops_the_chosen_source_leaves_nothing_chosen`).
                chosen = false;
            }
            self.protocol.doc.model.keep_choice(chosen);
            self.protocol.doc.model.mark_steps_edited(saved_steps);
            self.restore_step_pick_after_open();
            self.refresh_clean_step_buffers();
            self.reconcile_canvas_holds();
            self.wire_chart_columns();
        }
    }

    /// Restore `Pick::Step` after `ProtocolDoc::open` replaces `ProtocolModel`
    /// (whose constructor seeds `pick` with the first source asset) so the
    /// Inspector keeps `StepFacts` and the spine keeps the step marked. Whether
    /// the reader had chosen something is left as it was.
    pub(super) fn restore_step_pick_after_open(&mut self) {
        self.reconcile_step_buffers_with_model();
        if let CanvasHolds::Step { step } = &self.canvas_holds {
            let model = &mut self.protocol.doc.model;
            if model.knows_step(step) {
                let chosen = model.has_choice();
                model.select_step(step.clone());
                model.keep_choice(chosen);
            }
        }
    }

    /// Before `Run` spawns `arc`, auto-save dirty step SQL buffers or abort on
    /// armed conflict / parse refusal. Returns `None` when Run may proceed.
    pub(super) fn save_dirty_step_sql_before_run(
        &mut self,
        ctx: &egui::Context,
        record_run_failure: bool,
    ) -> Option<bool> {
        self.reconcile_step_buffers_with_model();
        if !self.has_dirty_step_sql() {
            return None;
        }
        let dir_running = self
            .step_protocol_dir()
            .is_some_and(|dir| self.runs_folder(&dir));
        if self.run_in_progress() || dir_running {
            self.say_operation(ctx, super::run::edit_waits_for_run());
            return Some(true);
        }
        if let Some((step, _)) = self
            .step_pane
            .buffers
            .iter()
            .find(|(s, b)| b.dirty && b.conflict_armed && self.step_exists_in_protocol_or_typed(s))
            .map(|(s, _)| (s.clone(), ()))
        {
            self.show_step_to_settle(ctx, &step);
            if record_run_failure {
                self.note_run_not_started();
            }
            ctx.request_repaint();
            return Some(false);
        }
        if self.save_dirty_step_sql_buffers(ctx) {
            None
        } else {
            if record_run_failure {
                self.note_run_not_started();
            }
            Some(false)
        }
    }

    /// Discard unsaved edits for `step` and reload bytes from disk.
    pub fn reload_step_sql_from_disk(
        &mut self,
        ctx: &egui::Context,
        step: &str,
    ) -> Result<(), String> {
        let Some(dir) = self.step_protocol_dir() else {
            return Err("No open Protocol folder".to_owned());
        };
        let Some((rel, disk, in_block)) = resolve_manifest_step_sql_path(&dir, step) else {
            return Err(format!("Could not read SQL file for {step}"));
        };
        let writable =
            self.step_sql_writable() && !self.model_writes_step(step) && in_block.is_none();
        self.step_pane.buffers.insert(
            step.to_owned(),
            StepSqlBuffer {
                saved: disk.clone(),
                current: disk.clone(),
                dirty: false,
                conflict_armed: false,
                writable,
                in_block,
                path: Some(rel),
            },
        );
        self.step_pane.conflict_notice.take_if(|(s, _)| s == step);
        self.step_pane.save_error.take_if(|(s, _)| s == step);
        self.step_pane
            .recognised_badge
            .take_if(|(s, _, _)| s == step);
        let editor = self.step_pane.editor.entry(step.to_owned()).or_default();
        editor.last_text = disk;
        self.schedule_preview_ask(ctx, step, Duration::ZERO, None);
        Ok(())
    }

    /// Keep an unsaved `TypedStep` and reload the Protocol model (test helper).
    pub fn keep_typed_step_for_test(&mut self, step: crate::typed_sql::TypedStep) {
        self.charts.doc.keep_typed(step);
        self.adopt_saved_protocol();
    }

    /// Read-only snapshot of the active `StepPane` state for assertions/tests.
    #[must_use]
    pub fn step_pane_snapshot(&self) -> StepPaneSnapshot {
        let step = match &self.canvas_holds {
            CanvasHolds::Step { step } => Some(step.clone()),
            _ => None,
        };
        let buffer = step
            .as_deref()
            .and_then(|s| self.step_pane.buffers.get(s).cloned());
        let seam_kind = step
            .as_deref()
            .and_then(|s| self.protocol.doc.model.step_seam_kind(s));
        let is_op_step = matches!(seam_kind, Some(SeamKind::Op { .. }));
        let is_check_step = matches!(seam_kind, Some(SeamKind::Check { .. }));
        let current_sql = buffer.as_ref().map(|b| b.current.as_str());
        let analysis = self
            .step_pane
            .last_analysis
            .as_ref()
            .filter(|(s, sql, _, _)| step.as_ref() == Some(s) && current_sql == Some(sql.as_str()))
            .map(|(_, _, _, a)| a);
        let active_cte = analysis.and_then(|a| a.active_cte.clone());
        let ctes = analysis
            .map(|a| a.ctes.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default();
        let valid = self
            .step_pane
            .last_valid
            .as_ref()
            .filter(|v| step.as_ref() == Some(&v.step));
        let preview_rows = valid.map_or(0, |v| v.total_rows);
        let preview_columns = valid
            .map(|v| v.columns.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default();
        let preview_cell_sample = valid
            .map(|v| {
                v.rows
                    .iter()
                    .take(5)
                    .map(|r| r.iter().map(|c| c.text.clone()).collect())
                    .collect()
            })
            .unwrap_or_default();
        let status = if self.restricted.is_some() || self.held_untrusted().is_some() {
            StepPreviewStatus::NeedsTrust
        } else if self.step_pane.status_step.as_ref() == step.as_ref() {
            self.step_pane.status.clone()
        } else {
            StepPreviewStatus::Idle
        };
        let preview_is_stale_faded =
            matches!(status, StepPreviewStatus::ErrorStaleRows(_)) && valid.is_some();
        let has_statistics_band = valid.is_some_and(|v| v.band_facts.is_some());
        // The rows' own scope: the SQL may have been typed over since.
        let ran_scope = valid.map_or(active_cte.as_deref(), |v| v.active_cte.as_deref());
        let answers_check = is_check_step && ran_scope.is_none();
        let check_pass_line =
            (answers_check && matches!(status, StepPreviewStatus::Ready) && preview_rows == 0)
                .then(|| "0 failing rows \u{b7} check passes".to_owned());
        let is_measure_step = matches!(seam_kind, Some(SeamKind::Measure { .. }));
        let of = step
            .as_deref()
            .filter(|_| ran_scope.is_none())
            .and_then(|step| self.step_source_rows(step));
        let status_lead = format!(
            "{} {}",
            result_heading(ran_scope, is_check_step, is_measure_step),
            result_note(&status, preview_rows, of, answers_check)
        );
        let editor = step.as_deref().and_then(|s| self.step_pane.editor.get(s));
        let conflict_notice = self
            .step_pane
            .conflict_notice
            .as_ref()
            .filter(|(s, _)| step.as_ref() == Some(s))
            .map(|(_, m)| m.clone());
        let save_error = self
            .step_pane
            .save_error
            .as_ref()
            .filter(|(s, _)| step.as_ref() == Some(s))
            .map(|(_, m)| m.clone());
        let current_preview_sql = analysis.map(|a| a.preview_sql.trim());
        let recognised_badge = self
            .step_pane
            .recognised_badge
            .as_ref()
            .filter(|(s, stmt, _)| {
                step.as_ref() == Some(s) && current_preview_sql == Some(stmt.as_str())
            })
            .map(|(_, _, b)| b.clone());
        let is_read_only = step
            .as_deref()
            .map_or_else(|| !self.step_sql_writable(), |s| !self.step_writable(s));

        StepPaneSnapshot {
            step,
            buffer,
            status,
            status_lead,
            error_line: self.step_pane.error_line.clone(),
            active_cte,
            ctes,
            cte_chips: self.step_pane.drawn_cte_chips.clone(),
            final_chip: self.step_pane.drawn_final_chip,
            output_tabs: self.step_pane.drawn_output_tabs.clone(),
            reload_button: self.step_pane.drawn_reload_btn,
            preview_rows,
            preview_columns,
            preview_cell_sample,
            preview_is_stale_faded,
            has_statistics_band,
            recognised_badge,
            conflict_notice,
            save_error,
            completion_open: editor.is_some_and(|e| e.completion_open),
            completions: editor
                .map(|e| e.completions.iter().map(|c| c.label.clone()).collect())
                .unwrap_or_default(),
            split_ratio: self.step_pane.drawn_split,
            is_read_only,
            is_op_step,
            is_check_step,
            check_pass_line,
        }
    }

    /// Draw the body of `StepPane` inside `body` (under its header chrome).
    pub(super) fn draw_step_pane_body(
        &mut self,
        ui: &mut egui::Ui,
        body: egui::Rect,
        step: &str,
        mode: Mode,
    ) {
        let seam_kind = self.protocol.doc.model.step_seam_kind(step);
        let is_sql_editable = matches!(
            seam_kind,
            Some(SeamKind::Sql { .. } | SeamKind::Check { .. } | SeamKind::Measure { .. })
        ) || (self.protocol.doc.model.is_typed(step)
            && !self.is_kept_without_sql(step));
        let is_op = matches!(seam_kind, Some(SeamKind::Op { .. }));
        let is_check = matches!(seam_kind, Some(SeamKind::Check { .. }));
        let is_measure = matches!(seam_kind, Some(SeamKind::Measure { .. }));
        let is_command_or_opaque = matches!(seam_kind, Some(SeamKind::Command | SeamKind::Opaque));

        // On first arrival at a step, load buffer and trigger immediate live preview.
        if self.step_pane.last_step_drawn.as_deref() != Some(step) {
            self.step_pane.last_step_drawn = Some(step.to_owned());
            if is_sql_editable {
                let _ = self.ensure_step_buffer(step);
            }
            if !is_command_or_opaque {
                self.schedule_preview_ask(ui.ctx(), step, Duration::ZERO, None);
            }
        }

        let dark = mode.is_dark();
        let sem = semantic(dark);
        // The SQL stands on one sheet and what the step makes on another, with
        // the window's own gap between them.
        let inset = chrome::pane_content_inset();
        let gap = 2.0f32.mul_add(inset, chrome::region_gap());
        let total_h = body.height().max(1.0);
        let min_h = MIN_PANE_HEIGHT.min(total_h * 0.45);
        let notice = is_sql_editable
            .then(|| self.step_sql_notice(step))
            .flatten();
        let notice_h = control::binding(spacing::ROW_DENSE).row;
        let most = (total_h - min_h - gap).max(min_h);
        let top_h = match self.step_pane.split_ratio {
            Some(ratio) => (total_h * ratio).clamp(min_h, most),
            None if is_sql_editable => {
                let _ = self.ensure_step_buffer(step);
                let sql = self.step_pane.buffers.get(step);
                let lines = crate::step_editor::step_sql_height(
                    ui,
                    sql.map_or("", |buffer| buffer.current.as_str()),
                );
                let said = if notice.is_some() { notice_h } else { 0.0 };
                (lines + said).min(total_h * MOST_SQL_SHARE).min(most)
            }
            None => (total_h * DEFAULT_SPLIT_RATIO).clamp(min_h, most),
        };
        self.step_pane.drawn_split = top_h / total_h;
        let top_rect = egui::Rect::from_min_size(body.min, egui::vec2(body.width(), top_h));
        let split_y = top_rect.max.y;
        let bot_rect = egui::Rect::from_min_max(
            egui::pos2(body.left(), (split_y + gap).min(body.bottom())),
            body.max,
        );
        let pane = body.expand2(egui::vec2(inset, 0.0));
        let below = egui::Rect::from_min_max(
            egui::pos2(pane.left(), split_y),
            egui::pos2(pane.right(), body.bottom() + inset),
        );
        // The gap runs the pane's whole width, past the inset of its content.
        let mut painter = ui.painter().clone();
        painter.set_clip_rect(ui.clip_rect().expand(inset));
        painter.rect_filled(below, radius::NONE, to_color32(sem.surfaces.frame));
        chrome::sheet_foot(&painter, below.with_max_y(split_y + inset), mode);
        chrome::sheet(
            &painter,
            below.with_min_y(split_y + inset + chrome::region_gap()),
            mode,
        );

        let mut action = StepPaneAction::default();
        self.step_pane.drawn_cte_chips.clear();
        self.step_pane.drawn_final_chip = None;
        self.step_pane.drawn_output_tabs.clear();
        self.step_pane.drawn_reload_btn = None;

        // Top pane: SQL editor, op `step_values`, or command/opaque card.
        let mut top_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(top_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        top_ui.shrink_clip_rect(top_rect);

        if is_sql_editable {
            let _ = self.ensure_step_buffer(step);
            let access = if self.step_writable(step) {
                Access::Editable
            } else {
                Access::ReadOnly
            };
            let current_sql = self
                .step_pane
                .buffers
                .get(step)
                .map(|b| b.current.clone())
                .unwrap_or_default();
            let current_cursor = self.step_pane.editor.get(step).map_or(0, |e| e.cursor_byte);
            let analysis = self
                .step_pane
                .last_analysis
                .as_ref()
                .filter(|(s, sql, _, _)| s == step && sql == &current_sql)
                .filter(|(_, _, cur, _)| *cur == current_cursor)
                .map(|(_, _, _, a)| a.clone());
            let tokens = lex_sql(&current_sql);
            let schema = self.step_pane.last_schema.clone();
            let has_path = self
                .step_pane
                .buffers
                .get(step)
                .is_some_and(|b| b.path.is_some());

            // Why the SQL was not saved, or cannot be, above its first line.
            if let Some((said, tone)) = &notice {
                let avail = top_ui.available_rect_before_wrap();
                let bar = egui::Rect::from_min_size(avail.min, egui::vec2(avail.width(), notice_h));
                let ink = tone.map_or(to_color32(sem.text.secondary), |tone| {
                    chrome::tone_colour(tone, mode)
                });
                top_ui
                    .put(
                        bar,
                        egui::Label::new(egui::RichText::new(said).font(ui_font()).color(ink))
                            .truncate(),
                    )
                    .on_hover_text(said);
                top_ui.advance_cursor_after_rect(bar);
            }
            let foot = egui::Rect::from_min_max(
                egui::pos2(top_rect.left(), top_rect.bottom() - notice_h),
                top_rect.max,
            );

            if let Some(buf) = self.step_pane.buffers.get_mut(step) {
                let preview_facts = self
                    .step_pane
                    .last_valid
                    .as_ref()
                    .filter(|p| p.step.as_str() == step)
                    .and_then(|p| p.band_facts.as_ref());
                let doc_facts = self.charts.doc.column_facts();
                let doc_table = self
                    .charts
                    .shelf
                    .held_label
                    .as_deref()
                    .or_else(|| self.protocol.doc.model.source().map(|s| s.name.as_str()));
                let col_marks = step_editor_column_marks(
                    schema.as_ref(),
                    preview_facts,
                    doc_facts.as_ref(),
                    doc_table,
                );
                let ed_state = self.step_pane.editor.entry(step.to_owned()).or_default();
                let outcome = draw_step_sql_editor(
                    &mut top_ui,
                    ed_state,
                    StepEditorInput {
                        id_salt: step,
                        text: &mut buf.current,
                        access,
                        foot_trailing: if has_path { RELOAD_WIDTH } else { 0.0 },
                        mode,
                        tokens: &tokens,
                        active_select_span: analysis
                            .as_ref()
                            .and_then(|a| a.active_select_span.clone()),
                        active_expr_span: analysis
                            .as_ref()
                            .and_then(|a| a.active_expr_span.clone()),
                        schema: schema.as_ref(),
                        analysis: analysis.as_ref(),
                        completions_available: access == Access::Editable,
                        column_marks: (!col_marks.is_empty()).then_some(&col_marks),
                    },
                );
                if has_path {
                    let mut at = top_ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("step-reload")
                            .max_rect(foot)
                            .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    );
                    let reload = meridian_egui::button(
                        &mut at,
                        meridian_egui::Button::new("Reload from disk")
                            .dense()
                            .weight(meridian_egui::Weight::Quiet),
                    );
                    self.step_pane.drawn_reload_btn = Some(reload.response.rect);
                    if reload.clicked {
                        action.reload_step = Some(step.to_owned());
                    }
                }
                if outcome.run_requested {
                    action.run_requested = true;
                }
                if outcome.changed {
                    buf.dirty = buf.current != buf.saved;
                    buf.conflict_armed = false;
                    self.step_pane.conflict_notice.take_if(|(s, _)| s == step);
                    self.step_pane.save_error.take_if(|(s, _)| s == step);
                    self.step_pane
                        .recognised_badge
                        .take_if(|(s, _, _)| s == step);
                    self.schedule_preview_ask(ui.ctx(), step, EDIT_DEBOUNCE, None);
                } else if outcome.cursor_changed {
                    self.schedule_preview_ask(
                        ui.ctx(),
                        step,
                        Duration::ZERO,
                        Some(outcome.cursor_byte),
                    );
                }
            } else {
                top_ui.label(
                    egui::RichText::new(format!("Could not read SQL for {step}"))
                        .font(ui_font())
                        .color(to_color32(sem.text.muted)),
                );
            }
        } else if let Some(kept) = self.kept_operator_summary(step) {
            // A kept operator step is in no file yet, so arc has nothing to
            // describe: the pane draws what the window holds of it
            // (`a_kept_operator_step_opens_as_its_values_with_no_sql_to_edit`).
            egui::ScrollArea::vertical()
                .id_salt(("step-kept-op", step))
                .auto_shrink([false, false])
                .show(&mut top_ui, |ui| {
                    ui.label(
                        egui::RichText::new(&kept.title)
                            .font(ui_font())
                            .color(to_color32(sem.text.primary)),
                    );
                    if let Some(description) = &kept.description {
                        ui.add_space(spacing::SPACE_2);
                        ui.label(
                            egui::RichText::new(description)
                                .font(ui_font())
                                .color(to_color32(sem.text.secondary)),
                        );
                    }
                    ui.add_space(spacing::SPACE_2);
                    for line in &kept.lines {
                        ui.label(
                            egui::RichText::new(line)
                                .font(mono_font())
                                .color(to_color32(sem.text.muted)),
                        );
                    }
                });
        } else if is_op {
            egui::ScrollArea::vertical()
                .id_salt(("step-op-values", step))
                .auto_shrink([false, false])
                .show(&mut top_ui, |ui| {
                    match self.protocol.doc.step_values.as_ref() {
                        Some(StepValuesView::Ready(values)) => {
                            crate::step_values::draw_step_values(ui, values, mode);
                        }
                        Some(StepValuesView::Pending) | None => {
                            ui.label(
                                egui::RichText::new(crate::protocol::ASKING_STEP_VALUES)
                                    .font(ui_font())
                                    .color(to_color32(sem.text.muted)),
                            );
                        }
                        Some(StepValuesView::Failed(why)) => {
                            ui.label(
                                egui::RichText::new(why)
                                    .font(ui_font())
                                    .color(to_color32(sem.text.secondary)),
                            );
                        }
                    }
                });
        } else {
            // Command / Opaque metadata summary.
            let facts = self.protocol.doc.model.step_facts(&step.to_owned());
            let (reads, writes) = self.protocol.doc.model.step_reads_and_writes(step);
            egui::ScrollArea::vertical()
                .id_salt(("step-meta", step))
                .auto_shrink([false, false])
                .show(&mut top_ui, |ui| {
                    let kind_label = match seam_kind {
                        Some(SeamKind::Command) => "command",
                        _ => "opaque step",
                    };
                    ui.label(
                        egui::RichText::new(format!("{step} \u{b7} {kind_label}"))
                            .font(ui_font())
                            .color(to_color32(sem.text.primary)),
                    );
                    if let Some(reason) = facts.as_ref().and_then(|f| f.reason.as_deref()) {
                        ui.add_space(spacing::SPACE_2);
                        ui.label(
                            egui::RichText::new(reason)
                                .font(ui_font())
                                .color(to_color32(sem.text.secondary)),
                        );
                    }
                    if !reads.is_empty() {
                        ui.add_space(spacing::SPACE_2);
                        ui.label(
                            egui::RichText::new(format!("Reads: {}", reads.join(", ")))
                                .font(mono_font())
                                .color(to_color32(sem.text.muted)),
                        );
                    }
                    if !writes.is_empty() {
                        ui.add_space(spacing::SPACE_1);
                        ui.label(
                            egui::RichText::new(format!("Writes: {}", writes.join(", ")))
                                .font(mono_font())
                                .color(to_color32(sem.text.muted)),
                        );
                    }
                });
        }

        // The gap between the sheets drags.
        let grab_rect = below
            .with_min_y(split_y + inset - SPLIT_GRAB_HALF)
            .with_max_y(split_y + inset + chrome::region_gap() + SPLIT_GRAB_HALF);
        let drag_resp = ui.interact(
            grab_rect,
            ui.id().with("step-pane-split"),
            egui::Sense::drag(),
        );
        if drag_resp.hovered() || drag_resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        if drag_resp.dragged() {
            if let Some(pos) = drag_resp.interact_pointer_pos() {
                let ratio = ((pos.y - body.top() - gap / 2.0) / total_h).clamp(
                    min_h / total_h,
                    ((total_h - min_h - gap) / total_h).max(min_h / total_h),
                );
                self.step_pane.split_ratio = Some(ratio);
            }
        }

        // Bottom pane: status strip + CTE chips + output tabs + DataGrid / messages.
        let mut bot_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bot_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        bot_ui.shrink_clip_rect(bot_rect);
        self.draw_step_bottom_pane(
            &mut bot_ui,
            step,
            BottomPaneKind {
                is_check,
                is_measure,
                is_command_or_opaque,
            },
            mode,
            &mut action,
        );

        if action.run_requested {
            self.run_protocol(ui.ctx());
        }
        if let Some(target) = action.reload_step {
            let _ = self.reload_step_sql_from_disk(ui.ctx(), &target);
        }
        if let Some((s, out_id)) = action.select_output {
            let target_cursor = self
                .protocol
                .doc
                .model
                .label_of(&out_id)
                .map(str::to_owned)
                .and_then(|label| {
                    self.step_pane
                        .buffers
                        .get(&s)
                        .and_then(|b| find_statement_cursor_for_output(&b.current, &label))
                });
            self.step_output_pick = Some((s.clone(), out_id));
            if let Some(byte) = target_cursor {
                self.set_step_cursor_byte(ui.ctx(), &s, byte);
            } else {
                self.step_pane.last_valid.take_if(|v| v.step == s);
                self.schedule_preview_ask(ui.ctx(), &s, Duration::ZERO, None);
            }
        }
    }

    /// What stands above the SQL of `step`: that its file changed, that it was
    /// not saved, or why it cannot be edited, with the tone to say it in.
    fn step_sql_notice(&self, step: &str) -> Option<(String, Option<Tone>)> {
        let of_step = |said: &Option<(StepId, String)>| {
            said.as_ref()
                .filter(|(s, _)| s == step)
                .map(|(_, message)| message.clone())
        };
        of_step(&self.step_pane.conflict_notice)
            .map(|said| (said, Some(Tone::Warning)))
            .or_else(|| {
                of_step(&self.step_pane.save_error).map(|said| (said, Some(Tone::Critical)))
            })
            .or_else(|| {
                self.step_sql_writable()
                    .then(|| self.step_sql_refusal(step))
                    .flatten()
                    .map(|said| (said, None))
            })
    }

    fn draw_step_bottom_pane(
        &mut self,
        ui: &mut egui::Ui,
        step: &str,
        kind: BottomPaneKind,
        mode: Mode,
        action: &mut StepPaneAction,
    ) {
        let BottomPaneKind {
            is_check,
            is_measure,
            is_command_or_opaque,
        } = kind;
        let dark = mode.is_dark();
        let sem = semantic(dark);
        let status_h = control::binding(spacing::ROW_DENSE).row;
        let avail = ui.available_rect_before_wrap();
        let strip_rect = egui::Rect::from_min_size(avail.min, egui::vec2(avail.width(), status_h));
        let content_rect =
            egui::Rect::from_min_max(egui::pos2(avail.left(), strip_rect.max.y), avail.max);

        let status = if self.restricted.is_some() || self.held_untrusted().is_some() {
            StepPreviewStatus::NeedsTrust
        } else if self.step_pane.status_step.as_deref() == Some(step) {
            self.step_pane.status.clone()
        } else {
            StepPreviewStatus::Idle
        };
        let current_sql = self.step_pane.buffers.get(step).map(|b| b.current.as_str());
        let analysis = self
            .step_pane
            .last_analysis
            .as_ref()
            .filter(|(s, sql, _, _)| s == step && current_sql == Some(sql.as_str()))
            .map(|(_, _, _, a)| a.clone());
        let active_cte = analysis.as_ref().and_then(|a| a.active_cte.clone());
        let valid = self
            .step_pane
            .last_valid
            .as_ref()
            .filter(|v| v.step == step);
        let total_rows = valid.map_or(0, |v| v.total_rows);
        // The rows' own scope: the SQL may have been typed over since.
        let ran_scope = valid.map_or(active_cte, |v| v.active_cte.clone());
        let ran_scope = ran_scope.as_deref();
        let heading = result_heading(ran_scope, is_check, is_measure);
        let of = self.step_source_rows(step).filter(|_| ran_scope.is_none());
        // Only the check's own query says whether it passes. A CTE inside it with
        // no rows says nothing of the sort.
        let answers_check = is_check && ran_scope.is_none();
        let note = result_note(&status, total_rows, of, answers_check);

        let has_statistics = self.step_pane.previewed_facts(step).is_some();
        // What the step makes, with a bounded right-aligned recognition badge
        // and a clipped, horizontally scrollable left side so controls never
        // collide on narrow viewports.
        let inner_strip = strip_rect;
        let badge_text = {
            let preview_sql = analysis.as_ref().map(|a| a.preview_sql.trim());
            self.step_pane
                .recognised_badge
                .as_ref()
                .filter(|(s, stmt, _)| s == step && preview_sql == Some(stmt.as_str()))
                // The header already says so of a step arc wrote.
                .filter(|_| self.step_clause(step).is_none())
                .map(|(_, _, b)| b.clone())
        };
        let mut left_max_x = inner_strip.right();
        if let Some(badge) = badge_text.as_deref() {
            let font = egui::FontId::proportional(typography::UI_SIZE - 1.0);
            let max_badge_w = (inner_strip.width() * 0.4).max(0.0);
            let badge_w = ui
                .fonts_mut(|f| {
                    f.layout_no_wrap(badge.to_owned(), font.clone(), to_color32(sem.text.muted))
                        .size()
                        .x
                })
                .min(max_badge_w);
            let badge_rect = egui::Rect::from_min_max(
                egui::pos2(
                    (inner_strip.right() - badge_w).max(inner_strip.left()),
                    inner_strip.top(),
                ),
                inner_strip.max,
            );
            let mut badge_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(badge_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            badge_ui.shrink_clip_rect(badge_rect);
            badge_ui.add(
                egui::Label::new(
                    egui::RichText::new(badge)
                        .font(font)
                        .color(to_color32(sem.text.muted)),
                )
                .truncate(),
            );
            left_max_x = (badge_rect.left() - spacing::SPACE_2).max(inner_strip.left());
        }
        let left_rect = egui::Rect::from_min_max(
            inner_strip.min,
            egui::pos2(left_max_x, inner_strip.bottom()),
        );
        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        left_ui.shrink_clip_rect(left_rect);

        let mut clicked_cte_byte: Option<usize> = None;
        egui::ScrollArea::horizontal()
            .id_salt(("step-strip-scroll", step))
            .auto_shrink([false, false])
            .show(&mut left_ui, |strip_ui| {
                strip_ui.spacing_mut().item_spacing.x = spacing::SPACE_2;
                strip_ui.label(
                    egui::RichText::new(&heading)
                        .font(crate::mini_map_card::title_font(strip_ui))
                        .color(to_color32(sem.text.primary)),
                );
                let counted = strip_ui.label(
                    egui::RichText::new(&note)
                        .font(ui_font())
                        .color(to_color32(sem.text.secondary)),
                );
                if has_statistics {
                    counted.on_hover_text(PREVIEW_STATISTICS);
                }

                if let Some(a) = &analysis {
                    if !a.ctes.is_empty() {
                        for cte in &a.ctes {
                            let selected = a.active_cte.as_deref() == Some(cte.name.as_str());
                            let resp = strip_ui.selectable_label(selected, &cte.name);
                            let visible = strip_ui.clip_rect().intersect(resp.rect);
                            if visible.is_positive() {
                                self.step_pane
                                    .drawn_cte_chips
                                    .push((cte.name.clone(), visible));
                            }
                            if resp.clicked() {
                                clicked_cte_byte = Some(cte.body_span.start);
                            }
                        }
                        let final_selected = a.active_cte.is_none();
                        let resp = strip_ui.selectable_label(final_selected, "final SELECT");
                        let visible = strip_ui.clip_rect().intersect(resp.rect);
                        if visible.is_positive() {
                            self.step_pane.drawn_final_chip = Some(visible);
                        }
                        if resp.clicked() {
                            let end_byte = self
                                .step_pane
                                .buffers
                                .get(step)
                                .map_or(0, |b| b.current.len());
                            clicked_cte_byte = Some(end_byte);
                        }
                    }
                }

                // Compact multi-output tabs when a step writes more than one table.
                let outputs = self.protocol.doc.model.step_tabular_outputs(step);
                if outputs.len() > 1 {
                    let active_out = self.step_active_output(step);
                    for out_id in outputs {
                        let label = self
                            .protocol
                            .doc
                            .model
                            .label_of(&out_id)
                            .unwrap_or(out_id.as_str());
                        let resp =
                            strip_ui.selectable_label(active_out.as_ref() == Some(&out_id), label);
                        let visible = strip_ui.clip_rect().intersect(resp.rect);
                        if visible.is_positive() {
                            self.step_pane
                                .drawn_output_tabs
                                .push((out_id.clone(), visible));
                        }
                        if resp.clicked() {
                            action.select_output = Some((step.to_owned(), out_id));
                        }
                    }
                }
            });
        if let Some(byte) = clicked_cte_byte {
            self.set_step_cursor_byte(ui.ctx(), step, byte);
        }

        let mut content_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(content_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        content_ui.shrink_clip_rect(content_rect);

        if is_command_or_opaque {
            content_ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new("No live SQL preview for this step kind")
                        .font(ui_font())
                        .color(to_color32(sem.text.muted)),
                );
            });
            return;
        }

        match status {
            StepPreviewStatus::NeedsTrust => {
                content_ui.centered_and_justified(|ui| {
                    ui.label(
                        egui::RichText::new(
                            "Trust this Protocol in the banner over the canvas to preview this step.",
                        )
                        .font(ui_font())
                        .color(to_color32(sem.text.secondary)),
                    );
                });
                return;
            }
            StepPreviewStatus::RunInProgress => {
                content_ui.centered_and_justified(|ui| {
                    ui.label(
                        egui::RichText::new("Run in progress")
                            .font(ui_font())
                            .color(to_color32(sem.text.secondary)),
                    );
                });
                return;
            }
            StepPreviewStatus::MissingUpstream(missing) => {
                let message = missing_upstream_message(&missing);
                content_ui.centered_and_justified(|ui| {
                    ui.label(
                        egui::RichText::new(message)
                            .font(ui_font())
                            .color(to_color32(sem.text.secondary)),
                    );
                });
                return;
            }
            StepPreviewStatus::Unreadable(msg) => {
                content_ui.centered_and_justified(|ui| {
                    ui.label(
                        egui::RichText::new(msg)
                            .font(ui_font())
                            .color(chrome::tone_colour(Tone::Critical, mode)),
                    );
                });
                return;
            }
            _ => {}
        }

        // Inline DuckDB error or in-place mutation refusal line above faded rows.
        let is_stale_err = matches!(
            status,
            StepPreviewStatus::ErrorStaleRows(_) | StepPreviewStatus::InPlaceMutation(_)
        );
        if is_stale_err {
            if let Some(err) = &self.step_pane.error_line {
                content_ui.label(
                    egui::RichText::new(err)
                        .font(mono_font())
                        .color(chrome::tone_colour(Tone::Critical, mode)),
                );
            }
        }

        if answers_check && matches!(status, StepPreviewStatus::Ready) && total_rows == 0 {
            content_ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new("0 failing rows \u{b7} check passes")
                        .font(ui_font())
                        .color(chrome::tone_colour(Tone::Good, mode)),
                );
            });
            return;
        }

        let valid = self
            .step_pane
            .last_valid
            .as_ref()
            .filter(|v| v.step == step);
        if let Some(preview) = valid {
            if is_measure {
                if let (Some(curr), Some(prev)) = (preview.measure_value, preview.previous_measure)
                {
                    let delta = curr - prev;
                    let sign = if delta >= 0.0 { "+" } else { "" };
                    content_ui.label(
                        egui::RichText::new(format!("Delta vs previous run: {sign}{delta:.4}"))
                            .font(mono_font())
                            .color(to_color32(sem.text.secondary)),
                    );
                }
            }
            let header = match &preview.band_facts {
                Some(facts) if !facts.is_empty() => HeaderStyle::Band {
                    density: GridDensity::Compact,
                    facts,
                },
                _ => HeaderStyle::Plain,
            };
            let mut src = SnapshotRowSource {
                columns: &preview.columns,
                rows: &preview.rows,
                total_rows: preview.rows.len() as u64,
            };
            content_ui.scope(|ui| {
                if is_stale_err {
                    ui.multiply_opacity(ui.visuals().disabled_alpha());
                }
                let _ = data_grid::show_table_sized(
                    ui,
                    "step-pane-preview-grid",
                    mode,
                    &mut src,
                    TableOptions {
                        widths: ColumnWidths::Natural,
                        header,
                        set: &data_grid::SetWidths::new(),
                        cursor: None,
                        column_roles: None,
                    },
                );
            });
        } else if matches!(status, StepPreviewStatus::Pending | StepPreviewStatus::Idle) {
            content_ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new(data_grid::PREVIEW_READING)
                        .font(ui_font())
                        .color(to_color32(sem.text.muted)),
                );
            });
        }
    }
}

fn missing_upstream_message(missing: &[String]) -> String {
    if missing.is_empty() {
        "This Protocol has not run yet. Choose Run to preview this step.".to_owned()
    } else {
        format!(
            "{} must run before this step can be previewed. Choose Run.",
            missing.join(", ")
        )
    }
}

/// What the banner says of the sorts saved as SQL, each step with why arc
/// would not update it. An empty list has no banner.
fn kept_as_sql_words(kept: &[(String, String)]) -> Option<(String, String)> {
    match kept {
        [] => None,
        [(step, why)] => Some((
            format!("{step} was saved as SQL"),
            format!("Your new order is saved, but the step is no longer a sort: {why}"),
        )),
        several => {
            let each: Vec<String> = several
                .iter()
                .map(|(step, why)| format!("{step}: {why}"))
                .collect();
            Some((
                format!("{} steps were saved as SQL", several.len()),
                format!(
                    "Their new orders are saved, but they are no longer sorts.\n{}",
                    each.join("\n")
                ),
            ))
        }
    }
}

/// The heading over the rows under the SQL.
fn result_heading(active_cte: Option<&str>, is_check: bool, is_measure: bool) -> String {
    match active_cte {
        Some(cte) => format!("What {cte} makes"),
        None if is_check => "Rows that fail".to_owned(),
        None if is_measure => "What it measures".to_owned(),
        None => "What it makes".to_owned(),
    }
}

/// What stands beside [`result_heading`]: how many rows, out of the `of` the
/// step read where that is known, or why no rows are counted. `answers_check`
/// where the rows are those a check finds at fault.
fn result_note(
    status: &StepPreviewStatus,
    total_rows: u64,
    of: Option<u64>,
    answers_check: bool,
) -> String {
    let thousands = crate::column_header::thousands;
    let rows = match of {
        Some(of) => format!("{} of {} rows", thousands(total_rows), thousands(of)),
        None if total_rows == 1 => "1 row".to_owned(),
        None => format!("{} rows", thousands(total_rows)),
    };
    match status {
        StepPreviewStatus::Idle => String::new(),
        StepPreviewStatus::Pending => "updating\u{2026}".to_owned(),
        StepPreviewStatus::Ready if answers_check && total_rows == 0 => {
            "0 rows, so the check passes".to_owned()
        }
        StepPreviewStatus::Ready => rows,
        StepPreviewStatus::ErrorStaleRows(_) => {
            "error, showing the last rows that worked".to_owned()
        }
        StepPreviewStatus::MissingUpstream(_) => "waiting on an earlier step".to_owned(),
        StepPreviewStatus::RunInProgress => "run in progress".to_owned(),
        StepPreviewStatus::InPlaceMutation(_) => "changes a table in place".to_owned(),
        StepPreviewStatus::NeedsTrust => "needs trusting".to_owned(),
        StepPreviewStatus::Unreadable(_) => "unreadable".to_owned(),
    }
}

/// A kept operator step as the pane draws it.
struct KeptOperatorSummary {
    /// The step's name and its operator reference.
    title: String,
    /// The step's description, when it has one.
    description: Option<String>,
    /// A line for each `with:` value, then what the step reads and writes.
    lines: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sort_saved_as_sql_is_named_with_its_reason() {
        let kept = |steps: &[&str]| {
            let kept: Vec<(String, String)> = steps
                .iter()
                .map(|step| ((*step).to_owned(), format!("why {step}")))
                .collect();
            kept_as_sql_words(&kept)
        };
        assert_eq!(kept(&[]), None);
        let (title, body) = kept(&["first"]).expect("one step");
        assert_eq!(title, "first was saved as SQL");
        assert!(body.ends_with("why first"), "{body}");
        let (title, body) = kept(&["first", "second"]).expect("two steps");
        assert_eq!(title, "2 steps were saved as SQL");
        assert!(
            body.contains("first: why first") && body.contains("second: why second"),
            "{body}"
        );
    }

    #[test]
    fn a_previews_row_count_has_thousands_separators() {
        let note = result_note(&StepPreviewStatus::Ready, 12_345, None, false);
        assert_eq!(note, "12,345 rows");
    }

    #[test]
    fn extract_local_file_signature_clamps_multibyte_utf8_boundary() {
        // Place a 4-byte emoji right across byte offset start + 120 in an unclosed call.
        let prefix = "SELECT * FROM read_csv('";
        let pad = "a".repeat(120 - prefix.len() - 2);
        let sql = format!("{prefix}{pad}\u{1f600}_unclosed");
        let sig = extract_local_file_signature(&sql);
        assert!(sig.starts_with("read_csv('"));
        assert!(std::str::from_utf8(sig.as_bytes()).is_ok());
    }

    #[test]
    fn missing_upstream_producers_reports_absent_tables_even_when_db_exists() {
        let upstream = vec![
            ("raw_a".to_owned(), "load_a".to_owned()),
            ("raw_b".to_owned(), "load_b".to_owned()),
            ("raw_b_extra".to_owned(), "load_b".to_owned()),
        ];
        let mut loaded = BTreeSet::new();
        loaded.insert("raw_a".to_owned());
        assert_eq!(
            missing_upstream_producers(&upstream, &loaded),
            vec!["load_b".to_owned()]
        );
    }

    #[test]
    fn find_statement_cursor_for_output_locates_matching_create_table() {
        let sql = "CREATE OR REPLACE TABLE alpha AS SELECT 1 AS a;\n\
                   CREATE OR REPLACE TABLE beta AS SELECT 2 AS b;";
        let alpha_pos = find_statement_cursor_for_output(sql, "alpha").expect("alpha pos");
        let beta_pos = find_statement_cursor_for_output(sql, "beta").expect("beta pos");
        assert!(alpha_pos < beta_pos);
        assert!(sql[beta_pos..].starts_with("beta"));
    }

    #[test]
    fn warm_covers_reads_checks_prefix_statement_db_reads_sequentially() {
        let conn = duckdb::Connection::open_in_memory().expect("in-memory duckdb");
        let sql = "CREATE TABLE stage AS SELECT * FROM extra_tbl;\nSELECT * FROM stage;";
        let cursor = sql.rfind("stage").expect("second statement");
        let analysis = analyse_cursor(&conn, sql, cursor);

        let empty_loaded = BTreeSet::new();
        let empty_unpreviewable = BTreeSet::new();
        assert!(
            !warm_covers_reads(&analysis, &empty_loaded, &empty_unpreviewable),
            "prefix read of extra_tbl must force warm connection reopen"
        );

        let loaded_with_extra = BTreeSet::from(["extra_tbl".to_owned()]);
        assert!(
            warm_covers_reads(&analysis, &loaded_with_extra, &empty_unpreviewable),
            "stage created by prefix statement must not require preloading"
        );

        let unpreviewable_extra = BTreeSet::from(["extra_tbl".to_owned()]);
        assert!(
            warm_covers_reads(&analysis, &empty_loaded, &unpreviewable_extra),
            "unpreviewable view must not force repeated warm connection reopens"
        );
    }

    /// What the worker answers for the step `sql` of the Protocol in `dir`, the
    /// cursor where a step opens with it.
    fn previewed(dir: &Path, sql: &str) -> WorkerOutcome {
        let conn = duckdb::Connection::open_in_memory().expect("in-memory duckdb");
        handle_worker_request(
            &WorkerRequest {
                seq: 1,
                step: "load_orders".to_owned(),
                sql: sql.to_owned(),
                cursor_byte: 0,
                db_path: None,
                protocol_dir: dir.to_path_buf(),
                upstream_tables: Vec::new(),
                later_in_place_tables: BTreeSet::new(),
                granted_paths: paths_a_preview_may_read(dir),
                params: BTreeMap::new(),
                snapshot_revision: 0,
                can_execute: true,
                stop: PreviewStop::default(),
            },
            Some(&conn),
            &mut None,
            &mut None,
            &mut None,
            &Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .outcome
    }

    fn assert_previews_three_rows(outcome: WorkerOutcome, of: &str) {
        match outcome {
            WorkerOutcome::Ready { total_rows, .. } => assert_eq!(total_rows, 3, "{of}"),
            WorkerOutcome::Error(why) => panic!("{of}: no rows: {why}"),
            _ => panic!("{of}: no rows"),
        }
    }

    /// A folder `data` of three orders in `root`, the Protocol made from it beside
    /// it, and the text of the Protocol's load step.
    fn orders_protocol(root: &Path, data: &str) -> (PathBuf, String) {
        let data = root.join(data);
        std::fs::create_dir(&data).expect("the data's folder");
        std::fs::write(data.join("orders.csv"), "id\n1\n2\n3\n").expect("orders");
        let made = crate::own_files::create_scratch_in(&root.join("made"), &data)
            .expect("a Protocol over the folder");
        let load = std::fs::read_to_string(made.dir.join("models/01_load_orders.sql"))
            .expect("the load step");
        (made.dir, load)
    }

    #[test]
    fn a_load_step_previews_a_data_file_outside_the_protocol_folder_and_not_its_neighbour() {
        for folder in ["data", "data [2024]"] {
            let root = tempfile::tempdir().expect("a folder");
            std::fs::create_dir(root.path().join("made")).expect("the Protocol's parent");
            let (dir, load) = orders_protocol(root.path(), folder);
            assert_previews_three_rows(previewed(&dir, &load), folder);

            // Beside the data, and in no record of what the Protocol was made from.
            std::fs::write(root.path().join(folder).join("private.csv"), "id\n1\n")
                .expect("private");
            let neighbour = load.replace("orders.csv", "private.csv");
            assert_ne!(load, neighbour);
            assert!(
                matches!(previewed(&dir, &neighbour), WorkerOutcome::Error(_)),
                "{folder}: a file the Protocol was not made from was read"
            );

            // A path into `data [2024]` that is not written as a pattern reads this one.
            std::fs::create_dir(root.path().join("data 2")).expect("another folder");
            std::fs::write(root.path().join("data 2/orders.csv"), "id\n9\n").expect("others");
            assert_previews_three_rows(previewed(&dir, &load), folder);
            if folder == "data [2024]" {
                // As a load step saved before its path was written as a pattern has it.
                let older = load.replace("[[]2024]", "[2024]");
                assert_ne!(load, older);
                assert!(
                    matches!(previewed(&dir, &older), WorkerOutcome::Error(_)),
                    "the preview showed other rows than a run would load"
                );
            }
        }
    }

    /// The App Sandbox grants the data's folder and not the one above it, so
    /// nothing may depend on listing the folder above.
    #[cfg(unix)]
    #[test]
    fn a_load_step_previews_when_the_folder_above_its_data_cannot_be_listed() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |dir: &Path, mode: u32| {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).expect("mode");
        };
        for folder in ["data", "data [2024]"] {
            let root = tempfile::tempdir().expect("a folder");
            std::fs::create_dir(root.path().join("made")).expect("the Protocol's parent");
            let (dir, load) = orders_protocol(root.path(), folder);
            mode(root.path(), 0o311);
            let listed = std::fs::read_dir(root.path()).is_ok();
            let outcome = previewed(&dir, &load);
            mode(root.path(), 0o755);
            assert!(
                !listed,
                "the folder above could be listed, so this tests nothing"
            );
            assert_previews_three_rows(outcome, folder);
        }
    }

    /// The Protocol made from `data` in `root`, its record and its load step
    /// rewritten to name the file from the Protocol's folder.
    fn orders_protocol_by_relative_path(root: &Path) -> (PathBuf, String) {
        std::fs::create_dir(root.join("made")).expect("the Protocol's parent");
        let (dir, load) = orders_protocol(root, "data");
        let [recorded] = &crate::own_files::source_files(&dir).expect("a record")[..] else {
            panic!("one source file");
        };
        let absolute = recorded.to_string_lossy().into_owned();
        let relative = "../../data/orders.csv";
        let record = dir.join(crate::own_files::SOURCES_FILE);
        let text = std::fs::read_to_string(&record).expect("the record");
        assert!(text.contains(&absolute));
        std::fs::write(&record, text.replace(&absolute, relative)).expect("rewrite the record");
        assert!(load.contains(&absolute));
        let load = load.replace(&absolute, relative);
        (dir, load)
    }

    #[test]
    fn a_source_recorded_from_the_protocol_folder_is_found_from_there() {
        let root = tempfile::tempdir().expect("a folder");
        let (dir, load) = orders_protocol_by_relative_path(root.path());
        assert_previews_three_rows(previewed(&dir, &load), "a relative source");
    }

    #[test]
    fn a_relative_source_is_not_read_from_a_folder_its_full_path_also_matches() {
        let root = tempfile::tempdir().expect("a folder");
        let work = root.path().join("work [2024]");
        std::fs::create_dir(&work).expect("the work folder");
        let (dir, load) = orders_protocol_by_relative_path(&work);
        let other = root.path().join("work 2/data");
        std::fs::create_dir_all(&other).expect("another folder");
        std::fs::write(other.join("orders.csv"), "id\n9\n").expect("others");

        // The file's full path, unescaped, reads the other folder's one row.
        let full = std::fs::canonicalize(work.join("data/orders.csv")).expect("the full path");
        let unescaped: i64 = duckdb::Connection::open_in_memory()
            .expect("in-memory duckdb")
            .query_row(
                "SELECT count(*) FROM read_csv(?)",
                [full.to_string_lossy()],
                |r| r.get(0),
            )
            .expect("a count");
        assert_eq!(unescaped, 1);

        assert_previews_three_rows(previewed(&dir, &load), "work [2024]");
    }

    #[test]
    fn worker_previews_standalone_sql_without_db_path_and_guards_empty_missing_message() {
        let conn = duckdb::Connection::open_in_memory().expect("in-memory duckdb");
        let mut warm = None;
        let mut warm_key = None;
        let mut last_schema = None;
        let has_warm = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let req = WorkerRequest {
            seq: 1,
            step: "standalone".to_owned(),
            sql: "SELECT 42 AS answer".to_owned(),
            cursor_byte: 0,
            db_path: None,
            protocol_dir: PathBuf::from("."),
            upstream_tables: Vec::new(),
            later_in_place_tables: BTreeSet::new(),
            granted_paths: Vec::new(),
            params: BTreeMap::new(),
            snapshot_revision: 0,
            can_execute: true,
            stop: PreviewStop::default(),
        };

        let reply = handle_worker_request(
            &req,
            Some(&conn),
            &mut warm,
            &mut warm_key,
            &mut last_schema,
            &has_warm,
        );
        match reply.outcome {
            WorkerOutcome::Ready { total_rows, .. } => assert_eq!(total_rows, 1),
            other => panic!(
                "expected Ready for standalone SQL with db_path None, got {}",
                match other {
                    WorkerOutcome::Error(e) => format!("Error({e})"),
                    WorkerOutcome::MissingUpstream(m) => format!("MissingUpstream({m:?})"),
                    WorkerOutcome::RunInProgress => "RunInProgress".to_owned(),
                    WorkerOutcome::InPlaceMutation(t) => format!("InPlaceMutation({t})"),
                    WorkerOutcome::NeedsTrust => "NeedsTrust".to_owned(),
                    WorkerOutcome::Superseded => "Superseded".to_owned(),
                    WorkerOutcome::Ready { .. } => unreachable!(),
                }
            ),
        }

        assert_eq!(
            missing_upstream_message(&[]),
            "This Protocol has not run yet. Choose Run to preview this step."
        );
        assert_eq!(
            missing_upstream_message(&["seed".to_owned()]),
            "seed must run before this step can be previewed. Choose Run."
        );
    }

    #[test]
    fn step_editor_column_marks_preserves_semantic_marks_and_isolates_tables() {
        use brightfield_engine::{ColumnProfile, SemanticType, ValueCheck};
        use meridian_design::semantic::ColumnKind;

        let schema = WarmSchema {
            tables: vec![(
                "events".to_owned(),
                vec![
                    ("city".to_owned(), "VARCHAR".to_owned()),
                    ("recorded_on".to_owned(), "VARCHAR".to_owned()),
                    ("latitude".to_owned(), "DOUBLE".to_owned()),
                    ("longitude".to_owned(), "DOUBLE".to_owned()),
                    ("casted_city".to_owned(), "VARCHAR".to_owned()),
                ],
            )],
            functions: Vec::new(),
        };

        let make_profile = |name: &str, ty: &str, semantic: SemanticType| ColumnProfile {
            name: name.to_owned(),
            type_name: ty.to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 5,
            distinct_approximate: false,
            min: None,
            max: None,
            semantic,
            top: None,
            moments: None,
            temporal: None,
            top_values: Vec::new(),
            example: None,
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };

        // Plain preview profiles (no FineType labels) plus a cast column (`casted_city` -> INTEGER).
        let preview_facts = ColumnBandFacts::new(&[
            facts_of_column(&make_profile("city", "VARCHAR", SemanticType::NotAsked)),
            facts_of_column(&make_profile(
                "recorded_on",
                "VARCHAR",
                SemanticType::NotAsked,
            )),
            facts_of_column(&make_profile("latitude", "DOUBLE", SemanticType::NotAsked)),
            facts_of_column(&make_profile("longitude", "DOUBLE", SemanticType::NotAsked)),
            facts_of_column(&make_profile(
                "casted_city",
                "INTEGER",
                SemanticType::NotAsked,
            )),
        ]);

        // Document facts with rich FineType labels, coordinate pair, plus an unrelated column.
        let mut lat_doc = facts_of_column(&make_profile(
            "latitude",
            "DOUBLE",
            SemanticType::Unlabelled,
        ));
        lat_doc.coordinate = true;
        let mut lon_doc = facts_of_column(&make_profile(
            "longitude",
            "DOUBLE",
            SemanticType::Unlabelled,
        ));
        lon_doc.coordinate = true;
        let doc_facts = ColumnBandFacts::new(&[
            facts_of_column(&make_profile(
                "city",
                "VARCHAR",
                SemanticType::Labelled {
                    label: "geography.location.city".to_owned(),
                    confidence: 0.99,
                    check: ValueCheck::NoConstraint,
                },
            )),
            facts_of_column(&make_profile(
                "recorded_on",
                "VARCHAR",
                SemanticType::Labelled {
                    label: "datetime.date.iso".to_owned(),
                    confidence: 0.99,
                    check: ValueCheck::NoConstraint,
                },
            )),
            facts_of_column(&make_profile(
                "casted_city",
                "VARCHAR",
                SemanticType::Labelled {
                    label: "geography.location.city".to_owned(),
                    confidence: 0.99,
                    check: ValueCheck::NoConstraint,
                },
            )),
            lat_doc,
            lon_doc,
            facts_of_column(&make_profile(
                "unrelated_other_table_col",
                "DOUBLE",
                SemanticType::Unlabelled,
            )),
        ]);

        let marks = step_editor_column_marks(
            Some(&schema),
            Some(&preview_facts),
            &doc_facts,
            Some("events"),
        );
        assert_eq!(
            marks.get("city").expect("city").kind,
            Some(ColumnKind::Place)
        );
        assert_eq!(marks.get("city").expect("city").glyph.name(), "map-pin");
        assert_eq!(
            marks.get("recorded_on").expect("recorded_on").kind,
            Some(ColumnKind::DateTime)
        );
        assert_eq!(
            marks.get("latitude").expect("latitude").kind,
            Some(ColumnKind::Place)
        );
        assert_eq!(
            marks.get("latitude").expect("latitude").glyph.name(),
            "current-location"
        );
        // Cast column keeps its preview INTEGER storage kind (Number), not Place.
        assert_eq!(
            marks.get("casted_city").expect("casted_city").kind,
            Some(ColumnKind::Number)
        );
        // Unrelated table column is not injected when the step has its own schema/preview.
        assert!(marks.get("unrelated_other_table_col").is_none());

        // A join with same-named columns of different types keeps distinct per-table
        // marks, and document facts from another table never overwrite an unrelated table.
        let join_schema = WarmSchema {
            tables: vec![
                ("a".to_owned(), vec![("id".to_owned(), "BIGINT".to_owned())]),
                (
                    "b".to_owned(),
                    vec![
                        ("id".to_owned(), "VARCHAR".to_owned()),
                        ("city".to_owned(), "VARCHAR".to_owned()),
                    ],
                ),
            ],
            functions: Vec::new(),
        };
        let join_marks =
            step_editor_column_marks(Some(&join_schema), None, &doc_facts, Some("events"));
        let join_sql =
            "SELECT a.id AS left_id, b.id AS right_id, b.city FROM a JOIN b ON a.id = b.id";
        let join_tokens = brightfield_engine::lex_sql(join_sql);
        let hits: Vec<(&str, Option<ColumnKind>, &'static str)> = join_marks
            .sql_column_tokens(join_sql, &join_tokens)
            .into_iter()
            .map(|(span, mark)| (&join_sql[span], mark.kind, mark.glyph.name()))
            .collect();
        assert_eq!(
            hits,
            vec![
                ("id", Some(ColumnKind::Number), "hash"),
                ("id", Some(ColumnKind::Words), "letter-case"),
                ("city", Some(ColumnKind::Words), "letter-case"),
                ("id", Some(ColumnKind::Number), "hash"),
                ("id", Some(ColumnKind::Words), "letter-case"),
            ],
            "a.id and b.id keep distinct kinds and b.city is not enriched by unrelated events doc_facts"
        );
        assert_eq!(
            join_marks
                .resolve_completion("id", Some("a"), Some("BIGINT"))
                .expect("a.id completion")
                .kind,
            Some(ColumnKind::Number)
        );
        assert_eq!(
            join_marks
                .resolve_completion("id", Some("b"), Some("VARCHAR"))
                .expect("b.id completion")
                .kind,
            Some(ColumnKind::Words)
        );
    }

    #[test]
    fn a_preview_waits_for_another_reader_and_for_a_run() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("local.duckdb");
        let gate = ProtocolDbGate::for_db(&db);
        let stop = PreviewStop::default();
        std::thread::scope(|scope| {
            let reader = crate::own_files::database_lock(&db);
            let waiting = scope.spawn(|| database_frees(&db, &stop));
            std::thread::sleep(Duration::from_millis(50));
            assert!(!waiting.is_finished(), "it waits for the reader");
            drop(reader);
            assert!(waiting.join().expect("the wait ends"));

            let run = gate.begin_run_guard();
            let waiting = scope.spawn(|| database_frees(&db, &stop));
            std::thread::sleep(Duration::from_millis(150));
            assert!(!waiting.is_finished(), "it waits for the run");
            drop(run);
            assert!(waiting.join().expect("the wait ends"));

            let _run = gate.begin_run_guard();
            let waiting = scope.spawn(|| database_frees(&db, &stop));
            stop.stop();
            assert!(!waiting.join().expect("a stop ends the wait"));
        });
    }

    #[test]
    fn load_step_preview_params_overlays_given_values_and_uppercases_keys() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join(arc::spec::MANIFEST_FILENAME),
            "name: regions\n\
             engine: duckdb\n\
             params:\n  \
               region:\n    \
                 default: north\n  \
               env_only:\n    \
                 default: fallback\n  \
               required: {}\n\
             steps:\n  \
               - name: picked\n    \
                 sql: models/picked.sql\n",
        )
        .expect("write manifest");
        assert!(
            crate::unknown_operator::load_manifest(dir.path()).is_ok(),
            "test manifest must parse"
        );

        let last_run = vec![
            ("region".to_owned(), "\"north\"".to_owned()),
            ("env_only".to_owned(), "\"from-env\"".to_owned()),
            ("required".to_owned(), "\"last-cli\"".to_owned()),
        ];
        let sources = BTreeMap::from([
            ("region".to_owned(), "default".to_owned()),
            ("env_only".to_owned(), "env".to_owned()),
            ("required".to_owned(), "cli".to_owned()),
        ]);

        let initial = load_step_preview_params(dir.path(), &last_run, Some(&sources));
        assert_eq!(initial.get("REGION").map(String::as_str), Some("north"));
        assert_eq!(
            initial.get("ENV_ONLY").map(String::as_str),
            Some("from-env")
        );
        assert_eq!(
            initial.get("REQUIRED").map(String::as_str),
            Some("last-cli")
        );

        let redacted = [
            ("env_only".to_owned(), "\"[redacted]\"".to_owned()),
            ("required".to_owned(), "\"***REDACTED***\"".to_owned()),
        ];
        let without = load_step_preview_params(dir.path(), &redacted, Some(&sources));
        assert_eq!(
            without.get("ENV_ONLY").map(String::as_str),
            Some("fallback")
        );
        assert_eq!(without.get("REQUIRED"), None);

        crate::run_params::give(dir.path(), "region", "south");
        crate::run_params::give(dir.path(), "env_only", "typed");
        let overlaid = load_step_preview_params(dir.path(), &last_run, Some(&sources));
        assert_eq!(overlaid.get("REGION").map(String::as_str), Some("south"));
        assert_eq!(overlaid.get("ENV_ONLY").map(String::as_str), Some("typed"));
        assert_eq!(
            overlaid.get("REQUIRED").map(String::as_str),
            Some("last-cli")
        );

        // After a run with `--param region=south` (`cli`), clearing the field
        // reverts the preview to the manifest default (`north`), while a value
        // sourced from `.env` (`env`) remains in effect.
        let after_cli_run = vec![
            ("region".to_owned(), "\"south\"".to_owned()),
            ("env_only".to_owned(), "\"from-env\"".to_owned()),
            ("required".to_owned(), "\"last-cli\"".to_owned()),
        ];
        let cli_sources = BTreeMap::from([
            ("region".to_owned(), "cli".to_owned()),
            ("env_only".to_owned(), "env".to_owned()),
            ("required".to_owned(), "cli".to_owned()),
        ]);
        crate::run_params::give(dir.path(), "region", "");
        crate::run_params::give(dir.path(), "env_only", "");
        let cleared = load_step_preview_params(dir.path(), &after_cli_run, Some(&cli_sources));
        assert_eq!(cleared.get("REGION").map(String::as_str), Some("north"));
        assert_eq!(
            cleared.get("ENV_ONLY").map(String::as_str),
            Some("from-env")
        );
        assert_eq!(
            cleared.get("REQUIRED").map(String::as_str),
            Some("last-cli")
        );
    }
}

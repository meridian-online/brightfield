//! Read-only summary of a trained linear model table (`train-linear-model`,
//! `sklearn_linear`, or loaded via `model_store`) for the Inspector's Step
//! section.
//!
//! Trained linear model tables in arc carry nine columns (`algorithm`,
//! `target`, `target_type`, `class`, `feature`, `parameter`, `value`,
//! `library`, `library_version`). When the inspected table holds those columns,
//! this module reads the model's header facts, bounded class and feature lists
//! with exact totals, and up to [`MAX_DISPLAY_PARAMETERS`] fitted parameters
//! either directly from an active step preview [`crate::data_grid::GridPage`]
//! or read-only from the Protocol's DuckDB database on a hardened,
//! interruptible background worker behind a one-entry metadata-stamped cache.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Condvar, Mutex,
};
use std::time::{Duration, Instant, SystemTime};

use brightfield_engine::{PreviewStop, ProtocolDbGate};
use duckdb::{AccessMode, Config, Connection};

use crate::data_grid::{CellInk, GridPage};
use crate::operator_ui::model_store::is_model_table_columns;

/// Maximum number of parameter rows kept in memory and drawn in the Inspector
/// so a wide multi-class model stays fast and bounded.
pub const MAX_DISPLAY_PARAMETERS: usize = 200;

/// Maximum number of class or feature labels kept in memory and drawn in the
/// Inspector header lines so high-cardinality targets stay bounded.
pub const MAX_DISPLAY_LABELS: usize = 20;

/// Maximum time a background DuckDB model-summary query may run before its
/// watchdog interrupts the connection and yields.
const READ_DEADLINE: Duration = Duration::from_secs(2);

/// Delay before retrying a background DuckDB read that deferred on a short-lived
/// condition (active run, busy in-process database lock, or interrupted query).
const DEFERRED_RETRY_DELAY: Duration = Duration::from_millis(150);

/// Maximum number of retries for a DuckDB open error on the same file stamp
/// before giving up and letting the window go idle.
const MAX_OPEN_RETRIES: u8 = 3;

/// Base backoff for retrying a DuckDB open error on the same file stamp.
const OPEN_RETRY_BASE: Duration = Duration::from_millis(250);

/// One row of a trained linear model's parameter table.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelParameter {
    /// Target class for classifiers, or `None` for regression.
    pub class: Option<String>,
    /// Feature column name, or `None` for class/model-level terms (`intercept`, `log_prior`).
    pub feature: Option<String>,
    /// Parameter name (`intercept`, `coefficient`, `log_prior`, `mean`, `variance`, …).
    pub parameter: String,
    /// Fitted numeric value.
    pub value: f64,
}

/// Summary of what a trained linear model table holds.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSummary {
    /// Raw algorithm identifier (`linear_regression`, `logistic_regression`,
    /// `naive_bayes`, `softmax_regression`, `linear_svm`, …).
    pub algorithm: String,
    /// Predicted target column name.
    pub target: String,
    /// DuckDB storage type of the target column.
    pub target_type: String,
    /// Training library name (`stats_duck`, `duckdb`, `scikit-learn`, …).
    pub library: String,
    /// Exact library version recorded on the model table.
    pub library_version: String,
    /// Up to [`MAX_DISPLAY_LABELS`] distinct non-null class labels.
    pub classes: Vec<String>,
    /// Exact count of distinct non-null class labels in the model table, or
    /// `None` when read from a capped preview page.
    pub total_classes: Option<usize>,
    /// Up to [`MAX_DISPLAY_LABELS`] distinct non-null feature names.
    pub features: Vec<String>,
    /// Exact count of distinct non-null feature names in the model table, or
    /// `None` when read from a capped preview page.
    pub total_features: Option<usize>,
    /// Up to [`MAX_DISPLAY_PARAMETERS`] fitted parameter rows.
    pub parameters: Vec<ModelParameter>,
    /// Exact parameter row count in the model table, or `None` when read from a
    /// preview page that reached [`crate::data_grid::PREVIEW_ROWS`] and may be
    /// truncated.
    pub total_parameters: Option<usize>,
    /// `true` when read from a grid preview page that reached the preview row
    /// cap, so class, feature, and parameter lists may be incomplete until Run.
    pub partial_preview: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum ReadOutcome {
    Ready(Option<Arc<ModelSummary>>),
    Deferred,
    OpenFailed,
}

/// The settings a connection to a Protocol's database reads under: it reaches no file, no network
/// and no extension beyond those built in, and a statement cannot turn any of them back on.
pub(crate) const READ_ONLY_SETTINGS: &str = "SET autoinstall_known_extensions = false; \
     SET autoload_known_extensions = false; \
     SET enable_external_access = false; \
     SET lock_configuration = true;";

/// Watchdog interrupting a running DuckDB query on `conn` as soon as `stop`
/// flips or `deadline` elapses, keeping `ProtocolDbGate::begin_run_guard`
/// responsive when Run starts during a slow read.
pub(crate) struct QueryWatchdog {
    done: Arc<(Mutex<bool>, Condvar)>,
    interrupted: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl QueryWatchdog {
    pub(crate) fn start(conn: &Connection, stop: PreviewStop, deadline: Duration) -> Self {
        let interrupt = conn.interrupt_handle();
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let interrupted = Arc::new(AtomicBool::new(false));
        let done_bg = Arc::clone(&done);
        let interrupted_bg = Arc::clone(&interrupted);
        let started = Instant::now();
        let handle = std::thread::Builder::new()
            .name("brightfield-model-summary-watch".to_string())
            .spawn(move || {
                let (lock, cvar) = &*done_bg;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*guard {
                    if stop.is_stopped() || started.elapsed() >= deadline {
                        interrupted_bg.store(true, Ordering::SeqCst);
                        interrupt.interrupt();
                        let (g, _) = cvar
                            .wait_timeout(guard, Duration::from_millis(20))
                            .unwrap_or_else(|e| e.into_inner());
                        guard = g;
                        continue;
                    }
                    let remaining = deadline.saturating_sub(started.elapsed());
                    let step = remaining.min(Duration::from_millis(20));
                    let (g, _) = cvar
                        .wait_timeout(guard, step)
                        .unwrap_or_else(|e| e.into_inner());
                    guard = g;
                }
            })
            .ok();
        Self {
            done,
            interrupted,
            handle,
        }
    }

    pub(crate) fn was_interrupted(&self) -> bool {
        self.interrupted.load(Ordering::SeqCst)
    }
}

impl Drop for QueryWatchdog {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.done;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        *guard = true;
        cvar.notify_all();
        drop(guard);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl ModelSummary {
    /// Human-readable name for [`Self::algorithm`].
    #[must_use]
    pub fn algorithm_label(&self) -> &str {
        match self.algorithm.as_str() {
            "linear_regression" => "Linear regression",
            "logistic_regression" => "Logistic regression",
            "naive_bayes" => "Naive Bayes",
            "softmax_regression" => "Softmax regression",
            "linear_svm" => "Linear SVM",
            other => other,
        }
    }

    /// Format a parameter's numeric value for compact read-only display.
    #[must_use]
    pub fn format_value(value: f64) -> String {
        if !value.is_finite() {
            return value.to_string();
        }
        let abs = value.abs();
        if abs == 0.0 {
            "0".to_string()
        } else if !(1e-3..1e6).contains(&abs) {
            format!("{value:.3e}")
        } else {
            let formatted = format!("{value:.4}");
            let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
            if trimmed == "-0" {
                "0".to_string()
            } else {
                trimmed.to_string()
            }
        }
    }

    /// Parse a [`ModelSummary`] from an in-memory [`GridPage`] when its columns
    /// match the 9-column trained-model layout and its rows name one algorithm,
    /// target, library, and library version.
    ///
    /// When `page.rows.len()` reaches [`crate::data_grid::PREVIEW_ROWS`], the
    /// preview page may be truncated, so `partial_preview` is set to `true` and
    /// `total_parameters`, `total_classes`, and `total_features` are `None`.
    #[must_use]
    pub fn from_grid_page(page: &GridPage) -> Option<Self> {
        let names: Vec<String> = page.columns.iter().map(|c| c.name.clone()).collect();
        if !is_model_table_columns(&names) || page.rows.is_empty() {
            return None;
        }
        let col_idx = |wanted: &str| {
            names
                .iter()
                .position(|name| name.eq_ignore_ascii_case(wanted))
        };
        let i_alg = col_idx("algorithm")?;
        let i_target = col_idx("target")?;
        let i_target_type = col_idx("target_type")?;
        let i_class = col_idx("class")?;
        let i_feature = col_idx("feature")?;
        let i_param = col_idx("parameter")?;
        let i_value = col_idx("value")?;
        let i_lib = col_idx("library")?;
        let i_lib_ver = col_idx("library_version")?;

        let cell_opt = |row: &[crate::data_grid::CellText], idx: usize| -> Option<String> {
            let cell = row.get(idx)?;
            if cell.ink == CellInk::Muted && cell.text == "NULL" {
                None
            } else {
                Some(cell.exact.clone().unwrap_or_else(|| cell.text.clone()))
            }
        };

        let mut rows = Vec::with_capacity(page.rows.len().min(MAX_DISPLAY_PARAMETERS));
        let mut header: Option<(String, String, String, String, String)> = None;
        for row in page.rows.iter().take(MAX_DISPLAY_PARAMETERS) {
            let alg = cell_opt(row, i_alg)?;
            let target = cell_opt(row, i_target)?;
            let target_type = cell_opt(row, i_target_type).unwrap_or_default();
            let lib = cell_opt(row, i_lib)?;
            let lib_ver = cell_opt(row, i_lib_ver)?;
            match &header {
                None => header = Some((alg, target, target_type, lib, lib_ver)),
                Some((a, t, tt, l, lv))
                    if a == &alg
                        && t == &target
                        && tt == &target_type
                        && l == &lib
                        && lv == &lib_ver => {}
                Some(_) => return None,
            }
            let param = cell_opt(row, i_param)?;
            let value_text = cell_opt(row, i_value)?;
            let value: f64 = value_text.trim().parse().ok()?;
            rows.push(ModelParameter {
                class: cell_opt(row, i_class),
                feature: cell_opt(row, i_feature),
                parameter: param,
                value,
            });
        }
        let (algorithm, target, target_type, library, library_version) = header?;
        let preview_cap = usize::try_from(crate::data_grid::PREVIEW_ROWS).unwrap_or(128);
        let partial_preview = page.rows.len() >= preview_cap;
        let total_parameters = (!partial_preview).then_some(page.rows.len());
        let (all_classes, all_features) = distinct_from_parameters(&rows);
        let total_classes = (!partial_preview).then_some(all_classes.len());
        let total_features = (!partial_preview).then_some(all_features.len());
        let classes = all_classes.into_iter().take(MAX_DISPLAY_LABELS).collect();
        let features = all_features.into_iter().take(MAX_DISPLAY_LABELS).collect();
        Some(ModelSummary {
            algorithm,
            target,
            target_type,
            library,
            library_version,
            classes,
            total_classes,
            features,
            total_features,
            parameters: rows,
            total_parameters,
            partial_preview,
        })
    }

    /// Read a [`ModelSummary`] read-only from `table` in the DuckDB database at
    /// `db_path`, hardening the connection against external access and
    /// extension loading before running any query. Class and feature lists are
    /// bounded to [`MAX_DISPLAY_LABELS`] with exact totals, and the displayed
    /// parameter list is capped at [`MAX_DISPLAY_PARAMETERS`].
    #[must_use]
    pub fn read_from_duckdb(db_path: &Path, table: &str) -> Option<Self> {
        match read_from_duckdb_outcome(db_path, table, &PreviewStop::default()) {
            ReadOutcome::Ready(summary) => summary.map(|s| (*s).clone()),
            ReadOutcome::Deferred | ReadOutcome::OpenFailed => None,
        }
    }
}

fn read_from_duckdb_outcome(db_path: &Path, table: &str, stop: &PreviewStop) -> ReadOutcome {
    if !db_path.is_file() || table.trim().is_empty() {
        return ReadOutcome::Ready(None);
    }
    if stop.is_stopped() {
        return ReadOutcome::Deferred;
    }
    let Ok(config) = Config::default().access_mode(AccessMode::ReadOnly) else {
        return ReadOutcome::OpenFailed;
    };
    let Ok(conn) = Connection::open_with_flags(db_path, config) else {
        return ReadOutcome::OpenFailed;
    };
    if stop.is_stopped() {
        return ReadOutcome::Deferred;
    }
    let watchdog = QueryWatchdog::start(&conn, stop.clone(), READ_DEADLINE);
    if conn.execute_batch(READ_ONLY_SETTINGS).is_err() {
        return if stop.is_stopped() || watchdog.was_interrupted() {
            ReadOutcome::Deferred
        } else {
            ReadOutcome::Ready(None)
        };
    }
    let summary = query_model_summary(&conn, table, stop);
    if stop.is_stopped() || watchdog.was_interrupted() {
        return ReadOutcome::Deferred;
    }
    ReadOutcome::Ready(summary.map(Arc::new))
}

fn query_model_summary(conn: &Connection, table: &str, stop: &PreviewStop) -> Option<ModelSummary> {
    let quoted = quote_table_ref(table);
    if stop.is_stopped() {
        return None;
    }

    let mut describe = conn
        .prepare(&format!("DESCRIBE SELECT * FROM {quoted}"))
        .ok()?;
    let col_names: Vec<String> = describe
        .query_map([], |row| row.get::<_, String>(0))
        .ok()?
        .filter_map(Result::ok)
        .collect();
    if !is_model_table_columns(&col_names) || stop.is_stopped() {
        return None;
    }

    // Validate whole-table single-model identity (including target_type and
    // non-null metadata) before sampling parameters, so mixed/appended models
    // suppress the summary even when a second model begins past row 200.
    struct ModelIdentityRow {
        total: i64,
        n_alg: i64,
        n_target: i64,
        n_target_type: i64,
        n_lib: i64,
        n_lib_ver: i64,
        nn_alg: i64,
        nn_target: i64,
        nn_lib: i64,
        nn_lib_ver: i64,
        algorithm: Option<String>,
        target: Option<String>,
        target_type: Option<String>,
        library: Option<String>,
        library_version: Option<String>,
    }
    let identity = conn
        .query_row(
            &format!(
                "SELECT \
                    count(*), \
                    count(DISTINCT CAST(algorithm AS VARCHAR)), \
                    count(DISTINCT CAST(target AS VARCHAR)), \
                    count(DISTINCT COALESCE(CAST(target_type AS VARCHAR), '')), \
                    count(DISTINCT CAST(library AS VARCHAR)), \
                    count(DISTINCT CAST(library_version AS VARCHAR)), \
                    count(algorithm), \
                    count(target), \
                    count(library), \
                    count(library_version), \
                    min(CAST(algorithm AS VARCHAR)), \
                    min(CAST(target AS VARCHAR)), \
                    min(COALESCE(CAST(target_type AS VARCHAR), '')), \
                    min(CAST(library AS VARCHAR)), \
                    min(CAST(library_version AS VARCHAR)) \
                 FROM {quoted}"
            ),
            [],
            |r| {
                Ok(ModelIdentityRow {
                    total: r.get(0)?,
                    n_alg: r.get(1)?,
                    n_target: r.get(2)?,
                    n_target_type: r.get(3)?,
                    n_lib: r.get(4)?,
                    n_lib_ver: r.get(5)?,
                    nn_alg: r.get(6)?,
                    nn_target: r.get(7)?,
                    nn_lib: r.get(8)?,
                    nn_lib_ver: r.get(9)?,
                    algorithm: r.get(10)?,
                    target: r.get(11)?,
                    target_type: r.get(12)?,
                    library: r.get(13)?,
                    library_version: r.get(14)?,
                })
            },
        )
        .ok()?;
    let total = identity.total;
    if total <= 0
        || identity.n_alg != 1
        || identity.n_target != 1
        || identity.n_target_type != 1
        || identity.n_lib != 1
        || identity.n_lib_ver != 1
        || identity.nn_alg != total
        || identity.nn_target != total
        || identity.nn_lib != total
        || identity.nn_lib_ver != total
        || stop.is_stopped()
    {
        return None;
    }
    let algorithm = identity.algorithm?;
    let target = identity.target?;
    let target_type = identity.target_type.unwrap_or_default();
    let library = identity.library?;
    let library_version = identity.library_version?;

    let (classes, total_classes) = distinct_non_null_strings(conn, &quoted, "class")?;
    if stop.is_stopped() {
        return None;
    }
    let (features, total_features) = distinct_non_null_strings(conn, &quoted, "feature")?;
    if stop.is_stopped() {
        return None;
    }

    let mut stmt = conn
        .prepare(&format!(
            "SELECT CAST(class AS VARCHAR), CAST(feature AS VARCHAR), \
                    CAST(parameter AS VARCHAR), CAST(value AS DOUBLE) \
             FROM {quoted} \
             LIMIT {MAX_DISPLAY_PARAMETERS}"
        ))
        .ok()?;
    let mut parameters = Vec::new();
    let iter = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<f64>>(3)?,
            ))
        })
        .ok()?;
    for item in iter {
        let (class, feature, param, value) = item.ok()?;
        let param = param?;
        let value = value?;
        parameters.push(ModelParameter {
            class,
            feature,
            parameter: param,
            value,
        });
    }
    let total_parameters = Some(usize::try_from(total).unwrap_or(parameters.len()));
    Some(ModelSummary {
        algorithm,
        target,
        target_type,
        library,
        library_version,
        classes,
        total_classes: Some(total_classes),
        features,
        total_features: Some(total_features),
        parameters,
        total_parameters,
        partial_preview: false,
    })
}

fn distinct_non_null_strings(
    conn: &Connection,
    quoted_table: &str,
    column: &str,
) -> Option<(Vec<String>, usize)> {
    let count: i64 = conn
        .query_row(
            &format!(
                "SELECT count(DISTINCT CAST({column} AS VARCHAR)) \
                 FROM {quoted_table} \
                 WHERE {column} IS NOT NULL"
            ),
            [],
            |r| r.get(0),
        )
        .ok()?;
    let total = usize::try_from(count).unwrap_or(0);
    if total == 0 {
        return Some((Vec::new(), 0));
    }
    let mut stmt = conn
        .prepare(&format!(
            "SELECT DISTINCT CAST({column} AS VARCHAR) \
             FROM {quoted_table} \
             WHERE {column} IS NOT NULL \
             ORDER BY 1 \
             LIMIT {MAX_DISPLAY_LABELS}"
        ))
        .ok()?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some((rows, total))
}

fn distinct_from_parameters(parameters: &[ModelParameter]) -> (Vec<String>, Vec<String>) {
    let mut classes_seen = BTreeSet::new();
    let mut classes = Vec::new();
    let mut features_seen = BTreeSet::new();
    let mut features = Vec::new();
    for p in parameters {
        if let Some(c) = &p.class {
            if classes_seen.insert(c.clone()) {
                classes.push(c.clone());
            }
        }
        if let Some(f) = &p.feature {
            if features_seen.insert(f.clone()) {
                features.push(f.clone());
            }
        }
    }
    (classes, features)
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn quote_table_ref(table: &str) -> String {
    table
        .split('.')
        .map(quote_ident)
        .collect::<Vec<_>>()
        .join(".")
}

/// Cache key for [`ModelSummaryCache`]: database path, main + WAL file
/// metadata stamps, and table name, avoiding repeated DuckDB reads on steady frames.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CacheKey {
    db_path: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    wal_stamp: Option<(SystemTime, u64)>,
    table: String,
}

fn wal_path_for(db_path: &Path) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(".wal");
    PathBuf::from(os)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DbPathCache {
    protocol_dir: PathBuf,
    manifest_stamp: Option<(SystemTime, u64)>,
    db_path: Option<PathBuf>,
}

struct InFlightRead {
    key: CacheKey,
    stop: PreviewStop,
    rx: mpsc::Receiver<ReadOutcome>,
}

impl Drop for InFlightRead {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

struct RetryState {
    key: CacheKey,
    until: Instant,
    open_attempts: u8,
}

/// One-entry cache mapping `(protocol_dir, manifest_stamp) -> db_path` and
/// `(db_path, mtime, len, wal_stamp, table) -> Option<Arc<ModelSummary>>`,
/// running interruptible DuckDB reads on a background worker coordinated with
/// [`ProtocolDbGate`] so cache misses stay off the UI thread and yield promptly
/// to Protocol runs.
#[derive(Default)]
pub struct ModelSummaryCache {
    db_cache: Option<DbPathCache>,
    entry: Option<(CacheKey, Option<Arc<ModelSummary>>)>,
    in_flight: Option<InFlightRead>,
    retry: Option<RetryState>,
}

impl std::fmt::Debug for ModelSummaryCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelSummaryCache")
            .field("db_cache", &self.db_cache)
            .field("entry", &self.entry)
            .field("in_flight", &self.in_flight.as_ref().map(|r| &r.key))
            .finish()
    }
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl ModelSummaryCache {
    /// Drop any cached entry and interrupt any in-flight background read (on
    /// document swap, Save, trust change, or Run start/completion).
    pub fn clear(&mut self) {
        self.db_cache = None;
        self.entry = None;
        self.in_flight = None;
        self.retry = None;
    }

    fn resolve_db_path(&mut self, dir: &Path) -> Option<PathBuf> {
        let manifest_stamp = file_stamp(&dir.join(arc::spec::MANIFEST_FILENAME));
        if let Some(cached) = &self.db_cache {
            if cached.protocol_dir == dir && cached.manifest_stamp == manifest_stamp {
                return cached.db_path.clone();
            }
        }
        let db_path = arc::spec::protocol_db_path(dir).ok();
        self.db_cache = Some(DbPathCache {
            protocol_dir: dir.to_path_buf(),
            manifest_stamp,
            db_path: db_path.clone(),
        });
        db_path
    }

    /// Return the cached [`ModelSummary`] for `table` in the Protocol folder
    /// `dir`, or poll/start an interruptible background read on a cache miss so
    /// steady frames and cache misses keep DuckDB I/O off the UI thread.
    /// Short-lived deferrals (active run, busy lock, interrupted query) retry
    /// after `DEFERRED_RETRY_DELAY`; repeated open failures back off and then
    /// settle on `None` for the current file stamp so corrupt files go idle.
    pub fn poll_or_start_in(
        &mut self,
        dir: &Path,
        table: &str,
        ctx: &egui::Context,
    ) -> Option<ModelSummary> {
        let db_path = self.resolve_db_path(dir)?;
        if !db_path.is_file() {
            return None;
        }
        let stamp = file_stamp(&db_path);
        let wal_stamp = file_stamp(&wal_path_for(&db_path));
        let key = CacheKey {
            db_path: db_path.clone(),
            stamp,
            wal_stamp,
            table: table.to_string(),
        };
        if let Some((cached_key, cached_val)) = &self.entry {
            if cached_key == &key {
                return cached_val.as_deref().cloned();
            }
        }
        if let Some(in_flight) = &self.in_flight {
            if in_flight.key == key {
                match in_flight.rx.try_recv() {
                    Ok(ReadOutcome::Ready(value)) => {
                        self.in_flight = None;
                        self.retry = None;
                        self.entry = Some((key, value.clone()));
                        return value.as_deref().cloned();
                    }
                    Ok(ReadOutcome::Deferred) => {
                        self.in_flight = None;
                        self.retry = Some(RetryState {
                            key,
                            until: Instant::now() + DEFERRED_RETRY_DELAY,
                            open_attempts: 0,
                        });
                        ctx.request_repaint_after(DEFERRED_RETRY_DELAY);
                        return None;
                    }
                    Ok(ReadOutcome::OpenFailed) => {
                        self.in_flight = None;
                        let prev_attempts = self
                            .retry
                            .as_ref()
                            .filter(|r| r.key == key)
                            .map_or(0, |r| r.open_attempts);
                        let attempts = prev_attempts.saturating_add(1);
                        if attempts >= MAX_OPEN_RETRIES {
                            self.retry = None;
                            self.entry = Some((key, None));
                        } else {
                            let delay = OPEN_RETRY_BASE * (1_u32 << (attempts - 1));
                            self.retry = Some(RetryState {
                                key,
                                until: Instant::now() + delay,
                                open_attempts: attempts,
                            });
                            ctx.request_repaint_after(delay);
                        }
                        return None;
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(16));
                        return None;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.in_flight = None;
                        return None;
                    }
                }
            }
        }
        let open_attempts = if let Some(retry) = &self.retry {
            if retry.key == key {
                let now = Instant::now();
                if now < retry.until {
                    ctx.request_repaint_after(retry.until - now);
                    return None;
                }
                retry.open_attempts
            } else {
                self.retry = None;
                0
            }
        } else {
            0
        };
        if open_attempts > 0 {
            self.retry = Some(RetryState {
                key: key.clone(),
                until: Instant::now(),
                open_attempts,
            });
        } else {
            self.retry = None;
        }
        let (tx, rx) = mpsc::channel();
        let stop = PreviewStop::default();
        let worker_stop = stop.clone();
        let dir_owned = dir.to_path_buf();
        let db_owned = db_path;
        let table_owned = table.to_string();
        let ctx_owned = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("brightfield-model-summary".to_string())
            .spawn(move || {
                let gate = ProtocolDbGate::for_db(&db_owned);
                let _stop_guard = gate.register_stop_guard(&worker_stop);
                let _attach_guard = gate.lock_attach();
                let outcome = if gate.is_run_active() || worker_stop.is_stopped() {
                    ReadOutcome::Deferred
                } else if let Some(_lock) = crate::own_files::try_protocol_database_lock(&dir_owned)
                {
                    read_from_duckdb_outcome(&db_owned, &table_owned, &worker_stop)
                } else {
                    ReadOutcome::Deferred
                };
                let _ = tx.send(outcome);
                ctx_owned.request_repaint();
            });
        if spawned.is_ok() {
            self.in_flight = Some(InFlightRead { key, stop, rx });
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        None
    }

    /// Whether a background model summary read is currently in flight.
    #[must_use]
    pub fn is_loading(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Look up or read [`ModelSummary`] synchronously from `db_path` in tests.
    #[cfg(test)]
    pub fn get_or_read(&mut self, db_path: &Path, table: &str) -> Option<ModelSummary> {
        let stamp = file_stamp(db_path);
        let wal_stamp = file_stamp(&wal_path_for(db_path));
        let key = CacheKey {
            db_path: db_path.to_path_buf(),
            stamp,
            wal_stamp,
            table: table.to_string(),
        };
        if let Some((cached_key, cached_val)) = &self.entry {
            if cached_key == &key {
                return cached_val.as_deref().cloned();
            }
        }
        let value = ModelSummary::read_from_duckdb(db_path, table).map(Arc::new);
        self.entry = Some((key, value.clone()));
        value.as_deref().cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_grid::{CellText, GridColumn};

    fn model_columns() -> Vec<GridColumn> {
        let col = |name: &str| GridColumn {
            name: name.to_string(),
            numeric: name == "value",
            unit: None,
            storage: None,
        };
        vec![
            col("algorithm"),
            col("target"),
            col("target_type"),
            col("class"),
            col("feature"),
            col("parameter"),
            col("value"),
            col("library"),
            col("library_version"),
        ]
    }

    fn null_cell() -> CellText {
        CellText {
            text: "NULL".to_string(),
            ink: CellInk::Muted,
            exact: None,
            invalid: false,
        }
    }

    #[test]
    fn parses_linear_regression_and_classifier_summaries_from_grid_page() {
        let page = GridPage {
            window: 0..2,
            columns: model_columns(),
            rows: vec![
                vec![
                    CellText::primary("linear_regression"),
                    CellText::primary("price"),
                    CellText::primary("DOUBLE"),
                    null_cell(),
                    null_cell(),
                    CellText::primary("intercept"),
                    CellText::primary("1.5"),
                    CellText::primary("stats_duck"),
                    CellText::primary("v0.9.1"),
                ],
                vec![
                    CellText::primary("linear_regression"),
                    CellText::primary("price"),
                    CellText::primary("DOUBLE"),
                    null_cell(),
                    CellText::primary("rooms"),
                    CellText::primary("coefficient"),
                    CellText::primary("2.25"),
                    CellText::primary("stats_duck"),
                    CellText::primary("v0.9.1"),
                ],
            ],
        };
        let summary = ModelSummary::from_grid_page(&page).expect("parses model page");
        assert_eq!(summary.algorithm_label(), "Linear regression");
        assert_eq!(summary.target, "price");
        assert_eq!(summary.target_type, "DOUBLE");
        assert_eq!(summary.library, "stats_duck");
        assert_eq!(summary.library_version, "v0.9.1");
        assert!(summary.classes.is_empty());
        assert_eq!(summary.total_classes, Some(0));
        assert_eq!(summary.features, vec!["rooms"]);
        assert_eq!(summary.total_features, Some(1));
        assert_eq!(summary.parameters.len(), 2);
        assert_eq!(summary.total_parameters, Some(2));
        assert!(!summary.partial_preview);
    }

    #[test]
    fn marks_preview_page_at_cap_as_partial_with_unknown_total() {
        let cap = usize::try_from(crate::data_grid::PREVIEW_ROWS).expect("preview rows fits usize");
        let rows: Vec<Vec<CellText>> = (0..cap)
            .map(|i| {
                vec![
                    CellText::primary("naive_bayes"),
                    CellText::primary("species"),
                    CellText::primary("VARCHAR"),
                    CellText::primary(format!("c{}", i / 32)),
                    CellText::primary(format!("f{i}")),
                    CellText::primary("mean"),
                    CellText::primary(format!("{i}.5")),
                    CellText::primary("duckdb"),
                    CellText::primary("v2.0.1"),
                ]
            })
            .collect();
        let page = GridPage {
            window: 0..cap as u64,
            columns: model_columns(),
            rows,
        };
        let summary = ModelSummary::from_grid_page(&page).expect("parses capped preview");
        assert!(summary.partial_preview, "capped preview must mark partial");
        assert_eq!(
            summary.total_parameters, None,
            "capped preview must not report page length as full total"
        );
        assert_eq!(summary.total_classes, None);
        assert_eq!(summary.total_features, None);
        assert_eq!(summary.features.len(), MAX_DISPLAY_LABELS);
        assert_eq!(summary.parameters.len(), cap);
    }

    #[test]
    fn reads_trained_model_from_duckdb_and_ignores_plain_tables() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("work.duckdb");
        {
            let conn = Connection::open(&db).expect("open db");
            conn.execute_batch(
                "CREATE TABLE plain AS SELECT 1 AS id, 'a' AS label;
                 CREATE TABLE iris_model AS SELECT * FROM (VALUES
                   ('naive_bayes', 'species', 'VARCHAR', 'setosa', NULL, 'log_prior', -0.6931, 'duckdb', 'v2.0.1'),
                   ('naive_bayes', 'species', 'VARCHAR', 'setosa', 'petal_len', 'mean', 1.46, 'duckdb', 'v2.0.1'),
                   ('naive_bayes', 'species', 'VARCHAR', 'versicolor', NULL, 'log_prior', -0.6931, 'duckdb', 'v2.0.1'),
                   ('naive_bayes', 'species', 'VARCHAR', 'versicolor', 'petal_len', 'mean', 4.26, 'duckdb', 'v2.0.1')
                 ) t(algorithm, target, target_type, class, feature, parameter, value, library, library_version);",
            )
            .expect("seed db");
        }
        let mut cache = ModelSummaryCache::default();
        assert!(cache.get_or_read(&db, "plain").is_none());
        let summary = cache.get_or_read(&db, "iris_model").expect("reads model");
        assert_eq!(summary.algorithm_label(), "Naive Bayes");
        assert_eq!(summary.classes, vec!["setosa", "versicolor"]);
        assert_eq!(summary.total_classes, Some(2));
        assert_eq!(summary.features, vec!["petal_len"]);
        assert_eq!(summary.total_features, Some(1));
        assert_eq!(summary.parameters.len(), 4);
        assert_eq!(summary.total_parameters, Some(4));
        assert!(!summary.partial_preview);
    }

    #[test]
    fn reads_all_classes_and_bounded_features_with_exact_counts_beyond_parameter_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("wide.duckdb");
        {
            let conn = Connection::open(&db).expect("open db");
            conn.execute_batch(
                "CREATE TABLE wide_model (
                    algorithm VARCHAR,
                    target VARCHAR,
                    target_type VARCHAR,
                    class VARCHAR,
                    feature VARCHAR,
                    parameter VARCHAR,
                    value DOUBLE,
                    library VARCHAR,
                    library_version VARCHAR
                );",
            )
            .expect("create table");
            let mut stmt = conn
                .prepare("INSERT INTO wide_model VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")
                .expect("prepare insert");
            for c in 0..5 {
                let class = format!("c{c}");
                stmt.execute(duckdb::params![
                    "naive_bayes",
                    "species",
                    "VARCHAR",
                    &class,
                    Option::<String>::None,
                    "log_prior",
                    -1.6094_f64,
                    "duckdb",
                    "v2.0.1",
                ])
                .expect("insert prior");
                for f in 0..50 {
                    let feature = format!("f{f:02}");
                    for param in ["mean", "variance"] {
                        stmt.execute(duckdb::params![
                            "naive_bayes",
                            "species",
                            "VARCHAR",
                            &class,
                            &feature,
                            param,
                            (c * 100 + f) as f64,
                            "duckdb",
                            "v2.0.1",
                        ])
                        .expect("insert feature param");
                    }
                }
            }
        }
        let mut cache = ModelSummaryCache::default();
        let summary = cache
            .get_or_read(&db, "wide_model")
            .expect("reads wide model");
        assert_eq!(
            summary.classes,
            vec!["c0", "c1", "c2", "c3", "c4"],
            "all five classes must be reported even when later classes start past row 200"
        );
        assert_eq!(summary.total_classes, Some(5));
        assert_eq!(summary.features.len(), MAX_DISPLAY_LABELS);
        assert_eq!(summary.total_features, Some(50));
        assert_eq!(summary.parameters.len(), MAX_DISPLAY_PARAMETERS);
        assert_eq!(summary.total_parameters, Some(505));
        assert!(!summary.partial_preview);
    }

    #[test]
    fn hardened_connection_refuses_nine_column_view_over_outside_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside_csv = dir.path().join("outside.csv");
        std::fs::write(
            &outside_csv,
            "algorithm,target,target_type,class,feature,parameter,value,library,library_version\n\
             linear_regression,y,DOUBLE,,,intercept,1.0,stats_duck,v0.9.0\n",
        )
        .expect("write outside csv");
        let db = dir.path().join("evil.duckdb");
        {
            let conn = Connection::open(&db).expect("open db");
            let escaped = outside_csv.to_string_lossy().replace('\'', "''");
            conn.execute_batch(&format!(
                "CREATE VIEW exfil_model AS SELECT * FROM read_csv_auto('{escaped}');"
            ))
            .expect("create view");
        }
        assert!(
            ModelSummary::read_from_duckdb(&db, "exfil_model").is_none(),
            "hardened connection must refuse external file reads inside a view"
        );
    }

    #[test]
    fn busy_database_lock_defers_and_retries_without_caching_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join(arc::spec::MANIFEST_FILENAME),
            "name: lock_test\ndb: work.duckdb\nsteps: []\n",
        )
        .expect("write manifest");
        let db = dir.path().join("work.duckdb");
        {
            let conn = Connection::open(&db).expect("open db");
            conn.execute_batch(
                "CREATE TABLE m AS SELECT * FROM (VALUES
                   ('linear_regression', 'y', 'DOUBLE', NULL, NULL, 'intercept', 1.5, 'stats_duck', 'v0.9.0')
                 ) t(algorithm, target, target_type, class, feature, parameter, value, library, library_version);",
            )
            .expect("seed db");
        }
        let ctx = egui::Context::default();
        let mut cache = ModelSummaryCache::default();

        let guard = crate::own_files::protocol_database_lock(dir.path());
        assert!(cache.poll_or_start_in(dir.path(), "m", &ctx).is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        while cache.is_loading() {
            assert!(
                Instant::now() < deadline,
                "deferred worker did not finish in time"
            );
            std::thread::sleep(Duration::from_millis(10));
            assert!(cache.poll_or_start_in(dir.path(), "m", &ctx).is_none());
        }
        drop(guard);

        let retry_deadline = Instant::now() + Duration::from_secs(5);
        let summary = loop {
            if let Some(s) = cache.poll_or_start_in(dir.path(), "m", &ctx) {
                break s;
            }
            assert!(
                Instant::now() < retry_deadline,
                "cache did not retry after lock release"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(summary.algorithm, "linear_regression");
        assert_eq!(summary.target, "y");
    }

    #[test]
    fn corrupt_database_stops_retrying_and_goes_idle_for_same_stamp() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join(arc::spec::MANIFEST_FILENAME),
            "name: corrupt_test\ndb: broken.duckdb\nsteps: []\n",
        )
        .expect("write manifest");
        std::fs::write(dir.path().join("broken.duckdb"), b"not a duckdb database")
            .expect("write corrupt db");
        let ctx = egui::Context::default();
        let mut cache = ModelSummaryCache::default();

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(cache.poll_or_start_in(dir.path(), "m", &ctx).is_none());
            if cache.entry.is_some() && !cache.is_loading() && cache.retry.is_none() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "corrupt database did not stop retrying within 5s"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
        // Further polls on the same file stamp must stay cached and spawn no worker.
        assert!(cache.poll_or_start_in(dir.path(), "m", &ctx).is_none());
        assert!(!cache.is_loading());
    }

    #[test]
    fn suppresses_summary_when_mixed_models_appear_past_parameter_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("mixed.duckdb");
        {
            let conn = Connection::open(&db).expect("open db");
            conn.execute_batch(
                "CREATE TABLE mixed_model (
                    algorithm VARCHAR,
                    target VARCHAR,
                    target_type VARCHAR,
                    class VARCHAR,
                    feature VARCHAR,
                    parameter VARCHAR,
                    value DOUBLE,
                    library VARCHAR,
                    library_version VARCHAR
                );",
            )
            .expect("create table");
            let mut stmt = conn
                .prepare("INSERT INTO mixed_model VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")
                .expect("prepare");
            for i in 0..(MAX_DISPLAY_PARAMETERS + 5) {
                let target_type = if i == MAX_DISPLAY_PARAMETERS + 4 {
                    "INTEGER"
                } else {
                    "DOUBLE"
                };
                stmt.execute(duckdb::params![
                    "linear_regression",
                    "y",
                    target_type,
                    Option::<String>::None,
                    format!("f{i}"),
                    "coefficient",
                    i as f64,
                    "stats_duck",
                    "v0.9.0",
                ])
                .expect("insert");
            }
        }
        assert!(
            ModelSummary::read_from_duckdb(&db, "mixed_model").is_none(),
            "mixed model identity past row 200 must suppress summary"
        );
    }
}

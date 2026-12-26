//! Asynchronous Join Profile and read-only diagnostic sub-grid worker.
//!
//! Computes exact [`JoinProfile`] metrics and read-only diagnostic sub-grid
//! [`GridPage`]s off the UI thread over a read-only Protocol database (with a
//! [`WarmPreview`] fallback for unrun Protocols), keyed by
//! `(dir, key_id, sql_hash, db_mtime, db_len)`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use arrow::array::RecordBatch;
use brightfield_engine::join_profile::{
    compute_join_profile_on_conn_stoppable, describe_query_columns,
    diagnostic_subgrid_query_for_tab, explain_join_error, JoinGridTab, JoinKind, JoinProfile,
    JoinProfileRequest, ProfileScope,
};
use brightfield_engine::{
    PreviewOp, PreviewRefusal, PreviewStop, WarmPreview, PREVIEW_FILE_LIMIT_BYTES,
};

use crate::data_grid::{page_of, GridColumn, GridPage, PreviewHooks, Shown};
use crate::typed_sql::TypedSource;

/// Default row cap for read-only diagnostic sub-grid pages.
pub const DEFAULT_SUBGRID_LIMIT: u64 = crate::data_grid::PREVIEW_ROWS;

/// Cache key for one join profile over a Protocol database.
///
/// Captures `dir`, `key_id`, deterministic `sql_hash` over the join request,
/// and Protocol DB `mtime` + `len` so edits to clauses, join kind, key
/// cleaning, or a fresh Protocol run invalidate cached results
/// (`cache_invalidates_when_sql_hash_or_db_mtime_changes`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JoinProfileCacheKey {
    pub dir: PathBuf,
    pub key_id: String,
    pub sql_hash: u64,
    pub db_mtime: Option<SystemTime>,
    pub db_len: Option<u64>,
}

impl JoinProfileCacheKey {
    /// Build a cache key for `req` against the Protocol database in `dir`.
    #[must_use]
    pub fn for_request(dir: &Path, key_id: impl Into<String>, req: &JoinProfileRequest) -> Self {
        let (db_mtime, db_len) = protocol_db_stat(dir);
        Self {
            dir: dir.to_path_buf(),
            key_id: key_id.into(),
            sql_hash: hash_join_request(req),
            db_mtime,
            db_len,
        }
    }

    /// Build a cache key with an explicit database file path (useful when a
    /// test opens a standalone DuckDB file outside `arc::spec::protocol_db_path`).
    #[must_use]
    pub fn for_db_path(
        dir: &Path,
        db_path: &Path,
        key_id: impl Into<String>,
        req: &JoinProfileRequest,
    ) -> Self {
        let (db_mtime, db_len) = file_stat(db_path);
        Self {
            dir: dir.to_path_buf(),
            key_id: key_id.into(),
            sql_hash: hash_join_request(req),
            db_mtime,
            db_len,
        }
    }
    /// Fold fallback source-file paths, modification times, and byte lengths
    /// into [`Self::sql_hash`] when no Protocol database exists yet
    /// (`db_len.is_none()`), so editing a raw CSV or Parquet file before the
    /// first run invalidates the cached profile
    /// (`cache_key_invalidates_when_unrun_fallback_source_file_changes`).
    #[must_use]
    pub(crate) fn with_fallback_sources(mut self, fallback: Option<&TypedSource>) -> Self {
        if self.db_len.is_some() {
            return self;
        }
        let Some(src) = fallback else {
            return self;
        };
        self.sql_hash = fold_fallback_source_hash(self.sql_hash, src);
        self
    }
}

/// Cache key for a read-only diagnostic sub-grid page.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SubGridCacheKey {
    pub profile_key: JoinProfileCacheKey,
    pub tab: JoinGridTab,
    pub limit: u64,
    /// Optional source-table `WHERE` predicate (for example a clicked key row
    /// in Columns 2 or 3) applied ahead of `limit`.
    pub filter_where: Option<String>,
}

const fn tab_rank(tab: JoinGridTab) -> u8 {
    match tab {
        JoinGridTab::All => 0,
        JoinGridTab::Matched => 1,
        JoinGridTab::LeftUnmatched => 2,
        JoinGridTab::RightUnmatched => 3,
        JoinGridTab::DuplicateKeys => 4,
    }
}

impl Ord for SubGridCacheKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.profile_key
            .cmp(&other.profile_key)
            .then_with(|| tab_rank(self.tab).cmp(&tab_rank(other.tab)))
            .then_with(|| self.limit.cmp(&other.limit))
            .then_with(|| self.filter_where.cmp(&other.filter_where))
    }
}

impl PartialOrd for SubGridCacheKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Completed event delivered by [`JoinProfileWorker::poll`].
#[derive(Debug, Clone)]
pub enum JoinProfileEvent {
    Profile {
        key: JoinProfileCacheKey,
        background: bool,
        result: Result<JoinProfile, String>,
    },
    SubGrid {
        key: SubGridCacheKey,
        result: Result<GridPage, String>,
    },
}

/// Deterministic FNV-1a 64-bit hash over the output-affecting fields of
/// [`JoinProfileRequest`]
/// (`cache_invalidates_when_sql_hash_or_db_mtime_changes`).
#[must_use]
pub fn hash_join_request(req: &JoinProfileRequest) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;

    struct Hasher(u64);
    impl Hasher {
        fn write_bytes(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.0 ^= u64::from(b);
                self.0 = self.0.wrapping_mul(PRIME);
            }
            self.0 ^= 0xff;
            self.0 = self.0.wrapping_mul(PRIME);
        }
        fn write_str(&mut self, s: &str) {
            self.write_bytes(s.as_bytes());
        }
        fn write_bool(&mut self, v: bool) {
            self.write_bytes(&[u8::from(v)]);
        }
        fn write_u64(&mut self, v: u64) {
            self.write_bytes(&v.to_le_bytes());
        }
    }

    let mut h = Hasher(OFFSET);
    h.write_str(&req.left_table);
    h.write_str(&req.right_table);
    h.write_str(req.kind.as_str());
    h.write_u64(req.clauses.len() as u64);
    for c in &req.clauses {
        h.write_str(&c.left_column);
        h.write_str(&c.right_column);
    }
    match &req.custom_condition {
        Some(cond) => {
            h.write_bool(true);
            h.write_str(cond);
        }
        None => h.write_bool(false),
    }
    let clean = &req.cleaning;
    h.write_bool(clean.normalise.trim_spaces);
    h.write_bool(clean.normalise.ignore_case);
    h.write_bool(clean.normalise.strip_accents);
    h.write_bool(clean.normalise.ignore_whitespace);
    h.write_u64(clean.left_mappings.len() as u64);
    for m in &clean.left_mappings {
        h.write_str(&m.column);
        h.write_str(&m.from);
        h.write_str(&m.to);
    }
    h.write_u64(clean.right_mappings.len() as u64);
    for m in &clean.right_mappings {
        h.write_str(&m.column);
        h.write_str(&m.from);
        h.write_str(&m.to);
    }
    h.write_u64(clean.left_exclude_values.len() as u64);
    for (col, vals) in &clean.left_exclude_values {
        h.write_str(col);
        h.write_u64(vals.len() as u64);
        for v in vals {
            h.write_str(v);
        }
    }
    h.write_u64(clean.right_exclude_values.len() as u64);
    for (col, vals) in &clean.right_exclude_values {
        h.write_str(col);
        h.write_u64(vals.len() as u64);
        for v in vals {
            h.write_str(v);
        }
    }
    h.write_bool(clean.left_exclude_nulls);
    h.write_bool(clean.right_exclude_nulls);
    h.write_u64(req.top_limit as u64);
    h.0
}

fn fold_fnv_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x0100_0000_01b3;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash ^= 0xff;
    hash.wrapping_mul(PRIME)
}

fn fold_path_stat(mut hash: u64, path: &Path) -> u64 {
    hash = fold_fnv_bytes(hash, path.to_string_lossy().as_bytes());
    let (mtime, len) = file_stat(path);
    let nanos = mtime
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0u128, |d| d.as_nanos());
    hash = fold_fnv_bytes(hash, &nanos.to_le_bytes());
    hash = fold_fnv_bytes(hash, &len.unwrap_or(0).to_le_bytes());
    hash
}

fn fold_fallback_source_hash(mut hash: u64, src: &TypedSource) -> u64 {
    hash = fold_path_stat(hash, &src.data);
    let mut roots: Vec<(&str, &Path)> = src
        .file_roots
        .iter()
        .map(|(name, p)| (name.as_str(), p.as_path()))
        .collect();
    roots.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(b.1)));
    for (name, path) in roots {
        hash = fold_fnv_bytes(hash, name.as_bytes());
        hash = fold_path_stat(hash, path);
    }
    for step in &src.steps {
        hash = fold_fnv_bytes(hash, step.name.as_bytes());
        hash = fold_fnv_bytes(hash, step.argument.as_bytes());
        if let Some(read_path) = extract_single_quoted_file_path(&step.argument) {
            let resolved = if read_path.is_absolute() {
                read_path
            } else {
                src.data
                    .parent()
                    .map_or(read_path.clone(), |p| p.join(&read_path))
            };
            if resolved.is_file() {
                hash = fold_path_stat(hash, &resolved);
            }
        }
    }
    hash
}

fn extract_single_quoted_file_path(sql: &str) -> Option<PathBuf> {
    let start = sql.find('\'')?;
    let rest = &sql[start + 1..];
    let end = rest.find('\'')?;
    let candidate = &rest[..end];
    if candidate.is_empty() {
        None
    } else {
        Some(PathBuf::from(candidate))
    }
}

fn file_stat(path: &Path) -> (Option<SystemTime>, Option<u64>) {
    match std::fs::metadata(path) {
        Ok(meta) => (meta.modified().ok(), Some(meta.len())),
        Err(_) => (None, None),
    }
}

fn protocol_db_stat(dir: &Path) -> (Option<SystemTime>, Option<u64>) {
    match arc::spec::protocol_db_path(dir) {
        Ok(db) if db.is_file() => file_stat(&db),
        _ => (None, None),
    }
}

/// Format a concise Spine warning mark from a computed [`JoinProfile`], or
/// `None` when the join has no unresolved row-multiplication or unmatched-row
/// warning.
#[must_use]
pub fn join_profile_warning_mark(profile: &JoinProfile) -> Option<String> {
    if !profile.has_warnings() {
        return None;
    }
    let mut parts = Vec::new();
    if profile.has_fanout_warning(profile.kind) {
        let extra = profile.extra_rows_for(profile.kind);
        parts.push(format!(
            "Row multiplication ({:.2}x, +{extra} extra {})",
            profile.matched_fanout_ratio,
            if extra == 1 { "row" } else { "rows" }
        ));
    }
    let unmatched = match profile.kind {
        JoinKind::Left | JoinKind::Inner | JoinKind::Semi => profile.left_unmatched_rows,
        JoinKind::Right => profile.right_unmatched_rows,
        JoinKind::Full => profile
            .left_unmatched_rows
            .saturating_add(profile.right_unmatched_rows),
        JoinKind::Anti | JoinKind::Cross => 0,
    };
    if unmatched > 0 {
        parts.push(format!(
            "{unmatched} unmatched {}",
            if unmatched == 1 { "row" } else { "rows" }
        ));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "Join quality warning: {}",
        parts.join(" \u{00b7} ")
    ))
}

fn attach_read_only_db(db_path: &Path) -> Result<duckdb::Connection, String> {
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    let escaped = db_path.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!(
        "ATTACH '{escaped}' AS __bf_ro (READ_ONLY); USE __bf_ro;"
    ))
    .map_err(|e| format!("{}: {e}", db_path.display()))?;
    Ok(conn)
}

fn is_numeric_duckdb_type(ty: &str) -> bool {
    let upper = ty.trim().to_ascii_uppercase();
    upper.starts_with("TINYINT")
        || upper.starts_with("SMALLINT")
        || upper.starts_with("INTEGER")
        || upper.starts_with("BIGINT")
        || upper.starts_with("HUGEINT")
        || upper.starts_with("UTINYINT")
        || upper.starts_with("USMALLINT")
        || upper.starts_with("UINTEGER")
        || upper.starts_with("UBIGINT")
        || upper.starts_with("FLOAT")
        || upper.starts_with("DOUBLE")
        || upper.starts_with("DECIMAL")
        || upper.starts_with("NUMERIC")
        || upper.starts_with("INT")
}

/// Build the executable read-only sub-grid SQL for `(req, tab, limit)` with an
/// optional source-table `WHERE` predicate applied before `LIMIT`.
#[must_use]
pub fn build_subgrid_sql(
    req: &JoinProfileRequest,
    tab: JoinGridTab,
    limit: u64,
    filter_where: Option<&str>,
) -> Option<String> {
    let filter = filter_where.map(str::trim).filter(|s| !s.is_empty());
    if let Some(pred) = filter {
        let base = diagnostic_subgrid_query_for_tab(req, tab, 0)?;
        let limit_clause = if limit > 0 {
            format!(" LIMIT {limit}")
        } else {
            String::new()
        };
        Some(format!(
            "SELECT * FROM ({base}) AS __bf_sg WHERE ({pred}){limit_clause}"
        ))
    } else {
        diagnostic_subgrid_query_for_tab(req, tab, limit)
    }
}

/// Execute `diagnostic_subgrid_query(req, tab, limit)` read-only against
/// `db_path` and convert the resulting Arrow batches into a [`GridPage`].
///
/// # Errors
///
/// Returns an error if `tab` is not a read-only sub-grid for `req`, if
/// `db_path` cannot be opened read-only, or if DuckDB refuses the query.
pub fn query_subgrid_in_db(
    db_path: &Path,
    req: &JoinProfileRequest,
    tab: JoinGridTab,
    limit: u64,
) -> Result<GridPage, String> {
    let sql = build_subgrid_sql(req, tab, limit, None)
        .ok_or_else(|| "this tab does not use a read-only diagnostic sub-grid".to_string())?;
    let conn = attach_read_only_db(db_path)?;
    query_sql_page_on_conn(&conn, &sql).map_err(|err| explain_join_error(&conn, req, &err))
}

fn query_sql_page_on_conn(conn: &duckdb::Connection, sql: &str) -> Result<GridPage, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let batches: Vec<RecordBatch> = stmt.query_arrow([]).map_err(|e| e.to_string())?.collect();
    if !batches.is_empty() {
        return Ok(page_of(&batches, &Shown::new()));
    }
    let cols = describe_query_columns(conn, sql)?;
    let columns = cols
        .into_iter()
        .map(|(name, storage)| GridColumn {
            name,
            numeric: is_numeric_duckdb_type(&storage),
            unit: None,
            storage: Some(storage),
        })
        .collect();
    Ok(GridPage {
        window: 0..0,
        columns,
        rows: Vec::new(),
    })
}

struct ActiveJob {
    dir: PathBuf,
    stop: PreviewStop,
    interrupt: Option<Arc<duckdb::InterruptHandle>>,
}

struct ActiveJobGuard {
    slot: Arc<Mutex<Option<ActiveJob>>>,
}

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        *self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

fn set_active_interrupt(
    slot: &Mutex<Option<ActiveJob>>,
    handle: Arc<duckdb::InterruptHandle>,
    stop: &PreviewStop,
) {
    {
        let mut guard = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(job) = guard.as_mut() {
            job.interrupt = Some(Arc::clone(&handle));
        }
    }
    if stop.is_stopped() {
        handle.interrupt();
    }
}

fn compute_profile_with_fallback(
    dir: &Path,
    db_override: Option<&Path>,
    req: &JoinProfileRequest,
    fallback: Option<&TypedSource>,
    hooks: &PreviewHooks,
    stop: &PreviewStop,
    active: &Mutex<Option<ActiveJob>>,
) -> Result<JoinProfile, String> {
    if stop.is_stopped() {
        return Err("join profile cancelled".to_string());
    }
    let db_path = db_override
        .map(Path::to_path_buf)
        .or_else(|| arc::spec::protocol_db_path(dir).ok());
    if let Some(db) = db_path.as_deref().filter(|p| p.is_file()) {
        if let Ok(conn) = attach_read_only_db(db) {
            set_active_interrupt(active, conn.interrupt_handle(), stop);
            match compute_join_profile_on_conn_stoppable(
                &conn,
                req,
                ProfileScope::VerifiedFullData,
                stop,
            ) {
                Ok(profile) => return Ok(profile),
                Err(err) if stop.is_stopped() || fallback.is_none() => return Err(err),
                Err(_) => {}
            }
        }
    }
    if stop.is_stopped() {
        return Err("join profile cancelled".to_string());
    }
    let Some(source) = fallback else {
        return Err("the Protocol database has not been run yet".to_string());
    };
    let tables = vec![req.left_table.clone(), req.right_table.clone()];
    let (root, upstream) = source.read_over(source.chain_reading(&tables));
    let exts = source.extensions_for_chain(&upstream, &[], None);
    let ensure_ctx = source.ensure_context();
    let warm_res = crate::extensions_ensure::run_inside_gate_with_ensure(
        hooks,
        &source.extensions.coordinator,
        &ensure_ctx,
        &exts,
        stop,
        &mut |_| {},
        |preview_exts| {
            WarmPreview::open_stoppable(
                &source.data,
                source.reader,
                &root,
                &upstream,
                PREVIEW_FILE_LIMIT_BYTES,
                stop,
                preview_exts,
            )
        },
    )
    .ok_or_else(|| "join profile preview stopped".to_string())?;
    let warm = warm_res.map_err(|e| e.to_string())?;
    hooks
        .read_inside_until(
            || stop.is_stopped(),
            || warm.compute_join_profile(req, stop),
        )
        .ok_or_else(|| "join profile preview stopped".to_string())?
        .map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
fn query_subgrid_with_fallback(
    dir: &Path,
    db_override: Option<&Path>,
    req: &JoinProfileRequest,
    tab: JoinGridTab,
    limit: u64,
    filter_where: Option<&str>,
    fallback: Option<&TypedSource>,
    hooks: &PreviewHooks,
    stop: &PreviewStop,
    active: &Mutex<Option<ActiveJob>>,
) -> Result<GridPage, String> {
    if stop.is_stopped() {
        return Err("sub-grid query cancelled".to_string());
    }
    let sql = build_subgrid_sql(req, tab, limit, filter_where)
        .ok_or_else(|| "this tab does not use a read-only diagnostic sub-grid".to_string())?;
    let db_path = db_override
        .map(Path::to_path_buf)
        .or_else(|| arc::spec::protocol_db_path(dir).ok());
    if let Some(db) = db_path.as_deref().filter(|p| p.is_file()) {
        if let Ok(conn) = attach_read_only_db(db) {
            set_active_interrupt(active, conn.interrupt_handle(), stop);
            match query_sql_page_on_conn(&conn, &sql) {
                Ok(page) => return Ok(page),
                Err(err) if stop.is_stopped() || fallback.is_none() => {
                    return Err(if stop.is_stopped() {
                        err
                    } else {
                        explain_join_error(&conn, req, &err)
                    });
                }
                Err(_) => {}
            }
        }
    }
    if stop.is_stopped() {
        return Err("sub-grid query cancelled".to_string());
    }
    let Some(source) = fallback else {
        return Err("the Protocol database has not been run yet".to_string());
    };
    let tables = vec![req.left_table.clone(), req.right_table.clone()];
    let (root, upstream) = source.read_over(source.chain_reading(&tables));
    let exts = source.extensions_for_chain(&upstream, &[], None);
    let ensure_ctx = source.ensure_context();
    let warm_res = crate::extensions_ensure::run_inside_gate_with_ensure(
        hooks,
        &source.extensions.coordinator,
        &ensure_ctx,
        &exts,
        stop,
        &mut |_| {},
        |preview_exts| {
            WarmPreview::open_stoppable(
                &source.data,
                source.reader,
                &root,
                &upstream,
                PREVIEW_FILE_LIMIT_BYTES,
                stop,
                preview_exts,
            )
        },
    )
    .ok_or_else(|| "sub-grid preview stopped".to_string())?;
    let mut warm = warm_res.map_err(|e| e.to_string())?;
    let ctas = format!("CREATE OR REPLACE TABLE \"__bf_subgrid\" AS {sql}");
    let op = PreviewOp::Model(ctas);
    let page = hooks
        .read_inside_until(
            || stop.is_stopped(),
            || {
                warm.read("__bf_subgrid", None, &op, limit.max(1), stop)
                    .map_err(|why| match why {
                        PreviewRefusal::Engine(raw) => warm.explain_join_error(req, &raw, stop),
                        other => other.to_string(),
                    })
            },
        )
        .ok_or_else(|| "sub-grid preview stopped".to_string())??;
    Ok(page_of(&page.batches, &Shown::new()))
}

enum WorkerAsk {
    Profile {
        seq: u64,
        background: bool,
        key: JoinProfileCacheKey,
        db_override: Option<PathBuf>,
        req: JoinProfileRequest,
        fallback: Option<Box<TypedSource>>,
        hooks: PreviewHooks,
        wake: Arc<dyn Fn() + Send + Sync>,
    },
    SubGrid {
        seq: u64,
        key: SubGridCacheKey,
        db_override: Option<PathBuf>,
        req: JoinProfileRequest,
        tab: JoinGridTab,
        limit: u64,
        fallback: Option<Box<TypedSource>>,
        hooks: PreviewHooks,
        wake: Arc<dyn Fn() + Send + Sync>,
    },
    /// Synchronously purge any queued asks targeting `dir` and confirm no
    /// read-only DuckDB connection to `dir` remains open before `arc run`
    /// acquires a write lock on the Protocol database.
    DrainDir { dir: PathBuf, done: Sender<()> },
}

enum WorkerReply {
    Profile {
        seq: u64,
        background: bool,
        key: JoinProfileCacheKey,
        result: Result<JoinProfile, String>,
    },
    SubGrid {
        seq: u64,
        key: SubGridCacheKey,
        result: Result<GridPage, String>,
    },
    /// Confirms a `DrainDir` barrier ran so the UI side clears any tracked
    /// in-flight state for `dir` even when triggered through a [`JoinProfileDrainHandle`].
    Drained { dir: PathBuf },
}

/// Lightweight, cloneable handle for draining and cancelling in-flight
/// [`JoinProfileWorker`] queries for a Protocol directory before an `arc`
/// subprocess opens the Protocol database for writing.
#[derive(Clone)]
pub struct JoinProfileDrainHandle {
    tx: Option<Sender<WorkerAsk>>,
    active: Arc<Mutex<Option<ActiveJob>>>,
}

impl std::fmt::Debug for JoinProfileDrainHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinProfileDrainHandle")
            .finish_non_exhaustive()
    }
}

impl JoinProfileDrainHandle {
    /// Cancel any in-flight query targeting `dir` (via [`PreviewStop`] and
    /// DuckDB's interrupt handle), drop queued queries for `dir`, and block
    /// until the worker closes its read-only connection.
    pub fn drain_dir(&self, dir: &Path) {
        {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(job) = guard.as_ref().filter(|j| j.dir == dir) {
                job.stop.stop();
                if let Some(handle) = &job.interrupt {
                    handle.interrupt();
                }
            }
        }
        if let Some(tx) = &self.tx {
            let (done_tx, done_rx) = channel();
            if tx
                .send(WorkerAsk::DrainDir {
                    dir: dir.to_path_buf(),
                    done: done_tx,
                })
                .is_ok()
            {
                let _ = done_rx.recv();
            }
        }
    }
}

/// Single latest-wins background worker for [`JoinProfile`] and read-only
/// diagnostic sub-grid queries.
pub struct JoinProfileWorker {
    tx: Option<Sender<WorkerAsk>>,
    rx: Receiver<WorkerReply>,
    active: Arc<Mutex<Option<ActiveJob>>>,
    handle: Option<std::thread::JoinHandle<()>>,
    profile_seq: u64,
    subgrid_seq: u64,
    in_flight_profile: Option<(u64, JoinProfileCacheKey)>,
    in_flight_subgrid: Option<(u64, SubGridCacheKey)>,
    in_flight_background: BTreeMap<JoinProfileCacheKey, u64>,
    profile_cache: BTreeMap<JoinProfileCacheKey, Result<JoinProfile, String>>,
    subgrid_cache: BTreeMap<SubGridCacheKey, Result<GridPage, String>>,
}

impl std::fmt::Debug for JoinProfileWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinProfileWorker")
            .field("profile_cache_len", &self.profile_cache.len())
            .field("subgrid_cache_len", &self.subgrid_cache.len())
            .field("in_flight_profile", &self.in_flight_profile.is_some())
            .field("in_flight_subgrid", &self.in_flight_subgrid.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for JoinProfileWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl JoinProfileWorker {
    /// Create a new background join-profile worker.
    #[must_use]
    pub fn new() -> Self {
        let (ask_tx, ask_rx) = channel::<WorkerAsk>();
        let (rep_tx, rep_rx) = channel::<WorkerReply>();
        let active: Arc<Mutex<Option<ActiveJob>>> = Arc::new(Mutex::new(None));
        let worker_active = Arc::clone(&active);
        let handle = std::thread::Builder::new()
            .name("join-profile-worker".to_string())
            .stack_size(crate::window::WORKER_STACK_BYTES)
            .spawn(move || worker_loop(ask_rx, rep_tx, worker_active))
            .ok();
        Self {
            tx: Some(ask_tx),
            rx: rep_rx,
            active,
            handle,
            profile_seq: 0,
            subgrid_seq: 0,
            in_flight_profile: None,
            in_flight_subgrid: None,
            in_flight_background: BTreeMap::new(),
            profile_cache: BTreeMap::new(),
            subgrid_cache: BTreeMap::new(),
        }
    }

    /// Cloneable handle that cancels and drains queries targeting a Protocol
    /// directory before an `arc` subprocess opens its database for writing.
    #[must_use]
    pub fn drain_handle(&self) -> JoinProfileDrainHandle {
        JoinProfileDrainHandle {
            tx: self.tx.clone(),
            active: Arc::clone(&self.active),
        }
    }

    /// Look up a cached [`JoinProfile`] for `key`.
    #[must_use]
    pub fn cached_profile(
        &self,
        key: &JoinProfileCacheKey,
    ) -> Option<&Result<JoinProfile, String>> {
        self.profile_cache.get(key)
    }

    /// Look up a cached read-only sub-grid [`GridPage`] for `key`.
    #[must_use]
    pub fn cached_subgrid(&self, key: &SubGridCacheKey) -> Option<&Result<GridPage, String>> {
        self.subgrid_cache.get(key)
    }

    /// Request a foreground (latest-wins) [`JoinProfile`] for `key`.
    ///
    /// Returns `Some(result)` immediately on a cache hit; otherwise dispatches
    /// the request asynchronously and returns `None`.
    pub(crate) fn request_profile(
        &mut self,
        key: JoinProfileCacheKey,
        req: JoinProfileRequest,
        fallback: Option<TypedSource>,
        hooks: PreviewHooks,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Result<JoinProfile, String>> {
        self.request_profile_with_db(key, None, req, fallback, hooks, wake)
    }

    /// Like [`Self::request_profile`], pointing at an explicit DuckDB file path.
    pub(crate) fn request_profile_with_db(
        &mut self,
        key: JoinProfileCacheKey,
        db_override: Option<PathBuf>,
        req: JoinProfileRequest,
        fallback: Option<TypedSource>,
        hooks: PreviewHooks,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Result<JoinProfile, String>> {
        if let Some(hit) = self.profile_cache.get(&key) {
            self.in_flight_profile = None;
            return Some(hit.clone());
        }
        if self
            .in_flight_profile
            .as_ref()
            .is_some_and(|(_, k)| k == &key)
        {
            return None;
        }
        self.profile_seq = self.profile_seq.wrapping_add(1);
        let seq = self.profile_seq;
        self.in_flight_profile = Some((seq, key.clone()));
        if let Some(tx) = &self.tx {
            let _ = tx.send(WorkerAsk::Profile {
                seq,
                background: false,
                key,
                db_override,
                req,
                fallback: fallback.map(Box::new),
                hooks,
                wake: Arc::new(wake),
            });
        }
        None
    }

    /// Ensure a committed join step has a cached [`JoinProfile`] for Spine
    /// warning badges without cancelling foreground workbench requests.
    pub(crate) fn ensure_step_profile(
        &mut self,
        key: JoinProfileCacheKey,
        req: JoinProfileRequest,
        fallback: Option<TypedSource>,
        hooks: PreviewHooks,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Result<JoinProfile, String>> {
        if let Some(hit) = self.profile_cache.get(&key) {
            return Some(hit.clone());
        }
        if self.in_flight_background.contains_key(&key) {
            return None;
        }
        self.profile_seq = self.profile_seq.wrapping_add(1);
        let seq = self.profile_seq;
        self.in_flight_background.insert(key.clone(), seq);
        if let Some(tx) = &self.tx {
            let _ = tx.send(WorkerAsk::Profile {
                seq,
                background: true,
                key,
                db_override: None,
                req,
                fallback: fallback.map(Box::new),
                hooks,
                wake: Arc::new(wake),
            });
        }
        None
    }

    /// Request a read-only diagnostic sub-grid [`GridPage`] for `key`.
    pub(crate) fn request_subgrid(
        &mut self,
        key: SubGridCacheKey,
        req: JoinProfileRequest,
        fallback: Option<TypedSource>,
        hooks: PreviewHooks,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Result<GridPage, String>> {
        self.request_subgrid_with_db(key, None, req, fallback, hooks, wake)
    }

    /// Like [`Self::request_subgrid`], pointing at an explicit DuckDB file path.
    pub(crate) fn request_subgrid_with_db(
        &mut self,
        key: SubGridCacheKey,
        db_override: Option<PathBuf>,
        req: JoinProfileRequest,
        fallback: Option<TypedSource>,
        hooks: PreviewHooks,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Result<GridPage, String>> {
        if let Some(hit) = self.subgrid_cache.get(&key) {
            self.in_flight_subgrid = None;
            return Some(hit.clone());
        }
        if self
            .in_flight_subgrid
            .as_ref()
            .is_some_and(|(_, k)| k == &key)
        {
            return None;
        }
        self.subgrid_seq = self.subgrid_seq.wrapping_add(1);
        let seq = self.subgrid_seq;
        let tab = key.tab;
        let limit = key.limit;
        self.in_flight_subgrid = Some((seq, key.clone()));
        if let Some(tx) = &self.tx {
            let _ = tx.send(WorkerAsk::SubGrid {
                seq,
                key,
                db_override,
                req,
                tab,
                limit,
                fallback: fallback.map(Box::new),
                hooks,
                wake: Arc::new(wake),
            });
        }
        None
    }

    /// Drain completed worker replies, update caches, and return completed
    /// events.
    pub fn poll(&mut self) -> Vec<JoinProfileEvent> {
        let mut events = Vec::new();
        while let Ok(reply) = self.rx.try_recv() {
            match reply {
                WorkerReply::Profile {
                    seq,
                    background,
                    key,
                    result,
                } => {
                    if background {
                        self.in_flight_background.remove(&key);
                    } else if self
                        .in_flight_profile
                        .as_ref()
                        .is_some_and(|(in_seq, _)| *in_seq == seq)
                    {
                        self.in_flight_profile = None;
                    }
                    self.profile_cache.insert(key.clone(), result.clone());
                    events.push(JoinProfileEvent::Profile {
                        key,
                        background,
                        result,
                    });
                }
                WorkerReply::SubGrid { seq, key, result } => {
                    if self
                        .in_flight_subgrid
                        .as_ref()
                        .is_some_and(|(in_seq, _)| *in_seq == seq)
                    {
                        self.in_flight_subgrid = None;
                    }
                    self.subgrid_cache.insert(key.clone(), result.clone());
                    events.push(JoinProfileEvent::SubGrid { key, result });
                }
                WorkerReply::Drained { dir } => {
                    self.in_flight_background.retain(|k, _| k.dir != dir);
                    if self
                        .in_flight_profile
                        .as_ref()
                        .is_some_and(|(_, k)| k.dir == dir)
                    {
                        self.in_flight_profile = None;
                    }
                    if self
                        .in_flight_subgrid
                        .as_ref()
                        .is_some_and(|(_, k)| k.profile_key.dir == dir)
                    {
                        self.in_flight_subgrid = None;
                    }
                }
            }
        }
        events
    }

    /// Whether any foreground profile, sub-grid, or background Spine profile
    /// request is still running.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.in_flight_profile.is_some()
            || self.in_flight_subgrid.is_some()
            || !self.in_flight_background.is_empty()
    }

    /// Cancel any in-flight query targeting `dir` (via [`PreviewStop`] and
    /// DuckDB's interrupt handle), drop queued queries targeting `dir`, and
    /// wait for the worker to close its read-only connection so an imminent
    /// Protocol write (`arc run` / `save_model`) can acquire a write lock
    /// cleanly without stalling on a long scan.
    pub fn drain_dir(&mut self, dir: &Path) {
        self.in_flight_background.retain(|k, _| k.dir != dir);
        if self
            .in_flight_profile
            .as_ref()
            .is_some_and(|(_, k)| k.dir == dir)
        {
            self.in_flight_profile = None;
        }
        if self
            .in_flight_subgrid
            .as_ref()
            .is_some_and(|(_, k)| k.profile_key.dir == dir)
        {
            self.in_flight_subgrid = None;
        }
        {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(job) = guard.as_ref().filter(|j| j.dir == dir) {
                job.stop.stop();
                if let Some(handle) = &job.interrupt {
                    handle.interrupt();
                }
            }
        }
        if let Some(tx) = &self.tx {
            let (done_tx, done_rx) = channel();
            if tx
                .send(WorkerAsk::DrainDir {
                    dir: dir.to_path_buf(),
                    done: done_tx,
                })
                .is_ok()
            {
                let _ = done_rx.recv();
            }
        }
    }

    /// Invalidate all cached profiles and sub-grids belonging to `dir`.
    pub fn invalidate_dir(&mut self, dir: &Path) {
        self.profile_cache.retain(|k, _| k.dir != dir);
        self.subgrid_cache.retain(|k, _| k.profile_key.dir != dir);
        self.in_flight_background.retain(|k, _| k.dir != dir);
        if self
            .in_flight_profile
            .as_ref()
            .is_some_and(|(_, k)| k.dir == dir)
        {
            self.in_flight_profile = None;
        }
        if self
            .in_flight_subgrid
            .as_ref()
            .is_some_and(|(_, k)| k.profile_key.dir == dir)
        {
            self.in_flight_subgrid = None;
        }
    }

    /// Clear all cached profiles and sub-grids.
    pub fn clear_cache(&mut self) {
        self.profile_cache.clear();
        self.subgrid_cache.clear();
        self.in_flight_profile = None;
        self.in_flight_subgrid = None;
        self.in_flight_background.clear();
    }
}

impl Drop for JoinProfileWorker {
    fn drop(&mut self) {
        {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(job) = guard.as_ref() {
                job.stop.stop();
                if let Some(handle) = &job.interrupt {
                    handle.interrupt();
                }
            }
        }
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop(
    ask_rx: Receiver<WorkerAsk>,
    rep_tx: Sender<WorkerReply>,
    active: Arc<Mutex<Option<ActiveJob>>>,
) {
    let mut pending_bg: Vec<WorkerAsk> = Vec::new();
    let mut latest_profile: Option<WorkerAsk> = None;
    let mut latest_subgrid: Option<WorkerAsk> = None;
    let mut drain_barriers: Vec<(PathBuf, Sender<()>)> = Vec::new();

    let classify = |ask: WorkerAsk,
                    latest_profile: &mut Option<WorkerAsk>,
                    latest_subgrid: &mut Option<WorkerAsk>,
                    pending_bg: &mut Vec<WorkerAsk>,
                    drain_barriers: &mut Vec<(PathBuf, Sender<()>)>| {
        match ask {
            WorkerAsk::Profile {
                background: false, ..
            } => {
                *latest_profile = Some(ask);
            }
            WorkerAsk::Profile {
                background: true, ..
            } => {
                pending_bg.push(ask);
            }
            WorkerAsk::SubGrid { .. } => {
                *latest_subgrid = Some(ask);
            }
            WorkerAsk::DrainDir { dir, done } => {
                drain_barriers.push((dir, done));
            }
        }
    };

    loop {
        if latest_profile.is_none()
            && latest_subgrid.is_none()
            && pending_bg.is_empty()
            && drain_barriers.is_empty()
        {
            match ask_rx.recv() {
                Ok(ask) => classify(
                    ask,
                    &mut latest_profile,
                    &mut latest_subgrid,
                    &mut pending_bg,
                    &mut drain_barriers,
                ),
                Err(_) => return,
            }
        }
        // Drain any queued asks so foreground latest-wins drops superseded edits.
        loop {
            match ask_rx.try_recv() {
                Ok(ask) => classify(
                    ask,
                    &mut latest_profile,
                    &mut latest_subgrid,
                    &mut pending_bg,
                    &mut drain_barriers,
                ),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        // Satisfy any DrainDir barriers between jobs (when no DuckDB connection is open).
        for (drain_dir, done) in drain_barriers.drain(..) {
            if let Some(WorkerAsk::Profile { key, .. }) = &latest_profile {
                if key.dir == drain_dir {
                    latest_profile = None;
                }
            }
            if let Some(WorkerAsk::SubGrid { key, .. }) = &latest_subgrid {
                if key.profile_key.dir == drain_dir {
                    latest_subgrid = None;
                }
            }
            pending_bg.retain(|ask| match ask {
                WorkerAsk::Profile { key, .. } => key.dir != drain_dir,
                _ => true,
            });
            let _ = rep_tx.send(WorkerReply::Drained { dir: drain_dir });
            let _ = done.send(());
        }

        // Priority: foreground profile -> foreground sub-grid -> background Spine badge.
        let next = latest_profile
            .take()
            .or_else(|| latest_subgrid.take())
            .or_else(|| (!pending_bg.is_empty()).then(|| pending_bg.remove(0)));
        let Some(job) = next else {
            continue;
        };

        match job {
            WorkerAsk::DrainDir { .. } => {}
            WorkerAsk::Profile {
                seq,
                background,
                key,
                db_override,
                req,
                fallback,
                hooks,
                wake,
            } => {
                let stop = PreviewStop::default();
                *active
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ActiveJob {
                    dir: key.dir.clone(),
                    stop: stop.clone(),
                    interrupt: None,
                });
                let _guard = ActiveJobGuard {
                    slot: Arc::clone(&active),
                };
                let result = compute_profile_with_fallback(
                    &key.dir,
                    db_override.as_deref(),
                    &req,
                    fallback.as_deref(),
                    &hooks,
                    &stop,
                    &active,
                );
                if !stop.is_stopped() {
                    let _ = rep_tx.send(WorkerReply::Profile {
                        seq,
                        background,
                        key,
                        result,
                    });
                    wake();
                }
            }
            WorkerAsk::SubGrid {
                seq,
                key,
                db_override,
                req,
                tab,
                limit,
                fallback,
                hooks,
                wake,
            } => {
                let stop = PreviewStop::default();
                *active
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ActiveJob {
                    dir: key.profile_key.dir.clone(),
                    stop: stop.clone(),
                    interrupt: None,
                });
                let _guard = ActiveJobGuard {
                    slot: Arc::clone(&active),
                };
                let result = query_subgrid_with_fallback(
                    &key.profile_key.dir,
                    db_override.as_deref(),
                    &req,
                    tab,
                    limit,
                    key.filter_where.as_deref(),
                    fallback.as_deref(),
                    &hooks,
                    &stop,
                    &active,
                );
                if !stop.is_stopped() {
                    let _ = rep_tx.send(WorkerReply::SubGrid { seq, key, result });
                    wake();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use brightfield_engine::join_profile::{JoinClause, JoinKind, JoinProfileRequest};

    use super::*;

    fn create_test_db(path: &Path) {
        let conn = duckdb::Connection::open(path).expect("open test duckdb");
        conn.execute_batch(
            "CREATE TABLE orders (order_id INT, country VARCHAR);
             INSERT INTO orders VALUES
               (1, 'US'),
               (2, 'US'),
               (3, 'UK'),
               (4, 'DE');
             CREATE TABLE countries (code VARCHAR, label VARCHAR);
             INSERT INTO countries VALUES
               ('US', 'United States'),
               ('US', 'USA Duplicate'),
               ('DE', 'Germany'),
               ('JP', 'Japan');",
        )
        .expect("seed test duckdb");
    }

    fn wait_profile(
        worker: &mut JoinProfileWorker,
        key: &JoinProfileCacheKey,
    ) -> Result<JoinProfile, String> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            worker.poll();
            if let Some(hit) = worker.cached_profile(key) {
                return hit.clone();
            }
            assert!(Instant::now() < deadline, "profile worker timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_subgrid(
        worker: &mut JoinProfileWorker,
        key: &SubGridCacheKey,
    ) -> Result<GridPage, String> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            worker.poll();
            if let Some(hit) = worker.cached_subgrid(key) {
                return hit.clone();
            }
            assert!(Instant::now() < deadline, "subgrid worker timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn cache_invalidates_when_sql_hash_or_db_mtime_changes() {
        let dir = std::env::temp_dir().join(format!("bf-join-worker-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db = dir.join("test.duckdb");
        create_test_db(&db);

        let mut worker = JoinProfileWorker::new();
        let req_left = JoinProfileRequest::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        let key_left = JoinProfileCacheKey::for_db_path(&dir, &db, "orders_countries", &req_left);
        assert!(worker
            .request_profile_with_db(
                key_left.clone(),
                Some(db.clone()),
                req_left.clone(),
                None,
                PreviewHooks::isolated(),
                || {},
            )
            .is_none());
        let p_left = wait_profile(&mut worker, &key_left).expect("left profile computes");
        assert_eq!(p_left.left_total_rows, 4);
        assert_eq!(p_left.left_unmatched_rows, 1);

        // Cache hit for identical request and DB mtime/len.
        let hit = worker.request_profile_with_db(
            key_left.clone(),
            Some(db.clone()),
            req_left.clone(),
            None,
            PreviewHooks::isolated(),
            || {},
        );
        assert!(hit.is_some(), "same key should hit cache synchronously");

        // Changing SQL (join kind) changes sql_hash and misses cache.
        let mut req_inner = req_left.clone();
        req_inner.kind = JoinKind::Inner;
        let key_inner = JoinProfileCacheKey::for_db_path(&dir, &db, "orders_countries", &req_inner);
        assert_ne!(key_left.sql_hash, key_inner.sql_hash);
        assert!(worker
            .request_profile_with_db(
                key_inner.clone(),
                Some(db.clone()),
                req_inner,
                None,
                PreviewHooks::isolated(),
                || {},
            )
            .is_none());
        let p_inner = wait_profile(&mut worker, &key_inner).expect("inner profile computes");
        assert_eq!(p_inner.kind, JoinKind::Inner);

        // Mutating the DB file changes db_mtime/db_len and invalidates the cache key.
        std::thread::sleep(Duration::from_millis(20));
        {
            let conn = duckdb::Connection::open(&db).expect("reopen test duckdb");
            conn.execute_batch("INSERT INTO countries VALUES ('UK', 'United Kingdom');")
                .expect("insert UK");
        }
        let key_after_db =
            JoinProfileCacheKey::for_db_path(&dir, &db, "orders_countries", &req_left);
        assert_ne!(key_left, key_after_db, "DB write must change cache key");
        assert!(worker
            .request_profile_with_db(
                key_after_db.clone(),
                Some(db.clone()),
                req_left,
                None,
                PreviewHooks::isolated(),
                || {},
            )
            .is_none());
        let p_after = wait_profile(&mut worker, &key_after_db).expect("updated profile computes");
        assert_eq!(
            p_after.left_unmatched_rows, 0,
            "fresh DB read should reflect inserted UK row"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subgrid_query_returns_readonly_page_for_right_unmatched_and_duplicates() {
        let dir =
            std::env::temp_dir().join(format!("bf-join-worker-subgrid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db = dir.join("test.duckdb");
        create_test_db(&db);

        let mut worker = JoinProfileWorker::new();
        let req = JoinProfileRequest::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        let prof_key = JoinProfileCacheKey::for_db_path(&dir, &db, "orders_countries", &req);

        // Right Unmatched on a Left join is a ReadOnlySubGrid over `countries`.
        let right_key = SubGridCacheKey {
            profile_key: prof_key.clone(),
            tab: JoinGridTab::RightUnmatched,
            limit: DEFAULT_SUBGRID_LIMIT,
            filter_where: None,
        };
        assert!(worker
            .request_subgrid_with_db(
                right_key.clone(),
                Some(db.clone()),
                req.clone(),
                None,
                PreviewHooks::isolated(),
                || {},
            )
            .is_none());
        let right_page = wait_subgrid(&mut worker, &right_key).expect("right unmatched page");
        let right_cols: Vec<&str> = right_page.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(right_cols, vec!["code", "label"]);
        assert_eq!(right_page.rows.len(), 1);
        assert_eq!(right_page.rows[0][0].full(), "JP");

        // Duplicate Keys on a Left join is a ReadOnlySubGrid over `countries` ('US' appears twice).
        let dup_key = SubGridCacheKey {
            profile_key: prof_key,
            tab: JoinGridTab::DuplicateKeys,
            limit: DEFAULT_SUBGRID_LIMIT,
            filter_where: None,
        };
        assert!(worker
            .request_subgrid_with_db(
                dup_key.clone(),
                Some(db.clone()),
                req,
                None,
                PreviewHooks::isolated(),
                || {},
            )
            .is_none());
        let dup_page = wait_subgrid(&mut worker, &dup_key).expect("duplicate keys page");
        let dup_cols: Vec<&str> = dup_page.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(dup_cols, vec!["code", "label"]);
        assert_eq!(dup_page.rows.len(), 2);
        assert!(dup_page.rows.iter().all(|row| row[0].full() == "US"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mismatched_keys_read_the_same_in_the_profile_and_a_diagnostic_tab() {
        let dir =
            std::env::temp_dir().join(format!("bf-join-worker-mismatch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db = dir.join("test.duckdb");
        create_test_db(&db);

        let mut worker = JoinProfileWorker::new();
        let req = JoinProfileRequest::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("order_id", "code")],
        );
        let key = JoinProfileCacheKey::for_db_path(&dir, &db, "orders_countries", &req);
        let _ = worker.request_profile_with_db(
            key.clone(),
            Some(db.clone()),
            req.clone(),
            None,
            PreviewHooks::isolated(),
            || {},
        );
        let profile_err = wait_profile(&mut worker, &key).expect_err("keys cannot be compared");
        assert!(
            profile_err.starts_with(
                "Cannot join these columns: `orders.order_id` contains whole numbers, but \
                 `countries.code` contains text such as 'DE'."
            ),
            "{profile_err}"
        );

        let tab_key = SubGridCacheKey {
            profile_key: key,
            tab: JoinGridTab::RightUnmatched,
            limit: DEFAULT_SUBGRID_LIMIT,
            filter_where: None,
        };
        let _ = worker.request_subgrid_with_db(
            tab_key.clone(),
            Some(db),
            req,
            None,
            PreviewHooks::isolated(),
            || {},
        );
        let tab_err = wait_subgrid(&mut worker, &tab_key).expect_err("keys cannot be compared");
        assert_eq!(tab_err, profile_err);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_key_invalidates_when_unrun_fallback_source_file_changes() {
        let dir =
            std::env::temp_dir().join(format!("bf-join-worker-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let left_csv = dir.join("orders.csv");
        let right_csv = dir.join("countries.csv");
        std::fs::write(&left_csv, "order_id,country\n1,US\n").expect("write left csv");
        std::fs::write(&right_csv, "code,label\nUS,United States\n").expect("write right csv");

        let fallback = TypedSource {
            data: left_csv.clone(),
            reader: brightfield_engine::FileReader::Csv,
            root_table: "orders".to_string(),
            steps: vec![crate::generated::GeneratedStep {
                name: "countries".to_string(),
                effect: crate::generated::StepEffect::Sql,
                on: String::new(),
                reads: Vec::new(),
                argument: format!(
                    "SELECT * FROM read_csv_auto('{}')",
                    right_csv.to_string_lossy()
                ),
                extensions: Vec::new(),
            }],
            order: None,
            runner: None,
            shown: Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };
        let req = JoinProfileRequest::new(
            "orders",
            "countries",
            JoinKind::Left,
            vec![JoinClause::new("country", "code")],
        );
        let key_before = JoinProfileCacheKey::for_request(&dir, "orders_countries", &req)
            .with_fallback_sources(Some(&fallback));
        assert!(key_before.db_len.is_none());

        // Edit the right-side CSV file before the first run -> sql_hash must change.
        std::fs::write(
            &right_csv,
            "code,label\nUS,United States\nGB,United Kingdom\n",
        )
        .expect("update right csv");
        let key_after = JoinProfileCacheKey::for_request(&dir, "orders_countries", &req)
            .with_fallback_sources(Some(&fallback));
        assert_ne!(
            key_before.sql_hash, key_after.sql_hash,
            "editing an unrun fallback source file must invalidate the join profile cache key"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drain_dir_cancels_in_flight_job_without_caching_cancelled_error() {
        let dir =
            std::env::temp_dir().join(format!("bf-join-worker-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db = dir.join("protocol.duckdb");
        let conn = duckdb::Connection::open(&db).expect("open db");
        conn.execute_batch(
            "CREATE TABLE big_l AS SELECT i AS k FROM range(0, 50000) t(i); \
             CREATE TABLE big_r AS SELECT i AS k FROM range(0, 50000) t(i);",
        )
        .expect("seed big tables");
        drop(conn);

        let mut req = JoinProfileRequest::new(
            "big_l",
            "big_r",
            JoinKind::Left,
            vec![JoinClause::new("k", "k")],
        );
        // Deliberately expensive custom cross-inequality condition so the
        // query is still running when `drain_dir` arrives.
        req.custom_condition = Some("big_l.k != big_r.k".to_string());
        let key = JoinProfileCacheKey::for_db_path(&dir, &db, "slow", &req);

        let mut worker = JoinProfileWorker::new();
        assert!(worker
            .request_profile_with_db(
                key.clone(),
                Some(db.clone()),
                req,
                None,
                PreviewHooks::default(),
                || {},
            )
            .is_none());

        // Wait briefly until the worker has registered the active job.
        let wait_start = Instant::now();
        while wait_start.elapsed() < Duration::from_secs(2) {
            let has_active = worker
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some();
            if has_active {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let drain_start = Instant::now();
        worker.drain_dir(&dir);
        assert!(
            drain_start.elapsed() < Duration::from_secs(5),
            "drain_dir must interrupt an in-flight profile query promptly (took {:?})",
            drain_start.elapsed()
        );
        let events = worker.poll();
        assert!(
            events.is_empty(),
            "cancelled query must not emit a spurious error event"
        );
        assert!(
            worker.cached_profile(&key).is_none(),
            "cancelled query must not pollute the profile cache"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_action_writes_protocol_db_excludes_read_only_actions() {
        use crate::model_inspector::ModelAction;
        use brightfield_render::model_scene::Selection;

        assert!(!ModelAction::ShowInFile.writes_protocol_db());
        assert!(!ModelAction::InspectJoin("j".into()).writes_protocol_db());
        assert!(!ModelAction::OpenAddJoin {
            from: None,
            to: None
        }
        .writes_protocol_db());
        assert!(!ModelAction::OpenInGrid(Selection::Dataset("a".into())).writes_protocol_db());
        assert!(!ModelAction::AddJoin("a".into()).writes_protocol_db());
        assert!(!ModelAction::ChangeKeys("j".into()).writes_protocol_db());
        assert!(!ModelAction::PickRole("a".into()).writes_protocol_db());

        assert!(ModelAction::Keep("j".into()).writes_protocol_db());
        assert!(ModelAction::Drop("j".into()).writes_protocol_db());
        assert!(ModelAction::Rediscover.writes_protocol_db());
    }

    #[test]
    fn drain_handle_cancels_in_flight_job_and_clears_busy_state() {
        let dir = std::env::temp_dir().join(format!(
            "bf-join-worker-drain-handle-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db = dir.join("protocol.duckdb");
        let conn = duckdb::Connection::open(&db).expect("open db");
        conn.execute_batch(
            "CREATE TABLE big_l AS SELECT i AS k FROM range(0, 50000) t(i); \
             CREATE TABLE big_r AS SELECT i AS k FROM range(0, 50000) t(i);",
        )
        .expect("seed tables");
        drop(conn);

        let mut req = JoinProfileRequest::new(
            "big_l",
            "big_r",
            JoinKind::Left,
            vec![JoinClause::new("k", "k")],
        );
        req.custom_condition = Some("big_l.k != big_r.k".to_string());
        let key = JoinProfileCacheKey::for_db_path(&dir, &db, "bg_slow", &req);

        let mut worker = JoinProfileWorker::new();
        let handle = worker.drain_handle();
        let _ = worker.request_profile_with_db(
            key.clone(),
            Some(db),
            req,
            None,
            PreviewHooks::default(),
            || {},
        );
        assert!(worker.is_busy());

        let wait_start = Instant::now();
        while wait_start.elapsed() < Duration::from_secs(2) {
            let has_active = worker
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some();
            if has_active {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let drain_start = Instant::now();
        handle.drain_dir(&dir);
        assert!(
            drain_start.elapsed() < Duration::from_secs(5),
            "drain_handle must cancel active background probe promptly"
        );
        let events = worker.poll();
        assert!(events.is_empty());
        assert!(
            !worker.is_busy(),
            "poll() must clear tracked in_flight state after handle drain"
        );
        assert!(worker.cached_profile(&key).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

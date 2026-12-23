//! Multi-step Protocol database warm preview, prefix replay cache, in-place
//! mutation honesty guard, and schema introspection.
//!
//! [`crate::WarmPreview::open_from_protocol_db`] copies requested tables from a
//! Protocol DuckDB file under a per-database [`ProtocolDbGate`], detaches the
//! source file before returning, pre-loads literal local file-reader calls that
//! sit inside the Protocol folder or granted paths, shuts external access, and
//! locks configuration. [`crate::WarmPreview::preview_step_script`] then caches and
//! replays validated DDL/session prefix statements with pristine base-table
//! shadowing and executes the active query inside a rolled-back transaction so
//! repeated previews do not drift or leak mutations
//! (`multi_statement_self_referential_script_does_not_drift_across_repeated_previews`
//! in `tests/warm_preview.rs`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use duckdb::Connection;

use crate::file_pattern::{escaped, path_read_by};
use crate::preview::{
    live_relations, load_preview_extensions, lock_preview_connection, make_step, profile_of_table,
    quote, refusal, warm_page_of, PreviewExtensionRequest, PreviewExtensions, PreviewOp,
    PreviewRefusal, PreviewStop, WarmPage, Watchdog, PREVIEW_DEADLINE, PREVIEW_MEMORY_LIMIT,
};
use crate::ColumnProfile;

/// SQL special-form built-in expressions that DuckDB lowers in its parser
/// rather than registering in `duckdb_functions()`, included in
/// [`crate::WarmPreview::introspect_schema`] alongside the live catalog.
const SQL_BUILTIN_EXPRESSIONS: &[&str] = &["coalesce", "ifnull"];

/// Internal database alias used while copying tables from a Protocol DuckDB file.
const SRC_DB_ALIAS: &str = "__bf_src";

/// Prefix reserved for internal preview tables (`__bf_file_*`, `__bf_base_*`,
/// `__bf_preview_result`), hidden from `loaded_tables` and `introspect_schema`.
const INTERNAL_PREFIX: &str = "__bf_";

/// Process-wide table of [`ProtocolDbGate`] instances keyed by canonicalised
/// database path so previews and runs share one gate per Protocol database.
static DB_GATES: OnceLock<Mutex<HashMap<PathBuf, Arc<ProtocolDbGate>>>> = OnceLock::new();

/// Empty table set returned by [`crate::WarmPreview::loaded_tables`] for connections
/// opened without [`crate::WarmPreview::open_from_protocol_db`].
static EMPTY_TABLES: BTreeSet<String> = BTreeSet::new();

/// Per-database coordination gate between Protocol runs (read-write) and warm
/// preview attaches (read-only).
pub struct ProtocolDbGate {
    run_active: AtomicUsize,
    next_stop_id: AtomicU64,
    active_stops: Mutex<Vec<(u64, PreviewStop)>>,
    attach_mu: Mutex<()>,
}

impl std::fmt::Debug for ProtocolDbGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtocolDbGate")
            .field("run_active", &self.is_run_active())
            .finish_non_exhaustive()
    }
}

impl ProtocolDbGate {
    /// Create an isolated gate for tests or standalone callers.
    #[must_use]
    pub fn new() -> Self {
        Self {
            run_active: AtomicUsize::new(0),
            next_stop_id: AtomicU64::new(1),
            active_stops: Mutex::new(Vec::new()),
            attach_mu: Mutex::new(()),
        }
    }

    /// Return the process-wide gate for `db_path`, keying by the nearest
    /// existing canonicalised ancestor directory with remaining components
    /// re-attached so symlinked paths match before and after creation.
    #[must_use]
    pub fn for_db(db_path: &Path) -> Arc<Self> {
        let key = canonical_db_key(db_path);
        let mut gates = DB_GATES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(gates.entry(key).or_insert_with(|| Arc::new(Self::new())))
    }

    /// Whether at least one Protocol run currently holds or is acquiring the DB.
    #[must_use]
    pub fn is_run_active(&self) -> bool {
        self.run_active.load(Ordering::SeqCst) > 0
    }

    /// Record the [`PreviewStop`] of an in-flight attach/copy so [`Self::begin_run`]
    /// interrupts it promptly. Multiple concurrent handles stay registered until
    /// dropped or cleared.
    pub fn register_stop(&self, stop: &PreviewStop) {
        let _ = self.register_stop_scoped(stop);
    }

    /// Record `stop` under a unique token so [`StopRegistration`] removes its
    /// own entry without disturbing concurrent previews.
    fn register_stop_scoped(&self, stop: &PreviewStop) -> u64 {
        let id = self.next_stop_id.fetch_add(1, Ordering::SeqCst);
        let mut slot = self
            .active_stops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.push((id, stop.clone()));
        id
    }

    /// Remove the registered stop identified by `id`.
    fn unregister_stop(&self, id: u64) {
        let mut slot = self
            .active_stops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.retain(|(entry_id, _)| *entry_id != id);
    }

    /// Acquire the mutex that serialises preview `ATTACH`/copy/`DETACH` against
    /// [`Self::begin_run`].
    pub fn lock_attach(&self) -> MutexGuard<'_, ()> {
        self.attach_mu
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mark a Protocol run active, signal every registered preview stop
    /// (`protocol_db_gate_stops_all_concurrent_registered_stops` in
    /// `tests/warm_preview.rs`), and wait for any in-flight preview
    /// `ATTACH`/copy/`DETACH` to release `attach_mu`.
    pub fn begin_run(&self) {
        self.run_active.fetch_add(1, Ordering::SeqCst);
        let stops: Vec<PreviewStop> = self
            .active_stops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(_, stop)| stop.clone())
            .collect();
        for stop in stops {
            stop.stop();
        }
        drop(self.lock_attach());
    }

    /// Decrement the active-run reference count (saturating at zero).
    pub fn end_run(&self) {
        let _ = self
            .run_active
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |count| {
                Some(count.saturating_sub(1))
            });
    }

    /// Acquire an RAII token that calls [`Self::begin_run`] now and
    /// [`Self::end_run`] on drop so cancelled or failed runs release the active
    /// run count
    /// (`protocol_db_warm_preview_skips_attach_when_run_active_and_handles_external_lock`
    /// in `tests/warm_preview.rs`).
    #[must_use]
    pub fn begin_run_guard(self: &Arc<Self>) -> ProtocolRunGuard {
        self.begin_run();
        ProtocolRunGuard {
            gate: Arc::clone(self),
        }
    }
}

impl Default for ProtocolDbGate {
    fn default() -> Self {
        Self::new()
    }
}

/// RAII token returned by [`ProtocolDbGate::begin_run_guard`].
#[derive(Debug)]
pub struct ProtocolRunGuard {
    gate: Arc<ProtocolDbGate>,
}

impl Drop for ProtocolRunGuard {
    fn drop(&mut self) {
        self.gate.end_run();
    }
}

/// Removes this preview's registered stop entry when `open_from_protocol_db` exits.
struct StopRegistration<'a> {
    gate: &'a ProtocolDbGate,
    id: u64,
}

impl Drop for StopRegistration<'_> {
    fn drop(&mut self) {
        self.gate.unregister_stop(self.id);
    }
}

/// Inputs to [`crate::WarmPreview::open_from_protocol_db`].
pub struct ProtocolPreviewOpen<'a> {
    /// Path to the Protocol's DuckDB file, if one exists.
    pub db_path: Option<&'a Path>,
    /// Upstream tables requested from `db_path`.
    pub tables: &'a [String],
    /// Tables mutated in place by later steps of the Protocol (always refused
    /// unless freshly created earlier inside the current script).
    pub later_in_place_tables: &'a BTreeSet<String>,
    /// Protocol folder used to resolve relative local file-reader paths.
    pub protocol_dir: Option<&'a Path>,
    /// Additional granted directories or files allowed for pre-lock local reads.
    pub granted_paths: &'a [PathBuf],
    /// Protocol parameter values substituting `getenv('ARC_PARAM_<key>')`.
    pub params: &'a BTreeMap<String, String>,
    /// Full SQL of the active step, scanned for literal local file-reader calls.
    pub step_sql: &'a str,
    /// Optional upstream preview operations run after locking external access.
    pub upstream: &'a [(String, PreviewOp)],
    /// Cumulative byte limit across pre-loaded local files.
    pub file_limit: u64,
    /// Cancellation switch for this open.
    pub stop: &'a PreviewStop,
    /// Extensions to verify and load before locking external access. `excel` is
    /// added when `step_sql` reads a workbook.
    pub extensions: PreviewExtensions<'a>,
    /// Coordination gate preventing attaches while a Run is active.
    pub db_gate: &'a ProtocolDbGate,
    /// Caller-assigned snapshot revision identifying the database contents.
    pub snapshot_revision: u64,
}

/// One parsed statement preceding the active query in a multi-statement SQL step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrefixStatement {
    /// SQL text of the prefix statement (or bundled DDL/session statements).
    pub sql: String,
    /// Table created or replaced by this statement, if known.
    pub target_table: Option<String>,
    /// Tables read by this statement.
    pub read_tables: BTreeSet<String>,
}

/// Preview rows, total row count, and column profiles for the active query of a
/// multi-statement step.
#[derive(Debug)]
pub struct StepPreviewResult {
    /// First `limit` rows of the active query's result table, plus missing counts.
    pub page: WarmPage,
    /// Exact total row count of the active query's result table.
    pub total_rows: u64,
    /// Column profiles computed over the whole result table in the same snapshot.
    pub profiles: Vec<ColumnProfile>,
}

/// Tables, columns (with DuckDB types), and callable functions/macros visible on
/// a warm Protocol preview connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarmSchema {
    /// Non-internal relations paired with `(column_name, duckdb_type)` entries.
    pub tables: Vec<(String, Vec<(String, String)>)>,
    /// Distinct built-in and prefix-defined scalar, aggregate, table, and macro names.
    pub functions: Vec<String>,
}

/// Qualified catalog object name recorded by [`CatalogSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CatalogObject {
    db: String,
    schema: String,
    name: String,
}

impl CatalogObject {
    fn qualified(&self) -> String {
        format!(
            "{}.{}.{}",
            quote(&self.db),
            quote(&self.schema),
            quote(&self.name)
        )
    }
}

/// Database object created or shadowed while replaying a prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PrefixObject {
    ShadowedTable(String),
    Table(CatalogObject),
    View(CatalogObject),
    Macro(CatalogObject),
    TableMacro(CatalogObject),
    Type(CatalogObject),
    Variable(String),
}

/// Catalog snapshot covering tables, views, macros, types, and session variables.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CatalogSnapshot {
    tables: BTreeSet<CatalogObject>,
    views: BTreeSet<CatalogObject>,
    macros: BTreeSet<CatalogObject>,
    table_macros: BTreeSet<CatalogObject>,
    types: BTreeSet<CatalogObject>,
    variables: BTreeSet<String>,
}

impl CatalogSnapshot {
    fn capture(conn: &Connection) -> Result<Self, duckdb::Error> {
        let query_objs =
            |sql: &str, exclude_internal: bool| -> Result<BTreeSet<CatalogObject>, duckdb::Error> {
                let mut stmt = conn.prepare(sql)?;
                let rows = stmt.query_map([], |r| {
                    Ok(CatalogObject {
                        db: r.get(0)?,
                        schema: r.get(1)?,
                        name: r.get(2)?,
                    })
                })?;
                let mut out = BTreeSet::new();
                for row in rows {
                    let obj = row?;
                    if exclude_internal && obj.name.starts_with(INTERNAL_PREFIX) {
                        continue;
                    }
                    out.insert(obj);
                }
                Ok(out)
            };

        let tables = query_objs(
            "SELECT database_name, schema_name, table_name FROM duckdb_tables() \
             WHERE NOT internal AND \
             ((database_name = current_database() AND schema_name = current_schema()) \
              OR (database_name = 'temp' AND schema_name = 'main'))",
            true,
        )?;
        let views = query_objs(
            "SELECT database_name, schema_name, view_name FROM duckdb_views() \
             WHERE NOT internal AND \
             ((database_name = current_database() AND schema_name = current_schema()) \
              OR (database_name = 'temp' AND schema_name = 'main'))",
            true,
        )?;
        let macros = query_objs(
            "SELECT database_name, schema_name, function_name FROM duckdb_functions() \
             WHERE NOT internal AND function_type = 'macro' AND \
             ((database_name = current_database() AND schema_name = current_schema()) \
              OR (database_name = 'temp' AND schema_name = 'main'))",
            false,
        )?;
        let table_macros = query_objs(
            "SELECT database_name, schema_name, function_name FROM duckdb_functions() \
             WHERE NOT internal AND function_type = 'table_macro' AND \
             ((database_name = current_database() AND schema_name = current_schema()) \
              OR (database_name = 'temp' AND schema_name = 'main'))",
            false,
        )?;
        let types = query_objs(
            "SELECT database_name, schema_name, type_name FROM duckdb_types() \
             WHERE NOT internal AND \
             ((database_name = current_database() AND schema_name = current_schema()) \
              OR (database_name = 'temp' AND schema_name = 'main'))",
            false,
        )?;
        let variables = capture_variables(conn)?;
        Ok(Self {
            tables,
            views,
            macros,
            table_macros,
            types,
            variables,
        })
    }

    /// Append newly created objects (excluding shadowed base tables) comparing
    /// `self` (after replay) against `before`.
    fn diff_into(&self, before: &Self, shadowed: &BTreeSet<String>, out: &mut Vec<PrefixObject>) {
        for var in self.variables.difference(&before.variables) {
            out.push(PrefixObject::Variable(var.clone()));
        }
        for obj in self.macros.difference(&before.macros) {
            out.push(PrefixObject::Macro(obj.clone()));
        }
        for obj in self.table_macros.difference(&before.table_macros) {
            out.push(PrefixObject::TableMacro(obj.clone()));
        }
        for obj in self.views.difference(&before.views) {
            out.push(PrefixObject::View(obj.clone()));
        }
        for obj in self.tables.difference(&before.tables) {
            if obj.db.eq_ignore_ascii_case("temp") || !shadowed.contains(&obj.name.to_lowercase()) {
                out.push(PrefixObject::Table(obj.clone()));
            }
        }
        for obj in self.types.difference(&before.types) {
            out.push(PrefixObject::Type(obj.clone()));
        }
    }
}

/// Read all currently defined DuckDB session variable names.
fn capture_variables(conn: &Connection) -> Result<BTreeSet<String>, duckdb::Error> {
    let mut stmt = conn.prepare("SELECT name FROM duckdb_variables()")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// Cached replay state for the currently materialised prefix.
struct PrefixCache {
    snapshot_revision: u64,
    prefix_sqls: Vec<String>,
    created_objects: Vec<PrefixObject>,
    stale: bool,
}

/// Normalised key matching a pre-loaded literal file-reader call.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileCallKey {
    func_lower: String,
    literal: String,
    options_norm: String,
}

/// State attached to [`crate::WarmPreview`] when opened from a Protocol DB.
pub(crate) struct ProtocolPreviewState {
    snapshot_revision: u64,
    later_in_place_tables: BTreeSet<String>,
    /// Non-internal tables and successfully recreated views loaded from
    /// `db_path` and `upstream` (lowercased).
    loaded_tables: BTreeSet<String>,
    /// Requested views from `db_path` that failed to recreate inside the locked
    /// preview sandbox (lowercased).
    unpreviewable_views: BTreeSet<String>,
    /// Pristine base tables that must be shadowed before a prefix statement
    /// replaces or overwrites them (lowercased).
    base_tables: BTreeSet<String>,
    baseline_variables: BTreeSet<String>,
    preloaded_files: Vec<(FileCallKey, String)>,
    params: BTreeMap<String, String>,
    prefix_cache: Option<PrefixCache>,
    cached_functions: Mutex<Option<Vec<String>>>,
}

/// Canonicalise the nearest existing ancestor directory of `path` and re-attach
/// remaining components so symlinked and not-yet-created paths share one key.
fn canonical_db_key(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            return rest.iter().rev().fold(real, |p, part| p.join(part));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                at = if parent.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    parent
                };
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// SQL token kind used by the local file-reader scanner, `getenv` rewriter,
/// and prefix statement validator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokKind {
    Ident,
    Number,
    SingleQuoted,
    DoubleQuoted,
    BacktickQuoted,
    DollarQuoted,
    LParen,
    RParen,
    Comma,
    Semicolon,
    Dot,
    Other,
}

/// One comment-free token with its byte range in the source SQL.
#[derive(Clone, Debug)]
struct Tok {
    kind: TokKind,
    start: usize,
    end: usize,
    /// True when a `SingleQuoted` literal uses PostgreSQL/DuckDB `E'...'` escapes.
    escape_str: bool,
}

/// Scan `sql` into comment-free tokens preserving exact byte spans.
fn lex_sql(sql: &str) -> Vec<Tok> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment.
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment.
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // PostgreSQL/DuckDB escape string literal `E'...'` or `e'...'`.
        if matches!(b, b'e' | b'E') && i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
            let start = i;
            i += 2;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        i += sql[i..].chars().next().map_or(1, char::len_utf8);
                    }
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < bytes.len() && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            tokens.push(Tok {
                kind: TokKind::SingleQuoted,
                start,
                end: i,
                escape_str: true,
            });
            continue;
        }
        if matches!(b, b'\'' | b'"' | b'`') {
            let quote_byte = b;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == quote_byte {
                    i += 1;
                    if i < bytes.len() && bytes[i] == quote_byte {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            let kind = match quote_byte {
                b'\'' => TokKind::SingleQuoted,
                b'"' => TokKind::DoubleQuoted,
                _ => TokKind::BacktickQuoted,
            };
            tokens.push(Tok {
                kind,
                start,
                end: i,
                escape_str: false,
            });
            continue;
        }
        if b == b'$' {
            if let Some(tag) = dollar_quote_tag(&sql[i..]) {
                let start = i;
                i += tag.len();
                if let Some(rel_end) = sql[i..].find(tag) {
                    i += rel_end + tag.len();
                } else {
                    i = bytes.len();
                }
                tokens.push(Tok {
                    kind: TokKind::DollarQuoted,
                    start,
                    end: i,
                    escape_str: false,
                });
                continue;
            }
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            tokens.push(Tok {
                kind: TokKind::Ident,
                start,
                end: i,
                escape_str: false,
            });
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                i += 2;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                let exp_start = i;
                let mut j = i + 1;
                if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
                    j += 1;
                }
                if j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                } else {
                    i = exp_start;
                }
            }
            tokens.push(Tok {
                kind: TokKind::Number,
                start,
                end: i,
                escape_str: false,
            });
            continue;
        }
        let kind = match b {
            b'(' => TokKind::LParen,
            b')' => TokKind::RParen,
            b',' => TokKind::Comma,
            b';' => TokKind::Semicolon,
            b'.' => TokKind::Dot,
            _ => TokKind::Other,
        };
        let step = sql[i..].chars().next().map_or(1, char::len_utf8);
        tokens.push(Tok {
            kind,
            start: i,
            end: i + step,
            escape_str: false,
        });
        i += step;
    }

    tokens
}

fn dollar_quote_tag(rest: &str) -> Option<&str> {
    let bytes = rest.as_bytes();
    if bytes.first() != Some(&b'$') {
        return None;
    }
    let mut i = 1;
    if i < bytes.len() && bytes[i] == b'$' {
        return Some(&rest[..2]);
    }
    if i >= bytes.len() || !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        return None;
    }
    i += 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    (i < bytes.len() && bytes[i] == b'$').then_some(&rest[..=i])
}

/// Unescape a single-quoted SQL string literal token (including `E'...'`).
fn unescape_single_quoted(sql: &str, tok: &Tok) -> Option<String> {
    let raw = &sql[tok.start..tok.end];
    let inner = if tok.escape_str {
        raw.get(2..)?.strip_suffix('\'')?
    } else {
        raw.strip_prefix('\'')?.strip_suffix('\'')?
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if tok.escape_str && ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('\'') => out.push('\''),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else if ch == '\'' && chars.peek() == Some(&'\'') {
            chars.next();
            out.push('\'');
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// Unquote a SQL identifier token (`name`, `"name"`, or `` `name` ``).
fn unquote_ident(sql: &str, tok: &Tok) -> String {
    let raw = &sql[tok.start..tok.end];
    match tok.kind {
        TokKind::DoubleQuoted => raw
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .map_or_else(|| raw.to_owned(), |inner| inner.replace("\"\"", "\"")),
        TokKind::BacktickQuoted => raw
            .strip_prefix('`')
            .and_then(|s| s.strip_suffix('`'))
            .map_or_else(|| raw.to_owned(), |inner| inner.replace("``", "`")),
        _ => raw.to_owned(),
    }
}

/// Find the token index of the matching `)` for the `(` at `lparen_idx`.
fn matching_rparen(tokens: &[Tok], lparen_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(lparen_idx) {
        match tok.kind {
            TokKind::LParen => depth += 1,
            TokKind::RParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

/// Normalise option tokens after a file reader's first argument so formatting
/// differences do not prevent matching the pre-loaded rewrite key.
fn normalise_options(sql: &str, opt_tokens: &[Tok]) -> String {
    opt_tokens
        .iter()
        .map(|tok| {
            let slice = &sql[tok.start..tok.end];
            if tok.kind == TokKind::Ident {
                slice.to_ascii_lowercase()
            } else {
                slice.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\x1f")
}

/// A matched literal `read_csv`, `read_parquet`, `read_json_auto`, or `read_xlsx` call.
struct FoundFileCall {
    key: FileCallKey,
    func_raw: String,
    options_sql: Option<String>,
}

fn is_local_reader_fn(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "read_csv" | "read_parquet" | "read_json_auto" | "read_xlsx"
    )
}

/// Strictly validate reader options after the first path literal to
/// `key = <literal>` pairs (allowing strings, booleans, `NULL`, numbers,
/// lists, and structs of literals, rejecting subqueries and function calls)
/// and rebuild the SQL fragment solely from validated tokens.
fn validate_and_rebuild_reader_options(sql: &str, opt_tokens: &[Tok]) -> Option<String> {
    if opt_tokens.is_empty() {
        return Some(String::new());
    }
    let mut idx = 0;
    let mut rebuilt = String::new();
    while idx < opt_tokens.len() {
        if opt_tokens[idx].kind != TokKind::Comma {
            return None;
        }
        idx += 1;
        let key_tok = opt_tokens.get(idx)?;
        if key_tok.kind != TokKind::Ident {
            return None;
        }
        let key = &sql[key_tok.start..key_tok.end];
        idx += 1;
        let assign_tok = opt_tokens.get(idx)?;
        if assign_tok.kind != TokKind::Other {
            return None;
        }
        match &sql[assign_tok.start..assign_tok.end] {
            "=" => idx += 1,
            ":" => {
                let eq = opt_tokens.get(idx + 1)?;
                if eq.kind != TokKind::Other
                    || eq.start != assign_tok.end
                    || &sql[eq.start..eq.end] != "="
                {
                    return None;
                }
                idx += 2;
            }
            _ => return None,
        }
        let value_sql = parse_literal_option_value(sql, opt_tokens, &mut idx)?;
        rebuilt.push_str(", ");
        rebuilt.push_str(key);
        rebuilt.push_str(" = ");
        rebuilt.push_str(&value_sql);
    }
    Some(rebuilt)
}

/// Parse one literal option value (string, boolean, `NULL`, signed/unsigned
/// number, list of literals, or struct of literal values) from `tokens`.
fn parse_literal_option_value(sql: &str, tokens: &[Tok], idx: &mut usize) -> Option<String> {
    let tok = tokens.get(*idx)?;
    match tok.kind {
        TokKind::SingleQuoted => {
            *idx += 1;
            Some(sql[tok.start..tok.end].to_owned())
        }
        TokKind::Number => {
            *idx += 1;
            Some(sql[tok.start..tok.end].to_owned())
        }
        TokKind::Ident => {
            let word = &sql[tok.start..tok.end];
            if word.eq_ignore_ascii_case("true")
                || word.eq_ignore_ascii_case("false")
                || word.eq_ignore_ascii_case("null")
            {
                *idx += 1;
                Some(word.to_ascii_lowercase())
            } else {
                None
            }
        }
        TokKind::Other => match &sql[tok.start..tok.end] {
            sign @ ("+" | "-") => {
                let num = tokens.get(*idx + 1)?;
                if num.kind != TokKind::Number {
                    return None;
                }
                *idx += 2;
                Some(format!("{sign}{}", &sql[num.start..num.end]))
            }
            "[" => {
                *idx += 1;
                let mut items = Vec::new();
                if tokens
                    .get(*idx)
                    .is_some_and(|t| t.kind == TokKind::Other && &sql[t.start..t.end] == "]")
                {
                    *idx += 1;
                    return Some("[]".to_owned());
                }
                loop {
                    items.push(parse_literal_option_value(sql, tokens, idx)?);
                    let next = tokens.get(*idx)?;
                    if next.kind == TokKind::Comma {
                        *idx += 1;
                        continue;
                    }
                    if next.kind == TokKind::Other && &sql[next.start..next.end] == "]" {
                        *idx += 1;
                        break;
                    }
                    return None;
                }
                Some(format!("[{}]", items.join(", ")))
            }
            "{" => {
                *idx += 1;
                let mut fields = Vec::new();
                if tokens
                    .get(*idx)
                    .is_some_and(|t| t.kind == TokKind::Other && &sql[t.start..t.end] == "}")
                {
                    *idx += 1;
                    return Some("{}".to_owned());
                }
                loop {
                    let field_key = tokens.get(*idx)?;
                    if !matches!(field_key.kind, TokKind::SingleQuoted | TokKind::Ident) {
                        return None;
                    }
                    let key_sql = sql[field_key.start..field_key.end].to_owned();
                    *idx += 1;
                    let colon = tokens.get(*idx)?;
                    if colon.kind != TokKind::Other || &sql[colon.start..colon.end] != ":" {
                        return None;
                    }
                    *idx += 1;
                    let val_sql = parse_literal_option_value(sql, tokens, idx)?;
                    fields.push(format!("{key_sql}: {val_sql}"));
                    let next = tokens.get(*idx)?;
                    if next.kind == TokKind::Comma {
                        *idx += 1;
                        continue;
                    }
                    if next.kind == TokKind::Other && &sql[next.start..next.end] == "}" {
                        *idx += 1;
                        break;
                    }
                    return None;
                }
                Some(format!("{{{}}}", fields.join(", ")))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Parse a file-reader call starting at token index `i` if it is a bare
/// `read_csv`, `read_parquet`, `read_json_auto`, or `read_xlsx` whose first
/// argument is a single-quoted string literal. Returns `(FoundFileCall, call_start, call_end)`.
fn match_file_call(sql: &str, tokens: &[Tok], i: usize) -> Option<(FoundFileCall, usize, usize)> {
    let tok = tokens.get(i)?;
    if tok.kind != TokKind::Ident {
        return None;
    }
    if i > 0 && tokens[i - 1].kind == TokKind::Dot {
        return None;
    }
    let func_raw = &sql[tok.start..tok.end];
    if !is_local_reader_fn(func_raw) {
        return None;
    }
    if tokens.get(i + 1)?.kind != TokKind::LParen {
        return None;
    }
    let rparen = matching_rparen(tokens, i + 1)?;
    let arg_tokens = &tokens[i + 2..rparen];
    let first = arg_tokens.first()?;
    if first.kind != TokKind::SingleQuoted {
        return None;
    }
    if let Some(second) = arg_tokens.get(1) {
        if second.kind != TokKind::Comma {
            return None;
        }
    }
    let literal = unescape_single_quoted(sql, first)?;
    let opts = &arg_tokens[1..];
    let options_norm = normalise_options(sql, opts);
    let options_sql = validate_and_rebuild_reader_options(sql, opts);
    let call_end = tokens[rparen].end;
    Some((
        FoundFileCall {
            key: FileCallKey {
                func_lower: func_raw.to_ascii_lowercase(),
                literal,
                options_norm,
            },
            func_raw: func_raw.to_owned(),
            options_sql,
        },
        tok.start,
        call_end,
    ))
}

/// Whether `sql` holds a literal `read_xlsx` call. The function comes with
/// DuckDB's `excel` extension, so the preview loads that before it is locked.
fn reads_a_workbook(sql: &str) -> bool {
    let tokens = lex_sql(sql);
    (0..tokens.len()).any(|i| {
        match_file_call(sql, &tokens, i)
            .is_some_and(|(call, _, _)| call.key.func_lower == "read_xlsx")
    })
}

/// Canonicalise `protocol_dir` and `granted_paths` into allowed reader roots.
fn canonical_reader_roots(protocol_dir: Option<&Path>, granted_paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut canon_roots: Vec<PathBuf> = Vec::new();
    if let Some(dir) = protocol_dir {
        if let Ok(canon) = std::fs::canonicalize(dir) {
            canon_roots.push(canon);
        }
    }
    for granted in granted_paths {
        if let Ok(canon) = std::fs::canonicalize(granted) {
            canon_roots.push(canon);
        }
    }
    canon_roots
}

/// Split a glob path into its non-glob directory prefix and wildcard suffix.
/// Returns `None` if a `..` component appears after the first wildcard.
fn split_glob_prefix(resolved: &Path) -> Option<(PathBuf, Vec<Component<'_>>)> {
    let mut prefix = PathBuf::new();
    let mut suffix_parts = Vec::new();
    let mut hit_glob = false;
    for comp in resolved.components() {
        if !hit_glob {
            let text = comp.as_os_str().to_string_lossy();
            if text.contains(['*', '?', '[']) {
                hit_glob = true;
                suffix_parts.push(comp);
            } else {
                prefix.push(comp);
            }
        } else {
            if matches!(comp, Component::ParentDir) {
                return None;
            }
            suffix_parts.push(comp);
        }
    }
    Some((prefix, suffix_parts))
}

/// Whether DuckDB, given `path` as it is written, reads the file at `canon` once
/// and no other.
fn reads_that_file_alone(conn: &Connection, path: &Path, canon: &Path) -> bool {
    let read = || -> duckdb::Result<Vec<String>> {
        conn.prepare("SELECT file FROM glob(?)")?
            .query_map([path.to_string_lossy()], |r| r.get(0))?
            .collect()
    };
    let is_the_file =
        |found: &String| std::fs::canonicalize(found).is_ok_and(|found| found == canon);
    read().is_ok_and(|read| matches!(&read[..], [only] if is_the_file(only)))
}

/// `canon` written so DuckDB reads that one file, whatever pattern characters its
/// folders' names hold. The pattern characters are escaped when the path as it
/// stands would read another file. An escaped path is found by listing the folder
/// above, which the App Sandbox may refuse, so it is not the first choice.
fn as_one_file(conn: &Connection, canon: &Path) -> String {
    let path = canon.to_string_lossy();
    if !path.contains(['*', '?', '[']) || reads_that_file_alone(conn, canon, canon) {
        return path.into_owned();
    }
    escaped(&path)
}

/// The plain path of the file `literal` names when it is a path written as a
/// pattern, as a load step writes a source in a folder named `data [2024]`
/// ([`crate::file_pattern`]), and that file is there. The preview then reads it
/// as it reads any one file, by its own grant and without listing the folder
/// above.
fn one_file_named(literal: &str, protocol_dir: Option<&Path>) -> Option<PathBuf> {
    let plain = PathBuf::from(path_read_by(literal)?);
    let file = match protocol_dir {
        Some(base) => base.join(plain),
        None => plain,
    };
    (file.is_absolute() && file.is_file()).then_some(file)
}

/// The file at `resolved`, when its name holds pattern characters and DuckDB
/// would still read that file and no other, as it does a file in a folder named
/// `data [2024]`. `None` when the name matches another file, which is what a run
/// would read, or when the file is outside `canon_roots`.
fn file_named_like_a_pattern(
    conn: &Connection,
    resolved: &Path,
    canon_roots: &[PathBuf],
) -> Option<PathBuf> {
    let canon = std::fs::canonicalize(resolved).ok()?;
    if !canon.is_file() || !canon_roots.iter().any(|root| canon.starts_with(root)) {
        return None;
    }
    reads_that_file_alone(conn, resolved, &canon).then_some(canon)
}

/// Resolve literal local file-reader calls (`read_csv`, `read_parquet`,
/// `read_json_auto`, `read_xlsx`) inside `protocol_dir` or `granted_paths` and return
/// sorted, deduplicated `(canonical_path, mtime_nanos, len)` stamps for matched
/// files. Globs are expanded via `conn` when provided.
#[must_use]
pub fn local_reader_file_stamps(
    conn: Option<&Connection>,
    sql: &str,
    protocol_dir: Option<&Path>,
    granted_paths: &[PathBuf],
) -> Vec<(PathBuf, Option<u128>, u64)> {
    if sql.is_empty() {
        return Vec::new();
    }
    let canon_roots = canonical_reader_roots(protocol_dir, granted_paths);
    if canon_roots.is_empty() {
        return Vec::new();
    }
    let tokens = lex_sql(sql);
    let mut stamps: BTreeMap<PathBuf, (Option<u128>, u64)> = BTreeMap::new();
    let record_file = |path: &Path, out: &mut BTreeMap<PathBuf, (Option<u128>, u64)>| {
        let Ok(canon) = std::fs::canonicalize(path) else {
            return;
        };
        if !canon_roots.iter().any(|root| canon.starts_with(root)) {
            return;
        }
        let Ok(meta) = std::fs::metadata(&canon) else {
            return;
        };
        if !meta.is_file() {
            return;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos());
        out.insert(canon, (mtime, meta.len()));
    };

    let mut i = 0;
    while i < tokens.len() {
        let Some((call, _, call_end)) = match_file_call(sql, &tokens, i) else {
            i += 1;
            continue;
        };
        let literal = call.key.literal;
        if literal.is_empty() || literal.contains("://") {
            i += 1;
            continue;
        }
        let raw_path = Path::new(&literal);
        let resolved = if raw_path.is_absolute() {
            raw_path.to_path_buf()
        } else if let Some(base) = protocol_dir {
            base.join(raw_path)
        } else {
            i += 1;
            continue;
        };
        let one_file = one_file_named(&literal, protocol_dir);
        let is_glob = one_file.is_none()
            && literal.contains(['*', '?', '['])
            && conn
                .and_then(|c| file_named_like_a_pattern(c, &resolved, &canon_roots))
                .is_none();
        if !is_glob {
            record_file(one_file.as_deref().unwrap_or(&resolved), &mut stamps);
        } else if let (Some(c), Some((prefix, suffix_parts))) = (conn, split_glob_prefix(&resolved))
        {
            if let Ok(canon_prefix) = std::fs::canonicalize(&prefix) {
                if canon_roots
                    .iter()
                    .any(|root| canon_prefix.starts_with(root))
                {
                    let canon_glob = suffix_parts
                        .into_iter()
                        .fold(canon_prefix, |p, comp| p.join(comp));
                    let glob_str = canon_glob.to_string_lossy().into_owned();
                    if let Ok(mut stmt) = c.prepare("SELECT file FROM glob(?)") {
                        if let Ok(rows) = stmt.query_map([&glob_str], |r| r.get::<_, String>(0)) {
                            for matched in rows.flatten() {
                                record_file(Path::new(&matched), &mut stamps);
                            }
                        }
                    }
                }
            }
        }
        while i < tokens.len() && tokens[i].start < call_end {
            i += 1;
        }
    }

    stamps
        .into_iter()
        .map(|(path, (mtime, len))| (path, mtime, len))
        .collect()
}

/// Resolve and containment-check a literal file path or glob against
/// canonicalised `roots` (`protocol_dir` and `granted_paths`).
///
/// Returns `Ok(Some((duckdb_path_str, byte_size)))` when the target sits
/// inside an allowed root, `Ok(None)` when it should be left untouched so
/// locked DuckDB refuses it, and `Err(PreviewRefusal::TooLarge)` when adding
/// its bytes would exceed `file_limit`.
fn check_local_reader_target(
    conn: &Connection,
    literal: &str,
    protocol_dir: Option<&Path>,
    canon_roots: &[PathBuf],
    cumulative_bytes: u64,
    file_limit: u64,
) -> Result<Option<(String, u64)>, PreviewRefusal> {
    if canon_roots.is_empty() || literal.is_empty() || literal.contains("://") {
        return Ok(None);
    }
    let raw_path = Path::new(literal);
    let resolved = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        let Some(base) = protocol_dir else {
            return Ok(None);
        };
        base.join(raw_path)
    };
    let one_file = one_file_named(literal, protocol_dir);
    let is_glob = one_file.is_none()
        && literal.contains(['*', '?', '['])
        && file_named_like_a_pattern(conn, &resolved, canon_roots).is_none();
    if !is_glob {
        let Ok(canon) = std::fs::canonicalize(one_file.as_deref().unwrap_or(&resolved)) else {
            return Ok(None);
        };
        if !canon_roots.iter().any(|root| canon.starts_with(root)) {
            return Ok(None);
        }
        let Ok(meta) = std::fs::metadata(&canon) else {
            return Ok(None);
        };
        if !meta.is_file() {
            return Ok(None);
        }
        let total = cumulative_bytes.saturating_add(meta.len());
        if total > file_limit {
            return Err(PreviewRefusal::TooLarge { bytes: total });
        }
        return Ok(Some((as_one_file(conn, &canon), meta.len())));
    }

    let Some((prefix, suffix_parts)) = split_glob_prefix(&resolved) else {
        return Ok(None);
    };
    let Ok(canon_prefix) = std::fs::canonicalize(&prefix) else {
        return Ok(None);
    };
    if !canon_roots
        .iter()
        .any(|root| canon_prefix.starts_with(root))
    {
        return Ok(None);
    }
    let canon_glob = suffix_parts
        .into_iter()
        .fold(canon_prefix, |p, comp| p.join(comp));
    let glob_str = canon_glob.to_string_lossy().into_owned();
    let mut stmt = match conn.prepare("SELECT file FROM glob(?)") {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    let matches: Vec<String> = match stmt.query_map([&glob_str], |r| r.get::<_, String>(0)) {
        Ok(rows) => match rows.collect::<Result<Vec<String>, _>>() {
            Ok(list) => list,
            Err(_) => return Ok(None),
        },
        Err(_) => return Ok(None),
    };
    if matches.is_empty() {
        return Ok(None);
    }
    let mut added: u64 = 0;
    for matched in matches {
        let Ok(canon_file) = std::fs::canonicalize(&matched) else {
            return Ok(None);
        };
        if !canon_roots.iter().any(|root| canon_file.starts_with(root)) {
            return Ok(None);
        }
        let Ok(meta) = std::fs::metadata(&canon_file) else {
            return Ok(None);
        };
        if !meta.is_file() {
            return Ok(None);
        }
        added = added.saturating_add(meta.len());
        let total = cumulative_bytes.saturating_add(added);
        if total > file_limit {
            return Err(PreviewRefusal::TooLarge { bytes: total });
        }
    }
    Ok(Some((glob_str, added)))
}

/// Pre-load literal local file-reader calls in `step_sql` whose paths sit inside
/// `protocol_dir` or `granted_paths` into internal `__bf_file_<n>` tables.
fn preload_step_files(
    conn: &Connection,
    step_sql: &str,
    protocol_dir: Option<&Path>,
    granted_paths: &[PathBuf],
    file_limit: u64,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<Vec<(FileCallKey, String)>, PreviewRefusal> {
    if step_sql.is_empty() {
        return Ok(Vec::new());
    }
    let canon_roots = canonical_reader_roots(protocol_dir, granted_paths);
    if canon_roots.is_empty() {
        return Ok(Vec::new());
    }

    let tokens = lex_sql(step_sql);
    let mut mappings: Vec<(FileCallKey, String)> = Vec::new();
    let mut cumulative_bytes: u64 = 0;

    let mut i = 0;
    while i < tokens.len() {
        let Some((call, _, call_end)) = match_file_call(step_sql, &tokens, i) else {
            i += 1;
            continue;
        };
        let Some(options_sql) = call.options_sql.as_deref() else {
            // Skip past rejected options so inner reader calls inside a
            // disallowed option expression are not pre-loaded either.
            while i < tokens.len() && tokens[i].start < call_end {
                i += 1;
            }
            continue;
        };
        if mappings.iter().any(|(k, _)| *k == call.key) {
            i += 1;
            continue;
        }
        let Some((resolved_arg, added_bytes)) = check_local_reader_target(
            conn,
            &call.key.literal,
            protocol_dir,
            &canon_roots,
            cumulative_bytes,
            file_limit,
        )?
        else {
            i += 1;
            continue;
        };
        let table_name = format!("{INTERNAL_PREFIX}file_{}", mappings.len());
        let escaped_arg = resolved_arg.replace('\'', "''");
        let ddl = format!(
            "CREATE TABLE {} AS SELECT * FROM {}('{escaped_arg}'{options_sql});",
            quote(&table_name),
            call.func_raw
        );
        if crate::sql_gate::probe_statement_count(&ddl, "preload reader") != Ok(1) {
            i += 1;
            continue;
        }
        conn.execute_batch(&ddl).map_err(refused)?;
        cumulative_bytes = cumulative_bytes.saturating_add(added_bytes);
        mappings.push((call.key, quote(&table_name)));
        i += 1;
    }
    Ok(mappings)
}

/// Apply pre-loaded file-reader replacements and `getenv('ARC_PARAM_*')`
/// substitutions to `sql`.
fn substitute_sql(
    sql: &str,
    preloaded_files: &[(FileCallKey, String)],
    params: &BTreeMap<String, String>,
) -> String {
    if preloaded_files.is_empty() && params.is_empty() {
        return sql.to_owned();
    }
    let tokens = lex_sql(sql);
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if !preloaded_files.is_empty() {
            if let Some((call, start, end)) = match_file_call(sql, &tokens, i) {
                if let Some((_, replacement)) = preloaded_files.iter().find(|(k, _)| *k == call.key)
                {
                    replacements.push((start, end, replacement.clone()));
                    // Advance past this matched call so inner tokens are skipped.
                    while i < tokens.len() && tokens[i].start < end {
                        i += 1;
                    }
                    continue;
                }
            }
        }
        if !params.is_empty() {
            if let Some((start, end, replacement, next_i)) =
                match_getenv_param(sql, &tokens, i, params)
            {
                replacements.push((start, end, replacement));
                i = next_i;
                continue;
            }
        }
        i += 1;
    }
    if replacements.is_empty() {
        return sql.to_owned();
    }
    let mut out = sql.to_owned();
    for (start, end, replacement) in replacements.into_iter().rev() {
        out.replace_range(start..end, &replacement);
    }
    out
}

/// Match a bare `getenv('ARC_PARAM_<key>')` call at token `i` when `<key>` is
/// present in `params`, returning `(call_start, call_end, sql_literal, next_i)`.
fn match_getenv_param(
    sql: &str,
    tokens: &[Tok],
    i: usize,
    params: &BTreeMap<String, String>,
) -> Option<(usize, usize, String, usize)> {
    let tok = tokens.get(i)?;
    if tok.kind != TokKind::Ident {
        return None;
    }
    if i > 0 && tokens[i - 1].kind == TokKind::Dot {
        return None;
    }
    if !sql[tok.start..tok.end].eq_ignore_ascii_case("getenv") {
        return None;
    }
    if tokens.get(i + 1)?.kind != TokKind::LParen {
        return None;
    }
    let rparen = matching_rparen(tokens, i + 1)?;
    if rparen != i + 3 || tokens[i + 2].kind != TokKind::SingleQuoted {
        return None;
    }
    let var_name = unescape_single_quoted(sql, &tokens[i + 2])?;
    let param_key = var_name.strip_prefix("ARC_PARAM_")?;
    let val = params.get(param_key)?;
    let escaped = val.replace('\'', "''");
    Some((
        tok.start,
        tokens[rparen].end,
        format!("'{escaped}'"),
        rparen + 1,
    ))
}

/// Target metadata extracted from a `CREATE ... TABLE` prefix statement.
#[derive(Clone, Debug)]
struct TableTarget {
    name: String,
    is_temp: bool,
    is_if_not_exists: bool,
}

/// One validated sub-statement from a [`PrefixStatement`].
struct ValidatedPrefixStmt {
    sql: String,
    target_table: Option<TableTarget>,
}

/// Split `sql` into individual statements on top-level `;` tokens, verify each
/// is an allowed DDL/session statement (`CREATE [OR REPLACE] [TEMP|TEMPORARY]
/// {TABLE|VIEW|MACRO|TYPE}` or `SET VARIABLE`), and extract any target table
/// created or replaced by `CREATE ... TABLE`. A statement [`already_so`] says
/// the preview has no need to run is left out.
fn split_and_validate_prefix(
    sql: &str,
    loaded_extensions: &BTreeSet<String>,
) -> Result<Vec<ValidatedPrefixStmt>, PreviewRefusal> {
    let tokens = lex_sql(sql);
    let mut chunks: Vec<&[Tok]> = Vec::new();
    let mut chunk_start = 0;
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.kind == TokKind::Semicolon {
            if chunk_start < idx {
                chunks.push(&tokens[chunk_start..idx]);
            }
            chunk_start = idx + 1;
        }
    }
    if chunk_start < tokens.len() {
        chunks.push(&tokens[chunk_start..]);
    }
    let mut out = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        if already_so(sql, chunk, loaded_extensions) {
            continue;
        }
        let target_table = validate_prefix_chunk(sql, chunk)?;
        let stmt_sql = sql[chunk[0].start..chunk[chunk.len() - 1].end].to_owned();
        if crate::sql_gate::probe_statement_count(&stmt_sql, "prefix statement") != Ok(1) {
            return Err(PreviewRefusal::Engine(format!(
                "prefix statement could not be parsed as a single statement: `{stmt_sql}`"
            )));
        }
        out.push(ValidatedPrefixStmt {
            sql: stmt_sql,
            target_table,
        });
    }
    Ok(out)
}

fn is_kw(sql: &str, tok: &Tok, kw: &str) -> bool {
    tok.kind == TokKind::Ident && sql[tok.start..tok.end].eq_ignore_ascii_case(kw)
}

/// Whether the preview's connection is already as `chunk` would leave it, so the
/// statement is passed over rather than run: the connection's configuration is
/// locked, and it can neither install nor load an extension.
///
/// Two statements a load step starts with are so. `SET preserve_insertion_order
/// = true` is DuckDB's default, which the preview never changes; no other
/// setting, and no other value of this one, is passed over
/// (`a_preview_passes_over_one_setting_and_no_other` in `tests/warm_preview.rs`).
/// `INSTALL` or `LOAD` of an extension in `loaded_extensions` names one that was
/// loaded before the lock.
fn already_so(sql: &str, chunk: &[Tok], loaded_extensions: &BTreeSet<String>) -> bool {
    match chunk {
        [set, name, equals, value] => {
            is_kw(sql, set, "set")
                && is_kw(sql, name, "preserve_insertion_order")
                && &sql[equals.start..equals.end] == "="
                && is_kw(sql, value, "true")
        }
        [verb, name] => {
            (is_kw(sql, verb, "install") || is_kw(sql, verb, "load"))
                && name.kind == TokKind::Ident
                && loaded_extensions.contains(&sql[name.start..name.end].to_ascii_lowercase())
        }
        _ => false,
    }
}

/// Refuse `sql` when it reads a SQLite file through `sqlite_scan`. The preview
/// pre-loads no SQLite file, and the read would otherwise end in DuckDB's own
/// error: a load step made in the managed edition has no leading `INSTALL
/// sqlite` for [`validate_prefix_chunk`] to refuse first
/// (`a_database_load_step_says_why_it_has_no_preview` in `tests/warm_preview.rs`).
fn refuse_sqlite_read(sql: &str) -> Result<(), PreviewRefusal> {
    let tokens = lex_sql(sql);
    let call = tokens
        .windows(2)
        .find(|pair| is_kw(sql, &pair[0], "sqlite_scan") && pair[1].kind == TokKind::LParen);
    call.map_or(Ok(()), |pair| Err(not_run_in_preview(sql, &pair[..1])))
}

/// The refusal of a leading statement the preview does not run, naming it by its
/// first words.
fn not_run_in_preview(sql: &str, chunk: &[Tok]) -> PreviewRefusal {
    // `CREATE OR REPLACE` says nothing until the word after it.
    let words = if chunk.get(1).is_some_and(|t| is_kw(sql, t, "or")) {
        4
    } else {
        2
    };
    let named = chunk
        .iter()
        .take(words)
        .map(|t| &sql[t.start..t.end])
        .collect::<Vec<_>>()
        .join(" ");
    PreviewRefusal::Engine(format!(
        "A preview does not run `{named}`. Run the Protocol to see this step's rows."
    ))
}

fn validate_prefix_chunk(sql: &str, chunk: &[Tok]) -> Result<Option<TableTarget>, PreviewRefusal> {
    let first = &chunk[0];
    if is_kw(sql, first, "set") {
        if chunk.get(1).is_some_and(|t| is_kw(sql, t, "variable")) {
            return Ok(None);
        }
        return Err(not_run_in_preview(sql, chunk));
    }
    if is_kw(sql, first, "create") {
        let mut idx = 1;
        if chunk.get(idx).is_some_and(|t| is_kw(sql, t, "or"))
            && chunk.get(idx + 1).is_some_and(|t| is_kw(sql, t, "replace"))
        {
            idx += 2;
        }
        let mut is_temp = false;
        if chunk
            .get(idx)
            .is_some_and(|t| is_kw(sql, t, "temp") || is_kw(sql, t, "temporary"))
        {
            is_temp = true;
            idx += 1;
        }
        if let Some(kind_tok) = chunk.get(idx) {
            let is_table = is_kw(sql, kind_tok, "table");
            if is_table
                || is_kw(sql, kind_tok, "view")
                || is_kw(sql, kind_tok, "macro")
                || is_kw(sql, kind_tok, "type")
            {
                let target = is_table
                    .then(|| extract_create_table_target(sql, &chunk[idx + 1..], is_temp))
                    .flatten();
                return Ok(target);
            }
        }
    }
    Err(not_run_in_preview(sql, chunk))
}

/// Extract target table name and `TEMP` / `IF NOT EXISTS` flags following
/// `CREATE ... TABLE`.
fn extract_create_table_target(sql: &str, rest: &[Tok], is_temp_kw: bool) -> Option<TableTarget> {
    let mut idx = 0;
    let mut is_if_not_exists = false;
    if rest.get(idx).is_some_and(|t| is_kw(sql, t, "if"))
        && rest.get(idx + 1).is_some_and(|t| is_kw(sql, t, "not"))
        && rest.get(idx + 2).is_some_and(|t| is_kw(sql, t, "exists"))
    {
        is_if_not_exists = true;
        idx += 3;
    }
    // Capture qualifiers such as `main.orders` or `temp.main.orders`.
    let mut parts: Vec<String> = Vec::new();
    while let Some(tok) = rest.get(idx) {
        if matches!(
            tok.kind,
            TokKind::Ident | TokKind::DoubleQuoted | TokKind::BacktickQuoted
        ) {
            parts.push(unquote_ident(sql, tok));
            if rest.get(idx + 1).is_some_and(|t| t.kind == TokKind::Dot) {
                idx += 2;
                continue;
            }
            break;
        }
        break;
    }
    let name = parts.pop()?;
    let is_temp = is_temp_kw
        || parts
            .first()
            .is_some_and(|db| db.eq_ignore_ascii_case("temp"));
    Some(TableTarget {
        name,
        is_temp,
        is_if_not_exists,
    })
}

/// Inspect `sql` without failing on disallowed statements to collect
/// `CREATE ... TABLE` target flags for the in-place guard.
fn create_targets_in_sql(sql: &str) -> Vec<TableTarget> {
    let tokens = lex_sql(sql);
    let mut targets = Vec::new();
    let mut chunk_start = 0;
    let inspect_chunk = |chunk: &[Tok], out: &mut Vec<TableTarget>| {
        if chunk.is_empty() || !is_kw(sql, &chunk[0], "create") {
            return;
        }
        let mut idx = 1;
        if chunk.get(idx).is_some_and(|t| is_kw(sql, t, "or"))
            && chunk.get(idx + 1).is_some_and(|t| is_kw(sql, t, "replace"))
        {
            idx += 2;
        }
        let mut is_temp = false;
        if chunk
            .get(idx)
            .is_some_and(|t| is_kw(sql, t, "temp") || is_kw(sql, t, "temporary"))
        {
            is_temp = true;
            idx += 1;
        }
        if chunk.get(idx).is_some_and(|t| is_kw(sql, t, "table")) {
            if let Some(target) = extract_create_table_target(sql, &chunk[idx + 1..], is_temp) {
                out.push(target);
            }
        }
    };
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.kind == TokKind::Semicolon {
            inspect_chunk(&tokens[chunk_start..idx], &mut targets);
            chunk_start = idx + 1;
        }
    }
    inspect_chunk(&tokens[chunk_start..], &mut targets);
    targets
}

/// Reset any variable currently set in DuckDB that is absent from `baseline`.
fn reset_extra_variables(conn: &Connection, baseline: &BTreeSet<String>) {
    if let Ok(current) = capture_variables(conn) {
        for var in current.difference(baseline) {
            let _ = conn.execute_batch(&format!("RESET VARIABLE {};", quote(var)));
        }
    }
}

/// Qualify a base or shadow table in the in-memory database's `main` schema so
/// a `temp.main` table of the same name cannot shadow snapshot or restore.
fn base_qualified(name: &str) -> String {
    format!("{}.{}.{}", quote("memory"), quote("main"), quote(name))
}

/// Tear down previously created prefix objects in dependency-safe order,
/// restoring shadowed base tables from their `__bf_base_*` copies.
fn teardown_prefix_objects(
    conn: &Connection,
    objects: &[PrefixObject],
    baseline_variables: &BTreeSet<String>,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<(), PreviewRefusal> {
    for obj in objects {
        if let PrefixObject::Variable(var) = obj {
            let _ = conn.execute_batch(&format!("RESET VARIABLE {};", quote(var)));
        }
    }
    reset_extra_variables(conn, baseline_variables);
    for obj in objects.iter().rev() {
        if let PrefixObject::Macro(name) = obj {
            conn.execute_batch(&format!("DROP MACRO IF EXISTS {};", name.qualified()))
                .map_err(refused)?;
        }
    }
    for obj in objects.iter().rev() {
        if let PrefixObject::TableMacro(name) = obj {
            conn.execute_batch(&format!("DROP MACRO TABLE IF EXISTS {};", name.qualified()))
                .map_err(refused)?;
        }
    }
    for obj in objects.iter().rev() {
        if let PrefixObject::View(name) = obj {
            conn.execute_batch(&format!("DROP VIEW IF EXISTS {};", name.qualified()))
                .map_err(refused)?;
        }
    }
    for obj in objects.iter().rev() {
        if let PrefixObject::Table(name) = obj {
            conn.execute_batch(&format!("DROP TABLE IF EXISTS {};", name.qualified()))
                .map_err(refused)?;
        }
    }
    for obj in objects.iter().rev() {
        if let PrefixObject::ShadowedTable(name) = obj {
            let shadow = format!("{INTERNAL_PREFIX}base_{}", name.to_lowercase());
            conn.execute_batch(&format!(
                "CREATE OR REPLACE TABLE {} AS SELECT * FROM {}; DROP TABLE IF EXISTS {};",
                base_qualified(name),
                base_qualified(&shadow),
                base_qualified(&shadow)
            ))
            .map_err(refused)?;
        }
    }
    for obj in objects.iter().rev() {
        if let PrefixObject::Type(name) = obj {
            conn.execute_batch(&format!("DROP TYPE IF EXISTS {};", name.qualified()))
                .map_err(refused)?;
        }
    }
    Ok(())
}

/// Base tables copied from `__bf_src` and view DDLs deferred until post-lock.
struct CopiedProtocolDb {
    copied_tables: Vec<String>,
    views_to_create: Vec<(String, String)>,
}

/// Copy requested base tables from `db_path` (attached read-only as `__bf_src`)
/// and collect metadata definitions of any requested views (plus their
/// transitive view and base-table dependencies parsed without executing the
/// views), unconditionally detaching before returning and before releasing
/// `attach_mu`.
fn copy_protocol_db_tables(
    conn: &Connection,
    db_path: &Path,
    tables: &[String],
    stop: &PreviewStop,
    db_gate: &ProtocolDbGate,
) -> Result<CopiedProtocolDb, PreviewRefusal> {
    let attach_guard = db_gate.lock_attach();
    if db_gate.is_run_active() {
        return Err(PreviewRefusal::RunInProgress);
    }
    if stop.is_stopped() {
        return Err(PreviewRefusal::Superseded);
    }

    let mut attached = false;
    let (copy_res, fired) = {
        let watch = Watchdog::start(conn, PREVIEW_DEADLINE, stop.clone());
        let refused = |e: duckdb::Error| {
            watch
                .refusal(PREVIEW_DEADLINE)
                .unwrap_or_else(|| refusal(&e.to_string(), 0))
        };
        let res = (|| -> Result<CopiedProtocolDb, PreviewRefusal> {
            let escaped = db_path.to_string_lossy().replace('\'', "''");
            conn.execute_batch(&format!(
                "ATTACH '{escaped}' AS {SRC_DB_ALIAS} (READ_ONLY);"
            ))
            .map_err(refused)?;
            attached = true;

            let available_tables = list_src_relations(conn).map_err(refused)?;
            let available_views = list_src_views(conn).map_err(refused)?;
            let mut worklist: std::collections::VecDeque<String> = tables
                .iter()
                .filter(|name| !name.starts_with(INTERNAL_PREFIX))
                .cloned()
                .collect();
            let mut visited_tables = BTreeSet::new();
            let mut visited_views = BTreeSet::new();
            let mut copied = Vec::new();
            let mut views_to_create = Vec::new();

            while let Some(requested) = worklist.pop_front() {
                if requested.starts_with(INTERNAL_PREFIX) {
                    continue;
                }
                let lower = requested.to_lowercase();
                if let Some((schema, actual)) = available_tables.get(&lower) {
                    if visited_tables.insert(lower) {
                        let src_ref = if schema.eq_ignore_ascii_case("main") {
                            format!("{SRC_DB_ALIAS}.{}", quote(actual))
                        } else {
                            format!("{SRC_DB_ALIAS}.{}.{}", quote(schema), quote(actual))
                        };
                        conn.execute_batch(&format!(
                            "CREATE TABLE {} AS SELECT * FROM {src_ref};",
                            quote(actual)
                        ))
                        .map_err(refused)?;
                        copied.push(actual.clone());
                    }
                    continue;
                }
                if let Some((actual, view_sql)) = available_views.get(&lower) {
                    if visited_views.insert(lower) {
                        for dep in crate::sql_ast::read_tables_in_sql(conn, view_sql) {
                            let dep_lower = dep.to_lowercase();
                            if !visited_tables.contains(&dep_lower)
                                && !visited_views.contains(&dep_lower)
                            {
                                worklist.push_back(dep);
                            }
                        }
                        views_to_create.push((actual.clone(), view_sql.clone()));
                    }
                }
            }
            Ok(CopiedProtocolDb {
                copied_tables: copied,
                views_to_create,
            })
        })();
        (res, watch.refusal(PREVIEW_DEADLINE))
    };

    // Drop the watchdog before detaching so a fired stop/deadline does not
    // interrupt `DETACH`, and complete `DETACH` while still holding `attach_mu`.
    let detach_res = if attached {
        conn.execute_batch(&format!("DETACH {SRC_DB_ALIAS};"))
    } else {
        Ok(())
    };
    drop(attach_guard);

    if let Err(err) = copy_res {
        return Err(err);
    }
    if let Some(why) = fired {
        return Err(why);
    }
    if let Err(err) = detach_res {
        return Err(refusal(&err.to_string(), 0));
    }
    copy_res
}

/// Map lowercased view name -> `(view_name, sql)` for non-internal views in
/// `__bf_src.main`. Metadata lookup only: does not execute any view.
fn list_src_views(conn: &Connection) -> Result<HashMap<String, (String, String)>, duckdb::Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT view_name, sql FROM duckdb_views() \
         WHERE database_name = '{SRC_DB_ALIAS}' AND NOT internal AND schema_name = 'main'"
    ))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut map = HashMap::new();
    for row in rows {
        let (name, sql) = row?;
        map.insert(name.to_lowercase(), (name, sql));
    }
    Ok(map)
}

/// Recreate requested views strictly after `DETACH` and
/// [`lock_preview_connection`], retrying passes to resolve view-on-view order.
/// Returns `(created_views_lower, unpreviewable_views_lower)`.
fn recreate_views_post_lock(
    conn: &Connection,
    views: Vec<(String, String)>,
    watch: &Watchdog,
) -> Result<(BTreeSet<String>, BTreeSet<String>), PreviewRefusal> {
    let mut remaining = views;
    let mut created = BTreeSet::new();
    let mut unpreviewable = BTreeSet::new();

    while !remaining.is_empty() {
        let mut next_round = Vec::new();
        let mut made_progress = false;
        for (name, sql) in remaining {
            if crate::sql_gate::probe_statement_count(&sql, "view") != Ok(1) {
                unpreviewable.insert(name.to_lowercase());
                continue;
            }
            match conn.execute_batch(&sql) {
                Ok(()) => {
                    created.insert(name.to_lowercase());
                    made_progress = true;
                }
                Err(_) => {
                    if let Some(why) = watch.refusal(PREVIEW_DEADLINE) {
                        return Err(why);
                    }
                    next_round.push((name, sql));
                }
            }
        }
        if !made_progress {
            for (name, _) in next_round {
                unpreviewable.insert(name.to_lowercase());
            }
            break;
        }
        remaining = next_round;
    }

    Ok((created, unpreviewable))
}

/// Map lowercased base-table name -> `(schema_name, table_name)` inside
/// `__bf_src`, preferring `main` when multiple schemas share a name. Views are
/// excluded so pre-lock copying does not materialise a view referencing external
/// paths or remote URLs.
fn list_src_relations(
    conn: &Connection,
) -> Result<HashMap<String, (String, String)>, duckdb::Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT schema_name, table_name FROM duckdb_tables() \
         WHERE database_name = '{SRC_DB_ALIAS}' AND NOT internal"
    ))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut map: HashMap<String, (String, String)> = HashMap::new();
    for row in rows {
        let (schema, name) = row?;
        let lower = name.to_lowercase();
        let replace = match map.get(&lower) {
            None => true,
            Some((existing_schema, _)) => {
                !existing_schema.eq_ignore_ascii_case("main") && schema.eq_ignore_ascii_case("main")
            }
        };
        if replace {
            map.insert(lower, (schema, name));
        }
    }
    Ok(map)
}

/// Reject prefix or query reads of tables in `later_in_place_tables` or
/// `script_in_place_tables` unless an earlier prefix statement freshly created
/// the table non-self-referentially.
fn check_in_place_guard(
    later_in_place_tables: &BTreeSet<String>,
    script_in_place_tables: &BTreeSet<String>,
    prefix_statements: &[PrefixStatement],
    query_read_tables: &BTreeSet<String>,
) -> Result<(), PreviewRefusal> {
    let refusal_tables: BTreeSet<String> = later_in_place_tables
        .iter()
        .chain(script_in_place_tables.iter())
        .map(|t| t.to_lowercase())
        .collect();
    let mut freshly_created: BTreeSet<String> = BTreeSet::new();

    for stmt in prefix_statements {
        for read in &stmt.read_tables {
            let lower = read.to_lowercase();
            if refusal_tables.contains(&lower) && !freshly_created.contains(&lower) {
                return Err(PreviewRefusal::InPlaceMutation {
                    table: read.clone(),
                });
            }
        }
        if let Some(target) = &stmt.target_table {
            let target_lower = target.to_lowercase();
            let reads_self = stmt
                .read_tables
                .iter()
                .any(|r| r.to_lowercase() == target_lower);
            if reads_self && !freshly_created.contains(&target_lower) {
                return Err(PreviewRefusal::InPlaceMutation {
                    table: target.clone(),
                });
            }
            let targets = create_targets_in_sql(&stmt.sql);
            let replaces_main = targets.iter().any(|t| {
                t.name.to_lowercase() == target_lower && !t.is_temp && !t.is_if_not_exists
            });
            if replaces_main {
                freshly_created.insert(target_lower);
            }
        }
    }

    for read in query_read_tables {
        let lower = read.to_lowercase();
        if refusal_tables.contains(&lower) && !freshly_created.contains(&lower) {
            return Err(PreviewRefusal::InPlaceMutation {
                table: read.clone(),
            });
        }
    }
    Ok(())
}

impl crate::WarmPreview {
    /// Open a warm preview connection over an optional Protocol DuckDB file,
    /// copying requested tables and detaching immediately before locking
    /// external access and running optional `upstream` steps.
    ///
    /// # Errors
    ///
    /// Returns [`PreviewRefusal::RunInProgress`] when a Run holds the gate for
    /// `db_path`, [`PreviewRefusal::Superseded`] when `stop` fires,
    /// [`PreviewRefusal::TooLarge`] when pre-loaded local files or memory exceed
    /// their bounds, [`PreviewRefusal::ExtensionsMissing`] /
    /// [`PreviewRefusal::ExtensionRefused`] for extension checks, or
    /// [`PreviewRefusal::Engine`] for DuckDB errors.
    pub fn open_from_protocol_db(open: ProtocolPreviewOpen<'_>) -> Result<Self, PreviewRefusal> {
        if open.db_path.is_some() && open.db_gate.is_run_active() {
            return Err(PreviewRefusal::RunInProgress);
        }
        if open.stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        let _stop_reg = open.db_path.map(|_| {
            let id = open.db_gate.register_stop_scoped(open.stop);
            StopRegistration {
                gate: open.db_gate,
                id,
            }
        });

        let mut requests = open.extensions.requests.to_vec();
        if reads_a_workbook(open.step_sql) && !requests.iter().any(|r| r.name == "excel") {
            requests.push(PreviewExtensionRequest {
                name: "excel".to_owned(),
                pin_sha256: None,
            });
        }
        let extensions = PreviewExtensions {
            requests: &requests,
            ..open.extensions
        };

        let conn = Connection::open_in_memory().map_err(|e| refusal(&e.to_string(), 0))?;
        let loaded = {
            let watch = Watchdog::start(&conn, PREVIEW_DEADLINE, open.stop.clone());
            let refused = |e: duckdb::Error| {
                watch
                    .refusal(PREVIEW_DEADLINE)
                    .unwrap_or_else(|| refusal(&e.to_string(), 0))
            };
            conn.execute_batch(&format!(
                "SET memory_limit='{PREVIEW_MEMORY_LIMIT}'; SET max_temp_directory_size='0B';"
            ))
            .map_err(&refused)?;
            let loaded = load_preview_extensions(&conn, extensions, &refused, || {
                watch.refusal(PREVIEW_DEADLINE)
            })?;
            if let Some(why) = watch.refusal(PREVIEW_DEADLINE) {
                return Err(why);
            }
            loaded
        };

        let mut copied_tables = Vec::new();
        let mut views_to_create = Vec::new();
        if let Some(db_path) = open.db_path {
            if db_path.exists() {
                let copied =
                    copy_protocol_db_tables(&conn, db_path, open.tables, open.stop, open.db_gate)?;
                copied_tables = copied.copied_tables;
                views_to_create = copied.views_to_create;
            }
        }

        let (preloaded_files, created_views, unpreviewable_views, top) = {
            let watch = Watchdog::start(&conn, PREVIEW_DEADLINE, open.stop.clone());
            let refused = |e: duckdb::Error| {
                watch
                    .refusal(PREVIEW_DEADLINE)
                    .unwrap_or_else(|| refusal(&e.to_string(), 0))
            };
            let preloaded = preload_step_files(
                &conn,
                open.step_sql,
                open.protocol_dir,
                open.granted_paths,
                open.file_limit,
                &refused,
            )?;
            lock_preview_connection(&conn, &refused)?;
            let (created_views, unpreviewable_views) =
                recreate_views_post_lock(&conn, views_to_create, &watch)?;
            let mut previous = copied_tables.last().cloned().unwrap_or_default();
            for (name, op) in open.upstream {
                make_step(&conn, &previous, name, op, &loaded.query_farm, &refused)?;
                match op {
                    PreviewOp::Ddl {
                        inspect: Some(target),
                        ..
                    } => previous = target.clone(),
                    PreviewOp::Ddl { inspect: None, .. } | PreviewOp::Sink { .. } => {}
                    _ => previous = name.clone(),
                }
            }
            if let Some(why) = watch.refusal(PREVIEW_DEADLINE) {
                return Err(why);
            }
            (
                preloaded,
                created_views,
                unpreviewable_views,
                (previous, open.upstream.last().cloned()),
            )
        };

        let mut loaded_tables: BTreeSet<String> = live_relations(&conn)
            .unwrap_or_default()
            .into_iter()
            .filter(|name| !name.starts_with(INTERNAL_PREFIX))
            .collect();
        for name in &copied_tables {
            loaded_tables.insert(name.to_lowercase());
        }
        loaded_tables.extend(created_views.iter().cloned());
        let base_tables: BTreeSet<String> = loaded_tables
            .iter()
            .filter(|name| !created_views.contains(*name))
            .cloned()
            .collect();
        let baseline_variables = capture_variables(&conn).unwrap_or_default();
        let root_table = copied_tables.first().cloned().unwrap_or_default();

        Ok(Self {
            conn,
            root_table,
            made: loaded_tables.iter().cloned().collect(),
            bytes: 0,
            drafted: None,
            top,
            extras: Vec::new(),
            asked: std::collections::VecDeque::new(),
            loaded_extensions: loaded.all,
            loaded_query_farm: loaded.query_farm,
            protocol: Some(ProtocolPreviewState {
                snapshot_revision: open.snapshot_revision,
                later_in_place_tables: open.later_in_place_tables.clone(),
                loaded_tables,
                unpreviewable_views,
                base_tables,
                baseline_variables,
                preloaded_files,
                params: open.params.clone(),
                prefix_cache: None,
                cached_functions: Mutex::new(None),
            }),
        })
    }

    /// Replay (or reuse the cached replay of) `prefix_statements` and preview
    /// `query_sql` inside a rolled-back transaction, returning the first
    /// `limit` rows, exact total row count, and column profiles.
    ///
    /// # Errors
    ///
    /// Returns [`PreviewRefusal::InPlaceMutation`] when an in-place guard trips,
    /// [`PreviewRefusal::Superseded`] when `stop` fires,
    /// [`PreviewRefusal::TookTooLong`] past [`PREVIEW_DEADLINE`], or
    /// [`PreviewRefusal::Engine`] on disallowed prefix SQL or DuckDB errors.
    pub fn preview_step_script(
        &mut self,
        prefix_statements: &[PrefixStatement],
        query_sql: &str,
        query_read_tables: &BTreeSet<String>,
        script_in_place_tables: &BTreeSet<String>,
        limit: usize,
        stop: &PreviewStop,
    ) -> Result<StepPreviewResult, PreviewRefusal> {
        if stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        let Some(state) = self.protocol.as_mut() else {
            return Err(PreviewRefusal::Engine(
                "preview_step_script requires WarmPreview::open_from_protocol_db".to_owned(),
            ));
        };

        check_in_place_guard(
            &state.later_in_place_tables,
            script_in_place_tables,
            prefix_statements,
            query_read_tables,
        )?;

        let mut substituted_prefix_sqls = Vec::with_capacity(prefix_statements.len());
        let mut validated_stmts: Vec<(ValidatedPrefixStmt, Option<String>)> = Vec::new();
        for stmt in prefix_statements {
            let sub_sql = substitute_sql(&stmt.sql, &state.preloaded_files, &state.params);
            let chunks = split_and_validate_prefix(&sub_sql, &self.loaded_extensions)?;
            refuse_sqlite_read(&sub_sql)?;
            let is_single = chunks.len() == 1;
            for chunk in chunks {
                let explicit_target = is_single.then(|| stmt.target_table.clone()).flatten();
                validated_stmts.push((chunk, explicit_target));
            }
            substituted_prefix_sqls.push(sub_sql);
        }
        let substituted_query = substitute_sql(query_sql, &state.preloaded_files, &state.params);
        refuse_sqlite_read(&substituted_query)?;
        if crate::sql_gate::probe_statement_count(&substituted_query, "query") != Ok(1) {
            return Err(PreviewRefusal::Engine(
                "preview query must be a single statement".to_owned(),
            ));
        }

        let needs_rebuild = match &state.prefix_cache {
            None => true,
            Some(cache) => {
                cache.stale
                    || cache.snapshot_revision != state.snapshot_revision
                    || cache.prefix_sqls != substituted_prefix_sqls
            }
        };

        if needs_rebuild {
            // Invalidate cached function names so added or removed macros refresh.
            *state
                .cached_functions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;

            let previous_objects = state
                .prefix_cache
                .as_ref()
                .map(|c| c.created_objects.clone())
                .unwrap_or_default();
            let base_tables = &state.base_tables;
            let baseline_variables = &state.baseline_variables;

            let (rebuild_res, fired) = {
                let watch = Watchdog::start(&self.conn, PREVIEW_DEADLINE, stop.clone());
                let refused = |e: duckdb::Error| {
                    watch
                        .refusal(PREVIEW_DEADLINE)
                        .unwrap_or_else(|| refusal(&e.to_string(), 0))
                };
                let res = (|| -> Result<Vec<PrefixObject>, PreviewRefusal> {
                    self.conn
                        .execute_batch("BEGIN TRANSACTION;")
                        .map_err(refused)?;
                    teardown_prefix_objects(
                        &self.conn,
                        &previous_objects,
                        baseline_variables,
                        &refused,
                    )?;
                    let before = CatalogSnapshot::capture(&self.conn).map_err(refused)?;
                    let mut shadowed: BTreeSet<String> = BTreeSet::new();
                    let mut new_created: Vec<PrefixObject> = Vec::new();
                    let mut maybe_shadow = |target: &str| -> Result<(), PreviewRefusal> {
                        let lower = target.to_lowercase();
                        if base_tables.contains(&lower) && shadowed.insert(lower.clone()) {
                            let shadow = format!("{INTERNAL_PREFIX}base_{lower}");
                            self.conn
                                .execute_batch(&format!(
                                    "CREATE TABLE {} AS SELECT * FROM {};",
                                    base_qualified(&shadow),
                                    base_qualified(target)
                                ))
                                .map_err(refused)?;
                            new_created.push(PrefixObject::ShadowedTable(target.to_owned()));
                        }
                        Ok(())
                    };

                    for (validated, explicit_target) in &validated_stmts {
                        match validated.target_table.as_ref() {
                            Some(target) => {
                                if !target.is_temp && !target.is_if_not_exists {
                                    maybe_shadow(&target.name)?;
                                }
                            }
                            None => {
                                if let Some(target) = explicit_target.as_deref() {
                                    maybe_shadow(target)?;
                                }
                            }
                        }
                        self.conn.execute_batch(&validated.sql).map_err(refused)?;
                    }
                    let after = CatalogSnapshot::capture(&self.conn).map_err(refused)?;
                    after.diff_into(&before, &shadowed, &mut new_created);
                    self.conn.execute_batch("COMMIT;").map_err(refused)?;
                    Ok(new_created)
                })();
                (res, watch.refusal(PREVIEW_DEADLINE))
            };

            match rebuild_res {
                Ok(created_objects) => {
                    let stale = fired.is_some();
                    state.prefix_cache = Some(PrefixCache {
                        snapshot_revision: state.snapshot_revision,
                        prefix_sqls: substituted_prefix_sqls,
                        created_objects,
                        stale,
                    });
                    if let Some(why) = fired {
                        return Err(why);
                    }
                }
                Err(err) => {
                    // Drop the watchdog before rolling back so rollback completes.
                    let _ = self.conn.execute_batch("ROLLBACK;");
                    if let Some(cache) = state.prefix_cache.as_mut() {
                        cache.stale = true;
                    } else {
                        reset_extra_variables(&self.conn, baseline_variables);
                    }
                    if let Some(why) = fired {
                        return Err(why);
                    }
                    return Err(err);
                }
            }
        }

        let preview_table = format!("{INTERNAL_PREFIX}preview_result");
        let (query_res, fired) = {
            let watch = Watchdog::start(&self.conn, PREVIEW_DEADLINE, stop.clone());
            let refused_in = |msg: &str| {
                watch
                    .refusal(PREVIEW_DEADLINE)
                    .unwrap_or_else(|| refusal(msg, 0))
            };
            let refused = |e: duckdb::Error| refused_in(&e.to_string());
            let res = (|| -> Result<StepPreviewResult, PreviewRefusal> {
                self.conn
                    .execute_batch("BEGIN TRANSACTION;")
                    .map_err(refused)?;
                let create_sql = format!(
                    "CREATE OR REPLACE TEMP TABLE {} AS\n{substituted_query}",
                    quote(&preview_table)
                );
                self.conn.execute_batch(&create_sql).map_err(refused)?;
                let page = warm_page_of(&self.conn, &preview_table, None, limit as u64, &refused)?;
                let (total_rows, profiles) =
                    profile_of_table(&self.conn, &preview_table, &refused_in)?;
                Ok(StepPreviewResult {
                    page,
                    total_rows,
                    profiles,
                })
            })();
            (res, watch.refusal(PREVIEW_DEADLINE))
        };

        // Always roll back after dropping the watchdog so temp results and any
        // side effects do not persist across previews.
        let _ = self.conn.execute_batch("ROLLBACK;");
        if let Some(why) = fired {
            return Err(why);
        }
        query_res
    }

    /// Return non-internal warm tables with their DuckDB column types, plus
    /// distinct built-in and prefix-defined functions and macros.
    #[must_use]
    pub fn introspect_schema(&self) -> WarmSchema {
        let tables = self.table_columns();

        let query_functions = || -> Vec<String> {
            let mut names: BTreeSet<String> = SQL_BUILTIN_EXPRESSIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            if let Ok(mut stmt) = self.conn.prepare(
                "SELECT DISTINCT function_name FROM duckdb_functions() \
                 WHERE function_type IN ('scalar', 'aggregate', 'table', 'macro', 'table_macro')",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                    for name in rows.flatten() {
                        names.insert(name);
                    }
                }
            }
            names.into_iter().collect()
        };

        let functions = if let Some(state) = &self.protocol {
            let mut cache = state
                .cached_functions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cached) = cache.as_ref() {
                cached.clone()
            } else {
                let fresh = query_functions();
                *cache = Some(fresh.clone());
                fresh
            }
        } else {
            query_functions()
        };

        WarmSchema { tables, functions }
    }

    /// The non-internal tables and views this connection holds, each with its
    /// `(column_name, duckdb_type)` entries in order.
    #[must_use]
    pub fn table_columns(&self) -> Vec<(String, Vec<(String, String)>)> {
        let mut relations: BTreeMap<String, (String, String, String)> = BTreeMap::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT database_name, schema_name, table_name FROM duckdb_tables() \
             WHERE NOT internal AND \
             ((database_name = current_database() AND schema_name = current_schema()) \
              OR (database_name = 'temp' AND schema_name = 'main')) \
             UNION ALL \
             SELECT database_name, schema_name, view_name FROM duckdb_views() \
             WHERE NOT internal AND \
             ((database_name = current_database() AND schema_name = current_schema()) \
              OR (database_name = 'temp' AND schema_name = 'main'))",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    if row.2.starts_with(INTERNAL_PREFIX) {
                        continue;
                    }
                    let key = row.2.to_lowercase();
                    let replace = match relations.get(&key) {
                        None => true,
                        Some((db, _, _)) => db != "temp" && row.0 == "temp",
                    };
                    if replace {
                        relations.insert(key, row);
                    }
                }
            }
        }

        let mut tables = Vec::with_capacity(relations.len());
        for (_, (db, schema, name)) in relations {
            let mut cols = Vec::new();
            let describe_sql = format!(
                "DESCRIBE {}.{}.{}",
                quote(&db),
                quote(&schema),
                quote(&name)
            );
            if let Ok(mut stmt) = self.conn.prepare(&describe_sql) {
                if let Ok(rows) =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                {
                    for col in rows.flatten() {
                        cols.push(col);
                    }
                }
            }
            tables.push((name, cols));
        }
        tables
    }

    /// Snapshot revision supplied to [`Self::open_from_protocol_db`] (0 otherwise).
    #[must_use]
    pub fn snapshot_revision(&self) -> u64 {
        self.protocol.as_ref().map_or(0, |p| p.snapshot_revision)
    }

    /// Non-internal tables and successfully recreated views loaded into this
    /// warm connection from the Protocol DB and upstream steps (lowercased).
    #[must_use]
    pub fn loaded_tables(&self) -> &BTreeSet<String> {
        self.protocol
            .as_ref()
            .map_or(&EMPTY_TABLES, |p| &p.loaded_tables)
    }

    /// Requested views from the Protocol DB that failed to recreate inside the
    /// locked preview sandbox (lowercased).
    #[must_use]
    pub fn unpreviewable_views(&self) -> &BTreeSet<String> {
        self.protocol
            .as_ref()
            .map_or(&EMPTY_TABLES, |p| &p.unpreviewable_views)
    }

    /// Names of all databases currently attached to this warm connection.
    #[must_use]
    pub fn attached_databases(&self) -> Vec<String> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT database_name FROM duckdb_databases() ORDER BY database_name")
        else {
            return Vec::new();
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }
}

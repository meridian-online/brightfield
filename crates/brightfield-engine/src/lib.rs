//! In-process DuckDB execution engine for Mosaic spec pipelines.
//!
//! This crate sits downstream of `brightfield-spec` (parsing) and `brightfield-sql`
//! (SQL emission). It executes the emitted SQL against an in-process DuckDB
//! instance and returns Arrow record batches.
//!
//! **Dependency chain:** `brightfield-spec` → `brightfield-sql` → `brightfield-engine`.
//! Neither upstream crate depends on this one.

pub mod coordinator;
pub mod error;
pub mod extensions;
pub mod facts;
pub mod file_pattern;
pub mod filter_step;
pub mod join_profile;
pub mod nearest;
pub mod preagg;
pub mod preview;
pub mod profile;
pub mod semantic;
pub mod sources;
pub mod sql_ast;

/// Stack size for worker threads that execute DuckDB queries, parse SQL, open or
/// preview Protocols, compose dashboards, or render reports (8 MiB, matching the
/// macOS main thread's default instead of Rust's 2 MiB worker default). Untouched
/// virtual stack pages consume no resident memory, and matching the main thread
/// prevents worker-only stack overflows on deeply nested queries or debug frames.
pub const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

mod column_sources;
mod execute;
mod load;
mod materialise;
mod navigation;
mod plain_step;
mod profiler;
mod reactive;
mod rows;
mod sql_gate;
mod step_preview;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use brightfield_spec::analysis::{ComponentPath, SpecAnalysis};
use brightfield_spec::ast::{BinOperand, Component, MarkData, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::parse::ParseWarning;
use brightfield_spec::vocab::MarkKind;
#[cfg(test)]
use brightfield_sql::binding::EmittedQuery;
use brightfield_sql::binding::{Binding, ParamValues};
use brightfield_sql::emit::collect_marks;
pub use brightfield_sql::emit::RowsAudience;
pub use brightfield_sql::ir::Predicate as SqlPredicate;
use brightfield_sql::ir::{Predicate, SampleRate};
use brightfield_sql::lower::{GeometryKey, SourceFacts};
// Re-export duckdb's Arrow types so consumers don't need a separate arrow dep.
pub use duckdb::arrow::datatypes::SchemaRef;
pub use duckdb::arrow::record_batch::RecordBatch;
use duckdb::Connection;

pub use brightfield_spec::ast::TableSource;
pub use column_sources::ColumnSources;
pub use extensions::Extensions;
pub use join_profile::{
    compute_join_profile_in_db, compute_join_profile_on_conn,
    compute_join_profile_on_conn_stoppable, describe_query_columns, diagnostic_subgrid_query,
    diagnostic_subgrid_query_for_tab, explain_join_error, normalised_key_expr,
    rank_fuzzy_suggestions, surviving_slice_predicate, tab_mode, DuplicateKeyEntry, JoinClause,
    JoinCleaningSpec, JoinGridTab, JoinKeyMapping, JoinKind, JoinNormaliseFlags, JoinProfile,
    JoinProfileRequest, KeySuggestion, MatchedKeyEntry, ObservedCardinality, ProfileScope, TabMode,
    UnmatchedKeyEntry,
};
pub use load::{Engine, LoadOptions, LoadResult, NetworkPolicy};
pub use materialise::MATERIALISE_BUDGET_FLOOR_BYTES;
pub use navigation::{AxisExtent, DeclinedMark, NavigationExtent};
pub use plain_step::{plain_condition, plain_order, Comparison, PlainCondition, PlainOrder};
pub use preview::{
    model_needs_geometry_always_xy, op_needs_geometry_always_xy, preview_chart_step_to_parquet,
    preview_ddl_stoppable, preview_first_page, preview_first_page_stoppable,
    preview_first_page_traced, preview_first_page_with_limit, preview_first_page_within,
    preview_local_model_stoppable, preview_profile_stoppable, preview_row_count_stoppable,
    preview_standalone_model_stoppable, sample_join_candidates_in_db, write_patch_parquet,
    DdlPreview, FileReader, JoinColumnStats, JoinPairOverlap, JoinSampleRequest, JoinSampleStats,
    JoinStorageFamily, LocalReader, PreviewBounds, PreviewExtensionRequest, PreviewExtensions,
    PreviewOp, PreviewRefusal, PreviewStop, SinkOutputKind, VettedPolicy, VettedSource, WarmPage,
    WarmPreview, GEOMETRY_ALWAYS_XY_LINE, PREVIEW_DEADLINE, PREVIEW_FILE_LIMIT_BYTES,
};
pub use profile::{
    parse_struct_fields, quote_column_path, Bars, ColumnMoments, ColumnProfile, Distribution,
    NumericRebin, ProfileOutcome, RebinScale, ScanTally, SourceProfile, StatementScans,
    TemporalDistribution, TemporalQuantiles, TopValue,
};
pub use rows::{
    CellLiteral, DistinctValues, RegionReader, RowsView, TableInputColumn, TableInputPage,
    TableInputQuery, TableInputRow, Unmatched, UNMATCHED_BLANK,
};
pub use semantic::{SemanticType, TypeSource, ValueCheck};
pub use sql_ast::{
    analyse_cursor, complete_sql, complete_sql_for_cursor, complete_sql_in_context, lex_sql,
    split_statements, CompletionKind, CompletionScope, CteSpan, CursorAnalysis, SqlCompletionItem,
    SqlToken, SqlTokenKind,
};
pub use sql_gate::{
    condition_has_star, condition_statement_count, order_statement_count, plain_select,
    read_only_statement, statement_reading, PlainSelect, StatementReading,
};
pub use step_preview::{
    local_reader_file_stamps, with_run_params, PrefixStatement, ProtocolDbGate,
    ProtocolPreviewOpen, ProtocolRunGuard, StepPreviewResult, StopGuard, WarmSchema,
};

use crate::error::EngineError;
use crate::facts::MarkFacts;
use crate::load::error_is_network_shaped;
use crate::materialise::current_setting;
pub(crate) use crate::profiler::Profiler;
pub(crate) use crate::sql_gate::{
    collect_column_refs, gate_condition, gate_order, ordered_window_sql, probe_statement_count,
    serialized_sql, stored_order_window_sql, unordered_window_sql,
};

/// A named, loud failure assembling a query's Arrow chunks into the single
/// [`RecordBatch`] a mark draws.
///
/// A DuckDB result arrives as one chunk per ~2048 rows, and every chunk of a
/// single query shares one schema by construction — so concatenation failing is
/// an invariant violation, not an expected outcome. This is the name that
/// violation is reported under, in place of the old silent first-chunk fallback
/// (which drew ~2048 rows and dropped every row past the first chunk with no
/// signal). The message names how many rows would have been lost, so a limit
/// that is genuinely hit is loud and attributable rather than invisible.
#[derive(Debug, Clone)]
pub struct BatchAssemblyError {
    /// How many chunks were being assembled.
    pub chunks: usize,
    /// Total rows across all chunks — the count that a first-chunk fallback
    /// would have silently reduced to the first chunk's rows.
    pub total_rows: usize,
    /// The underlying Arrow concatenation error, stringified.
    pub reason: String,
}

impl std::fmt::Display for BatchAssemblyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "batch-assembly limit: cannot concatenate {} Arrow chunks ({} rows) into one \
             drawable batch — schema drift across a single query's chunks: {}. Refusing to \
             draw only the first chunk (that would silently drop rows past the first ~2048)",
            self.chunks, self.total_rows, self.reason
        )
    }
}

impl std::error::Error for BatchAssemblyError {}

static DEFAULT_USER_AGENT: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Set the default DuckDB `custom_user_agent` applied to network-capable
/// connections opened by this engine (for example `brightfield/0.1.9 (macos-aarch64)`).
pub fn set_default_user_agent(user_agent: String) {
    if let Ok(mut guard) = DEFAULT_USER_AGENT.write() {
        *guard = Some(user_agent);
    }
}

/// Read the configured default DuckDB `custom_user_agent`, if any.
pub fn default_user_agent() -> Option<String> {
    DEFAULT_USER_AGENT
        .read()
        .ok()
        .and_then(|guard| guard.clone())
}

/// Open an in-memory DuckDB connection from `config`, setting DuckDB's
/// `custom_user_agent` option before the database starts when `user_agent` is
/// supplied. DuckDB refuses to change `custom_user_agent` after open, so it
/// must be applied through `Config::with`.
pub fn open_in_memory_with_user_agent(
    config: duckdb::Config,
    user_agent: Option<&str>,
) -> Result<Connection, duckdb::Error> {
    let config = match user_agent {
        Some(ua) if !ua.is_empty() => config.with("custom_user_agent", ua)?,
        _ => config,
    };
    Connection::open_in_memory_with_flags(config)
}

/// Open an in-memory DuckDB connection from `config` carrying the process-wide
/// default User-Agent registered via [`set_default_user_agent`], if any.
pub fn open_in_memory_default_user_agent(
    config: duckdb::Config,
) -> Result<Connection, duckdb::Error> {
    let ua = default_user_agent();
    open_in_memory_with_user_agent(config, ua.as_deref())
}

/// Assemble a query's result chunks into the single [`RecordBatch`] a mark
/// draws, or `None` if the query returned nothing. A DuckDB result arrives as
/// one chunk per ~2048 rows; renderers and the cross-filter coordinator want one
/// batch per mark, holding EVERY materialised row — never just the first chunk.
///
/// Uses duckdb's bundled Arrow so callers in crates without a direct `arrow`
/// dependency can assemble re-execution results.
///
/// # Errors
///
/// Returns a [`BatchAssemblyError`] — loud and named — if the chunks cannot be
/// concatenated. This replaces the historical silent fallback to the first
/// chunk: a caller that draws the returned batch draws all materialised rows or
/// learns, by name, that it could not.
pub fn assemble_batches(
    batches: Vec<RecordBatch>,
) -> Result<Option<RecordBatch>, BatchAssemblyError> {
    match batches.len() {
        0 => Ok(None),
        1 => Ok(batches.into_iter().next()),
        _ => {
            let schema = batches[0].schema();
            duckdb::arrow::compute::concat_batches(&schema, &batches)
                .map(Some)
                .map_err(|e| BatchAssemblyError {
                    chunks: batches.len(),
                    total_rows: batches.iter().map(RecordBatch::num_rows).sum(),
                    reason: e.to_string(),
                })
        }
    }
}

/// Concatenate a query's result chunks into a single [`RecordBatch`] holding
/// every materialised row, or `None` if empty or if assembly fails.
///
/// Thin `Option`-returning wrapper over [`assemble_batches`] for the
/// cross-filter coordinator's per-mark slot. Unlike the historical
/// implementation, an assembly failure is **not** silently masked by returning
/// the first chunk: it is logged loudly, by name, and yields `None` (no partial
/// batch masquerading as the whole), so a drawn batch is always complete.
pub fn concat_batches(batches: Vec<RecordBatch>) -> Option<RecordBatch> {
    match assemble_batches(batches) {
        Ok(batch) => batch,
        Err(e) => {
            eprintln!("error: {e}");
            None
        }
    }
}

/// Escape a DuckDB identifier for use inside a double-quoted name: doubling
/// any embedded double-quote. Source/column names reach the profiling queries
/// verbatim from the spec, so quote them defensively.
fn escape_ident(name: &str) -> String {
    name.replace('"', "\"\"")
}

/// One dispatched mark's re-query outcome: the mark's depth-first index paired
/// with the batches it produced, or the error that stopped it.
///
/// Named because the bare tuple is the return element of every propagate/
/// dispatch entry point in this crate; spelling it out inline obscured that
/// they are the same thing.
pub type DispatchResult = (usize, Result<Vec<RecordBatch>, EngineError>);

/// Cache key for [`Session::column_min_max`]: `(sql_source, column, compiled_filter)`.
type ColumnMinMaxKey = (String, String, Option<String>);

/// An active execution session. Owns a DuckDB connection, the loaded spec,
/// analysis, and prepared statement cache.
///
/// Dropping the session closes the DuckDB connection.
pub struct Session {
    conn: Connection,
    spec: Spec,
    analysis: SpecAnalysis,
    /// Maps ComponentPath string to (depth-first mark index, MarkKind).
    mark_index_map: HashMap<String, (usize, MarkKind)>,
    /// Prepared statement cache keyed by plan_hash.
    cache: HashMap<u64, CachedStatement>,
    /// Renderer-side SQL → Arrow batches cache (capped LRU, cap 32).
    ///
    /// TODO(card-runtime-reactivity): this is a stand-in for proper two-tier
    /// param-effect routing. The proper design separates pure-style param
    /// drags (no SQL re-execution needed) from data-shape param changes
    /// (SQL must re-run). Until that lands we cache by literal SQL string
    /// and rely on the cache hit to skip re-execution.
    sql_cache: SqlCache,
    /// DDL emission warnings.
    ddl_warnings: Vec<ParseWarning>,
    /// Current param values — updated by propagate_param, consumed by
    /// execute_mark/execute_all for query emission.
    param_state: ParamValues,
    /// Live per-contributor selection predicates — updated by
    /// propagate_selection, consumed by execute_mark/execute_all/etc. via
    /// selection_predicates_for_emit. Outer key: selection name. Inner
    /// vec: (contributor_path, predicate) pairs, where contributor_path is
    /// the parent plot path of the contributing component (v2
    /// decision 4 — string equality with subscriber's parent plot path
    /// drives crossfilter self-exclusion in compile_selection).
    ///
    /// A selection holds the clauses of those it includes too, so this is
    /// worked out from `contributions` (`Session::set_selection_state`).
    selection_state: HashMap<String, Vec<(ComponentPath, Predicate)>>,
    /// Each clause as it was given: the selection, the contributor and the
    /// clause, the newest last.
    contributions: Vec<(String, ComponentPath, Predicate)>,
    /// The automatic pre-aggregation layer's session state: prepared cube
    /// serves, materialised TEMP cubes, and the executed-SQL log. See
    /// [`preagg`].
    preagg: preagg::PreAgg,
    /// The content fingerprint of the data this session was loaded against,
    /// as last reported through [`Session::observe_data_fingerprint`]. `None`
    /// until a caller first reports one.
    data_fingerprint: Option<String>,
    /// Source views whose resolved data location is reached over the
    /// network (view name → location), captured at load. The execute-time
    /// counterpart of the load-time remote-DDL classification: a query
    /// over such a view re-fetches on every execution, so a failure there
    /// may be the network dropping mid-session — see
    /// [`Session::classify_query_failure`].
    remote_sources: HashMap<String, String>,
    /// The pushed-down sample rate every row-level mark's query carries, when
    /// the session is sampling. `None` — the default — means every query is
    /// emitted exactly as it was before sampling existed, byte for byte.
    ///
    /// Held on the session rather than passed per call so there is one answer
    /// to "is this session sampling"; a per-call parameter is how a re-query
    /// path gets forgotten and a brush quietly restores the full picture under
    /// a notice that still says otherwise.
    sample: Option<SampleRate>,
    /// For each stacked bar, the last statement that added up its rows and
    /// what it counted, `None` where DuckDB refused it. See
    /// `Session::bar_sum_marks`.
    bar_sums: std::cell::RefCell<HashMap<usize, (String, Option<execute::BarSumCounts>)>>,
    /// What a navigated axis holds, by the mark's query at full extent and the
    /// axis's column, so a drag describes each query once. `None` where DuckDB
    /// could not say, which holds until the next gesture.
    axis_kinds: RefCell<
        HashMap<(String, String), Option<brightfield_sql::navigation_filter_pass::AxisKind>>,
    >,
    /// Cached `(min, max)` bounds for data-derived input sliders, keyed by
    /// `(sql_source, column, compiled_filter_sql)` so repeated compositions and
    /// slider drags do not re-scan the base table when source and filter are
    /// unchanged (`column_min_max_cache_skips_repeat_scans_during_slider_drag`).
    column_min_max_cache: std::cell::RefCell<HashMap<ColumnMinMaxKey, Option<(f64, f64)>>>,
    /// The navigation extent each plot has been panned/zoomed to, keyed by the
    /// plot node path — **the durable half of navigation**.
    ///
    /// Held on the session for the same reason [`Session::sample`] is, and the
    /// failure it prevents is sharper: an extent that lived only for the length
    /// of one call meant a zoom followed by ANY other gesture — a brush, a
    /// slider step, a re-present — silently snapped the frame back to full
    /// extent, because the next emission knew nothing about it. Every chart
    /// emission goes through [`Session::emit_for_mark`], so the extent survives
    /// each of them by construction rather than by each path remembering to
    /// carry it. Only an explicit reset (a full extent) removes one.
    nav_extents: HashMap<String, NavigationExtent>,
    /// Per mark, the unsampled facts last measured for it and the statement
    /// they were measured over — see [`Session::unsampled_mark_facts`], which
    /// serves a mark whose statement is unchanged from here instead of
    /// re-measuring.
    ///
    /// Uncapped, unlike [`SqlCache`], because the KEY is the mark index and
    /// the statement rides in the value: a param drag replaces a mark's one
    /// entry rather than adding another, so it needs no LRU cap of the kind
    /// that bounds a cache keyed by interpolated SQL. The flag beside the
    /// index marks the facts of the mark's rows without its selection.
    facts_cache: HashMap<(usize, bool), (String, MarkFacts)>,
    /// The session's semantic type source, if [`LoadOptions::type_source`]
    /// named a bundle and it came up. `None` leaves every column's
    /// [`ColumnProfile::semantic`] at [`SemanticType::NotAsked`].
    type_source: Option<Box<dyn TypeSource>>,
    /// Why the configured type source did not come up. `Some` here with
    /// `type_source: None` is the distinction between "a bundle was asked for
    /// and refused" and "no bundle was asked for" — the two look identical
    /// from a column profile, and only one of them is a packaging bug.
    type_source_error: Option<String>,
    /// [`LoadOptions::given_labels`]: columns the profile labels without
    /// asking the type source.
    given_labels: BTreeMap<String, String>,
    /// Where the session's extensions come from, and whether one may be
    /// fetched: what [`Session::load_transform_extensions`] goes by.
    extensions: Extensions,
    may_install: bool,
    /// Each extension a channel's transform has asked for, and why it is not
    /// here when it is not.
    transform_extensions: BTreeMap<&'static str, Result<(), String>>,
    /// Where [`Session::profile_sources_counting_scans`] and
    /// [`Session::begin_scan_tally`] collect what the statements they enclose
    /// cost. `None` — the state a caller that did not ask to count leaves it
    /// in — means nobody is counting.
    ///
    /// A cell rather than a parameter threaded through the pass because the
    /// thing being counted is every statement the session issues, and a
    /// parameter is something a new statement can be written without.
    scan_tally: RefCell<Option<ScanTally>>,
    /// The `memory_limit` and `max_temp_directory_size` this connection was
    /// created with, as DuckDB's own words for them, so
    /// [`Session::materialise_source`] can put them back after narrowing them
    /// for one copy.
    ///
    /// **Captured once at load and never re-read**, and that is the whole
    /// design. Restoring from a value read back at restore time ratchets the
    /// limit down: measured on this build's DuckDB, `current_setting` renders
    /// the limit rounded, so capture-and-restore ran `12.7 GiB` to `12.6 GiB`
    /// to `12.5 GiB` over three cycles, which for an application that opens
    /// many files is memory quietly disappearing.
    ///
    /// `None` where DuckDB would not answer, and then the copy is declined: a
    /// budget that cannot be lifted afterwards is worse than a slow open.
    copy_budget_baseline: Option<(String, String)>,
    /// See [`Session::hidden_columns`].
    hidden_columns: BTreeSet<String>,
    /// See [`Session::set_stored_row_order`].
    stored_row_order: bool,
    /// Sources currently backed directly by their unreshaped
    /// `{name}__bf_materialised` base table (populated by
    /// [`Session::materialise_source`] and cleared by
    /// [`Session::reshape_copy`]), so profiling can read `rowid` directly.
    materialised_plain: BTreeSet<String>,
    /// What the spec's tables hold that its text does not say: the keys
    /// [`Session::set_geometry_keys`] names, and what
    /// [`Session::read_source_facts`] reads.
    source_facts: SourceFacts,
    /// Accumulated per-mark query durations (ms) recorded across chart mark
    /// queries (`execute_mark` and reactive re-queries), excluding row-table
    /// reads (`execute_step_rows`), since the last `clear_mark_query_timings` /
    /// `take_mark_query_timings`.
    last_mark_query_ms: Vec<f64>,
}

/// A cached SQL string with its binding metadata.
///
/// **Design note:** This stores the SQL string rather than a DuckDB
/// `PreparedStatement` because `duckdb::Statement<'_>` borrows from
/// `Connection`, making it impossible to store both `Connection` and
/// `Statement` in the same `Session` struct (self-referential borrow).
/// DuckDB internally caches prepared statements by SQL text, so
/// re-calling `conn.prepare(&sql)` with the same string is effectively
/// a no-op at the database level. The cache here avoids redundant
/// SQL emission and confirms plan stability via `plan_hash`.
#[allow(dead_code)]
struct CachedStatement {
    sql: String,
    bindings: Vec<Binding>,
}

/// SQL → Arrow batches cache with capped LRU eviction.
///
/// Hits skip the DuckDB execute, leaving `duckdb_execute_count` unchanged.
/// Cap is fixed at 32.
///
/// TODO(card-runtime-reactivity): replace with proper two-tier routing
/// (pure-style vs data-shape param effects). This is a stand-in.
#[derive(Default)]
struct SqlCache {
    /// SQL string → Arrow batches.
    entries: HashMap<String, Vec<RecordBatch>>,
    /// LRU order — most recently used at the back.
    order: Vec<String>,
    /// Counter incremented every time a fresh DuckDB execute runs (cache miss).
    duckdb_execute_count: usize,
}

impl SqlCache {
    const CAP: usize = 32;

    fn get(&mut self, sql: &str) -> Option<Vec<RecordBatch>> {
        if let Some(batches) = self.entries.get(sql) {
            // Move to most-recently-used position.
            self.order.retain(|s| s != sql);
            self.order.push(sql.to_string());
            // RecordBatch is Arc-shared internally; clone is cheap.
            return Some(batches.clone());
        }
        None
    }

    fn insert(&mut self, sql: String, batches: Vec<RecordBatch>) {
        // Evict oldest until under cap.
        while self.entries.len() >= Self::CAP && !self.order.is_empty() {
            let evict = self.order.remove(0);
            self.entries.remove(&evict);
        }
        self.entries.insert(sql.clone(), batches);
        self.order.push(sql);
    }

    /// Drop every cached SQL->batches entry (`reload_spec`): after the
    /// session's private spec is swapped, a cached batch keyed to the OLD spec's
    /// SQL must never be served — a byte-identical retype (SimpleLowerer ignores
    /// mark.kind) would otherwise hit and re-use the pre-edit batch. The
    /// `duckdb_execute_count` diagnostic is intentionally left intact.
    fn invalidate(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

/// The repository `datasketches` comes from, its publisher's: for DuckDB 2.0,
/// DuckDB's own repositories hold only a copy that refuses to load. The name,
/// the address and the keys are the ones `arc` registers, so a machine holds
/// one entry for this publisher whichever of the two asked first.
const TRUST_QUERY_FARM: &str = "SET allow_extension_repositories = 'allowed'; \
     CREATE OR REPLACE EXTENSION REPOSITORY query_farm \
     WITH PREFIX 'https://duckdb-extensions.query.farm' \
     USING PUBLIC KEY \
     'MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAwDrhV7fERQExCTYqwcpyAGEVUeWZFGuC0x4+oZquZvd0u0Y+1jNedBSAk3j8zAiwDLpab3qpB8+XHXA4Xe/MJSOop97G1u5zlwUHz3N1upkl7mRbLF9fwzc+aPTprpnI9EoQAdHXrMWRFEGeStTR/GFsc2E2uwN47KkQuU8ZVQIFrQfo8XZjam/PW4lWFkBDCeEfmBOXmx58u9/xzOMHQElJua3gbyfXqm+BDQmQ6tmo+CU0B+l19Yt9aJx5rlDT7h4ymBdx6bczEx8dOfLswI+g9G+igjdCNmNimfvajJF39soN6s+t8Q7Ai/zV7In2F0hiP+JY9yZ76DmW79mKRwIDAQAB', \
     'MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAmWRL7Nbf52fA+tthCdnEvkg3tZ3rbiGYbPp76W+sf+ys+hlIEaHKzs9Hu7l+OlDcmFQdtooFEmX836BV4cedEOQ0Y/8TuXOaGuDkpJiBfErQUn2M61kjDXw4nBXZqKeJwWK3remBUsSWdrgj3Dx654yQTzz/FthThtQWhAQ/izmkqPu4YgA58R9G0IFR7/n6UAWaIBmnvjH55fw43jOOUQtN/JsiI4Gs8pT6xUU0TzBnXB2+0AeR9jYZpnw6yFcrT+9RuDHMLAjcSXfCI+ftvCYZnZDqL9c719o58vBp6WsE/FKhxaZVjjxno1bdtEJYlKOLEtTmr3bfh5/QXrVfiQIDAQAB';";

/// Install the extension `name` from where it is published.
///
/// On a connection of its own: adding a repository with its keys pinned needs
/// `allow_extension_repositories`, which cannot be put back while a database is
/// open, so the session's own is left as it was. What is installed goes in the
/// folder `session` loads from.
fn install_extension(session: &Connection, name: &str) -> duckdb::Result<()> {
    let folder: String = session.query_row(
        "SELECT coalesce(current_setting('extension_directory'), '')",
        [],
        |row| row.get(0),
    )?;
    let conn = Connection::open_in_memory()?;
    if !folder.is_empty() {
        conn.execute_batch(&format!(
            "SET extension_directory = '{}';",
            folder.replace('\'', "''")
        ))?;
    }
    if name == "datasketches" {
        conn.execute_batch(TRUST_QUERY_FARM)?;
        conn.execute_batch("INSTALL datasketches FROM query_farm;")
    } else {
        conn.execute_batch(&format!("INSTALL {name};"))
    }
}

impl Session {
    /// Access DDL warnings from the load phase.
    pub fn ddl_warnings(&self) -> &[ParseWarning] {
        &self.ddl_warnings
    }

    /// The name of the semantic type source backing this session's column
    /// meanings, if one came up.
    #[must_use]
    pub fn type_source_name(&self) -> Option<&str> {
        self.type_source.as_deref().map(TypeSource::name)
    }

    /// Why the configured type source did not come up.
    ///
    /// `None` for both "none was configured" and "the one configured works" —
    /// pair it with [`Session::type_source_name`] to tell those apart. A
    /// packaged build that reports `Some` here has a broken bundle, which no
    /// column profile can say on its own.
    #[must_use]
    pub fn type_source_error(&self) -> Option<&str> {
        self.type_source_error.as_deref()
    }

    /// One of DuckDB's own settings, as this connection currently has it.
    ///
    /// The engine's extension-acquisition policy is a set of `SET` statements
    /// and nothing else, so this is how a test asks what a session actually
    /// ended up with rather than what the code that built it appears to say.
    ///
    /// # Errors
    ///
    /// DuckDB does not know that setting.
    pub fn duckdb_setting(&self, name: &str) -> Result<String, duckdb::Error> {
        self.conn.query_row(
            "SELECT CAST(current_setting(?) AS VARCHAR)",
            duckdb::params![name],
            |r| r.get(0),
        )
    }

    /// Whether `word` is one of the words DuckDB's parser knows, reserved or
    /// not (`duckdb_keywords()`), compared without regard to case — the test a
    /// column name must pass to be written bare in SQL.
    ///
    /// # Errors
    ///
    /// DuckDB failed to list its keywords.
    pub fn is_keyword(&self, word: &str) -> Result<bool, duckdb::Error> {
        let found: i64 = self.conn.query_row(
            "SELECT count(*) FROM duckdb_keywords() WHERE lower(keyword_name) = lower(?)",
            duckdb::params![word],
            |r| r.get(0),
        )?;
        Ok(found > 0)
    }

    /// What the linked DuckDB calls its platform and its version, e.g.
    /// `("osx_arm64", "v1.5.2")`.
    ///
    /// Asked of the running library rather than read off a manifest, because
    /// the manifest states a semver RANGE and the loadable-extension ABI is
    /// decided by the exact build that ends up linked. This is the pair
    /// [`semantic::check_abi`] compares a bundled extension against.
    ///
    /// # Errors
    ///
    /// DuckDB failed to answer about itself, which is not a thing a working
    /// connection does.
    pub fn duckdb_platform_and_version(&self) -> Result<(String, String), duckdb::Error> {
        let platform = self
            .conn
            .query_row("SELECT * FROM pragma_platform()", [], |r| r.get(0))?;
        let version = self.conn.query_row("SELECT version()", [], |r| r.get(0))?;
        Ok((platform, version))
    }

    /// Current param values — the live param store.
    pub fn current_params(&self) -> &ParamValues {
        &self.param_state
    }

    /// Current selection state — the live per-contributor predicate store.
    pub fn current_selections(&self) -> &HashMap<String, Vec<(ComponentPath, Predicate)>> {
        &self.selection_state
    }

    /// Each clause as it was given, the newest last: what to give a session
    /// again to put its selections back. [`Self::current_selections`] also
    /// lists a clause under each selection that includes its own.
    pub fn selection_contributions(&self) -> &[(String, ComponentPath, Predicate)] {
        &self.contributions
    }

    /// The predicate `contributor` currently holds in selection `name`, if
    /// any — a read-only lookup into the live per-contributor store.
    /// `contributor` is the `ComponentPath` payload string (the parent
    /// plot path), matching the keys `propagate_selection` stores.
    ///
    /// The legend toggle derives its dispatch-vs-clear decision from this
    /// slot rather than a UI-side mirror: the slot is shared with the plot's
    /// brush/point interactors (same `(selection, contributor)` identity), so
    /// any gesture that replaces or removes it is observed here instead of
    /// silently desynchronising a mirror.
    ///
    /// A clause held through a selection `name` includes is given only when
    /// `contributor` holds none in `name` itself.
    pub fn contributor_predicate(&self, name: &str, contributor: &str) -> Option<&Predicate> {
        let own = self
            .contributions
            .iter()
            .find(|(selection, path, _)| selection == name && path.0 == contributor)
            .map(|(_, _, predicate)| predicate);
        own.or_else(|| {
            self.selection_state
                .get(name)?
                .iter()
                .find(|(path, _)| path.0 == contributor)
                .map(|(_, predicate)| predicate)
        })
    }

    /// Swap the session's `spec` / `analysis` / `mark_index_map` IN PLACE while
    /// REUSING the existing connection + already-registered source views
    /// — the load-bearing transient seam behind the command log.
    ///
    /// The live `Session` emits every mark query from its OWN private `self.spec`
    /// (see `execute_mark` / `emit_query`), and before this seam existed there
    /// was NO public path to swap it — a re-lowered structural edit could only
    /// re-emit the STALE SQL, or take the full disk rebuild. After a structural
    /// [`brightfield_spec::edit::ChartEdit`] the app re-analyses the mutated
    /// working `Spec` and hands both here; the private state is replaced (the
    /// `mark_index_map` REBUILT via the private `build_mark_index_map` so an
    /// added/removed mark's flat index resolves + the count-changing renumber
    /// lands),
    /// and the statement/SQL caches are INVALIDATED so the SAME
    /// [`Session::execute_mark`] re-emits the NEW SQL from the swapped spec
    /// against the live views — no new [`Engine`], no new DuckDB views, no disk.
    ///
    /// Param and selection state are PRESERVED (a within-plot edit must not drop
    /// the live brush/slider); the selection subscriber wiring rides `analysis`
    /// and is swapped with it. It is the caller's responsibility (the coordinator
    /// refresh) to keep its own flat-index maps consistent with the
    /// rebuilt `mark_index_map` for a count-changing edit.
    pub fn reload_spec(&mut self, spec: Spec, analysis: SpecAnalysis) {
        self.mark_index_map = build_mark_index_map(&spec);
        self.spec = spec;
        self.analysis = analysis;
        // Invalidate anything keyed to the OLD spec so the next execute re-emits
        // fresh SQL rather than serving a stale cached batch/plan — including
        // every pre-aggregation cube and serve, which were derived from the
        // old spec's plans (a cube never survives the state it came from).
        self.invalidate_derived_state();
        self.load_transform_extensions();
        self.read_source_facts();
    }

    /// Drop every artifact derived from the current (spec, data) pair: the
    /// prepared-plan cache, the renderer-side SQL cache, the measured
    /// unsampled facts, and every pre-aggregation cube and serve. The shared
    /// retirement seam behind [`Session::reload_spec`] (the spec changed) and
    /// [`Session::observe_data_fingerprint`] (the data changed).
    ///
    /// The facts join this seam rather than resting on their statement key
    /// alone. WHICH columns they are measured on comes from the spec's
    /// channels, and the statement a row-level dot emits — `SELECT * FROM
    /// "points"` for the committed ten-million-row example — names none of
    /// them. So an edit moving `x` or `fill` to another column changes the
    /// answer while leaving that key byte-identical.
    /// [`Session::reload_spec`] installs the new spec and calls this.
    fn invalidate_derived_state(&mut self) {
        self.cache.clear();
        self.sql_cache.invalidate();
        self.axis_kinds.get_mut().clear();
        self.facts_cache.clear();
        self.bar_sums.borrow_mut().clear();
        self.column_min_max_cache.borrow_mut().clear();
        self.preagg_retire_all();
        self.last_mark_query_ms.clear();
    }

    /// Set DuckDB's session `TimeZone` (for example `'Australia/Sydney'`) and
    /// invalidate cached query results so subsequent mark reads run under the
    /// new zone.
    ///
    /// # Errors
    ///
    /// Returns DuckDB's error if `zone` is not a recognised time zone name.
    pub fn set_time_zone(&mut self, zone: &str) -> Result<(), duckdb::Error> {
        let escaped = zone.replace('\'', "''");
        self.conn
            .execute_batch(&format!("SET TimeZone = '{escaped}'"))?;
        self.invalidate_derived_state();
        Ok(())
    }

    /// Clear accumulated per-mark query durations before an interaction or
    /// presentation cycle.
    pub fn clear_mark_query_timings(&mut self) {
        self.last_mark_query_ms.clear();
    }

    /// Drain and return accumulated per-mark query durations (ms) for
    /// `0..mark_count`, resetting the internal accumulator for the next cycle.
    pub fn take_mark_query_timings(&mut self, mark_count: usize) -> Vec<f64> {
        let mut out = std::mem::take(&mut self.last_mark_query_ms);
        out.resize(mark_count, 0.0);
        out
    }

    pub(crate) fn record_mark_query_ms(&mut self, index: usize, elapsed_ms: f64) {
        if self.last_mark_query_ms.len() <= index {
            self.last_mark_query_ms.resize(index + 1, 0.0);
        }
        self.last_mark_query_ms[index] += elapsed_ms;
    }

    /// The content fingerprint this session last observed for its data, if
    /// any. See [`Session::observe_data_fingerprint`].
    #[must_use]
    pub fn data_fingerprint(&self) -> Option<&str> {
        self.data_fingerprint.as_deref()
    }

    /// Report the current content fingerprint of the data behind this
    /// session's sources — any stable digest of the upstream content, e.g. a
    /// fold of per-asset content hashes from a producing run's record.
    ///
    /// A session's file-backed sources are views: a direct query always reads
    /// the bytes on disk, but **derived** artifacts — pre-aggregation cubes,
    /// cached result batches — hold data from the moment they were built.
    /// When the reported fingerprint differs from the last one observed, all
    /// of them are retired through the same seam a spec reload uses, so
    /// nothing derived from the old bytes can be served against the new. An
    /// unchanged fingerprint is a no-op.
    ///
    /// Returns `true` when the fingerprint changed and derived state was
    /// retired. The first observation is conservatively treated as a change.
    pub fn observe_data_fingerprint(&mut self, fingerprint: &str) -> bool {
        if self.data_fingerprint.as_deref() == Some(fingerprint) {
            return false;
        }
        self.invalidate_derived_state();
        self.data_fingerprint = Some(fingerprint.to_string());
        true
    }

    /// The flat mark index a `ComponentPath` string resolves to under the
    /// CURRENT spec, if any — the engine `mark_index_map` is the
    /// single source of truth for the flat mark space after a
    /// [`Session::reload_spec`] renumbers it. Mirrors the lookup
    /// `propagate_selection` / `execute_mark` dispatch use internally; the
    /// tests pin a rebuilt mark still resolves to its original path.
    #[must_use]
    pub fn mark_index_for_path(&self, path: &str) -> Option<usize> {
        self.mark_index_map.get(path).map(|&(idx, _)| idx)
    }

    /// The number of marks the CURRENT spec resolves to — the flat
    /// mark-index space size. After a [`Session::reload_spec`] the coordinator's
    /// count-changing refresh reconciles its own `marks.len()` against this so a
    /// cardinality disagreement (a coordinator bug) is caught rather than routing
    /// a later gesture to the wrong mark (`assert_engine_mark_agreement`).
    #[must_use]
    pub fn mark_count(&self) -> usize {
        self.mark_index_map.len()
    }

    /// Execute `sql` and return its Arrow batches **without touching either
    /// cache**, recording one DuckDB execute.
    ///
    /// The production non-caching read. It differs from the private
    /// `query_arrow_raw` in exactly one thing — the execute is counted — and
    /// from `execute_emitted` in two: it neither reads `sql_cache` on the way
    /// in nor writes it on the way out.
    ///
    /// That combination is what a per-pointer-position read needs. Counting
    /// keeps a hover visible to anything measuring how much this session asks
    /// of DuckDB; not caching keeps a stream of one-shot query strings from
    /// evicting the chart's own results out of an LRU they will never be read
    /// from again.
    ///
    /// # Errors
    ///
    /// DuckDB's own, unclassified — the caller knows which mark it was asking
    /// about and is the one that can say so.
    pub fn execute_uncached(&mut self, sql: &str) -> Result<Vec<RecordBatch>, duckdb::Error> {
        self.sql_cache.duckdb_execute_count += 1;
        if sql_is_read_query(sql) {
            self.query_arrow_raw(sql)
        } else {
            self.record_scan(sql);
            let mut stmt = self.conn.prepare(sql)?;
            Ok(stmt.query_arrow(duckdb::params![])?.collect())
        }
    }

    /// A cancellation handle for whatever query this session's connection is
    /// currently running — DuckDB's own `interrupt`. Cloneable, `Send + Sync`,
    /// and safe to hold on a different thread than the one executing the query:
    /// the coordinator hands this to the UI side so a newer interaction can
    /// cancel an in-flight re-query on the engine worker thread (the off-UI-
    /// thread interaction path). Calling `interrupt()` makes the running query
    /// fail promptly; the worker discards that error and serves the latest
    /// interaction instead.
    #[must_use]
    pub fn interrupt_handle(&self) -> std::sync::Arc<duckdb::InterruptHandle> {
        self.conn.interrupt_handle()
    }

    /// Turn on (or off) the pushed-down sample every row-level mark's query
    /// carries.
    ///
    /// This is the whole of the switch. Aggregating marks are unaffected —
    /// their pictures are O(bins), and the emitter guards them out — and so is
    /// the grid, which emits through `emit_rows_query` and is never handed a
    /// rate: the grid is deliberately the one unsampled view.
    pub fn set_sample(&mut self, rate: Option<SampleRate>) {
        if self.sample != rate {
            // The cached SQL is keyed by plan hash and literal SQL text, and
            // both change with the clause. Clearing is cheaper than reasoning
            // about which entries survive, and a stale hit here would serve a
            // sampled batch under an unsampled notice or the reverse.
            self.cache.clear();
            self.sql_cache = SqlCache::default();
        }
        self.sample = rate;
    }

    /// Name the tables whose geometry comes from another table through a key,
    /// as the Protocol's model records them, so a `geo` layer over one of them
    /// that aggregates groups its rows by the key and then attaches each shape
    /// ([`brightfield_sql::lower::LowerCtx::geometry_keys`]). Every mark this
    /// session emits after the call reads them. Empty, the default, emits
    /// every query as it was before keys could be named.
    pub fn set_geometry_keys(&mut self, keys: indexmap::IndexMap<String, GeometryKey>) {
        if self.source_facts.geometry_keys != keys {
            // As for a new sample rate: the cached SQL was emitted under the
            // old keys.
            self.cache.clear();
            self.sql_cache = SqlCache::default();
        }
        self.source_facts.geometry_keys = keys;
    }

    /// Load the extensions the spec's transforms need, each once. One that is
    /// not to be had is remembered, and [`Session::emit_for_mark`] gives the
    /// reason for the marks that need it; the rest of the page draws.
    pub(crate) fn load_transform_extensions(&mut self) {
        let needed: BTreeSet<&'static str> = (0..self.mark_index_map.len())
            .flat_map(|index| self.mark_extensions(index))
            .collect();
        for name in needed {
            if self.transform_extensions.contains_key(name) {
                continue;
            }
            let loaded = if self.extensions == Extensions::BuiltIn {
                if extensions::is_built_in(name) {
                    Ok(())
                } else {
                    Err("it is not built into this edition".to_string())
                }
            } else {
                let load = match name {
                    "datasketches" => "LOAD datasketches FROM query_farm;".to_string(),
                    _ => format!("LOAD {name};"),
                };
                // Loaded before it is installed, so the network is asked once
                // on a machine and not once a session.
                let mut loaded = self.conn.execute_batch(&load);
                if loaded.is_err() && self.may_install {
                    loaded = install_extension(&self.conn, name)
                        .and_then(|()| self.conn.execute_batch(&load));
                }
                loaded.map_err(|e| e.to_string())
            };
            self.transform_extensions.insert(name, loaded);
        }
    }

    /// The extensions the channels of the mark at `index` are worked out with.
    fn mark_extensions(&self, index: usize) -> BTreeSet<&'static str> {
        collect_marks(&self.spec)
            .get(index)
            .into_iter()
            .flat_map(|mark| mark.options.values())
            .filter_map(|value| match value {
                ValueOrParamRef::Value(SpecValue::Transform(t)) => Some(t.expr.extensions()),
                ValueOrParamRef::Value(SpecValue::Bin {
                    operand: BinOperand::Expression(sql),
                    ..
                }) => Some(brightfield_spec::transform::extensions_in(sql)),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// Refuse the mark at `index` when it needs an extension the session does
    /// not have.
    pub(crate) fn require_extensions(&self, index: usize) -> Result<(), EngineError> {
        for name in self.mark_extensions(index) {
            if let Some(Err(reason)) = self.transform_extensions.get(name) {
                return Err(EngineError::TransformUnavailable {
                    extension: name.to_string(),
                    reason: reason.clone(),
                });
            }
        }
        Ok(())
    }

    /// Read the table each `from: $param` names now, and ask DuckDB which
    /// values a bin or a grid is cut over are dates, which decides how each is
    /// cut ([`SourceFacts`]). A value DuckDB cannot describe is left out, and its
    /// mark's own query then says why. Everything derived from the old answer
    /// is dropped when the answer changes.
    pub(crate) fn read_source_facts(&mut self) {
        let mut facts = SourceFacts {
            geometry_keys: self.source_facts.geometry_keys.clone(),
            nav_domains: self.compute_nav_domains(),
            ..SourceFacts::default()
        };
        for (name, val) in &self.param_state {
            if let Some(bounds) = Self::domain_bounds_from_value(val) {
                facts.domain_params.insert(name.clone(), Some(bounds));
            } else if self.spec.params.contains_key(name) {
                facts.domain_params.insert(name.clone(), None);
            }
        }
        for mark in collect_marks(&self.spec) {
            let Some(MarkData::From { source, .. }) = &mark.data else {
                continue;
            };
            let Some(name) = brightfield_spec::ast::table_param(source) else {
                continue;
            };
            if let Some(SpecValue::String(table)) = self.param_state.get(name) {
                facts.tables.insert(name.to_string(), table.clone());
            }
        }
        let binned = brightfield_sql::bins::binned_operands(&self.spec, &facts);
        let gridded = brightfield_sql::lower::grid_operands(&self.spec, &facts);
        for operand in binned.into_iter().chain(gridded).collect::<BTreeSet<_>>() {
            let (table, value) = &operand;
            let value = brightfield_sql::emit::interpolate_params(value, &self.param_state);
            let kind = self.conn.query_row(
                &format!(
                    "SELECT column_type FROM (DESCRIBE SELECT {value} FROM \"{}\" AS source)",
                    table.replace('"', "\"\"")
                ),
                [],
                |row| row.get::<_, String>(0),
            );
            let Ok(kind) = kind else { continue };
            if kind == "DATE" || kind.starts_with("TIMESTAMP") {
                if kind.contains("TIME ZONE") || kind.starts_with("TIMESTAMPTZ") {
                    facts.zoned.insert(operand.clone());
                }
                facts.dates.insert(operand);
            }
        }
        facts.absent = self.absent_readouts(&facts);
        if self.source_facts != facts {
            self.source_facts = facts;
            self.invalidate_derived_state();
        }
    }

    /// The columns the marks read out that their tables do not hold. A
    /// table DuckDB cannot describe has none, and its marks' own queries say why.
    fn absent_readouts(&self, facts: &SourceFacts) -> std::collections::BTreeSet<(String, String)> {
        let mut named = brightfield_sql::readout_keys::readout_operands(&self.spec, facts);
        let tables: BTreeSet<String> = named.iter().map(|(table, _)| table.clone()).collect();
        for table in tables {
            let held = column_sources::column_names(&self.conn, &table).unwrap_or_default();
            // DuckDB matches names whatever their case.
            named.retain(|(of, column)| {
                *of != table
                    || !held.is_empty() && !held.iter().any(|h| h.eq_ignore_ascii_case(column))
            });
        }
        named
    }

    /// `mark` as it is drawn: without the columns it reads out that its table does
    /// not hold, which its query is written without.
    #[must_use]
    pub fn mark_drawn<'a>(
        &self,
        mark: &'a brightfield_spec::ast::Mark,
    ) -> std::borrow::Cow<'a, brightfield_spec::ast::Mark> {
        brightfield_sql::readout_keys::without_absent(
            std::borrow::Cow::Borrowed(mark),
            &self.source_facts,
            &self.spec.params,
        )
    }

    /// Whether the table a mark reads `from` is known not to hold `column`, which
    /// the mark reads out.
    #[must_use]
    pub fn lacks_readout(&self, from: &str, column: &str) -> bool {
        let read = (self.table_read(from).to_string(), column.to_string());
        self.source_facts.absent.contains(&read)
    }

    /// The table a mark's `from` reads now: the one its parameter names, or
    /// `from` itself.
    #[must_use]
    pub fn table_read<'a>(&'a self, from: &'a str) -> &'a str {
        self.source_facts.table(from, &self.spec.params)
    }

    /// The spec's brushes, each with what it compares on its plot's axes in the
    /// units those axes are drawn in.
    #[must_use]
    pub fn brushable_bindings(&self) -> Vec<brightfield_spec::analysis::BrushableBinding> {
        brightfield_spec::analysis::build_brushable_bindings_over(&self.spec, &|from, value| {
            let read = (self.table_read(from).to_string(), value.to_string());
            self.source_facts.dates.contains(&read)
        })
    }

    /// The spec's declared pans and zooms, each with what it compares on its
    /// plot's axes in the units those axes are drawn in.
    #[must_use]
    pub fn pan_zoom_bindings(&self) -> Vec<brightfield_spec::analysis::PanZoomBinding> {
        brightfield_spec::analysis::build_pan_zoom_bindings_over(&self.spec, &|from, value| {
            let read = (self.table_read(from).to_string(), value.to_string());
            self.source_facts.dates.contains(&read)
        })
    }

    /// The tables [`Session::set_geometry_keys`] named.
    #[must_use]
    pub fn geometry_keys(&self) -> &indexmap::IndexMap<String, GeometryKey> {
        &self.source_facts.geometry_keys
    }

    /// The rate this session is sampling at, if any.
    #[must_use]
    pub fn sample(&self) -> Option<SampleRate> {
        self.sample
    }

    /// Test-only accessor: number of DuckDB executes performed since this
    /// Session was created. Increments on every cache miss in
    /// `execute_emitted`. Used to verify the renderer-side SQL cache
    /// short-circuits redundant queries.
    pub fn duckdb_execute_count(&self) -> usize {
        self.sql_cache.duckdb_execute_count
    }

    /// Test-only accessor: number of distinct SQL strings currently in the
    /// renderer-side cache (used for the LRU eviction tests).
    pub fn sql_cache_len(&self) -> usize {
        self.sql_cache.entries.len()
    }

    /// Execute a raw SQL query and return Arrow batches. Test-only.
    #[cfg(test)]
    pub fn execute_raw_sql(&self, sql: &str) -> Result<Vec<RecordBatch>, duckdb::Error> {
        let mut stmt = self.conn.prepare(sql)?;
        let arrow = stmt.query_arrow(duckdb::params![])?;
        Ok(arrow.collect())
    }

    /// Start counting how many times DuckDB reads a table, over the
    /// statements this session issues from here until
    /// [`Session::take_scan_tally`].
    ///
    /// The pair exists because the thing worth counting is not always a call
    /// this crate makes. A file's first composition is driven from the shell —
    /// mark queries, the sample facts beside them and the status band's two
    /// counts — so there is no single engine method to wrap the way
    /// [`Session::profile_sources_counting_scans`] wraps the profile pass.
    /// A caller brackets the work instead and gets the same tally.
    ///
    /// **Counting is not free and it is not what an open should pay**: each
    /// statement is `EXPLAIN`ed before it runs, which roughly doubles the
    /// statements issued. This is for a benchmark and for a test, and the
    /// app's own open never turns it on.
    ///
    /// Starting a second tally discards the first. There is one cell, and a
    /// session drives one composition at a time.
    pub fn begin_scan_tally(&self) {
        *self.scan_tally.borrow_mut() = Some(ScanTally::default());
    }

    /// Stop counting and take what was counted. An empty tally when nobody
    /// called [`Session::begin_scan_tally`].
    #[must_use]
    pub fn take_scan_tally(&self) -> ScanTally {
        self.scan_tally.borrow_mut().take().unwrap_or_default()
    }

    /// How many leaves DuckDB's physical plan for `sql` carries, and how many
    /// of them read a file — `(None, None)` where it declined to explain it.
    ///
    /// `EXPLAIN` plans the statement; it does not run it, so the counts are
    /// what DuckDB was about to do rather than a second execution of it. One
    /// `EXPLAIN` answers both, because they are two readings of one plan and
    /// asking twice would let them describe different ones.
    fn plan_counts(&self, sql: &str) -> (Option<u32>, Option<u32>) {
        let Some(text) = self.explain_json(sql) else {
            return (None, None);
        };
        (profile::plan_scans(&text), profile::plan_file_reads(&text))
    }

    /// DuckDB's `EXPLAIN (FORMAT json)` text for `sql`, or `None` where it
    /// declined.
    ///
    /// **Planned with statistics propagation off.** From
    /// DuckDB 2.0 a `count(*)` over a table is answered from the table's
    /// statistics when it is planned, and its plan is one `COLUMN_DATA_SCAN`
    /// that does not say what it reads: the same leaf a `DESCRIBE` of a
    /// `read_csv` view plans to, which does read the file. With statistics propagation off the `count(*)`
    /// plans as the `SEQ_SCAN` it stands for, naming its `Table`, so
    /// [`profile::plan_file_reads`] can say what it reads. That counts a scan of
    /// a table the run itself answers from statistics, which is the side the
    /// counters are meant to err on, and
    /// `composing_a_wide_dashboard_reads_the_file_no_more_often_than_a_narrow_one`
    /// in the open-scan harness is what reddens without it. The setting is put
    /// back as it was before this returns, so the statement that runs is
    /// planned as it always is.
    fn explain_json(&self, sql: &str) -> Option<String> {
        let before: String = self
            .conn
            .query_row("SELECT current_setting('disabled_optimizers')", [], |row| {
                row.get(0)
            })
            .ok()?;
        self.conn
            .execute_batch("SET disabled_optimizers = 'statistics_propagation'")
            .ok()?;
        let explained = (|| {
            let mut stmt = self
                .conn
                .prepare(&format!("EXPLAIN (FORMAT json) {sql}"))
                .ok()?;
            let batches: Vec<RecordBatch> = stmt.query_arrow(duckdb::params![]).ok()?.collect();
            let batch = batches.into_iter().find(|b| b.num_rows() > 0)?;
            let column = batch.num_columns().checked_sub(1)?;
            profile::read_text(&batch, column)
        })();
        self.conn
            .execute_batch(&format!(
                "SET disabled_optimizers = '{}'",
                before.replace('\'', "''")
            ))
            .ok()?;
        explained
    }

    /// Run a raw read-only query and collect its Arrow batches — the profiling
    /// counterpart to the mark path's cached `execute_emitted`, deliberately
    /// bypassing the caches so mark execution counts stay as they were.
    fn query_arrow_raw(&self, sql: &str) -> Result<Vec<RecordBatch>, duckdb::Error> {
        self.record_scan(sql);
        query_arrow_batches(&self.conn, sql).map(|(_, batches)| batches)
    }

    /// Charge `sql` to the open tally, explaining it first, and do nothing at
    /// all when nobody is counting.
    ///
    /// **The funnels that hand a statement to the connection call it** — the
    /// mark execute, the cube serve, the unsampled facts, the colour category
    /// read, the colour ramp's extent read, the band order read, the count behind a summed bar, the cube
    /// build, `query_arrow_raw`, and the copy [`Session::materialise_source`]
    /// makes. Each of those ten is driven once, and its contribution to the tally asserted, by
    /// `crates/brightfield-engine/tests/scan_tally_funnels.rs`. The read of a
    /// split column's values for small multiples calls it too, and that file
    /// does not drive it. Nobody is
    /// counting unless [`Session::profile_sources_counting_scans`] or
    /// [`Session::begin_scan_tally`] is the enclosing caller; when one of them
    /// is, a statement is counted whether or not whoever wrote it knew about
    /// the tally, which is why this sits at the funnels and not at each call
    /// site.
    ///
    /// **One statement-issuing path is deliberately outside this**, and saying
    /// so is the point of naming it: `FinetypeBundle::count_failures` issues a
    /// read per labelled column from inside the profile pass and does not come
    /// through here, so a profile taken with a FineType bundle configured
    /// reads the source more times than the tally reports. No bundle is
    /// configured in CI or by an ordinary file open, which is why the profile
    /// pass meets [`profile::SCANS_PER_SOURCE`] today.
    ///
    /// `EXPLAIN` plans and does not run, so counting roughly doubles the
    /// statements a pass issues and does not double what it reads.
    fn record_scan(&self, sql: &str) {
        if self.scan_tally.borrow().is_none() {
            return;
        }
        let (scans, file_reads) = self.plan_counts(sql);
        if let Some(tally) = self.scan_tally.borrow_mut().as_mut() {
            tally.statements.push(StatementScans {
                sql: sql.to_string(),
                scans,
                file_reads,
            });
        }
    }

    /// Look up the wire name of the mark at a given depth-first index.
    fn mark_kind_at(&self, index: usize) -> String {
        for &(idx, kind) in self.mark_index_map.values() {
            if idx == index {
                return kind.wire_name().to_string();
            }
        }
        "unknown".to_string()
    }

    /// The remote location backing a mark's `from:` source, if that source
    /// was classified remote at load time — `(source_name, location)`.
    /// `None` for inline and local-file-backed marks. Depth-first mark
    /// indexing, the same order `emit_query` and `mark_index_map` use.
    fn mark_remote_source(&self, index: usize) -> Option<(String, String)> {
        let marks = collect_marks(&self.spec);
        let mark = marks.get(index)?;
        if let Some(MarkData::From { source, .. }) = &mark.data {
            return self
                .remote_sources
                .get(self.table_read(source))
                .map(|loc| (self.table_read(source).to_string(), loc.clone()));
        }
        None
    }

    /// Classify a failed mark query: a mark whose `from:` source is
    /// remote-backed re-fetches over the network on each execution, so a
    /// network-shaped failure here — mid-session, long after a successful
    /// load — is a network failure and must say so
    /// ([`EngineError::RemoteSourceFailed`] naming the source, the
    /// location, and the network), not a bare SQL error a reader could
    /// mistake for a local-data problem. A failure of another kind (a local-backed
    /// mark, or a query-shape error such as a binder failure on a remote
    /// one) stays [`EngineError::QueryFailed`] with the cause intact —
    /// the fallback keeps the cause it was given.
    fn classify_query_failure(
        &self,
        mark_index: usize,
        mark_kind: &str,
        sql: String,
        cause: duckdb::Error,
    ) -> EngineError {
        if error_is_network_shaped(&cause) {
            if let Some((source_name, location)) = self.mark_remote_source(mark_index) {
                return EngineError::RemoteSourceFailed {
                    source_name,
                    location,
                    cause,
                };
            }
        }
        EngineError::QueryFailed {
            mark_index,
            mark_kind: mark_kind.to_string(),
            sql,
            cause,
        }
    }

    /// Expose cache size for testing.
    #[cfg(test)]
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    /// Execute a hand-crafted EmittedQuery for testing (bypasses emit_query).
    #[cfg(test)]
    pub fn test_execute_emitted(
        &mut self,
        mark_index: usize,
        mark_kind: &str,
        emitted: &EmittedQuery,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        self.execute_emitted(mark_index, mark_kind, emitted)
    }
}

/// Walk the spec's component tree depth-first and collect mark positions.
fn build_mark_index_map(spec: &Spec) -> HashMap<String, (usize, MarkKind)> {
    let mut marks: Vec<(String, MarkKind)> = Vec::new();
    if let Some(root) = &spec.root {
        collect_marks_with_path(root, "root", &mut marks);
    }
    marks
        .into_iter()
        .enumerate()
        .map(|(i, (path, kind))| (path, (i, kind)))
        .collect()
}

fn collect_marks_with_path(
    component: &Component,
    prefix: &str,
    marks: &mut Vec<(String, MarkKind)>,
) {
    match component {
        Component::Plot(plot) => {
            for (i, item) in plot.items.iter().enumerate() {
                let child_prefix = format!("{prefix}/plot[{i}]");
                collect_marks_with_path(item, &child_prefix, marks);
            }
        }
        Component::HConcat(concat) => {
            for (i, child) in concat.items.iter().enumerate() {
                let child_prefix = format!("{prefix}/hconcat[{i}]");
                collect_marks_with_path(child, &child_prefix, marks);
            }
        }
        Component::VConcat(concat) => {
            for (i, child) in concat.items.iter().enumerate() {
                let child_prefix = format!("{prefix}/vconcat[{i}]");
                collect_marks_with_path(child, &child_prefix, marks);
            }
        }
        Component::Mark(mark) => {
            let path = format!("{prefix}/mark[{}]", mark.kind.wire_name());
            marks.push((path, mark.kind));
        }
        _ => {}
    }
}

/// Run a read-only SQL query and collect its Arrow schema and record batches
/// inside a transaction the caller already opened, leaving that transaction
/// open for the caller to commit or roll back
/// (`query_arrow_batches_in_tx_reads_geometry_and_leaves_caller_tx_open`).
///
/// DuckDB's Arrow schema export for extension types carrying CRS metadata
/// (such as `GEOMETRY` read from GeoParquet) requires an active transaction;
/// callers on an autocommit connection should use [`query_arrow_batches`]
/// instead.
///
/// # Errors
///
/// Returns any DuckDB error raised while preparing or executing `sql`.
pub fn query_arrow_batches_in_tx(
    conn: &Connection,
    sql: &str,
) -> Result<(duckdb::arrow::datatypes::SchemaRef, Vec<RecordBatch>), duckdb::Error> {
    let mut stmt = conn.prepare(sql)?;
    let arrow = stmt.query_arrow(duckdb::params![])?;
    let schema = arrow.get_schema();
    let batches: Vec<RecordBatch> = arrow.collect();
    Ok((schema, batches))
}

/// Run a read-only SQL query on an autocommit connection and collect its Arrow
/// schema and record batches.
///
/// DuckDB's Arrow schema export for extension types carrying CRS metadata
/// (such as `GEOMETRY` read from GeoParquet) queries the connection's active
/// transaction after `duckdb_execute_prepared` has already finished. On an
/// autocommit connection that implicit transaction has already closed, so
/// `stmt.query_arrow` fails with `TransactionContext::ActiveTransaction called
/// without active transaction`. Opening an explicit transaction keeps the
/// transaction open across schema export and chunk collection, and rolls it
/// back via RAII on return or unwind
/// (`geometry_column_reads_through_session_window_and_region_reader`).
/// Callers that already hold an open transaction must call
/// [`query_arrow_batches_in_tx`] instead, because DuckDB rejects nested
/// transactions.
///
/// # Errors
///
/// Returns any DuckDB error raised while starting the transaction, preparing,
/// or executing `sql`.
pub fn query_arrow_batches(
    conn: &Connection,
    sql: &str,
) -> Result<(duckdb::arrow::datatypes::SchemaRef, Vec<RecordBatch>), duckdb::Error> {
    with_read_transaction(conn, || query_arrow_batches_in_tx(conn, sql))
}

/// Run a read-only SQL query on an autocommit connection and return its Arrow
/// schema without collecting data chunks, under the same read-transaction
/// guard as [`query_arrow_batches`].
///
/// # Errors
///
/// Returns any DuckDB error raised while starting the transaction, preparing,
/// or executing `sql`.
pub fn query_arrow_schema(
    conn: &Connection,
    sql: &str,
) -> Result<duckdb::arrow::datatypes::SchemaRef, duckdb::Error> {
    with_read_transaction(conn, || {
        let mut stmt = conn.prepare(sql)?;
        let arrow = stmt.query_arrow(duckdb::params![])?;
        Ok(arrow.get_schema())
    })
}

/// Whether `sql` is a read-only query statement whose Arrow execution can
/// safely run inside a rolled-back read transaction (so `GEOMETRY` CRS exports
/// succeed) without rolling back DDL or session `SET` statements passed to
/// [`Session::execute_uncached`] (`execute_uncached_persists_ddl_and_reads_geometry`).
fn sql_is_read_query(sql: &str) -> bool {
    let mut tokens = sql_ast::lex_sql(sql).into_iter().filter(|t| {
        !matches!(
            t.kind,
            sql_ast::SqlTokenKind::LineComment | sql_ast::SqlTokenKind::BlockComment
        )
    });
    let Some(first) = tokens.next() else {
        return false;
    };
    let first_text = &sql[first.span];
    if first.kind == sql_ast::SqlTokenKind::Punct && first_text == "(" {
        return true;
    }
    if !matches!(
        first.kind,
        sql_ast::SqlTokenKind::Keyword | sql_ast::SqlTokenKind::Identifier
    ) {
        return false;
    }
    if first_text.eq_ignore_ascii_case("WITH") {
        let mut depth: usize = 0;
        for tok in tokens {
            let text = &sql[tok.span];
            match tok.kind {
                sql_ast::SqlTokenKind::Punct if text == "(" => depth += 1,
                sql_ast::SqlTokenKind::Punct if text == ")" => depth = depth.saturating_sub(1),
                sql_ast::SqlTokenKind::Keyword | sql_ast::SqlTokenKind::Identifier
                    if depth == 0
                        && (text.eq_ignore_ascii_case("INSERT")
                            || text.eq_ignore_ascii_case("UPDATE")
                            || text.eq_ignore_ascii_case("DELETE")
                            || text.eq_ignore_ascii_case("MERGE")) =>
                {
                    return false;
                }
                _ => {}
            }
        }
        return true;
    }
    [
        "SELECT",
        "FROM",
        "VALUES",
        "TABLE",
        "PIVOT",
        "UNPIVOT",
        "DESCRIBE",
        "SHOW",
        "SUMMARIZE",
    ]
    .iter()
    .any(|kw| first_text.eq_ignore_ascii_case(kw))
}

pub(crate) fn with_read_transaction<T>(
    conn: &Connection,
    f: impl FnOnce() -> Result<T, duckdb::Error>,
) -> Result<T, duckdb::Error> {
    struct RollbackOnDrop<'a>(&'a Connection);
    impl Drop for RollbackOnDrop<'_> {
        fn drop(&mut self) {
            let _ = self.0.execute_batch("ROLLBACK;");
        }
    }

    conn.execute_batch("BEGIN TRANSACTION;")?;
    let _tx = RollbackOnDrop(conn);
    f()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn query_arrow_batches_in_tx_reads_geometry_and_leaves_caller_tx_open() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("INSTALL spatial; LOAD spatial;")
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE items (id INTEGER, label VARCHAR); INSERT INTO items VALUES (1, 'keep');",
        )
        .unwrap();

        conn.execute_batch("BEGIN TRANSACTION;").unwrap();
        conn.execute_batch("INSERT INTO items VALUES (2, 'rollback_me');")
            .unwrap();
        let (schema, batches) = query_arrow_batches_in_tx(
            &conn,
            "SELECT id, label, ST_Point(151.2093, -33.8688) AS geom FROM items ORDER BY id",
        )
        .expect("query_arrow_batches_in_tx succeeds inside an open transaction");
        assert_eq!(schema.fields().len(), 3);
        let total_rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
        assert_eq!(total_rows, 2);

        // Caller's transaction must still be open so ROLLBACK reverts the INSERT.
        conn.execute_batch("ROLLBACK;").unwrap();
        let remaining: i64 = conn
            .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 1);
    }

    #[test]
    fn execute_uncached_persists_ddl_and_reads_geometry() {
        let dir = tempfile::tempdir().unwrap();
        let pq = dir.path().join("geo.parquet");
        {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch("INSTALL spatial; LOAD spatial;")
                .unwrap();
            conn.execute_batch(&format!(
                "COPY (SELECT 'Harbour' AS name, ST_Point(151.2093, -33.8688) AS geom) \
                 TO '{}' (FORMAT parquet)",
                pq.display()
            ))
            .unwrap();
        }
        let yaml = format!(
            "data:\n  opened:\n    file: {}\nplot:\n  - mark: barX\n    data: {{ from: opened }}\n",
            pq.file_name().unwrap().to_string_lossy()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, Some(dir.path()))
            .expect("session loads GEOMETRY parquet")
            .session;

        // DDL through execute_uncached must persist (not roll back).
        session
            .execute_uncached("CREATE TABLE copied_geo AS SELECT * FROM opened")
            .expect("CREATE TABLE through execute_uncached succeeds");
        session
            .execute_uncached("CREATE OR REPLACE VIEW opened_v AS SELECT * FROM copied_geo")
            .expect("CREATE OR REPLACE VIEW through execute_uncached succeeds");

        // Reading GEOMETRY back through execute_uncached still runs inside
        // the read-transaction guard.
        let batches = session
            .execute_uncached("SELECT * FROM opened_v")
            .expect("SELECT GEOMETRY through execute_uncached succeeds");
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].num_columns(), 2);
        assert_eq!(batches[0].num_rows(), 1);

        assert!(sql_is_read_query("SELECT * FROM opened"));
        assert!(sql_is_read_query(
            "-- lead comment\nWITH c AS (SELECT 1) SELECT * FROM c"
        ));
        assert!(!sql_is_read_query("CREATE TABLE t AS SELECT 1"));
        assert!(!sql_is_read_query("SET memory_limit = '512MiB'"));
        assert!(!sql_is_read_query(
            "WITH c AS (SELECT 1) INSERT INTO t SELECT * FROM c"
        ));
    }

    use brightfield_spec::analysis::analyse_spec;
    use brightfield_spec::{parse_spec, Format};
    use brightfield_sql::emit::emit_query;
    use brightfield_sql::error::EmitError;

    pub(crate) fn parse_and_analyse(yaml: &str) -> (Spec, SpecAnalysis) {
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse failed");
        let analysis = analyse_spec(&parsed.spec).expect("analysis failed");
        (parsed.spec, analysis)
    }

    // --- Batch assembly: draw every chunk, fail loudly on a real limit ---

    fn i64_batch(name: &str, vals: &[i64]) -> RecordBatch {
        use duckdb::arrow::array::Int64Array;
        use duckdb::arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        let schema = Arc::new(Schema::new(vec![Field::new(name, DataType::Int64, false)]));
        RecordBatch::try_new(schema, vec![Arc::new(Int64Array::from(vals.to_vec()))]).unwrap()
    }

    fn f64_batch(name: &str, vals: &[f64]) -> RecordBatch {
        use duckdb::arrow::array::Float64Array;
        use duckdb::arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        let schema = Arc::new(Schema::new(vec![Field::new(
            name,
            DataType::Float64,
            false,
        )]));
        RecordBatch::try_new(schema, vec![Arc::new(Float64Array::from(vals.to_vec()))]).unwrap()
    }

    /// The row-per-mark fix, at the assembly seam: chunks totalling MORE than a
    /// single DuckDB vector (>2048 rows) assemble into one batch holding EVERY
    /// row — never just the first ~2048-row chunk.
    #[test]
    fn assemble_batches_concatenates_every_chunk_past_one_vector() {
        let a = i64_batch("x", &(0..2048).collect::<Vec<_>>());
        let b = i64_batch("x", &(2048..3000).collect::<Vec<_>>());
        let total = a.num_rows() + b.num_rows();
        assert_eq!(
            total, 3000,
            "the fixture spans more than one 2048-row chunk"
        );
        let assembled = assemble_batches(vec![a, b])
            .expect("uniform schema assembles")
            .expect("non-empty");
        assert_eq!(
            assembled.num_rows(),
            total,
            "the assembled batch holds every materialised row"
        );
    }

    /// Empty assembles to `None`; a lone chunk passes through unchanged.
    #[test]
    fn assemble_batches_empty_is_none_single_is_passthrough() {
        assert!(assemble_batches(vec![]).expect("ok").is_none());
        let out = assemble_batches(vec![i64_batch("x", &[1, 2, 3])])
            .expect("ok")
            .expect("some");
        assert_eq!(out.num_rows(), 3);
    }

    /// Hitting a real limit — chunks whose schemas disagree cannot be
    /// concatenated — fails loudly, by NAME, naming the rows at stake, instead
    /// of the old silent fallback to the first chunk (which dropped the rest).
    #[test]
    fn assemble_batches_names_the_limit_on_schema_drift() {
        let a = i64_batch("x", &[1, 2]);
        let b = f64_batch("x", &[3.0]); // different column type => schema drift
        let err = assemble_batches(vec![a, b]).expect_err("schema drift must fail");
        assert_eq!(err.chunks, 2, "the error names how many chunks");
        assert_eq!(
            err.total_rows, 3,
            "the error names the rows that would be lost"
        );
        let msg = err.to_string();
        assert!(
            msg.contains("batch-assembly limit"),
            "names the limit: {msg}"
        );
        assert!(msg.contains('3'), "names the rows at stake: {msg}");
    }

    /// The `Option` wrapper never masks a failure with a partial (first-chunk)
    /// batch: a drawn batch is complete or absent, never silently short. The
    /// happy path still assembles every chunk.
    #[test]
    fn concat_batches_is_none_on_failure_and_whole_on_success() {
        let short = concat_batches(vec![i64_batch("x", &[1, 2]), f64_batch("x", &[3.0])]);
        assert!(
            short.is_none(),
            "a failed assembly yields None, not a partial batch"
        );
        let whole =
            concat_batches(vec![i64_batch("x", &[1]), i64_batch("x", &[2, 3])]).expect("some");
        assert_eq!(whole.num_rows(), 3, "success assembles every chunk");
    }

    // --- EngineError variants ---
    #[test]
    fn engine_error_connection_failed() {
        let err = EngineError::ConnectionFailed {
            cause: duckdb::Error::InvalidColumnIndex(0),
        };
        let msg = format!("{err}");
        assert!(msg.contains("connection failed"), "got: {msg}");
    }

    #[test]
    fn engine_error_ddl_failed() {
        let err = EngineError::DdlFailed {
            source_name: "flights".to_string(),
            sql: "CREATE VIEW flights AS ...".to_string(),
            cause: duckdb::Error::InvalidColumnIndex(0),
        };
        let msg = format!("{err}");
        assert!(msg.contains("flights"), "got: {msg}");
        assert!(msg.contains("DDL failed"), "got: {msg}");
    }

    #[test]
    fn engine_error_query_failed() {
        let err = EngineError::QueryFailed {
            mark_index: 2,
            mark_kind: "dot".to_string(),
            sql: "SELECT * FROM t".to_string(),
            cause: duckdb::Error::InvalidColumnIndex(0),
        };
        let msg = format!("{err}");
        assert!(msg.contains("mark 2"), "got: {msg}");
        assert!(msg.contains("dot"), "got: {msg}");
    }

    #[test]
    fn engine_error_emit_failed() {
        let err = EngineError::EmitFailed {
            cause: EmitError::UnsupportedMark {
                kind: "geo".to_string(),
            },
        };
        let msg = format!("{err}");
        assert!(msg.contains("emit failed"), "got: {msg}");
        assert!(msg.contains("geo"), "got: {msg}");
    }

    // --- Session::profile_sources ---

    /// A unique path in the OS temp dir for a fixture file, keyed by pid +
    /// nanos so parallel test runs never collide.
    pub(crate) fn temp_fixture_path(suffix: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "bf_profile_{}_{}_{}",
            std::process::id(),
            nanos,
            suffix
        ))
    }

    // --- Session drop and re-create ---
    #[test]
    fn session_drop_and_recreate() {
        let yaml1 = r#"
data:
  t1:
    - { a: 1 }
plot:
  - mark: dot
    data: { from: t1 }
"#;
        let yaml2 = r#"
data:
  t2:
    - { b: 2 }
plot:
  - mark: dot
    data: { from: t2 }
"#;
        let engine = Engine::new();

        let (spec1, analysis1) = parse_and_analyse(yaml1);
        let session1 = engine.load_spec(spec1, analysis1, None).unwrap().session;
        drop(session1);

        let (spec2, analysis2) = parse_and_analyse(yaml2);
        let result = engine.load_spec(spec2, analysis2, None);
        assert!(result.is_ok(), "second session failed: {:?}", result.err());

        let load = result.unwrap();
        let mut stmt = load.session.conn.prepare("SELECT * FROM t2").unwrap();
        let rows: Vec<RecordBatch> = stmt.query_arrow(duckdb::params![]).unwrap().collect();
        assert!(!rows.is_empty());
    }

    /// Robustly read a numeric column as f64 across DuckDB's integer/float
    /// return types (tests).
    pub(crate) fn column_as_f64_vec(batches: &[RecordBatch], name: &str) -> Vec<f64> {
        use duckdb::arrow::array::{Array, Float64Array};
        use duckdb::arrow::compute::cast;
        use duckdb::arrow::datatypes::DataType;
        let mut out = Vec::new();
        for b in batches {
            let idx = b
                .schema()
                .index_of(name)
                .unwrap_or_else(|_| panic!("column `{name}` absent; schema = {:?}", b.schema()));
            let col = cast(b.column(idx), &DataType::Float64).expect("cast to f64");
            let arr = col
                .as_any()
                .downcast_ref::<Float64Array>()
                .expect("f64 array");
            for i in 0..arr.len() {
                out.push(arr.value(i));
            }
        }
        out
    }

    // --- ddl_warnings accessor ---
    #[test]
    fn ddl_warnings_accessible() {
        // Inline data produces no warnings — test that the accessor works.
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let load = engine.load_spec(spec, analysis, None).unwrap();
        // Warnings are empty for inline data, but the accessor is callable.
        assert!(load.session.ddl_warnings().is_empty());
        assert!(load.warnings.is_empty());
    }

    // -----------------------------------------------------------------------
    // The command-log ChartEdit spine's engine seam (reload_spec).
    // -----------------------------------------------------------------------

    use brightfield_spec::edit::{apply, ChartEdit};

    fn cp(s: &str) -> ComponentPath {
        ComponentPath(s.to_string())
    }

    /// A density-x mark over inline (a, b) rows — the density lowerer aliases
    /// its output column to the BOUND channel column, so a `SetChannel(x -> ..)`
    /// genuinely CHANGES the re-lowered SQL and renames the executed batch's
    /// column (unlike the `SELECT *` SimpleLowerer family). This is the
    /// non-vacuous fixture the silent-no-op lesson demands.
    const DENSITY_SPEC: &str = r#"
data:
  t:
    - { a: 1, b: 10 }
    - { a: 2, b: 20 }
    - { a: 3, b: 30 }
plot:
  - mark: densityY
    data: { from: t }
    x: a
xLabel: X axis
"#;

    fn batch_has_column(batches: &[RecordBatch], name: &str) -> bool {
        batches.iter().any(|b| b.column_by_name(name).is_some())
    }

    /// feasibility (drives the PRODUCTION `reload_spec`, NOT
    /// a `#[cfg(test)]` executor): load spec_A, execute a mark, then hand a
    /// channel-rebound spec_B + its re-analysis to `reload_spec` on the SAME
    /// session and re-execute — the batch changed SHAPE (the new column present)
    /// and the connection/views were reused (no reload from disk).
    #[test]
    fn reload_spec_reemits_new_sql_on_the_same_session() {
        let (spec_a, analysis_a) = parse_and_analyse(DENSITY_SPEC);
        let engine = Engine::new();
        let mut session = engine
            .load_spec(spec_a.clone(), analysis_a, None)
            .unwrap()
            .session;

        let before = session.execute_mark(0).expect("density executes");
        assert!(
            batch_has_column(&before, "a"),
            "launch batch carries column a"
        );
        assert!(
            !batch_has_column(&before, "b"),
            "launch batch does not carry b"
        );

        // Rebind x: a -> b on the mutated working Spec, re-analyse, reload.
        let mut spec_b = spec_a.clone();
        apply(
            &mut spec_b,
            &ChartEdit::SetChannel {
                plot: cp("root"),
                mark_ordinal: 0,
                channel: "x".to_string(),
                column: "b".to_string(),
            },
        )
        .expect("clean edit");
        let analysis_b = analyse_spec(&spec_b).expect("re-analyse");
        session.reload_spec(spec_b, analysis_b);

        // The SAME session re-emits the NEW SQL: the batch now carries column b.
        let after = session
            .execute_mark(0)
            .expect("re-emitted density executes");
        assert!(
            batch_has_column(&after, "b"),
            "post-reload batch carries the NEW column b"
        );
        assert!(
            !batch_has_column(&after, "a"),
            "post-reload batch no longer carries a"
        );
    }

    /// SetChannel, on the RIGHT surface: the re-lowered QueryPlan SQL
    /// CHANGED, the executed batch carries the NEW column, and undo (reload the
    /// pre-edit spec) re-lowers to the ORIGINAL SQL + column.
    #[test]
    fn set_channel_changes_sql_and_batch_and_undo_reverts() {
        let (spec_a, analysis_a) = parse_and_analyse(DENSITY_SPEC);
        let sql_a = emit_query(&spec_a, 0, None, None).expect("emit A").sql;

        let mut spec_b = spec_a.clone();
        apply(
            &mut spec_b,
            &ChartEdit::SetChannel {
                plot: cp("root"),
                mark_ordinal: 0,
                channel: "x".to_string(),
                column: "b".to_string(),
            },
        )
        .expect("clean edit");
        let sql_b = emit_query(&spec_b, 0, None, None).expect("emit B").sql;
        assert_ne!(sql_a, sql_b, "SetChannel must change the re-lowered SQL");

        // Drive the production reload path and assert the batch column changed.
        let engine = Engine::new();
        let mut session = engine
            .load_spec(spec_a.clone(), analysis_a, None)
            .unwrap()
            .session;
        let analysis_b = analyse_spec(&spec_b).expect("re-analyse B");
        session.reload_spec(spec_b, analysis_b);
        assert!(
            batch_has_column(&session.execute_mark(0).unwrap(), "b"),
            "batch carries new column"
        );

        // Undo == reload the pre-edit spec: the SQL + column revert.
        let analysis_a2 = analyse_spec(&spec_a).expect("re-analyse A");
        session.reload_spec(spec_a.clone(), analysis_a2);
        let reverted = session.execute_mark(0).unwrap();
        assert!(batch_has_column(&reverted, "a"), "undo reverts to column a");
        assert!(!batch_has_column(&reverted, "b"), "undo drops column b");
        assert_eq!(
            emit_query(&spec_a, 0, None, None).unwrap().sql,
            sql_a,
            "undo reverts the SQL"
        );
    }

    /// Engine: an AddMark grows the plot's mark cardinality by exactly
    /// one, the two marks get DISTINCT `build_mark_index_map` keys (item-ordinal
    /// disambiguated even for duplicate kinds), and a RemoveMark then AddMark
    /// leaves the primary-mark resolution correct (no stale-path corruption).
    #[test]
    fn add_mark_keeps_index_map_keys_unique_and_resolution_stable() {
        let yaml = r#"
data:
  t:
    - { a: 1, b: 2 }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
"#;
        let (mut spec, _) = parse_and_analyse(yaml);
        assert_eq!(build_mark_index_map(&spec).len(), 1);

        // AddMark a SECOND dot: cardinality +1, two DISTINCT keys.
        apply(
            &mut spec,
            &ChartEdit::AddMark {
                plot: cp("root"),
                kind: MarkKind::Dot,
            },
        )
        .expect("clean");
        let map = build_mark_index_map(&spec);
        assert_eq!(
            map.len(),
            2,
            "AddMark grows the mark cardinality by exactly one"
        );
        // Distinct keys (item-ordinal disambiguates the duplicate `dot`).
        let keys: HashSet<&String> = map.keys().collect();
        assert_eq!(
            keys.len(),
            2,
            "two distinct mark_index_map keys for two dots"
        );

        // RemoveMark (primary) then AddMark: the map still resolves cleanly.
        apply(
            &mut spec,
            &ChartEdit::RemoveMark {
                plot: cp("root"),
                mark_ordinal: 0,
            },
        )
        .expect("clean");
        apply(
            &mut spec,
            &ChartEdit::AddMark {
                plot: cp("root"),
                kind: MarkKind::Line,
            },
        )
        .expect("clean");
        let map2 = build_mark_index_map(&spec);
        assert_eq!(map2.len(), 2, "remove-then-add nets two marks");
        assert_eq!(
            map2.keys().collect::<HashSet<_>>().len(),
            2,
            "keys stay unique"
        );
    }

    /// Engine half: a count-changing AddMark, pushed through
    /// `reload_spec`, rebuilds the engine `mark_index_map` so the NEW mark's flat
    /// index resolves AND executes — while every pre-existing mark still resolves
    /// to its own path.
    #[test]
    fn count_change_rebuilds_mark_index_map_new_mark_resolves() {
        let yaml = r#"
data:
  t:
    - { a: 1, b: 2 }
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
"#;
        let (spec_a, analysis_a) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine
            .load_spec(spec_a.clone(), analysis_a, None)
            .unwrap()
            .session;
        assert_eq!(session.mark_count(), 2);

        // AddMark to the SECOND plot; reload.
        let mut spec_b = spec_a.clone();
        apply(
            &mut spec_b,
            &ChartEdit::AddMark {
                plot: cp("root/vconcat[1]"),
                kind: MarkKind::Line,
            },
        )
        .expect("clean");
        let analysis_b = analyse_spec(&spec_b).expect("re-analyse");
        session.reload_spec(spec_b, analysis_b);

        // The map rebuilt: three marks, and each resolves + executes.
        assert_eq!(
            session.mark_count(),
            3,
            "reload_spec rebuilds the flat mark space"
        );
        for idx in 0..3 {
            assert!(
                session.execute_mark(idx).is_ok(),
                "mark {idx} resolves + executes post-reload"
            );
        }
        // The pre-existing first plot's dot still resolves to its original path.
        assert!(
            session
                .mark_index_for_path("root/vconcat[0]/plot[0]/mark[dot]")
                .is_some(),
            "a pre-existing mark still resolves to its ORIGINAL path"
        );
    }

    #[test]
    fn open_in_memory_with_user_agent_sets_duckdb_custom_user_agent() {
        let conn = open_in_memory_with_user_agent(
            duckdb::Config::default(),
            Some("brightfield/0.1.9 (macos-aarch64)"),
        )
        .expect("open duckdb with custom_user_agent");
        let got: String = conn
            .query_row("SELECT current_setting('custom_user_agent')", [], |row| {
                row.get(0)
            })
            .expect("query custom_user_agent");
        assert_eq!(got, "brightfield/0.1.9 (macos-aarch64)");
    }
}

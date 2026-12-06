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
pub mod nearest;
pub mod preagg;
pub mod preview;
pub mod profile;
pub mod semantic;
pub mod sources;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

// Re-export duckdb's Arrow types so consumers don't need a separate arrow dep.
pub use brightfield_sql::ir::Predicate as SqlPredicate;
pub use duckdb::arrow::datatypes::SchemaRef;
pub use duckdb::arrow::record_batch::RecordBatch;
use duckdb::Connection;
pub use extensions::Extensions;
pub use preview::{
    preview_first_page, preview_first_page_stoppable, preview_first_page_with_limit,
    preview_first_page_within, preview_profile_stoppable, preview_row_count_stoppable, FileReader,
    PreviewOp, PreviewRefusal, PreviewStop, WarmPage, WarmPreview, PREVIEW_DEADLINE,
    PREVIEW_FILE_LIMIT_BYTES,
};
pub use profile::{
    Bars, ColumnMoments, ColumnProfile, Distribution, ProfileOutcome, ScanTally, SourceProfile,
    StatementScans,
};
pub use semantic::{SemanticType, TypeSource, ValueCheck};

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
/// dependency (e.g. `brightfield-ui`) can assemble re-execution results.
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

/// The ordered distinct values of a source column, resolved for a
/// data-derived input widget's options. Produced by
/// [`Session::distinct_values`].
#[derive(Debug, Clone, PartialEq)]
pub struct DistinctValues {
    /// The distinct values in `ORDER BY value` order (NULL rows excluded),
    /// each in its native [`SpecValue`] variant.
    pub values: Vec<SpecValue>,
    /// `true` when the column held more than the requested cap of distinct
    /// values and `values` was truncated to the cap.
    pub truncated: bool,
}

/// The rows of a table that matched no shape through its key, as
/// [`Session::unmatched`] counts them: how many, and the values of the
/// analyst's own column they hold.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Unmatched {
    /// Every row whose key is null, over the whole table.
    pub rows: u64,
    /// Up to five of the values those rows hold, each with its count of rows,
    /// most rows first and ties in the order of the value. A null or blank
    /// value is named [`UNMATCHED_BLANK`].
    pub top: Vec<(String, u64)>,
}

/// How [`Unmatched::top`] names a value that is null, or blank once trimmed.
pub const UNMATCHED_BLANK: &str = "(blank)";

/// How many values [`Unmatched::top`] holds at most.
const UNMATCHED_TOP: usize = 5;

/// Read one cell of an Arrow array as its native [`SpecValue`] variant —
/// the typed bridge for [`Session::distinct_values`]. `None` for an Arrow
/// type with no `SpecValue` mapping (the caller surfaces an honest error
/// rather than silently stringifying).
fn spec_value_at(array: &dyn duckdb::arrow::array::Array, row: usize) -> Option<SpecValue> {
    use duckdb::arrow::array::{
        BooleanArray, Float32Array, Float64Array, Int16Array, Int32Array, Int64Array, Int8Array,
        LargeStringArray, StringArray, UInt16Array, UInt32Array, UInt8Array,
    };
    use duckdb::arrow::datatypes::DataType;
    let any = array.as_any();
    match array.data_type() {
        DataType::Utf8 => any
            .downcast_ref::<StringArray>()
            .map(|a| SpecValue::String(a.value(row).to_string())),
        DataType::LargeUtf8 => any
            .downcast_ref::<LargeStringArray>()
            .map(|a| SpecValue::String(a.value(row).to_string())),
        DataType::Boolean => any
            .downcast_ref::<BooleanArray>()
            .map(|a| SpecValue::Bool(a.value(row))),
        DataType::Int8 => any
            .downcast_ref::<Int8Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::Int16 => any
            .downcast_ref::<Int16Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::Int32 => any
            .downcast_ref::<Int32Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::Int64 => any
            .downcast_ref::<Int64Array>()
            .map(|a| SpecValue::Integer(a.value(row))),
        DataType::UInt8 => any
            .downcast_ref::<UInt8Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::UInt16 => any
            .downcast_ref::<UInt16Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::UInt32 => any
            .downcast_ref::<UInt32Array>()
            .map(|a| SpecValue::Integer(i64::from(a.value(row)))),
        DataType::Float32 => any
            .downcast_ref::<Float32Array>()
            .map(|a| SpecValue::Float(f64::from(a.value(row)))),
        DataType::Float64 => any
            .downcast_ref::<Float64Array>()
            .map(|a| SpecValue::Float(a.value(row))),
        _ => None,
    }
}

/// Turn what the nearest-row query returned into a [`nearest::NearestRead`].
///
/// The query casts each projected column to `VARCHAR`, so the whole batch is
/// one array type and there is no per-type dispatch here. A cell that is SQL
/// NULL is dropped rather than rendered — see [`nearest::NearestRead::cells`].
///
/// `rows` is summed across batches rather than read off the first, because a
/// read that lost its bound is exactly the case this number exists to report
/// and DuckDB chunks a large result. `cells` comes from the first row of the
/// first non-empty batch, which is the nearest one: the query orders by
/// distance.
fn read_nearest(batches: &[RecordBatch], probe: &nearest::NearestProbe) -> nearest::NearestRead {
    use duckdb::arrow::array::{Array, StringArray};

    let rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
    let mut cells = Vec::new();
    if let Some(batch) = batches.iter().find(|b| b.num_rows() > 0) {
        for column in &probe.read {
            let Some(array) = batch
                .column_by_name(column)
                .and_then(|a| a.as_any().downcast_ref::<StringArray>())
            else {
                continue;
            };
            if array.is_null(0) {
                continue;
            }
            cells.push(nearest::NearestCell {
                column: column.clone(),
                value: array.value(0).to_string(),
            });
        }
    }
    nearest::NearestRead { rows, cells }
}

/// Turn what [`nearest::bin_at_sql`] returned into a [`nearest::BinRead`].
fn read_bin(
    batches: &[RecordBatch],
    source_column: String,
    group_column: Option<String>,
) -> Option<nearest::BinRead> {
    use duckdb::arrow::array::{Array, Float64Array, Int64Array, StringArray};

    let batch = batches.iter().find(|b| b.num_rows() > 0)?;
    let lows = batch
        .column_by_name(nearest::BIN_HOVER_LO_COL)?
        .as_any()
        .downcast_ref::<Float64Array>()?;
    let highs = batch
        .column_by_name(nearest::BIN_HOVER_HI_COL)?
        .as_any()
        .downcast_ref::<Float64Array>()?;
    let counts = batch
        .column_by_name(nearest::BIN_HOVER_COUNT_COL)?
        .as_any()
        .downcast_ref::<Int64Array>()?;
    if lows.is_null(0) || highs.is_null(0) || counts.is_null(0) {
        return None;
    }
    let low = lows.value(0);
    let high = highs.value(0);
    if !low.is_finite() || !high.is_finite() {
        return None;
    }
    let count = u64::try_from(counts.value(0)).ok()?;
    let group = group_column.and_then(|col| {
        let values = batch
            .column_by_name(nearest::BIN_HOVER_GROUP_COL)?
            .as_any()
            .downcast_ref::<StringArray>()?;
        if values.is_null(0) {
            return None;
        }
        Some((col, values.value(0).to_string()))
    });
    Some(nearest::BinRead {
        low,
        high,
        step: high - low,
        count,
        source_column,
        group,
    })
}

/// The binned-rect metadata `Session::bin_at` needs for a mark: which axis
/// carries the bin, the bin's operand, and the optional `fill:` grouping
/// column. Mirrors `RectLowerer`'s own `positional_bin` and `grouping_fill`.
fn binned_rect_spec(
    mark: &brightfield_spec::ast::Mark,
) -> Option<(
    nearest::BinAxis,
    brightfield_spec::ast::BinOperand,
    Option<String>,
)> {
    if !matches!(
        mark.kind,
        MarkKind::Rect | MarkKind::RectX | MarkKind::RectY
    ) {
        return None;
    }
    let (axis, operand) = [("x", nearest::BinAxis::X), ("y", nearest::BinAxis::Y)]
        .into_iter()
        .find_map(|(key, axis)| match mark.options.get(key) {
            Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Bin {
                operand, ..
            })) => Some((axis, operand.clone())),
            _ => None,
        })?;
    let group = match mark.options.get("fill") {
        Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::String(s)))
            if !brightfield_spec::vocab::is_colour_literal(s) =>
        {
            Some(s.clone())
        }
        _ => None,
    };
    Some((axis, operand, group))
}

use brightfield_spec::analysis::{ComponentPath, SpecAnalysis};
use brightfield_spec::ast::{Component, MarkData, Spec, SpecValue};
use brightfield_spec::parse::ParseWarning;
use brightfield_spec::vocab::MarkKind;

use brightfield_sql::binding::{Binding, EmittedQuery, ParamValues};
pub use brightfield_sql::emit::RowsAudience;
use brightfield_sql::emit::{
    collect_marks, emit_query_keyed, emit_rows_query, emit_sources, SourceKindTag,
};
use brightfield_sql::ir::{Predicate, SampleRate, SelectionPredicate};
use brightfield_sql::lower::GeometryKey;
use brightfield_sql::navigation_filter_pass::NavigationFilterPass;
use brightfield_sql::passes::Pass;

use crate::error::EngineError;
use crate::facts::{
    band_columns, categorical_columns, positional_columns, read_categories, read_mark_facts,
    MarkFacts,
};

/// One dispatched mark's re-query outcome: the mark's depth-first index paired
/// with the batches it produced, or the error that stopped it.
///
/// Named because the bare tuple is the return element of every propagate/
/// dispatch entry point in this crate and of every widget dispatcher in
/// `brightfield-ui`; spelling it out inline obscured that they are the same
/// thing.
pub type DispatchResult = (usize, Result<Vec<RecordBatch>, EngineError>);

/// Result of loading a spec into a session.
pub struct LoadResult {
    /// The active session.
    pub session: Session,
    /// Non-fatal warnings from DDL emission (e.g. unknown CSV extras).
    pub warnings: Vec<ParseWarning>,
}

impl std::fmt::Debug for LoadResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadResult")
            .field("warnings_count", &self.warnings.len())
            .finish()
    }
}

/// How the engine may use the network to acquire DuckDB extensions.
///
/// The data path itself belongs to DuckDB (`httpfs`), so this is the ONLY
/// network question the engine ever has: may a missing extension be
/// downloaded? A spec over local CSV or Parquet files triggers no extension
/// acquisition under either policy, because both readers are in the binary —
/// CSV is DuckDB core and Parquet is linked by this crate's `parquet` feature —
/// so for those the air-gapped promise does not depend on choosing
/// [`NetworkPolicy::Disabled`]. A local JSON source (`read_json_auto`) or a
/// spatial one (`ST_Read`) is not in that set: those readers are extensions
/// this build does not link, and under [`NetworkPolicy::Auto`] DuckDB
/// autoinstalls them on first use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkPolicy {
    /// Extensions a spec needs may be installed (downloaded) on demand,
    /// then loaded. The default.
    #[default]
    Auto,
    /// Air-gapped: never reach out. `INSTALL` is skipped entirely,
    /// DuckDB's autoinstall/autoload are switched off, and the extension
    /// repository is pointed at an unresolvable path as belt-and-braces —
    /// so no code path can fetch. A previously-cached extension in the
    /// extension directory still loads: a warm machine keeps remote specs
    /// working without the network ever being touched.
    Disabled,
}

/// Options for [`Engine::load_spec_with`]. `Default` matches the
/// behaviour of [`Engine::load_spec`].
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// Whether missing DuckDB extensions may be downloaded.
    pub network: NetworkPolicy,
    /// Where the session's extensions come from. The default is the DuckDB
    /// this build links ([`Extensions::linked`]).
    ///
    /// With [`Extensions::BuiltIn`] the engine issues no `INSTALL`, whatever
    /// [`LoadOptions::network`] says; automatic install and load are off; the
    /// extension repository cannot resolve; standalone `INSTALL <name>` and
    /// `INSTALL <name> FROM core` of a built-in extension are skipped; and any
    /// other install, `UPDATE EXTENSIONS`, or `LOAD` of a file or an extension
    /// that is not built in is refused before it runs
    /// ([`EngineError::ExtensionRefused`]), as
    /// `managed_refuses_install_and_load_of_anything_else` holds.
    pub extensions: Extensions,
    /// Override DuckDB's extension cache directory (its default is
    /// `~/.duckdb`). This is where `LOAD` looks for already-installed
    /// extensions — pointing it at a bundle directory is the packaging
    /// story, pointing it at an empty directory is the hermetic-test one.
    pub extension_directory: Option<PathBuf>,
    /// Where to get an answer to "what does this column MEAN", as opposed to
    /// "what did DuckDB store it as".
    ///
    /// `None` (the default) leaves every column's
    /// [`ColumnProfile::semantic`] at [`SemanticType::NotAsked`]: nobody
    /// looked, and nothing about the column's meaning is claimed.
    /// [`semantic::TypeSourceSpec::Bundle`] is loaded from its directory alone with no
    /// network at any point — see [`semantic::FinetypeBundle::open`], which
    /// refuses a bundle it cannot prove works rather than reporting every
    /// column as unlabelled.
    ///
    /// A source that fails to open is remembered
    /// ([`Session::type_source_error`]) and printed, never a failed load: a
    /// dashboard renders the same with or without a type source, and losing
    /// the whole session over an optional one would be absurd.
    ///
    /// # What a native source costs the session
    ///
    /// Loading a FineType bundle needs `allow_unsigned_extensions` on the
    /// connection: an extension built anywhere but DuckDB's own community
    /// pipeline carries 256 zero bytes where a signature would go. That flag is
    /// not bundle-specific — it turns signature checking off for EVERYTHING
    /// that connection loads.
    ///
    /// So a source declaring
    /// [`semantic::OpenTypeSource::needs_unsigned_extensions`] costs the
    /// session the two acquisition routes this engine can travel: autoinstall
    /// is off, and the extension repository is a path that cannot resolve, so
    /// the bare `INSTALL <name>` the engine issues for `httpfs`, `spatial` and
    /// `ducklake` fails — the per-source failure those already report.
    ///
    /// It is a bound on what this engine does, NOT a sandbox. Measured on a
    /// connection carrying exactly these settings: `INSTALL spatial` fails,
    /// and `INSTALL spatial FROM core` succeeds and writes the extension to
    /// disk. An explicit `FROM <repo>` names its own repository and neither
    /// setting gates it. No code path here issues one; anyone adding a
    /// `FROM`-qualified `INSTALL` is stepping outside this bound.
    ///
    /// A source that loads nothing native — the default — declares `false` and
    /// costs the session nothing.
    ///
    /// # It is the session's cost, not the application's
    ///
    /// The bound reaches the one connection this field relaxes, and no other.
    /// A packaged build with a FineType bundle beside it still downloads
    /// `spatial` from DuckDB's repository when it composes a spec that needs
    /// it, and that is intended: a composition session is loaded without a
    /// type source, so signature checking is on for it and an extension it
    /// installs is checked before it loads. (A Protocol's run is further off
    /// still: `arc` runs its steps in a DuckDB CLI process of their own.) Only
    /// the loads that ask a column what it means carry the bundle: the column
    /// profile behind a data file's or a table's grid.
    ///
    /// Shutting acquisition app-wide would be the wrong reading twice over.
    /// The full edition may load any DuckDB extension, so a spec using
    /// `spatial` there must still draw; and the managed edition already
    /// acquires nothing on any connection through [`Extensions::BuiltIn`]: it
    /// skips an install of a built-in extension and refuses any other, as
    /// `built_in_sessions_skip_core_installs_of_built_ins_and_refuse_others`
    /// and `managed_refuses_install_and_load_of_anything_else` hold, so it
    /// needs no help from this field. Giving a composition session the
    /// bundle would only make `INSTALL spatial` fail on it.
    pub type_source: Option<semantic::TypeSourceSpec>,
    /// Labels already settled, column name to label: one an analyst accepted,
    /// or one a cast copy was made from.
    ///
    /// The names are bare column names, not keyed by source: a label here
    /// applies to a column of that name in every source the session loads.
    /// A flat open loads one source, so there it labels that source alone.
    ///
    /// A column named here is not asked of [`LoadOptions::type_source`]: the
    /// profile issues no typing term for it, and its
    /// [`ColumnProfile::semantic`] is [`SemanticType::Labelled`] with this
    /// label and [`ValueCheck::Given`]. That holds with no type source at
    /// all, since a given label needs no classifier. A name that is not a
    /// column of a source is ignored for that source.
    pub given_labels: BTreeMap<String, String>,
    /// The folders this session may read, with every other file, the
    /// network and extension loading closed to it: how a Protocol nobody has
    /// trusted is drawn, from the results it carries. `None`, the default,
    /// leaves DuckDB's access as it is.
    ///
    /// Set before any source is bound, as DuckDB's `allowed_directories`
    /// with `enable_external_access` off, and autoload, autoinstall and the
    /// extension repository closed as [`NetworkPolicy::Disabled`] closes them.
    /// DuckDB refuses to turn external access back on, or to change the
    /// folders, once access is off, so a statement the session runs later
    /// cannot widen it. The configuration is not locked beyond that, since
    /// the session narrows its memory settings for a copy and puts them back.
    pub confined_to: Option<Vec<PathBuf>>,
}

impl LoadOptions {
    /// [`LoadOptions::default`], plus the FineType bundle a packaged build
    /// carries beside its own executable.
    ///
    /// The lookup — [`semantic::bundle_beside`] — is resolved once per process
    /// and returns `None` for a build packaged without a bundle and for a
    /// `cargo run` out of `target/`, both of which then behave exactly as
    /// [`LoadOptions::default`]. This is the only place the application decides
    /// WHERE its type source lives; everything else takes a directory.
    ///
    /// The network policy is left at the default. What a bundle costs the
    /// session is described on [`LoadOptions::type_source`] and applied by the
    /// engine, so a caller cannot get it wrong by forgetting a second field.
    /// That cost falls on a session loaded with these options and on no other
    /// session the application opens.
    #[must_use]
    pub fn packaged() -> Self {
        static BUNDLE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        let dir = BUNDLE.get_or_init(|| {
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(semantic::bundle_beside)
        });
        LoadOptions {
            type_source: dir.clone().map(semantic::TypeSourceSpec::Bundle),
            ..LoadOptions::default()
        }
    }
}

/// A read-only view of a session's database on its own connection, `Send` so a
/// worker thread can run a query while the UI thread keeps drawing.
///
/// It reads what the database holds: the tables and views the session made.
/// DuckDB TEMP tables belong to the connection that made them, so a cube the
/// session built is invisible here. A source copied in with
/// [`Session::materialise_source`] is a plain table and is visible.
pub struct RegionReader {
    conn: Connection,
    interrupt: std::sync::Arc<duckdb::InterruptHandle>,
}

impl RegionReader {
    /// Run `sql` and return its Arrow batches. Touches neither of the
    /// session's caches.
    ///
    /// # Errors
    ///
    /// DuckDB's, including the error an [`Self::interrupt`] causes.
    pub fn query(&self, sql: &str) -> Result<Vec<RecordBatch>, duckdb::Error> {
        let mut stmt = self.conn.prepare(sql)?;
        let arrow = stmt.query_arrow(duckdb::params![])?;
        Ok(arrow.collect())
    }

    /// Stop the query this reader is running, from any thread. The running
    /// [`Self::query`] returns an error. An interrupt issued before a query
    /// starts is lost, because DuckDB clears it at statement start.
    pub fn interrupt(&self) {
        self.interrupt.interrupt();
    }

    /// The handle [`Self::interrupt`] uses, to hand to a thread other than the
    /// one that owns the reader: the connection is `Send` but not `Sync`, so
    /// the thread running a query holds the reader and cannot share it.
    #[must_use]
    pub fn interrupt_handle(&self) -> std::sync::Arc<duckdb::InterruptHandle> {
        std::sync::Arc::clone(&self.interrupt)
    }
}

/// Factory for creating [`Session`] objects. Stateless.
pub struct Engine;

impl Engine {
    /// Create a new engine instance.
    pub fn new() -> Self {
        Engine
    }

    /// Load a spec into a new session with default [`LoadOptions`].
    ///
    /// Opens an in-memory DuckDB connection, executes all source DDL from
    /// `emit_sources()`, and builds the mark-index map for reactive updates.
    pub fn load_spec(
        &self,
        spec: Spec,
        analysis: SpecAnalysis,
        base_dir: Option<&Path>,
    ) -> Result<LoadResult, EngineError> {
        self.load_spec_with(spec, analysis, base_dir, &LoadOptions::default())
    }

    /// [`Engine::load_spec`], with explicit [`LoadOptions`] — the seam the
    /// air-gapped tests and any packaged extension directory go through.
    pub fn load_spec_with(
        &self,
        spec: Spec,
        analysis: SpecAnalysis,
        base_dir: Option<&Path>,
        options: &LoadOptions,
    ) -> Result<LoadResult, EngineError> {
        // `allow_unsigned_extensions` is a DATABASE-creation flag, so the
        // decision has to be made here, before anything else.
        //
        // WHAT IT ACTUALLY DOES, because the narrow-sounding version of this
        // sentence is wrong: it turns signature checking off for everything
        // this connection loads, not just for the bundle. A FineType extension
        // built anywhere but DuckDB's own community pipeline carries 256 zero
        // bytes where a signature would go, so `LOAD` refuses it without the
        // flag — and with the flag, this connection would equally load an
        // unsigned extension `INSTALL`ed from a repository over the network.
        //
        // So it comes with a restriction, applied below: on a connection with
        // signatures relaxed, the acquisition routes this engine travels are
        // shut. See `LoadOptions::type_source` for what that covers and the
        // measured form of `INSTALL` it does not.
        //
        // Asked of the SPEC, not of "a type source exists": a source that loads
        // nothing native needs no relaxation and pays no restriction.
        let relax_signatures = options
            .type_source
            .as_ref()
            .is_some_and(|spec| spec.needs_unsigned_extensions_for(options.extensions));
        let config = if relax_signatures {
            duckdb::Config::default()
                .allow_unsigned_extensions()
                .map_err(|e| EngineError::ConnectionFailed { cause: e })?
        } else {
            duckdb::Config::default()
        };
        let conn = open_in_memory_default_user_agent(config)
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;

        // Where DuckDB is allowed to put what will not fit in memory, chosen
        // rather than inherited. An in-memory database defaults
        // `temp_directory` to `.tmp` RESOLVED AGAINST THE PROCESS'S WORKING
        // DIRECTORY, so a spill during a sort or a copy writes a directory
        // into whatever folder the app happened to be launched from — which
        // for a desktop app opening someone's data file is their folder, not
        // ours. The system temp directory is where that belongs.
        //
        // It has to be here, before any statement runs: measured on this
        // build's DuckDB, `SET temp_directory` after the current one has been
        // used fails with "Cannot switch temporary directory", so there is no
        // later point at which this decision can still be made.
        //
        // A failure to set it is not a reason to refuse the spec — the old
        // behaviour is the fallback, and it is where this build was until now.
        //
        // A confined session spills into a folder of its own inside the first
        // folder it may read, or not at all: DuckDB lets a session read its
        // temporary directory whatever `enable_external_access` says, so the
        // system temp directory would open every file in it to the session
        // (`restricted_drawing_reads_only_shipped_results`).
        let temp_directory = match &options.confined_to {
            Some(allowed) => allowed
                .first()
                .map(|dir| dir.join(".spill"))
                .unwrap_or_default(),
            None => std::env::temp_dir(),
        };
        let quoted_temp = temp_directory.to_string_lossy().replace('\'', "''");
        if let Err(e) = conn.execute_batch(&format!("SET temp_directory='{quoted_temp}';")) {
            eprintln!("warning: DuckDB kept its default temporary directory: {e}");
        }

        // What the memory settings were before anything of ours touched them.
        // `Session::materialise_source` narrows both for the duration of one
        // copy and puts these back; see the field for why they are read here,
        // once, rather than at the moment of restoring.
        let copy_budget_baseline = current_setting(&conn, "memory_limit")
            .zip(current_setting(&conn, "max_temp_directory_size"));

        let emit_output =
            emit_sources(&spec, base_dir).map_err(|e| EngineError::EmitFailed { cause: e })?;

        // Apply extension-acquisition settings BEFORE any INSTALL/LOAD (or
        // any DDL that could autoload): these are global settings DuckDB
        // honours from the moment they are set, and they are the whole
        // mechanism behind NetworkPolicy::Disabled.
        if let Some(dir) = &options.extension_directory {
            let quoted = dir.to_string_lossy().replace('\'', "''");
            conn.execute_batch(&format!("SET extension_directory='{quoted}';"))
                .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }
        if options.extensions == Extensions::BuiltIn {
            // The extensions are in the library, so nothing is acquired: no
            // automatic install or load, and a repository that cannot resolve.
            // Explicit statements are refused by the DDL loop below, since no
            // DuckDB setting short of `enable_external_access` stops
            // `INSTALL <name> FROM core` or a `LOAD` of a signed file by path.
            conn.execute_batch(
                "SET autoinstall_known_extensions=false; \
                 SET autoload_known_extensions=false; \
                 SET custom_extension_repository='/dev/null/brightfield-no-network';",
            )
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }
        if options.network == NetworkPolicy::Disabled {
            // autoinstall/autoload off: no query-time fetch. The repository
            // override is defence-in-depth — a path through the null device
            // cannot resolve, so even a code path that still tried to
            // install would fail locally instead of reaching out.
            conn.execute_batch(
                "SET autoinstall_known_extensions=false; \
                 SET autoload_known_extensions=false; \
                 SET custom_extension_repository='/dev/null/brightfield-no-network';",
            )
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }
        if let Some(allowed) = &options.confined_to {
            // Each written as a folder, with its trailing separator.
            let folders = allowed
                .iter()
                .map(|dir| {
                    let mut text = dir.to_string_lossy().into_owned();
                    if !text.ends_with(std::path::MAIN_SEPARATOR) {
                        text.push(std::path::MAIN_SEPARATOR);
                    }
                    format!("'{}'", text.replace('\'', "''"))
                })
                .collect::<Vec<_>>()
                .join(", ");
            conn.execute_batch(&format!(
                "SET autoinstall_known_extensions=false; \
                 SET autoload_known_extensions=false; \
                 SET custom_extension_repository='/dev/null/brightfield-no-network'; \
                 SET allowed_directories=[{folders}]; \
                 SET enable_external_access=false;"
            ))
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }
        if relax_signatures {
            // The bound on the relaxation above. Signature checking is off for
            // this connection, so nothing may be ACQUIRED onto it: no
            // autoinstall, and a repository path through the null device that
            // cannot resolve, so a code path that still tried would fail
            // locally rather than reach out.
            //
            // `autoload_known_extensions` is deliberately NOT touched, and the
            // difference matters: it is how DuckDB resolves `read_parquet`, so
            // a session with it off cannot open a Parquet file. An earlier form
            // of this restriction switched it off and did exactly that. What
            // holds it now is
            // `a_native_type_source_costs_the_session_acquisition_but_not_autoload`,
            // which reads the setting off a live session — NOT the data_file
            // suite, which has no bundle beside its test binary and so never
            // reaches this branch.
            //
            // THE READER IS LINKED IN, so nothing here needs acquiring for a
            // Parquet: the engine's `duckdb` dependency declares the `parquet`
            // feature, and has since 6c692b7. So a relaxed connection under a `HOME` with no
            // `~/.duckdb`, autoinstall off and the repository unresolvable,
            // still opens a Parquet. Before that commit it did not: the reader
            // was an extension DuckDB downloaded on first use, and this
            // connection could only find one the machine had already cached.
            //
            // The packaged binary's `--check-type-source` is what holds this:
            // its sealed run opens a Parquet through `data_file::open` with the
            // bundle beside it, under an empty `HOME`, and refuses the artefact
            // if that open fails or leaves an extension cache behind.
            conn.execute_batch(
                "SET autoinstall_known_extensions=false; \
                 SET custom_extension_repository='/dev/null/brightfield-no-network';",
            )
            .map_err(|e| EngineError::ConnectionFailed { cause: e })?;
        }

        // The type source, if one was configured. It comes up here — after the
        // no-network settings above, so a bundle load can only ever read the
        // directory it was given — and its failure is remembered rather than
        // raised: a spec renders identically with or without one.
        let mut type_source: Option<Box<dyn TypeSource>> = None;
        let mut type_source_error: Option<String> = None;
        if let Some(spec) = &options.type_source {
            // AUTOLOAD IS OFF FOR THE DURATION OF THIS ONE CALL, AND PUT BACK
            // AFTER IT. The scope is the whole point and it is narrow on
            // purpose.
            //
            // What goes wrong without it: bringing a native type source up
            // runs the extension's own registration code, and FineType's
            // registers a macro whose body mentions `json`. DuckDB answers
            // that by autoloading `json` — through the repository this engine
            // has just pointed at `/dev/null`, so it can only succeed for an
            // extension the machine already had. On a machine that has one it
            // succeeds and nobody notices. On a machine that does not, DuckDB
            // raises, and it raises inside the extension's `#[no_mangle]`
            // registration frame, where there is no unwinding to catch:
            // measured on a cold `HOME`, `SIGABRT` out of
            // `ExtensionHelper::LoadExternalExtension`, taking the process
            // with it rather than returning the `Err` this match handles.
            //
            // So the failure mode is not "the type source did not come up",
            // which this function is built to survive — it is the whole
            // application dying on its first open. Switching autoload off
            // across the call turns a registration that cannot succeed into
            // one that does not try.
            //
            // NOT for the session, which is the difference from
            // `NetworkPolicy::Disabled` and from the restriction above.
            // Autoload is how DuckDB resolves `read_parquet`, so a session with
            // it off cannot open a Parquet file: measured with this scoped to
            // the session instead, `Table Function with name "read_parquet" is
            // not in the catalog, but it exists in the parquet extension`, on a
            // machine whose cache HAS parquet. That is
            // what `a_native_type_source_costs_the_session_acquisition_but_not_autoload`
            // holds by reading the setting back off the finished session, and
            // what `a_chosen_parquet_opens_on_the_same_path` in
            // `crates/brightfield-shell/tests/data_file.rs` holds by opening
            // one.
            let restore = current_setting(&conn, "autoload_known_extensions");
            if let Err(e) = conn.execute_batch("SET autoload_known_extensions=false;") {
                eprintln!("warning: autoload could not be switched off for the type source: {e}");
            }
            let opened = spec.open_for(&conn, options.extensions);
            if let Some(previous) = restore {
                if let Err(e) =
                    conn.execute_batch(&format!("SET autoload_known_extensions={previous};"))
                {
                    eprintln!("warning: autoload could not be put back to {previous}: {e}");
                }
            }
            match opened {
                Ok(source) => type_source = Some(source),
                Err(e) => {
                    eprintln!("warning: no semantic type source — {e}");
                    type_source_error = Some(e);
                }
            }
        }

        // Load the DuckDB `spatial` extension once at bootstrap, BEFORE the DDL
        // loop, so a `type: spatial` `ST_Read` view (the geo mark's live corpus
        // path) can execute. Gated to specs that ACTUALLY have a
        // spatial source, so a non-geo dashboard never pays the load + first-run
        // network autoinstall it wouldn't use. The bundled duckdb does not
        // statically link spatial — it autoinstalls from the network on LOAD,
        // which needs connectivity, so a failure here is NON-FATAL and merely
        // logged: an inline-only (no-spatial) session — including the hermetic
        // inline-GeoJSON geo example — still loads and runs offline. Only a spec
        // that uses a spatial source then fails, at its own `ST_Read` DDL.
        let needs_spatial = emit_output
            .statements
            .iter()
            .any(|s| s.source_kind == SourceKindTag::Spatial);
        if needs_spatial {
            if let Err(e) = conn.execute_batch(match (options.extensions, options.network) {
                // Compiled in and already loaded.
                (Extensions::BuiltIn, _) => "",
                (Extensions::Installable, NetworkPolicy::Auto) => "INSTALL spatial; LOAD spatial;",
                // Air-gapped: LOAD only — from the local extension cache,
                // never the network.
                (Extensions::Installable, NetworkPolicy::Disabled) => "LOAD spatial;",
            }) {
                eprintln!(
                    "warning: DuckDB spatial extension unavailable (autoinstall \
                     needs the network); `type: spatial` / ST_Read sources will \
                     fail, but inline data still works: {e}"
                );
            }
        }

        // Remote data arrives through DuckDB's `httpfs`, and a DuckLake
        // catalog attaches through `ducklake` — no Rust HTTP client, no TLS
        // crate, no async runtime. Same bootstrap contract as spatial:
        // gated to specs that ACTUALLY declare such a source, so a local
        // spec never pays a load or touches the network, and the app never
        // needs the network to start. A load failure here is remembered,
        // not fatal: the affected sources are DISABLED with an error that
        // names the network as the cause (see the DDL loop below), because
        // rendering nothing-with-a-reason beats rendering
        // plausible-and-wrong local data.
        let needs_httpfs = emit_output
            .statements
            .iter()
            .any(|s| s.remote_location.is_some());
        let needs_ducklake = emit_output
            .statements
            .iter()
            .any(|s| s.source_kind == SourceKindTag::DuckLake);
        // Per-extension, so blame is precise: a source's error names only
        // the extension(s) THAT SOURCE needs, and a source whose extension
        // DID load proceeds even when the other one failed.
        let mut failed_extensions: Vec<(&str, String)> = Vec::new();
        for (needed, ext) in [(needs_httpfs, "httpfs"), (needs_ducklake, "ducklake")] {
            if !needed {
                continue;
            }
            let batch = match (options.extensions, options.network) {
                // Compiled in and already loaded.
                (Extensions::BuiltIn, _) => continue,
                (Extensions::Installable, NetworkPolicy::Auto) => {
                    format!("INSTALL {ext}; LOAD {ext};")
                }
                (Extensions::Installable, NetworkPolicy::Disabled) => format!("LOAD {ext};"),
            };
            if let Err(e) = conn.execute_batch(&batch) {
                failed_extensions.push((
                    ext,
                    format!(
                        "DuckDB '{ext}' extension unavailable (installing it \
                         needs the network): {e}"
                    ),
                ));
            }
        }

        // NON-GOAL (deliberate, this version): per-source graceful degradation
        // of the load. Every statement below is fatal to the WHOLE load — the
        // first source whose DDL fails returns `Err`, and no dashboard is
        // produced, even if other sources would have loaded cleanly. A "mixed"
        // spec (one unreachable remote source beside several good local ones)
        // therefore fails outright rather than rendering the marks it could.
        //
        // Degrading per-mark instead — build a view→mark dependency map, drop
        // only the sources that failed, and let the surviving marks render
        // (the compose path in `brightfield-shell::pipeline::compose_from_results`
        // already tolerates a `None` batch per mark) — is NOT attempted here,
        // for three reasons:
        //
        //   1. The map is not clean. A `query:` source is itself a view that
        //      may select from other sources, so source failure propagates
        //      through a dependency DAG, not a flat source→mark table; a mark's
        //      query can also join several sources at once. Attributing a
        //      failure to "the marks it takes down" requires transitive
        //      analysis this seam does not have.
        //   2. It is a contract change, not a local fix. `load_spec_with`
        //      returns `Result<LoadResult, EngineError>`; partial success needs
        //      a richer return type and ripples through every caller (the
        //      coordinator, the shell, the capture tiers) and their tests.
        //   3. It reverses a considered product stance. Failing with a NAMED
        //      cause (the `RemoteDisabled` / `RemoteSourceFailed` / `DdlFailed`
        //      variants below) is preferred over a silently partial dashboard:
        //      "nothing, with a reason" beats "most of it, and you can't tell
        //      what's missing." A single-source spec whose one source fails
        //      would degrade to a blank canvas with no error at all.
        //
        // Changing this belongs behind a product decision about how a partial
        // dashboard surfaces its gaps, not an incidental engine edit. Until
        // then, whole-load fail-fast with a precise error is the contract.
        for ddl in &emit_output.statements {
            // Which extensions THIS source needs: a remote `ducklake:` URI
            // needs both (`ducklake` for the attach, `httpfs` for the
            // fetch); a local `.ducklake` catalog only `ducklake`; a plain
            // http(s) file only `httpfs`.
            let is_ducklake = ddl.source_kind == SourceKindTag::DuckLake;
            let needs: &[&str] = match (is_ducklake, ddl.remote_location.is_some()) {
                (true, true) => &["ducklake", "httpfs"],
                (true, false) => &["ducklake"],
                (false, true) => &["httpfs"],
                (false, false) => &[],
            };
            let blocking: Vec<&(&str, String)> = failed_extensions
                .iter()
                .filter(|(ext, _)| needs.contains(ext))
                .collect();
            if let Some((first_ext, _)) = blocking.first() {
                let reason = blocking
                    .iter()
                    .map(|(_, r)| r.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(match &ddl.remote_location {
                    Some(location) => EngineError::RemoteDisabled {
                        source_name: ddl.view_name.clone(),
                        location: location.clone(),
                        reason,
                    },
                    // A LOCAL `ducklake:` catalog with the extension
                    // unavailable: the data needs no network — say so, and
                    // name the attach target from its own DDL (the first
                    // quoted literal).
                    None => EngineError::ExtensionUnavailable {
                        source_name: ddl.view_name.clone(),
                        location: ddl
                            .sql
                            .split('\'')
                            .nth(1)
                            .map(str::to_string)
                            .unwrap_or_else(|| ddl.view_name.clone()),
                        extension: (*first_ext).to_string(),
                        reason,
                    },
                });
            }
            let sql_to_run = if options.extensions == Extensions::BuiltIn {
                if let Some(statement) = extensions::refused_when_built_in(&ddl.sql) {
                    return Err(EngineError::ExtensionRefused {
                        source_name: ddl.view_name.clone(),
                        refusal: statement.refusal(),
                    });
                }
                let sql = extensions::skip_built_in_installs(&ddl.sql);
                // Each source's DDL is emitted as one statement, a `CREATE
                // VIEW` or an `ATTACH`, so a second one is the spec's text
                // reaching past it: SQL after a query source's query, or a
                // source name holding a quote. It could turn automatic install
                // back on with a `SET` before a reader that is not built in.
                // Built-in core `INSTALL` statements were blanked out above, so
                // a source carrying one still reads as one statement here and
                // is not sent to DuckDB's disabled installer
                // (`managed_refuses_install_and_load_of_anything_else`).
                // DuckDB's own parser counts them, so no quoting hides one; a
                // text that does not parse fails below, in DuckDB's words.
                if let Ok(count) = probe_statement_count(&sql, "source") {
                    if count > 1 {
                        return Err(EngineError::ExtensionRefused {
                            source_name: ddl.view_name.clone(),
                            refusal: extensions::ONE_STATEMENT.to_string(),
                        });
                    }
                }
                sql
            } else {
                std::borrow::Cow::Borrowed(ddl.sql.as_str())
            };
            if let Err(e) = conn.execute_batch(&sql_to_run) {
                return Err(match &ddl.remote_location {
                    // The DDL that failed reaches over the network: say so,
                    // by name, rather than leaving a bare SQL error that
                    // reads like a local-data problem.
                    Some(location) => EngineError::RemoteSourceFailed {
                        source_name: ddl.view_name.clone(),
                        location: location.clone(),
                        cause: e,
                    },
                    // Author-written `query:` SQL is deliberately never
                    // classified remote at emission (a URL-shaped string
                    // literal must not gate extension loading or fail-fast
                    // a working spec) — but when such a DDL actually FAILS,
                    // with a network-shaped error, over SQL that embeds an
                    // http(s) URL, the error still names the network and
                    // the location rather than reading like a local-data
                    // problem.
                    None => {
                        match embedded_http_url(&ddl.sql).filter(|_| error_is_network_shaped(&e)) {
                            Some(location) => EngineError::RemoteSourceFailed {
                                source_name: ddl.view_name.clone(),
                                location,
                                cause: e,
                            },
                            None => EngineError::DdlFailed {
                                source_name: ddl.view_name.clone(),
                                sql: ddl.sql.clone(),
                                cause: e,
                            },
                        }
                    }
                });
            }
        }

        let mark_index_map = build_mark_index_map(&spec);

        // Initialise param_state from spec.params defaults. Only scalar
        // Value params are populated; Selection params are omitted (they
        // enter param_state on first propagate_param call).
        let mut param_state = ParamValues::new();
        for (name, node) in &spec.params {
            if let brightfield_spec::ast::ParamNode::Value(v) = node {
                param_state.insert(name.clone(), v.clone());
            }
        }

        // Remember which source views are remote-backed: a remote view
        // re-fetches over the network on EVERY query, so its failures can
        // be network failures long after a successful load (a mid-session
        // drop) — the execute paths use this to keep naming the network.
        let remote_sources: HashMap<String, String> = emit_output
            .statements
            .iter()
            .filter_map(|s| {
                s.remote_location
                    .clone()
                    .map(|loc| (s.view_name.clone(), loc))
            })
            .collect();

        let session = Session {
            conn,
            spec,
            analysis,
            mark_index_map,
            cache: HashMap::new(),
            sql_cache: SqlCache::default(),
            ddl_warnings: emit_output.warnings.clone(),
            param_state,
            selection_state: HashMap::new(),
            preagg: preagg::PreAgg::default(),
            data_fingerprint: None,
            remote_sources,
            sample: None,
            nav_extents: HashMap::new(),
            facts_cache: HashMap::new(),
            type_source,
            type_source_error,
            given_labels: options.given_labels.clone(),
            scan_tally: RefCell::new(None),
            copy_budget_baseline,
            hidden_columns: BTreeSet::new(),
            geometry_keys: indexmap::IndexMap::new(),
        };

        Ok(LoadResult {
            session,
            warnings: emit_output.warnings,
        })
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

/// Does a DuckDB failure read as a NETWORK-side failure — an httpfs
/// IO/HTTP error, a connection problem, a timeout, an unresolvable host, a
/// TLS failure, or the httpfs extension itself missing — rather than a
/// query-shape one (binder / parser / conversion errors)?
///
/// Used only to pick the more precise error variant for SQL that reads a
/// remote location, and only in the fail-safe direction: a miss falls back
/// to the generic error with the cause intact, never the other way round.
fn error_is_network_shaped(cause: &duckdb::Error) -> bool {
    let msg = cause.to_string();
    [
        "HTTP",
        "http", // also matches a quoted failing URL, and "httpfs"
        "Connection",
        "connection",
        "timed out",
        "Timeout",
        "timeout",
        "resolve",
        "SSL",
        "TLS",
    ]
    .iter()
    .any(|needle| msg.contains(needle))
}

/// The first `http://` / `https://` URL embedded in a SQL string, if any.
///
/// Author-written `query:` sources are deliberately NOT classified remote
/// at emission (a URL-shaped string literal must not gate extension
/// loading or fail-fast a working spec) — but when such SQL actually fails
/// with a network-shaped error, the error message names this location.
fn embedded_http_url(sql: &str) -> Option<String> {
    let start = match (sql.find("http://"), sql.find("https://")) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let url: String = sql[start..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '\'' | '"' | ')' | ';' | ','))
        .collect();
    Some(url)
}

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
    selection_state: HashMap<String, Vec<(ComponentPath, Predicate)>>,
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
    /// entry rather than adding another, so the LRU cap that bounds a cache
    /// keyed by interpolated SQL has nothing to bound here.
    facts_cache: HashMap<usize, (String, MarkFacts)>,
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
    /// See [`Session::set_geometry_keys`].
    geometry_keys: indexmap::IndexMap<String, GeometryKey>,
}

/// One navigable axis of a navigation extent: the column the gesture moved
/// along, and the inclusive data bounds now in view.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisExtent {
    /// The column the axis is drawn from — the mark's own positional channel
    /// column, unquoted.
    pub column: String,
    /// Inclusive lower bound in data units.
    pub min: f64,
    /// Inclusive upper bound in data units.
    pub max: f64,
}

impl AxisExtent {
    /// An axis extent over `column` spanning `min..=max`.
    #[must_use]
    pub fn new(column: impl Into<String>, min: f64, max: f64) -> Self {
        Self {
            column: column.into(),
            min,
            max,
        }
    }
}

/// What one plot has been navigated to: an optional extent per positional axis.
///
/// The full value ([`NavigationExtent::default`]) is the reset — the state a
/// plot that has never been navigated is in. There is deliberately no separate
/// "cleared" flag: an axis either constrains the query or does not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavigationExtent {
    /// The x axis's visible range, or `None` for the full data range.
    pub x: Option<AxisExtent>,
    /// The y axis's visible range, or `None` for the full data range.
    pub y: Option<AxisExtent>,
}

impl NavigationExtent {
    /// Whether this extent constrains nothing — the reset value.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.x.is_none() && self.y.is_none()
    }
}

/// One mark the navigation extent could not be pushed into: it is drawn from
/// the whole column while its plot's frame says otherwise.
///
/// Produced by [`Session::declined_navigation`]. It exists because the bail is
/// invisible in the picture: the mark's query is byte-identical to the one it
/// ran at full extent, so a fit line or a summary keeps making a quantitative
/// claim about rows that are no longer on screen. A surface that shows a
/// navigated plot is expected to say this out loud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclinedMark {
    /// The mark's flat depth-first index within the spec.
    pub index: usize,
    /// What the mark is, by the name the spec author wrote (`regressionY`).
    pub kind: brightfield_spec::vocab::MarkKind,
    /// The axis columns the extent named and the pass emitted nothing for.
    pub axes: Vec<String>,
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
    pub fn contributor_predicate(&self, name: &str, contributor: &str) -> Option<&Predicate> {
        self.selection_state
            .get(name)?
            .iter()
            .find(|(path, _)| path.0 == contributor)
            .map(|(_, predicate)| predicate)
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
        self.facts_cache.clear();
        self.preagg_retire_all();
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

    /// Convert the live `selection_state` into the shape `emit_query` consumes:
    /// `Vec<(selection_name, Vec<(contributor_path_string, Predicate)>)>`. The
    /// inner contributor strings are the `ComponentPath` payloads — already
    /// stored as parent plot paths so `compile_selection`'s `self_source`
    /// equality fires correctly for crossfilter self-exclusion.
    fn selection_predicates_for_emit(&self) -> Vec<SelectionPredicate> {
        self.selection_state
            .iter()
            .map(|(name, contribs)| {
                let pairs: Vec<(String, Predicate)> = contribs
                    .iter()
                    .map(|(path, pred)| (path.0.clone(), pred.clone()))
                    .collect();
                (name.clone(), pairs)
            })
            .collect()
    }

    /// The sorted, deduplicated flat indices of `name`'s subscriber MARKS —
    /// the one lookup `propagate_selection`, `clear_selection`, and the
    /// pre-aggregation trigger all share (a subscriber path that is not a
    /// mark component is dropped here).
    fn selection_subscriber_marks(&self, name: &str) -> Vec<usize> {
        let subscriber_paths: Vec<ComponentPath> = self
            .analysis
            .selection_subscribers
            .get(name)
            .cloned()
            .unwrap_or_default();
        let mut mark_indices: Vec<usize> = Vec::new();
        for path in &subscriber_paths {
            if let Some(&(idx, _)) = self.mark_index_map.get(&path.0) {
                mark_indices.push(idx);
            }
        }
        mark_indices.sort();
        mark_indices.dedup();
        mark_indices
    }

    /// Propagate a selection update: store the contributor's predicate in
    /// `selection_state[name]` (replacing any prior entry from the same
    /// contributor), look up subscribers from
    /// `analysis.selection_subscribers`, filter to mark components, and
    /// re-emit + re-execute each subscriber with per-subscriber merged
    /// predicates resolved via `compile_selection` inside `emit_query`.
    /// Returns one `(mark_index, Result)` tuple per subscriber.
    ///
    /// Mirrors [`Self::propagate_param`]'s shape — partial-failure pattern,
    /// `selection_state` always updated regardless of subscriber outcomes,
    /// unsubscribed selections silently absorbed (empty result vec, no
    /// queries fire).
    pub fn propagate_selection(
        &mut self,
        name: &str,
        contributor: ComponentPath,
        predicate: Predicate,
    ) -> Vec<DispatchResult> {
        // 1. Update selection_state. A re-contribution from an existing source
        // moves to the TAIL (retain-then-push), so vec order reflects recency:
        // SelectionResolution::Single resolves via `.last()`, so the "most
        // recent" predicate must be the last element, not the source's original
        // slot. For AND/OR strategies the RESULTS are order-independent; the only
        // cost is that reordering changes the emitted SQL string, so a re-contribution
        // of an identical predicate by a non-tail source can miss the SQL cache and
        // re-execute — a minor cache-warmth edge, never a wrong result. Linear
        // scan; ≤5 contributors per selection in the corpus.
        let contributor_key = contributor.clone();
        self.set_selection_state(name, contributor, predicate);

        // 1b. Automatic pre-aggregation: derive/refresh cube serves for this
        // selection's subscriber marks BEFORE dispatch, so the re-queries
        // below are served from a cube when one derives. Every bail inside
        // simply leaves no serve registered — the dispatch then runs the
        // direct query, unchanged. This is the coordinator-side trigger the
        // spec never declares.
        self.preagg_prepare(name, &contributor_key);

        // 2/3. Subscriber marks from the static analysis graph.
        let mark_indices = self.selection_subscriber_marks(name);
        if mark_indices.is_empty() {
            return Vec::new();
        }

        // 4. Per-subscriber emit + execute. emit_query computes the
        // per-subscriber `self_source` (parent plot path) internally and
        // calls compile_selection, so the coordinator does not need to
        // resolve per-subscriber predicates inline. Partial failure: each
        // mark's outcome is independent; an emit error on one mark does
        // not halt dispatch.
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = Some(selections.as_slice());

        // Clone param_state into an owned snapshot so we hold no borrow on
        // self while looping (execute_emitted needs &mut self for the
        // statement cache).
        let params_owned: ParamValues = self.param_state.clone();
        let params_ref = if params_owned.is_empty() {
            None
        } else {
            Some(&params_owned)
        };

        let mut results = Vec::new();
        for idx in mark_indices {
            let emitted = match self.emit_for_mark(idx, params_ref, selections_ref) {
                Ok(eq) => eq,
                Err(e) => {
                    results.push((idx, Err(EngineError::EmitFailed { cause: e })));
                    continue;
                }
            };

            let mark_kind = self.mark_kind_at(idx);
            let result = self.execute_emitted(idx, &mark_kind, &emitted);
            results.push((idx, result));
        }

        results
    }

    /// Retract a contributor's predicate from `selection_state[name]` and
    /// re-execute every subscriber to that selection. Symmetric to
    /// [`Self::propagate_selection`].
    ///
    /// Linear-scan find-and-remove on the contributor list. If the named
    /// selection does not exist OR the contributor is not in its list, this
    /// is a silent no-op: returns an empty result vec, leaves
    /// `selection_state` untouched, fires no queries.
    ///
    /// On a successful removal, looks up subscribers via
    /// `analysis.selection_subscribers`, filters to mark components, and
    /// re-emits + re-executes each subscriber against the now-reduced
    /// selection state. Partial-failure shape mirrors `propagate_selection`:
    /// each mark's result is independent; a per-mark emit/execute error
    /// never halts the dispatch loop.
    ///
    /// Backs `SelectionDispatcher::clear`.
    pub fn clear_selection(
        &mut self,
        name: &str,
        contributor: ComponentPath,
    ) -> Vec<DispatchResult> {
        // 1. Locate and remove the contributor's slot. Silent no-op on miss.
        if !self.clear_selection_state(name, contributor) {
            return Vec::new();
        }

        // 2/3. Subscriber marks from the static analysis graph.
        let mark_indices = self.selection_subscriber_marks(name);
        if mark_indices.is_empty() {
            return Vec::new();
        }

        // 4. Per-subscriber emit + execute against the reduced selection set.
        //    Same shape as propagate_selection's dispatch loop.
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = Some(selections.as_slice());

        let params_owned: ParamValues = self.param_state.clone();
        let params_ref = if params_owned.is_empty() {
            None
        } else {
            Some(&params_owned)
        };

        let mut results = Vec::new();
        for idx in mark_indices {
            let emitted = match self.emit_for_mark(idx, params_ref, selections_ref) {
                Ok(eq) => eq,
                Err(e) => {
                    results.push((idx, Err(EngineError::EmitFailed { cause: e })));
                    continue;
                }
            };

            let mark_kind = self.mark_kind_at(idx);
            let result = self.execute_emitted(idx, &mark_kind, &emitted);
            results.push((idx, result));
        }

        results
    }

    /// Emit the SQL query that [`Self::execute_mark`] would run for `index`
    /// under the session's current param, selection, and navigation state,
    /// without executing it against DuckDB.
    ///
    /// # Errors
    ///
    /// Propagates query-emission failures as [`EngineError::EmitFailed`].
    pub fn emitted_sql_for_mark(&self, index: usize) -> Result<String, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        self.emit_for_mark(index, params, selections_ref)
            .map(|eq| eq.sql)
            .map_err(|e| EngineError::EmitFailed { cause: e })
    }

    /// Update `selection_state[name]` for `contributor` without preparing
    /// pre-aggregation serves or executing subscriber marks.
    pub fn set_selection_state(
        &mut self,
        name: &str,
        contributor: ComponentPath,
        predicate: Predicate,
    ) {
        let entries = self.selection_state.entry(name.to_string()).or_default();
        entries.retain(|(p, _)| p != &contributor);
        entries.push((contributor, predicate));
    }

    /// Apply a selection update to `selection_state` and prepare pre-aggregation
    /// serves scoped to `only_marks`, deferring query execution to the caller.
    pub fn prepare_selection_for(
        &mut self,
        name: &str,
        contributor: ComponentPath,
        predicate: Predicate,
        only_marks: &HashSet<usize>,
    ) {
        let contributor_key = contributor.clone();
        self.set_selection_state(name, contributor, predicate);
        self.preagg_prepare_for(name, &contributor_key, Some(only_marks));
    }

    /// Retract a contributor's predicate from `selection_state[name]` without
    /// immediately executing subscriber marks.
    pub fn clear_selection_state(&mut self, name: &str, contributor: ComponentPath) -> bool {
        let Some(entries) = self.selection_state.get_mut(name) else {
            return false;
        };
        if let Some(idx) = entries.iter().position(|(p, _)| p == &contributor) {
            entries.remove(idx);
            true
        } else {
            false
        }
    }

    /// Update `param_state[name]` without executing subscribers.
    pub fn set_param_state(&mut self, name: &str, value: SpecValue) {
        self.param_state.insert(name.to_string(), value);
    }

    /// Apply a settled navigation extent to `plot` and refresh its cube serves
    /// when one of `plot`'s marks appears in `only_marks`.
    pub fn prepare_navigation_for(
        &mut self,
        plot: &str,
        extent: NavigationExtent,
        only_marks: &HashSet<usize>,
    ) {
        self.set_navigation_extent(plot, extent);
        let touches_active = (0..self.mark_index_map.len())
            .any(|i| only_marks.contains(&i) && self.mark_plot_path(i).as_deref() == Some(plot));
        if touches_active {
            self.preagg_prepare_navigation(plot);
        }
    }

    /// Execute a single mark's query by its depth-first index.
    ///
    /// Uses the current param_state and selection_state for query emission,
    /// so marks see the latest param values (set via propagate_param) and
    /// the latest selection predicates (set via propagate_selection).
    pub fn execute_mark(&mut self, index: usize) -> Result<Vec<RecordBatch>, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let emitted = self
            .emit_for_mark(index, params, selections_ref)
            .map_err(|e| EngineError::EmitFailed { cause: e })?;

        let mark_kind = self.mark_kind_at(index);
        self.execute_emitted(index, &mark_kind, &emitted)
    }

    /// The Arrow schema this mark's own draw query reports, without needing a
    /// single matching row: DuckDB's `Arrow::get_schema` reads the prepared
    /// statement's own result columns, so this is exact even when [`Self::execute_mark`]
    /// on the same query just returned zero batches for it.
    ///
    /// The one caller is the shell's empty-under-navigation fallback: a plot
    /// whose navigated extent has no rows beneath it still needs its marks'
    /// real column types to build a genuinely empty [`RecordBatch`] the
    /// render path can lay axes out from — guessing a type would risk a
    /// renderer's own downcast on a column the query did not supply.
    ///
    /// Goes through `emit_for_mark`, so it carries the SAME
    /// navigation passes, params and selections `execute_mark` would — the
    /// schema asked for here is the schema THAT query would have returned,
    /// not a second guess at it.
    ///
    /// `&self`, deliberately, as [`Self::step_rows_count`] and
    /// [`Self::distinct_values`]: it bypasses the plan cache and the
    /// SQL→batches cache, so asking for a schema does not touch either one.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_mark`]: emit failure for an inline/data-less mark,
    /// or a classified [`EngineError`] if DuckDB rejects the query.
    pub fn mark_schema(&self, index: usize) -> Result<SchemaRef, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let emitted = self
            .emit_for_mark(index, params, selections_ref)
            .map_err(|e| EngineError::EmitFailed { cause: e })?;
        let mark_kind = self.mark_kind_at(index);
        let mut stmt = self
            .conn
            .prepare(&emitted.sql)
            .map_err(|e| self.classify_query_failure(index, &mark_kind, emitted.sql.clone(), e))?;
        let arrow = stmt
            .query_arrow(duckdb::params![])
            .map_err(|e| self.classify_query_failure(index, &mark_kind, emitted.sql.clone(), e))?;
        Ok(arrow.get_schema())
    }

    /// Execute the ROW-LEVEL query for a mark's step — every column of the
    /// step's materialisation, under the current `param_state` and
    /// `selection_state`. This is the tabular ("grid") surface's read path.
    ///
    /// It shares the mark's live selection predicate with [`Self::execute_mark`]
    /// bit-for-bit **at [`RowsAudience::Plot`]**: both go through
    /// `brightfield_sql`'s one selection-compile path (`emit_rows_query` reuses
    /// the same `compile_selection` as `emit_query`), so a grid and a chart at
    /// the same step issue two queries over the SAME source view with the SAME
    /// `WHERE`. At [`RowsAudience::Reader`] the `WHERE` is deliberately the
    /// selection's value instead — see the enum. Neither filters a materialised
    /// batch client-side; the predicate is in the SQL.
    ///
    /// Errors as [`Self::execute_mark`]: a mark without a `from`-source (inline
    /// data) has no materialisation to tabulate and returns
    /// [`EngineError::EmitFailed`].
    pub fn execute_step_rows(
        &mut self,
        index: usize,
        audience: RowsAudience,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let emitted = emit_rows_query(&self.spec, index, params, selections_ref, audience)
            .map_err(|e| EngineError::EmitFailed { cause: e })?;

        let mark_kind = self.mark_kind_at(index);
        self.execute_emitted(index, &mark_kind, &emitted)
    }

    /// The emitted rows SQL for a mark's step under the CURRENT
    /// `param_state` / `selection_state` — the single string both
    /// [`Self::execute_step_rows`] and the windowed reads below wrap. One
    /// emission path (`emit_rows_query`, the same `compile_selection` the
    /// chart's `emit_query` uses), so every step-rows surface — full read,
    /// count, window — queries the identical filtered row set by construction.
    fn step_rows_sql(&self, index: usize, audience: RowsAudience) -> Result<String, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        emit_rows_query(&self.spec, index, params, selections_ref, audience)
            .map(|emitted| emitted.sql)
            .map_err(|e| EngineError::EmitFailed { cause: e })
    }

    /// A mark's rows as the plot draws them, with the spec's parameters and
    /// **no selection at all**: what a region of dense points describes is the
    /// plot's own view, so a brush on another plot must not redraw it.
    ///
    /// The same emitter as `step_rows_sql`, called with no selections
    /// where that one passes the held ones.
    ///
    /// # Errors
    ///
    /// Emit failure for an inline or data-less mark.
    pub fn region_rows_sql(&self, index: usize) -> Result<String, EngineError> {
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        emit_rows_query(&self.spec, index, params, None, RowsAudience::Plot)
            .map(|emitted| emitted.sql)
            .map_err(|e| EngineError::EmitFailed { cause: e })
    }

    /// A reader on a second connection to this session's database, for a
    /// worker thread: the regions' reads, and the grid's read ahead of a
    /// scroll. Tables and views the session made are visible to it;
    /// connection-local TEMP tables are not (see [`RegionReader`]).
    /// [`Session::materialise_source`] narrows global memory settings while it
    /// copies, so a region read should not run during an open's materialise.
    ///
    /// # Errors
    ///
    /// DuckDB would not open the second connection.
    pub fn region_reader(&self) -> Result<RegionReader, EngineError> {
        let conn = self
            .conn
            .try_clone()
            .map_err(|cause| EngineError::ConnectionFailed { cause })?;
        Ok(RegionReader {
            interrupt: conn.interrupt_handle(),
            conn,
        })
    }

    /// The row COUNT of a mark's step materialisation under the current
    /// interaction state — `count(*)` over the exact SQL
    /// [`Self::execute_step_rows`] runs, evaluated inside DuckDB.
    ///
    /// This is one half of the tabular surface's *windowed* read path (the
    /// other is [`Self::execute_step_rows_window`]): a virtualised grid sizes
    /// its scroll range from this count and then queries only the visible
    /// window, so a step larger than memory is never materialised client-side.
    /// Unlike the window read, this wrap imposes no `ORDER BY`: `count(*)` is
    /// order-independent, so ordering it would buy nothing and cost a sort.
    ///
    /// `&self`, deliberately: it rides the raw query path (as
    /// [`Self::distinct_values`] does) rather than `execute_emitted`, so it
    /// touches neither the plan cache nor the SQL→batches LRU — a scroll
    /// position change can never evict a chart's cached result.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_step_rows`]: emit failure for an inline/data-less
    /// mark, or [`EngineError::QueryFailed`] if DuckDB rejects the query.
    pub fn step_rows_count(
        &self,
        index: usize,
        audience: RowsAudience,
    ) -> Result<u64, EngineError> {
        let rows_sql = self.step_rows_sql(index, audience)?;
        self.count_rows(index, &rows_sql)
    }

    /// [`Self::step_rows_count`] narrowed to the rows `condition` keeps — the
    /// count a grid sizes its scroll range from while it shows a view of the
    /// step.
    ///
    /// **A view is an argument to the read, not state.** Nothing about the
    /// session changes: no selection is published, no parameter moves, and
    /// the next read without a condition, or a chart drawn from the same step,
    /// sees every row it saw before.
    ///
    /// `condition` is any SQL condition, used as written, under the rule `arc`
    /// records a condition by: DuckDB must parse `SELECT 1 WHERE <condition>`
    /// as exactly one statement, or the condition is refused before anything
    /// holding it reaches the connection.
    ///
    /// # Errors
    ///
    /// [`EngineError::ConditionRefused`] for a condition that fails that rule;
    /// otherwise as [`Self::step_rows_count`], including DuckDB's own
    /// [`EngineError::QueryFailed`] for a condition that is one statement but
    /// does not bind to the step's columns.
    pub fn step_rows_count_where(
        &self,
        index: usize,
        audience: RowsAudience,
        condition: &str,
    ) -> Result<u64, EngineError> {
        let view = RowsView {
            condition: Some(condition.to_string()),
            order: None,
        };
        self.step_rows_count_view(index, audience, &view)
    }

    /// [`Self::step_rows_count`] under `view`: the rows its condition keeps.
    /// The order does not change a count, but it is still held to its rule and
    /// bound against the step's columns, so a view refuses the same way
    /// whichever read it is handed to: an order the window read would refuse —
    /// a column the step does not have, or `ALL` — is DuckDB's error here
    /// too (`an_order_naming_a_missing_column_is_refused_by_the_count` in
    /// `crates/brightfield-engine/tests/rows_under_view.rs`).
    ///
    /// # Errors
    ///
    /// As [`Self::step_rows_count_where`], plus [`EngineError::OrderRefused`],
    /// and DuckDB's own [`EngineError::QueryFailed`] for an order that does not
    /// bind.
    pub fn step_rows_count_view(
        &self,
        index: usize,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<u64, EngineError> {
        if let Some(order) = &view.order {
            gate_order(order)?;
        }
        let rows_sql = self.step_rows_sql_view(index, audience, view)?;
        if view.order.is_some() {
            // The read the grid pages with, at no rows: bound and planned
            // exactly as a window is, so an order the window read refuses
            // (`ALL`, which DuckDB takes alone but not before the tie-break
            // positions) is refused here too, and the check and the read
            // cannot disagree.
            let probe = self.window_view_sql(index, 0, 0, audience, view)?;
            self.query_arrow_raw(&probe).map_err(|e| {
                self.classify_query_failure(index, &self.mark_kind_at(index), probe.clone(), e)
            })?;
        }
        self.count_rows(index, &rows_sql)
    }

    /// The emitted rows SQL for a mark's step, narrowed to the rows
    /// `condition` keeps.
    ///
    /// # The rule a condition is held to
    ///
    /// The duckdb crate's `prepare` runs every statement in its text before
    /// the last, so a condition carrying `; CREATE TABLE …` would run that
    /// statement on this session's connection. [`condition_statement_count`]
    /// counts `SELECT 1 WHERE <condition>` with DuckDB's own parser — the probe
    /// `arc` counts before it records a condition — and a count of one is
    /// composed while any other is refused, as
    /// `a_condition_carrying_a_second_statement_is_refused_and_runs_nothing` in
    /// `crates/brightfield-engine/tests/rows_under_condition.rs` reads. The
    /// grid's read and `arc`'s record therefore refuse by one rule.
    ///
    /// The probe, not the composed query, is what is counted, because the
    /// probe is the text `arc` counts: the composed query's count depends on
    /// this function's own text around the condition, and a rule stated over
    /// it would be a second rule for Save and the grid to disagree by. The
    /// probe's parentheses also matter: `SELECT 1 WHERE` opens none, so a
    /// condition that closes the ones composed around it below — to end the
    /// read's statement and balance a statement of its own after it — does not
    /// parse as a probe and is refused.
    ///
    /// # Why the condition sits on a line of its own, in parentheses
    ///
    /// A condition may end in a `--` comment, `house_age > 40 -- note`. Written
    /// inline, the comment would run to the end of the query and swallow what
    /// the caller wraps after it — the `LIMIT` and `OFFSET` of a window — so
    /// the first 1,000-row page would hold the 3,402 rows that condition keeps,
    /// as `a_trailing_comment_swallows_neither_the_limit_nor_the_offset` in
    /// `crates/brightfield-engine/tests/rows_under_condition.rs` measures when
    /// the condition is written inline. The newline after the
    /// condition ends the comment. The parentheses keep it a condition: text
    /// that continues a query instead, `true UNION ALL SELECT …`, is a syntax
    /// error inside them rather than rows from somewhere else.
    fn step_rows_sql_where(
        &self,
        index: usize,
        audience: RowsAudience,
        condition: &str,
    ) -> Result<String, EngineError> {
        gate_condition(condition)?;
        let rows_sql = self.step_rows_sql(index, audience)?;
        Ok(format!(
            "SELECT * FROM ({rows_sql}) AS bf_step_rows_where WHERE (\n{condition}\n)"
        ))
    }

    /// The emitted rows SQL narrowed by `view`'s condition, if it has one.
    fn step_rows_sql_view(
        &self,
        index: usize,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<String, EngineError> {
        match &view.condition {
            Some(condition) => self.step_rows_sql_where(index, audience, condition),
            None => self.step_rows_sql(index, audience),
        }
    }

    /// `count(*)` over `rows_sql`, for the mark at `index` — the body both
    /// [`Self::step_rows_count`] and [`Self::step_rows_count_where`] run.
    fn count_rows(&self, index: usize, rows_sql: &str) -> Result<u64, EngineError> {
        let sql = format!("SELECT count(*) AS n FROM ({rows_sql}) AS bf_step_rows");
        let batches = self.query_arrow_raw(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })?;
        let count = batches
            .first()
            .filter(|b| b.num_rows() > 0)
            .and_then(|b| {
                b.column(0)
                    .as_any()
                    .downcast_ref::<duckdb::arrow::array::Int64Array>()
                    .map(|a| a.value(0))
            })
            .unwrap_or(0);
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// A WINDOW of a mark's step rows — `ORDER BY ALL LIMIT limit OFFSET
    /// offset` wrapped around the identical emitted rows SQL
    /// [`Self::execute_step_rows`] executes, under the same live
    /// `param_state` / `selection_state`.
    ///
    /// This is the visible-window read a virtualised grid scrolls with: the
    /// window bound goes into the SQL, DuckDB materialises only the window,
    /// and the client never holds more than `limit` rows — the client-side
    /// alternative (materialise the result set, scroll it in memory) is the
    /// architecture this seam exists to reject. Because the inner SQL comes
    /// from the one emission path, a windowed read can never see a row set the
    /// chart's query would not.
    ///
    /// # Why this read orders (`ORDER BY ALL`)
    ///
    /// `LIMIT`/`OFFSET` windows are only coherent over a total order, and the
    /// step's own materialisation order is not one: DuckDB preserves insertion
    /// order per execution, but a view body containing order-unstable
    /// operators (`GROUP BY`, hash joins, `DISTINCT`) may hand back a
    /// different permutation on every execution. Unordered windows over such
    /// a step tear — adjacent pages duplicate and lose rows, and re-reading
    /// the same window returns different rows. So the windowed read — alone;
    /// [`Self::step_rows_count`] needs no order — wraps the emitted rows
    /// query in `ORDER BY ALL`: every emitted column, left to right, a
    /// deterministic total order over the step's own schema. Rows that are
    /// full duplicates across every column stay mutually interchangeable
    /// under that order, which is harmless here: any permutation of
    /// identical rows yields byte-identical windows.
    ///
    /// The order makes a deep offset cost an ordered scan of the prefix on
    /// every read. That cost is carried on the same terms as this read being
    /// synchronous at all (the posture the [`coordinator`] module note
    /// records): a known item for the later materialisation layer, not this
    /// wrap's to fix.
    ///
    /// `&self` for the reason [`Self::step_rows_count`] is: the raw query
    /// path, no cache traffic.
    ///
    /// # Errors
    ///
    /// As [`Self::step_rows_count`].
    pub fn execute_step_rows_window(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let rows_sql = self.step_rows_sql(index, audience)?;
        self.window_rows(index, &rows_sql, offset, limit)
    }

    /// [`Self::execute_step_rows_window`] narrowed to the rows `condition`
    /// keeps — the page a grid shows while it shows a view of the step. The
    /// view changes no state; see [`Self::step_rows_count_where`], whose rule
    /// for `condition` this read shares.
    ///
    /// # Errors
    ///
    /// As [`Self::step_rows_count_where`].
    pub fn execute_step_rows_window_where(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
        condition: &str,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let view = RowsView {
            condition: Some(condition.to_string()),
            order: None,
        };
        self.execute_step_rows_window_view(index, offset, limit, audience, &view)
    }

    /// [`Self::execute_step_rows_window`] under `view`: its condition narrows
    /// the rows and its order, when set, leads the sort, with the step's columns
    /// after it so that ties between equal keys still fall in one fixed order
    /// and adjacent pages neither repeat nor lose a row.
    ///
    /// # Errors
    ///
    /// As [`Self::step_rows_count_view`].
    pub fn execute_step_rows_window_view(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let sql = self.window_view_sql(index, offset, limit, audience, view)?;
        self.query_arrow_raw(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })
    }

    /// The SQL [`Self::execute_step_rows_window_view`] runs for the same
    /// arguments, for a reader on another connection
    /// ([`Self::region_reader`]) to run off the UI thread: the grid reads the
    /// window ahead of a scroll this way, so the frame does not wait on it.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_step_rows_window_view`], short of running the page.
    pub fn step_rows_window_view_sql(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<String, EngineError> {
        self.window_view_sql(index, offset, limit, audience, view)
    }

    /// The SQL of the window `view` reads: the page, ordered.
    fn window_view_sql(
        &self,
        index: usize,
        offset: u64,
        limit: u64,
        audience: RowsAudience,
        view: &RowsView,
    ) -> Result<String, EngineError> {
        if let Some(order) = &view.order {
            gate_order(order)?;
        }
        let rows_sql = self.step_rows_sql_view(index, audience, view)?;
        let Some(order) = &view.order else {
            return Ok(unordered_window_sql(&rows_sql, offset, limit));
        };
        // DuckDB rejects `ALL` after an order list, so the tie-break lists
        // the step's columns by position instead, giving the same total order
        // `ORDER BY ALL` does. The order sits on lines of its own so a
        // trailing `--` comment ends before what follows it, and has no
        // parentheses because a direction (`DESC`) is not an expression.
        let described = format!("SELECT count(*) FROM (DESCRIBE SELECT * FROM ({rows_sql}))");
        let width: i64 = self
            .conn
            .query_row(&described, [], |r| r.get(0))
            .map_err(|e| {
                self.classify_query_failure(index, &self.mark_kind_at(index), described.clone(), e)
            })?;
        Ok(ordered_window_sql(&rows_sql, order, width, offset, limit))
    }

    /// The distinct columns `condition` names, in order of first appearance,
    /// as DuckDB's own parser reads them (`json_serialize_sql` over
    /// `SELECT 1 FROM t WHERE <condition>`).
    ///
    /// # Errors
    ///
    /// [`EngineError::ConditionRefused`] as the reads refuse it.
    ///
    /// Columns referenced inside a subquery are reported too.
    pub fn condition_columns(&self, condition: &str) -> Result<Vec<String>, EngineError> {
        gate_condition(condition)?;
        self.parsed_columns(&format!("SELECT 1 FROM t WHERE {condition}"))
            .map_err(|message| EngineError::ConditionRefused {
                condition: condition.to_string(),
                refusal: error::ConditionRefusal::Unparseable { message },
            })
    }

    /// [`Self::condition_columns`] for an order
    /// (`SELECT 1 FROM t ORDER BY <order>`).
    ///
    /// # Errors
    ///
    /// [`EngineError::OrderRefused`] as the reads refuse it.
    ///
    /// Columns referenced inside a subquery are reported too.
    pub fn order_columns(&self, order: &str) -> Result<Vec<String>, EngineError> {
        gate_order(order)?;
        self.parsed_columns(&format!("SELECT 1 FROM t ORDER BY {order}"))
            .map_err(|message| EngineError::OrderRefused {
                order: order.to_string(),
                refusal: error::ConditionRefusal::Unparseable { message },
            })
    }

    /// The column names `sql`'s parse tree references, distinct, in order of
    /// first appearance. `sql` must already have passed the one-statement gate.
    fn parsed_columns(&self, sql: &str) -> Result<Vec<String>, String> {
        let tree = serialized_sql(&self.conn, sql)?;
        let mut out = Vec::new();
        collect_column_refs(&tree, &mut out);
        Ok(out)
    }

    /// The value of `column` in row `row` (counting from 0) of the step under
    /// `view`, as the text of a SQL literal that equals it.
    ///
    /// The row is the one a window under the same view shows at that position:
    /// the read is `OFFSET row LIMIT 1` through the same ordered SQL.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_step_rows_window_view`]; a `column` the step does
    /// not have is DuckDB's own [`EngineError::QueryFailed`]. A `row` past the
    /// end of the view is [`EngineError::NoSuchRow`], so it is not read as a
    /// NULL cell, as `a_row_past_the_end_is_not_a_null_cell` in
    /// `crates/brightfield-engine/tests/rows_under_view.rs` reads.
    pub fn cell_literal(
        &self,
        index: usize,
        audience: RowsAudience,
        view: &RowsView,
        row: u64,
        column: &str,
    ) -> Result<CellLiteral, EngineError> {
        use duckdb::arrow::array::{
            Array, BooleanArray, Float32Array, Float64Array, Int16Array, Int32Array, Int64Array,
            Int8Array, StringArray, UInt16Array, UInt32Array, UInt64Array, UInt8Array,
        };
        use duckdb::arrow::datatypes::{DataType, TimeUnit};
        let window = self.window_view_sql(index, row, 1, audience, view)?;
        let quoted = column.replace('"', "\"\"");
        let sql = format!(
            "SELECT \"{quoted}\", CAST(\"{quoted}\" AS VARCHAR) AS bf_cell_text \
             FROM ({window}) AS bf_cell"
        );
        let batches = self.query_arrow_raw(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })?;
        let Some(batch) = batches.iter().find(|b| b.num_rows() > 0) else {
            return Err(EngineError::NoSuchRow { row });
        };
        let value = batch.column(0);
        if value.is_null(0) {
            return Ok(CellLiteral::Null);
        }
        let text = batch
            .column(1)
            .as_any()
            .downcast_ref::<StringArray>()
            .map(|a| a.value(0).to_string())
            .unwrap_or_default();
        let quote = |t: &str| format!("'{}'", t.replace('\'', "''"));
        macro_rules! shown {
            ($t:ty) => {
                value
                    .as_any()
                    .downcast_ref::<$t>()
                    .map(|a| a.value(0).to_string())
            };
        }
        let literal = match value.data_type() {
            DataType::Int8 => shown!(Int8Array),
            DataType::Int16 => shown!(Int16Array),
            DataType::Int32 => shown!(Int32Array),
            DataType::Int64 => shown!(Int64Array),
            DataType::UInt8 => shown!(UInt8Array),
            DataType::UInt16 => shown!(UInt16Array),
            DataType::UInt32 => shown!(UInt32Array),
            DataType::UInt64 => shown!(UInt64Array),
            DataType::Boolean => shown!(BooleanArray),
            DataType::Float32 | DataType::Float64 => {
                let f = match value.data_type() {
                    DataType::Float32 => value
                        .as_any()
                        .downcast_ref::<Float32Array>()
                        .map(|a| f64::from(a.value(0))),
                    _ => value
                        .as_any()
                        .downcast_ref::<Float64Array>()
                        .map(|a| a.value(0)),
                };
                f.map(|f| {
                    if f.is_finite() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
                        // A whole number below 2^53 as its digits: DuckDB
                        // reads them as an integer that compares equal to
                        // the double exactly, and `house_age = 28` reads as
                        // the analyst would write it where `2.8e1` would not.
                        #[allow(clippy::cast_possible_truncation)]
                        let whole = f as i64;
                        whole.to_string()
                    } else if f.is_finite() {
                        // Exponent form: DuckDB reads a literal with an
                        // exponent as a DOUBLE, where plain digits with a
                        // point read as a DECIMAL that rounds a tiny or huge
                        // value. The text is Rust's shortest one that parses
                        // back to the same float; for an f32 widened to f64
                        // that is the widened value the column holds.
                        format!("{f:e}")
                    } else {
                        format!("{}::DOUBLE", quote(&text))
                    }
                })
            }
            DataType::Utf8 => Some(quote(&text)),
            DataType::Date32 | DataType::Date64 => Some(format!("DATE {}", quote(&text))),
            DataType::Timestamp(TimeUnit::Nanosecond, None) => {
                Some(format!("{}::TIMESTAMP_NS", quote(&text)))
            }
            DataType::Timestamp(_, None) => Some(format!("TIMESTAMP {}", quote(&text))),
            DataType::Timestamp(_, Some(_)) => Some(format!("TIMESTAMPTZ {}", quote(&text))),
            _ => None,
        };
        // A type with no literal form of its own is compared by its text.
        Ok(CellLiteral::Value(literal.unwrap_or_else(|| quote(&text))))
    }

    /// `ORDER BY ALL LIMIT limit OFFSET offset` over `rows_sql`, for the mark
    /// at `index` — the read of a window with no order of its own. A window
    /// under a [`RowsView`] with an order builds its SQL in
    /// [`Self::window_view_sql`], which shares [`unordered_window_sql`] for the
    /// case without one.
    fn window_rows(
        &self,
        index: usize,
        rows_sql: &str,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        let sql = unordered_window_sql(rows_sql, offset, limit);
        self.query_arrow_raw(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })
    }

    /// **The nearest drawn row to a point on a mark**, as at most one row of
    /// the columns `probe` asked for.
    ///
    /// Wrapped around the same emitted rows SQL [`Self::execute_step_rows`]
    /// runs at [`RowsAudience::Plot`], so the row this hands back is one the
    /// mark is *currently drawing*: the static `data.filter` and the live
    /// selection predicate are both already inside `rows_sql`, and a brush
    /// that has narrowed the mark has narrowed what can be found here. See
    /// [`crate::nearest`] for the wrap's shape and for why the distance is
    /// measured in pixels.
    ///
    /// # Why [`RowsAudience::Plot`] and not [`RowsAudience::Reader`]
    ///
    /// A hover names the dot under the pointer, so it has to search the row
    /// set the mark DREW, and `Plot` is the audience whose `WHERE` is
    /// byte-identical to the one `emit_query` compiled for that mark. Under
    /// `select: crossfilter` a plot is not filtered by the clause it published
    /// itself, so brushing a plot and then hovering it leaves the dots outside
    /// the brush on screen; a read asking as `Reader` would apply that clause
    /// and come back empty over a dot the user can see, or name a farther row
    /// that survived it. The grid pane and the status band ask as
    /// `Reader` because they draw no mark and publish no clause — see the
    /// enum. Held by
    /// `a_hover_reads_what_its_own_brushed_plot_still_draws`.
    ///
    /// # Why this is not [`Self::execute_step_rows`] with a filter
    ///
    /// Two reasons, and the second is the load-bearing one. The row set is
    /// bounded in DuckDB rather than in the caller, so the client never holds
    /// more than the one row — a hover over a ten-million-row step reads one
    /// row, not ten million. And this read is **uncached** ([`Self::execute_uncached`]):
    /// a pointer resting at a new pixel is a new query string each time, so
    /// caching them would evict the chart's own results to store answers
    /// nobody asks twice.
    ///
    /// The read raises [`Self::duckdb_execute_count`] even so, because it *is*
    /// a DuckDB execute and a counter that skipped it would report a hover as
    /// free — `a_hover_read_raises_the_execute_count_without_touching_the_cache`.
    ///
    /// # Errors
    ///
    /// As [`Self::execute_step_rows`]: emit failure for an inline or
    /// data-less mark, or [`EngineError::QueryFailed`] if DuckDB rejects the
    /// query. A probe that cannot be expressed — a degenerate axis, an empty
    /// column list; see [`nearest::nearest_row_sql`] — is not an error and
    /// comes back as a read that found no row.
    pub fn nearest_row(
        &mut self,
        index: usize,
        probe: &nearest::NearestProbe,
    ) -> Result<nearest::NearestRead, EngineError> {
        let rows_sql = self.step_rows_sql(index, RowsAudience::Plot)?;
        let Some(sql) = nearest::nearest_row_sql(&rows_sql, probe) else {
            return Ok(nearest::NearestRead::default());
        };
        let batches = self.execute_uncached(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })?;
        Ok(read_nearest(&batches, probe))
    }

    /// **The histogram bin under a point on a binned rect mark**: its low and
    /// high edges, step, count, source column, and (for a stacked histogram)
    /// its group category.
    ///
    /// Wraps the mark's own emitted aggregation SQL ([`Self::emit_for_mark`]),
    /// so the static `data.filter`, live crossfilter selection, parameters and
    /// navigation extents match the bars drawn on screen. Runs uncached through
    /// [`Self::execute_uncached`], raising [`Self::duckdb_execute_count`]
    /// without touching `sql_cache`, for the same reason [`Self::nearest_row`]
    /// does.
    ///
    /// Returns `Ok(None)` when the mark at `index` is not a binned rect, when
    /// the probe is not expressible (non-finite or negative count coordinate),
    /// or when no drawn bar covers the pointer.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::EmitFailed`] if the mark's query cannot be
    /// emitted, or [`EngineError::QueryFailed`] if DuckDB rejects the query.
    pub fn bin_at(
        &mut self,
        index: usize,
        probe: &nearest::BinProbe,
    ) -> Result<Option<nearest::BinRead>, EngineError> {
        let Some((axis, operand, group)) = collect_marks(&self.spec)
            .get(index)
            .and_then(|mark| binned_rect_spec(mark))
        else {
            return Ok(None);
        };
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let emitted = self
            .emit_for_mark(index, params, selections_ref)
            .map_err(|e| EngineError::EmitFailed { cause: e })?;
        let Some(sql) =
            nearest::bin_at_sql(&emitted.sql, axis, operand.name(), group.as_deref(), probe)
        else {
            return Ok(None);
        };
        let batches = self.execute_uncached(&sql).map_err(|e| {
            self.classify_query_failure(index, &self.mark_kind_at(index), sql.clone(), e)
        })?;
        Ok(read_bin(
            &batches,
            nearest::bin_source_column(&operand),
            group,
        ))
    }

    /// **The rows of `table` that matched no shape**: those whose `key` is
    /// null, counted over the whole table, with up to five of the values of
    /// `source_column`, the analyst's own column, that they hold. See
    /// [`Unmatched`] for the order.
    ///
    /// No selection, filter or sample applies: this says how much of the
    /// table its join covers, not what the page has picked
    /// (`the_note_ignores_a_brush`). Read from DuckDB directly and uncached,
    /// as [`Self::distinct_values`] is.
    ///
    /// # Errors
    ///
    /// [`EngineError::UnmatchedFailed`] when DuckDB refuses the read, such as
    /// for a table or column that is not there. The session stays usable.
    pub fn unmatched(
        &self,
        table: &str,
        key: &str,
        source_column: &str,
    ) -> Result<Unmatched, EngineError> {
        use duckdb::arrow::array::{Array, Int64Array, StringArray};
        use duckdb::arrow::compute::cast;
        use duckdb::arrow::datatypes::DataType;
        let fail = |reason: String| EngineError::UnmatchedFailed {
            table: table.to_string(),
            reason,
        };
        let col = format!("CAST(\"{}\" AS VARCHAR)", escape_ident(source_column));
        let sql = format!(
            "SELECT value, n, CAST(sum(n) OVER () AS BIGINT) AS total FROM ( \
             SELECT CASE WHEN trim({col}) = '' THEN NULL ELSE {col} END AS value, \
             count(*) AS n FROM \"{table}\" WHERE \"{key}\" IS NULL GROUP BY 1 \
             ) ORDER BY n DESC, value NULLS LAST LIMIT {UNMATCHED_TOP}",
            table = escape_ident(table),
            key = escape_ident(key),
        );
        let batches = self
            .query_arrow_raw(&sql)
            .map_err(|e| fail(e.to_string()))?;
        let mut out = Unmatched::default();
        for batch in &batches {
            let column = |i: usize, to: &DataType| {
                cast(batch.column(i), to).map_err(|e| fail(e.to_string()))
            };
            let values = column(0, &DataType::Utf8)?;
            let counts = column(1, &DataType::Int64)?;
            let totals = column(2, &DataType::Int64)?;
            let (Some(values), Some(counts), Some(totals)) = (
                values.as_any().downcast_ref::<StringArray>(),
                counts.as_any().downcast_ref::<Int64Array>(),
                totals.as_any().downcast_ref::<Int64Array>(),
            ) else {
                return Err(fail("the counts did not read as numbers".to_string()));
            };
            for row in 0..batch.num_rows() {
                let value = if values.is_null(row) {
                    UNMATCHED_BLANK.to_string()
                } else {
                    values.value(row).to_string()
                };
                let n = u64::try_from(counts.value(row)).unwrap_or(0);
                out.rows = u64::try_from(totals.value(row)).unwrap_or(0);
                out.top.push((value, n));
            }
        }
        Ok(out)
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
        self.query_arrow_raw(sql)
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
        if self.geometry_keys != keys {
            // As for a new sample rate: the cached SQL was emitted under the
            // old keys.
            self.cache.clear();
            self.sql_cache = SqlCache::default();
        }
        self.geometry_keys = keys;
    }

    /// The tables [`Session::set_geometry_keys`] named.
    #[must_use]
    pub fn geometry_keys(&self) -> &indexmap::IndexMap<String, GeometryKey> {
        &self.geometry_keys
    }

    /// The rate this session is sampling at, if any.
    #[must_use]
    pub fn sample(&self) -> Option<SampleRate> {
        self.sample
    }

    /// The navigation extent a plot is currently held at, if any.
    #[must_use]
    pub fn navigation_extent(&self, plot: &str) -> Option<&NavigationExtent> {
        self.nav_extents.get(plot)
    }

    /// Every plot's navigation extent — the one store the QUERY side and the
    /// render side both read, so a chart's axes and its numbers cannot describe
    /// different ranges.
    #[must_use]
    pub fn navigation_extents(&self) -> &HashMap<String, NavigationExtent> {
        &self.nav_extents
    }

    /// Hold `plot` at `extent` from now on, WITHOUT re-querying.
    ///
    /// A full extent removes the entry outright rather than storing an empty
    /// one, so "is this plot navigated" has one answer and a reset leaves the
    /// session byte-identical to one that was never navigated.
    ///
    /// Nothing is invalidated here on purpose. Cached batches are keyed by the
    /// literal emitted SQL, and the extent is IN that SQL — so an extent change
    /// cannot serve a stale batch, and returning to a previous extent (zoom out
    /// to where you were) is a cache hit rather than a re-scan.
    pub fn set_navigation_extent(&mut self, plot: &str, extent: NavigationExtent) {
        if extent.is_full() {
            self.nav_extents.remove(plot);
        } else {
            self.nav_extents.insert(plot.to_string(), extent);
        }
    }

    /// Hold `plot` at `extent` and re-query the marks that plot draws.
    ///
    /// The marks of OTHER plots are untouched: a navigation extent belongs to
    /// the plot the gesture happened on, and re-emitting a sibling would at
    /// best waste a query and at worst filter it on a column it does not have.
    pub fn navigate(&mut self, plot: &str, extent: NavigationExtent) -> Vec<DispatchResult> {
        self.set_navigation_extent(plot, extent);
        // Automatic pre-aggregation, the navigation half: derive/refresh this
        // plot's cube serves BEFORE dispatch, so the re-queries below are served
        // from a pre-aggregate when one derives. Every bail inside simply leaves
        // no serve registered and the dispatch runs the direct query — the same
        // transparent fallback the selection path has.
        self.preagg_prepare_navigation(plot);
        let indices: Vec<usize> = (0..self.mark_index_map.len())
            .filter(|&i| self.mark_plot_path(i).as_deref() == Some(plot))
            .collect();
        indices
            .into_iter()
            .map(|i| {
                let result = self.execute_mark(i);
                (i, result)
            })
            .collect()
    }

    /// The plot node path of a mark, by depth-first index — the identity a
    /// navigation extent is filed under, derived through the same
    /// `plot_node_path` the selection layer uses for self-exclusion so the two
    /// cannot disagree about which plot a mark belongs to.
    fn mark_plot_path(&self, index: usize) -> Option<String> {
        self.mark_index_map
            .iter()
            .find(|(_, (i, _))| *i == index)
            .map(|(path, _)| brightfield_spec::analysis::plot_node_path(path).to_string())
    }

    /// The mark's positional channel columns, unquoted — the names a navigation
    /// extent has to match to apply to this mark.
    fn positional_column_names(&self, index: usize) -> (Option<String>, Option<String>) {
        let unquote = |c: String| {
            c.strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .map(|s| s.replace("\"\"", "\""))
                .unwrap_or(c)
        };
        let (x, y) = positional_columns(&self.spec, index);
        (x.map(unquote), y.map(unquote))
    }

    /// The navigation passes this mark's emission carries: at most one, built
    /// from its own plot's extent.
    ///
    /// An axis applies only when the extent's column IS this mark's positional
    /// channel column. That match is what makes a multi-mark plot safe — a
    /// `rule` or `hexgrid` sibling with no positional column of its own is
    /// skipped rather than filtered on a column it never selected.
    fn navigation_passes(&self, index: usize) -> Vec<Box<dyn Pass>> {
        match self.navigation_pass(index) {
            Some(pass) => vec![Box::new(pass)],
            None => Vec::new(),
        }
    }

    /// [`Session::navigation_passes`] as the concrete pass, so a caller can ask
    /// it what it DECLINED as well as apply it.
    fn navigation_pass(&self, index: usize) -> Option<NavigationFilterPass> {
        let extent = self
            .mark_plot_path(index)
            .and_then(|plot| self.nav_extents.get(&plot))?;
        let (x_col, y_col) = self.positional_column_names(index);
        fn axis<'a>(
            a: Option<&'a AxisExtent>,
            col: Option<&String>,
        ) -> Option<(&'a str, f64, f64)> {
            a.filter(|a| col.is_some_and(|c| *c == a.column))
                .map(|a| (a.column.as_str(), a.min, a.max))
        }
        let x = axis(extent.x.as_ref(), x_col.as_ref());
        let y = axis(extent.y.as_ref(), y_col.as_ref());
        if x.is_none() && y.is_none() {
            return None;
        }
        Some(NavigationFilterPass::from_extents(x, y))
    }

    /// The marks of `plot` whose navigation extent could not be applied, and
    /// the axis columns each one bailed on.
    ///
    /// **The signal the pass computes and would otherwise throw away.** A
    /// [`Pushdown::Decline`](brightfield_sql::navigation_filter_pass::Pushdown)
    /// leaves the mark's SQL byte-identical, so an aggregating mark beside a
    /// row-drawing one keeps summarising the WHOLE column while its neighbour
    /// narrows to the frame — a regression fit over fifteen points drawn
    /// beneath ten of them, spanning an x range wider than the plot. Nothing
    /// in the picture says which of the two happened, so the surface has to,
    /// and this is what it reads.
    ///
    /// Empty for a plot at full extent, for a plot every mark of which
    /// rescoped, and for a plot the extent names no column of. The plan each
    /// axis is resolved against comes from
    /// [`plan_for_mark`](brightfield_sql::emit::plan_for_mark) — the same plan
    /// the emitter hands the pass, not a second guess at it.
    #[must_use]
    pub fn declined_navigation(&self, plot: &str) -> Vec<DeclinedMark> {
        if !self.nav_extents.contains_key(plot) {
            return Vec::new();
        }
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let kinds = brightfield_sql::emit::collect_marks(&self.spec);
        (0..self.mark_index_map.len())
            .filter(|&i| self.mark_plot_path(i).as_deref() == Some(plot))
            .filter_map(|index| {
                let pass = self.navigation_pass(index)?;
                let plan = brightfield_sql::emit::plan_for_mark_keyed(
                    &self.spec,
                    index,
                    selections_ref,
                    self.sample,
                    &self.geometry_keys,
                )
                .ok()?;
                let axes = pass.declined(&plan);
                if axes.is_empty() {
                    return None;
                }
                Some(DeclinedMark {
                    index,
                    kind: kinds.get(index).map(|m| m.kind)?,
                    axes,
                })
            })
            .collect()
    }

    /// The one emit site every chart execution path goes through, so a re-query
    /// cannot silently drop the sample the first paint applied — nor the extent
    /// the last navigation gesture settled on.
    fn emit_for_mark(
        &self,
        index: usize,
        params: Option<&ParamValues>,
        selections: Option<&[SelectionPredicate]>,
    ) -> Result<EmittedQuery, brightfield_sql::error::EmitError> {
        let passes = self.navigation_passes(index);
        emit_query_keyed(
            &self.spec,
            index,
            params,
            selections,
            &passes,
            self.sample,
            &self.geometry_keys,
        )
    }

    /// What a sampled mark's plot needs to stay honest: the row count the
    /// query would have returned unsampled, and the positional domains it
    /// would have spanned.
    ///
    /// **Why the domains, and not just the count.** A continuous domain is
    /// inferred client-side by walking the drawn batch. Draw one row in
    /// sixteen and the inferred extent shrinks toward the interior, so the
    /// axis ticks move — and the brush inverts through those same scales, so a
    /// drag on a sampled plot would dispatch a different interval to every
    /// other plot than the same drag on the complete one. That would also make
    /// a sampled chart distinguishable from a complete one for entirely the
    /// wrong reason: the sign-off is about whether the treatment reads, not
    /// about whether the axes moved.
    ///
    /// Returns `None` when the session is not sampling, so an unsampled
    /// chart's emitted SQL **and its query count** are byte-unchanged — the
    /// extra query exists only where a sample does.
    ///
    /// **And `None` for a mark the rate did not actually reach.** A session
    /// rate is set on the session, but the emitter applies the clause only to
    /// non-aggregating plans: an aggregating mark's rows are bins, and sampling
    /// bins is not sampling data. Facts returned for such a mark come back with
    /// `rows` equal to the drawn count, and the caller draws
    /// `SAMPLED — 100 of 100 rows drawn` across a plot that was never sampled —
    /// a notice that is false in the direction this whole device exists to make
    /// impossible. So the question is asked of the EMITTER rather than
    /// re-derived here: thread the rate, thread nothing, and compare. Equal SQL
    /// means the clause did not apply, and there is no sample to be honest
    /// about. A guard that re-implemented `plan_aggregates` would be one
    /// refactor away from disagreeing with it silently.
    ///
    /// **Measured once per statement, not once per call.** A pan or a zoom
    /// re-composites the picture at the new frame long before the gesture
    /// settles, and each of those repaints asks this. The measurement is over
    /// the unsampled rows by construction — that is what makes it the answer
    /// a sample cannot give — so repeating it per frame is the
    /// difference between a gesture that reads as navigation and one that
    /// reads as a stall. The statement emitted below IS the fingerprint —
    /// the mark's source, its static filter, the live selection predicate,
    /// the interpolated params and the session's navigation extent all reach
    /// the measurement through that text, so a fact set is served back for
    /// exactly as long as the text is unchanged. What the text does not carry
    /// is which channels the facts are measured on;
    /// `Session::invalidate_derived_state` holds that half, and says why.
    ///
    /// # Errors
    /// Returns the DuckDB error if the facts query fails.
    pub fn unsampled_mark_facts(&mut self, index: usize) -> Option<Result<MarkFacts, EngineError>> {
        self.sample?;
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        // Emitted with NO rate: this is the picture the sample is a sample OF.
        // The navigation passes are carried on BOTH sides of the comparison
        // below — the question is whether the RATE reached this mark, and a
        // navigated plot whose extent appeared on only one side would answer it
        // by accident.
        let nav = self.navigation_passes(index);
        let unsampled = match emit_query_keyed(
            &self.spec,
            index,
            params,
            selections_ref,
            &nav,
            None,
            &self.geometry_keys,
        ) {
            Ok(eq) => eq,
            Err(e) => return Some(Err(EngineError::EmitFailed { cause: e })),
        };
        // Did the rate reach this mark at all? Same emitter, same passes, one
        // with the rate and one without.
        match self.emit_for_mark(index, params, selections_ref) {
            Ok(sampled) if sampled.sql == unsampled.sql => return None,
            Ok(_) => {}
            Err(e) => return Some(Err(EngineError::EmitFailed { cause: e })),
        }
        // Already measured over this exact statement. The lookup sits AFTER the
        // rate comparison above rather than before it, so a mark the rate stops
        // reaching still returns `None` from the one place that decides it —
        // an entry left over from when the mark was sampled cannot answer for a
        // mark that no longer is.
        if let Some((_, facts)) = self
            .facts_cache
            .get(&index)
            .filter(|(statement, _)| *statement == unsampled.sql)
        {
            return Some(Ok(facts.clone()));
        }
        let (x_col, y_col) = positional_columns(&self.spec, index);
        let mut projections = vec!["count(*) AS \"__bf_rows\"".to_string()];
        for (i, col) in [&x_col, &y_col].into_iter().enumerate() {
            if let Some(col) = col {
                // TRY_CAST, not CAST: a categorical positional column is a
                // perfectly ordinary thing to plot, and its min/max are not
                // numbers. Nulls here mean "no continuous domain to restore",
                // which is the truth, rather than a failed query.
                projections.push(format!(
                    "min(TRY_CAST({col} AS DOUBLE)) AS \"__bf_lo{i}\", \
                     max(TRY_CAST({col} AS DOUBLE)) AS \"__bf_hi{i}\""
                ));
            }
        }
        let sql = format!(
            "SELECT {} FROM ({}) AS __bf_facts",
            projections.join(", "),
            unsampled.sql
        );
        self.preagg.log_sql(&sql);
        self.record_scan(&sql);
        let mut out =
            match read_mark_facts(&self.conn, &sql, index, x_col.is_some(), y_col.is_some()) {
                Ok(f) => f,
                Err(e) => return Some(Err(e)),
            };

        // The colour channels' unsampled value sets, one statement each and
        // each one's failure confined to its own channel.
        //
        // Separate statements, not extra projections on the query above, for a
        // reason the shape of the failure makes plain: a mark whose `fill` is
        // the literal `steelblue` would make THAT query unbindable, the caller
        // treats a facts error as "no facts", and a plot that really is sampled
        // would then draw with no notice at all. A per-channel statement fails
        // the channel and nothing else, so the worst case is the refusal that
        // stands today.
        //
        // `typeof(...) = 'VARCHAR'` is a filter rather than a guard around the
        // query: a non-string column yields no rows, which is exactly "no
        // categorical domain to restore" and needs no separate probe. A numeric
        // colour column therefore costs one empty scan and supplies nothing,
        // which is the right answer — a list of categories puts nothing back
        // for a scale that is not built from one.
        for (channel, col) in categorical_columns(&self.spec, index) {
            let sql = format!(
                "SELECT DISTINCT {col} AS \"__bf_cat\" FROM ({}) AS __bf_cats \
                 WHERE {col} IS NOT NULL AND typeof({col}) = 'VARCHAR'",
                unsampled.sql
            );
            self.preagg.log_sql(&sql);
            self.record_scan(&sql);
            match read_categories(&self.conn, &sql, index) {
                Ok(cats) if !cats.is_empty() => out.categories.push((channel, cats)),
                Ok(_) => {}
                Err(e) => eprintln!("warning: unsampled categories for mark {index}: {e}"),
            }
        }

        // The unsampled category ORDER of each channel a band scale can be
        // inferred for. A band scale's category order is where the marks are —
        // its index in the list is the slot the category occupies along the
        // axis — so the set the colour query returns puts nothing back.
        //
        // The order is taken in SQL rather than by de-duplicating the column
        // client-side, and that is the only reason this is not the query above
        // with the DISTINCT removed: reading the order client-side means
        // reading every row of a table the sample exists to avoid materialising.
        // `row_number() OVER ()` numbers the unsampled rows as they arrive, the
        // group-by keeps each category's first number, and the outer sort turns
        // those into the order the complete render's own first-appearance walk
        // over the drawn batch would have produced. An `ORDER BY` inside the
        // aggregate would express the same thing in one clause and is
        // deliberately not used: an aggregate-level ORDER BY reads out of bounds
        // through DuckDB's C API (duckdb#21537).
        //
        // Per-channel statements and the `typeof(...) = 'VARCHAR'` filter for
        // the reasons above, and the filter buys more here: a channel's type is
        // fixed by the plan, so on a numeric column the optimiser folds the
        // predicate away and the whole subtree becomes EMPTY_RESULT. A
        // continuous scatter therefore pays for no scan at all.
        for (channel, col) in band_columns(&self.spec, index) {
            let sql = format!(
                "SELECT \"__bf_cat\" FROM (\
                   SELECT \"__bf_cat\", min(\"__bf_rn\") AS \"__bf_first\" FROM (\
                     SELECT \"__bf_cat\", row_number() OVER () AS \"__bf_rn\" FROM (\
                       SELECT {col} AS \"__bf_cat\" FROM ({}) AS __bf_band \
                       WHERE {col} IS NOT NULL AND typeof({col}) = 'VARCHAR'\
                     ) AS __bf_seq\
                   ) AS __bf_win GROUP BY \"__bf_cat\"\
                 ) AS __bf_ord ORDER BY \"__bf_first\"",
                unsampled.sql
            );
            self.preagg.log_sql(&sql);
            self.record_scan(&sql);
            match read_categories(&self.conn, &sql, index) {
                Ok(cats) if !cats.is_empty() => out.band_categories.push((channel, cats)),
                Ok(_) => {}
                Err(e) => eprintln!("warning: unsampled band order for mark {index}: {e}"),
            }
        }

        // A per-channel statement that failed left a warning and no entry, and
        // the fact set is cached with that gap in it. That is the same answer
        // the next call would compute, and re-running a statement DuckDB has
        // just refused would spend the whole measurement to arrive back here.
        self.facts_cache.insert(index, (unsampled.sql, out.clone()));
        Some(Ok(out))
    }

    /// How many row-level primitives this spec would draw **before anything is
    /// executed** — the input a sampling policy decides on.
    ///
    /// # What is counted
    ///
    /// One primitive per materialised row of each ROW-LEVEL mark, summed. An
    /// aggregating mark contributes none — its rows are bins, its picture is
    /// O(bins), and the emitter refuses to sample it anyway. A dot mark across
    /// two views is two marks and therefore two primitives per row.
    ///
    /// Which marks are row-level is asked of the EMITTER rather than
    /// re-derived: the plan is emitted with a rate and without, and the mark is
    /// row-level exactly when the two differ. That is the same question
    /// [`Self::unsampled_mark_facts`] asks, and asking it the same way is what
    /// keeps the count that drives the policy in step with the marks the policy
    /// will actually sample.
    ///
    /// # What it costs
    ///
    /// One `count(*)` per row-level mark, over that mark's own unsampled query.
    /// An aggregate, not a materialisation: DuckDB streams it, so no result set
    /// is built and thrown away. These go straight to the connection and are
    /// not recorded in [`Self::duckdb_execute_count`], which counts the queries
    /// marks are DRAWN from.
    ///
    /// # Errors
    ///
    /// The emit or DuckDB error of the first mark that fails. A caller that
    /// cannot get a count has no basis to sample and should draw complete.
    pub fn drawn_primitive_estimate(&self) -> Result<u64, EngineError> {
        // Any rate at all: the comparison asks whether the clause REACHED the
        // mark, and the emitter's guard on that is `plan_aggregates`, which does
        // not consult the rate.
        let probe = SampleRate::from_exponent(1).expect("1 is inside SampleRate::MAX_EXPONENT");
        let params = if self.param_state.is_empty() {
            None
        } else {
            Some(&self.param_state)
        };
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };

        let mut total = 0_u64;
        for index in 0..self.mark_index_map.len() {
            // The navigation passes ride on both sides for the reason
            // `unsampled_mark_facts` gives: the question is whether the RATE
            // reached this mark, and an extent present on only one side would
            // answer it by accident.
            let nav = self.navigation_passes(index);
            let emit = |rate| {
                emit_query_keyed(
                    &self.spec,
                    index,
                    params,
                    selections_ref,
                    &nav,
                    rate,
                    &self.geometry_keys,
                )
                .map_err(|cause| EngineError::EmitFailed { cause })
            };
            // A mark this emitter cannot emit at all draws nothing, so it adds
            // nothing to the count — it will fail again at execution, where it
            // is reported.
            let Ok(unsampled) = emit(None) else { continue };
            if emit(Some(probe))?.sql == unsampled.sql {
                continue;
            }
            let sql = format!(
                "SELECT count(*) AS \"__bf_rows\" FROM ({}) AS __bf_estimate",
                unsampled.sql
            );
            total = total.saturating_add(
                crate::facts::read_mark_facts(&self.conn, &sql, index, false, false)?.rows,
            );
        }
        Ok(total)
    }

    /// Execute all marks. Returns one result per mark in depth-first order.
    /// Partial failure is possible.
    pub fn execute_all(&mut self) -> Vec<Result<Vec<RecordBatch>, EngineError>> {
        let mark_count = self.mark_index_map.len();
        (0..mark_count).map(|i| self.execute_mark(i)).collect()
    }

    /// Re-execute all marks subscribing to the named parameter.
    ///
    /// Only mark components are dispatched — inputs, interactors, and legends
    /// in the subscriber graph are filtered out. Partial failure is possible.
    pub fn update_param(&mut self, name: &str, value: SpecValue) -> Vec<DispatchResult> {
        let subscriber_paths: Vec<ComponentPath> = self
            .analysis
            .subscriber_graph
            .get(name)
            .cloned()
            .unwrap_or_default();

        // Filter to mark components only.
        let mut mark_indices: Vec<usize> = Vec::new();
        for path in &subscriber_paths {
            if let Some(&(idx, _)) = self.mark_index_map.get(&path.0) {
                mark_indices.push(idx);
            }
        }
        mark_indices.sort();
        mark_indices.dedup();

        let mut param_values = ParamValues::new();
        param_values.insert(name.to_string(), value);

        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };

        let mut results = Vec::new();
        for idx in mark_indices {
            let emitted = match self.emit_for_mark(idx, Some(&param_values), selections_ref) {
                Ok(eq) => eq,
                Err(e) => {
                    results.push((idx, Err(EngineError::EmitFailed { cause: e })));
                    continue;
                }
            };

            let mark_kind = self.mark_kind_at(idx);
            let result = self.execute_emitted(idx, &mark_kind, &emitted);
            results.push((idx, result));
        }

        results
    }

    /// Propagate a param change: update param_state, then walk the param
    /// dependency DAG starting at `name` and re-execute all marks subscribing
    /// to any descendant param, in topological order. Returns one
    /// (mark_index, Result) tuple per subscribing mark.
    ///
    /// This is the runtime coordinator entry point. It updates the stored
    /// param value, computes the descendant chain via
    /// [`brightfield_spec::analysis::topological_descendants`], and dispatches
    /// at every level against the full `param_state` and the active
    /// `selection_state`. The selection-predicate slice is captured ONCE
    /// before the loop, so chained re-execution honours the active brush
    /// at every level (the capture-once invariant).
    ///
    /// **Dedup invariant (decision 3 — first-level-wins):** a
    /// mark whose query references both an upstream param (e.g. `$A`) and a
    /// descendant (`$B` with `A → B`) appears in `subscriber_graph[A]`
    /// AND `subscriber_graph[B]`. The walk dispatches it at A's level
    /// (the topologically-earliest level whose subscriber list contains
    /// it) and skips it at B's level via a `dispatched` HashSet carried
    /// across levels. This produces a result vec with one entry per
    /// affected mark, ordered by first-appearance level.
    ///
    /// **Computed-param case-iii deferral (decision 2):** the walk
    /// reads `param_state` for every level but writes `param_state` only
    /// for the explicitly named root. Downstream params are NOT mutated by
    /// the walk — that case (`ParamNode::FromQuery`) requires AST surface
    /// not present in v3 and is deferred.
    ///
    /// Unsubscribed or unknown params: param_state is updated but no queries
    /// fire — returns an empty results vector. Partial failure: each mark's
    /// result is independent and a per-mark emit/execute error never halts
    /// the walk (decision 4).
    pub fn propagate_param(&mut self, name: &str, value: SpecValue) -> Vec<DispatchResult> {
        // 1. Update param_state for the named root only.
        //    (Decision 2 case iii — downstream params are read, never written.)
        self.param_state.insert(name.to_string(), value);

        // 2. Compute the topological walk order: [root, descendant_0, ...].
        let order: Vec<String> =
            brightfield_spec::analysis::topological_descendants(&self.analysis, name);

        // 3. Capture the selection-predicate slice ONCE before the loop.
        //    Every level of the walk receives the same slice, so a chained
        //    re-execution after a brush release continues to honour the
        //    active selection (the capture-once invariant). Capturing inside the
        //    loop would re-read self.selection_state at every level — no
        //    behavioural difference today, but a foot-gun if a future change
        //    accidentally mutates selection_state mid-walk.
        let selections = self.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };

        // 4. Walk the order. `dispatched` carries cross-level state for the
        //    first-level-wins dedup invariant.
        let mut dispatched: HashSet<usize> = HashSet::new();
        let mut results: Vec<DispatchResult> = Vec::new();

        for level in &order {
            // Look up subscribers for this level's param.
            let subscriber_paths: Vec<ComponentPath> = self
                .analysis
                .subscriber_graph
                .get(level)
                .cloned()
                .unwrap_or_default();

            // Filter to mark components only, drop already-dispatched.
            let mut mark_indices: Vec<usize> = Vec::new();
            for path in &subscriber_paths {
                if let Some(&(idx, _)) = self.mark_index_map.get(&path.0) {
                    if !dispatched.contains(&idx) {
                        mark_indices.push(idx);
                    }
                }
            }
            mark_indices.sort();
            mark_indices.dedup();

            if mark_indices.is_empty() {
                continue;
            }

            for idx in mark_indices {
                // First-level-wins guard (in case a path appears twice in
                // subscriber_paths for the same mark within one level).
                if !dispatched.insert(idx) {
                    continue;
                }
                let emitted = match self.emit_for_mark(idx, Some(&self.param_state), selections_ref)
                {
                    Ok(eq) => eq,
                    Err(e) => {
                        results.push((idx, Err(EngineError::EmitFailed { cause: e })));
                        continue;
                    }
                };

                let mark_kind = self.mark_kind_at(idx);
                let result = self.execute_emitted(idx, &mark_kind, &emitted);
                results.push((idx, result));
            }
        }

        results
    }

    /// Hold EVERY plot at the given extent and re-execute every mark.
    ///
    /// The dashboard-wide convenience over [`Session::navigate`], for a caller
    /// that has one extent and one picture rather than a gesture on a named
    /// plot. `x_extent` and `y_extent` are `Option<(column_name, min, max)>`;
    /// both `None` is the **reset** — every plot's extent is dropped and the
    /// emitted SQL returns to what it was before any navigation.
    ///
    /// It is not a one-shot: the extent it sets is the session's, so a later
    /// brush, slider step or `execute_all` still carries it. That persistence is
    /// the point — see the session's own navigation-extent store.
    pub fn update_extent(
        &mut self,
        x_extent: Option<(&str, f64, f64)>,
        y_extent: Option<(&str, f64, f64)>,
    ) -> Vec<DispatchResult> {
        let extent = NavigationExtent {
            x: x_extent.map(|(c, lo, hi)| AxisExtent::new(c, lo, hi)),
            y: y_extent.map(|(c, lo, hi)| AxisExtent::new(c, lo, hi)),
        };
        let mut plots: Vec<String> = (0..self.mark_index_map.len())
            .filter_map(|i| self.mark_plot_path(i))
            .collect();
        plots.sort_unstable();
        plots.dedup();
        for plot in &plots {
            self.set_navigation_extent(plot, extent.clone());
        }
        // Every extent is stored before any cube is derived: a serve is keyed on
        // the emitted SQL, and emitting a mark's SQL while a sibling plot's
        // extent was still the old one would register a serve against a query
        // this call is not going to run.
        for plot in &plots {
            self.preagg_prepare_navigation(plot);
        }
        self.execute_all().into_iter().enumerate().collect()
    }

    /// Execute an emitted query, using the SQL-string cache when plan_hash matches.
    ///
    /// On cache hit (same plan_hash), the cached SQL string is reused, confirming
    /// the SQL structure hasn't changed (scalar rebind case). DuckDB internally
    /// caches prepared statements by SQL text, so `conn.prepare()` with a
    /// previously-seen string is effectively a rebind — no re-parse or re-plan
    /// at the database level. On cache miss, the new SQL is cached for future use.
    fn execute_emitted(
        &mut self,
        mark_index: usize,
        mark_kind: &str,
        emitted: &EmittedQuery,
    ) -> Result<Vec<RecordBatch>, EngineError> {
        // Execute the freshly-emitted SQL directly — it is already
        // param-interpolated, so it is always the correct query for
        // the current param_state; never serve a cached string that might predate
        // a param change. Still record the plan for stability tracking, but BOUND
        // the map: with interpolation each distinct inlined param value yields a
        // distinct plan_hash, so a dragged param would otherwise grow this cache
        // without bound. The recorded SQL is redundant with `emitted.sql`, so a
        // cap is safe — beyond it we simply stop recording; execution is
        // unaffected. (Renderer-side dedup is the LRU-capped `sql_cache` below.)
        const PLAN_CACHE_CAP: usize = 64;
        if self.cache.len() < PLAN_CACHE_CAP {
            self.cache
                .entry(emitted.plan_hash)
                .or_insert_with(|| CachedStatement {
                    sql: emitted.sql.clone(),
                    bindings: emitted.bindings.clone(),
                });
        }
        let sql = emitted.sql.clone();

        // Renderer-side SQL cache: hit → skip DuckDB execute entirely.
        if let Some(batches) = self.sql_cache.get(&sql) {
            return Ok(batches);
        }

        // Automatic pre-aggregation: when a serve is registered for this mark
        // whose direct SQL matches the emitted SQL byte-for-byte, run the cube
        // re-query instead and cache its (identical) result under the DIRECT
        // SQL key — every downstream read of this query is then cube-backed.
        // A serve failure falls through to the direct query (transparent
        // fallback: nothing breaks, it only slows).
        if let Some(cube_sql) = self.preagg.serve_for(mark_index, &sql) {
            self.sql_cache.duckdb_execute_count += 1;
            self.preagg.log_sql(&cube_sql);
            self.record_scan(&cube_sql);
            let served = self.conn.prepare(&cube_sql).and_then(|mut stmt| {
                let arrow = stmt.query_arrow(duckdb::params![])?;
                Ok(arrow.collect::<Vec<_>>())
            });
            match served {
                Ok(batches) => {
                    self.preagg.stats.cube_hits += 1;
                    self.sql_cache.insert(sql, batches.clone());
                    return Ok(batches);
                }
                Err(_) => {
                    self.preagg.stats.serve_failures += 1;
                    self.preagg.drop_serve(mark_index);
                }
            }
        }

        // Cache miss — execute the query and record one DuckDB execute.
        self.sql_cache.duckdb_execute_count += 1;
        self.preagg.log_sql(&sql);
        self.record_scan(&sql);
        let batches = self
            .conn
            .prepare(&sql)
            .and_then(|mut stmt| {
                let arrow = stmt.query_arrow(duckdb::params![])?;
                Ok(arrow.collect::<Vec<_>>())
            })
            .map_err(|e| self.classify_query_failure(mark_index, mark_kind, sql.clone(), e))?;

        self.sql_cache.insert(sql, batches.clone());
        Ok(batches)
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

    /// The ordered distinct values of `column` in `source_name`, for a
    /// data-derived input widget's options. Modeled on
    /// [`Self::profile_sources`]: read-only and non-`&mut`, bypassing every
    /// mark cache, so it is safe on the launch session before the window
    /// opens and on the watcher's throwaway off-thread session — and NEVER
    /// needed on the coordinator's live session (options are launch-fixed).
    ///
    /// NULL rows are excluded and the values arrive in `ORDER BY value`
    /// order, each in its native [`SpecValue`] variant (a VARCHAR column
    /// yields `String`s, an integer column `Integer`s — the variant identity
    /// is load-bearing downstream at SQL emit). A column holding more than
    /// `cap` distinct values is truncated to the first `cap` with
    /// `truncated: true` so the caller can warn.
    ///
    /// Errors are per-call and never poison the session: a bad column, a
    /// vanished source, or a column type with no `SpecValue` mapping returns
    /// [`EngineError::DistinctFailed`] and the connection stays usable.
    pub fn distinct_values(
        &self,
        source_name: &str,
        column: &str,
        cap: usize,
    ) -> Result<DistinctValues, EngineError> {
        let fail = |reason: String| EngineError::DistinctFailed {
            source_name: source_name.to_string(),
            column: column.to_string(),
            reason,
        };
        let src = escape_ident(source_name);
        let col = escape_ident(column);
        // LIMIT cap+1: one row of headroom is exactly the truncation signal.
        let sql = format!(
            "SELECT DISTINCT \"{col}\" AS value FROM \"{src}\" \
             WHERE \"{col}\" IS NOT NULL ORDER BY value LIMIT {}",
            cap.saturating_add(1)
        );
        let batches = self
            .query_arrow_raw(&sql)
            .map_err(|e| fail(e.to_string()))?;
        let mut values: Vec<SpecValue> = Vec::new();
        for batch in &batches {
            let array = batch.column(0);
            for row in 0..batch.num_rows() {
                match spec_value_at(array.as_ref(), row) {
                    Some(v) => values.push(v),
                    None => {
                        return Err(fail(format!(
                            "unsupported column type {:?} for input-widget options",
                            array.data_type()
                        )))
                    }
                }
            }
        }
        let truncated = values.len() > cap;
        if truncated {
            values.truncate(cap);
        }
        Ok(DistinctValues { values, truncated })
    }

    /// Profile every `data:` source for the Data sidebar — the real
    /// DuckDB-computed upgrade over the launch-frozen column-name
    /// approximation.
    ///
    /// Returns one [`SourceProfile`] per source in spec declaration order.
    /// For each queryable view: the columns from DESCRIBE with DuckDB type
    /// names (internal `__bf_*` columns filtered), plus per-column stats from
    /// ONE aggregate pass over the view - non-null count, null count,
    /// distinct count (exact `count(DISTINCT)` for numeric columns;
    /// `approx_count_distinct` for non-numeric columns, re-checked exactly in the
    /// follow-up pass at or below [`profile::EXACT_DISTINCT_CEILING`]), and
    /// min/max for numeric and temporal types - plus the source row count once. Attached-database sources
    /// (`.duckdb`/`.db` ATTACH, and `ducklake:` catalog attaches) return
    /// [`ProfileOutcome::Unsupported`] without
    /// querying; a source whose DESCRIBE or aggregate fails returns
    /// [`ProfileOutcome::Failed`] carrying the reason, isolated from its
    /// siblings (the sidebar never blanks).
    ///
    /// Read-only and non-`&mut`: it neither disturbs the mark caches nor the
    /// param/selection state, so it is safe to run on the launch session
    /// before the window opens and on the watcher's throwaway session. It is
    /// NEVER run on the coordinator's live session (UI-thread-pinned).
    #[must_use]
    pub fn profile_sources(&self) -> Vec<SourceProfile> {
        // Classify each source by re-running the pure DDL emitter: its output
        // is one statement per `spec.data` entry, in the SAME order, tagged by
        // dispatch arm — a `DuckDb` tag is the `.duckdb`/`.db` ATTACH kind. We
        // only need the tag (base_dir irrelevant: profiling queries views the
        // live connection already created by name), so pass `None`. If
        // emission somehow errs (it can't — load already succeeded), fall back
        // to querying every source (an attach source then Fails, never
        // panics).
        let kinds: Vec<Option<SourceKindTag>> = emit_sources(&self.spec, None)
            .map(|out| out.statements.iter().map(|s| Some(s.source_kind)).collect())
            .unwrap_or_else(|_| self.spec.data.keys().map(|_| None).collect());

        self.spec
            .data
            .keys()
            .enumerate()
            .map(|(i, name)| {
                let outcome = if matches!(
                    kinds.get(i),
                    Some(Some(SourceKindTag::DuckDb | SourceKindTag::DuckLake))
                ) {
                    ProfileOutcome::Unsupported
                } else {
                    self.profile_one_source(name)
                };
                SourceProfile {
                    name: name.clone(),
                    outcome,
                }
            })
            .collect()
    }

    /// [`Session::profile_sources`], with a count of how many times DuckDB
    /// reads a table doing it.
    ///
    /// The profiles are the same profiles, computed by the same code — this
    /// wraps that call rather than reimplementing it, so a statement added to
    /// the pass is counted without anybody remembering to count it.
    ///
    /// **What is counted is leaves of the physical plan, not statements.**
    /// Before each statement runs, DuckDB is asked to explain it, and the
    /// leaves of that plan are the places rows enter the query. A statement
    /// per column and a `UNION ALL` branch per column both read the table
    /// once per column, and only a leaf count tells them apart from the one
    /// statement that reads it once. See [`profile::SCANS_PER_SOURCE`] for the
    /// number a source is held to.
    ///
    /// The explaining is why this is a separate entry point and not something
    /// [`Session::profile_sources`] does anyway: it roughly doubles the
    /// statements the pass issues, which a benchmark will pay for and a file
    /// open should not.
    #[must_use]
    pub fn profile_sources_counting_scans(&self) -> (Vec<SourceProfile>, ScanTally) {
        self.begin_scan_tally();
        let profiles = self.profile_sources();
        let tally = self.take_scan_tally();
        (profiles, tally)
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
}

/// The suffix a materialised source's backing table takes. Reserved as the
/// `__bf_` names are, and visible in a plan as the `Table` a composition's
/// leaves scan.
const MATERIALISED_SUFFIX: &str = "__bf_materialised";

/// DuckDB's own rendering of one of its settings, or `None` where it would not
/// answer.
fn current_setting(conn: &Connection, name: &str) -> Option<String> {
    conn.query_row(
        &format!("SELECT current_setting('{name}')::VARCHAR"),
        [],
        |row| row.get::<_, String>(0),
    )
    .ok()
}

/// The smallest memory budget [`Session::materialise_source`] imposes on
/// itself, however little it is asked for.
///
/// 8 MiB, and the reason is that a budget can be small enough to take the
/// connection down with it. Measured on this build's DuckDB (`SELECT
/// version()` reports `v1.5.6`), `SET memory_limit='1B'` leaves the session
/// answering `Out of Memory Error` to `RESET memory_limit` itself — so the
/// budget could not be lifted afterwards and the next ordinary query failed
/// too. 8 MiB is the smallest value measured to refuse an over-budget copy
/// and still restore afterwards.
///
/// A caller asking for less gets this instead;
/// `a_budget_below_the_floor_is_raised_to_it_rather_than_breaking_the_session`
/// in `crates/brightfield-engine/tests/materialise_budget.rs` drives that
/// branch.
pub const MATERIALISE_BUDGET_FLOOR_BYTES: u64 = 8 * 1024 * 1024;

impl Session {
    /// **Read `name` once into a session-scoped table and point the view at
    /// it**, so a later statement over that name scans memory instead of
    /// re-reading and re-parsing the file — and refuse the copy, leaving the
    /// view exactly as it was, when it does not fit in `budget_bytes`.
    ///
    /// A `file:` source is a DuckDB view over `read_csv` / `read_parquet`, so
    /// a statement issued over it reads and re-parses the whole file. The cost
    /// of drawing anything is therefore a count of statements times the cost
    /// of one read, and that product is the wait before a file's first
    /// picture. This collapses the second factor: the file is read once, here,
    /// and the count stops mattering.
    ///
    /// # Why the budget is enforced rather than predicted
    ///
    /// The copy costs the table's width in memory, and the source does not say
    /// what that will be. The fixture that shows it is committed —
    /// `widening_parquet` in
    /// `crates/brightfield-shell/tests/open_materialise.rs`, four
    /// low-cardinality columns over 500,000 rows written as ZSTD — and
    /// `the_size_on_disk_and_the_footer_both_understate_what_the_copy_costs`
    /// measures all three numbers on this build's DuckDB: 12,419 bytes on
    /// disk, a Parquet footer summing `total_uncompressed_size` over its row
    /// groups to 1,139,201 bytes, and a 24,649,728-byte table. On-disk size is
    /// 1,985 times under the answer and the footer — the cheapest better
    /// estimate there is — is 21 times under it. A guard set against either is
    /// a guard in a different unit from the thing it guards.
    ///
    /// So the question is put to the component that can answer it.
    /// `memory_limit` is set to `budget_bytes` for the duration of the copy,
    /// with `max_temp_directory_size` at zero beside it — because a
    /// `memory_limit` on its own does not refuse an over-budget copy, it
    /// spills it. Measured on the same build, a copy under a 50 MB limit wrote
    /// 68,780,032 bytes into `temp_directory` and returned success. With
    /// spilling shut off, the same copy returns `Out of Memory Error`, the
    /// backing table is not left behind and the view still reads the file.
    ///
    /// **A budget that cannot be established is a refusal, not a licence.**
    /// `SET max_temp_directory_size` fails outright when the session has
    /// already spilled more than the new limit, so pressing on after a failed
    /// `SET` would perform the very unbounded copy the budget is here to
    /// prevent. Both settings are put back before this returns, down the
    /// refusing branch as well as the copying one.
    ///
    /// The copy is a plain table, not a TEMP one, so a reader on a cloned
    /// connection ([`Session::region_reader`]) can see it; the session's
    /// database is in memory, so it never reaches disk either way.
    ///
    /// The view is replaced rather than dropped, so `name` still resolves and
    /// an emitted query is byte-identical to what it was. What changes is what
    /// the plan reads: a `Table` leaf rather than a file one, which is the
    /// difference [`ScanTally::file_reads`] reports.
    ///
    /// Derived state goes with it — the SQL cache, the fact cache and any cube
    /// — because a source that has been re-read is a source whose answers were
    /// computed against something else.
    ///
    /// The branches are driven by `crates/brightfield-engine/tests/materialise_budget.rs`.
    ///
    /// # Errors
    ///
    /// DuckDB would not establish the budget; or refused the copy, because it
    /// did not fit `budget_bytes` or for its own reasons; or would not replace
    /// the view. In the first two cases the source is untouched — the budget
    /// and the copy both run before the view does.
    pub fn materialise_source(&mut self, name: &str, budget_bytes: u64) -> Result<(), EngineError> {
        let quoted = name.replace('"', "\"\"");
        let table = format!("{name}{MATERIALISED_SUFFIX}").replace('"', "\"\"");
        let copy = format!("CREATE TABLE \"{table}\" AS SELECT * FROM \"{quoted}\"");
        self.record_scan(&copy);

        // No baseline, no copy. Narrowing a limit this session cannot put back
        // would leave every later query running under the budget, which costs
        // far more than the slow open declining here costs.
        let Some((memory_limit, temp_size)) = self.copy_budget_baseline.clone() else {
            return Err(EngineError::CopyUnbounded {
                source_name: name.to_string(),
                reason: "this session could not read back the memory settings \
                         it would have to put back afterwards"
                    .to_string(),
            });
        };

        // `B` is not decoration: DuckDB's parser rejects a bare byte count
        // ("Unknown unit for memory"), so a budget written without a unit
        // would fail the SET and, by the rule above, decline the copy.
        let budget = budget_bytes.max(MATERIALISE_BUDGET_FLOOR_BYTES);
        if let Err(cause) = self.conn.execute_batch(&format!(
            "SET memory_limit='{budget}B'; SET max_temp_directory_size='0B';"
        )) {
            // Half of it may have applied: `execute_batch` stops at the
            // statement that failed, and the failure observed here is the
            // second one.
            let _ = self.restore_copy_budget(&memory_limit, &temp_size);
            return Err(EngineError::ConnectionFailed { cause });
        }
        let copied = self.conn.execute_batch(&copy);
        // Restoring is reported ahead of a copy failure when both fail. A copy
        // that did not fit costs a slower open and nothing else; a session
        // left at the budget cannot run the next query at all, and that is the
        // condition the caller has to hear about.
        self.restore_copy_budget(&memory_limit, &temp_size)
            .map_err(|cause| EngineError::ConnectionFailed { cause })?;
        copied.map_err(|cause| EngineError::ConnectionFailed { cause })?;

        let repoint = format!("CREATE OR REPLACE VIEW \"{quoted}\" AS SELECT * FROM \"{table}\"");
        self.conn
            .execute_batch(&repoint)
            .map_err(|cause| EngineError::ConnectionFailed { cause })?;
        self.invalidate_derived_state();
        Ok(())
    }

    /// Point the view `name` at its copy ([`Session::materialise_source`])
    /// again, reshaped: for each `(column, kept)` of `put_back`, `kept` is read
    /// in `column`'s place and is not listed under its own name; then each of
    /// `derived` is projected beside the columns, as a spec that derives
    /// columns declares them.
    ///
    /// For a copy whose source cast a column and also kept the text it was
    /// cast from: a cast that should not stand is put back as the text, where
    /// the column stood, without a second read of the file. The copy itself is
    /// not changed.
    ///
    /// # Errors
    ///
    /// DuckDB's, when `name` has no copy, a column is not in it, or a
    /// projection does not bind.
    pub fn reshape_copy(
        &mut self,
        name: &str,
        put_back: &[(String, String)],
        derived: &[String],
    ) -> Result<(), EngineError> {
        let quoted = escape_ident(name);
        let table = escape_ident(&format!("{name}{MATERIALISED_SUFFIX}"));
        let mut rows = format!("SELECT * FROM \"{table}\"");
        if !put_back.is_empty() {
            let kept: Vec<String> = put_back
                .iter()
                .map(|(_, kept)| format!("\"{}\"", escape_ident(kept)))
                .collect();
            let replaced: Vec<String> = put_back
                .iter()
                .map(|(column, kept)| {
                    format!("\"{}\" AS \"{}\"", escape_ident(kept), escape_ident(column))
                })
                .collect();
            rows = format!(
                "SELECT * EXCLUDE ({}) REPLACE ({}) FROM \"{table}\"",
                kept.join(", "),
                replaced.join(", ")
            );
        }
        if !derived.is_empty() {
            rows = format!("SELECT *, {} FROM ({rows})", derived.join(", "));
        }
        self.conn
            .execute_batch(&format!("CREATE OR REPLACE VIEW \"{quoted}\" AS {rows};"))
            .map_err(|cause| EngineError::ConnectionFailed { cause })?;
        self.invalidate_derived_state();
        Ok(())
    }

    /// Columns a reader of this session's rows is not shown: the grid leaves
    /// them out. Empty unless [`Session::set_hidden_columns`] named some.
    #[must_use]
    pub fn hidden_columns(&self) -> &BTreeSet<String> {
        &self.hidden_columns
    }

    /// Name the columns [`Session::hidden_columns`] reports.
    pub fn set_hidden_columns(&mut self, columns: BTreeSet<String>) {
        self.hidden_columns = columns;
    }

    /// Put `memory_limit` and `max_temp_directory_size` back to the values
    /// captured at load, after [`Session::materialise_source`] narrowed them
    /// for one copy.
    ///
    /// **Back to the captured rendering, which is one step off the original
    /// value and stays there.** `current_setting('memory_limit')` renders the
    /// limit rounded, so setting its own output back lands slightly under:
    /// measured, a `12.7 GiB` default restores to a limit that renders
    /// `12.6 GiB`. It happens once, because the captured string is fixed at
    /// load and every restore sets that same string rather than re-reading —
    /// re-reading ratcheted 12.7 to 12.6 to 12.5 GiB over three cycles. The
    /// property here is stability, not exactness.
    ///
    /// **`SET` to the captured values, and deliberately not `RESET`.** On this
    /// build's DuckDB `RESET memory_limit` returns success and leaves
    /// `current_setting('memory_limit')` reading the default again **while the
    /// buffer pool goes on enforcing the narrowed limit** — measured, a query
    /// needing 8 MiB after a `RESET` from an 8 MiB budget still failed with
    /// `(7.8 MiB/8.0 MiB used)`, and the same query after a `SET` back
    /// succeeded. A restore that reads back correct and is not in force is the
    /// worst shape a restore can have, because nothing downstream can detect
    /// it; `a_refused_copy_leaves_the_session_able_to_run_a_query_far_larger_than_the_budget`
    /// is what holds it.
    fn restore_copy_budget(
        &self,
        memory_limit: &str,
        temp_size: &str,
    ) -> Result<(), duckdb::Error> {
        let quoted_memory = memory_limit.replace('\'', "''");
        let quoted_temp = temp_size.replace('\'', "''");
        self.conn.execute_batch(&format!(
            "SET memory_limit='{quoted_memory}'; \
             SET max_temp_directory_size='{quoted_temp}';"
        ))
    }

    /// **What the copies this session has made are costing it**, in bytes —
    /// DuckDB's own accounting, the `IN_MEMORY_TABLE` row of
    /// `duckdb_memory()`.
    ///
    /// This is the figure [`Session::materialise_source`]'s budget is
    /// denominated in, read back after the fact, so a caller can say what an
    /// open actually spent rather than what it was allowed to spend. `0`
    /// before anything is copied; `None` where DuckDB declined the question.
    #[must_use]
    pub fn in_memory_table_bytes(&self) -> Option<u64> {
        self.conn
            .query_row(
                "SELECT memory_usage_bytes FROM duckdb_memory() \
                 WHERE tag = 'IN_MEMORY_TABLE'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .ok()
            .and_then(|n| u64::try_from(n).ok())
    }
}

impl Session {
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

    /// DESCRIBE + one aggregate pass for a single queryable view. Any DuckDB
    /// error (e.g. a source whose backing file vanished) becomes a
    /// [`ProfileOutcome::Failed`] so one bad source never takes the sidebar
    /// down with it.
    fn profile_one_source(&self, name: &str) -> ProfileOutcome {
        self.profiler().profile_table(name)
    }

    /// The profile pass over this session's connection, labelled by its type
    /// source and given labels and counted by its scan tally.
    fn profiler(&self) -> Profiler<'_> {
        Profiler {
            conn: &self.conn,
            session: Some(self),
            type_source: self.type_source.as_deref(),
            given_labels: Some(&self.given_labels),
        }
    }

    /// The profiles of `columns` in the source `name`, with each of `extra`, a SQL aggregate
    /// over the source, answered as text by the same aggregate: the profile pass of
    /// [`Session::profile_sources`] for some of a source's columns, with questions of the
    /// caller's riding the one read.
    ///
    /// The columns come back in the source's order, whatever order they are asked in, and a name
    /// the source does not have is left out. Each profile's [`ColumnProfile::semantic`] is what
    /// this session's type source and given labels say, which for a session loaded with neither
    /// is [`SemanticType::NotAsked`].
    ///
    /// # Errors
    ///
    /// DuckDB's words, when the source cannot be described or an aggregate does not bind.
    pub fn profile_columns_with(
        &self,
        name: &str,
        columns: &[String],
        extra: &[String],
    ) -> Result<(Vec<ColumnProfile>, Vec<Option<String>>), String> {
        let profiler = self.profiler();
        let described: Vec<(String, String)> = profiler
            .describe_columns(name)?
            .into_iter()
            .filter(|(column, _)| columns.contains(column))
            .collect();
        match profiler.profile_described(name, &described, extra)? {
            (ProfileOutcome::Profiled { columns, .. }, extras) => Ok((columns, extras)),
            (ProfileOutcome::Failed(reason), _) => Err(reason),
            (ProfileOutcome::Unsupported, _) => Err("the source cannot be profiled".to_string()),
        }
    }

    /// A column's `min` and `max`, spelled for the bucket expression so the
    /// statement binds on every pair of extremes a profile can report, and so
    /// the bucket edges stay **exact** on the pairs it bound on before.
    ///
    /// Written out because the obvious spelling fails on real data. A bare
    /// decimal in DuckDB is a DECIMAL literal whose precision and scale come
    /// from its own digits, and the binder types `max - min` from the two
    /// literals' shapes without room for both. California Housing's
    /// `avg_rooms` is the case: `min` 0.8461538461538461 is DECIMAL(16,16) and
    /// `max` 141.9090909090909 has three integer digits, so DuckDB refuses the
    /// whole statement with *Casting value "141.9090909090909" to type
    /// DECIMAL(18,16) failed: value is out of range*, the profile pass fails,
    /// and the file does not open.
    ///
    /// **One DECIMAL wide enough for both, rather than DOUBLE.** Both extremes
    /// are cast to `DECIMAL(p, s)` with `s` the larger of the two scales and
    /// `p` the larger integer width plus `s`, so `max - min` is computed
    /// exactly — as it was on every pair the bare literals bound on. Casting to
    /// DOUBLE instead was tried and moved a bar: a value lying exactly on a
    /// bucket edge, (0.87 − 0.4) / (1.81 − 0.4) × 480 = 160, lands in bucket
    /// 160 under exact arithmetic and 159 under DOUBLE, and
    /// `the_grid_view_light_baseline` and its dark twin reddened by sixteen
    /// pixels over it. The exact answer is the one those baselines hold.
    ///
    /// DOUBLE remains the fallback, for the pairs no DECIMAL can carry: a
    /// non-finite extreme, a value Rust spells with an exponent, or a pair
    /// wider than DuckDB's 38 digits. Each is quoted — `{:?}` renders a
    /// non-finite `f64` as `inf`, `-inf` or `NaN`, which are bare identifiers
    /// in SQL, and DuckDB casts `'inf'`, `'-inf'` and `'NaN'` from a string —
    /// `bucket_extremes_keep_exact_edges_and_fall_back_to_double` asserts the spelling. On those pairs the
    /// bare literals were already DOUBLE arithmetic or already a refusal, so
    /// no edge that was exact before stops being exact.
    ///
    /// `a_column_whose_extremes_are_two_decimal_shapes_still_bins` fails when
    /// the extremes go back to being interpolated bare, and
    /// `bucket_extremes_keep_exact_edges_and_fall_back_to_double` pins which
    /// pairs take which spelling.
    fn extent_literals(min: f64, max: f64) -> (String, String) {
        // Integer digits (leading zeros are not width) and decimal places of a
        // plain `{:?}` spelling, or `None` for an exponent or a non-finite word.
        fn shape(spelled: &str) -> Option<(usize, usize)> {
            let digits = spelled.strip_prefix('-').unwrap_or(spelled);
            let (int, frac) = digits.split_once('.')?;
            let plain = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            if !plain(int) || !plain(frac) {
                return None;
            }
            Some((int.trim_start_matches('0').len(), frac.len()))
        }
        let (lo, hi) = (format!("{min:?}"), format!("{max:?}"));
        if let (Some((lo_int, lo_frac)), Some((hi_int, hi_frac))) = (shape(&lo), shape(&hi)) {
            let scale = lo_frac.max(hi_frac);
            let precision = (lo_int.max(hi_int) + scale).max(1);
            if precision <= 38 {
                let cast = |v: &str| format!("CAST('{v}' AS DECIMAL({precision},{scale}))");
                return (cast(&lo), cast(&hi));
            }
        }
        let cast = |v: &str| format!("CAST('{v}' AS DOUBLE)");
        (cast(&lo), cast(&hi))
    }

    /// The one `GROUP BY` behind the numeric columns' distributions, however
    /// many of them there are — or `None` where no column asked for one.
    ///
    /// **One statement rather than one per column, and that is the whole
    /// point of its shape.** Each row of the source is expanded into one entry
    /// per counted column — `unnest` over a list of `{column, key}` structs —
    /// and the single `GROUP BY` beneath counts the pairs. DuckDB reads the
    /// table once for it, where a statement per column read it once per
    /// column and a `UNION ALL` branch per column would read it once per
    /// branch.
    ///
    /// Two shapes of key, chosen per column by its exact distinct count and
    /// carried in the same DOUBLE: the value itself where there are few enough
    /// to draw one bar each, and a [`profile::BIN_RESOLUTION`] equal-width
    /// bucket index otherwise. The bucket arithmetic is
    /// `floor((v - min) / (max - min) * n)` clamped to the last bucket — the
    /// same arithmetic `brightfield-sql`'s `equiwidth_bin_centre` writes for a
    /// histogram tile, because `width_bucket` is not in the bundled libduckdb.
    ///
    /// The bounds are written into the statement as literals — see
    /// [`Self::extent_literals`] for their spelling — rather than re-derived by
    /// a subquery, so the buckets are laid across exactly the
    /// range [`ColumnMoments::min`] and `max` report and a reader's bar cannot
    /// sit outside the range printed under it.
    ///
    /// A row where the column is NULL contributes no entry — the `CASE`
    /// yields a NULL struct and the `WHERE` drops it — which is what the
    /// per-column statement's `WHERE "col" IS NOT NULL` did.
    /// `profiles_mixed_types_nulls_and_gating` is what reads that back, and
    /// the case it puts up is the one a combined statement can get wrong: a
    /// numeric column carrying a NULL row beside a numeric column that does
    /// not, both counted by the one statement, with each column's exact
    /// distribution asserted.
    fn distribution_key(ask: &DistributionAsk) -> String {
        let q = escape_ident(&ask.column);
        if ask.distinct <= profile::VALUE_BAR_LIMIT {
            format!("CAST(\"{q}\" AS DOUBLE)")
        } else {
            let bins = profile::BIN_RESOLUTION;
            let last = bins - 1;
            let (lo, hi) = Self::extent_literals(ask.min, ask.max);
            format!(
                "coalesce(least(floor((CAST(\"{q}\" AS DOUBLE) - {lo}) \
                 / nullif({hi} - {lo}, 0) * {bins}), {last}), 0)"
            )
        }
    }

    fn distributions_sql(source: &str, asks: &[DistributionAsk]) -> Option<String> {
        if asks.is_empty() {
            return None;
        }
        let src = escape_ident(source);
        let entries: Vec<String> = asks
            .iter()
            .enumerate()
            .map(|(slot, ask)| {
                let q = escape_ident(&ask.column);
                let key = Self::distribution_key(ask);
                format!("CASE WHEN \"{q}\" IS NULL THEN NULL ELSE {{'c': {slot}, 'k': {key}}} END")
            })
            .collect();
        Some(format!(
            "SELECT CAST(u.c AS BIGINT) AS c, CAST(u.k AS DOUBLE) AS k, \
             CAST(count(*) AS BIGINT) AS n \
             FROM (SELECT unnest([{}]) AS u FROM \"{src}\") \
             WHERE u IS NOT NULL GROUP BY 1, 2 ORDER BY 1, 2",
            entries.join(", ")
        ))
    }

    /// Streaming follow-up pass when exact distinct re-checks are needed,
    /// either alone or alongside numeric distributions.
    ///
    /// Folds both numeric distribution buckets (`c >= 0`, `s = NULL`) and
    /// low-cardinality non-numeric keys (`c < 0`, `k = 0.0`, `s = key text`)
    /// into one streaming `unnest([...]) ... GROUP BY 1, 2, 3` over the source
    /// with no CTE materialisation: grouped state stays bounded by
    /// `BIN_RESOLUTION` per numeric column and about `EXACT_DISTINCT_CEILING`
    /// per re-checked column. The outer `GROUP BY 1, 2` counts distinct groups
    /// for negative slots and sums bucket counts for non-negative slots.
    fn distributions_and_distinct_sql(
        source: &str,
        asks: &[DistributionAsk],
        rechecks: &[ExactDistinctAsk],
    ) -> Option<String> {
        if rechecks.is_empty() {
            return None;
        }
        let src = escape_ident(source);
        let mut entries: Vec<String> = Vec::with_capacity(asks.len() + rechecks.len());
        for (slot, ask) in asks.iter().enumerate() {
            let q = escape_ident(&ask.column);
            let key = Self::distribution_key(ask);
            entries.push(format!(
                "CASE WHEN \"{q}\" IS NULL THEN NULL ELSE {{'c': {slot}::BIGINT, 'k': {key}, 's': NULL::VARCHAR}} END"
            ));
        }
        for (idx, ask) in rechecks.iter().enumerate() {
            let q = escape_ident(&ask.column);
            let slot = -(idx as i64) - 1;
            let text = if ask.is_blob {
                format!("hex(\"{q}\")")
            } else {
                format!("CAST(\"{q}\" AS VARCHAR)")
            };
            entries.push(format!(
                "CASE WHEN \"{q}\" IS NULL THEN NULL ELSE {{'c': {slot}::BIGINT, 'k': 0.0::DOUBLE, 's': {text}}} END"
            ));
        }
        Some(format!(
            "SELECT c, k, CAST(CASE WHEN c < 0 THEN count(*) ELSE sum(n) END AS BIGINT) AS n \
             FROM (\
                 SELECT CAST(u.c AS BIGINT) AS c, CAST(u.k AS DOUBLE) AS k, u.s AS s, count(*) AS n \
                 FROM (SELECT unnest([{}]) AS u FROM \"{src}\") \
                 WHERE u IS NOT NULL GROUP BY 1, 2, 3\
             ) \
             GROUP BY 1, 2 ORDER BY 1, 2",
            entries.join(", "),
        ))
    }

    /// Run a raw read-only query and collect its Arrow batches — the profiling
    /// counterpart to the mark path's cached `execute_emitted`, deliberately
    /// bypassing the caches so mark execution counts stay as they were.
    fn query_arrow_raw(&self, sql: &str) -> Result<Vec<RecordBatch>, duckdb::Error> {
        self.record_scan(sql);
        let mut stmt = self.conn.prepare(sql)?;
        let arrow = stmt.query_arrow(duckdb::params![])?;
        Ok(arrow.collect())
    }

    /// Charge `sql` to the open tally, explaining it first, and do nothing at
    /// all when nobody is counting.
    ///
    /// **The funnels that hand a statement to the connection call it** — the
    /// mark execute, the cube serve, the unsampled facts, the colour category
    /// read, the band order read, the cube build, `query_arrow_raw`, and the
    /// copy [`Session::materialise_source`] makes. Each of those eight is
    /// driven once, and its contribution to the tally asserted, by
    /// `crates/brightfield-engine/tests/scan_tally_funnels.rs`. Nobody is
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
                .get(source)
                .map(|loc| (source.clone(), loc.clone()));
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

/// **What the profile pass reads through**: a connection, and what labels its
/// columns.
///
/// A session profiles its own views through one, and a preview profiles the
/// last table of a chain on its own connection through another
/// ([`crate::preview::preview_profile_stoppable`]), so the two passes are one
/// pass and cannot drift apart in what they measure.
pub(crate) struct Profiler<'a> {
    conn: &'a Connection,
    /// The session whose scan tally counts each statement, when the pass is a
    /// session's.
    session: Option<&'a Session>,
    /// What asks each column what it means. `None` leaves a column at
    /// [`SemanticType::NotAsked`].
    type_source: Option<&'a dyn TypeSource>,
    /// Columns labelled without asking the type source.
    given_labels: Option<&'a BTreeMap<String, String>>,
}

impl<'a> Profiler<'a> {
    /// A pass over `conn` that labels nothing and counts nothing.
    pub(crate) fn plain(conn: &'a Connection) -> Self {
        Self {
            conn,
            session: None,
            type_source: None,
            given_labels: None,
        }
    }

    /// Run a read-only query, charged to the session's tally when the pass is
    /// a session's.
    fn query(&self, sql: &str) -> Result<Vec<RecordBatch>, duckdb::Error> {
        if let Some(session) = self.session {
            return session.query_arrow_raw(sql);
        }
        let mut stmt = self.conn.prepare(sql)?;
        let arrow = stmt.query_arrow(duckdb::params![])?;
        Ok(arrow.collect())
    }

    /// The profiles of the columns of `name`, in DESCRIBE order: the pass
    /// [`Session::profile_sources`] runs for one source.
    pub(crate) fn profile_table(&self, name: &str) -> ProfileOutcome {
        let columns = match self.describe_columns(name) {
            Ok(c) => c,
            Err(e) => return ProfileOutcome::Failed(e),
        };
        match self.profile_described(name, &columns, &[]) {
            Ok((outcome, _)) => outcome,
            Err(e) => ProfileOutcome::Failed(e),
        }
    }

    /// The aggregate pass over `columns` of `name` with `extra` riding it, then the
    /// distributions.
    fn profile_described(
        &self,
        name: &str,
        columns: &[(String, String)],
        extra: &[String],
    ) -> Result<(ProfileOutcome, Vec<Option<String>>), String> {
        // Bound per-statement column count so very wide tables avoid recursive
        // SQL parser/binder stack pressure in DuckDB while small tables still
        // execute as one aggregate pass and one distribution pass.
        const PROFILE_CHUNK_COLUMNS: usize = 64;
        let (mut outcome, extras) = if columns.len() <= PROFILE_CHUNK_COLUMNS {
            self.aggregate_source(name, columns, extra)?
        } else {
            let mut combined = Vec::with_capacity(columns.len());
            let mut row_count = 0;
            let mut extras_out = Vec::new();
            for (chunk_idx, chunk) in columns.chunks(PROFILE_CHUNK_COLUMNS).enumerate() {
                let chunk_extra = if chunk_idx == 0 { extra } else { &[] };
                let (chunk_outcome, chunk_extras) =
                    self.aggregate_source(name, chunk, chunk_extra)?;
                match chunk_outcome {
                    ProfileOutcome::Profiled {
                        row_count: rc,
                        columns: cols,
                    } => {
                        if chunk_idx == 0 {
                            row_count = rc;
                            extras_out = chunk_extras;
                        }
                        combined.extend(cols);
                    }
                    other => return Ok((other, chunk_extras)),
                }
            }
            (
                ProfileOutcome::Profiled {
                    row_count,
                    columns: combined,
                },
                extras_out,
            )
        };
        // The follow-up pass: numeric distributions (whose shape depends on
        // the exact distinct count from the aggregate above) and exact
        // `count(DISTINCT)` re-checks for low-cardinality non-numeric columns
        // whose estimate sits at or below `EXACT_DISTINCT_CEILING`. Packed
        // together into one statement per chunk so a table of <= 64 columns
        // still reads the source once in this pass.
        if let ProfileOutcome::Profiled { columns, .. } = &mut outcome {
            let asks = distribution_asks(columns);
            let rechecks = exact_distinct_asks(columns);
            let mut ask_pos = 0usize;
            let mut recheck_pos = 0usize;
            while ask_pos < asks.len() || recheck_pos < rechecks.len() {
                let ask_end = (ask_pos + PROFILE_CHUNK_COLUMNS).min(asks.len());
                let ask_chunk = &asks[ask_pos..ask_end];
                let room = PROFILE_CHUNK_COLUMNS - ask_chunk.len();
                let recheck_end = (recheck_pos + room).min(rechecks.len());
                let recheck_chunk = &rechecks[recheck_pos..recheck_end];
                ask_pos = ask_end;
                recheck_pos = recheck_end;

                if recheck_chunk.is_empty() {
                    if let Some(sql) = Session::distributions_sql(name, ask_chunk) {
                        let batches = self.query(&sql).map_err(|e| e.to_string())?;
                        for (ask, counted) in ask_chunk
                            .iter()
                            .zip(read_distributions(&batches, ask_chunk))
                        {
                            if let Some(moments) = columns[ask.at].moments.as_mut() {
                                moments.distribution = counted;
                            }
                        }
                    }
                } else if let Some(sql) =
                    Session::distributions_and_distinct_sql(name, ask_chunk, recheck_chunk)
                {
                    let batches = self.query(&sql).map_err(|e| e.to_string())?;
                    let (distributions, exact_counts) =
                        read_distributions_and_distinct(&batches, ask_chunk, recheck_chunk);
                    for (ask, counted) in ask_chunk.iter().zip(distributions) {
                        if let Some(moments) = columns[ask.at].moments.as_mut() {
                            moments.distribution = counted;
                        }
                    }
                    for (ask, exact) in recheck_chunk.iter().zip(exact_counts) {
                        if let Some(count) = exact {
                            columns[ask.at].distinct = count;
                        }
                    }
                }
            }
        }
        Ok((outcome, extras))
    }

    /// The view's `(column_name, column_type)` pairs from DESCRIBE, internal
    /// `__bf_*` columns filtered out.
    fn describe_columns(&self, name: &str) -> Result<Vec<(String, String)>, String> {
        let sql = format!("DESCRIBE \"{}\"", escape_ident(name));
        let batches = self.query(&sql).map_err(|e| e.to_string())?;
        let mut columns = Vec::new();
        for batch in &batches {
            // DESCRIBE's schema is fixed: column_name, column_type, null, ...
            let names = batch
                .column(0)
                .as_any()
                .downcast_ref::<duckdb::arrow::array::StringArray>();
            let types = batch
                .column(1)
                .as_any()
                .downcast_ref::<duckdb::arrow::array::StringArray>();
            if let (Some(names), Some(types)) = (names, types) {
                for row in 0..batch.num_rows() {
                    let col = names.value(row);
                    if profile::is_internal_column(col) {
                        continue;
                    }
                    columns.push((col.to_string(), types.value(row).to_string()));
                }
            }
        }
        Ok(columns)
    }

    /// One aggregate SELECT over the view: `count(*)` plus, per column,
    /// non-null count + distinct count (exact `count(DISTINCT)` inside moments
    /// for numeric columns; `approx_count_distinct` for non-numeric columns,
    /// refined in the follow-up pass when at or below
    /// [`profile::EXACT_DISTINCT_CEILING`]) (+ min/max for gated types).
    /// Every count is cast to BIGINT and every bound to VARCHAR so the result
    /// is uniformly `Int64`/`Utf8` to read.
    fn aggregate_source(
        &self,
        name: &str,
        columns: &[(String, String)],
        extra: &[String],
    ) -> Result<(ProfileOutcome, Vec<Option<String>>), String> {
        let mut selects: Vec<String> = vec!["CAST(count(*) AS BIGINT)".to_string()];
        // Per column: whether it contributed min/max cells, and what the type
        // source asked for. Both drive the read back below, which walks the
        // one result row by position.
        let mut gated: Vec<bool> = Vec::with_capacity(columns.len());
        // Per column: whether it contributed the moment cells below.
        let mut momented: Vec<bool> = Vec::with_capacity(columns.len());
        // Per column: whether it contributed the temporal quantile cell, and
        // whether it contributed the most-frequent-value cell.
        let mut dated: Vec<bool> = Vec::with_capacity(columns.len());
        let mut topped: Vec<bool> = Vec::with_capacity(columns.len());
        // Per column: whether it contributed the example value cell.
        let mut sampled: Vec<bool> = Vec::with_capacity(columns.len());
        // `Ok(())` — this column contributed a typing cell to the SELECT.
        // `Err(reason)` — the type source declined it, or there is none.
        let mut typed: Vec<Result<(), SemanticType>> = Vec::with_capacity(columns.len());
        for (col, ty) in columns {
            let q = escape_ident(col);
            let m = profile::is_moment_type(ty);
            selects.push(format!("CAST(count(\"{q}\") AS BIGINT)"));
            if !m {
                selects.push(format!("CAST(approx_count_distinct(\"{q}\") AS BIGINT)"));
            }
            let g = profile::is_min_max_type(ty);
            if g {
                selects.push(format!("CAST(min(\"{q}\") AS VARCHAR)"));
                selects.push(format!("CAST(max(\"{q}\") AS VARCHAR)"));
            }
            gated.push(g);
            // The moments ride the same pass for the reason the semantic term
            // does: a handful more accumulators over rows already being
            // scanned. The five quantiles are one term, so the column's values
            // are buffered once for all of them, and arrive as one text cell
            // joined by `|`. `count(DISTINCT ...)` here is the exact distinct
            // count carried into both `ColumnProfile::distinct` and
            // `ColumnMoments::distinct`. Skewness is only asked of the values
            // it can take: DuckDB raises an error, failing the whole profile,
            // for a NaN, an infinity, or a magnitude past about 1e102.
            if m {
                selects.push(format!("CAST(avg(\"{q}\") AS DOUBLE)"));
                selects.push(format!(
                    "array_to_string(CAST(quantile_cont(\"{q}\", [0.05, 0.25, 0.5, 0.75, 0.95]) AS DOUBLE[]), '|')"
                ));
                selects.push(format!("CAST(stddev_samp(\"{q}\") AS DOUBLE)"));
                selects.push(format!("CAST(count(DISTINCT \"{q}\") AS BIGINT)"));
                selects.push(format!("CAST(min(\"{q}\") AS DOUBLE)"));
                selects.push(format!("CAST(max(\"{q}\") AS DOUBLE)"));
                selects.push(format!(
                    "CAST(skewness(CAST(\"{q}\" AS DOUBLE)) FILTER (WHERE isfinite(CAST(\"{q}\" AS DOUBLE)) AND abs(CAST(\"{q}\" AS DOUBLE)) < 1e100) AS DOUBLE)"
                ));
            }
            momented.push(m);
            // A date has bounds but no mean, so its receipt is the values the
            // quantiles land on, one VARCHAR cell holding all five, joined by `|`.
            let d = g && !m;
            if d {
                selects.push(format!(
                    "array_to_string(CAST(quantile_disc(\"{q}\", [0.05, 0.25, 0.5, 0.75, 0.95]) AS VARCHAR[]), '|')"
                ));
            }
            dated.push(d);
            // The most frequent value, by `approx_top_k` rather than `mode` or a
            // count per value: both of those hold the column's distinct values
            // in memory, and this holds a bounded few. Asking for ten and
            // keeping the first makes DuckDB track thirty candidates, so a
            // value over about a thirtieth of the rows is kept; asking for one
            // tracks three, which only holds a value over a third of them.
            let t = profile::is_top_type(ty);
            if t {
                selects.push(format!("CAST(approx_top_k(\"{q}\", 10)[1] AS VARCHAR)"));
            }
            topped.push(t);
            // One value from the column, for the column list to show in place
            // of its sparkline. `any_value` keeps the first non-null value the
            // scan reaches, one value of state whatever the column holds. It
            // is asked of the types the bounds and the most frequent value
            // are, which are the ones whose text cast cannot fail: a BLOB
            // that is not UTF-8 would fail the whole pass.
            let e = g || t;
            if e {
                selects.push(format!("CAST(any_value(\"{q}\") AS VARCHAR)"));
            }
            sampled.push(e);
            // The semantic pass rides HERE, in the aggregate that is already
            // being issued, rather than in a second scan beside it: FineType's
            // `ft_profile` is a true DuckDB aggregate, so one extra term per
            // column costs one extra accumulator on the same pass over the
            // same rows.
            // A label already settled is not asked again, so no typing term
            // is issued for its column.
            let given = self
                .given_labels
                .and_then(|labels| labels.get(col))
                .map(|label| SemanticType::Labelled {
                    label: label.clone(),
                    confidence: 1.0,
                    check: ValueCheck::Given,
                });
            typed.push(match (given, self.type_source) {
                (Some(given), _) => Err(given),
                (None, None) => Err(SemanticType::NotAsked),
                (None, Some(src)) => match src.typing_expr(col, ty) {
                    Ok(expr) => {
                        selects.push(expr);
                        Ok(())
                    }
                    Err(reason) => Err(SemanticType::Unanswered { reason }),
                },
            });
        }
        selects.extend(extra.iter().map(|e| format!("CAST(({e}) AS VARCHAR)")));
        let sql = format!(
            "SELECT {} FROM \"{}\"",
            selects.join(", "),
            escape_ident(name)
        );
        let batches = self.query(&sql).map_err(|e| e.to_string())?;
        let batch = batches
            .into_iter()
            .find(|b| b.num_rows() > 0)
            .ok_or_else(|| "aggregate returned no rows".to_string())?;

        let row_count = profile::read_count(&batch, 0);
        let mut out = Vec::with_capacity(columns.len());
        let mut idx = 1usize;
        for (((((((col, ty), &g), &m), &d), &t), &e), asked) in columns
            .iter()
            .zip(gated.iter())
            .zip(momented.iter())
            .zip(dated.iter())
            .zip(topped.iter())
            .zip(sampled.iter())
            .zip(typed)
        {
            let non_null = profile::read_count(&batch, idx);
            idx += 1;
            let mut distinct = if m {
                0
            } else {
                let est = profile::read_count(&batch, idx);
                idx += 1;
                if non_null <= 1 {
                    non_null
                } else {
                    est
                }
            };
            let (min, max) = if g {
                let min = profile::read_text(&batch, idx);
                idx += 1;
                let max = profile::read_text(&batch, idx);
                idx += 1;
                (min, max)
            } else {
                (None, None)
            };
            let moments = if m {
                let mean = profile::read_double(&batch, idx);
                let quantiles: Vec<Option<f64>> = profile::read_text(&batch, idx + 1)
                    .map(|cell| cell.split('|').map(|v| v.parse::<f64>().ok()).collect())
                    .unwrap_or_default();
                let at = |i: usize| quantiles.get(i).copied().flatten();
                let (p5, lower_quartile, median, upper_quartile, p95) =
                    (at(0), at(1), at(2), at(3), at(4));
                let sd = profile::read_double(&batch, idx + 2);
                let exact_distinct = profile::read_count(&batch, idx + 3);
                distinct = exact_distinct;
                let lo = profile::read_double(&batch, idx + 4);
                let hi = profile::read_double(&batch, idx + 5);
                // Skewness over only the finite values, and never a
                // non-finite answer a band would have to print.
                let skew = profile::read_double(&batch, idx + 6).filter(|v| v.is_finite());
                idx += 7;
                // An all-null column answers NULL to every one of them, and a
                // band that printed `mean 0` over it would be inventing a
                // number. The absence is the honest answer.
                match (mean, median, lo, hi) {
                    (Some(mean), Some(median), Some(min), Some(max)) => Some(ColumnMoments {
                        mean,
                        median,
                        upper_quartile,
                        p5,
                        lower_quartile,
                        p95,
                        skew,
                        sd,
                        distinct: exact_distinct,
                        min,
                        max,
                        // Filled by the follow-up pass in `profile_described`,
                        // which needs the exact distinct count above to know
                        // which shape to ask for.
                        distribution: profile::Distribution::Bins(Vec::new()),
                    }),
                    _ => None,
                }
            } else {
                None
            };
            let temporal = if d {
                let cell = profile::read_text(&batch, idx);
                idx += 1;
                let parts: Vec<&str> = cell.as_deref().unwrap_or("").split('|').collect();
                match parts[..] {
                    [p5, p25, median, p75, p95] => Some(profile::TemporalQuantiles {
                        p5: p5.to_string(),
                        p25: p25.to_string(),
                        median: median.to_string(),
                        p75: p75.to_string(),
                        p95: p95.to_string(),
                    }),
                    _ => None,
                }
            } else {
                None
            };
            let top = if t {
                let cell = profile::read_text(&batch, idx);
                idx += 1;
                cell
            } else {
                None
            };
            let example = if e {
                let cell = profile::read_text(&batch, idx);
                idx += 1;
                cell
            } else {
                None
            };
            let semantic = match (asked, self.type_source) {
                (Err(answer), _) => answer,
                (Ok(()), None) => SemanticType::NotAsked,
                (Ok(()), Some(src)) => {
                    let cell = batch.column(idx).clone();
                    idx += 1;
                    src.read_and_check(self.conn, name, col, cell.as_ref(), 0)
                }
            };
            out.push(ColumnProfile {
                name: col.clone(),
                type_name: ty.clone(),
                non_null,
                nulls: row_count.saturating_sub(non_null),
                distinct,
                min,
                max,
                semantic,
                moments,
                temporal,
                top,
                example,
            });
        }
        let extras = (idx..idx + extra.len())
            .map(|at| profile::read_text(&batch, at))
            .collect();
        Ok((
            ProfileOutcome::Profiled {
                row_count,
                columns: out,
            },
            extras,
        ))
    }
}

/// One numeric column the distribution pass counts, and everything the
/// aggregate pass already learned that deciding its shape needs.
///
/// Gathered before the statement is written because the statement covers every
/// counted column at once: the pass has to know which columns it is asking
/// about, and in what order, before it can read the one answer back apart.
struct DistributionAsk {
    /// Where the column sits in [`ProfileOutcome::Profiled`]'s `columns`.
    at: usize,
    /// The column's name, unquoted.
    column: String,
    /// [`ColumnMoments::min`], the bottom of the range buckets span.
    min: f64,
    /// [`ColumnMoments::max`], the top of it.
    max: f64,
    /// [`ColumnMoments::distinct`] — the EXACT count, which is what chooses
    /// between one bar per value and [`profile::BIN_RESOLUTION`] buckets.
    distinct: u64,
}

/// The numeric columns of a profiled source that have a distribution to count,
/// in profile order.
///
/// A column with no moments has no distribution defined over it. A column
/// whose bounds are not finite has no range to lay buckets across, and keeps
/// the empty distribution the aggregate pass gave it — the same two exclusions
/// the per-column statement made, in one place instead of at the call site.
fn distribution_asks(columns: &[ColumnProfile]) -> Vec<DistributionAsk> {
    columns
        .iter()
        .enumerate()
        .filter_map(|(at, column)| {
            let moments = column.moments.as_ref()?;
            (moments.min.is_finite() && moments.max.is_finite()).then(|| DistributionAsk {
                at,
                column: column.name.clone(),
                min: moments.min,
                max: moments.max,
                distinct: moments.distinct,
            })
        })
        .collect()
}

/// One non-numeric column whose approximate distinct count fell at or below
/// [`profile::EXACT_DISTINCT_CEILING`] and is re-checked with an exact distinct
/// count in the follow-up pass.
struct ExactDistinctAsk {
    /// Where the column sits in [`ProfileOutcome::Profiled`]'s `columns`.
    at: usize,
    /// The column's name, unquoted.
    column: String,
    /// Binary columns encode via `hex(...)` so non-UTF-8 bytes stay lossless.
    is_blob: bool,
}

/// Non-numeric columns with more than one non-null row whose initial
/// `approx_count_distinct` estimate is at or below
/// [`profile::EXACT_DISTINCT_CEILING`], in profile order.
fn exact_distinct_asks(columns: &[ColumnProfile]) -> Vec<ExactDistinctAsk> {
    columns
        .iter()
        .enumerate()
        .filter(|(_, column)| {
            !profile::is_moment_type(&column.type_name)
                && column.non_null > 1
                && column.distinct <= profile::EXACT_DISTINCT_CEILING
        })
        .map(|(at, column)| {
            let upper = column.type_name.trim().to_ascii_uppercase();
            let base = upper.split('(').next().unwrap_or(&upper).trim();
            ExactDistinctAsk {
                at,
                column: column.name.clone(),
                is_blob: matches!(base, "BLOB" | "BYTEA"),
            }
        })
        .collect()
}

/// Read the one `GROUP BY` the distribution pass issued into one
/// [`Distribution`] per ask, in the order of `asks`.
///
/// The statement emits `(column slot, key, count)`, where the slot is the
/// ask's position in `asks` and the key is whichever of the two shapes that
/// ask chose — so this reads back the same branch that wrote it, column by
/// column.
///
/// A slot no ask claims is dropped rather than trusted: the statement is
/// written from this same list, so an out-of-range slot means the statement
/// and the read have come apart, and inventing a column for it would put
/// counts on a band that never asked for them.
fn read_distributions(batches: &[RecordBatch], asks: &[DistributionAsk]) -> Vec<Distribution> {
    read_distributions_and_distinct(batches, asks, &[]).0
}

/// Read a combined follow-up pass: non-negative `c` slots feed `asks` and
/// negative `c` slots (`-1`, `-2`, ...) feed `rechecks`.
fn read_distributions_and_distinct(
    batches: &[RecordBatch],
    asks: &[DistributionAsk],
    rechecks: &[ExactDistinctAsk],
) -> (Vec<Distribution>, Vec<Option<u64>>) {
    use duckdb::arrow::array::Array;

    let mut out: Vec<Distribution> = asks
        .iter()
        .map(|ask| {
            if ask.distinct <= profile::VALUE_BAR_LIMIT {
                Distribution::Values(Vec::new())
            } else {
                Distribution::Bins(vec![0u64; profile::BIN_RESOLUTION])
            }
        })
        .collect();
    let mut exact_counts: Vec<Option<u64>> = vec![None; rechecks.len()];

    for batch in batches {
        let Some(slots) = batch
            .column(0)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::Int64Array>()
        else {
            continue;
        };
        let Some(keys) = batch
            .column(1)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::Float64Array>()
        else {
            continue;
        };
        let Some(counts) = batch
            .column(2)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::Int64Array>()
        else {
            continue;
        };
        for row in 0..batch.num_rows() {
            if slots.is_null(row) || keys.is_null(row) || counts.is_null(row) {
                continue;
            }
            let raw_slot = slots.value(row);
            let count = counts.value(row).max(0) as u64;
            if raw_slot < 0 {
                if let Some(idx) = raw_slot
                    .checked_add(1)
                    .and_then(i64::checked_neg)
                    .and_then(|v| usize::try_from(v).ok())
                {
                    if let Some(entry) = exact_counts.get_mut(idx) {
                        *entry = Some(count);
                    }
                }
                continue;
            }
            let Ok(slot) = usize::try_from(raw_slot) else {
                continue;
            };
            let Some(distribution) = out.get_mut(slot) else {
                continue;
            };
            match distribution {
                Distribution::Values(values) => values.push((keys.value(row), count)),
                Distribution::Bins(bins) => {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let at = keys.value(row).max(0.0) as usize;
                    if let Some(bin) = bins.get_mut(at) {
                        *bin = bin.saturating_add(count);
                    }
                }
            }
        }
    }
    (out, exact_counts)
}

/// How many statements DuckDB's own parser reads in `SELECT 1 WHERE
/// <condition>`, or DuckDB's message when it cannot parse it.
///
/// It asks the parser through `duckdb_extract_statements` on a fresh in-memory
/// database, the same probe and the same call `arc` makes before it records a
/// condition. Nothing extracted is prepared, bound or executed, so a condition
/// carrying `CREATE TABLE …` after a `;` is counted here and never run. A fresh
/// database rather than the session's connection, because the rule is `arc`'s
/// and `arc`'s parser has none of the session's extensions loaded.
///
/// A condition holding a NUL byte cannot reach DuckDB's C API at all, and is
/// reported as unparseable in this function's words rather than DuckDB's.
pub fn condition_statement_count(condition: &str) -> Result<usize, String> {
    probe_statement_count(&format!("SELECT 1 WHERE {condition}"), "condition")
}

/// [`condition_statement_count`]'s rule for an order: how many statements
/// DuckDB's parser reads in `SELECT 1 ORDER BY <order>`.
pub fn order_statement_count(order: &str) -> Result<usize, String> {
    probe_statement_count(&format!("SELECT 1 ORDER BY {order}"), "order")
}

/// The statements DuckDB's parser reads in `probe`, which holds `what` — the
/// body both counts above share, so the two refuse by one method.
// The one `unsafe` in the workspace. The `duckdb` crate's own `prepare` calls
// `duckdb_extract_statements` too, and then runs the statements before the last;
// this probe must run none of them, so the C API is called directly. The SAFETY
// comment on the block below gives the contract the call upholds.
#[allow(unsafe_code)]
fn probe_statement_count(probe: &str, what: &str) -> Result<usize, String> {
    use duckdb::ffi;
    let Ok(probe) = std::ffi::CString::new(probe) else {
        return Err(format!(
            "the {what} holds a NUL byte, which DuckDB cannot be handed"
        ));
    };
    // SAFETY: `db` and `con` stay null until DuckDB fills them and are checked
    // for success before use; `extracted` is destroyed once
    // `duckdb_extract_statements` has been called, whatever it returned, as
    // DuckDB's API requires;
    // each handle is destroyed exactly once, in reverse order of creation. The
    // error string is copied out before `extracted`, which owns it, is
    // destroyed. The one call made on the connection is
    // `duckdb_extract_statements`, which parses the probe and runs nothing in
    // it; `a_condition_carrying_a_second_statement_is_refused_and_runs_nothing`
    // in `crates/brightfield-engine/tests/rows_under_condition.rs` reads the
    // session's catalog after a refused `CREATE TABLE`.
    unsafe {
        let mut db: ffi::duckdb_database = std::ptr::null_mut();
        if ffi::duckdb_open(std::ptr::null(), &mut db) != ffi::DuckDBSuccess {
            ffi::duckdb_close(&mut db);
            return Err(format!(
                "DuckDB could not open a database to parse the {what} in"
            ));
        }
        let mut con: ffi::duckdb_connection = std::ptr::null_mut();
        if ffi::duckdb_connect(db, &mut con) != ffi::DuckDBSuccess {
            ffi::duckdb_disconnect(&mut con);
            ffi::duckdb_close(&mut db);
            return Err(format!("DuckDB could not connect to parse the {what}"));
        }
        let mut extracted: ffi::duckdb_extracted_statements = std::ptr::null_mut();
        // `0` on a parse error, else the number of statements.
        let count = ffi::duckdb_extract_statements(con, probe.as_ptr(), &mut extracted);
        let outcome = if count == 0 {
            let message = ffi::duckdb_extract_statements_error(extracted);
            Err(if message.is_null() {
                format!("DuckDB could not parse the {what} and gave no reason")
            } else {
                std::ffi::CStr::from_ptr(message)
                    .to_string_lossy()
                    .into_owned()
            })
        } else {
            Ok(count as usize)
        };
        ffi::duckdb_destroy_extracted(&mut extracted);
        ffi::duckdb_disconnect(&mut con);
        ffi::duckdb_close(&mut db);
        outcome
    }
}

/// Whether `sql` is exactly one query that reads rows, or why it is not.
///
/// The gate for SQL the user types. It counts the statements with
/// `probe_statement_count`, which parses the text without executing it.
/// Then it parses the text with `serialized_sql` on a fresh in-memory
/// database, where DuckDB refuses a statement of any kind other than a
/// `SELECT` (a `WITH` or a leading `FROM` parse as one) in its own words. Nothing is bound or run on either path, so a refused
/// `COPY` writes no file and a refused `ATTACH` opens no database, as
/// `refusing_runs_nothing` holds. A file read inside an accepted query is
/// stopped by the preview's locked external access, not by this gate.
///
/// # Errors
///
/// Text starting `it reads as {n} statements, not one` for a count other than
/// one (empty and comment-only text read as 0), else `it is not one query that
/// reads rows: ` and DuckDB's words, which include a syntax error's.
pub fn read_only_statement(sql: &str) -> Result<(), String> {
    let not_a_query = |e: String| format!("it is not one query that reads rows: {e}");
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    // The extraction call reports empty or comment-only text as a failure with
    // no reason, so the parse tree's own statement count settles that case.
    let count = match probe_statement_count(sql, "statement") {
        Ok(count) => count,
        Err(e) => {
            let tree = serialized_sql(&conn, sql).map_err(|_| not_a_query(e))?;
            tree.get("statements")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len)
        }
    };
    if count != 1 {
        return Err(format!("it reads as {count} statements, not one"));
    }
    serialized_sql(&conn, sql).map(|_| ()).map_err(not_a_query)
}

/// The window SQL over `rows_sql` ordered by `ORDER BY ALL`, the one text the
/// reads with no order of their own run.
fn unordered_window_sql(rows_sql: &str, offset: u64, limit: u64) -> String {
    format!(
        "SELECT * FROM ({rows_sql}) AS bf_step_rows \
         ORDER BY ALL LIMIT {limit} OFFSET {offset}"
    )
}

/// The window SQL over `rows_sql` ordered by `order`, then by each of its
/// `width` columns by position, so ties between equal keys still fall in one
/// fixed order. The order sits on lines of its own, so a trailing `--` comment
/// in it ends before the tie-break and the `LIMIT` that follow.
fn ordered_window_sql(rows_sql: &str, order: &str, width: i64, offset: u64, limit: u64) -> String {
    let ties = (1..=width)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "SELECT * FROM ({rows_sql}) AS bf_step_rows \
         ORDER BY \n{order}\n, {ties} LIMIT {limit} OFFSET {offset}"
    )
}

/// DuckDB's parse tree of `sql`, from `json_serialize_sql` on `conn`, or
/// DuckDB's message when it cannot parse it. The function only parses: nothing
/// in `sql` is bound or run.
fn serialized_sql(conn: &duckdb::Connection, sql: &str) -> Result<serde_json::Value, String> {
    let literal = sql.replace('\'', "''");
    let json: String = conn
        .query_row(
            &format!("SELECT json_serialize_sql('{literal}')"),
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let tree: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    if tree.get("error").and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(tree
            .get("error_message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("DuckDB could not parse it")
            .to_string());
    }
    Ok(tree)
}

/// What [`plain_select`] reads in a `SELECT * FROM <table> …` statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainSelect {
    /// The one table the statement reads, as DuckDB names it.
    pub table: String,
    /// Whether the statement has a `WHERE` clause.
    pub has_where: bool,
    /// The type of each result modifier, in order (`ORDER_MODIFIER`,
    /// `LIMIT_MODIFIER`, `DISTINCT_MODIFIER`, …).
    pub modifiers: Vec<String>,
}

/// Read `sql` with DuckDB's parser as a plain `SELECT * FROM <table>`
/// statement: one statement, a select node rather than a set operation such
/// as `UNION`, no `WITH`, a select list of one bare `*`, a `FROM` of one base
/// table with no alias, sample or time travel, and no `GROUP BY`, `HAVING`,
/// `QUALIFY` or `USING SAMPLE`. It reports the parts left to vary: the table,
/// whether there is a `WHERE`, and the result modifiers.
///
/// It parses on a fresh in-memory database, for the reason
/// [`condition_statement_count`] gives.
///
/// # Errors
///
/// DuckDB's message when it cannot parse `sql`, or the first way the statement
/// departs from that shape.
pub fn plain_select(sql: &str) -> Result<PlainSelect, String> {
    use serde_json::Value;
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    let tree = serialized_sql(&conn, sql)?;
    let statements = tree
        .get("statements")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let [statement] = statements else {
        return Err(format!(
            "it reads as {} statements, not one",
            statements.len()
        ));
    };
    let node = &statement["node"];
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::String(text) => text.is_empty(),
        Value::Bool(b) => !b,
        _ => false,
    };
    if node["type"] != "SELECT_NODE" {
        return Err(format!("it is a {} rather than one SELECT", node["type"]));
    }
    if !empty(&node["cte_map"]["map"]) {
        return Err("it opens with a WITH".to_string());
    }
    let star_is_bare = |star: &Value| {
        star["class"] == "STAR"
            && [
                "relation_name",
                "exclude_list",
                "replace_list",
                "columns",
                "expr",
                "qualified_exclude_list",
                "rename_list",
            ]
            .iter()
            .all(|key| empty(&star[*key]))
    };
    match node["select_list"].as_array().map(Vec::as_slice) {
        Some([star]) if star_is_bare(star) => {}
        _ => return Err("its select list is not one bare `*`".to_string()),
    }
    let from = &node["from_table"];
    let plain_table = from["type"] == "BASE_TABLE"
        && ["alias", "sample", "column_name_alias", "at_clause"]
            .iter()
            .all(|key| empty(&from[*key]));
    let Some(table) = from["table_name"].as_str().filter(|_| plain_table) else {
        return Err("it does not read one plain table".to_string());
    };
    for key in [
        "group_expressions",
        "group_sets",
        "having",
        "sample",
        "qualify",
    ] {
        if !empty(&node[key]) {
            return Err(format!("it has a {key}"));
        }
    }
    if node["aggregate_handling"] != "STANDARD_HANDLING" {
        return Err("it groups its rows".to_string());
    }
    Ok(PlainSelect {
        table: table.to_string(),
        has_where: !node["where_clause"].is_null(),
        modifiers: node["modifiers"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|m| m["type"].as_str().unwrap_or("").to_string())
            .collect(),
    })
}

/// What [`statement_reading`] finds in a statement: the tables it reads and
/// the one column it turns on, if any.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatementReading {
    /// The base tables the statement reads anywhere in its tree, in the order
    /// they appear in the text, without the names its own CTEs bind and without table
    /// functions.
    pub tables: Vec<String>,
    /// The one column the outermost select turns on: the single column of its
    /// `GROUP BY`, else of its windows' `PARTITION BY`, else the single column
    /// its `WHERE` names. `None` for a set operation, or when no one column
    /// qualifies.
    pub name_column: Option<String>,
}

/// Read which tables `sql` reads and which single column it turns on, with
/// DuckDB's parser. Nothing is bound or run.
///
/// A `GROUP BY` or `PARTITION BY` counts when it is exactly one bare column
/// reference, and all of the statement's windows must agree on that column. A
/// `GROUP BY` that is present decides the matter, as do windows when there is
/// no `GROUP BY`; the `WHERE` is asked when neither is present. A `GROUP BY
/// ALL` is a `GROUP BY` that names no one column. The `WHERE`
/// counts the distinct columns named anywhere in its expression, compared
/// without regard to case, so `a > 1 AND b > 2` names two columns
/// and `a > 1 OR a < 0` names `a`. A qualified reference (`t.a`) is the column `a`.
///
/// It parses on a fresh in-memory database, for the reason
/// [`condition_statement_count`] gives.
///
/// # Errors
///
/// DuckDB's message when it cannot parse `sql`, or a note that it is not one
/// statement.
pub fn statement_reading(sql: &str) -> Result<StatementReading, String> {
    use serde_json::Value;
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    let tree = serialized_sql(&conn, sql)?;
    let statements = tree
        .get("statements")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let [statement] = statements else {
        return Err(format!(
            "it reads as {} statements, not one",
            statements.len()
        ));
    };
    let node = &statement["node"];
    let mut bound = Vec::new();
    let mut tables = Vec::new();
    collect_tables(node, &mut bound, &mut tables);
    // The tree's keys do not follow the text, so order by where each table sits.
    tables.sort_by_key(|(at, _)| *at);
    let mut names: Vec<String> = Vec::new();
    for (_, name) in tables {
        if !bound.iter().any(|b| b.eq_ignore_ascii_case(&name)) && !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(StatementReading {
        tables: names,
        name_column: name_column_of(node),
    })
}

/// Push each `BASE_TABLE` name under `node` onto `tables` with its position in
/// the text, and each CTE name onto `bound`.
fn collect_tables(
    node: &serde_json::Value,
    bound: &mut Vec<String>,
    tables: &mut Vec<(u64, String)>,
) {
    use serde_json::Value;
    match node {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("BASE_TABLE") {
                if let Some(name) = map.get("table_name").and_then(Value::as_str) {
                    let at = map
                        .get("query_location")
                        .and_then(Value::as_u64)
                        .unwrap_or(u64::MAX);
                    tables.push((at, name.to_string()));
                }
            }
            if let Some(entries) = map
                .get("cte_map")
                .and_then(|m| m.get("map"))
                .and_then(Value::as_array)
            {
                for entry in entries {
                    if let Some(key) = entry.get("key").and_then(Value::as_str) {
                        bound.push(key.to_string());
                    }
                }
            }
            for value in map.values() {
                collect_tables(value, bound, tables);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_tables(item, bound, tables);
            }
        }
        _ => {}
    }
}

/// The column of a bare `COLUMN_REF`: its last name part.
fn bare_column(expr: &serde_json::Value) -> Option<&str> {
    use serde_json::Value;
    if expr.get("class").and_then(Value::as_str) != Some("COLUMN_REF") {
        return None;
    }
    expr.get("column_names")?.as_array()?.last()?.as_str()
}

/// Push each `WINDOW` node under `node` onto `out`.
fn collect_windows<'a>(node: &'a serde_json::Value, out: &mut Vec<&'a serde_json::Value>) {
    use serde_json::Value;
    match node {
        Value::Object(map) => {
            if map.get("class").and_then(Value::as_str) == Some("WINDOW") {
                out.push(node);
            }
            for value in map.values() {
                collect_windows(value, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_windows(item, out);
            }
        }
        _ => {}
    }
}

/// The rule of [`statement_reading`] for the one column, read off the
/// outermost select.
fn name_column_of(node: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    if node["type"] != "SELECT_NODE" {
        return None;
    }
    let single = |exprs: &[Value]| match exprs {
        [one] => bare_column(one).map(str::to_string),
        _ => None,
    };
    if node["aggregate_handling"] != "STANDARD_HANDLING" {
        // `GROUP BY ALL` leaves its expressions empty and sets this instead.
        return None;
    }
    if let Some(groups) = node["group_expressions"]
        .as_array()
        .filter(|g| !g.is_empty())
    {
        return single(groups);
    }
    let mut windows = Vec::new();
    collect_windows(&node["select_list"], &mut windows);
    collect_windows(&node["qualify"], &mut windows);
    if !windows.is_empty() {
        let mut agreed: Option<String> = None;
        for window in windows {
            let partitions = window["partitions"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            let column = single(partitions)?;
            match &agreed {
                Some(seen) if !seen.eq_ignore_ascii_case(&column) => return None,
                Some(_) => {}
                None => agreed = Some(column),
            }
        }
        return agreed;
    }
    let mut refs = Vec::new();
    collect_column_refs(&node["where_clause"], &mut refs);
    let mut distinct: Vec<String> = Vec::new();
    for name in refs {
        if !distinct.iter().any(|d| d.eq_ignore_ascii_case(&name)) {
            distinct.push(name);
        }
    }
    match distinct.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// The rule a condition is held to, as the error a read returns.
fn gate_condition(condition: &str) -> Result<(), EngineError> {
    let refused = |refusal| EngineError::ConditionRefused {
        condition: condition.to_string(),
        refusal,
    };
    match condition_statement_count(condition) {
        Ok(1) => Ok(()),
        Ok(statements) => Err(refused(error::ConditionRefusal::SecondStatement {
            statements,
        })),
        Err(message) => Err(refused(error::ConditionRefusal::Unparseable { message })),
    }
}

/// [`gate_condition`] for an order.
fn gate_order(order: &str) -> Result<(), EngineError> {
    let refused = |refusal| EngineError::OrderRefused {
        order: order.to_string(),
        refusal,
    };
    match order_statement_count(order) {
        Ok(1) => Ok(()),
        Ok(statements) => Err(refused(error::ConditionRefusal::SecondStatement {
            statements,
        })),
        Err(message) => Err(refused(error::ConditionRefusal::Unparseable { message })),
    }
}

/// Push the last `column_names` element of each `COLUMN_REF` node under
/// `node` onto `out`, skipping a name already there.
fn collect_column_refs(node: &serde_json::Value, out: &mut Vec<String>) {
    match node {
        serde_json::Value::Object(map) => {
            if map.get("class").and_then(serde_json::Value::as_str) == Some("COLUMN_REF") {
                if let Some(name) = map
                    .get("column_names")
                    .and_then(serde_json::Value::as_array)
                    .and_then(|names| names.last())
                    .and_then(serde_json::Value::as_str)
                {
                    if !out.iter().any(|seen| seen == name) {
                        out.push(name.to_string());
                    }
                }
            }
            for value in map.values() {
                collect_column_refs(value, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_column_refs(item, out);
            }
        }
        _ => {}
    }
}

/// A view of a step's rows: a condition that narrows them and an order that
/// sorts them, each SQL text used as written under the one-statement rule. A
/// view is an argument to a read, not session state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RowsView {
    /// A SQL condition the rows must meet.
    pub condition: Option<String>,
    /// A SQL `ORDER BY` list the rows are sorted by.
    pub order: Option<String>,
}

/// One cell, as a literal a condition can compare a column to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellLiteral {
    /// The cell is NULL, which no `=` matches.
    Null,
    /// SQL literal text equal to the cell.
    Value(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_spec::{parse_spec, Format};
    use brightfield_sql::emit::emit_query;
    use brightfield_sql::error::EmitError;

    fn parse_and_analyse(yaml: &str) -> (Spec, SpecAnalysis) {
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

    // --- Engine::new() and load_spec ---
    #[test]
    fn load_spec_with_inline_data() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let result = engine.load_spec(spec, analysis, None);
        assert!(result.is_ok(), "load_spec failed: {:?}", result.err());
        let load = result.unwrap();

        // Verify the view is queryable.
        let mut stmt = load.session.conn.prepare("SELECT * FROM t").unwrap();
        let rows: Vec<RecordBatch> = stmt.query_arrow(duckdb::params![]).unwrap().collect();
        assert!(!rows.is_empty(), "expected rows from inline data");
    }

    /// an inline-GeoJSON geo spec loads and
    /// executes with NO spatial extension / network — the `LOAD spatial` attempt
    /// at bootstrap is non-fatal, and the inline VARCHAR `geom` column passes
    /// through the GeoLowerer UNWRAPPED (no `ST_AsGeoJSON`), coming back as the
    /// GeoJSON text the renderer parses. This is the hermetic path the inline
    /// example baselines on.
    #[test]
    fn ac03_inline_geojson_executes_offline_unwrapped() {
        let yaml = r#"
data:
  areas:
    - { id: a, geom: '{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]}' }
    - { id: b, geom: '{"type":"Polygon","coordinates":[[[1,1],[2,1],[2,2],[1,1]]]}' }
plot:
  - mark: geo
    data: { from: areas }
    fill: id
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine
            .load_spec(spec, analysis, None)
            .expect("inline geo spec loads offline")
            .session;
        let batches = session.execute_mark(0).expect("geo mark executes");
        let total: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total, 2, "two inline features");
        // The geom column round-trips as VARCHAR GeoJSON text — NOT ST_AsGeoJSON'd
        // (that would need the spatial extension and error on a VARCHAR).
        let geom = batches[0]
            .column_by_name("geom")
            .expect("geom column present");
        let geoms = geom
            .as_any()
            .downcast_ref::<duckdb::arrow::array::StringArray>()
            .expect("geom is VARCHAR (unwrapped)");
        assert!(
            geoms.value(0).contains("Polygon"),
            "geom holds GeoJSON text: {}",
            geoms.value(0)
        );
    }

    // --- execute_mark ---
    #[test]
    fn execute_mark_unsupported() {
        // Use a mark kind that SimpleLowerer is NOT registered for
        let yaml = r#"
data:
  t:
    - { x: 1 }
plot:
  - mark: voronoi
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let result = session.execute_mark(0);
        assert!(result.is_err());
        match result.unwrap_err() {
            EngineError::EmitFailed { cause } => {
                assert!(matches!(cause, EmitError::UnsupportedMark { .. }));
            }
            other => panic!("expected EmitFailed, got: {other:?}"),
        }
    }

    // --- execute_all with partial failure ---
    #[test]
    fn execute_all_partial_failure() {
        // Mix a supported mark (dot with data.from) and an unsupported mark (voronoi)
        let yaml = r#"
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t }
  - mark: voronoi
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.execute_all();
        assert_eq!(results.len(), 2);
        // dot with data.from succeeds via SimpleLowerer
        assert!(results[0].is_ok(), "dot with data.from should succeed");
        // voronoi is unsupported
        assert!(results[1].is_err(), "voronoi should be unsupported");
    }

    // --- SimpleLowerer end-to-end via Session ---
    #[test]
    fn execute_mark_dot_with_data_from() {
        let yaml = r#"
data:
  flights:
    - { origin: "SEA", delay: 14 }
    - { origin: "LAX", delay: -3 }
    - { origin: "SEA", delay: 22 }
plot:
  - mark: dot
    data: { from: flights }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let result = session.execute_mark(0);
        assert!(result.is_ok(), "execute_mark failed: {:?}", result.err());
        let batches = result.unwrap();
        assert!(!batches.is_empty(), "expected at least one RecordBatch");
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total_rows, 3, "expected 3 rows from inline data");
    }

    // --- DDL failure produces structured error ---
    #[test]
    fn ddl_failed_nonexistent_parquet() {
        let yaml = r#"
data:
  flights: { file: /nonexistent/path/flights.parquet }
plot:
  - mark: dot
    data: { from: flights }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let result = engine.load_spec(spec, analysis, None);
        assert!(result.is_err());
        match result.unwrap_err() {
            EngineError::DdlFailed {
                source_name,
                sql,
                cause: _,
            } => {
                assert_eq!(source_name, "flights");
                assert!(
                    sql.contains("read_parquet"),
                    "sql should reference parquet: {sql}"
                );
            }
            other => panic!("expected DdlFailed, got: {other:?}"),
        }
    }

    // --- Remote data through httpfs, and the graceful-offline story ---

    /// A fresh empty directory to stand in for DuckDB's extension cache:
    /// nothing is installed there, so under [`NetworkPolicy::Disabled`]
    /// no extension can load AND none can be fetched — a true air-gap,
    /// even on a dev machine whose real `~/.duckdb` has a warm cache.
    fn empty_extension_dir(suffix: &str) -> std::path::PathBuf {
        let dir = temp_fixture_path(&format!("extdir_{suffix}"));
        std::fs::create_dir_all(&dir).expect("create empty extension dir");
        dir
    }

    /// THE AIR-GAPPED PROMISE, proven with the network path UNAVAILABLE
    /// rather than merely unused: with an empty extension directory and
    /// `NetworkPolicy::Disabled` (no INSTALL, autoinstall/autoload off,
    /// extension repository unresolvable), a local spec over inline rows
    /// AND a local CSV file loads, executes every mark, and returns rows.
    /// The companion test below proves the same environment really does
    /// forbid the network path — so this pass is not vacuous.
    #[test]
    fn airgapped_local_spec_loads_and_executes() {
        let csv_path = temp_fixture_path("airgap.csv");
        std::fs::write(&csv_path, "origin,delay\nSEA,14\nLAX,-3\n").unwrap();
        let ext_dir = empty_extension_dir("airgap_local");

        let yaml = format!(
            r#"
data:
  inline:
    - {{ x: 1, y: 10 }}
    - {{ x: 2, y: 20 }}
  flights: {{ file: {} }}
plot:
  - mark: dot
    data: {{ from: inline }}
  - mark: dot
    data: {{ from: flights }}
"#,
            csv_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let options = LoadOptions {
            network: NetworkPolicy::Disabled,
            extension_directory: Some(ext_dir.clone()),
            type_source: None,
            ..LoadOptions::default()
        };
        let mut session = Engine::new()
            .load_spec_with(spec, analysis, None, &options)
            .expect("a local spec must load with the network unavailable")
            .session;
        for (mark, want_rows) in [(0, 2), (1, 2)] {
            let batches = session
                .execute_mark(mark)
                .expect("local marks execute offline");
            let total: usize = batches.iter().map(|b| b.num_rows()).sum();
            assert_eq!(total, want_rows, "mark {mark} rows");
        }

        std::fs::remove_file(&csv_path).ok();
        std::fs::remove_dir_all(&ext_dir).ok();
    }

    /// The non-vacuity half of the air-gap proof, and the
    /// degraded-not-required story: in the SAME hermetic environment a
    /// remote https source cannot work — and it fails as a structured
    /// [`EngineError::RemoteDisabled`] naming the source, the location,
    /// and the NETWORK as the cause. Never a bare SQL error a reader
    /// could mistake for a local-data problem, and never
    /// plausible-and-wrong local data.
    #[test]
    fn airgapped_remote_spec_fails_naming_the_network() {
        let ext_dir = empty_extension_dir("airgap_remote");
        let yaml = r#"
data:
  remote: { file: "https://example.com/data.parquet" }
plot:
  - mark: dot
    data: { from: remote }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let options = LoadOptions {
            network: NetworkPolicy::Disabled,
            extension_directory: Some(ext_dir.clone()),
            type_source: None,
            ..LoadOptions::default()
        };
        let err = Engine::new()
            .load_spec_with(spec, analysis, None, &options)
            .expect_err("a remote spec cannot load air-gapped");
        match &err {
            EngineError::RemoteDisabled {
                source_name,
                location,
                ..
            } => {
                assert_eq!(source_name, "remote");
                assert_eq!(location, "https://example.com/data.parquet");
            }
            other => panic!("expected RemoteDisabled, got: {other:?}"),
        }
        let msg = format!("{err}");
        assert!(msg.contains("network"), "names the network: {msg}");
        assert!(msg.contains("httpfs"), "names the extension: {msg}");
        assert!(
            // Blame is per-extension: an https file source needs httpfs
            // only, so its error never names the ducklake extension.
            !msg.contains("ducklake"),
            "blames only the needed extension: {msg}"
        );
        assert!(
            msg.contains("local file specs still work offline"),
            "says what still works: {msg}"
        );

        std::fs::remove_dir_all(&ext_dir).ok();
    }

    /// A LOCAL `.ducklake` catalog with its extension unavailable is an
    /// extension problem, not a remote-data one — the data needs no
    /// network, only the extension INSTALL does. The error says exactly
    /// that ([`EngineError::ExtensionUnavailable`]), names the catalog and
    /// the `ducklake` extension, and never claims "remote data needs the
    /// network" about a file on disk — nor blames `httpfs`, which this
    /// source does not need.
    #[test]
    fn local_ducklake_catalog_blames_the_extension_not_the_data() {
        let catalog_path = temp_fixture_path("local_meta.ducklake");
        std::fs::write(&catalog_path, "").unwrap();
        let ext_dir = empty_extension_dir("local_ducklake");

        let yaml = format!(
            r#"
data:
  lake: {{ file: {} }}
  inline:
    - {{ x: 1 }}
plot:
  - mark: dot
    data: {{ from: inline }}
"#,
            catalog_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let options = LoadOptions {
            network: NetworkPolicy::Disabled,
            extension_directory: Some(ext_dir.clone()),
            type_source: None,
            ..LoadOptions::default()
        };
        let err = Engine::new()
            .load_spec_with(spec, analysis, None, &options)
            .expect_err("a ducklake attach cannot work without its extension");
        match &err {
            EngineError::ExtensionUnavailable {
                source_name,
                location,
                extension,
                ..
            } => {
                assert_eq!(source_name, "lake");
                assert_eq!(extension, "ducklake");
                assert!(
                    location.contains("local_meta.ducklake"),
                    "names the catalog: {location}"
                );
            }
            other => panic!("expected ExtensionUnavailable, got: {other:?}"),
        }
        let msg = format!("{err}");
        assert!(msg.contains("local"), "says the catalog is local: {msg}");
        assert!(msg.contains("ducklake"), "names the extension: {msg}");
        assert!(
            !msg.contains("remote data needs the network"),
            "never claims local data needs the network: {msg}"
        );
        assert!(
            !msg.contains("httpfs"),
            "blames only the needed extension: {msg}"
        );

        std::fs::remove_file(&catalog_path).ok();
        std::fs::remove_dir_all(&ext_dir).ok();
    }

    /// The network can drop MID-SESSION: a remote-backed view re-fetches
    /// on every query, so an execute-time failure long after a successful
    /// load must still name the network — never surface as a bare SQL
    /// error. This pins the execute-time classification seam directly: a
    /// network-shaped DuckDB failure on a remote-backed mark becomes
    /// [`EngineError::RemoteSourceFailed`] naming source + location +
    /// network; a query-shape failure on the same mark, and ANY failure on
    /// a local-backed mark, stay [`EngineError::QueryFailed`] with the
    /// cause intact — the classifier never misattributes.
    #[test]
    fn midsession_network_failure_on_remote_backed_mark_names_the_network() {
        let csv_path = temp_fixture_path("midsession.csv");
        std::fs::write(&csv_path, "origin,delay\nSEA,14\n").unwrap();
        let yaml = format!(
            r#"
data:
  inline:
    - {{ x: 1 }}
  flights: {{ file: {} }}
plot:
  - mark: dot
    data: {{ from: inline }}
  - mark: dot
    data: {{ from: flights }}
"#,
            csv_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("local spec loads")
            .session;
        // Stand-in for a session that loaded over a live network which
        // then dropped: the source is remote-backed in the session's book.
        session.remote_sources.insert(
            "flights".to_string(),
            "https://example.com/flights.csv".to_string(),
        );
        let network_shaped = || {
            duckdb::Error::ToSqlConversionFailure(
                "IO Error: Connection error for HTTP HEAD to \
                 'https://example.com/flights.csv'"
                    .to_string()
                    .into(),
            )
        };

        // Mark 1 reads the remote-backed source: named, structured.
        let err =
            session.classify_query_failure(1, "dot", "SELECT 1".to_string(), network_shaped());
        match &err {
            EngineError::RemoteSourceFailed {
                source_name,
                location,
                ..
            } => {
                assert_eq!(source_name, "flights");
                assert_eq!(location, "https://example.com/flights.csv");
            }
            other => panic!("expected RemoteSourceFailed, got: {other:?}"),
        }
        let msg = format!("{err}");
        assert!(msg.contains("network"), "names the network: {msg}");

        // A query-shape failure on the SAME remote-backed mark is not
        // misattributed to the network.
        let binder = duckdb::Error::ToSqlConversionFailure(
            "Binder Error: Referenced column \"nope\" not found"
                .to_string()
                .into(),
        );
        assert!(
            matches!(
                session.classify_query_failure(1, "dot", "SELECT 1".to_string(), binder),
                EngineError::QueryFailed { .. }
            ),
            "a binder failure stays a query failure"
        );

        // Mark 0 is local-backed: even a network-shaped cause stays a
        // plain query failure.
        assert!(
            matches!(
                session.classify_query_failure(0, "dot", "SELECT 1".to_string(), network_shaped()),
                EngineError::QueryFailed { .. }
            ),
            "a local mark's failure is never blamed on the network"
        );

        std::fs::remove_file(&csv_path).ok();
    }

    /// Author-written `query:` SQL is deliberately never classified remote
    /// at emission (a URL-shaped string literal must not gate extension
    /// loading) — but when such SQL FAILS with a network-shaped error, the
    /// error still names the network and the embedded location.
    /// `127.0.0.1:1` refuses connections without any external dependency,
    /// so this is deterministic everywhere, whichever branch is taken
    /// (connection refused with httpfs loadable; a missing-httpfs error
    /// without it — both network-shaped).
    #[test]
    fn author_query_sql_over_unreachable_url_names_the_network() {
        let yaml = r#"
data:
  remote: { query: "SELECT * FROM read_csv('http://127.0.0.1:1/never.csv')" }
plot:
  - mark: dot
    data: { from: remote }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let err = Engine::new()
            .load_spec(spec, analysis, None)
            .expect_err("author SQL over an unreachable url cannot load");
        match &err {
            EngineError::RemoteSourceFailed {
                source_name,
                location,
                ..
            } => {
                assert_eq!(source_name, "remote");
                assert_eq!(location, "http://127.0.0.1:1/never.csv");
            }
            other => panic!("expected RemoteSourceFailed, got: {other:?}"),
        }
        let msg = format!("{err}");
        assert!(msg.contains("network"), "names the network: {msg}");
        assert!(
            msg.contains("http://127.0.0.1:1/never.csv"),
            "names the location: {msg}"
        );
    }

    /// A remote source that cannot be REACHED (extension present or not)
    /// fails with a message naming the network. `127.0.0.1:1` refuses
    /// connections without any external dependency, so this is
    /// deterministic everywhere: with httpfs loadable the fetch is
    /// refused ([`EngineError::RemoteSourceFailed`]); on a machine where
    /// httpfs cannot even be installed it is
    /// [`EngineError::RemoteDisabled`]. Both name the network — asserted
    /// on the rendered message, which is what a surface shows.
    #[test]
    fn unreachable_remote_source_names_the_network() {
        let yaml = r#"
data:
  remote: { file: "http://127.0.0.1:1/never.csv" }
plot:
  - mark: dot
    data: { from: remote }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let err = Engine::new()
            .load_spec(spec, analysis, None)
            .expect_err("an unreachable remote source cannot load");
        assert!(
            matches!(
                err,
                EngineError::RemoteSourceFailed { .. } | EngineError::RemoteDisabled { .. }
            ),
            "structured remote error, got: {err:?}"
        );
        let msg = format!("{err}");
        assert!(msg.contains("network"), "names the network: {msg}");
        assert!(msg.contains("remote"), "names the source: {msg}");
        assert!(
            msg.contains("http://127.0.0.1:1/never.csv"),
            "names the location: {msg}"
        );
    }

    /// A spec pointing at an https:// parquet executes through DuckDB's
    /// httpfs — the mark returns real rows with no Rust HTTP client, no
    /// TLS crate and no async runtime in the RUNTIME dependency graph
    /// (`cargo tree -e normal`; the diff that added this changed no
    /// Cargo.toml). Precisely runtime: DuckDB's own build script
    /// (`libduckdb-sys` build-dependencies) fetches with reqwest at
    /// COMPILE time, which was true before this change and ships nothing.
    ///
    /// Network-gated: exercises the live published lake, so it is opt-in
    /// (`cargo test -- --ignored`) rather than part of the hermetic suite.
    #[test]
    #[ignore = "network: fetches a published parquet over https"]
    fn remote_https_parquet_executes_via_httpfs() {
        let yaml = r#"
data:
  naics: { file: "https://openlake.meridian.online/census/naics_2022.parquet" }
plot:
  - mark: dot
    data: { from: naics }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("remote parquet loads through httpfs")
            .session;
        let batches = session
            .execute_mark(0)
            .expect("remote-backed mark executes");
        let total: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert!(total > 0, "expected rows from the published parquet");
    }

    /// The open DuckLake catalog attaches over https, read-only: tables
    /// enumerate, rows come back, and a write is REFUSED. Network-gated
    /// like the parquet test above.
    #[test]
    #[ignore = "network: attaches the published DuckLake catalog over https"]
    fn ducklake_catalog_attaches_read_only_over_https() {
        let yaml = r#"
data:
  lake: { file: "ducklake:https://openlake.meridian.online/catalog/open.ducklake" }
  inline:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: inline }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("the published DuckLake catalog attaches over https")
            .session;

        // Enumerate the attached catalog's tables through the live
        // connection (robust to dataset renames), then read one row.
        let mut stmt = session
            .conn
            .prepare(
                "SELECT schema_name, table_name FROM duckdb_tables() \
                 WHERE database_name = 'lake' ORDER BY schema_name, table_name",
            )
            .expect("enumerate attached tables");
        let tables: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query tables")
            .collect::<Result<_, _>>()
            .expect("collect tables");
        assert!(!tables.is_empty(), "the open catalog publishes tables");

        let (schema, table) = &tables[0];
        let count: i64 = session
            .conn
            .query_row(
                &format!("SELECT count(*) FROM \"lake\".\"{schema}\".\"{table}\""),
                [],
                |row| row.get(0),
            )
            .expect("read from the attached catalog");
        assert!(count > 0, "{schema}.{table} has rows");

        // READ_ONLY is enforced, not just declared.
        let write = session.conn.execute_batch(&format!(
            "INSERT INTO \"lake\".\"{schema}\".\"{table}\" SELECT * FROM \
             \"lake\".\"{schema}\".\"{table}\" LIMIT 1"
        ));
        assert!(
            write.is_err(),
            "a write into the read-only catalog must fail"
        );
    }

    // --- Session::profile_sources ---

    /// A unique path in the OS temp dir for a fixture file, keyed by pid +
    /// nanos so parallel test runs never collide.
    fn temp_fixture_path(suffix: &str) -> std::path::PathBuf {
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

    fn profiled_columns(outcome: &ProfileOutcome) -> &[ColumnProfile] {
        match outcome {
            ProfileOutcome::Profiled { columns, .. } => columns,
            other => panic!("expected Profiled, got {other:?}"),
        }
    }

    /// The upper quartile rides the aggregate pass and interpolates as the
    /// median does: of 1 to 100 it is at three quarters of the way from the
    /// first row to the last, 75 and a quarter.
    #[test]
    fn the_profile_carries_the_upper_quartile() {
        let yaml = r#"
data:
  t: "SELECT range + 1 AS v FROM range(100)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        let m = cols[0]
            .moments
            .as_ref()
            .expect("a numeric column has moments");
        assert_eq!(m.upper_quartile, Some(75.25));
        assert!((m.median - 50.5).abs() < 1e-12, "median of 1 to 100");
    }

    /// The tails and the lower quartile ride the aggregate pass and interpolate as the median does, and a symmetric column has no skew.
    #[test]
    fn the_profile_carries_p5_p25_p95_and_skew() {
        let yaml = r#"
data:
  t: "SELECT range + 1 AS v FROM range(100)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        let m = cols[0]
            .moments
            .as_ref()
            .expect("a numeric column has moments");
        assert_eq!(m.p5, Some(5.95));
        assert_eq!(m.lower_quartile, Some(25.75));
        assert_eq!(m.p95, Some(95.05));
        assert!(m.skew.expect("skew is defined").abs() < 1e-9);
    }

    /// A long right tail reads as positive skew.
    #[test]
    fn a_skewed_column_reports_positive_skew() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES (1), (1), (1), (1), (100)) AS x(v)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        let m = cols[0]
            .moments
            .as_ref()
            .expect("a numeric column has moments");
        assert!(m.skew.expect("skew is defined") > 1.0);
    }

    /// A date column has no moments, but its quartiles are dates DuckDB renders, picked from the values themselves.
    #[test]
    fn a_date_column_carries_its_quartiles_as_dates() {
        let yaml = r#"
data:
  t: "SELECT DATE '2024-01-01' + CAST(range AS INTEGER) AS v FROM range(366)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert!(cols[0].moments.is_none());
        let t = cols[0]
            .temporal
            .as_ref()
            .expect("a date column has quartiles");
        assert_eq!(t.median, "2024-07-01");
        assert_eq!(t.p5, "2024-01-19");
        assert_eq!(t.p25, "2024-04-01");
        assert_eq!(t.p75, "2024-10-01");
        assert_eq!(t.p95, "2024-12-13");
        assert!(cols[0].top.is_none());
    }

    /// A text column states its most frequent value, whole when it contains a
    /// colon, and an all-null one states none.
    #[test]
    fn a_text_column_carries_its_most_frequent_value() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES ('a', 'x:y', NULL::VARCHAR), ('b', 'x:y', NULL), ('b', 'z', NULL)) AS x(v, w, n)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(cols[0].top, Some("b".to_string()));
        assert_eq!(cols[1].top, Some("x:y".to_string()));
        assert_eq!(cols[2].top, None);
        assert!(cols[0].temporal.is_none());
    }

    /// Every scalar column states one of its values as text, skipping nulls,
    /// whatever its type; an all-null column and a nested one state none.
    #[test]
    fn each_column_carries_an_example_value() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES (NULL::VARCHAR, 3.5, DATE '2024-02-03', NULL::INTEGER, [1, 2]), ('kelp', 4.5, DATE '2024-05-06', NULL, [3])) AS x(v, d, day, n, l)"
plot:
  - mark: dot
    data: { from: t }
    x: d
    y: d
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(cols[0].example, Some("kelp".to_string()));
        assert_eq!(cols[1].example, Some("3.5".to_string()));
        assert_eq!(cols[2].example, Some("2024-02-03".to_string()));
        assert_eq!(cols[3].example, None);
        assert_eq!(cols[4].example, None);
    }

    /// Skewness is undefined for a NaN, an infinity or a magnitude past what
    /// DuckDB's accumulator holds, and asking it of one raises an error that
    /// would fail the whole source. The profile survives them, the ordinary
    /// column beside them keeps its moments, and a constant column has no skew.
    #[test]
    fn a_non_finite_column_does_not_fail_the_profile() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES (1.0, 'NaN'::DOUBLE, 'inf'::DOUBLE, 1e120, 7.0), (2.0, 1.0, 1.0, 1.0, 7.0), (3.0, 2.0, 2.0, 2.0, 7.0), (9.0, 3.0, 4.0, 5.0, 7.0)) AS x(v, nan, inf, big, flat)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);
        assert_eq!(cols.len(), 5);
        let v = cols[0].moments.as_ref().expect("v has moments");
        assert!((v.mean - 3.75).abs() < 1e-12);
        assert!((v.median - 2.5).abs() < 1e-12);
        assert!(v.skew.expect("v has skew") > 0.0);
        let flat = cols[4].moments.as_ref().expect("flat has moments");
        assert_eq!(flat.skew, None);
        for c in &cols[1..4] {
            if let Some(m) = &c.moments {
                assert!(m.skew.is_none_or(f64::is_finite), "{}", c.name);
            }
        }
    }

    /// Mixed types, nulls, gating, __bf_ filter: a source with an
    /// int, a float with a null, a varchar, a date, and an internal
    /// `__bf_*` column profiles to typed, gated stats — min/max only for the
    /// numeric/temporal columns, the internal column filtered out.
    #[test]
    fn profiles_mixed_types_nulls_and_gating() {
        let yaml = r#"
data:
  t: "SELECT * FROM (VALUES (1, 1.5, 'a', DATE '2020-01-01', 10), (2, NULL, 'b', DATE '2020-06-01', 20)) AS v(i, f, s, d, __bf_secret)"
plot:
  - mark: dot
    data: { from: t }
    x: i
    y: i
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();

        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].name, "t");
        let cols = profiled_columns(&profiles[0].outcome);
        // The internal __bf_secret is filtered; declaration order otherwise.
        assert_eq!(
            cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["i", "f", "s", "d"],
            "internal __bf_ column filtered, order preserved"
        );
        let ProfileOutcome::Profiled { row_count, .. } = &profiles[0].outcome else {
            unreachable!()
        };
        assert_eq!(*row_count, 2);

        // Integer column: gated, full range.
        let i = &cols[0];
        assert_eq!(i.non_null, 2);
        assert_eq!(i.nulls, 0);
        assert_eq!(i.distinct, 2);
        assert_eq!(i.min.as_deref(), Some("1"));
        assert_eq!(i.max.as_deref(), Some("2"));

        // Float column with one null: gated, one non-null value.
        let f = &cols[1];
        assert_eq!(f.non_null, 1);
        assert_eq!(f.nulls, 1);
        assert!(f.min.is_some() && f.max.is_some(), "numeric bounds present");

        // Varchar column: NOT gated — no min/max.
        let s = &cols[2];
        assert_eq!(s.type_name.to_ascii_uppercase(), "VARCHAR");
        assert_eq!(s.nulls, 0);
        assert_eq!(s.min, None, "varchar min/max gated off");
        assert_eq!(s.max, None);

        // Date column: gated (temporal), DuckDB-rendered bounds.
        let d = &cols[3];
        assert_eq!(d.min.as_deref(), Some("2020-01-01"));
        assert_eq!(d.max.as_deref(), Some("2020-06-01"));

        // The moments, on the same pass. The integer column's two rows are 1
        // and 2, so every figure here is arithmetic done by hand.
        let m = i
            .moments
            .as_ref()
            .expect("an integer column carries moments");
        assert!(
            (m.mean - 1.5).abs() < 1e-12,
            "mean of 1 and 2, got {}",
            m.mean
        );
        assert!(
            (m.median - 1.5).abs() < 1e-12,
            "DuckDB's median interpolates an even count, so 1 and 2 give 1.5 — got {}",
            m.median
        );
        let sd = m.sd.expect("two rows have a sample deviation");
        assert!(
            (sd - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12,
            "sample deviation of 1 and 2 is 1/sqrt(2), got {sd}"
        );
        assert_eq!(m.distinct, 2, "the EXACT distinct count");
        assert!((m.min - 1.0).abs() < 1e-12 && (m.max - 2.0).abs() < 1e-12);
        assert_eq!(
            m.distribution,
            crate::profile::Distribution::Values(vec![(1.0, 1), (2.0, 1)]),
            "two distinct values are under the per-value limit, so the shape is \
             the values themselves"
        );

        // The float column has one non-null row, so the sample deviation is
        // undefined and the band has nothing to print for it.
        let fm = f.moments.as_ref().expect("a double column carries moments");
        assert_eq!(fm.sd, None, "one row has no sample deviation");
        assert_eq!(fm.distinct, 1);
        // And its NULL row draws nothing. This is the cross-column case the
        // ONE distribution statement can get wrong: `i` and `f` are counted
        // together, and `f` alone carries a NULL. A NULL that reached the
        // count would show up here as a second entry — at whatever value the
        // statement had substituted for it — rather than as the one bar the
        // column's one value earns.
        assert_eq!(
            fm.distribution,
            crate::profile::Distribution::Values(vec![(1.5, 1)]),
            "the column's one non-null row is its one bar, and the NULL row              beside it contributes none"
        );

        // Neither a VARCHAR nor a temporal column carries a moment: an average
        // date is a number in a unit nobody asked about.
        assert_eq!(s.moments, None, "a varchar column carries no moments");
        assert_eq!(d.moments, None, "a temporal column carries no moments");
    }

    /// **A column whose two extremes are two DECIMAL shapes still bins.**
    ///
    /// The profile pass interpolates a wide column's `min` and `max` into the
    /// bucket expression. Written bare they are DECIMAL literals shaped by their
    /// own digits, and DuckDB types `max - min` from those two shapes — so a
    /// `min` with sixteen decimal places and a `max` with three integer digits
    /// is a statement DuckDB refuses outright. It is not a wrong answer; the
    /// whole profile pass fails and the file does not open.
    ///
    /// The figures here are California Housing's `avg_rooms` to the digit, the
    /// column that found this: `0.8461538461538461` and `141.9090909090909`.
    /// The generated rows put those two at the ends of a range wide enough to
    /// be over `VALUE_BAR_LIMIT`, which is the branch that interpolates them.
    ///
    /// Watched redden, one mutation: `extent_literals` returning
    /// `(format!("{min:?}"), format!("{max:?}"))` — the bare spelling it
    /// replaced — fails here at "profiling a column with two decimal shapes at
    /// its ends failed: … Casting value \"141.9090909090909\" to type
    /// DECIMAL(18,16) failed".
    #[test]
    fn a_column_whose_extremes_are_two_decimal_shapes_still_bins() {
        let yaml = r#"
data:
  t: "SELECT CASE i WHEN 0 THEN 0.8461538461538461 WHEN 99 THEN 141.9090909090909 \
      ELSE 1.0 + i * 1.4 END AS v FROM range(0, 100) AS r(i)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        assert!(
            matches!(&profiles[0].outcome, ProfileOutcome::Profiled { .. }),
            "profiling a column with two decimal shapes at its ends failed: \
             {:?}",
            profiles[0].outcome
        );
        let cols = profiled_columns(&profiles[0].outcome);
        let v = cols
            .iter()
            .find(|c| c.name == "v")
            .expect("the column")
            .moments
            .as_ref()
            .expect("a numeric column carries moments");
        let crate::profile::Distribution::Bins(bins) = &v.distribution else {
            panic!(
                "this column has more distinct values than the per-value \
                 limit, so it should have taken the binned branch — the one \
                 that interpolates the extremes: {:?}",
                v.distribution
            )
        };
        assert_eq!(
            bins.iter().sum::<u64>(),
            100,
            "every row lands in exactly one bucket"
        );
    }

    /// **Which pairs of extremes take an exact DECIMAL and which fall back to
    /// DOUBLE**, stated as the spellings rather than inferred from a picture.
    ///
    /// Three claims. A pair of plain decimals shares one DECIMAL wide enough
    /// for both, which is what keeps a bucket edge exact. A value lying on a
    /// bucket edge is binned into the bucket exact arithmetic puts it in — the
    /// row the grid baselines draw, (0.87 − 0.4) / (1.81 − 0.4) × 480 = 160,
    /// asked of DuckDB directly rather than through a capture. A non-finite
    /// extreme is quoted, because `inf`, `-inf` and `NaN` are identifiers
    /// unquoted.
    ///
    /// Watched redden, three mutations: `extent_literals` always taking the
    /// DOUBLE branch fails at "the edge row landed in bucket 159" (and
    /// `the_grid_view_light_baseline` and its dark twin by sixteen pixels);
    /// a precision one digit wider than needed fails at the shared-DECIMAL
    /// spelling; dropping the quotes from the DOUBLE branch fails at "a
    /// non-finite extreme is not spelled as a quoted DOUBLE".
    #[test]
    fn bucket_extremes_keep_exact_edges_and_fall_back_to_double() {
        // The edge row, asked of DuckDB with the spelling the profile uses.
        let (lo, hi) = Session::extent_literals(0.4, 1.81);
        let conn = duckdb::Connection::open_in_memory().expect("an in-memory DuckDB");
        let bucket: f64 = conn
            .query_row(
                &format!(
                    "SELECT floor((CAST(0.87 AS DOUBLE) - {lo}) / nullif({hi} - {lo}, 0) * 480)"
                ),
                [],
                |row| row.get(0),
            )
            .expect("the bucket expression binds");
        assert!(
            (bucket - 160.0).abs() < f64::EPSILON,
            "the edge row landed in bucket {bucket}, where exact arithmetic on \
             the edge puts it in 160"
        );

        assert_eq!(
            Session::extent_literals(0.8461538461538461, 141.9090909090909),
            (
                "CAST('0.8461538461538461' AS DECIMAL(19,16))".to_string(),
                "CAST('141.9090909090909' AS DECIMAL(19,16))".to_string(),
            ),
            "two plain decimals do not share one DECIMAL wide enough for both"
        );
        for (value, spelled) in [
            (f64::NAN, "NaN"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            let (lo, _) = Session::extent_literals(value, 1.0);
            assert_eq!(
                lo,
                format!("CAST('{spelled}' AS DOUBLE)"),
                "a non-finite extreme is not spelled as a quoted DOUBLE, so \
                 DuckDB reads it as a column name"
            );
        }
    }

    /// **The distribution takes the binned branch above the per-value limit,
    /// and the bars fold out of it exactly.**
    ///
    /// A hundred rows of a hundred distinct values: over
    /// [`profile::VALUE_BAR_LIMIT`], so the pass counts
    /// [`profile::BIN_RESOLUTION`] buckets, and the band's bars are that
    /// folded to [`profile::DISPLAY_BINS`]. Every count is checked against the
    /// row count the same source reports, so a bucket arithmetic that dropped
    /// or double-counted a row shows up as a sum.
    #[test]
    fn a_wide_column_counts_into_bins_and_the_bars_fold_out_of_them() {
        let yaml = r#"
data:
  t: "SELECT i AS v, i % 7 AS few FROM range(0, 100) AS r(i)"
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let cols = profiled_columns(&profiles[0].outcome);

        let v = cols
            .iter()
            .find(|c| c.name == "v")
            .expect("the wide column")
            .moments
            .as_ref()
            .expect("a numeric column carries moments");
        assert_eq!(v.distinct, 100);
        let crate::profile::Distribution::Bins(bins) = &v.distribution else {
            panic!(
                "100 distinct values is over the per-value limit, so the \
                    shape should be buckets: {:?}",
                v.distribution
            )
        };
        assert_eq!(bins.len(), crate::profile::BIN_RESOLUTION);
        assert_eq!(
            bins.iter().sum::<u64>(),
            100,
            "every row lands in exactly one bucket"
        );
        let bars = v.bars();
        assert_eq!(bars.len(), crate::profile::DISPLAY_BINS, "24 bars");
        let crate::Bars::Binned(counts) = &bars else {
            panic!("the binned branch folds to binned bars")
        };
        assert_eq!(counts.iter().sum::<u64>(), 100, "the fold loses no row");
        // 0..99 laid across 24 equal bins: the first 23 hold four or five and
        // the last holds the maximum too. Stated as the extremes rather than
        // as a list, because the point is that the fold is even.
        assert!(
            counts.iter().all(|n| (4..=5).contains(n)),
            "100 consecutive integers in 24 bins should be four or five deep \
             each, got {counts:?}"
        );

        // …and the narrow column beside it, seven distinct values, takes the
        // other branch — the one a column with as many distinct values as rows
        // does not reach, which on the shell's fixture is `median_income`.
        let few = cols
            .iter()
            .find(|c| c.name == "few")
            .expect("the narrow column")
            .moments
            .as_ref()
            .expect("a numeric column carries moments");
        assert_eq!(few.distinct, 7);
        let crate::profile::Distribution::Values(values) = &few.distribution else {
            panic!(
                "seven distinct values is under the per-value limit: {:?}",
                few.distribution
            )
        };
        assert_eq!(values.len(), 7);
        assert_eq!(
            values.iter().map(|(_, n)| *n).sum::<u64>(),
            100,
            "every row is counted against the value it carries"
        );
        assert_eq!(few.bars().len(), 7, "one bar per distinct value");

        // The rug folds either shape into as many buckets as a cell has
        // pixels, and folds nothing away.
        assert_eq!(v.rug(96).len(), 96);
        assert_eq!(v.rug(96).iter().sum::<u64>(), 100);
        assert_eq!(few.rug(96).iter().sum::<u64>(), 100);
    }

    /// Low-cardinality non-numeric columns report exact distinct counts rather
    /// than HyperLogLog estimates, and stay within [`profile::SCANS_PER_SOURCE`]
    /// even when combined with numeric distributions.
    #[test]
    fn low_cardinality_non_numeric_columns_report_exact_distinct_within_scan_bound() {
        let dir = std::env::temp_dir().join(format!("bf-exact-distinct-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");

        // Mixed table: numeric column beside non-numeric columns at the 1/2
        // and 60/61 boundaries. `v288`/`v289`, `cat_0_0..59`, and
        // `cat_2_0..60` cross those boundaries under `approx_count_distinct`.
        let mixed_path = dir.join("mixed.csv");
        let mut mixed = String::from("reading,pair,constant,at_60,at_61\n");
        for i in 0..61 {
            let pair = if i % 2 == 0 { "v288" } else { "v289" };
            let at_60 = format!("cat_0_{}", i % 60);
            let at_61 = format!("cat_2_{i}");
            mixed.push_str(&format!("{i},{pair},same,{at_60},{at_61}\n"));
        }
        std::fs::write(&mixed_path, mixed).expect("write mixed.csv");

        let mixed_yaml = format!(
            "data:\n  t:\n    file: '{}'\n",
            mixed_path.to_string_lossy().replace('\'', "''")
        );
        let (spec, analysis) = parse_and_analyse(&mixed_yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let (profiles, tally) = session.profile_sources_counting_scans();
        let cols = profiled_columns(&profiles[0].outcome);
        let col = |name: &str| cols.iter().find(|c| c.name == name).expect(name);

        assert_eq!(
            col("pair").distinct,
            2,
            "two-valued VARCHAR must be exact 2"
        );
        assert_eq!(
            col("constant").distinct,
            1,
            "constant VARCHAR must be exact 1"
        );
        assert_eq!(
            col("at_60").distinct,
            60,
            "60-valued VARCHAR must be exact 60"
        );
        assert_eq!(
            col("at_61").distinct,
            61,
            "61-valued VARCHAR must be exact 61"
        );
        let reading = col("reading");
        let moments = reading
            .moments
            .as_ref()
            .expect("numeric column has moments");
        assert_eq!(
            reading.distinct, 61,
            "numeric column distinct must be exact"
        );
        assert_eq!(reading.distinct, moments.distinct);
        assert_eq!(
            tally.scans(),
            Some(crate::profile::SCANS_PER_SOURCE),
            "mixed table stays within SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );
        assert_eq!(
            tally.file_reads(),
            Some(crate::profile::SCANS_PER_SOURCE),
            "mixed table file reads stay within SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );
        assert!(
            tally
                .statements
                .iter()
                .all(|s| !s.sql.contains("MATERIALIZED")),
            "follow-up pass must stream without CTE materialisation: {:#?}",
            tally.statements
        );

        // Non-numeric-only five-row CSV: exercises the re-check branch with no
        // numeric distributions beside it.
        let small_path = dir.join("small.csv");
        std::fs::write(
            &small_path,
            "tier,only_one\nv288,a\nv289,a\nv288,a\nv289,a\nv288,a\n",
        )
        .expect("write small.csv");
        let small_yaml = format!(
            "data:\n  t:\n    file: '{}'\n",
            small_path.to_string_lossy().replace('\'', "''")
        );
        let (spec, analysis) = parse_and_analyse(&small_yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let (profiles, tally) = session.profile_sources_counting_scans();
        let cols = profiled_columns(&profiles[0].outcome);
        let col = |name: &str| cols.iter().find(|c| c.name == name).expect(name);

        assert_eq!(
            col("tier").distinct,
            2,
            "two-valued 5-row CSV must be exact 2"
        );
        assert_eq!(
            col("only_one").distinct,
            1,
            "constant 5-row CSV must be exact 1"
        );
        assert!(
            tally
                .scans()
                .is_some_and(|n| n <= crate::profile::SCANS_PER_SOURCE),
            "small non-numeric CSV scans stay within SCANS_PER_SOURCE: {:#?}",
            tally.statements
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Declaration order + unconsumed: profiles come back in
    /// `data:` order, and a source no mark consumes is profiled just like any
    /// other — the upgrade over the batch-derived approximation, which listed
    /// it empty.
    #[test]
    fn declaration_order_and_unconsumed_source() {
        let yaml = r#"
data:
  used:
    - { a: 1 }
    - { a: 2 }
  unused:
    - { b: 10 }
    - { b: 20 }
    - { b: 30 }
plot:
  - mark: dot
    data: { from: used }
    x: a
    y: a
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();

        assert_eq!(
            profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["used", "unused"],
            "declaration order"
        );
        // The unconsumed source profiles fully (row count + its column).
        let unused = profiled_columns(&profiles[1].outcome);
        assert_eq!(unused.len(), 1);
        assert_eq!(unused[0].name, "b");
        assert_eq!(unused[0].non_null, 3);
        let ProfileOutcome::Profiled { row_count, .. } = &profiles[1].outcome else {
            unreachable!()
        };
        assert_eq!(*row_count, 3);
    }

    /// Attached DB unsupported: a `.duckdb` ATTACH source returns
    /// the Unsupported variant WITHOUT being queried, while a sibling view
    /// profiles normally.
    #[test]
    fn attached_db_is_unsupported() {
        // A real on-disk DuckDB the spec can ATTACH read-only.
        let db_path = temp_fixture_path("attach.duckdb");
        {
            let c = Connection::open(&db_path).expect("create fixture db");
            c.execute_batch("CREATE TABLE tt(a INTEGER); INSERT INTO tt VALUES (1), (2);")
                .expect("seed fixture db");
        }
        let yaml = format!(
            r#"
data:
  base:
    - {{ x: 1 }}
  mydb: {{ file: "{}" }}
plot:
  - mark: dot
    data: {{ from: base }}
    x: x
    y: x
"#,
            db_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        let profiles = session.profile_sources();
        let _ = std::fs::remove_file(&db_path);

        let mydb = profiles
            .iter()
            .find(|p| p.name == "mydb")
            .expect("mydb profiled");
        assert_eq!(
            mydb.outcome,
            ProfileOutcome::Unsupported,
            "attached DB is not profiled"
        );
        let base = profiles
            .iter()
            .find(|p| p.name == "base")
            .expect("base profiled");
        assert!(
            matches!(base.outcome, ProfileOutcome::Profiled { .. }),
            "sibling view still profiles: {:?}",
            base.outcome
        );
    }

    /// Failure isolation: a source whose backing file vanishes
    /// after load returns a Failed variant carrying the reason, while a
    /// sibling inline source profiles normally — the sidebar never blanks.
    #[test]
    fn failing_source_is_isolated() {
        let csv_path = temp_fixture_path("gone.csv");
        std::fs::write(&csv_path, "x\n1\n2\n").expect("write fixture csv");
        let yaml = format!(
            r#"
data:
  gone: {{ file: "{}" }}
  ok:
    - {{ y: 1 }}
plot:
  - mark: dot
    data: {{ from: ok }}
    x: y
    y: y
"#,
            csv_path.display()
        );
        let (spec, analysis) = parse_and_analyse(&yaml);
        // The view binds the CSV at load (auto_detect sniffs the header).
        let session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        // Now the file vanishes: profiling the view must fail gracefully.
        std::fs::remove_file(&csv_path).expect("remove fixture csv");
        let profiles = session.profile_sources();

        let gone = profiles
            .iter()
            .find(|p| p.name == "gone")
            .expect("gone listed");
        match &gone.outcome {
            ProfileOutcome::Failed(reason) => {
                assert!(!reason.is_empty(), "failure carries a reason");
            }
            other => panic!("expected Failed for the vanished source, got {other:?}"),
        }
        let ok = profiles.iter().find(|p| p.name == "ok").expect("ok listed");
        assert!(
            matches!(ok.outcome, ProfileOutcome::Profiled { .. }),
            "the sibling profiles normally: {:?}",
            ok.outcome
        );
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

    // --- update_param filters to marks only ---
    #[test]
    fn update_param_filters_to_marks() {
        // Spec with a param referenced by a mark via filterBy AND an input
        // that also references the param. update_param should only return
        // results for marks, not inputs.
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
vconcat:
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
  - plot:
    - mark: line
      data: { from: t, filterBy: $brush }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Verify the subscriber graph has mark entries for 'brush'.
        let subs = analysis
            .subscriber_graph
            .get("brush")
            .expect("brush should have subscribers");
        assert!(
            subs.len() >= 2,
            "expected at least 2 subscribers for brush, got {}",
            subs.len()
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // update_param should dispatch to mark subscribers only.
        // Both dot and line have data.from, so SimpleLowerer handles them.
        let results = session.update_param("brush", SpecValue::String("test".to_string()));

        // Key assertions:
        // 1. Results are non-empty — the param has mark subscribers.
        assert!(
            !results.is_empty(),
            "expected results for subscribing marks"
        );
        // 2. Each result succeeds — SimpleLowerer handles dot and line with data.from.
        //    The important thing is we got results, proving the subscriber graph was consulted.
        for (idx, result) in &results {
            assert!(
                result.is_ok(),
                "mark {idx} should succeed via SimpleLowerer"
            );
        }
        // 3. Result count matches mark subscribers, not all subscribers.
        assert_eq!(results.len(), 2, "expected exactly 2 mark results");
    }

    // --- Prepared statement cache ---
    #[test]
    fn cache_populated_on_execute() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        assert_eq!(session.cache_len(), 0, "cache should start empty");

        // Execute a hand-crafted query (bypassing emit_query which fails for unimplemented marks).
        let emitted = EmittedQuery {
            sql: "SELECT * FROM t".to_string(),
            bindings: vec![],
            plan_hash: 42,
        };
        let result = session.test_execute_emitted(0, "dot", &emitted);
        assert!(result.is_ok());
        assert_eq!(
            session.cache_len(),
            1,
            "cache should have 1 entry after first execute"
        );

        // Same plan_hash — cache hit (no new entry).
        let emitted2 = EmittedQuery {
            sql: "SELECT * FROM t".to_string(),
            bindings: vec![],
            plan_hash: 42,
        };
        let result2 = session.test_execute_emitted(0, "dot", &emitted2);
        assert!(result2.is_ok());
        assert_eq!(
            session.cache_len(),
            1,
            "cache should still have 1 entry (reused)"
        );

        // Different plan_hash — cache miss (new entry).
        let emitted3 = EmittedQuery {
            sql: "SELECT x FROM t".to_string(),
            bindings: vec![],
            plan_hash: 99,
        };
        let result3 = session.test_execute_emitted(0, "dot", &emitted3);
        assert!(result3.is_ok());
        assert_eq!(
            session.cache_len(),
            2,
            "cache should have 2 entries (new plan_hash)"
        );
    }

    // --- renderer-side SQL cache + duckdb_execute_count ---

    #[test]
    fn sql_cache_skips_duckdb_execute_on_repeat() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        assert_eq!(session.duckdb_execute_count(), 0);
        assert_eq!(session.sql_cache_len(), 0);

        let emitted = EmittedQuery {
            sql: "SELECT * FROM t".to_string(),
            bindings: vec![],
            plan_hash: 1,
        };
        // First call → cache miss → 1 DuckDB execute.
        session.test_execute_emitted(0, "dot", &emitted).unwrap();
        assert_eq!(session.duckdb_execute_count(), 1);
        assert_eq!(session.sql_cache_len(), 1);

        // Second call with same SQL → cache hit → no new execute.
        session.test_execute_emitted(0, "dot", &emitted).unwrap();
        assert_eq!(
            session.duckdb_execute_count(),
            1,
            "duckdb_execute_count must not increment on cache hit"
        );
        assert_eq!(session.sql_cache_len(), 1);
    }

    // --- the hover read's batch does not outlive the read ---

    /// **The hover's own query keeps no batch alive once it has been read.**
    ///
    /// The row-count assertions elsewhere say the read hands back one row.
    /// They say nothing about *lifetime*: a session that filed the batch away
    /// on the way past would return the same one row and go on holding every
    /// row DuckDB materialised, which is the client-side copy this seam exists
    /// to reject.
    ///
    /// So this holds a weak reference to the first column of the batch the
    /// read produced, drops the read's own handle, and asks whether some other
    /// owner remains. An Arrow `ArrayRef` is an `Arc`, so the answer is exact
    /// rather than inferred: a live upgrade means a second owner exists,
    /// wherever it is.
    ///
    /// The SQL is the string `Session::nearest_row` itself builds —
    /// `Session::step_rows_sql` wrapped by `nearest::nearest_row_sql` —
    /// executed through `Session::execute_uncached`, which is where
    /// `nearest_row` obtains its batch. What it hands on from there is a
    /// `nearest::NearestRead`, whose width
    /// `the_reads_result_type_is_exactly_its_two_declared_fields_wide` pins, so
    /// between the two there is no route by which a batch reaches a caller.
    #[test]
    fn the_hover_query_keeps_no_batch_alive_once_it_has_been_read() {
        use std::sync::Arc;

        let yaml = r"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
";
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .expect("the fixture loads")
            .session;

        let probe = nearest::NearestProbe {
            x: nearest::NearestAxis {
                column: "x".to_string(),
                at: 1.0,
                per_pixel: 0.1,
            },
            y: nearest::NearestAxis {
                column: "y".to_string(),
                at: 10.0,
                per_pixel: 1.0,
            },
            read: vec!["x".to_string(), "y".to_string()],
            radius: 40.0,
        };

        // The read runs and finds something, so the batch below is a batch a
        // real hover produced rather than an empty result nothing could retain.
        let read = session.nearest_row(0, &probe).expect("the read runs");
        assert_eq!(read.rows, 1, "the read found {} rows", read.rows);

        // The same audience `nearest_row` reads at, so this is the string the
        // read runs rather than a neighbouring one.
        let rows_sql = session
            .step_rows_sql(0, RowsAudience::Plot)
            .expect("the step emits rows");
        let sql = nearest::nearest_row_sql(&rows_sql, &probe).expect("the probe is expressible");
        let witness = {
            let batches = session.execute_uncached(&sql).expect("the query runs");
            let batch = batches
                .iter()
                .find(|b| b.num_rows() > 0)
                .expect("the query returned a row");
            assert!(batch.num_columns() > 0, "the query projected no columns");
            Arc::downgrade(batch.column(0))
        };

        assert!(
            witness.upgrade().is_none(),
            "the batch the hover's query produced is still owned by something \
             after the read returned — a stream of pointer positions is \
             accumulating row data inside the session"
        );
    }

    #[test]
    fn sql_cache_lru_eviction() {
        // Property: cache eviction is LRU, not FIFO/random/MRU.
        // Strategy:
        //   1. Insert k0..k31 (cache full at 32, oldest = k0).
        //   2. Touch k0 again — cache hit, no execute, k0 moves to MRU.
        //   3. Insert k32 — cache miss, evicts oldest. Under LRU this is k1
        //      (not k0, which we just touched). Under FIFO it would be k0.
        //   4. Re-execute k0 → must be a cache hit (no execute increment).
        //   5. Re-execute k1 → must be a cache miss (execute increment).
        // Counters at the end:
        //   - 32 inserts (k0..k31) → 32 executes
        //   - touching k0 → 0 executes (cache hit)
        //   - inserting k32 → 1 execute → 33
        //   - re-executing k0 → 0 executes (still cached) → 33
        //   - re-executing k1 → 1 execute (was evicted) → 34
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
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let make = |i: usize| EmittedQuery {
            sql: format!("SELECT * FROM t WHERE x < {i} OR x >= {i}"),
            bindings: vec![],
            plan_hash: 100 + i as u64,
        };

        // Step 1: fill the cache to capacity.
        for i in 0..32 {
            session.test_execute_emitted(0, "dot", &make(i)).unwrap();
        }
        assert_eq!(session.sql_cache_len(), 32);
        assert_eq!(session.duckdb_execute_count(), 32);

        // Step 2: touch k0 — cache hit, must NOT increment execute count.
        session.test_execute_emitted(0, "dot", &make(0)).unwrap();
        assert_eq!(
            session.duckdb_execute_count(),
            32,
            "touching k0 must be a cache hit"
        );

        // Step 3: insert k32 — under LRU this evicts k1 (now the oldest),
        // not k0 (which we just touched).
        session.test_execute_emitted(0, "dot", &make(32)).unwrap();
        assert_eq!(session.sql_cache_len(), 32, "cache stays at cap");
        assert_eq!(session.duckdb_execute_count(), 33);

        // Step 4: re-execute k0 — under LRU it must still be cached.
        // A FIFO/random/MRU policy would have evicted k0 here and this
        // assertion would fail.
        session.test_execute_emitted(0, "dot", &make(0)).unwrap();
        assert_eq!(
            session.duckdb_execute_count(),
            33,
            "k0 was MRU after step 2 — must still be in cache (LRU semantics)"
        );

        // Step 5: re-execute k1 — must be evicted (it was the oldest after
        // k0 was touched in step 2). This locks in the LRU choice: k1 is
        // gone, not k0.
        session.test_execute_emitted(0, "dot", &make(1)).unwrap();
        assert_eq!(
            session.duckdb_execute_count(),
            34,
            "k1 must have been evicted under LRU when k32 was inserted"
        );
    }

    #[test]
    fn propagate_param_with_unchanged_sql_hits_cache() {
        // Property: propagate_param re-dispatches subscribers via the SQL
        // execute path. When the param's value does NOT affect the emitted
        // SQL string, the second propagate_param call hits the cache and
        // skips DuckDB.
        //
        // Setup: a selection param "brush" subscribed by a dot mark via
        // filterBy. The brush *value* lands in param_state but does NOT
        // appear in the emitted SQL (selection params are routed through
        // selection_state predicates, not inlined). selection_state is
        // empty for the contributor, so emit_query produces byte-identical
        // SQL across propagate_param calls regardless of the brush value.
        //
        // This honours the cache-warmth rule — "param mutation that
        // does not change SQL keeps the cache warm" — without requiring
        // bandwidth-as-runtime-param wiring, which stays deferred until param
        // effects are routed in two tiers (data-shape vs render-only).
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // First propagate — cache miss, DuckDB executes once.
        let r1 = session.propagate_param("brush", SpecValue::Integer(1));
        assert_eq!(r1.len(), 1, "subscriber should be dispatched");
        assert!(r1[0].1.is_ok(), "first execute must succeed: {:?}", r1[0].1);
        let baseline = session.duckdb_execute_count();
        assert!(
            baseline >= 1,
            "first call must trigger at least one execute"
        );

        // Second propagate — different value but selection_state unchanged,
        // so the emitted SQL is byte-identical → cache hit, no new execute.
        let r2 = session.propagate_param("brush", SpecValue::Integer(2));
        assert_eq!(r2.len(), 1);
        assert!(
            r2[0].1.is_ok(),
            "second execute must succeed: {:?}",
            r2[0].1
        );
        assert_eq!(
            session.duckdb_execute_count(),
            baseline,
            "propagate_param with byte-identical SQL must hit the SQL cache \
             and skip DuckDB execute"
        );

        // param_state still updated regardless of cache outcome.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(2)),
            "param_state must reflect the latest propagate_param value"
        );
    }

    /// Robustly read a numeric column as f64 across DuckDB's integer/float
    /// return types (tests).
    fn column_as_f64_vec(batches: &[RecordBatch], name: &str) -> Vec<f64> {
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

    /// THE FIXTURE: the HexbinLowerer's pixel-space cube-round SQL
    /// executed against DuckDB, proven against a HAND-COMPUTED fixture.
    ///
    /// Plot 160×150 ⇒ area 100×100 (margins 60×50); data extents [0,100]² ⇒
    /// data units == pixels. binWidth 20 ⇒ hex size = 20/√3, horizontal centre
    /// spacing = 20. By hand (pointy-top, size = 20/√3):
    ///   (0,0)→hex(0,0) centre (0,0);  (100,0)→hex(5,0) centre (100,0);
    ///   (0,100)→hex(-3,6) centre (0, 9·size≈103.923);
    ///   (100,100)→hex(2,6) centre (100, 103.923);
    ///   (20,0)×2 → hex(1,0) centre (20,0), count 2.
    /// The BOUNDARY point (10,0) sits EXACTLY between hex(0,0) and hex(1,0)
    /// (qf = 0.5). DuckDB's `round()` is round-HALF-TO-EVEN (banker's), so
    /// 0.5→0 and it deterministically joins hex(0,0) — the tie-break is
    /// well-defined either way (the two centres are equidistant), pinned here.
    /// So hex(0,0) has count 2.
    /// dx = binWidth/2 = 10 (data units); dy = size ≈ 11.547. Row order is
    /// x-centre then y-centre (determinism).
    #[test]
    fn hexbin_cube_round_fixture_executes() {
        let yaml = r#"
data:
  pts:
    - { x: 0, y: 0 }
    - { x: 100, y: 0 }
    - { x: 0, y: 100 }
    - { x: 100, y: 100 }
    - { x: 20, y: 0 }
    - { x: 20, y: 0 }
    - { x: 10, y: 0 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { count: }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("hexbin executes");

        let xs = column_as_f64_vec(&batches, "x");
        let ys = column_as_f64_vec(&batches, "y");
        let counts = column_as_f64_vec(&batches, "__bf_count");
        let dxs = column_as_f64_vec(&batches, "__bf_hex_dx");
        let dys = column_as_f64_vec(&batches, "__bf_hex_dy");

        let size = 20.0 / 1.732_050_807_568_877_2_f64;
        let cy_edge = size * 9.0; // ≈ 103.923
        let expected: Vec<(f64, f64, f64)> = vec![
            (0.0, 0.0, 2.0), // (0,0) + boundary (10,0) via banker's rounding
            (0.0, cy_edge, 1.0),
            (20.0, 0.0, 2.0),
            (100.0, 0.0, 1.0),
            (100.0, cy_edge, 1.0),
        ];
        assert_eq!(xs.len(), expected.len(), "5 distinct hex bins");
        for (i, (ex, ey, ec)) in expected.iter().enumerate() {
            assert!((xs[i] - ex).abs() < 1e-6, "row {i} x: {} != {ex}", xs[i]);
            assert!((ys[i] - ey).abs() < 1e-6, "row {i} y: {} != {ey}", ys[i]);
            assert!(
                (counts[i] - ec).abs() < 1e-9,
                "row {i} count: {} != {ec}",
                counts[i]
            );
        }
        // Total occupancy == input rows.
        assert!((counts.iter().sum::<f64>() - 7.0).abs() < 1e-9);
        // Constant in-band hex half-extents (data units).
        for d in &dxs {
            assert!((d - 10.0).abs() < 1e-6, "dx == binWidth/2 == 10, got {d}");
        }
        for d in &dys {
            assert!((d - size).abs() < 1e-6, "dy == size, got {d}");
        }
    }

    /// double-render byte-equality (the #42 determinism class) — the
    /// hexbin SQL orders its emitted centres, so two executions match exactly.
    #[test]
    fn hexbin_double_render_deterministic() {
        let yaml = r#"
data:
  pts:
    - { x: 1, y: 2 }
    - { x: 3, y: 5 }
    - { x: 4, y: 1 }
    - { x: 2, y: 4 }
    - { x: 5, y: 3 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { count: }
    binWidth: 15
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let a = session.execute_mark(0).expect("first");
        let b = session.execute_mark(0).expect("second");
        assert_eq!(column_as_f64_vec(&a, "x"), column_as_f64_vec(&b, "x"));
        assert_eq!(column_as_f64_vec(&a, "y"), column_as_f64_vec(&b, "y"));
        assert_eq!(
            column_as_f64_vec(&a, "__bf_count"),
            column_as_f64_vec(&b, "__bf_count")
        );
    }

    /// a `fill: {avg: col}` hexbin aggregates the column per hex,
    /// aliased to the source column so the renderer's numeric-fill path reads it.
    #[test]
    fn hexbin_avg_executes() {
        // Two points in the same hex (near origin) with values 10 and 20 ⇒ avg
        // 15; one far point (its own hex) with value 100.
        let yaml = r#"
data:
  pts:
    - { x: 0, y: 0, v: 10 }
    - { x: 1, y: 0, v: 20 }
    - { x: 100, y: 100, v: 100 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { avg: v }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("hexbin avg executes");
        let avgs = column_as_f64_vec(&batches, "v");
        assert!(
            avgs.iter().any(|a| (a - 15.0).abs() < 1e-9),
            "avg 15 hex: {avgs:?}"
        );
        assert!(
            avgs.iter().any(|a| (a - 100.0).abs() < 1e-9),
            "avg 100 hex: {avgs:?}"
        );
        // No count column when the fill is an avg aggregate.
        assert!(batches[0].schema().index_of("__bf_count").is_err());
    }

    /// a self-aggregating `cell` with `fill: {count:}` GROUP BYs the
    /// two categorical axes and counts per (x, y) pair, executed against DuckDB.
    #[test]
    fn self_aggregating_count_cell_executes() {
        let yaml = r#"
data:
  events:
    - { xg: a, yg: p }
    - { xg: a, yg: p }
    - { xg: a, yg: q }
    - { xg: b, yg: p }
plot:
  - mark: cell
    data: { from: events }
    x: xg
    y: yg
    fill: { count: }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session
            .execute_mark(0)
            .expect("self-aggregating cell executes");
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total_rows, 3, "three distinct (x, y) cells");
        let mut counts = column_as_f64_vec(&batches, "__bf_count");
        counts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(counts, vec![1.0, 1.0, 2.0], "(a,p)=2, others 1");
        assert!((counts.iter().sum::<f64>() - 4.0).abs() < 1e-9);
    }

    /// A DEGENERATE x axis (every point shares an x value) bins to
    /// real centres at the constant x — a vertical line of hexes — instead of a
    /// NULL centre that the renderer skips (blank mark). Before the fix,
    /// `nullif(span,0)` made px NULL and cube-round coupled q/r so BOTH centres
    /// went NULL even though y varied.
    #[test]
    fn f3_hexbin_constant_x_axis_still_bins() {
        let yaml = r#"
data:
  pts:
    - { x: 5, y: 0 }
    - { x: 5, y: 20 }
    - { x: 5, y: 40 }
    - { x: 5, y: 60 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { count: }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session
            .execute_mark(0)
            .expect("degenerate-x hexbin executes");
        let xs = column_as_f64_vec(&batches, "x");
        let ys = column_as_f64_vec(&batches, "y");
        let counts = column_as_f64_vec(&batches, "__bf_count");
        assert!(
            !xs.is_empty(),
            "degenerate x must still emit hexes, not a blank mark"
        );
        // Every centre collapses to the constant x (non-NULL); y still varies.
        assert!(
            xs.iter().all(|x| (x - 5.0).abs() < 1e-9),
            "x centres == constant 5: {xs:?}"
        );
        assert!(
            ys.iter().all(|y| y.is_finite()),
            "y centres are real, not NULL: {ys:?}"
        );
        assert!(
            (counts.iter().sum::<f64>() - 4.0).abs() < 1e-9,
            "all 4 rows binned"
        );
    }

    /// A SINGLE-ROW source (both axes degenerate) bins to one hex at
    /// the plot midpoint mapping — one real centre, not NULL.
    #[test]
    fn f3_hexbin_single_row_still_bins() {
        let yaml = r#"
data:
  pts:
    - { x: 5, y: 7 }
plot:
  - mark: hexbin
    data: { from: pts }
    x: x
    y: y
    fill: { count: }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("single-row hexbin executes");
        let xs = column_as_f64_vec(&batches, "x");
        let ys = column_as_f64_vec(&batches, "y");
        let counts = column_as_f64_vec(&batches, "__bf_count");
        assert_eq!(xs.len(), 1, "one hex for one row");
        assert!(
            (xs[0] - 5.0).abs() < 1e-9 && (ys[0] - 7.0).abs() < 1e-9,
            "centre at the point"
        );
        assert!((counts[0] - 1.0).abs() < 1e-9, "count 1");
    }

    /// A hexbin honours `data: { filter }` — filtered-out rows are
    /// excluded from BOTH the aggregated counts and the binning extent. Two of
    /// five points fail `y > 10`; they must not appear as a hex near their (0, *)
    /// location, and the total count is 3, not 5.
    #[test]
    fn f4_hexbin_data_filter_excludes_rows() {
        let yaml = r#"
data:
  pts:
    - { x: 0, y: 0 }
    - { x: 0, y: 5 }
    - { x: 50, y: 50 }
    - { x: 50, y: 50 }
    - { x: 100, y: 100 }
plot:
  - mark: hexbin
    data: { from: pts, filter: "y > 10" }
    x: x
    y: y
    fill: { count: }
    binWidth: 20
width: 160
height: 150
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("filtered hexbin executes");
        let xs = column_as_f64_vec(&batches, "x");
        let counts = column_as_f64_vec(&batches, "__bf_count");
        assert!(
            (counts.iter().sum::<f64>() - 3.0).abs() < 1e-9,
            "only the 3 rows passing y > 10 are counted, got {:?}",
            counts.iter().sum::<f64>()
        );
        // The filtered-out (0, *) rows leave no hex behind: the extent is [50,100],
        // so every centre sits well away from x = 0.
        assert!(
            xs.iter().all(|x| *x >= 40.0),
            "no hex from the filtered (0,*) rows: {xs:?}"
        );
    }

    /// A self-aggregating cell honours `data: { filter }` — filtered
    /// rows are excluded from the grouped counts.
    #[test]
    fn f4_self_aggregating_cell_data_filter_excludes_rows() {
        let yaml = r#"
data:
  events:
    - { xg: a, yg: p, v: 1 }
    - { xg: a, yg: p, v: 5 }
    - { xg: a, yg: p, v: 8 }
    - { xg: b, yg: q, v: 1 }
plot:
  - mark: cell
    data: { from: events, filter: "v > 2" }
    x: xg
    y: yg
    fill: { count: }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let batches = session.execute_mark(0).expect("filtered cell executes");
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        let counts = column_as_f64_vec(&batches, "__bf_count");
        assert_eq!(
            total_rows, 1,
            "only (a,p) survives v > 2 — (b,q) is fully filtered"
        );
        assert_eq!(counts, vec![2.0], "(a,p) counts the two rows with v > 2");
    }

    /// THE PROBE: a scalar param bound to a positional channel
    /// changes the mark's batch output when the param changes. This previously
    /// returned byte-identical output (in fact no `y`/`k` column at all).
    #[test]
    fn propagate_param_changes_channel_batch() {
        let yaml = r#"
params:
  k: 3
data:
  t:
    - { x: 1 }
    - { x: 2 }
    - { x: 3 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: $k
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial execution uses the default k = 3.
        let before = session.execute_all();
        let batch_before = before[0].as_ref().expect("dot executes");
        assert_eq!(
            column_as_f64_vec(batch_before, "k"),
            vec![3.0, 3.0, 3.0],
            "the $k channel column reflects the default param value"
        );

        // Change the param — the subscribing mark re-executes with the new value.
        let results = session.propagate_param("k", SpecValue::Integer(20));
        assert_eq!(
            results.len(),
            1,
            "the $k-channel mark must be re-dispatched"
        );
        let batch_after = results[0].1.as_ref().expect("re-execute succeeds");
        assert_eq!(
            column_as_f64_vec(batch_after, "k"),
            vec![20.0, 20.0, 20.0],
            "the channel column now reflects the new param value — reactive"
        );
    }

    /// propagate_param on a `data.filter` param
    /// re-filters the row set — the param reaches the WHERE clause.
    #[test]
    fn propagate_param_filter_changes_rows() {
        let yaml = r#"
params:
  k: 0
data:
  t:
    - { x: 1 }
    - { x: 2 }
    - { x: 3 }
    - { x: 4 }
plot:
  - mark: dot
    data: { from: t, filter: "x > $k" }
    x: x
    y: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let before = session.execute_all();
        let rows_before: usize = before[0]
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert_eq!(rows_before, 4, "k=0: all four rows pass x > 0");

        let results = session.propagate_param("k", SpecValue::Integer(2));
        assert_eq!(results.len(), 1, "the filter mark must be re-dispatched");
        let rows_after: usize = results[0]
            .1
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert_eq!(
            rows_after, 2,
            "k=2: only x=3,4 pass x > 2 — the filter tightened"
        );
    }

    /// a data-shape param change (new WHERE value)
    /// misses the cache and re-executes DuckDB — the plan_hash fold keys the
    /// caches on the inlined value, so no stale batch is returned.
    #[test]
    fn data_shape_param_reexecutes() {
        let yaml = r#"
params:
  k: 0
data:
  t:
    - { x: 1 }
    - { x: 2 }
    - { x: 3 }
    - { x: 4 }
plot:
  - mark: dot
    data: { from: t, filter: "x > $k" }
    x: x
    y: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let _ = session.execute_all();
        let _ = session.propagate_param("k", SpecValue::Integer(2));
        let count_after_first = session.duckdb_execute_count();

        let results = session.propagate_param("k", SpecValue::Integer(3));
        assert!(
            session.duckdb_execute_count() > count_after_first,
            "a data-shape param change must miss the cache and re-execute DuckDB"
        );
        let rows: usize = results[0]
            .1
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert_eq!(
            rows, 1,
            "k=3: only x=4 passes x > 3 — fresh (not stale) batch"
        );
    }

    /// the shipped example spec is reactive — raising
    /// the threshold param re-executes the query and drops points.
    #[test]
    fn example_param_threshold_is_reactive() {
        let yaml = include_str!("../../../examples/param-threshold.yaml");
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let before = session.execute_all();
        let rows_before: usize = before[0]
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();

        let results = session.propagate_param("threshold", SpecValue::Integer(6));
        let rows_after: usize = results[0]
            .1
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.num_rows())
            .sum();
        assert!(
            rows_after < rows_before,
            "raising the threshold must drop points: {rows_before} -> {rows_after}"
        );
    }

    /// Review regression: interpolation makes each distinct inlined
    /// param value a distinct plan_hash, so a dragged param (the feature's whole
    /// point) must not grow the plan-stability cache without bound.
    #[test]
    fn pefr_plan_cache_bounded_under_param_sweep() {
        let yaml = r#"
params:
  k: 0
data:
  t:
    - { x: 1 }
    - { x: 50 }
    - { x: 150 }
plot:
  - mark: dot
    data: { from: t, filter: "x > $k" }
    x: x
    y: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let _ = session.execute_all();
        for k in 0..200i64 {
            let _ = session.propagate_param("k", SpecValue::Integer(k));
        }
        assert!(
            session.cache_len() <= 64,
            "plan cache must stay bounded under a 200-value param sweep; got {}",
            session.cache_len()
        );
    }

    /// Review regression (#1): a FRACTIONAL param on a positional
    /// channel must produce a DOUBLE column, not DECIMAL — a bare `3.5 AS "k"`
    /// types DECIMAL in DuckDB, and the param is a float. The projection CASTs
    /// to DOUBLE.
    #[test]
    fn pefr_float_param_channel_is_double_typed() {
        use duckdb::arrow::datatypes::DataType;
        let yaml = "params:\n  k: 0\ndata:\n  t:\n    - { x: 1 }\n    - { x: 2 }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: $k\n";
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let results = session.propagate_param("k", SpecValue::Float(3.5));
        let batches = results[0].1.as_ref().unwrap();
        let col = batches[0]
            .column_by_name("k")
            .expect("param column must be projected");
        assert_eq!(
            col.data_type(),
            &DataType::Float64,
            "fractional param channel must be DOUBLE-typed, got {:?}",
            col.data_type()
        );
    }

    /// **A `DECIMAL` column reaches the renderer as Arrow `Decimal128`** — a
    /// SQL step that multiplies by a literal, and `examples/geo.yaml`'s fill,
    /// an inline column of decimal literals.
    ///
    /// brightfield-render's f64 readers each carry a `Decimal128` arm, pinned
    /// there against the column's `DOUBLE` twin. This is the other half: a cast
    /// to `DOUBLE` added on the engine side would leave those arms unreached,
    /// and every picture test built on a `DECIMAL` column green over readers
    /// that no longer read one. It fails here first.
    #[test]
    fn a_decimal_column_reaches_the_renderer_as_decimal128() {
        use duckdb::arrow::datatypes::DataType;
        let step = "data:\n  steps:\n    query: |\n      SELECT i * 10.0 AS y FROM range(4) AS t(i)\nplot:\n  - mark: dot\n    data: { from: steps }\n    x: y\n    y: y\n";
        let geo = include_str!("../../../examples/geo.yaml");
        for (name, yaml, col) in [
            ("a SQL step", step, "y"),
            ("examples/geo.yaml", geo, "rate"),
        ] {
            let (spec, analysis) = parse_and_analyse(yaml);
            let engine = Engine::new();
            let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
            let results = session.execute_all();
            let batches = results[0].as_ref().expect("the mark executes");
            let ty = batches[0]
                .column_by_name(col)
                .expect("the column is projected")
                .data_type();
            assert!(
                matches!(ty, DataType::Decimal128(..)),
                "{name}'s `{col}` must reach the renderer as Decimal128, got {ty:?}"
            );
        }
    }

    /// Review regression (#3): navigation (pan/zoom via update_extent)
    /// must interpolate param channels too — otherwise `$k` reaches DuckDB as an
    /// unbound placeholder and the mark fails on every pan/zoom.
    #[test]
    fn pefr_navigation_preserves_param_channel() {
        let yaml = "params:\n  k: 5\ndata:\n  t:\n    - { x: 1 }\n    - { x: 2 }\n    - { x: 3 }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: $k\n";
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;
        let results = session.update_extent(Some(("x", 1.5, 3.5)), None);
        assert!(
            results[0].1.is_ok(),
            "navigation with a positional param channel must not fail: {:?}",
            results[0].1
        );
        let batches = results[0].1.as_ref().unwrap();
        assert!(
            batches.iter().any(|b| b.column_by_name("k").is_some()),
            "the param column must survive navigation"
        );
    }

    // --- QueryFailed with mark_index and mark_kind ---
    #[test]
    fn query_failed_with_mark_context() {
        let yaml = r#"
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Hand-craft an EmittedQuery with invalid SQL.
        let emitted = EmittedQuery {
            sql: "SELECT * FROM nonexistent_table_xyz".to_string(),
            bindings: vec![],
            plan_hash: 999,
        };
        let result = session.test_execute_emitted(0, "dot", &emitted);
        assert!(result.is_err());
        match result.unwrap_err() {
            EngineError::QueryFailed {
                mark_index,
                mark_kind,
                sql,
                cause: _,
            } => {
                assert_eq!(mark_index, 0);
                assert_eq!(mark_kind, "dot");
                assert!(sql.contains("nonexistent_table_xyz"));
            }
            other => panic!("expected QueryFailed, got: {other:?}"),
        }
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

    // --- mixed partial failure via test helper ---
    #[test]
    fn execute_all_mixed_results() {
        // Two marks: one succeeds via SimpleLowerer, one fails (unsupported).
        // This demonstrates Session can produce mixed Ok+Err in the same session.
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
  - mark: voronoi
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Mark 0 succeeds via SimpleLowerer (dot with data.from).
        let ok_result = session.execute_mark(0);
        assert!(ok_result.is_ok(), "mark 0 should succeed via SimpleLowerer");
        assert!(!ok_result.unwrap().is_empty());

        // Mark 1 fails via execute_mark (voronoi is unsupported).
        let err_result = session.execute_mark(1);
        assert!(err_result.is_err(), "mark 1 should fail (unsupported)");
        assert!(matches!(
            err_result.unwrap_err(),
            EngineError::EmitFailed { .. }
        ));
    }

    // --- (nav): update_extent with navigation filter ---
    #[test]
    fn update_extent_produces_filtered_sql() {
        // Spec with inline data and a mark — we test that the emitted SQL
        // contains a BETWEEN-style predicate for the filtered column.
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
    - { x: 4, y: 40 }
    - { x: 5, y: 50 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // update_extent should attempt to emit with the navigation filter.
        // SimpleLowerer handles dot with data.from, so the query succeeds.
        let results = session.update_extent(Some(("x", 2.0, 4.0)), None);

        // There should be exactly 1 mark result (the dot).
        assert_eq!(results.len(), 1, "expected 1 mark result");
        // Dot with data.from succeeds via SimpleLowerer + navigation filter pass.
        let (idx, result) = &results[0];
        assert_eq!(*idx, 0);
        assert!(result.is_ok(), "dot mark should succeed via SimpleLowerer");
    }

    #[test]
    fn update_extent_emits_between_clause() {
        // Direct test: emit a query with the navigation filter pass and
        // verify the SQL contains the expected BETWEEN-style predicates.
        use brightfield_sql::navigation_filter_pass::NavigationFilterPass;
        use brightfield_sql::passes::Pass;

        let pass = NavigationFilterPass::from_extents(Some(("x", 2.0, 4.0)), None);

        // Build a simple plan and apply the pass.
        use brightfield_sql::ir::QueryPlan;
        let plan = QueryPlan::Source {
            table: "t".to_string(),
        };
        let filtered = pass.apply(plan);

        // Render to SQL and check for the filter.
        let mut bindings = Vec::new();
        let sql = brightfield_sql::render::render_query(&filtered, &mut bindings);
        assert!(
            sql.contains("\"x\" >= 2") && sql.contains("\"x\" <= 4"),
            "SQL should contain BETWEEN predicates for x, got: {sql}"
        );
    }

    #[test]
    fn update_extent_both_axes() {
        use brightfield_sql::navigation_filter_pass::NavigationFilterPass;
        use brightfield_sql::passes::Pass;

        let pass = NavigationFilterPass::from_extents(
            Some(("ts", 1000.0, 2000.0)),
            Some(("price", 50.0, 150.0)),
        );

        let plan = brightfield_sql::ir::QueryPlan::Source {
            table: "data".to_string(),
        };
        let filtered = pass.apply(plan);

        let mut bindings = Vec::new();
        let sql = brightfield_sql::render::render_query(&filtered, &mut bindings);
        assert!(
            sql.contains("\"ts\""),
            "SQL should filter on ts column, got: {sql}"
        );
        assert!(
            sql.contains("\"price\""),
            "SQL should filter on price column, got: {sql}"
        );
    }

    #[test]
    fn update_extent_none_is_no_filter() {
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
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // With None/None, should behave like execute_all (no filter).
        let results = session.update_extent(None, None);
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn cache_returns_arrow_batches() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let emitted = EmittedQuery {
            sql: "SELECT x, y FROM t".to_string(),
            bindings: vec![],
            plan_hash: 100,
        };
        let batches = session.test_execute_emitted(0, "dot", &emitted).unwrap();
        assert!(!batches.is_empty(), "expected record batches");
        // Verify we got actual data.
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(total_rows, 2, "expected 2 rows from inline data");
    }

    // --- param_state + current_params ---

    #[test]
    fn param_state_initialised_from_defaults() {
        let yaml = r#"
params:
  threshold: 50
  label: hello
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let session = engine.load_spec(spec, analysis, None).unwrap().session;

        let params = session.current_params();
        assert_eq!(params.len(), 2, "should have 2 params from defaults");
        assert_eq!(
            params.get("threshold"),
            Some(&SpecValue::Integer(50)),
            "threshold should be 50"
        );
        assert_eq!(
            params.get("label"),
            Some(&SpecValue::String("hello".to_string())),
            "label should be 'hello'"
        );
    }

    #[test]
    fn param_state_empty_when_no_params() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let session = engine.load_spec(spec, analysis, None).unwrap().session;

        assert!(
            session.current_params().is_empty(),
            "no params should mean empty state"
        );
    }

    // --- propagate_param dispatches to subscribers ---

    #[test]
    fn propagate_param_dispatches_to_subscriber_mark() {
        // Mark subscribes to "brush" via filterBy — this makes the mark
        // appear in the subscriber graph for "brush".
        // filterBy requires a selection param (not a value param).
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Verify the subscriber graph actually links the mark to "brush".
        let subs = analysis
            .subscriber_graph
            .get("brush")
            .expect("brush should have subscribers");
        assert!(
            !subs.is_empty(),
            "dot mark should subscribe to brush via filterBy"
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("brush", SpecValue::Integer(42));

        // The mark should be dispatched — results should be non-empty.
        // The mark will fail (no SimpleLowerer on main) or succeed, but
        // the dispatch happened — the results vector has an entry.
        assert!(!results.is_empty(), "subscriber mark should be dispatched");
        assert_eq!(results.len(), 1, "exactly one mark should be dispatched");

        // param_state updated regardless of result.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(42))
        );
    }

    #[test]
    fn propagate_param_updates_state_and_dispatches() {
        // Mark subscribes to "brush" via filterBy (selection param).
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial state — selection params are NOT in param_state.
        assert!(session.current_params().get("brush").is_none());

        // Propagate — mark should be dispatched, state updated.
        let results = session.propagate_param("brush", SpecValue::Integer(75));
        assert!(!results.is_empty(), "subscriber mark should be dispatched");

        // State should be updated.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(75))
        );
    }

    // --- unsubscribed param returns empty ---

    #[test]
    fn unsubscribed_param_returns_empty() {
        let yaml = r#"
params:
  orphan: 0
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // "orphan" has no subscribers (no mark references it).
        let results = session.propagate_param("orphan", SpecValue::Integer(99));
        assert!(
            results.is_empty(),
            "unsubscribed param should return empty results"
        );

        // But param_state should be updated.
        assert_eq!(
            session.current_params().get("orphan"),
            Some(&SpecValue::Integer(99))
        );
    }

    // --- partial failure ---

    #[test]
    fn partial_failure_mixed_ok_err() {
        // Two marks subscribe to "brush" via filterBy. Dot is supported by
        // SimpleLowerer (Ok), voronoi is not (Err). Each mark is dispatched
        // independently — voronoi's failure must not prevent dot from succeeding.
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
  - mark: voronoi
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Verify both marks subscribe.
        let subs = analysis
            .subscriber_graph
            .get("brush")
            .expect("brush subscribers");
        assert!(subs.len() >= 2, "both marks should subscribe to brush");

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("brush", SpecValue::Integer(42));

        // Both marks dispatched — independent of each other's success/failure.
        assert_eq!(
            results.len(),
            2,
            "both subscriber marks should be dispatched"
        );

        // Count successes and failures.
        let ok_count = results.iter().filter(|(_, r)| r.is_ok()).count();
        let err_count = results.iter().filter(|(_, r)| r.is_err()).count();
        assert_eq!(ok_count, 1, "dot should succeed via SimpleLowerer");
        assert_eq!(err_count, 1, "voronoi should fail (UnsupportedMark)");

        // The successful mark should have returned data (2 rows from inline source).
        let (_, ok_result) = results.iter().find(|(_, r)| r.is_ok()).unwrap();
        let batches = ok_result.as_ref().unwrap();
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(
            total_rows, 2,
            "dot mark should return 2 rows from inline data"
        );

        // param_state updated regardless of mixed results.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(42)),
            "param_state should reflect update regardless of execution results"
        );
    }

    // --- unknown param permissive ---

    #[test]
    fn unknown_param_permissive() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // No params declared at all. Propagate an arbitrary param.
        let results =
            session.propagate_param("invented_param", SpecValue::String("hello".to_string()));
        assert!(results.is_empty(), "unknown param should return empty");
        assert_eq!(
            session.current_params().get("invented_param"),
            Some(&SpecValue::String("hello".to_string())),
            "param_state should contain the dynamically injected param"
        );
    }

    // --- execute_mark uses param_state ---

    #[test]
    fn execute_mark_passes_param_state() {
        // Verify that after propagate_param updates param_state, the state
        // is accessible and consistent. The actual param injection into SQL
        // depends on SimpleLowerer — here we verify the state
        // plumbing: propagate_param updates param_state, and current_params()
        // reflects the update for downstream consumers.
        let yaml = r#"
params:
  threshold: 50
  mode: auto
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial state has both params.
        assert_eq!(session.current_params().len(), 2);

        // Update one param.
        session.propagate_param("threshold", SpecValue::Integer(75));

        // Both params visible in state — threshold updated, mode unchanged.
        let params = session.current_params();
        assert_eq!(params.get("threshold"), Some(&SpecValue::Integer(75)));
        assert_eq!(
            params.get("mode"),
            Some(&SpecValue::String("auto".to_string()))
        );

        // Update the other param.
        session.propagate_param("mode", SpecValue::String("manual".to_string()));

        let params = session.current_params();
        assert_eq!(params.get("threshold"), Some(&SpecValue::Integer(75)));
        assert_eq!(
            params.get("mode"),
            Some(&SpecValue::String("manual".to_string()))
        );
    }

    // --- end-to-end integration ---

    #[test]
    fn end_to_end_param_propagation() {
        // Full pipeline: parse spec with params, load, propagate, verify state.
        // The actual SQL param injection requires SimpleLowerer;
        // this test verifies the coordinator's state management end-to-end.
        let yaml = r#"
params:
  filter_val: 1
  label: initial
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse failed");
        let analysis = analyse_spec(&parsed.spec).expect("analysis failed");

        let engine = Engine::new();
        let load = engine
            .load_spec(parsed.spec, analysis, None)
            .expect("load failed");
        let mut session = load.session;

        // Verify initial param state.
        assert_eq!(
            session.current_params().get("filter_val"),
            Some(&SpecValue::Integer(1))
        );
        assert_eq!(
            session.current_params().get("label"),
            Some(&SpecValue::String("initial".to_string()))
        );

        // Propagate param change — filter_val.
        let results = session.propagate_param("filter_val", SpecValue::Integer(2));
        // No mark subscribers for this param (dot doesn't reference $filter_val).
        assert!(results.is_empty(), "no subscribers for filter_val");
        assert_eq!(
            session.current_params().get("filter_val"),
            Some(&SpecValue::Integer(2))
        );

        // Propagate param change — label.
        let results = session.propagate_param("label", SpecValue::String("updated".to_string()));
        assert!(results.is_empty(), "no subscribers for label");
        assert_eq!(
            session.current_params().get("label"),
            Some(&SpecValue::String("updated".to_string()))
        );

        // Add a dynamic param.
        let results = session.propagate_param("dynamic", SpecValue::Float(2.5));
        assert!(results.is_empty(), "no subscribers for dynamic param");
        assert_eq!(
            session.current_params().get("dynamic"),
            Some(&SpecValue::Float(2.5))
        );

        // Final state should have all 3 params.
        assert_eq!(session.current_params().len(), 3);
    }

    #[test]
    fn selection_params_excluded_from_initial_state() {
        // Selection params should not appear in initial param_state.
        let yaml = r#"
params:
  threshold: 50
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let session = engine.load_spec(spec, analysis, None).unwrap().session;

        let params = session.current_params();
        assert_eq!(params.len(), 1, "only scalar params in initial state");
        assert!(
            params.contains_key("threshold"),
            "threshold should be present"
        );
        assert!(
            !params.contains_key("brush"),
            "selection param should be excluded"
        );
    }

    // ===========================================================================
    // Reactive parameters: chained walk + slider widget
    // ===========================================================================

    /// propagate_param walks topological_descendants and dispatches
    /// subscribing marks at every level against full param_state AND the active
    /// selection_state. Selection passthrough is verified end-to-end: with a
    /// brush predicate of "1 = 0" pre-populated in selection_state by a
    /// contributor in a different parent plot, both m_A (subscribing to $A)
    /// and m_B (subscribing to $B, descendant of A in the DAG) must produce
    /// Ok results with zero rows — the brush WHERE-clause is threaded through
    /// to emit_query at every level.
    #[test]
    fn propagate_param_chained_walk() {
        // Chained DAG A → B (via menu input that filterBy $A and writes $B).
        // m_A and m_B both filterBy $brush AND subscribe to $A / $B
        // respectively via the opacity ParamRef channel. The marks live in
        // a different parent plot than the brush contributor so cfs2
        // self-exclusion does not fire — the brush predicate filters them.
        let yaml = r#"
params:
  A: { select: intersect }
  B: { select: intersect }
  brush: { select: intersect }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
hconcat:
  - input: menu
    filterBy: $A
    as: $B
    from: t
    column: x
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
      opacity: $A
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
      opacity: $B
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity: DAG edge A → B exists.
        assert!(
            analysis
                .dependency_edges
                .iter()
                .any(|e| e.from == "A" && e.to == "B"),
            "expected DAG edge A → B from menu input; got {:?}",
            analysis.dependency_edges
        );
        // Sanity: subscriber graph routes A and B to the right marks.
        let a_subs = analysis
            .subscriber_graph
            .get("A")
            .expect("A in subscriber_graph");
        assert!(
            a_subs.iter().any(|p| p.0.contains("mark[dot]")),
            "A should have a mark subscriber via opacity; got {:?}",
            a_subs
        );
        let b_subs = analysis
            .subscriber_graph
            .get("B")
            .expect("B in subscriber_graph");
        assert!(
            b_subs.iter().any(|p| p.0.contains("mark[dot]")),
            "B should have a mark subscriber via opacity; got {:?}",
            b_subs
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Pre-populate selection_state with a brush predicate of "1 = 0"
        // (filters all rows). Contributor is the menu input's path — a
        // DIFFERENT parent plot than where the marks live, so
        // self-exclusion does not strip the predicate.
        let contributor = ComponentPath("root/hconcat[0]".to_string());
        let _ =
            session.propagate_selection("brush", contributor, Predicate::Expr("1 = 0".to_string()));

        // Now propagate A. Walk should reach both A and B levels, and
        // dispatch m_A at A's level and m_B at B's level. Both emit_query
        // calls receive the same selections_ref with brush.
        let results = session.propagate_param("A", SpecValue::Integer(1));

        assert_eq!(
            results.len(),
            2,
            "chained walk must dispatch both m_A (level A) and m_B (level B); got {:?}",
            results
                .iter()
                .map(|(idx, r)| (*idx, r.is_ok()))
                .collect::<Vec<_>>()
        );

        // Both marks should be Ok (dot lowerer is supported).
        for (idx, result) in &results {
            assert!(
                result.is_ok(),
                "mark {idx} should succeed via SimpleLowerer; got {result:?}"
            );
        }

        // Selection passthrough invariant: brush predicate "1 = 0" filters
        // all rows out at BOTH levels. If selections_ref were dropped at
        // level B, m_B would return 2 rows.
        for (idx, result) in &results {
            let batches = result.as_ref().unwrap();
            let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
            assert_eq!(
                total_rows, 0,
                "mark {idx} must have brush predicate threaded — \
                 expected 0 rows, got {total_rows}. Selection passthrough broken."
            );
        }

        // Selection state retained — the walk is read-only over selection_state.
        let state = session.current_selections();
        assert!(
            state.contains_key("brush"),
            "brush must remain in selection_state after propagate_param"
        );
    }

    /// per-walk dedup is first-level-wins. A mark whose query
    /// references both $A and $B (where A → B in the DAG) appears in
    /// subscriber_graph for both A and B. The walk must dispatch it at A's
    /// level (the topologically-earliest level in the walk where it
    /// appears) and skip it at B's level. Asserted via index ordering in
    /// the result vec — last-level-wins would also produce at-most-once
    /// but with a different ordering.
    #[test]
    fn propagate_param_first_level_wins_dedup() {
        // Chained DAG A → B. Two marks:
        //   m_AB: subscribes to BOTH $A and $B (via opacity: $A AND fill: $B)
        //   m_B:  subscribes only to $B (via opacity: $B)
        //
        // After propagate_param("A", v):
        //   Level "A": subscriber_graph[A] = [m_AB]. Dispatch m_AB.
        //   Level "B": subscriber_graph[B] = [m_AB, m_B]. m_AB is already
        //              dispatched — skip via first-level-wins dedup. Dispatch m_B.
        // Result vec ordering: [m_AB at level A, m_B at level B]. Ordering is
        // the falsifiable property — last-level-wins would produce the same
        // count but with m_AB after m_B (since m_AB would dispatch at B's
        // level after m_B).
        let yaml = r#"
params:
  A: { select: intersect }
  B: { select: intersect }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
hconcat:
  - input: menu
    filterBy: $A
    as: $B
    from: t
    column: x
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      opacity: $A
      fill: $B
    - mark: dot
      data: { from: t }
      x: x
      y: y
      opacity: $B
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity: m_AB is in subscriber_graph for BOTH A and B; m_B is only
        // in subscriber_graph for B.
        let a_subs = analysis.subscriber_graph.get("A").unwrap();
        let b_subs = analysis.subscriber_graph.get("B").unwrap();
        assert!(
            a_subs
                .iter()
                .any(|p| p.0.ends_with("mark[dot]") && !p.0.contains("plot[1]")),
            "subscriber_graph[A] should contain at least one mark; got {:?}",
            a_subs
        );
        assert!(
            b_subs.len() >= 2,
            "subscriber_graph[B] should contain at least 2 marks (m_AB and m_B); got {:?}",
            b_subs
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("A", SpecValue::Integer(1));

        // First-level-wins property (a): exactly 2 entries — m_AB once + m_B.
        assert_eq!(
            results.len(),
            2,
            "first-level-wins dedup must yield 2 results (m_AB once + m_B); got {results:?}"
        );

        // Mark indices: in depth-first order, m_AB is index 0, m_B is index 1
        // (both dot marks, m_AB is first inside the plot).
        let mark_ab = 0usize;
        let mark_b = 1usize;

        // Both marks dispatched.
        let result_indices: Vec<usize> = results.iter().map(|(i, _)| *i).collect();
        assert!(
            result_indices.contains(&mark_ab),
            "m_AB (index {mark_ab}) must appear in results; got {result_indices:?}"
        );
        assert!(
            result_indices.contains(&mark_b),
            "m_B (index {mark_b}) must appear in results; got {result_indices:?}"
        );

        // First-level-wins property (b): m_AB precedes m_B in the result vec
        // (m_AB dispatched at A's level, m_B at B's level). Last-level-wins
        // would produce the reverse ordering since m_AB would be skipped at
        // A's level and dispatched at B's level after m_B.
        let pos_ab = result_indices.iter().position(|&i| i == mark_ab).unwrap();
        let pos_b = result_indices.iter().position(|&i| i == mark_b).unwrap();
        assert!(
            pos_ab < pos_b,
            "m_AB must precede m_B (first-level-wins → m_AB at level A); got order {result_indices:?}"
        );
    }

    /// descendants-only scope. Marks subscribing only to non-
    /// descendant params (DAG siblings of the propagated root, or unrelated
    /// params) must NOT be re-executed.
    #[test]
    fn propagate_param_descendants_only() {
        // DAG: parent P → A, parent P → C (A and C are siblings in the DAG).
        // Marks: m_A subscribes to $A; m_C subscribes to $C.
        // Propagate A: only m_A should dispatch — m_C is a non-descendant.
        let yaml = r#"
params:
  P: { select: intersect }
  A: { select: intersect }
  C: { select: intersect }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
hconcat:
  - input: menu      # creates P → A
    filterBy: $P
    as: $A
    from: t
    column: x
  - input: menu      # creates P → C
    filterBy: $P
    as: $C
    from: t
    column: x
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      opacity: $A
    - mark: dot
      data: { from: t }
      x: x
      y: y
      opacity: $C
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity: P → A and P → C both exist; A → C does NOT.
        let edges = &analysis.dependency_edges;
        assert!(edges.iter().any(|e| e.from == "P" && e.to == "A"));
        assert!(edges.iter().any(|e| e.from == "P" && e.to == "C"));
        assert!(
            !edges.iter().any(|e| e.from == "A" && e.to == "C"),
            "A and C must be DAG siblings (no edge between them)"
        );

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("A", SpecValue::Integer(1));

        // Only m_A (mark index 0 in depth-first order) should dispatch.
        // m_C (mark index 1) is a non-descendant of A.
        assert_eq!(
            results.len(),
            1,
            "only m_A should dispatch — m_C is a non-descendant; got {results:?}"
        );
        assert_eq!(
            results[0].0, 0,
            "expected mark index 0 (m_A), got {}",
            results[0].0
        );
    }

    /// propagating to a param with no subscribers and no
    /// descendants returns an empty result vec, but param_state is updated.
    #[test]
    fn propagate_param_unsubscribed_leaf() {
        let yaml = r#"
params:
  orphan: 0
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("orphan", SpecValue::Integer(99));
        assert!(
            results.is_empty(),
            "unsubscribed leaf with no descendants must return empty; got {results:?}"
        );
        assert_eq!(
            session.current_params().get("orphan"),
            Some(&SpecValue::Integer(99)),
            "param_state must reflect the new value regardless of dispatch outcome"
        );
    }

    /// partial failure — strengthens the v2 case by naming the
    /// EngineError discriminant, the lowerer registration scheme, and the
    /// param_state assertion. Two marks subscribe to $brush via the same
    /// edge (data.filterBy): one dot (registered lowerer → Ok) and one voronoi
    /// (no registered lowerer → Err with EmitFailed { cause: UnsupportedMark }).
    /// The walk continues across mixed Ok/Err and updates param_state.
    #[test]
    fn propagate_param_partial_failure() {
        let yaml = r#"
params:
  brush: { select: intersect }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
  - mark: voronoi
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_param("brush", SpecValue::Integer(7));

        // (a) results.len() == 2 — both marks dispatched.
        assert_eq!(
            results.len(),
            2,
            "both marks must be dispatched; got {results:?}"
        );

        // (b) dot mark Ok with non-empty batches; (c) voronoi mark Err with the
        // EmitFailed { cause: UnsupportedMark } discriminant.
        let dot_idx = 0usize;
        let voronoi_idx = 1usize;
        let dot_result = results
            .iter()
            .find(|(i, _)| *i == dot_idx)
            .expect("dot at index 0 in results");
        let voronoi_result = results
            .iter()
            .find(|(i, _)| *i == voronoi_idx)
            .expect("voronoi at index 1 in results");

        let dot_batches = dot_result
            .1
            .as_ref()
            .expect("dot mark must be Ok via SimpleLowerer");
        let dot_rows: usize = dot_batches.iter().map(|b| b.num_rows()).sum();
        assert_eq!(
            dot_rows, 2,
            "dot must return 2 rows from inline data (no contributor → no filter); got {dot_rows}"
        );

        match &voronoi_result.1 {
            Err(EngineError::EmitFailed { cause }) => {
                let msg = format!("{cause:?}");
                assert!(
                    msg.contains("Unsupported"),
                    "voronoi Err cause must indicate UnsupportedMark; got {msg}"
                );
            }
            other => panic!(
                "voronoi must produce Err(EngineError::EmitFailed {{ cause: UnsupportedMark }}); got {other:?}"
            ),
        }

        // (d) param_state updated regardless of mixed Ok/Err.
        assert_eq!(
            session.current_params().get("brush"),
            Some(&SpecValue::Integer(7)),
            "param_state must reflect the new value regardless of dispatch outcome"
        );
    }

    /// case-iii deferral guard. The walk reads param_state for
    /// every level but writes param_state only for the explicitly named
    /// root. Downstream params keep their initial values. Locks down
    /// Decision 2's deferral as a behavioural property — a future
    /// implementer who silently extends the walk to derive downstream
    /// param values from query results would break this test.
    #[test]
    fn propagate_param_does_not_mutate_downstream_params() {
        // Chained DAG A → B. Initial param_state has both A and B set.
        // After propagate_param("A", new_a), B should remain at its
        // initial value (the walk MUST NOT compute a new value for B from
        // the dispatched B-subscribers' query results — that's case iii).
        //
        // Note: A and B are scalar-typed here (not selections) so they
        // appear in initial param_state. Selection params are excluded
        // from param_state entirely, which would muddy the assertion.
        let yaml = r#"
params:
  A: 100
  B: 200
data:
  t:
    - { x: 1, y: 10 }
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial state.
        assert_eq!(
            session.current_params().get("A"),
            Some(&SpecValue::Integer(100))
        );
        assert_eq!(
            session.current_params().get("B"),
            Some(&SpecValue::Integer(200))
        );

        // Propagate A with a new value. No subscribers to dispatch (no
        // marks in this minimal spec) — but the walk still iterates the
        // descendants of A in topological_descendants(analysis, "A").
        let _ = session.propagate_param("A", SpecValue::Integer(999));

        // (a) A reflects new value.
        assert_eq!(
            session.current_params().get("A"),
            Some(&SpecValue::Integer(999)),
            "A must reflect propagated value"
        );
        // (b) B unchanged — case-iii deferral holds.
        assert_eq!(
            session.current_params().get("B"),
            Some(&SpecValue::Integer(200)),
            "B must NOT be mutated by the walk — case-iii deferral guard"
        );
    }

    // ===========================================================================
    // Cross-filtered selections: runtime coordinator
    // ===========================================================================

    /// selection_state is empty at load and gains an entry on first
    /// propagate_selection.
    #[test]
    fn selection_state_initial_empty() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Initial selection_state is empty.
        assert!(
            session.current_selections().is_empty(),
            "selection_state should be empty at load"
        );

        // First propagate_selection populates the entry.
        let contrib = ComponentPath("root/plot[0]".to_string());
        let pred = Predicate::Expr("x > 1".to_string());
        let _ = session.propagate_selection("brush", contrib.clone(), pred.clone());

        let state = session.current_selections();
        let contribs = state.get("brush").expect("brush entry should exist");
        assert_eq!(contribs.len(), 1, "exactly one contributor stored");
        assert_eq!(contribs[0].0, contrib);
        assert_eq!(contribs[0].1, pred);
    }

    /// propagate_selection dispatches to all subscriber marks.
    /// Two plots both filterBy $brush; result vec has one Ok per subscriber.
    #[test]
    fn propagate_selection_dispatches_to_subscribers() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
vconcat:
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
  - plot:
    - mark: line
      data: { from: t, filterBy: $brush }
      x: x
      y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity: both marks are subscribers of $brush.
        let subs = analysis
            .selection_subscribers
            .get("brush")
            .expect("brush should have selection subscribers");
        assert_eq!(subs.len(), 2, "both marks should subscribe to $brush");

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Brush from a separate plot path so the subscribers are not self-excluded.
        let contributor = ComponentPath("root/plot[99]".to_string());
        let pred = Predicate::Expr("x > 1".to_string());
        let results = session.propagate_selection("brush", contributor, pred);

        assert_eq!(results.len(), 2, "two subscriber marks dispatched");
        for (idx, r) in &results {
            assert!(r.is_ok(), "subscriber mark {idx} should succeed: {r:?}");
            let batches = r.as_ref().unwrap();
            let total: usize = batches.iter().map(|b| b.num_rows()).sum();
            assert_eq!(total, 2, "predicate x > 1 should keep 2 of 3 rows");
        }
    }

    /// a second propagate_selection from the same contributor
    /// replaces the prior predicate. A different contributor accumulates.
    #[test]
    fn same_contributor_replaces_predicate() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let contrib_a = ComponentPath("root/plot[0]".to_string());
        let contrib_b = ComponentPath("root/plot[1]".to_string());

        let _ = session.propagate_selection(
            "brush",
            contrib_a.clone(),
            Predicate::Expr("x > 1".to_string()),
        );
        let _ = session.propagate_selection(
            "brush",
            contrib_a.clone(),
            Predicate::Expr("x < 100".to_string()),
        );
        // Same contributor twice → still exactly one entry.
        let state = session.current_selections();
        let entries = state.get("brush").unwrap();
        assert_eq!(
            entries.len(),
            1,
            "same-contributor calls must replace, not append"
        );
        assert_eq!(entries[0].1, Predicate::Expr("x < 100".to_string()));

        // Different contributor → accumulates.
        let _ = session.propagate_selection(
            "brush",
            contrib_b.clone(),
            Predicate::Expr("y > 5".to_string()),
        );
        let entries = session.current_selections().get("brush").unwrap();
        assert_eq!(entries.len(), 2, "different contributors accumulate");
    }

    /// parent-plot self-exclusion. A mark in plot[0] is the
    /// contributor; a different mark in plot[0] subscribes; its own
    /// predicate is excluded from its own filter when the selection
    /// resolution is crossfilter. A subscriber in plot[1] receives the
    /// predicate.
    #[test]
    fn parent_plot_self_exclusion() {
        // crossfilter resolution drops predicates whose contributor source
        // matches the subscriber's self_source. We verify by emitting
        // the SQL for each subscriber and checking whether the predicate
        // text appears.
        let yaml = r#"
params:
  brush:
    select: crossfilter
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
vconcat:
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
  - plot:
    - mark: line
      data: { from: t, filterBy: $brush }
      x: x
      y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // The two plots are vconcat items 0 and 1, so their marks are at
        // root/vconcat[0]/plot[0]/mark[dot] and root/vconcat[1]/plot[0]/mark[line];
        // their stable plot-node identities are root/vconcat[0] and
        // root/vconcat[1]. We brush from the first plot (root/vconcat[0]); only
        // its own mark is self-excluded.
        let contributor = ComponentPath("root/vconcat[0]".to_string());
        let pred_text = "x > 99999".to_string(); // distinctive marker in SQL
        let _ =
            session.propagate_selection("brush", contributor, Predicate::Expr(pred_text.clone()));

        // Re-emit each mark's SQL with the live selection_state and inspect.
        let selections = session.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = Some(&selections);

        let emitted_idx_0 =
            emit_query(&session.spec, 0, None, selections_ref).expect("emit mark 0");
        let emitted_idx_1 =
            emit_query(&session.spec, 1, None, selections_ref).expect("emit mark 1");

        // Mark 0 lives at root/vconcat[0]/plot[0]/mark[dot] — its plot-node path
        // is root/vconcat[0], same as the contributor → self-excluded.
        assert!(
            !emitted_idx_0.sql.contains(&pred_text),
            "mark 0 (same plot node as contributor) must be self-excluded; got SQL: {}",
            emitted_idx_0.sql
        );
        // Mark 1 lives at root/vconcat[1]/plot[0]/mark[line] — different
        // plot node → predicate must be present.
        assert!(
            emitted_idx_1.sql.contains(&pred_text),
            "mark 1 (different parent plot) must receive the predicate; got SQL: {}",
            emitted_idx_1.sql
        );
    }

    /// resolution strategies threaded through emit_query
    /// (intersect → AND, union → OR, single → last predicate). Verified
    /// by inspecting the rendered SQL.
    #[test]
    fn resolution_strategies_runtime() {
        // Intersect: AND of contributors.
        let yaml_intersect = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        // Union: OR of contributors.
        let yaml_union = r#"
params:
  brush:
    select: union
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        // Single: only the last contributor's predicate.
        let yaml_single = r#"
params:
  brush:
    select: single
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;

        for (yaml, expected_marker, unwanted_marker) in [
            (yaml_intersect, " AND ", " OR "),
            (yaml_union, " OR ", " AND "),
            (yaml_single, "y_marker", "x_marker"),
        ] {
            let (spec, analysis) = parse_and_analyse(yaml);
            let engine = Engine::new();
            let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

            // Two contributors, distinctive markers in their predicates.
            let _ = session.propagate_selection(
                "brush",
                ComponentPath("root/plot[100]".to_string()),
                Predicate::Expr("x_marker = 1".to_string()),
            );
            let _ = session.propagate_selection(
                "brush",
                ComponentPath("root/plot[101]".to_string()),
                Predicate::Expr("y_marker = 2".to_string()),
            );

            let selections = session.selection_predicates_for_emit();
            let emitted = emit_query(&session.spec, 0, None, Some(&selections)).unwrap();

            assert!(
                emitted.sql.contains(expected_marker),
                "expected `{expected_marker}` in SQL for resolution test; got: {}",
                emitted.sql
            );
            // Single takes only the last predicate so the first marker must
            // be absent. Intersect/Union retain both markers; the unwanted
            // here is the *connective* of the other strategy.
            if expected_marker == "y_marker" {
                assert!(
                    !emitted.sql.contains(unwanted_marker),
                    "single resolution must drop earlier predicate; got: {}",
                    emitted.sql
                );
            } else {
                assert!(
                    !emitted.sql.contains(unwanted_marker),
                    "must not contain other resolution's connective; got: {}",
                    emitted.sql
                );
            }
        }
    }

    /// cfs review-fix: `select: single` resolves the MOST RECENT
    /// contribution. When an existing source re-contributes, its new predicate
    /// must become "last" — regressed before the fix because propagate_selection
    /// updated the predicate in the source's original slot, so an earlier
    /// source's re-contribution stayed behind a later source and `.last()`
    /// returned the stale one.
    #[test]
    fn cfs_single_recontribution_becomes_most_recent() {
        let yaml = r#"
params:
  brush:
    select: single
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let source_a = ComponentPath("root/plot[100]".to_string());
        let source_b = ComponentPath("root/plot[101]".to_string());

        // A contributes, then B (B is now "most recent"), then A re-contributes
        // a NEW predicate — A must now be the most recent.
        let _ = session.propagate_selection(
            "brush",
            source_a.clone(),
            Predicate::Expr("a_old = 1".to_string()),
        );
        let _ = session.propagate_selection(
            "brush",
            source_b.clone(),
            Predicate::Expr("b_marker = 2".to_string()),
        );
        let _ = session.propagate_selection(
            "brush",
            source_a.clone(),
            Predicate::Expr("a_new = 3".to_string()),
        );

        let selections = session.selection_predicates_for_emit();
        let emitted = emit_query(&session.spec, 0, None, Some(&selections)).unwrap();

        assert!(
            emitted.sql.contains("a_new"),
            "single must resolve A's re-contribution as most recent; got: {}",
            emitted.sql
        );
        assert!(
            !emitted.sql.contains("b_marker") && !emitted.sql.contains("a_old"),
            "single must drop the superseded predicates (b_marker, a_old); got: {}",
            emitted.sql
        );
    }

    /// an unsubscribed selection (no entry in
    /// analysis.selection_subscribers) updates state but dispatches
    /// nothing.
    #[test]
    fn unsubscribed_selection_silent() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_selection(
            "ghost",
            ComponentPath("root/plot[0]".to_string()),
            Predicate::Expr("x > 0".to_string()),
        );

        assert!(
            results.is_empty(),
            "unsubscribed selection: no marks dispatched"
        );
        // selection_state nonetheless updated.
        assert!(
            session.current_selections().contains_key("ghost"),
            "selection_state should still record the contribution"
        );
    }

    /// partial failure. Two subscribers — one supported (dot)
    /// and one unsupported (voronoi). One Ok + one Err; selection_state
    /// updated regardless. Mirrors the v2 partial-failure case.
    #[test]
    fn partial_failure() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
  - mark: voronoi
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);

        // Sanity check: both marks subscribe.
        let subs = analysis
            .selection_subscribers
            .get("brush")
            .expect("brush subscribers");
        assert!(subs.len() >= 2, "both marks should subscribe to brush");

        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        let results = session.propagate_selection(
            "brush",
            ComponentPath("root/plot[99]".to_string()),
            Predicate::Expr("x > 0".to_string()),
        );

        assert_eq!(results.len(), 2, "both subscribers dispatched");
        let ok_count = results.iter().filter(|(_, r)| r.is_ok()).count();
        let err_count = results.iter().filter(|(_, r)| r.is_err()).count();
        assert_eq!(ok_count, 1, "dot succeeds via SimpleLowerer");
        assert_eq!(err_count, 1, "voronoi fails (UnsupportedMark)");

        // selection_state updated regardless of partial failure.
        assert!(session.current_selections().contains_key("brush"));
    }

    /// emit_query consumes both param_values and
    /// selection_predicates. With a non-empty selection_predicates slice
    /// the resulting SQL contains a WHERE clause derived from the
    /// predicate — not "WHERE TRUE".
    #[test]
    fn emit_query_threads_param_and_selection() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        let (spec, _analysis) = parse_and_analyse(yaml);

        // No selection state → no Filter wrapping → no WHERE clause.
        let no_sel = emit_query(&spec, 0, None, None).unwrap();
        assert!(
            !no_sel.sql.to_uppercase().contains("WHERE"),
            "without selection predicates, SQL should not contain WHERE: {}",
            no_sel.sql
        );

        // With a selection predicate, the SQL must contain the predicate text.
        let predicates: Vec<SelectionPredicate> = vec![(
            "brush".to_string(),
            vec![(
                "root/plot[100]".to_string(),
                Predicate::Expr("x = 42".to_string()),
            )],
        )];
        let with_sel = emit_query(&spec, 0, None, Some(&predicates)).unwrap();
        assert!(
            with_sel.sql.to_uppercase().contains("WHERE"),
            "with selection predicate, SQL must contain WHERE: {}",
            with_sel.sql
        );
        assert!(
            with_sel.sql.contains("x = 42"),
            "predicate text must appear in SQL: {}",
            with_sel.sql
        );
    }

    /// End-to-end against vendored crossfilter.yaml. Loads the
    /// spec, propagates a selection, and verifies subscribers get filtered
    /// rows via the full pipeline (parse → analyse → load → propagate
    /// → emit_query consumes selection → DuckDB returns batches).
    #[test]
    fn crossfilter_yaml_end_to_end() {
        // Use an inline crossfilter-style spec rather than the vendored
        // YAML directly: the vendor file uses parquet/csv files that
        // require an actual filesystem path. The structural shape is
        // what the AC verifies — multiple plots subscribing to a shared
        // crossfilter selection, brushed from one plot path, observable
        // row-count reduction in another.
        let yaml = r#"
params:
  brush:
    select: crossfilter
data:
  flights:
    - { delay: 5, distance: 100, time: 6 }
    - { delay: 10, distance: 200, time: 8 }
    - { delay: 15, distance: 300, time: 10 }
    - { delay: 20, distance: 400, time: 12 }
    - { delay: 25, distance: 500, time: 14 }
hconcat:
  - plot:
      - mark: dot
        data: { from: flights, filterBy: $brush }
        x: distance
        y: delay
  - plot:
      - mark: dot
        data: { from: flights, filterBy: $brush }
        x: time
        y: delay
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Baseline: unfiltered execution returns all 5 rows.
        let baseline = session.execute_all();
        let baseline_rows: usize = baseline
            .iter()
            .filter_map(|r| r.as_ref().ok())
            .flat_map(|batches| batches.iter().map(|b| b.num_rows()))
            .sum();
        assert_eq!(baseline_rows, 10, "baseline: 5 rows × 2 marks = 10");

        // Brush originates in the first plot (plot-node path root/hconcat[0])
        // — picks rows where distance is 100..=300 (3 of 5).
        let contributor = ComponentPath("root/hconcat[0]".to_string());
        let predicate = Predicate::Expr("distance >= 100 AND distance <= 300".to_string());
        let results = session.propagate_selection("brush", contributor, predicate);

        // The contributing plot's mark is self-excluded (crossfilter), so
        // its result is dispatched but the predicate does not apply to it.
        // The other plot's mark applies the predicate → 3 rows.
        let other_plot_result = results
            .iter()
            .find(|(idx, _)| *idx == 1)
            .expect("subscriber mark at index 1 must be dispatched");
        let batches = other_plot_result
            .1
            .as_ref()
            .expect("subscriber must succeed");
        let rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert!(
            rows < 5,
            "non-contributor subscriber must reflect predicate (got {rows} rows)"
        );
        assert_eq!(rows, 3, "predicate distance in 100..=300 keeps 3 rows");
    }

    // ===========================================================================
    // Cross-filtered selections: interactor variants
    // ===========================================================================

    /// clear_selection removes the named contributor from
    /// selection_state[name] and re-executes every subscriber. The result
    /// shape mirrors propagate_selection.
    #[test]
    fn clear_selection_removes_contributor() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // Populate the selection from two distinct contributor paths so the
        // remove-one assertion is non-trivial.
        let contrib_a = ComponentPath("root/plot[0]".to_string());
        let contrib_b = ComponentPath("root/plot[1]".to_string());
        let _ = session.propagate_selection(
            "brush",
            contrib_a.clone(),
            Predicate::Expr("x >= 1".to_string()),
        );
        let _ = session.propagate_selection(
            "brush",
            contrib_b.clone(),
            Predicate::Expr("x <= 2".to_string()),
        );
        assert_eq!(
            session
                .current_selections()
                .get("brush")
                .map(|v| v.len())
                .unwrap_or(0),
            2,
            "two contributors before clear"
        );

        // (a) clear contributor A.
        let results = session.clear_selection("brush", contrib_a.clone());

        // (c) post-condition: only contributor B remains.
        let remaining = session
            .current_selections()
            .get("brush")
            .expect("brush entry should still exist after clearing one of two");
        assert_eq!(remaining.len(), 1, "exactly one contributor left");
        assert_eq!(remaining[0].0, contrib_b, "contributor B remains");

        // (d) one subscriber re-executed with at least one RecordBatch.
        assert_eq!(results.len(), 1, "one subscriber dispatched");
        let (_idx, result) = &results[0];
        let batches = result.as_ref().expect("subscriber must succeed");
        assert!(
            !batches.is_empty(),
            "subscriber re-execution must yield at least one batch"
        );
    }

    /// clear_selection on an unknown selection name OR a known
    /// name with an unknown contributor is a silent no-op — empty result vec,
    /// selection_state untouched, no panic.
    #[test]
    fn clear_selection_unsubscribed_silent() {
        let yaml = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // (a) Unknown selection name on an empty session.
        let results =
            session.clear_selection("does_not_exist", ComponentPath("root/plot[0]".to_string()));
        assert!(results.is_empty(), "unknown name → empty result vec");
        assert!(
            session.current_selections().is_empty(),
            "selection_state still empty"
        );

        // Populate one selection with one known contributor.
        let known_contrib = ComponentPath("root/plot[0]".to_string());
        let _ = session.propagate_selection(
            "brush",
            known_contrib.clone(),
            Predicate::Expr("x = 1".to_string()),
        );
        let snapshot: Vec<(ComponentPath, Predicate)> = session
            .current_selections()
            .get("brush")
            .cloned()
            .unwrap_or_default();
        assert_eq!(snapshot.len(), 1);

        // (b) Known name, but a contributor that is NOT in the list.
        let stranger = ComponentPath("root/plot[99]".to_string());
        let results = session.clear_selection("brush", stranger);
        assert!(results.is_empty(), "unknown contributor → empty result vec");
        let after = session
            .current_selections()
            .get("brush")
            .cloned()
            .unwrap_or_default();
        assert_eq!(after, snapshot, "contributor list unchanged");
    }

    /// a param change after a brush release does NOT lose the
    /// brush — selection_state is preserved AND the dispatched mark's
    /// emitted SQL still reflects the brush WHERE-clause. Pins the v2
    /// lib.rs:464-466 behaviour (propagate_param reads selection_state but
    /// never writes it) as a regression test.
    #[test]
    fn param_change_preserves_selection() {
        let yaml = r#"
params:
  threshold:
    value: 0
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let spec_for_emit = spec.clone();
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // (a) Populate selection_state with a non-trivial predicate.
        let contributor = ComponentPath("root/plot[99]".to_string());
        let pred = Predicate::Expr("x >= 2".to_string());
        let _ = session.propagate_selection("brush", contributor, pred.clone());

        // (b) Snapshot.
        let snapshot = session.current_selections().clone();

        // (c) Propagate a param change.
        let _ = session.propagate_param("threshold", brightfield_spec::ast::SpecValue::Float(5.0));

        // (d) Selection state equality field-by-field.
        assert_eq!(
            session.current_selections(),
            &snapshot,
            "current_selections() must equal pre-propagate snapshot"
        );

        // (e) The dispatched mark's emitted SQL still contains the brush
        //     WHERE-clause fragment. We re-emit directly (post-walk) and
        //     inspect — the same falsifiable shape the walk test uses.
        let selections = vec![(
            "brush".to_string(),
            vec![("root/plot[99]".to_string(), pred.clone())],
        )];
        let emitted = emit_query(&spec_for_emit, 0, None, Some(selections.as_slice()))
            .expect("emit must succeed");
        assert!(
            emitted.sql.to_uppercase().contains("WHERE"),
            "emitted SQL must contain WHERE after param change with active brush: {}",
            emitted.sql
        );
        assert!(
            emitted.sql.contains("x >= 2"),
            "brush predicate text must appear in emitted SQL: {}",
            emitted.sql
        );
    }

    /// propagate_param's body never writes to selection_state.
    /// Behavioural assertion: snapshot selection_state, call propagate_param
    /// twice with different values for the same param (covers first-walk
    /// and re-entry paths), assert selection_state equals the snapshot.
    /// This is the rally seam regression — pins the rpw3 chained walk as
    /// read-only over cfs2/cfs3 state.
    #[test]
    fn propagate_param_does_not_clobber_selection_state() {
        let yaml = r#"
params:
  threshold:
    value: 0
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        let engine = Engine::new();
        let mut session = engine.load_spec(spec, analysis, None).unwrap().session;

        // (a) Populate selection with one contributor, non-trivial predicate.
        let contributor = ComponentPath("root/plot[99]".to_string());
        let pred = Predicate::Expr("x >= 1".to_string());
        let _ = session.propagate_selection("brush", contributor, pred);

        // (b) Snapshot.
        let snapshot = session.current_selections().clone();
        assert!(
            !snapshot.is_empty(),
            "snapshot precondition: selection populated"
        );

        // (c) Two propagate_param calls — first-walk + re-entry.
        let _ = session.propagate_param("threshold", brightfield_spec::ast::SpecValue::Float(1.0));
        let _ = session.propagate_param("threshold", brightfield_spec::ast::SpecValue::Float(2.0));

        // (d) selection_state byte-equal to snapshot.
        assert_eq!(
            session.current_selections(),
            &snapshot,
            "propagate_param must not mutate selection_state — snapshot mismatch"
        );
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
  - mark: densityX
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

    // -----------------------------------------------------------------------
    // Session::distinct_values — the read-only options
    // seam for data-derived input widgets.
    // -----------------------------------------------------------------------

    /// A live session over a source with duplicated categories, a NULL row,
    /// and an integer column — the distinct_values fixture.
    fn distinct_fixture_session() -> Session {
        let yaml = r#"
data:
  t:
    - { region: west, n: 3 }
    - { region: east, n: 1 }
    - { region: west, n: 3 }
    - { region: ~, n: 2 }
    - { region: north, n: 1 }
plot:
  - mark: dot
    data: { from: t }
    x: n
    y: n
"#;
        let (spec, analysis) = parse_and_analyse(yaml);
        Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session
    }

    /// values arrive ordered (ORDER BY value), de-duplicated, NULL
    /// rows excluded, in the column's native SpecValue variant.
    #[test]
    fn distinct_values_ordered_deduped_null_excluded() {
        let session = distinct_fixture_session();
        let dv = session
            .distinct_values("t", "region", 50)
            .expect("resolves");
        assert_eq!(
            dv.values,
            vec![
                SpecValue::String("east".to_string()),
                SpecValue::String("north".to_string()),
                SpecValue::String("west".to_string()),
            ],
            "ordered, de-duplicated, NULL excluded, native String variant"
        );
        assert!(!dv.truncated, "3 distinct values under a cap of 50");
    }

    /// an integer column surfaces native Integer variants — the
    /// variant identity is load-bearing for strict-variant default
    /// reconciliation and SQL emit downstream.
    #[test]
    fn distinct_values_native_integer_variant() {
        let session = distinct_fixture_session();
        let dv = session.distinct_values("t", "n", 50).expect("resolves");
        assert_eq!(
            dv.values,
            vec![
                SpecValue::Integer(1),
                SpecValue::Integer(2),
                SpecValue::Integer(3)
            ],
            "an integer column yields Integer, never a stringified value"
        );
    }

    /// a column exceeding the cap truncates to exactly `cap`
    /// values and sets the flag; a column at exactly the cap does not.
    #[test]
    fn distinct_values_cap_truncation_at_cap_plus_one() {
        let session = distinct_fixture_session();
        // 3 distinct regions, cap 2 → truncated to the first 2 in order.
        let dv = session.distinct_values("t", "region", 2).expect("resolves");
        assert!(dv.truncated, "cap+1 available → truncated flag set");
        assert_eq!(
            dv.values,
            vec![
                SpecValue::String("east".to_string()),
                SpecValue::String("north".to_string()),
            ],
            "exactly cap values, in order"
        );
        // Cap exactly equal to the distinct count → complete, not truncated.
        let dv = session.distinct_values("t", "region", 3).expect("resolves");
        assert!(!dv.truncated, "exactly-cap columns are complete");
        assert_eq!(dv.values.len(), 3);
    }

    /// a nonexistent column errors without poisoning the session —
    /// a subsequent query on the same session succeeds.
    #[test]
    fn distinct_values_bad_column_isolated() {
        let session = distinct_fixture_session();
        let err = session
            .distinct_values("t", "no_such_column", 50)
            .expect_err("a bad column errors");
        match err {
            EngineError::DistinctFailed {
                source_name,
                column,
                ..
            } => {
                assert_eq!(source_name, "t");
                assert_eq!(column, "no_such_column");
            }
            other => panic!("expected DistinctFailed, got {other:?}"),
        }
        // The session is not poisoned: the next call succeeds.
        let dv = session
            .distinct_values("t", "region", 50)
            .expect("session still usable");
        assert_eq!(dv.values.len(), 3);
    }

    // --- unsampled facts: measured once per statement ---
    //
    // The facts a sampled plot draws its notice and its axes from are an
    // aggregate over the unsampled rows — the rows a sample exists to leave
    // unread. A pan or a zoom re-composites the picture many times before the
    // gesture settles, and each of those repaints asks for them again. These
    // pin what the cached answer is keyed to — the emitted statement — and
    // what the key cannot see, which `invalidate_derived_state` carries.

    /// One row-level dot whose x is continuous, whose y is a band and whose
    /// fill is a third string column, so a fact set over it populates the
    /// domain, the band order AND the colour set rather than one of the three.
    fn facts_fixture(fill_column: &str, filter_by: &str) -> String {
        format!(
            "data:
  t:
    query: |
      SELECT
        i::DOUBLE                             AS spread,
        'band-' || (7 - i % 8)::VARCHAR       AS band,
        'warm-' || (i % 3)::VARCHAR           AS warm,
        'cool-' || (i % 5)::VARCHAR           AS cool
      FROM range(1024) AS t(i)
params:
  sel:
    select: intersect
plot:
  - mark: dot
    data: {{ from: t{filter_by} }}
    x: spread
    y: band
    fill: {fill_column}
"
        )
    }

    /// The fixture session, already sampling hard enough that the drawn rows
    /// span less than the table does.
    fn facts_session(yaml: &str) -> Session {
        let (spec, analysis) = parse_and_analyse(yaml);
        let mut session = Engine::new()
            .load_spec(spec, analysis, None)
            .unwrap()
            .session;
        session.set_sample(SampleRate::from_exponent(7));
        session
    }

    fn facts_of(session: &mut Session) -> MarkFacts {
        session
            .unsampled_mark_facts(0)
            .expect("the fixture samples, so there are facts to restore")
            .expect("the facts query runs")
    }

    /// The statement the facts are measured over, as the cache keys on it.
    fn facts_statement(session: &Session) -> String {
        let selections = session.selection_predicates_for_emit();
        let selections_ref: Option<&[SelectionPredicate]> = if selections.is_empty() {
            None
        } else {
            Some(selections.as_slice())
        };
        let nav = session.navigation_passes(0);
        brightfield_sql::emit::emit_query_sampled(
            &session.spec,
            0,
            None,
            selections_ref,
            &nav,
            None,
        )
        .expect("the fixture emits")
        .sql
    }

    /// **The cached answer is the measured answer, bit for bit.**
    ///
    /// The domains are compared as raw f64 bits rather than with `==`, because
    /// the axis a reader sees is drawn from those two numbers and a domain
    /// that differs in the last place is a domain that moved. The fixture is
    /// checked to be one a sample WOULD move: the drawn rows span strictly
    /// less than the table, so serving a domain inferred from them instead
    /// would be visible.
    ///
    /// **`categories` is compared as a SET, and that is not a weakening.** It
    /// is the value set behind a colour scale, and the statement that produces
    /// it is a bare `SELECT DISTINCT` — no `ORDER BY`, on purpose, because
    /// `restored_colour_categories` in `brightfield-render` orders it and
    /// splitting that rule across a SQL collation and a Rust comparator is
    /// what the engine declines to do. So DuckDB is free to hand back a
    /// different permutation on each scan, and it does: comparing the field
    /// as a list made this test fail once in a full serialised run and pass
    /// on its own. `band_categories` IS compared in order, because there the
    /// order is the whole payload — a band scale gives each category a slot
    /// by its index in that list.
    #[test]
    fn a_cached_fact_set_is_bit_identical_to_a_re_measured_one() {
        let mut session = facts_session(&facts_fixture("warm", ""));

        let measured = facts_of(&mut session);
        let served = facts_of(&mut session);

        // Re-measuring is reached through the data-changed seam, so this arm
        // runs the statements again rather than reading them back from the
        // map it is being compared against.
        assert!(
            session.observe_data_fingerprint("the same rows, reported anew"),
            "the fixture must retire the derived state for this arm to re-measure"
        );
        let again = facts_of(&mut session);

        let bits = |f: &MarkFacts| {
            let mut sets: Vec<(String, Vec<String>)> = f.categories.clone();
            for (_, cats) in &mut sets {
                cats.sort();
            }
            sets.sort();
            (
                f.rows,
                f.x_domain.map(|(lo, hi)| (lo.to_bits(), hi.to_bits())),
                f.y_domain.map(|(lo, hi)| (lo.to_bits(), hi.to_bits())),
                sets,
                f.band_categories.clone(),
            )
        };
        assert_eq!(
            bits(&served),
            bits(&measured),
            "the served fact set differs from the one that was measured"
        );
        assert_eq!(
            bits(&served),
            bits(&again),
            "the served fact set differs from a freshly measured one"
        );

        // Fixture check: a sample would otherwise move this axis. The drawn
        // batch spans strictly inside the restored domain, so a cache serving
        // the wrong thing has somewhere wrong to land.
        let drawn = session.execute_mark(0).expect("the sampled mark draws");
        let spread = column_as_f64_vec(&drawn, "spread");
        let drawn_lo = spread.iter().copied().fold(f64::INFINITY, f64::min);
        let drawn_hi = spread.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let (lo, hi) = measured.x_domain.expect("a continuous x domain");
        assert!(
            drawn_lo > lo && drawn_hi < hi,
            "fixture check: the drawn rows span {drawn_lo}..{drawn_hi}, the table \
             {lo}..{hi} — a sample does not move this axis, so the test proves nothing"
        );
        assert!(
            !measured.band_categories.is_empty() && !measured.categories.is_empty(),
            "fixture check: the band order and the colour set must both be \
             populated, or the comparison above covers neither: {measured:?}"
        );
    }

    /// **A selection re-measures the facts, because it moves the statement.**
    ///
    /// The live predicate and the mark's own SQL are not two terms the key has
    /// to carry separately: the emitter folds the predicate INTO the
    /// statement, so there is one string to key on. This test therefore reads
    /// the statement before and after and asserts it moved — without that
    /// read, a cache keyed to nothing at all would pass.
    #[test]
    fn a_selection_moves_the_statement_and_the_facts_follow() {
        let mut session = facts_session(&facts_fixture("warm", ", filterBy: $sel"));

        let before = facts_of(&mut session);
        let statement_before = facts_statement(&session);

        session.propagate_selection(
            "sel",
            ComponentPath("plot0".to_string()),
            Predicate::Expr("\"spread\" < 100".to_string()),
        );

        let statement_after = facts_statement(&session);
        assert_ne!(
            statement_before, statement_after,
            "the fixture's selection never reached the statement, so this test \
             would pass on a cache keyed to nothing at all"
        );
        let after = facts_of(&mut session);
        assert!(
            after.rows < before.rows,
            "the facts were served from before the selection: {} rows then, {} now",
            before.rows,
            after.rows
        );
    }

    /// **A navigation extent re-measures the facts, for the same reason.**
    ///
    /// This is the other half of what a pan does. Mid-gesture the session's
    /// extent has not moved, so the statement holds still and the measurement
    /// is served back; on settle the extent lands here, the statement moves,
    /// and the domains are measured over the new frame.
    #[test]
    fn a_settled_navigation_extent_moves_the_statement_and_the_facts_follow() {
        let mut session = facts_session(&facts_fixture("warm", ""));

        let before = facts_of(&mut session);
        let statement_before = facts_statement(&session);

        let plot = session
            .mark_plot_path(0)
            .expect("the fixture's mark sits in a plot");
        session.set_navigation_extent(
            &plot,
            NavigationExtent {
                x: Some(AxisExtent::new("spread", 0.0, 99.0)),
                y: None,
            },
        );

        let statement_after = facts_statement(&session);
        assert_ne!(
            statement_before, statement_after,
            "the fixture's extent never reached the statement"
        );
        let after = facts_of(&mut session);
        assert!(
            after.rows < before.rows,
            "the facts were served from the full extent: {} rows then, {} now",
            before.rows,
            after.rows
        );
        let (_, hi) = after.x_domain.expect("a continuous x domain");
        assert!(
            hi <= 99.0,
            "the restored domain still spans the pre-navigation frame: {hi}"
        );
    }

    /// **A channel edit re-measures the facts, and the statement cannot see it.**
    ///
    /// The statement a row-level dot emits names its source and its filters,
    /// not its channels. So moving `fill` to another column changes WHICH
    /// column the colour set is read from while leaving the key byte-identical
    /// — asserted here, so the test is about the retirement seam rather than
    /// about the key. Drop `facts_cache` from `invalidate_derived_state` and
    /// the plot goes on drawing the old column's categories.
    #[test]
    fn a_channel_edit_re_measures_the_facts_under_an_unchanged_statement() {
        let mut session = facts_session(&facts_fixture("warm", ""));

        let before = facts_of(&mut session);
        let statement_before = facts_statement(&session);
        let warm: Vec<String> = before
            .categories
            .iter()
            .flat_map(|(_, cats)| cats.clone())
            .collect();
        assert!(
            warm.iter().all(|c| c.starts_with("warm-")),
            "fixture check: the colour set should come from `warm`: {warm:?}"
        );

        let (spec, analysis) = parse_and_analyse(&facts_fixture("cool", ""));
        session.reload_spec(spec, analysis);

        let statement_after = facts_statement(&session);
        assert_eq!(
            statement_before, statement_after,
            "the fixture's channel edit DID move the statement, so the key \
             would have caught it and this test says nothing about the seam"
        );
        let after = facts_of(&mut session);
        let cool: Vec<String> = after
            .categories
            .iter()
            .flat_map(|(_, cats)| cats.clone())
            .collect();
        assert!(
            !cool.is_empty() && cool.iter().all(|c| c.starts_with("cool-")),
            "the colour set was served from before the edit: {cool:?}"
        );
    }

    /// **The executed-SQL record can see a domain-restoration statement.**
    ///
    /// The gate for a navigation move is that the record stays empty across
    /// it. An empty record is worth nothing unless this class of statement
    /// reaches the record in the first place, which is what this pins.
    #[test]
    fn a_measured_fact_set_reaches_the_executed_sql_record() {
        let mut session = facts_session(&facts_fixture("warm", ""));
        session.clear_executed_sql();

        let _ = facts_of(&mut session);
        let measured = session.executed_sql();
        assert!(
            measured.iter().any(|sql| sql.contains("__bf_facts")),
            "the domain-restoration statement did not reach the record: {measured:#?}"
        );

        session.clear_executed_sql();
        let _ = facts_of(&mut session);
        assert!(
            session.executed_sql().is_empty(),
            "the second call re-ran statements: {:#?}",
            session.executed_sql()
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

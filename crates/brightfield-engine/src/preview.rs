//! **The first page of a step nobody has run**, read on a connection of its
//! own.
//!
//! A step arc generated has no table until the Protocol runs, and the grid
//! still has something honest to show for it: the step's effect on the data
//! file, recomputed here, one page deep. The read is kept apart from the
//! session for three reasons, each a rule this module holds.
//!
//! - **Its own connection.** A fresh in-memory database, so nothing the
//!   session holds is reachable from a condition and nothing the preview makes
//!   lands in the session.
//! - **Shut before any step runs.** The data file is loaded into a table
//!   first; then `enable_external_access` is switched off and the
//!   configuration locked, and after that the steps' conditions and orders
//!   run. A condition that reads another file fails
//!   (`a_condition_that_reads_another_file_fails` in `tests/preview_read.rs`),
//!   and cannot switch the setting back.
//! - **Bounded.** The file's size on disk is checked against
//!   [`PREVIEW_FILE_LIMIT_BYTES`] before the file is opened, and the connection
//!   runs under a memory limit with spilling to disk shut off, because a
//!   compressed Parquet can take several times its size once loaded (the
//!   measurement is on `Session::materialise_source`). Running out of memory is
//!   [`PreviewRefusal::TooLarge`], the same answer as a file over the limit,
//!   and not an engine error. A memory limit does not bound time, so the read
//!   also runs against [`PREVIEW_DEADLINE`]: a condition whose subquery counts
//!   to a quadrillion holds almost no memory, and past the deadline the
//!   connection is interrupted and the read ends as
//!   [`PreviewRefusal::TookTooLong`]. A read the caller has moved past can be
//!   stopped the same way through a [`PreviewStop`], and ends as
//!   [`PreviewRefusal::Superseded`].
//!
//! A step is previewed through the steps before it: a sort on a filter reads
//! the filter, then the sort. A sort's page is read in its own order, then every
//! column by position, so ties fall the same way on every read. A typed
//! statement's page is read in the order its rows were made, which is the
//! statement's own `ORDER BY` when it has one; without one, or between rows
//! its order ties, DuckDB may make them in another order on another read,
//! so that page can differ from read to read. The page is the first one and
//! no more: it is there to prompt the next question, and must not pass for the
//! step's rows or their range. Counting the last step's rows is a read of its
//! own, [`preview_row_count_stoppable`], on the same terms.
//!
//! **A generated step runs as arc wrote it.** For the operations Brightfield
//! does not rebuild as a condition or an order, the step's model is run whole
//! ([`PreviewOp::Model`]): several statements for some operations, which make
//! the step's table and then alter it inside a transaction. A model is not held
//! to one read-only query as a typed statement is, and it does not need to be.
//! It runs once the connection is shut and locked, so whatever it makes, alters
//! or drops is in the preview's own in-memory database and goes with it, and a
//! statement that reaches for a file is refused
//! (`a_model_cannot_reach_outside_the_preview` in `tests/preview_model.rs`).
//! The read then asks that a table of the step's name exists, and refuses a
//! model that left no such table. A model's page is read in the order its rows were
//! made, as a statement's is.
//!
//! **A step being made is read on a connection kept open** ([`WarmPreview`]).
//! A cold read loads the file and runs the chain again for each page it reads,
//! which is right for a page read once and too slow for a read at each
//! keystroke. The warm connection is opened once for a draft, or for the typed
//! statement form, on the same terms, and each edit then runs the draft alone,
//! or the steps after the open a chain read asks for. It holds the table whole,
//! as a cache of sampled rows would not, so a preview of an aggregate is exact.
//!
//! **A second file is a further root** ([`PreviewOp::ReadFile`]): a step that
//! reads a local file is loaded with the data file, before the connection is
//! shut, and held to the same size limit.
//!
//! **A step that writes a file is previewed by its rows** ([`PreviewOp::Sink`]):
//! the read-only query whose rows the step will write is run on the shut
//! connection, in place of the statement that writes them
//! (`sink_preview_returns_exact_rows_and_count_without_writing_to_disk` in
//! `tests/preview_sink.rs`). The step makes no table, so a step after it in the
//! chain reads what the sink read.

use crate::column_sources::{column_sources, ColumnSources};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use duckdb::Connection;

use crate::{Extensions, RecordBatch};

/// The exact setting statement arc emits when a map operation measures on the
/// earth's surface (longitude as x, latitude as y).
pub const GEOMETRY_ALWAYS_XY_LINE: &str = "SET geometry_always_xy = true;";

/// Locate a leading `SET geometry_always_xy = true;` line in `sql`, appearing
/// immediately after optional blank lines, `--` comments, and single-statement
/// `LOAD <ext> [FROM <repo>];` lines. Returns the byte range `(start, end)` of
/// that line (including its trailing newline) when present.
fn find_leading_geometry_always_xy(sql: &str) -> Option<(usize, usize)> {
    let mut offset = 0;
    for chunk in sql.split_inclusive('\n') {
        let len = chunk.len();
        let trimmed = chunk.trim();
        if trimmed.is_empty() || trimmed.starts_with("--") {
            offset += len;
            continue;
        }
        let stmts = crate::extensions::statements(trimmed);
        if stmts.len() == 1
            && stmts[0].verb == crate::extensions::Verb::Load
            && trimmed.ends_with(';')
        {
            offset += len;
            continue;
        }
        if trimmed == GEOMETRY_ALWAYS_XY_LINE {
            return Some((offset, offset + len));
        }
        break;
    }
    None
}

/// Whether `sql` opens (after comments and `LOAD` statements) with exact
/// [`GEOMETRY_ALWAYS_XY_LINE`].
#[must_use]
pub fn model_needs_geometry_always_xy(sql: &str) -> bool {
    find_leading_geometry_always_xy(sql).is_some()
}

/// Whether `op` is a model that opens with [`GEOMETRY_ALWAYS_XY_LINE`].
#[must_use]
pub fn op_needs_geometry_always_xy(op: &PreviewOp) -> bool {
    match op {
        PreviewOp::Model(model) => model_needs_geometry_always_xy(model),
        _ => false,
    }
}

/// Remove the leading [`GEOMETRY_ALWAYS_XY_LINE`] from `sql` when present so a
/// locked preview connection that already applied the setting pre-lock can run
/// the remaining statements.
pub(crate) fn strip_geometry_always_xy(sql: &str) -> std::borrow::Cow<'_, str> {
    let Some((start, end)) = find_leading_geometry_always_xy(sql) else {
        return std::borrow::Cow::Borrowed(sql);
    };
    let mut out = String::with_capacity(sql.len() - (end - start));
    out.push_str(&sql[..start]);
    out.push_str(&sql[end..]);
    std::borrow::Cow::Owned(out)
}

/// The largest data file a preview reads, in bytes on disk: 256 MiB.
pub const PREVIEW_FILE_LIMIT_BYTES: u64 = 256 * 1024 * 1024;

/// The memory a preview's connection may use, with spilling shut off beside
/// it so the limit refuses rather than writes to disk.
pub(crate) const PREVIEW_MEMORY_LIMIT: &str = "2GB";

/// The longest a preview read may take, load and steps together, before its
/// connection is interrupted: 30 seconds.
pub const PREVIEW_DEADLINE: Duration = Duration::from_secs(30);

/// The DuckDB reader a data file is loaded with, by its extension: the same
/// dispatch the load a data file opens as writes into its model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileReader {
    /// `read_csv`, for `.csv` and `.tsv`.
    Csv,
    /// `read_parquet`, for `.parquet`.
    Parquet,
    /// `read_json_auto`, for `.json` and `.ndjson`.
    Json,
}

impl FileReader {
    /// The reader for `path`'s extension, or `None` for an unsupported extension.
    #[must_use]
    pub fn for_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "parquet" => Some(Self::Parquet),
            "csv" | "tsv" => Some(Self::Csv),
            "json" | "ndjson" => Some(Self::Json),
            _ => None,
        }
    }

    /// The DuckDB table function's name.
    #[must_use]
    pub const fn function(self) -> &'static str {
        match self {
            Self::Csv => "read_csv",
            Self::Parquet => "read_parquet",
            Self::Json => "read_json_auto",
        }
    }
}

/// Which of arc's file readers a [`PreviewOp::ReadLocal`] step is. It settles
/// the one table function the step's model may call before external access is
/// shut, and the operation a refusal names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalReader {
    /// `read-yaml`, over the `yaml` extension's `read_yaml`.
    Yaml,
    /// `read-ods`, over the `rusty_sheet` extension's `read_sheet`.
    Ods,
    /// `read-xml`, over the `webbed` extension's `read_xml`.
    Xml,
    /// `read-log`, over DuckDB's own `read_text`.
    Log,
    /// `read-elements`, over DuckDB's own `read_text` with `webbed` loaded pre-lock.
    Elements,
}

impl LocalReader {
    /// The long name of the arc operation.
    #[must_use]
    pub const fn long_name(self) -> &'static str {
        match self {
            Self::Yaml => "read-yaml",
            Self::Ods => "read-ods",
            Self::Xml => "read-xml",
            Self::Log => "read-log",
            Self::Elements => "read-elements",
        }
    }

    /// The DuckDB table function arc's model reads the file with.
    #[must_use]
    pub const fn function(self) -> &'static str {
        match self {
            Self::Yaml => "read_yaml",
            Self::Ods => "read_sheet",
            Self::Xml => "read_xml",
            Self::Log | Self::Elements => "read_text",
        }
    }
}

/// What a [`PreviewOp::Sink`] writes when its step runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SinkOutputKind {
    /// One local file.
    File,
    /// A local folder of files, such as a partitioned export.
    Directory,
    /// A remote address.
    Url,
}

/// One step of a previewed chain: what it does to the rows of the step before
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewOp {
    /// Keep the rows a SQL condition keeps.
    Where(String),
    /// Sort the rows by a SQL `ORDER BY` list.
    OrderBy(String),
    /// Make the step's table from a typed query, which reads the root table
    /// or an earlier step's table by name. [`crate::read_only_statement`]
    /// is asked first, and text it refuses does not run
    /// (`a_statement_that_is_not_one_read_only_query_is_refused_before_anything_runs`
    /// in `tests/preview_read.rs`).
    Statement(String),
    /// arc's model for a generated step, run as written once the preview's
    /// access is shut; it makes the step's table.
    Model(String),
    /// A further file loaded as the step's table, by `reader`. It is read
    /// while the connection may still reach outside itself, with the data
    /// file and before any other step runs, wherever it stands in the chain,
    /// and is held to the same size limit as the data file.
    ReadFile {
        /// The file to load.
        path: PathBuf,
        /// The reader it loads with.
        reader: FileReader,
    },
    /// A `read-delimited` step over a local file: its path is held to the same
    /// file-size limit as [`Self::ReadFile`] and its arc-generated model runs
    /// before external access is shut.
    ReadDelimited {
        /// The resolved local file path checked against `file_limit_bytes`.
        path: PathBuf,
        /// arc's SQL model with any relative path resolved against the Protocol folder.
        model: String,
    },
    /// A `list-files` step over a local path or glob: its checked local path or
    /// glob is pinned by `validate_local_file_model` before its arc-generated
    /// `read_blob` model runs ahead of shutting external access.
    ListFiles {
        /// The resolved local path or glob checked as local before execution.
        path: PathBuf,
        /// arc's SQL model with any relative path/glob resolved against the Protocol folder.
        model: String,
    },
    /// A `read-columnar` step over a local file or glob: its path or matched
    /// files are held to `file_limit_bytes` and its arc-generated model
    /// (`read_parquet`, `read_avro`, `read_orc`, or `read_arrow`) runs after
    /// pre-lock extension loading and before external access is shut.
    ReadColumnar {
        /// The resolved local file or glob checked before execution.
        path: PathBuf,
        /// arc's SQL model with any relative path resolved against the Protocol folder.
        model: String,
    },
    /// A `read-yaml`, `read-ods`, `read-xml` or `read-log` step over a local
    /// file or glob, held as [`Self::ReadColumnar`] is: its path or matched
    /// files to `file_limit_bytes`, and its arc-generated model to one call of
    /// `reader`'s table function, run after pre-lock extension loading and
    /// before external access is shut.
    ReadLocal {
        /// The operation, which names the table function the model may call.
        reader: LocalReader,
        /// The resolved local file or glob checked before execution.
        path: PathBuf,
        /// arc's SQL model with any relative path resolved against the Protocol folder.
        model: String,
    },
    /// A `manage-ddl` step run once external access is shut. `inspect` names
    /// the table or view to read after the DDL runs, or `None` for drop/index
    /// statements that validate cleanly and leave no table to display.
    Ddl {
        /// arc's DDL model.
        model: String,
        /// Table or view to query when this DDL is the final step previewed.
        inspect: Option<String>,
        /// Plain sentence shown when `inspect` is `None`.
        summary: String,
    },
    /// A step that writes a file, a folder or a remote address. The preview
    /// reads the rows the step would write and writes nothing.
    /// [`crate::read_only_statement`] is asked first, and text it refuses does
    /// not run
    /// (`sink_preview_refuses_mutating_or_copy_preview_sql_before_duckdb` in
    /// `tests/preview_sink.rs`).
    Sink {
        /// The query returning the rows the step writes, in their order.
        preview_sql: String,
        /// The path or address the step writes to, for display. The preview
        /// never opens it.
        destination: String,
        /// Whether the destination is a file, a folder or a remote address.
        output_kind: SinkOutputKind,
        /// One sentence saying what a run writes and where.
        summary: String,
    },
    /// A step the preview does not make, with the sentence saying why. A read
    /// through it is refused in those words
    /// (`a_step_that_is_not_previewed_refuses_in_its_own_words` in
    /// `tests/preview_model.rs`).
    NotPreviewed(String),
}

/// **A switch that stops a stoppable preview read**, shared between the read
/// and whoever may move past it.
///
/// Clones share one switch. Once stopped it stays stopped, so a read started
/// with it afterwards ends at once.
#[derive(Clone, Default, Debug)]
pub struct PreviewStop(Arc<AtomicBool>);

impl PreviewStop {
    /// Stop each read this switch was given.
    pub fn stop(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether [`PreviewStop::stop`] has been called on this switch or a
    /// clone of it.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Clone the underlying atomic flag so crates without a dependency on
    /// `brightfield-engine` can observe cancellation.
    #[must_use]
    pub fn raw_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

/// Resource and cancellation bounds for a cold preview read: the file-size
/// ceiling, the wall-clock deadline, and the stop switch.
#[derive(Clone, Copy, Debug)]
pub struct PreviewBounds<'a> {
    /// Largest data file allowed on disk, in bytes.
    pub file_limit_bytes: u64,
    /// Wall-clock deadline across loading and running the chain.
    pub deadline: Duration,
    /// Cancellation switch shared with the caller.
    pub stop: &'a PreviewStop,
}

impl<'a> PreviewBounds<'a> {
    /// Standard preview bounds ([`PREVIEW_FILE_LIMIT_BYTES`] and
    /// [`PREVIEW_DEADLINE`]) paired with `stop`.
    #[must_use]
    pub const fn new(stop: &'a PreviewStop) -> Self {
        Self {
            file_limit_bytes: PREVIEW_FILE_LIMIT_BYTES,
            deadline: PREVIEW_DEADLINE,
            stop,
        }
    }
}

/// A DuckDB extension requested for a preview connection, optionally carrying
/// the Protocol manifest's pinned SHA-256 hex digest for the active DuckDB
/// version and platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewExtensionRequest {
    /// Plain lowercase extension name (for example `"fts"`, `"webbed"`, or `"textplot"`).
    pub name: String,
    /// Expected lowercase hex SHA-256 of the on-disk `.duckdb_extension` file
    /// when pinned in the Protocol manifest for this DuckDB version and platform.
    pub pin_sha256: Option<String>,
}

/// The vetted third-party repository an admitted DuckDB extension installs from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VettedSource {
    /// DuckDB's community extension registry (`FROM community`).
    Community,
    /// Query.Farm's extension repository (`FROM query_farm`).
    QueryFarm,
}

/// Pure, read-only vetted-extension policy passed into preview reads by callers
/// so `brightfield-engine` remains free of any `arc` Cargo dependency.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VettedPolicy {
    /// Admitted third-party extensions paired with their repository source.
    pub entries: Vec<(String, VettedSource)>,
    /// Expected URL prefix of the pinned `query_farm` repository.
    pub query_farm_prefix: String,
    /// Expected `sha256:<hex>` signing-key fingerprints registered on `query_farm`.
    pub query_farm_key_fingerprints: Vec<String>,
}

/// Extension pre-loading configuration for a preview read or warm connection.
#[derive(Clone, Copy, Debug)]
pub struct PreviewExtensions<'a> {
    /// Extensions to verify and load before locking the preview connection.
    pub requests: &'a [PreviewExtensionRequest],
    /// Vetted third-party allowlist and pinned Query.Farm repository metadata.
    pub vetted: &'a VettedPolicy,
    /// Extension acquisition mode for this preview connection: installable
    /// extensions ([`Extensions::Installable`]) or built-in extensions
    /// ([`Extensions::BuiltIn`], enforced by
    /// `built_in_mode_refuses_non_built_in_and_loads_built_in_without_file_pin`
    /// in `tests/preview_extensions.rs`).
    pub mode: Extensions,
}

static EMPTY_VETTED_POLICY: VettedPolicy = VettedPolicy {
    entries: Vec::new(),
    query_farm_prefix: String::new(),
    query_farm_key_fingerprints: Vec::new(),
};

impl PreviewExtensions<'_> {
    /// No extensions requested, under the linked DuckDB's extension mode.
    #[must_use]
    pub fn none() -> Self {
        Self {
            requests: &[],
            vetted: &EMPTY_VETTED_POLICY,
            mode: Extensions::linked(),
        }
    }
}

/// Why a preview has no rows to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewRefusal {
    /// The data file is over [`PREVIEW_FILE_LIMIT_BYTES`] on disk, or the read
    /// ran out of the memory the preview may use. `bytes` is the file's size.
    TooLarge {
        /// The data file's size on disk.
        bytes: u64,
    },
    /// The read ran past its deadline ([`PREVIEW_DEADLINE`] outside a test)
    /// and was interrupted.
    TookTooLong {
        /// The deadline it ran past.
        deadline: Duration,
    },
    /// DuckDB refused a statement, in its own words.
    Engine(String),
    /// The read's [`PreviewStop`] was stopped, because the text it previews
    /// changed, and its connection was interrupted.
    Superseded,
    /// One or more core or vetted extensions (or the pinned `query_farm`
    /// repository registration they need) are missing locally and must be
    /// installed before previewing.
    ExtensionsMissing(Vec<String>),
    /// An extension was refused: invalid name, unvetted extension, manifest
    /// SHA-256 pin mismatch, or outside the managed edition's built-in set.
    ExtensionRefused(String),
    /// The step reads or mutates an existing Protocol table in place without
    /// first creating a fresh copy earlier in the script.
    InPlaceMutation {
        /// Name of the table mutated in place.
        table: String,
    },
    /// A Protocol run currently holds or is acquiring the Protocol database.
    RunInProgress,
}

impl std::fmt::Display for PreviewRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { bytes } => {
                write!(f, "the data file is too large to preview ({bytes} bytes)")
            }
            Self::TookTooLong { deadline } => write!(
                f,
                "the preview took longer than {} seconds and was stopped",
                deadline.as_secs()
            ),
            Self::Engine(msg) => f.write_str(msg),
            Self::Superseded => f.write_str("the preview was stopped because the text changed"),
            Self::ExtensionsMissing(names) => write!(
                f,
                "required DuckDB extension(s) are not installed locally: {}",
                names.join(", ")
            ),
            Self::ExtensionRefused(msg) => f.write_str(msg),
            Self::InPlaceMutation { table } => {
                write!(f, "This step modifies `{table}` in place; Run to preview.")
            }
            Self::RunInProgress => f.write_str("Run in progress."),
        }
    }
}

/// **The first `limit` rows of the last step of `chain`**, recomputed from the
/// data file on a connection of their own.
///
/// `data` is loaded with `reader` into a table named `root_table`; each entry
/// of `chain` then reads the one before it (the first reads `root_table`) and
/// is made as a table under its own name. The last is read in its own order
/// when it is a sort, its order followed by each column by position as the
/// tie-break, and in `ORDER BY ALL` when it is a filter or the chain is empty,
/// so for those the page is the same on every read. A statement's page is
/// read in the order its rows were made: its own `ORDER BY` fixes that order
/// as far as the keys do not tie, and without one the page can differ
/// between reads.
///
/// # Errors
///
/// [`PreviewRefusal::TooLarge`] for a file over the limit or a read that ran
/// out of memory; [`PreviewRefusal::TookTooLong`] for a read still running at
/// [`PREVIEW_DEADLINE`]; otherwise [`PreviewRefusal::Engine`] with DuckDB's words,
/// which for a condition that reaches outside the database say that external
/// access is off.
pub fn preview_first_page(
    data: &Path,
    reader: FileReader,
    root_table: &str,
    chain: &[(String, PreviewOp)],
    limit: u64,
) -> Result<Vec<RecordBatch>, PreviewRefusal> {
    preview_first_page_with_limit(
        data,
        reader,
        root_table,
        chain,
        limit,
        PREVIEW_FILE_LIMIT_BYTES,
    )
}

/// [`preview_first_page`] under a file-size limit of `file_limit_bytes`, so a
/// test can reach the refusal without a file a quarter of a gigabyte long.
///
/// # Errors
///
/// As [`preview_first_page`].
#[doc(hidden)]
pub fn preview_first_page_with_limit(
    data: &Path,
    reader: FileReader,
    root_table: &str,
    chain: &[(String, PreviewOp)],
    limit: u64,
    file_limit_bytes: u64,
) -> Result<Vec<RecordBatch>, PreviewRefusal> {
    preview_first_page_within(
        data,
        reader,
        root_table,
        chain,
        limit,
        file_limit_bytes,
        PREVIEW_DEADLINE,
    )
}

/// [`preview_first_page_with_limit`] against a deadline of `deadline`, so a
/// test can reach [`PreviewRefusal::TookTooLong`] without waiting out
/// [`PREVIEW_DEADLINE`].
///
/// # Errors
///
/// As [`preview_first_page`], with `deadline` in place of the deadline.
#[doc(hidden)]
pub fn preview_first_page_within(
    data: &Path,
    reader: FileReader,
    root_table: &str,
    chain: &[(String, PreviewOp)],
    limit: u64,
    file_limit_bytes: u64,
    deadline: Duration,
) -> Result<Vec<RecordBatch>, PreviewRefusal> {
    let stop = PreviewStop::default();
    preview_first_page_stoppable(
        data,
        reader,
        root_table,
        chain,
        limit,
        PreviewBounds {
            file_limit_bytes,
            deadline,
            stop: &stop,
        },
        PreviewExtensions::none(),
    )
}

/// [`preview_first_page_within`] that also ends when `bounds.stop` is stopped:
/// the connection is interrupted within about ten milliseconds of the stop, as
/// it is at the deadline, and the read ends as [`PreviewRefusal::Superseded`].
/// Any extensions named in `extensions` are verified and loaded before files
/// are read and before configuration is locked.
///
/// # Errors
///
/// As [`preview_first_page_within`], [`PreviewRefusal::Superseded`] for a
/// read stopped through `bounds.stop`, [`PreviewRefusal::ExtensionsMissing`]
/// when a core or vetted extension (or pinned `query_farm` repository) is not
/// ready locally, and [`PreviewRefusal::ExtensionRefused`] for an unvetted,
/// pin-mismatched, or non-built-in extension.
pub fn preview_first_page_stoppable(
    data: &Path,
    reader: FileReader,
    root_table: &str,
    chain: &[(String, PreviewOp)],
    limit: u64,
    bounds: PreviewBounds<'_>,
    extensions: PreviewExtensions<'_>,
) -> Result<Vec<RecordBatch>, PreviewRefusal> {
    preview_first_page_traced(
        data,
        reader,
        root_table,
        chain,
        (root_table, 0),
        limit,
        bounds,
        extensions,
    )
    .map(|(batches, _)| batches)
}

/// [`preview_first_page_stoppable`] that also says which column of a loaded
/// table each result column is taken from. `loaded` names that table and how
/// many of `chain`'s first steps only load it, such as the casts it is read
/// through.
///
/// # Errors
///
/// As [`preview_first_page_stoppable`].
#[allow(clippy::too_many_arguments)]
pub fn preview_first_page_traced(
    data: &Path,
    reader: FileReader,
    root_table: &str,
    chain: &[(String, PreviewOp)],
    loaded: (&str, usize),
    limit: u64,
    bounds: PreviewBounds<'_>,
    extensions: PreviewExtensions<'_>,
) -> Result<(Vec<RecordBatch>, ColumnSources), PreviewRefusal> {
    with_chain(
        ChainInput {
            data,
            reader,
            root_table,
            steps: chain,
            file_limit_bytes: bounds.file_limit_bytes,
            extensions,
            geometry_always_xy: chain.iter().any(|(_, op)| op_needs_geometry_always_xy(op)),
        },
        bounds,
        |conn, last, refused, _| {
            let batches = first_page(conn, last, chain.last().map(|(_, op)| op), limit, refused)?;
            let (table, loads) = loaded;
            let steps = chain.get(loads..).unwrap_or_default();
            Ok((batches, column_sources(conn, table, steps)))
        },
    )
}

/// The first `limit` rows of the table `last`, which `op` made (`None` for the
/// root table): in a sort's own order with each column by position after it,
/// in the order a statement or a model made them, and otherwise in
/// `ORDER BY ALL`. A sink's rows are read in its query's own order.
fn first_page(
    conn: &Connection,
    last: &str,
    op: Option<&PreviewOp>,
    limit: u64,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<Vec<RecordBatch>, PreviewRefusal> {
    if let Some(PreviewOp::Ddl {
        inspect: None,
        summary,
        ..
    }) = op
    {
        return Err(PreviewRefusal::Engine(summary.clone()));
    }
    reading(conn, last, op, Scans::One, refused, |table| {
        page_of_table(conn, table, op, limit, refused)
    })
}

/// Whether a DuckDB column type string has base type `GEOMETRY` (including
/// CRS-parameterised types such as `GEOMETRY('EPSG:4326')`).
fn is_geometry_type(column_type: &str) -> bool {
    column_type
        .trim()
        .to_ascii_uppercase()
        .split('(')
        .next()
        .is_some_and(|base| base.trim() == "GEOMETRY")
}

/// Build the `SELECT … FROM <table>` query for a preview page, casting
/// `GEOMETRY` columns to `VARCHAR` (well-known text) for display while leaving
/// the step's table untouched.
fn display_select_for_columns(table: &str, columns: &[(String, String)]) -> String {
    if !columns.iter().any(|(_, ty)| is_geometry_type(ty)) {
        return format!("SELECT * FROM {}", quote(table));
    }
    format!(
        "SELECT {} FROM {}",
        display_projection_list(columns),
        quote(table)
    )
}

fn display_projection_list(columns: &[(String, String)]) -> String {
    columns
        .iter()
        .map(|(name, ty)| {
            let q = quote(name);
            if is_geometry_type(ty) {
                format!("CAST({q} AS VARCHAR) AS {q}")
            } else {
                q
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

const DISPLAY_ORD_COL: &str = "__bf_display_ord";

/// Wrap an ordered or limited `SELECT *` window in an outer projection that
/// casts `GEOMETRY` columns to `VARCHAR` (well-known text), so `ORDER BY`
/// expressions and tie-breaks evaluate on the stored `GEOMETRY` columns before
/// formatting for display
/// (`preview_orders_over_geometry_column_before_display_cast`).
fn wrap_display_projection(inner_sql: &str, columns: &[(String, String)]) -> String {
    if !columns.iter().any(|(_, ty)| is_geometry_type(ty)) {
        return inner_sql.to_owned();
    }
    let ord = quote(DISPLAY_ORD_COL);
    format!(
        "SELECT {} FROM (SELECT *, row_number() OVER () AS {ord} FROM ({inner_sql}) AS bf_display_src) \
         AS bf_display_rows ORDER BY {ord}",
        display_projection_list(columns),
    )
}

fn describe_table_columns(
    conn: &Connection,
    table: &str,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<Vec<(String, String)>, PreviewRefusal> {
    let mut described = conn
        .prepare(&format!(
            "SELECT column_name, column_type FROM (DESCRIBE SELECT * FROM {})",
            quote(table)
        ))
        .map_err(refused)?;
    let cols = described
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(refused)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(refused)?;
    Ok(cols)
}

/// Tag Arrow fields whose stored table column is `GEOMETRY` with GeoArrow's
/// WKT extension metadata (`ARROW:extension:name = geoarrow.wkt`) after
/// casting to `VARCHAR` for display, so downstream readers keep the `GEOMETRY`
/// storage type alongside the WKT text
/// (`preview_orders_over_geometry_column_before_display_cast`).
fn tag_geometry_wkt_batches(
    schema: duckdb::arrow::datatypes::SchemaRef,
    batches: Vec<RecordBatch>,
    columns: &[(String, String)],
) -> (duckdb::arrow::datatypes::SchemaRef, Vec<RecordBatch>) {
    if !columns.iter().any(|(_, ty)| is_geometry_type(ty)) {
        return (schema, batches);
    }
    let fields: Vec<Arc<duckdb::arrow::datatypes::Field>> = schema
        .fields()
        .iter()
        .enumerate()
        .map(|(i, field)| {
            if columns.get(i).is_some_and(|(_, ty)| is_geometry_type(ty)) {
                let mut meta = field.metadata().clone();
                meta.insert("ARROW:extension:name".to_owned(), "geoarrow.wkt".to_owned());
                Arc::new(field.as_ref().clone().with_metadata(meta))
            } else {
                Arc::clone(field)
            }
        })
        .collect();
    let tagged_schema = Arc::new(duckdb::arrow::datatypes::Schema::new_with_metadata(
        fields,
        schema.metadata().clone(),
    ));
    let tagged_batches = batches
        .into_iter()
        .map(|b| {
            RecordBatch::try_new(Arc::clone(&tagged_schema), b.columns().to_vec()).unwrap_or(b)
        })
        .collect();
    (tagged_schema, tagged_batches)
}

/// The first `limit` rows of `table`, in the order [`first_page`] gives `op`.
fn page_of_table(
    conn: &Connection,
    table: &str,
    op: Option<&PreviewOp>,
    limit: u64,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<Vec<RecordBatch>, PreviewRefusal> {
    let cols = describe_table_columns(conn, table, refused)?;
    let raw_sql = format!("SELECT * FROM {}", quote(table));
    let sql = match op {
        Some(PreviewOp::OrderBy(order)) => {
            let width = i64::try_from(cols.len()).unwrap_or(0);
            let ordered = crate::ordered_window_sql(&raw_sql, order, width, 0, limit);
            wrap_display_projection(&ordered, &cols)
        }
        // The table keeps the order the statement made its rows in.
        Some(
            PreviewOp::Statement(_)
            | PreviewOp::Model(_)
            | PreviewOp::ReadDelimited { .. }
            | PreviewOp::ListFiles { .. }
            | PreviewOp::ReadColumnar { .. }
            | PreviewOp::ReadLocal { .. }
            | PreviewOp::Ddl { .. }
            | PreviewOp::Sink { .. },
        ) => {
            format!("{} LIMIT {limit}", display_select_for_columns(table, &cols))
        }
        _ => {
            let unordered = crate::unordered_window_sql(&raw_sql, 0, limit);
            wrap_display_projection(&unordered, &cols)
        }
    };
    let (schema, batches) = crate::query_arrow_batches(conn, &sql).map_err(refused)?;
    let (schema, mut batches) = tag_geometry_wkt_batches(schema, batches, &cols);
    if batches.is_empty() && !schema.fields().is_empty() {
        batches.push(RecordBatch::new_empty(schema));
    }
    Ok(batches)
}

/// The names a sink's query is read under, for as long as one read takes: a
/// view's for one scan, a table's for several.
const SINK_VIEW: &str = "__bf_sink";
const SINK_ROWS: &str = "__bf_sink_rows";

/// How many times a read goes over a sink's rows.
#[derive(Clone, Copy)]
enum Scans {
    /// Once, so the query runs only as far as the read needs.
    One,
    /// More than once, so the query is run once and its rows kept for the
    /// read: a query that samples would give each scan other rows.
    Many,
}

/// Hands `read` the name to read the last step's rows from: `last`, the table
/// the chain made last, or for a [`PreviewOp::Sink`], which makes no table, a
/// temporary view or table of its query, as `scans` says, dropped after the
/// read.
///
/// The query is a body of its own and not a subquery because
/// [`crate::read_only_statement`] accepts text ending in a `;` or a `--`
/// comment, which a closing bracket could not follow.
fn reading<T>(
    conn: &Connection,
    last: &str,
    op: Option<&PreviewOp>,
    scans: Scans,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
    read: impl FnOnce(&str) -> Result<T, PreviewRefusal>,
) -> Result<T, PreviewRefusal> {
    let Some(PreviewOp::Sink { preview_sql, .. }) = op else {
        return read(last);
    };
    crate::read_only_statement(preview_sql).map_err(PreviewRefusal::Engine)?;
    let (kind, rows) = match scans {
        Scans::One => ("VIEW", SINK_VIEW),
        Scans::Many => ("TABLE", SINK_ROWS),
    };
    conn.execute_batch(&format!(
        "CREATE OR REPLACE TEMP {kind} {rows} AS\n{preview_sql}"
    ))
    .map_err(refused)?;
    let out = read(rows);
    // A drop the watch interrupted is made again by [`clear_failed_read`].
    let _ = conn.execute_batch(&format!("DROP {kind} IF EXISTS temp.{rows};"));
    out
}

/// Leaves `conn` as a read that failed or was stopped found it: the
/// transaction a model left open rolled back, and a sink's rows, which count
/// against the connection's memory, dropped. Run once the read's watch is
/// over, since a watch that fired interrupts whatever runs until then
/// (`a_sink_read_stopped_after_its_rows_are_kept_drops_them`).
fn clear_failed_read(conn: &Connection) {
    // Not in a transaction is the usual case, and DuckDB's refusal of the
    // rollback then is of no interest.
    let _ = conn.execute_batch("ROLLBACK;");
    let _ = conn.execute_batch(&format!("DROP VIEW IF EXISTS temp.{SINK_VIEW};"));
    let _ = conn.execute_batch(&format!("DROP TABLE IF EXISTS temp.{SINK_ROWS};"));
}

/// The rows in the table `table`, counted.
fn count_rows(
    conn: &Connection,
    table: &str,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<u64, PreviewRefusal> {
    let count: i64 = conn
        .query_row(&format!("SELECT count(*) FROM {}", quote(table)), [], |r| {
            r.get(0)
        })
        .map_err(refused)?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// The profile of `table` on `conn`, the profile pass's failure read through
/// `refused_in`.
pub(crate) fn profile_of_table(
    conn: &Connection,
    table: &str,
    refused_in: &dyn Fn(&str) -> PreviewRefusal,
) -> Result<(u64, Vec<crate::ColumnProfile>), PreviewRefusal> {
    match crate::Profiler::plain(conn).profile_table(table) {
        crate::ProfileOutcome::Profiled { row_count, columns } => Ok((row_count, columns)),
        // The profile pass speaks in DuckDB's words rather than its
        // errors, so its failure is read as the other reads' are: the
        // deadline and the stop first, then running out of memory.
        crate::ProfileOutcome::Failed(reason) => Err(refused_in(&reason)),
        crate::ProfileOutcome::Unsupported => Err(PreviewRefusal::Engine(
            "the table cannot be profiled".to_string(),
        )),
    }
}

/// **The number of rows in the last step of `chain`**, recomputed from the
/// data file on a connection of their own, on the same terms as
/// [`preview_first_page_stoppable`].
///
/// # Errors
///
/// As [`preview_first_page_stoppable`].
pub fn preview_row_count_stoppable(
    data: &Path,
    reader: FileReader,
    root_table: &str,
    chain: &[(String, PreviewOp)],
    bounds: PreviewBounds<'_>,
    extensions: PreviewExtensions<'_>,
) -> Result<u64, PreviewRefusal> {
    with_chain(
        ChainInput {
            data,
            reader,
            root_table,
            steps: chain,
            file_limit_bytes: bounds.file_limit_bytes,
            extensions,
            geometry_always_xy: chain.iter().any(|(_, op)| op_needs_geometry_always_xy(op)),
        },
        bounds,
        |conn, last, refused, _| {
            if let Some((
                _,
                PreviewOp::Ddl {
                    inspect: None,
                    summary,
                    ..
                },
            )) = chain.last()
            {
                return Err(PreviewRefusal::Engine(summary.clone()));
            }
            let op = chain.last().map(|(_, op)| op);
            reading(conn, last, op, Scans::One, refused, |table| {
                count_rows(conn, table, refused)
            })
        },
    )
}

/// **The profile of `table`**, the root table or a table `chain` makes: its
/// row count and the profile of each of its columns, as [`crate::Session::profile_sources`]
/// measures a source's, recomputed from the data file on a connection of its
/// own on the same terms as [`preview_first_page_stoppable`].
///
/// The pass is the session's own, run over the preview's connection, so a
/// step's table is measured as the table the file opened as is. No type source
/// rides it: each column's [`crate::ColumnProfile::semantic`] is
/// [`crate::SemanticType::NotAsked`].
///
/// # Errors
///
/// As [`preview_first_page_stoppable`], with DuckDB's words in
/// [`PreviewRefusal::Engine`] when `table` cannot be described or measured,
/// which is how a table the chain does not make is refused.
pub fn preview_profile_stoppable(
    data: &Path,
    reader: FileReader,
    root_table: &str,
    chain: &[(String, PreviewOp)],
    table: &str,
    bounds: PreviewBounds<'_>,
    extensions: PreviewExtensions<'_>,
) -> Result<(u64, Vec<crate::ColumnProfile>), PreviewRefusal> {
    with_chain(
        ChainInput {
            data,
            reader,
            root_table,
            steps: chain,
            file_limit_bytes: bounds.file_limit_bytes,
            extensions,
            geometry_always_xy: chain.iter().any(|(_, op)| op_needs_geometry_always_xy(op)),
        },
        bounds,
        |conn, last, refused, refused_in| {
            let target = match chain.last() {
                Some((
                    name,
                    PreviewOp::Ddl {
                        inspect: None,
                        summary,
                        ..
                    },
                )) if name.eq_ignore_ascii_case(table) => {
                    return Err(PreviewRefusal::Engine(summary.clone()));
                }
                Some((name, op @ PreviewOp::Sink { .. })) if name.eq_ignore_ascii_case(table) => {
                    return reading(conn, last, Some(op), Scans::Many, refused, |rows| {
                        profile_of_table(conn, rows, refused_in)
                    });
                }
                Some((name, _)) if name.eq_ignore_ascii_case(table) => last,
                _ => table,
            };
            profile_of_table(conn, target, refused_in)
        },
    )
}

/// Inputs that travel together into [`with_chain`] and [`load_and_shut`].
struct ChainInput<'a> {
    data: &'a Path,
    reader: FileReader,
    root_table: &'a str,
    steps: &'a [(String, PreviewOp)],
    file_limit_bytes: u64,
    extensions: PreviewExtensions<'a>,
    geometry_always_xy: bool,
}

/// Extensions verified and loaded pre-lock on a preview connection.
#[derive(Debug, Default)]
pub(crate) struct LoadedPreviewExtensions {
    /// Every requested extension loaded pre-lock (lowercased).
    pub(crate) all: BTreeSet<String>,
    /// Subset loaded via `LOAD <ext> FROM query_farm;` (lowercased), so
    /// post-lock step SQL can strip `FROM query_farm` on those statements
    /// without re-reading the repository file on disk.
    pub(crate) query_farm: BTreeSet<String>,
    /// Loaded extension versions read from `system.main.duckdb_extensions()`
    /// before locking external access, so arc-generated models that record
    /// `(SELECT extension_version FROM duckdb_extensions() WHERE extension_name = '<ext>')`
    /// (such as `train-linear-model` with `stats_duck`) preview without
    /// touching the extensions directory post-lock.
    pub(crate) versions: std::collections::BTreeMap<String, String>,
    /// Whether `SET geometry_always_xy = true;` was applied pre-lock on this
    /// connection.
    pub(crate) geometry_always_xy: bool,
}

/// Loads extensions and `input.data`, shuts and locks the connection, makes
/// each step of `input.steps` as a table, and hands `read` the connection, the
/// last table's name, the map from a DuckDB error to a refusal, and the same
/// map from DuckDB's words. One watch of `bounds.deadline` and `bounds.stop`
/// covers the load, the steps and `read`.
fn with_chain<T>(
    input: ChainInput<'_>,
    bounds: PreviewBounds<'_>,
    read: impl FnOnce(
        &Connection,
        &str,
        &dyn Fn(duckdb::Error) -> PreviewRefusal,
        &dyn Fn(&str) -> PreviewRefusal,
    ) -> Result<T, PreviewRefusal>,
) -> Result<T, PreviewRefusal> {
    if bounds.stop.is_stopped() {
        return Err(PreviewRefusal::Superseded);
    }
    let bytes = size_within(input.data, bounds.file_limit_bytes)?;
    let conn = Connection::open_in_memory().map_err(|e| refusal(&e.to_string(), bytes))?;
    // Taken before any SQL runs, and dropped (stopping the watch) on every
    // way out of this function.
    let watch = Watchdog::start(&conn, bounds.deadline, bounds.stop.clone());
    let refused_in = |msg: &str| {
        watch
            .refusal(bounds.deadline)
            .unwrap_or_else(|| refusal(msg, bytes))
    };
    let refused = |e: duckdb::Error| refused_in(&e.to_string());
    let loaded = load_and_shut(&conn, &input, &refused, || watch.refusal(bounds.deadline))?;

    let mut previous = input.root_table.to_owned();
    for (name, op) in input.steps {
        make_step(
            &conn,
            &previous,
            name,
            op,
            &loaded.query_farm,
            &loaded.versions,
            loaded.geometry_always_xy,
            &refused,
        )?;
        match op {
            PreviewOp::Ddl {
                inspect: Some(target),
                ..
            } => previous = target.clone(),
            PreviewOp::Ddl { inspect: None, .. } | PreviewOp::Sink { .. } => {}
            _ => previous = name.clone(),
        }
    }

    let out = read(&conn, &previous, &refused, &refused_in)?;
    // An interrupt that landed between statements is not an error from any
    // of them, and the result it leaves is not to be trusted as complete.
    if let Some(why) = watch.refusal(bounds.deadline) {
        return Err(why);
    }
    Ok(out)
}

/// The size of `file` on disk, when it is within `limit` bytes.
fn size_within(file: &Path, limit: u64) -> Result<u64, PreviewRefusal> {
    let bytes = std::fs::metadata(file)
        .map_err(|e| PreviewRefusal::Engine(format!("{}: {e}", file.display())))?
        .len();
    if bytes > limit {
        return Err(PreviewRefusal::TooLarge { bytes });
    }
    Ok(bytes)
}

/// DuckDB reader table functions accepted inside a pre-shut `read-columnar`
/// local preview model. Multi-file table formats whose metadata can reference
/// arbitrary external paths or URLs (`delta_scan`, `iceberg_scan`) stay out of
/// pre-shut previews and run on `Run`.
const READ_COLUMNAR_FUNCS: &[&str] = &["read_parquet", "read_avro", "read_orc", "read_arrow"];

/// Sets the connection's limits, verifies and loads declared extensions, loads
/// `input.data` as `input.root_table`, each [`PreviewOp::ReadFile`] of
/// `input.steps`, and each AST-validated [`PreviewOp::ReadDelimited`],
/// [`PreviewOp::ListFiles`], [`PreviewOp::ReadColumnar`], or
/// [`PreviewOp::ReadLocal`] model ([`validate_local_file_model`]), then shuts the connection to what is
/// outside it and locks it shut. Every other step's text runs after the shut.
fn load_and_shut(
    conn: &Connection,
    input: &ChainInput<'_>,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
    watch_refusal: impl Fn() -> Option<PreviewRefusal>,
) -> Result<LoadedPreviewExtensions, PreviewRefusal> {
    // The limit and the spill before the load, so the load is held to them.
    conn.execute_batch(&format!(
        "SET memory_limit='{PREVIEW_MEMORY_LIMIT}'; SET max_temp_directory_size='0B';"
    ))
    .map_err(refused)?;
    let mut loaded = load_preview_extensions(conn, input.extensions, refused, watch_refusal)?;
    if input.geometry_always_xy && loaded.all.contains("spatial") {
        conn.execute_batch(GEOMETRY_ALWAYS_XY_LINE)
            .map_err(refused)?;
        loaded.geometry_always_xy = true;
    }
    let load = |table: &str, file: &Path, reader: FileReader| {
        let path = file.to_string_lossy().replace('\'', "''");
        conn.execute_batch(&format!(
            "CREATE TABLE {} AS SELECT * FROM {}('{path}');",
            quote(table),
            reader.function()
        ))
        .map_err(refused)
    };
    load(input.root_table, input.data, input.reader)?;
    for (name, op) in input.steps {
        match op {
            PreviewOp::ReadFile { path, reader } => {
                size_within(path, input.file_limit_bytes)?;
                load(name, path, *reader)?;
            }
            PreviewOp::ReadDelimited { path, model } => {
                size_within(path, input.file_limit_bytes)?;
                let validated = validate_local_file_model(
                    conn,
                    name,
                    model,
                    &["read_csv", "read_text"],
                    path,
                    &BTreeSet::new(),
                )?;
                conn.execute_batch(&validated.sql).map_err(refused)?;
                made_its_table(conn, name).map_err(|e| match e {
                    Some(e) => refused(e),
                    None => PreviewRefusal::Engine(no_table_of_its_name(name)),
                })?;
            }
            PreviewOp::ListFiles { path, model } => {
                let validated = validate_local_file_model(
                    conn,
                    name,
                    model,
                    &["read_blob"],
                    path,
                    &BTreeSet::new(),
                )?;
                if validated.selects_content {
                    check_list_files_size(
                        conn,
                        &validated.reader_arg,
                        input.file_limit_bytes,
                        refused,
                    )?;
                }
                conn.execute_batch(&validated.sql).map_err(refused)?;
                made_its_table(conn, name).map_err(|e| match e {
                    Some(e) => refused(e),
                    None => PreviewRefusal::Engine(no_table_of_its_name(name)),
                })?;
            }
            PreviewOp::ReadColumnar { path, model } => {
                let validated = validate_local_file_model(
                    conn,
                    name,
                    model,
                    READ_COLUMNAR_FUNCS,
                    path,
                    &loaded.all,
                )?;
                check_reader_path_size(
                    conn,
                    "read-columnar",
                    path,
                    &validated.reader_arg,
                    input.file_limit_bytes,
                    refused,
                )?;
                conn.execute_batch(&validated.sql).map_err(refused)?;
                made_its_table(conn, name).map_err(|e| match e {
                    Some(e) => refused(e),
                    None => PreviewRefusal::Engine(no_table_of_its_name(name)),
                })?;
            }
            PreviewOp::ReadLocal {
                reader,
                path,
                model,
            } => {
                let validated = validate_local_file_model(
                    conn,
                    name,
                    model,
                    &[reader.function()],
                    path,
                    &loaded.all,
                )?;
                check_reader_path_size(
                    conn,
                    reader.long_name(),
                    path,
                    &validated.reader_arg,
                    input.file_limit_bytes,
                    refused,
                )?;
                conn.execute_batch(&validated.sql).map_err(refused)?;
                made_its_table(conn, name).map_err(|e| match e {
                    Some(e) => refused(e),
                    None => PreviewRefusal::Engine(no_table_of_its_name(name)),
                })?;
            }
            _ => {}
        }
    }
    // Shut, and locked shut, before any other step's text runs.
    lock_preview_connection(conn, refused)?;
    Ok(loaded)
}

/// Shut external access, automatic extension install/load, and lock
/// configuration on `conn`.
pub(crate) fn lock_preview_connection(
    conn: &Connection,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<(), PreviewRefusal> {
    conn.execute_batch(
        "SET autoload_known_extensions = false; \
         SET autoinstall_known_extensions = false; \
         SET enable_external_access = false; \
         SET lock_configuration = true;",
    )
    .map_err(refused)
}

/// Core extensions statically compiled into DuckDB releases.
const STATIC_CORE_EXTENSIONS: &[&str] = &[
    "core_functions",
    "icu",
    "json",
    "parquet",
    "autocomplete",
    "shell",
];

/// Classified repository source of one requested preview extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClassifiedSource {
    Core,
    Community,
    QueryFarm,
}

/// One row from `system.main.duckdb_extensions()`.
#[derive(Debug)]
struct CatalogExtension {
    name: String,
    aliases: Vec<String>,
    installed: bool,
    install_mode: String,
    installed_from: String,
    install_path: Option<PathBuf>,
}

/// One row from `system.main.duckdb_extension_repositories()`.
#[derive(Debug)]
struct CatalogRepository {
    name: String,
    prefix: String,
    key_fingerprints: Vec<String>,
}

/// Extension search roots resolved from `conn`'s DuckDB settings.
#[derive(Debug)]
struct RepoSearchPaths {
    version: String,
    platform: String,
    roots: Vec<PathBuf>,
}

/// Whether `name` is a plain lowercase ASCII DuckDB extension identifier
/// (`[a-z][a-z0-9_]*`).
fn is_plain_extension_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn find_catalog_extension<'a>(
    catalog: &'a [CatalogExtension],
    name: &str,
) -> Option<&'a CatalogExtension> {
    catalog.iter().find(|ext| {
        ext.name.eq_ignore_ascii_case(name)
            || ext.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
    })
}

fn read_extension_catalog(
    conn: &Connection,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<Vec<CatalogExtension>, PreviewRefusal> {
    let mut stmt = conn
        .prepare(
            "SELECT extension_name, \
                    installed, \
                    coalesce(install_mode, ''), \
                    coalesce(installed_from, ''), \
                    coalesce(install_path, ''), \
                    array_to_string(coalesce(aliases, []::VARCHAR[]), ',') \
             FROM system.main.duckdb_extensions()",
        )
        .map_err(refused)?;
    let rows = stmt
        .query_map([], |r| {
            let name: String = r.get(0)?;
            let installed: bool = r.get(1)?;
            let install_mode: String = r.get(2)?;
            let installed_from: String = r.get(3)?;
            let install_path_raw: String = r.get(4)?;
            let aliases_raw: String = r.get(5)?;
            let aliases = aliases_raw
                .split(',')
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .map(str::to_string)
                .collect();
            let install_path = if install_path_raw.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(install_path_raw))
            };
            Ok(CatalogExtension {
                name,
                aliases,
                installed,
                install_mode,
                installed_from,
                install_path,
            })
        })
        .map_err(refused)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(refused)?;
    Ok(rows)
}

fn read_extension_repositories(
    conn: &Connection,
    watch_refusal: &dyn Fn() -> Option<PreviewRefusal>,
) -> Result<Vec<CatalogRepository>, PreviewRefusal> {
    let query = || -> Result<Vec<CatalogRepository>, duckdb::Error> {
        let mut stmt = conn.prepare(
            "SELECT repository_name, \
                    coalesce(prefix, ''), \
                    array_to_string(coalesce(key_fingerprints, []::VARCHAR[]), ',') \
             FROM system.main.duckdb_extension_repositories()",
        )?;
        stmt.query_map([], |r| {
            let name: String = r.get(0)?;
            let prefix: String = r.get(1)?;
            let keys_raw: String = r.get(2)?;
            let key_fingerprints = keys_raw
                .split(',')
                .map(str::trim)
                .filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case("null"))
                .map(str::to_string)
                .collect();
            Ok(CatalogRepository {
                name,
                prefix,
                key_fingerprints,
            })
        })?
        .collect::<Result<Vec<_>, _>>()
    };
    match query() {
        Ok(repos) => Ok(repos),
        Err(_) => {
            if let Some(why) = watch_refusal() {
                return Err(why);
            }
            // A corrupt or unreadable repository JSON file fails closed as an
            // empty repository list so `query_farm` reports ExtensionsMissing
            // rather than trusting unverified repository metadata.
            Ok(Vec::new())
        }
    }
}

fn expand_home_dir(dir: &str, home: Option<&str>) -> PathBuf {
    if let Some(home) = home {
        if dir == "~" {
            return PathBuf::from(home);
        }
        if let Some(rest) = dir.strip_prefix("~/").or_else(|| dir.strip_prefix("~\\")) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(dir)
}

fn read_repo_search_paths(
    conn: &Connection,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<Option<RepoSearchPaths>, PreviewRefusal> {
    let version: String = conn
        .query_row("SELECT version()", [], |r| r.get(0))
        .map_err(refused)?;
    let platform: String = conn
        .query_row("SELECT platform FROM pragma_platform()", [], |r| r.get(0))
        .map_err(refused)?;
    let mut ext_dirs: Vec<String> = Vec::new();
    if let Ok(mut stmt) =
        conn.prepare("SELECT unnest(current_setting('extension_directories')::VARCHAR[])")
    {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for dir in rows.flatten() {
                if !dir.trim().is_empty() {
                    ext_dirs.push(dir);
                }
            }
        }
    }
    let ext_dir_legacy: Option<String> = conn
        .query_row(
            "SELECT coalesce(current_setting('extension_directory'), '')",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .filter(|s| !s.trim().is_empty());
    let home_dir: Option<String> = conn
        .query_row(
            "SELECT coalesce(current_setting('home_directory'), '')",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .filter(|s| !s.trim().is_empty());
    let env_home = std::env::var("HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    let home = home_dir.as_deref().or(env_home.as_deref());
    let roots: Vec<PathBuf> = if !ext_dirs.is_empty() {
        ext_dirs
            .iter()
            .map(|dir| expand_home_dir(dir, home))
            .collect()
    } else if let Some(dir) = ext_dir_legacy {
        vec![expand_home_dir(&dir, home)]
    } else if let Some(home) = home {
        vec![PathBuf::from(home).join(".duckdb").join("extensions")]
    } else {
        return Ok(None);
    };
    Ok(Some(RepoSearchPaths {
        version,
        platform,
        roots,
    }))
}

fn query_farm_repo_valid(repos: &[CatalogRepository], vetted: &VettedPolicy) -> bool {
    if vetted.query_farm_prefix.is_empty() {
        return false;
    }
    let expected_keys: BTreeSet<String> = vetted
        .query_farm_key_fingerprints
        .iter()
        .map(|k| k.trim().to_ascii_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    if expected_keys.is_empty() {
        return false;
    }
    repos.iter().any(|repo| {
        if !repo.name.eq_ignore_ascii_case("query_farm") || repo.prefix != vetted.query_farm_prefix
        {
            return false;
        }
        let actual_keys: BTreeSet<String> = repo
            .key_fingerprints
            .iter()
            .map(|k| k.trim().to_ascii_lowercase())
            .filter(|k| !k.is_empty())
            .collect();
        actual_keys == expected_keys
    })
}

fn repo_extension_path(paths: &RepoSearchPaths, repo_alias: &str, name: &str) -> Option<PathBuf> {
    let file_name = format!("{name}.duckdb_extension");
    paths
        .roots
        .iter()
        .map(|root| {
            root.join(&paths.version)
                .join(&paths.platform)
                .join("repositories")
                .join(repo_alias)
                .join(&file_name)
        })
        .find(|candidate| candidate.is_file())
}

fn verify_extension_pin(name: &str, path: &Path, expected_pin: &str) -> Result<(), PreviewRefusal> {
    let actual = crate::semantic::hash_file_sha256(path).map_err(|e| {
        PreviewRefusal::ExtensionRefused(format!(
            "DuckDB extension {name}: could not read installed file {} to verify its pin: {e}",
            path.display()
        ))
    })?;
    if !actual.eq_ignore_ascii_case(expected_pin) {
        return Err(PreviewRefusal::ExtensionRefused(format!(
            "DuckDB extension {name}: pinned {expected_pin}, and the installed file {} hashes to \
             {actual}; run `arc upgrade {name}` to install and pin the current build",
            path.display()
        )));
    }
    Ok(())
}

fn classify_extension_name(
    raw_name: &str,
    vetted: &VettedPolicy,
    catalog: &[CatalogExtension],
) -> Result<(String, ClassifiedSource), PreviewRefusal> {
    let lower = raw_name.to_ascii_lowercase();
    if !is_plain_extension_name(&lower) {
        return Err(PreviewRefusal::ExtensionRefused(format!(
            "DuckDB extension '{raw_name}' is not a plain extension name and is not on the vetted list."
        )));
    }
    let source = if let Some((_, src)) = vetted
        .entries
        .iter()
        .find(|(entry_name, _)| entry_name.eq_ignore_ascii_case(&lower))
    {
        match src {
            VettedSource::Community => ClassifiedSource::Community,
            VettedSource::QueryFarm => ClassifiedSource::QueryFarm,
        }
    } else if STATIC_CORE_EXTENSIONS.contains(&lower.as_str())
        || find_catalog_extension(catalog, &lower).is_some_and(|ext| {
            ext.install_mode.eq_ignore_ascii_case("STATICALLY_LINKED")
                || !ext.installed
                || ext.installed_from.eq_ignore_ascii_case("core")
        })
    {
        ClassifiedSource::Core
    } else {
        return Err(PreviewRefusal::ExtensionRefused(format!(
            "DuckDB extension '{raw_name}' is not a DuckDB core extension and is not on the vetted list."
        )));
    };
    Ok((lower, source))
}

/// Classify, verify, and load every extension requested in `extensions` on
/// `conn` before any data file is read and before configuration is locked.
pub(crate) fn load_preview_extensions(
    conn: &Connection,
    extensions: PreviewExtensions<'_>,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
    watch_refusal: impl Fn() -> Option<PreviewRefusal>,
) -> Result<LoadedPreviewExtensions, PreviewRefusal> {
    if extensions.mode == Extensions::BuiltIn {
        conn.execute_batch(
            "SET autoinstall_known_extensions = false; SET autoload_known_extensions = false;",
        )
        .map_err(refused)?;
        if extensions.requests.is_empty() {
            return Ok(LoadedPreviewExtensions::default());
        }
        let mut to_load: Vec<String> = Vec::with_capacity(extensions.requests.len());
        for req in extensions.requests {
            let lower = req.name.to_ascii_lowercase();
            if !is_plain_extension_name(&lower) || !crate::extensions::is_built_in(&lower) {
                return Err(PreviewRefusal::ExtensionRefused(format!(
                    "This edition cannot load the DuckDB extension {}: it runs only the DuckDB \
                     extensions built into it.",
                    req.name
                )));
            }
            if !to_load.contains(&lower) {
                to_load.push(lower);
            }
        }
        let mut loaded = BTreeSet::new();
        for name in to_load {
            conn.execute_batch(&format!("LOAD {name};"))
                .map_err(refused)?;
            loaded.insert(name);
        }
        let versions = read_loaded_extension_versions(conn, &loaded);
        return Ok(LoadedPreviewExtensions {
            all: loaded,
            query_farm: BTreeSet::new(),
            versions,
            geometry_always_xy: false,
        });
    }

    if extensions.requests.is_empty() {
        return Ok(LoadedPreviewExtensions::default());
    }

    conn.execute_batch("SET autoinstall_known_extensions = false;")
        .map_err(refused)?;

    let catalog = read_extension_catalog(conn, refused)?;

    // Phase 1: Classify every requested extension before checking readiness or loading.
    let mut classified: Vec<(String, ClassifiedSource, Option<&str>)> =
        Vec::with_capacity(extensions.requests.len());
    for req in extensions.requests {
        let (lower, source) = classify_extension_name(&req.name, extensions.vetted, &catalog)?;
        classified.push((lower, source, req.pin_sha256.as_deref()));
    }

    let needs_query_farm = classified.iter().any(|(name, source, _)| {
        *source == ClassifiedSource::QueryFarm
            && !find_catalog_extension(&catalog, name)
                .is_some_and(|ext| ext.install_mode.eq_ignore_ascii_case("STATICALLY_LINKED"))
    });
    let (qf_valid, repo_paths) = if needs_query_farm {
        let repos = read_extension_repositories(conn, &watch_refusal)?;
        let valid = query_farm_repo_valid(&repos, extensions.vetted);
        let paths = read_repo_search_paths(conn, refused)?;
        (valid, paths)
    } else {
        (false, None)
    };

    // Phase 2: Check local readiness and SHA-256 pins without hitting the network.
    let mut missing: Vec<String> = Vec::new();
    let mut ready_to_load: Vec<(String, ClassifiedSource, bool)> = Vec::new();
    for (name, source, pin) in classified {
        let cat = find_catalog_extension(&catalog, &name);
        let is_static =
            cat.is_some_and(|ext| ext.install_mode.eq_ignore_ascii_case("STATICALLY_LINKED"));
        if is_static {
            if !ready_to_load.iter().any(|(n, _, _)| n == &name) {
                ready_to_load.push((name, source, true));
            }
            continue;
        }
        let local_path: Option<PathBuf> = match source {
            ClassifiedSource::Core => cat
                .filter(|ext| ext.installed && ext.installed_from.eq_ignore_ascii_case("core"))
                .and_then(|ext| match &ext.install_path {
                    Some(p) if p.is_file() => Some(p.clone()),
                    None => Some(PathBuf::new()),
                    Some(_) => None,
                }),
            ClassifiedSource::Community => cat
                .filter(|ext| ext.installed && ext.installed_from.eq_ignore_ascii_case("community"))
                .and_then(|ext| ext.install_path.as_ref().filter(|p| p.is_file()).cloned()),
            ClassifiedSource::QueryFarm => {
                if qf_valid {
                    repo_paths
                        .as_ref()
                        .and_then(|paths| repo_extension_path(paths, "query_farm", &name))
                } else {
                    None
                }
            }
        };
        let Some(path) = local_path else {
            if !missing.contains(&name) {
                missing.push(name);
            }
            continue;
        };
        if let Some(expected_pin) = pin {
            if !path.as_os_str().is_empty() {
                verify_extension_pin(&name, &path, expected_pin)?;
            }
        }
        if !ready_to_load.iter().any(|(n, _, _)| n == &name) {
            ready_to_load.push((name, source, false));
        }
    }

    if !missing.is_empty() {
        return Err(PreviewRefusal::ExtensionsMissing(missing));
    }

    // Phase 3: Load every verified extension before file reads and lock.
    let mut loaded = LoadedPreviewExtensions::default();
    for (name, source, is_static) in ready_to_load {
        if source == ClassifiedSource::QueryFarm && !is_static {
            conn.execute_batch(&format!("LOAD {name} FROM query_farm;"))
                .map_err(refused)?;
            loaded.query_farm.insert(name.clone());
        } else {
            conn.execute_batch(&format!("LOAD {name};"))
                .map_err(refused)?;
        }
        loaded.all.insert(name);
    }
    loaded.versions = read_loaded_extension_versions(conn, &loaded.all);
    Ok(loaded)
}

/// Read `extension_version` for each pre-loaded extension in `loaded_names`
/// before `enable_external_access` is turned off.
fn read_loaded_extension_versions(
    conn: &Connection,
    loaded_names: &BTreeSet<String>,
) -> std::collections::BTreeMap<String, String> {
    let mut versions = std::collections::BTreeMap::new();
    if loaded_names.is_empty() {
        return versions;
    }
    let Ok(mut stmt) = conn.prepare(
        "SELECT lower(extension_name), coalesce(extension_version, '') \
         FROM system.main.duckdb_extensions() \
         WHERE loaded",
    ) else {
        return versions;
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    else {
        return versions;
    };
    for (name, ver) in rows.flatten() {
        if loaded_names.contains(&name) {
            versions.insert(name, ver);
        }
    }
    versions
}

/// Inline pre-read `extension_version` literals for arc's
/// `duckdb_extensions()` version subquery (which otherwise scans the extension
/// repository directory and fails under `enable_external_access = false`).
///
/// Uses the SQL lexer so only executable version-subquery token spans are
/// replaced; single-quoted strings, dollar-quoted text, quoted identifiers,
/// and comments are left untouched.
pub(crate) fn inline_preloaded_extension_versions(
    sql: &str,
    loaded_versions: &std::collections::BTreeMap<String, String>,
) -> String {
    use crate::sql_ast::{is_code, is_punct, is_word, lex_sql, SqlToken, SqlTokenKind};

    if loaded_versions.is_empty() {
        return sql.to_string();
    }
    let code: Vec<SqlToken> = lex_sql(sql).into_iter().filter(is_code).collect();
    if code.len() < 12 {
        return sql.to_string();
    }
    let unquote_single = |tok: &SqlToken| -> Option<String> {
        if tok.kind != SqlTokenKind::String {
            return None;
        }
        let raw = &sql[tok.span.clone()];
        let inner = raw.strip_prefix('\'')?.strip_suffix('\'')?;
        Some(inner.replace("''", "'"))
    };
    let is_eq =
        |tok: &SqlToken| tok.kind == SqlTokenKind::Operator && &sql[tok.span.clone()] == "=";

    let mut replacements: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut i = 0;
    while i + 11 < code.len() {
        let matched = is_punct(sql, &code[i], "(")
            && is_word(sql, &code[i + 1], "SELECT")
            && is_word(sql, &code[i + 2], "extension_version")
            && is_word(sql, &code[i + 3], "FROM")
            && is_word(sql, &code[i + 4], "duckdb_extensions")
            && is_punct(sql, &code[i + 5], "(")
            && is_punct(sql, &code[i + 6], ")")
            && is_word(sql, &code[i + 7], "WHERE")
            && is_word(sql, &code[i + 8], "extension_name")
            && is_eq(&code[i + 9])
            && is_punct(sql, &code[i + 11], ")");
        if matched {
            if let Some(ext) = unquote_single(&code[i + 10]) {
                if let Some(version) = loaded_versions.get(&ext.to_ascii_lowercase()) {
                    let literal = format!("'{}'", version.replace('\'', "''"));
                    replacements.push((code[i].span.start..code[i + 11].span.end, literal));
                    i += 12;
                    continue;
                }
            }
        }
        i += 1;
    }
    if replacements.is_empty() {
        return sql.to_string();
    }
    let mut out = sql.to_string();
    for (span, literal) in replacements.into_iter().rev() {
        out.replace_range(span, &literal);
    }
    out
}

/// Prepare arc-generated model SQL for execution on a locked preview
/// connection: strip `FROM query_farm` on pre-loaded Query.Farm extensions,
/// strip pre-applied `SET geometry_always_xy = true;`, and inline pre-read
/// `extension_version` literals.
fn prepare_preview_model_sql(
    model: &str,
    loaded_query_farm: &BTreeSet<String>,
    loaded_versions: &std::collections::BTreeMap<String, String>,
    geometry_always_xy: bool,
) -> String {
    let stripped = crate::extensions::strip_preloaded_query_farm_from(model, loaded_query_farm);
    let stripped = if geometry_always_xy {
        strip_geometry_always_xy(&stripped)
    } else {
        stripped
    };
    inline_preloaded_extension_versions(&stripped, loaded_versions)
}

/// Makes the step `name` as a table: `op` over `previous`, the table made just
/// before it. A [`PreviewOp::ReadFile`] was loaded by [`load_and_shut`] and is
/// left as it is. A [`PreviewOp::Sink`] makes no table: its query is checked here
/// and run when its own rows are read.
#[allow(clippy::too_many_arguments)]
pub(crate) fn make_step(
    conn: &Connection,
    previous: &str,
    name: &str,
    op: &PreviewOp,
    loaded_query_farm: &BTreeSet<String>,
    loaded_versions: &std::collections::BTreeMap<String, String>,
    geometry_always_xy: bool,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<(), PreviewRefusal> {
    let create = match op {
        PreviewOp::Where(condition) => {
            one_statement(crate::condition_statement_count(&format!(
                "(\n{condition}\n)"
            )))?;
            format!(
                "CREATE TABLE {} AS SELECT * FROM {} WHERE (\n{condition}\n);",
                quote(name),
                quote(previous)
            )
        }
        PreviewOp::OrderBy(order) => {
            one_statement(crate::order_statement_count(&format!("{order}\n, 1")))?;
            format!(
                "CREATE TABLE {} AS SELECT * FROM {} ORDER BY \n{order}\n;",
                quote(name),
                quote(previous)
            )
        }
        PreviewOp::Statement(sql) => {
            crate::read_only_statement(sql).map_err(PreviewRefusal::Engine)?;
            // No `;` after the text: it may end in one, or in a `--`
            // comment that would swallow it.
            format!("CREATE TABLE {} AS\n{sql}", quote(name))
        }
        // arc's model names the table it makes and the tables it reads.
        PreviewOp::Model(model) => prepare_preview_model_sql(
            model,
            loaded_query_farm,
            loaded_versions,
            geometry_always_xy,
        ),
        PreviewOp::Ddl { model, inspect, .. } => {
            let sql = prepare_preview_model_sql(
                model,
                loaded_query_farm,
                loaded_versions,
                geometry_always_xy,
            );
            conn.execute_batch(&sql).map_err(refused)?;
            if let Some(target) = inspect {
                made_its_table(conn, target).map_err(|e| match e {
                    Some(e) => refused(e),
                    None => PreviewRefusal::Engine(no_table_of_its_name(target)),
                })?;
            }
            return Ok(());
        }
        PreviewOp::ReadFile { .. }
        | PreviewOp::ReadDelimited { .. }
        | PreviewOp::ListFiles { .. }
        | PreviewOp::ReadColumnar { .. }
        | PreviewOp::ReadLocal { .. } => return Ok(()),
        PreviewOp::Sink { preview_sql, .. } => {
            return crate::read_only_statement(preview_sql).map_err(PreviewRefusal::Engine)
        }
        PreviewOp::NotPreviewed(why) => return Err(PreviewRefusal::Engine(why.clone())),
    };
    conn.execute_batch(&create).map_err(refused)?;
    if matches!(op, PreviewOp::Model(_)) {
        made_its_table(conn, name).map_err(|e| match e {
            Some(e) => refused(e),
            None => PreviewRefusal::Engine(no_table_of_its_name(name)),
        })?;
    }
    Ok(())
}

/// What one read of a [`WarmPreview`] found.
#[derive(Debug)]
pub struct WarmPage {
    /// The step's first rows, in the order they were made.
    pub batches: Vec<RecordBatch>,
    /// How many rows the step's table holds.
    pub rows: u64,
    /// How many rows the table the step is on holds; 0 for a step on no table.
    pub rows_in: u64,
    /// Each column of the step's table with how many of its values are
    /// missing, in the table's order.
    pub missing: Vec<(String, u64)>,
}

/// **A preview connection kept open while one step is being made**, so each
/// edit of that step runs the step alone.
///
/// [`WarmPreview::open`] loads the data file and makes the steps the draft
/// reads once, on the terms the cold reads hold to: a connection of its own,
/// the files held to the size limit, the memory limit with spilling off,
/// AST-validated `read-delimited`/`list-files` loads before the shut, and
/// external access shut and locked before any other step's text runs. Each
/// [`WarmPreview::read`] then makes the draft's table from what is there and
/// reads it, under the deadline and a [`PreviewStop`] of its own.
///
/// The connection holds the table whole, so a draft that aggregates is
/// computed over its rows and not over a sample of them: the counts a preview
/// shows are the ones a run would give for the file as it was when the draft
/// was started. A change to the file after that is not seen
/// (`the_table_is_loaded_once_and_each_read_runs_only_the_draft` in
/// `tests/warm_preview.rs`).
pub struct WarmPreview {
    pub(crate) conn: Connection,
    pub(crate) root_table: String,
    /// The tables the open made, case folded: the root and each step of the
    /// upstream chain. A draft may read them and may not be named for one.
    pub(crate) made: Vec<String>,
    pub(crate) bytes: u64,
    /// The table the last read made, dropped before the next.
    pub(crate) drafted: Option<String>,
    /// The last table the open made, which a chain read's first step reads,
    /// with the last step the open was given, if it was given one.
    pub(crate) top: (String, Option<(String, PreviewOp)>),
    /// The tables chain reads have made after the open and not dropped, in
    /// the order they were made: a later chain read that asks for one of
    /// them, made the same way over the same table, reads it as it is.
    pub(crate) extras: Vec<Extra>,
    /// The names of the steps each of the last [`KEPT_READS`] chain reads
    /// asked for, the newest last. A table none of them asked for is
    /// dropped.
    pub(crate) asked: std::collections::VecDeque<Vec<String>>,
    /// The DuckDB extensions verified and loaded before this connection was
    /// locked (lowercased).
    pub(crate) loaded_extensions: BTreeSet<String>,
    /// Subset of `loaded_extensions` loaded from `query_farm` (lowercased), so
    /// post-lock draft SQL can strip `FROM query_farm` on those statements.
    pub(crate) loaded_query_farm: BTreeSet<String>,
    /// Versions of pre-loaded extensions captured before locking external access.
    pub(crate) loaded_versions: std::collections::BTreeMap<String, String>,
    /// Whether `SET geometry_always_xy = true;` was applied pre-lock on this
    /// connection.
    pub(crate) geometry_always_xy: bool,
    /// Multi-step Protocol database preview state, populated by
    /// `WarmPreview::open_from_protocol_db`.
    pub(crate) protocol: Option<crate::step_preview::ProtocolPreviewState>,
}

/// How many of the last chain reads are looked at for the tables they asked
/// for: a table none of them asked for is dropped, so it outlasts three reads
/// in a row that do not ask for it and goes at the fourth. Four reads are the
/// typed statement form's read, which makes the statement, then its filter's
/// count and page, then profiles the statement.
const KEPT_READS: usize = 4;

/// A table a chain read made after the open: its name, the step that made it,
/// and the table that step read.
#[derive(Debug)]
pub(crate) struct Extra {
    name: String,
    op: PreviewOp,
    previous: String,
}

impl Extra {
    /// Whether this table may have been made from `table`: the step read it,
    /// or the step's text names it (a statement or a model reads tables by
    /// name, so a mention is read as a use, which may remake a table that
    /// did not need it but never keeps one that did). A name of letters,
    /// digits and underscores is a mention where it stands as a whole word;
    /// any other name, wherever its text appears.
    fn may_read(&self, table: &str) -> bool {
        if self.previous.eq_ignore_ascii_case(table) {
            return true;
        }
        let (PreviewOp::Statement(text)
        | PreviewOp::Model(text)
        | PreviewOp::Ddl { model: text, .. }) = &self.op
        else {
            return false;
        };
        let word = |c: char| c.is_alphanumeric() || c == '_';
        if table.chars().all(word) {
            text.split(|c: char| !word(c))
                .any(|w| w.eq_ignore_ascii_case(table))
        } else {
            text.to_lowercase().contains(&table.to_lowercase())
        }
    }
}

impl std::fmt::Debug for WarmPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarmPreview")
            .field("root_table", &self.root_table)
            .finish_non_exhaustive()
    }
}

impl WarmPreview {
    /// Load `data` as `root_table`, and each [`PreviewOp::ReadFile`] of
    /// `upstream`; shut the connection and lock it; then make each other step
    /// of `upstream`, in order, each over the one before it.
    ///
    /// # Errors
    ///
    /// As [`preview_first_page`], for a file over `file_limit` bytes, a load or
    /// a step DuckDB refuses, or an open still running at [`PREVIEW_DEADLINE`].
    pub fn open(
        data: &Path,
        reader: FileReader,
        root_table: &str,
        upstream: &[(String, PreviewOp)],
        file_limit: u64,
    ) -> Result<Self, PreviewRefusal> {
        Self::open_stoppable(
            data,
            reader,
            root_table,
            upstream,
            file_limit,
            &PreviewStop::default(),
            PreviewExtensions::none(),
        )
    }

    /// [`WarmPreview::open`] that also ends when `stop` is stopped, as
    /// [`PreviewRefusal::Superseded`]: a draft dropped while its table is
    /// still loading lets go of the load
    /// (`an_open_that_is_stopped_ends_as_superseded` in
    /// `tests/warm_preview.rs`). Any extensions named in `extensions` are
    /// verified and loaded before files are read and before configuration is
    /// locked.
    ///
    /// # Errors
    ///
    /// As [`WarmPreview::open`], [`PreviewRefusal::Superseded`] for an open
    /// stopped through `stop`, [`PreviewRefusal::ExtensionsMissing`], and
    /// [`PreviewRefusal::ExtensionRefused`].
    pub fn open_stoppable(
        data: &Path,
        reader: FileReader,
        root_table: &str,
        upstream: &[(String, PreviewOp)],
        file_limit: u64,
        stop: &PreviewStop,
        extensions: PreviewExtensions<'_>,
    ) -> Result<Self, PreviewRefusal> {
        let geometry_always_xy = upstream
            .iter()
            .any(|(_, op)| op_needs_geometry_always_xy(op));
        Self::open_stoppable_with_xy(
            data,
            reader,
            root_table,
            upstream,
            file_limit,
            stop,
            extensions,
            geometry_always_xy,
        )
    }

    /// [`WarmPreview::open_stoppable`] with explicit control over whether
    /// `SET geometry_always_xy = true;` is applied before locking the
    /// connection.
    ///
    /// # Errors
    ///
    /// As [`WarmPreview::open_stoppable`].
    #[allow(clippy::too_many_arguments)]
    pub fn open_stoppable_with_xy(
        data: &Path,
        reader: FileReader,
        root_table: &str,
        upstream: &[(String, PreviewOp)],
        file_limit: u64,
        stop: &PreviewStop,
        extensions: PreviewExtensions<'_>,
        geometry_always_xy: bool,
    ) -> Result<Self, PreviewRefusal> {
        if stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        let bytes = size_within(data, file_limit)?;
        let conn = Connection::open_in_memory().map_err(|e| refusal(&e.to_string(), bytes))?;
        let mut previous = root_table.to_owned();
        let mut made: std::collections::BTreeSet<String> =
            std::iter::once(root_table.to_lowercase()).collect();
        let loaded = {
            let watch = Watchdog::start(&conn, PREVIEW_DEADLINE, stop.clone());
            let refused = |e: duckdb::Error| {
                watch
                    .refusal(PREVIEW_DEADLINE)
                    .unwrap_or_else(|| refusal(&e.to_string(), bytes))
            };
            let input = ChainInput {
                data,
                reader,
                root_table,
                steps: upstream,
                file_limit_bytes: file_limit,
                extensions,
                geometry_always_xy,
            };
            let loaded =
                load_and_shut(&conn, &input, &refused, || watch.refusal(PREVIEW_DEADLINE))?;
            for (name, op) in upstream {
                make_step(
                    &conn,
                    &previous,
                    name,
                    op,
                    &loaded.query_farm,
                    &loaded.versions,
                    loaded.geometry_always_xy,
                    &refused,
                )?;
                match op {
                    PreviewOp::Ddl {
                        inspect: Some(target),
                        ..
                    } => {
                        previous = target.clone();
                        made.insert(target.to_lowercase());
                    }
                    PreviewOp::Ddl { inspect: None, .. } | PreviewOp::Sink { .. } => {}
                    _ => {
                        previous = name.clone();
                        made.insert(name.to_lowercase());
                    }
                }
            }
            if let Some(why) = watch.refusal(PREVIEW_DEADLINE) {
                return Err(why);
            }
            loaded
        };
        if upstream
            .iter()
            .any(|(_, op)| matches!(op, PreviewOp::Ddl { .. }))
        {
            if let Ok(live) = live_relations(&conn) {
                made = live;
            }
        }
        let top = (previous, upstream.last().cloned());
        Ok(Self {
            conn,
            root_table: root_table.to_owned(),
            made: made.into_iter().collect(),
            bytes,
            drafted: None,
            top,
            extras: Vec::new(),
            asked: std::collections::VecDeque::new(),
            loaded_extensions: loaded.all,
            loaded_query_farm: loaded.query_farm,
            loaded_versions: loaded.versions,
            geometry_always_xy: loaded.geometry_always_xy,
            protocol: None,
        })
    }

    /// Whether `SET geometry_always_xy = true;` was applied before this warm
    /// connection locked.
    #[must_use]
    pub fn has_geometry_always_xy(&self) -> bool {
        self.geometry_always_xy
    }

    /// The DuckDB extensions verified and loaded before this warm connection
    /// was locked, in lowercase canonical order.
    #[must_use]
    pub fn loaded_extensions(&self) -> &BTreeSet<String> {
        &self.loaded_extensions
    }

    /// Whether every extension in `required` was already loaded on this warm
    /// connection before it was locked (compared ASCII case-insensitively).
    #[must_use]
    pub fn has_extensions(&self, required: &[PreviewExtensionRequest]) -> bool {
        required.iter().all(|req| {
            self.loaded_extensions
                .contains(&req.name.to_ascii_lowercase())
        })
    }

    /// **The first `limit` rows of the last step of `steps`**, made on this
    /// connection after what [`WarmPreview::open`] made, as
    /// [`preview_first_page_stoppable`] reads them from the file: the first of
    /// `steps` reads the last table the open made, and each other the one
    /// before it. Only the steps are run; the file is not loaded again.
    ///
    /// The tables a chain read makes stay while one of the last four chain
    /// reads asked for them, and until a step of the same name is made another
    /// way, when that table and every table made from it go. A
    /// later read of a step made the same way over the same table reads it as
    /// it is, so two chains under names of their own, such as a statement and
    /// a filter beside it, are each made once
    /// (`a_chain_read_reuses_the_steps_the_last_one_made` in
    /// `tests/warm_preview.rs`).
    ///
    /// # Errors
    ///
    /// As [`WarmPreview::read`]: a step named for a table the open made, or a
    /// [`PreviewOp::ReadFile`], is refused
    /// (`a_chain_read_refuses_a_table_the_open_made_and_a_file` in
    /// `tests/warm_preview.rs`).
    pub fn chain_page(
        &mut self,
        steps: &[(String, PreviewOp)],
        limit: u64,
        stop: &PreviewStop,
    ) -> Result<Vec<RecordBatch>, PreviewRefusal> {
        let op = self.last_step(steps).map(|(_, op)| op);
        self.on_chain(steps, stop, |conn, last, refused, _| {
            first_page(conn, last, op.as_ref(), limit, refused)
        })
    }

    /// **The number of rows in the last step of `steps`**, made as
    /// [`WarmPreview::chain_page`] makes it.
    ///
    /// # Errors
    ///
    /// As [`WarmPreview::chain_page`].
    pub fn chain_row_count(
        &mut self,
        steps: &[(String, PreviewOp)],
        stop: &PreviewStop,
    ) -> Result<u64, PreviewRefusal> {
        let op = self.last_step(steps).map(|(_, op)| op);
        self.on_chain(steps, stop, |conn, last, refused, _| {
            reading(conn, last, op.as_ref(), Scans::One, refused, |table| {
                count_rows(conn, table, refused)
            })
        })
    }

    /// Which column of the loaded table `loaded` each column of the last of
    /// `steps` is taken from, asked after the read that made them. `steps` are
    /// those after the load.
    #[must_use]
    pub fn column_sources(&self, loaded: &str, steps: &[(String, PreviewOp)]) -> ColumnSources {
        column_sources(&self.conn, loaded, steps)
    }

    /// **The profile of `table`**, a table the open or `steps` makes, with
    /// `steps` made as [`WarmPreview::chain_page`] makes them, measured as
    /// [`preview_profile_stoppable`] measures it.
    ///
    /// # Errors
    ///
    /// As [`WarmPreview::chain_page`], and as [`preview_profile_stoppable`]
    /// when `table` cannot be measured.
    pub fn chain_profile(
        &mut self,
        steps: &[(String, PreviewOp)],
        table: &str,
        stop: &PreviewStop,
    ) -> Result<(u64, Vec<crate::ColumnProfile>), PreviewRefusal> {
        let sink = self.last_step(steps).filter(|(name, op)| {
            name.eq_ignore_ascii_case(table) && matches!(op, PreviewOp::Sink { .. })
        });
        let sink = sink.map(|(_, op)| op);
        self.on_chain(steps, stop, |conn, _, refused, refused_in| {
            reading(conn, table, sink.as_ref(), Scans::Many, refused, |table| {
                profile_of_table(conn, table, refused_in)
            })
        })
    }

    /// The step whose rows a chain read of `steps` reads: the last of them, or
    /// the last step the open made when there are none.
    fn last_step(&self, steps: &[(String, PreviewOp)]) -> Option<(String, PreviewOp)> {
        steps.last().or(self.top.1.as_ref()).cloned()
    }

    /// Makes `steps` after what the open made, as [`WarmPreview::chain_page`]
    /// says, reading as it is each table already made the same way over the
    /// same table, then hands
    /// `read` the connection, the last table's name and the two maps to a
    /// refusal, under one watch of [`PREVIEW_DEADLINE`] and `stop`. A read
    /// that fails has any transaction a model left open rolled back, as
    /// [`WarmPreview::read`] does.
    fn on_chain<T>(
        &mut self,
        steps: &[(String, PreviewOp)],
        stop: &PreviewStop,
        read: impl FnOnce(
            &Connection,
            &str,
            &dyn Fn(duckdb::Error) -> PreviewRefusal,
            &dyn Fn(&str) -> PreviewRefusal,
        ) -> Result<T, PreviewRefusal>,
    ) -> Result<T, PreviewRefusal> {
        // A read stopped before it starts leaves the tables as they are.
        if stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        let bytes = self.bytes;
        let (out, fired) = {
            let watch = Watchdog::start(&self.conn, PREVIEW_DEADLINE, stop.clone());
            let refused_in = |msg: &str| {
                watch
                    .refusal(PREVIEW_DEADLINE)
                    .unwrap_or_else(|| refusal(msg, bytes))
            };
            let refused = |e: duckdb::Error| refused_in(&e.to_string());
            let out = self
                .make_extras(steps, &refused)
                .and_then(|last| read(&self.conn, &last, &refused, &refused_in));
            (out, watch.refusal(PREVIEW_DEADLINE))
        };
        // As in `read`: the watch is over before the rollback.
        if out.is_err() || fired.is_some() {
            clear_failed_read(&self.conn);
        }
        let out = out?;
        match fired {
            Some(why) => Err(why),
            None => Ok(out),
        }
    }

    /// Makes each step of `steps` that is not already made the same way over
    /// the same table, after dropping the table of its name and the tables
    /// made from it, and returns the last table's name.
    fn make_extras(
        &mut self,
        steps: &[(String, PreviewOp)],
        refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
    ) -> Result<String, PreviewRefusal> {
        for (name, op) in steps {
            self.may_make(name, op)?;
        }
        if let Some(last) = self.drafted.take() {
            drop_relation(&self.conn, &last, refused)?;
        }
        self.drop_left_under_sinks(steps, refused)?;
        let mut previous = self.top.0.clone();
        for (name, op) in steps {
            if matches!(op, PreviewOp::Sink { .. }) {
                make_step(
                    &self.conn,
                    &previous,
                    name,
                    op,
                    &self.loaded_query_farm,
                    &self.loaded_versions,
                    self.geometry_always_xy,
                    refused,
                )?;
                continue;
            }
            let made = self.extras.iter().any(|extra| {
                extra.name.eq_ignore_ascii_case(name)
                    && extra.op == *op
                    && extra.previous.eq_ignore_ascii_case(&previous)
            });
            if !made {
                self.drop_extra(name, refused)?;
                make_step(
                    &self.conn,
                    &previous,
                    name,
                    op,
                    &self.loaded_query_farm,
                    &self.loaded_versions,
                    self.geometry_always_xy,
                    refused,
                )?;
                self.extras.push(Extra {
                    name: name.clone(),
                    op: op.clone(),
                    previous: previous.clone(),
                });
            }
            previous.clone_from(name);
        }
        self.asked
            .push_back(steps.iter().map(|(name, _)| name.clone()).collect());
        while self.asked.len() > KEPT_READS {
            self.asked.pop_front();
        }
        let asked = &self.asked;
        let wanted = |table: &str| {
            asked
                .iter()
                .flatten()
                .any(|name| name.eq_ignore_ascii_case(table))
        };
        // A table made from one dropped here holds its rows still, so only the
        // unwanted table goes; the tables made from it go when it is remade.
        let (kept, unwanted): (Vec<Extra>, Vec<Extra>) = std::mem::take(&mut self.extras)
            .into_iter()
            .partition(|extra| wanted(&extra.name));
        self.extras = kept;
        for extra in unwanted {
            drop_relation(&self.conn, &extra.name, refused)?;
        }
        Ok(previous)
    }

    /// Drops each table an earlier read left under the name of a sink in
    /// `steps`, since a sink makes none to take its place. It runs before any
    /// of `steps` is made, because the tables they make are the ones a sink's
    /// query reads. A name another of `steps` makes a table under is left to
    /// that step.
    fn drop_left_under_sinks(
        &mut self,
        steps: &[(String, PreviewOp)],
        refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
    ) -> Result<(), PreviewRefusal> {
        let is_sink = |op: &PreviewOp| matches!(op, PreviewOp::Sink { .. });
        if !steps.iter().any(|(_, op)| is_sink(op)) {
            return Ok(());
        }
        let live = live_relations(&self.conn).map_err(refused)?;
        for (name, _) in steps.iter().filter(|(_, op)| is_sink(op)) {
            let folded = name.to_lowercase();
            let remade = steps
                .iter()
                .any(|(other, op)| !is_sink(op) && other.eq_ignore_ascii_case(name));
            if live.contains(&folded) && !remade && !self.made.contains(&folded) {
                self.drop_extra(name, refused)?;
            }
        }
        Ok(())
    }

    /// Drops the table `name`, whether or not a chain read made it (a failed
    /// read may have left one), and every table chain reads made from it.
    fn drop_extra(
        &mut self,
        name: &str,
        refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
    ) -> Result<(), PreviewRefusal> {
        let mut gone = vec![name.to_owned()];
        let mut next = 0;
        while let Some(table) = gone.get(next).cloned() {
            for extra in &self.extras {
                let dropped = gone.iter().any(|g| g.eq_ignore_ascii_case(&extra.name));
                if !dropped && extra.may_read(&table) {
                    gone.push(extra.name.clone());
                }
            }
            next += 1;
        }
        self.extras
            .retain(|extra| !gone.iter().any(|g| g.eq_ignore_ascii_case(&extra.name)));
        for table in gone.iter().rev() {
            drop_relation(&self.conn, table, refused)?;
        }
        Ok(())
    }

    /// Drops every table chain reads made.
    fn drop_extras(
        &mut self,
        refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
    ) -> Result<(), PreviewRefusal> {
        self.asked.clear();
        for extra in std::mem::take(&mut self.extras).iter().rev() {
            drop_relation(&self.conn, &extra.name, refused)?;
        }
        Ok(())
    }

    /// Refuses a step this connection does not make after it opens: one that
    /// reads a file, or one named for a table the open made. A sink makes no
    /// table, so its name stands in no table's place.
    fn may_make(&self, name: &str, op: &PreviewOp) -> Result<(), PreviewRefusal> {
        if matches!(
            op,
            PreviewOp::ReadFile { .. }
                | PreviewOp::ReadDelimited { .. }
                | PreviewOp::ListFiles { .. }
                | PreviewOp::ReadColumnar { .. }
                | PreviewOp::ReadLocal { .. }
        ) {
            return Err(PreviewRefusal::Engine(
                "a file is read when the preview opens, and not after".to_owned(),
            ));
        }
        if !matches!(op, PreviewOp::Sink { .. }) && self.made.contains(&name.to_lowercase()) {
            return Err(PreviewRefusal::Engine(format!(
                "{name} is a table this step reads from, so the step cannot be previewed under that name"
            )));
        }
        Ok(())
    }

    /// Make the step `name` by running `op` over what [`WarmPreview::open`]
    /// made, with the table the last read made dropped first, and read its
    /// first `limit` rows, its row count, the row count of `on`, the table it
    /// is on, and each column's count of missing values.
    ///
    /// An `op` that reads the table before it, a condition or an order, reads
    /// `on`, or the root table when `on` is `None`. A read that fails inside a
    /// transaction arc's model opened has that transaction rolled back, so the
    /// next read starts clean.
    ///
    /// A [`PreviewOp::Sink`] makes no table: its query is read as it stands.
    ///
    /// Any other step named for a table the open made, in any case, is refused before
    /// a table is dropped: making it would replace a table the draft's later
    /// reads stand on.
    ///
    /// # Errors
    ///
    /// As [`preview_first_page_stoppable`], against [`PREVIEW_DEADLINE`].
    pub fn read(
        &mut self,
        name: &str,
        on: Option<&str>,
        op: &PreviewOp,
        limit: u64,
        stop: &PreviewStop,
    ) -> Result<WarmPage, PreviewRefusal> {
        if stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        let bytes = self.bytes;
        let (page, fired) = {
            let watch = Watchdog::start(&self.conn, PREVIEW_DEADLINE, stop.clone());
            let refused = |e: duckdb::Error| {
                watch
                    .refusal(PREVIEW_DEADLINE)
                    .unwrap_or_else(|| refusal(&e.to_string(), bytes))
            };
            let page = self.read_watched(name, on, op, limit, &refused);
            (page, watch.refusal(PREVIEW_DEADLINE))
        };
        // The watch is over before the rollback: a watch that fired goes on
        // interrupting the connection until it is dropped, and a rollback it
        // interrupted would leave the next read inside this one's transaction.
        if page.is_err() || fired.is_some() {
            clear_failed_read(&self.conn);
        }
        let page = page?;
        match fired {
            Some(why) => Err(why),
            None => Ok(page),
        }
    }

    fn read_watched(
        &mut self,
        name: &str,
        on: Option<&str>,
        op: &PreviewOp,
        limit: u64,
        refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
    ) -> Result<WarmPage, PreviewRefusal> {
        self.may_make(name, op)?;
        self.drop_extras(refused)?;
        if let Some(last) = self.drafted.take() {
            drop_relation(&self.conn, &last, refused)?;
        }
        if matches!(op, PreviewOp::Sink { .. }) {
            return reading(&self.conn, name, Some(op), Scans::Many, refused, |rows| {
                warm_page_of(&self.conn, rows, on, limit, refused)
            });
        }
        // Noted before the step runs, so a table a failed read left is
        // dropped by the next.
        self.drafted = Some(name.to_owned());
        drop_relation(&self.conn, name, refused)?;
        let previous = on.unwrap_or(&self.root_table).to_owned();
        make_step(
            &self.conn,
            &previous,
            name,
            op,
            &self.loaded_query_farm,
            &self.loaded_versions,
            self.geometry_always_xy,
            refused,
        )?;

        warm_page_of(&self.conn, name, on, limit, refused)
    }

    /// Whether the warm connection already holds `table` (case-insensitively).
    #[must_use]
    pub fn has_table(&self, table: &str) -> bool {
        self.made.contains(&table.to_lowercase())
    }

    /// Run a `manage-ddl` draft inside a rolled-back transaction on the warm
    /// connection so each form edit avoids reloading the root data file while
    /// leaving the warm connection's tables intact.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn read_ddl(
        &mut self,
        op: &PreviewOp,
        limit: u64,
        stop: &PreviewStop,
    ) -> Result<Option<WarmPage>, PreviewRefusal> {
        if stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        let (model, inspect) = match op {
            PreviewOp::Ddl { model, inspect, .. } => (model.as_str(), inspect.as_deref()),
            PreviewOp::NotPreviewed(why) => return Err(PreviewRefusal::Engine(why.clone())),
            _ => {
                return Err(PreviewRefusal::Engine(
                    "DDL preview expects a manage-ddl operation".to_owned(),
                ))
            }
        };
        let bytes = self.bytes;
        let deadline = PREVIEW_DEADLINE;
        let (out, fired) = {
            let watch = Watchdog::start(&self.conn, deadline, stop.clone());
            let refused = |e: duckdb::Error| {
                watch
                    .refusal(deadline)
                    .unwrap_or_else(|| refusal(&e.to_string(), bytes))
            };
            let out = self.drop_extras(&refused).and_then(|()| {
                if let Some(last) = self.drafted.take() {
                    drop_relation(&self.conn, &last, &refused)?;
                }
                self.conn
                    .execute_batch("BEGIN TRANSACTION;")
                    .map_err(&refused)?;
                let sql = prepare_preview_model_sql(
                    model,
                    &self.loaded_query_farm,
                    &self.loaded_versions,
                    self.geometry_always_xy,
                );
                self.conn.execute_batch(&sql).map_err(&refused)?;
                match inspect {
                    Some(target) => {
                        made_its_table(&self.conn, target).map_err(|e| match e {
                            Some(e) => refused(e),
                            None => PreviewRefusal::Engine(no_table_of_its_name(target)),
                        })?;
                        warm_page_of_in_tx(&self.conn, target, None, limit, &refused).map(Some)
                    }
                    None => Ok(None),
                }
            });
            (out, watch.refusal(deadline))
        };
        // Drop the watch before rolling back: a watch that fired goes on
        // interrupting the connection until it is dropped, and an interrupted
        // rollback would leave the next read inside this transaction.
        let _ = self.conn.execute_batch("ROLLBACK;");
        let out = out?;
        if let Some(why) = fired {
            return Err(why);
        }
        Ok(out)
    }

    /// Sample bounded per-column uniqueness and pairwise distinct-value overlap
    /// between `req.left_table` and `req.right_table` on this warm connection.
    ///
    /// Both tables must already exist on the connection; when either is absent
    /// this returns [`PreviewRefusal::Engine`] so callers can distinguish
    /// unavailable sampling from measured zero overlap. All scans and distinct
    /// samples are bounded and deterministic so default join-key ranking never
    /// stalls on wide or large tables.
    ///
    /// # Errors
    ///
    /// Returns [`PreviewRefusal::Superseded`] when `stop` fires,
    /// [`PreviewRefusal::Engine`] when either table is missing from the warm
    /// connection, or [`PreviewRefusal::TookTooLong`] if the initial schema or
    /// uniqueness scan exceeds the 5-second sampling deadline (if the deadline
    /// fires during the pair loop, the highest-priority pairs already measured
    /// are returned).
    pub fn sample_join_candidates(
        &self,
        req: &JoinSampleRequest<'_>,
        stop: &PreviewStop,
    ) -> Result<JoinSampleStats, PreviewRefusal> {
        if stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        if !self.has_table(req.left_table) || !self.has_table(req.right_table) {
            return Err(PreviewRefusal::Engine(
                "join candidate tables are not both loaded on the warm preview connection"
                    .to_owned(),
            ));
        }
        let bytes = self.bytes;
        let (out, stopped) = {
            let watch = Watchdog::start(&self.conn, JOIN_SAMPLE_DEADLINE, stop.clone());
            let refused = |e: duckdb::Error| {
                watch
                    .refusal(JOIN_SAMPLE_DEADLINE)
                    .unwrap_or_else(|| refusal(&e.to_string(), bytes))
            };
            let out = sample_join_candidates_watched(&self.conn, req, stop, &watch, &refused);
            (out, stop.is_stopped())
        };
        if stopped {
            return Err(PreviewRefusal::Superseded);
        }
        out
    }

    /// Compute a live [`crate::join_profile::JoinProfile`] over two tables
    /// already present on this warm preview connection without mutating any
    /// table.
    ///
    /// # Errors
    ///
    /// Returns [`PreviewRefusal::Superseded`] when `stop` fires,
    /// [`PreviewRefusal::TookTooLong`] if the query exceeds [`PREVIEW_DEADLINE`],
    /// or [`PreviewRefusal::Engine`] when a table is missing or DuckDB refuses
    /// the query.
    pub fn compute_join_profile(
        &self,
        req: &crate::join_profile::JoinProfileRequest,
        stop: &PreviewStop,
    ) -> Result<crate::join_profile::JoinProfile, PreviewRefusal> {
        if stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        let has_rel = |name: &str| {
            self.has_table(name)
                || self
                    .extras
                    .iter()
                    .any(|e| e.name.eq_ignore_ascii_case(name))
                || self
                    .drafted
                    .as_deref()
                    .is_some_and(|d| d.eq_ignore_ascii_case(name))
        };
        if !has_rel(&req.left_table) || !has_rel(&req.right_table) {
            return Err(PreviewRefusal::Engine(
                "join profile tables are not both loaded on the warm preview connection".to_owned(),
            ));
        }
        let bytes = self.bytes;
        let deadline = PREVIEW_DEADLINE;
        let (out, fired, stopped) = {
            let watch = Watchdog::start(&self.conn, deadline, stop.clone());
            let out = crate::join_profile::compute_join_profile_on_conn(
                &self.conn,
                req,
                crate::join_profile::ProfileScope::DraftPreview,
            )
            .map_err(|msg| {
                watch
                    .refusal(deadline)
                    .unwrap_or_else(|| refusal(&msg, bytes))
            });
            (out, watch.refusal(deadline), stop.is_stopped())
        };
        if stopped {
            return Err(PreviewRefusal::Superseded);
        }
        if let Some(why) = fired {
            return Err(why);
        }
        out
    }

    /// Reword `raw`, DuckDB's error from a query over `req`'s two tables, with
    /// [`crate::join_profile::explain_join_error`] on this warm connection,
    /// within [`PREVIEW_DEADLINE`] and until `stop` fires.
    #[must_use]
    pub fn explain_join_error(
        &self,
        req: &crate::join_profile::JoinProfileRequest,
        raw: &str,
        stop: &PreviewStop,
    ) -> String {
        let _watch = Watchdog::start(&self.conn, PREVIEW_DEADLINE, stop.clone());
        crate::join_profile::explain_join_error(&self.conn, req, raw)
    }

    /// Describe the output `(column_name, duckdb_type)` pairs of `sql` against
    /// this warm preview connection.
    ///
    /// # Errors
    ///
    /// Returns DuckDB's error string if `sql` cannot be described.
    pub fn describe_sql_columns(&self, sql: &str) -> Result<Vec<(String, String)>, String> {
        crate::join_profile::describe_query_columns(&self.conn, sql)
    }
}

/// Open `db_path` read-only and sample bounded per-column uniqueness and
/// pairwise distinct-value overlap for default join-key ranking.
///
/// # Errors
///
/// Returns a descriptive error string when DuckDB cannot open `db_path`
/// read-only or when candidate sampling fails.
pub fn sample_join_candidates_in_db(
    db_path: &Path,
    req: &JoinSampleRequest<'_>,
) -> Result<JoinSampleStats, String> {
    let config = duckdb::Config::default()
        .access_mode(duckdb::AccessMode::ReadOnly)
        .map_err(|e| e.to_string())?;
    let conn = Connection::open_with_flags(db_path, config).map_err(|e| e.to_string())?;
    let stop = PreviewStop::default();
    let watch = Watchdog::start(&conn, JOIN_SAMPLE_DEADLINE, stop.clone());
    let refused = |e: duckdb::Error| {
        watch
            .refusal(JOIN_SAMPLE_DEADLINE)
            .unwrap_or_else(|| refusal(&e.to_string(), 0))
    };
    sample_join_candidates_watched(&conn, req, &stop, &watch, &refused)
        .map_err(|err| err.to_string())
}

/// Wall-clock budget for default join-key candidate sampling on a warm preview
/// connection.
const JOIN_SAMPLE_DEADLINE: Duration = Duration::from_secs(5);

/// Maximum rows scanned per table when estimating column uniqueness and
/// distinct-value overlap for default join-key selection.
const JOIN_SAMPLE_ROW_LIMIT: u64 = 50_000;

/// Maximum distinct non-null values sampled per column when probing overlap.
const JOIN_SAMPLE_DISTINCT_LIMIT: u64 = 500;

/// Maximum eligible columns inspected per table so very wide tables stay fast.
const MAX_JOIN_SAMPLE_COLUMNS: usize = 48;

/// Maximum compatible column pairs probed for distinct-value overlap.
const MAX_JOIN_OVERLAP_PAIRS: usize = 96;

/// Coarse DuckDB storage family for deciding whether two columns can be
/// compared directly in a default equality join key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinStorageFamily {
    /// Character / string / enum storage (`VARCHAR`, `TEXT`, `ENUM`, etc.).
    Text,
    /// Signed or unsigned integer storage (`TINYINT`..`UHUGEINT`).
    Integer,
    /// Floating-point or fixed-point numeric storage (`FLOAT`, `DOUBLE`, `DECIMAL`).
    Numeric,
    /// Calendar date (`DATE`).
    Date,
    /// Timestamp without time zone (`TIMESTAMP`, `TIMESTAMP_S/MS/NS`).
    Timestamp,
    /// Timestamp with time zone (`TIMESTAMPTZ`).
    TimestampTz,
    /// Wall-clock time without time zone (`TIME`).
    Time,
    /// Wall-clock time with time zone (`TIMETZ`).
    TimeTz,
    /// Universally unique identifier (`UUID`).
    Uuid,
    /// Types unsuitable for default equality joins (`BOOLEAN`, `BLOB`, nested types, etc.).
    Unsupported,
}

impl JoinStorageFamily {
    /// Classify a DuckDB type name (as reported by `DESCRIBE`) into its join
    /// compatibility family.
    #[must_use]
    pub fn from_duckdb_type(ty: &str) -> Self {
        let upper = ty.trim().to_ascii_uppercase();
        if upper.is_empty()
            || upper.ends_with("[]")
            || upper.starts_with("STRUCT")
            || upper.starts_with("LIST")
            || upper.starts_with("MAP")
            || upper.starts_with("ARRAY")
            || upper.starts_with("UNION")
        {
            return Self::Unsupported;
        }
        let base = upper.split('(').next().unwrap_or(&upper).trim();
        match base {
            "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR" | "NVARCHAR" | "ENUM" => Self::Text,
            "TINYINT" | "SMALLINT" | "INTEGER" | "INT" | "INT1" | "INT2" | "INT4" | "INT8"
            | "BIGINT" | "HUGEINT" | "UTINYINT" | "USMALLINT" | "UINTEGER" | "UINT" | "UBIGINT"
            | "UHUGEINT" | "SIGNED" | "SHORT" | "LONG" | "INT128" | "UINT128" => Self::Integer,
            "FLOAT" | "FLOAT4" | "REAL" | "DOUBLE" | "FLOAT8" | "DECIMAL" | "NUMERIC" | "DEC" => {
                Self::Numeric
            }
            "DATE" => Self::Date,
            "TIMESTAMPTZ" | "TIMESTAMP WITH TIME ZONE" => Self::TimestampTz,
            "TIMESTAMP"
            | "TIMESTAMP_S"
            | "TIMESTAMP_MS"
            | "TIMESTAMP_NS"
            | "DATETIME"
            | "TIMESTAMP WITHOUT TIME ZONE" => Self::Timestamp,
            "TIMETZ" | "TIME WITH TIME ZONE" => Self::TimeTz,
            "TIME" | "TIME WITHOUT TIME ZONE" => Self::Time,
            "UUID" => Self::Uuid,
            _ if base.starts_with("ENUM") => Self::Text,
            _ => Self::Unsupported,
        }
    }

    /// Whether two storage families can be compared directly in a default
    /// equality join without unsafe implicit casts.
    #[must_use]
    pub const fn compatible_with(self, other: Self) -> bool {
        if matches!(self, Self::Unsupported) || matches!(other, Self::Unsupported) {
            return false;
        }
        matches!(
            (self, other),
            (Self::Text, Self::Text)
                | (Self::Uuid, Self::Uuid)
                | (Self::Integer, Self::Integer)
                | (Self::Numeric, Self::Numeric)
                | (Self::Date, Self::Date)
                | (Self::Timestamp, Self::Timestamp)
                | (Self::TimestampTz, Self::TimestampTz)
                | (Self::Time, Self::Time)
                | (Self::TimeTz, Self::TimeTz)
        )
    }
}

/// Bounded per-column summary sampled from one table on a warm preview connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinColumnStats {
    /// Column name as DuckDB reports it.
    pub name: String,
    /// DuckDB storage type name.
    pub storage_type: String,
    /// Coarse storage family used for join-key compatibility.
    pub family: JoinStorageFamily,
    /// Count of non-null rows in the bounded sample.
    pub non_null_rows: u64,
    /// Count of distinct non-null values in the bounded sample.
    pub distinct_count: u64,
}

/// Sampled distinct-value overlap measured for one compatible column pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinPairOverlap {
    /// Column name on the left table.
    pub left_column: String,
    /// Column name on the right table.
    pub right_column: String,
    /// Distinct non-null values sampled from the left column (up to the sample cap).
    pub left_sampled: u64,
    /// How many of `left_sampled` appear in the right column's bounded scan.
    pub left_in_right: u64,
    /// Distinct non-null values sampled from the right column (up to the sample cap).
    pub right_sampled: u64,
    /// How many of `right_sampled` appear in the left column's bounded scan.
    pub right_in_left: u64,
}

/// Per-column stats and pairwise sampled distinct-value overlaps between two tables.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JoinSampleStats {
    /// Eligible non-empty columns of the left table.
    pub left_columns: Vec<JoinColumnStats>,
    /// Eligible non-empty columns of the right table.
    pub right_columns: Vec<JoinColumnStats>,
    /// Sampled distinct-value overlaps for probed compatible pairs.
    pub pairs: Vec<JoinPairOverlap>,
}

/// Inputs to [`WarmPreview::sample_join_candidates`].
#[derive(Clone, Debug, Default)]
pub struct JoinSampleRequest<'a> {
    /// Name of the left table (the table in front).
    pub left_table: &'a str,
    /// Name of the right table (the table being joined).
    pub right_table: &'a str,
    /// Visible columns on the left table, in table order.
    pub left_columns: &'a [String],
    /// Visible columns on the right table, in table order.
    pub right_columns: &'a [String],
    /// Left columns to prioritise if the table exceeds the column scan cap.
    pub left_priority: &'a [String],
    /// Right columns to prioritise if the table exceeds the column scan cap.
    pub right_priority: &'a [String],
    /// Column pairs `(left, right)` sharing a specific semantic type, prioritised
    /// when capping pairwise probes on very wide tables.
    pub semantic_pairs: &'a [(String, String)],
    /// Cursor column on the left table, if any.
    pub cursor_column: Option<&'a str>,
}

fn describe_join_columns(
    conn: &Connection,
    table: &str,
    visible: &[String],
    priority: &[String],
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<Vec<(String, String, JoinStorageFamily)>, PreviewRefusal> {
    let sql = format!("DESCRIBE SELECT * FROM {}", quote(table));
    let mut stmt = conn.prepare(&sql).map_err(refused)?;
    let mut rows = stmt.query([]).map_err(refused)?;
    let mut described: Vec<(String, String, JoinStorageFamily)> = Vec::new();
    while let Some(row) = rows.next().map_err(refused)? {
        let name: String = row.get(0).map_err(refused)?;
        let ty: String = row.get(1).map_err(refused)?;
        let family = JoinStorageFamily::from_duckdb_type(&ty);
        if family == JoinStorageFamily::Unsupported {
            continue;
        }
        if !visible.is_empty() && !visible.iter().any(|v| v.eq_ignore_ascii_case(&name)) {
            continue;
        }
        described.push((name, ty, family));
    }
    if described.len() > MAX_JOIN_SAMPLE_COLUMNS {
        let is_priority = |name: &str| priority.iter().any(|p| p.eq_ignore_ascii_case(name));
        let mut prioritized = Vec::with_capacity(MAX_JOIN_SAMPLE_COLUMNS);
        for item in &described {
            if is_priority(&item.0) && prioritized.len() < MAX_JOIN_SAMPLE_COLUMNS {
                prioritized.push(item.clone());
            }
        }
        for item in described {
            if prioritized.len() >= MAX_JOIN_SAMPLE_COLUMNS {
                break;
            }
            if !prioritized
                .iter()
                .any(|p| p.0.eq_ignore_ascii_case(&item.0))
            {
                prioritized.push(item);
            }
        }
        return Ok(prioritized);
    }
    Ok(described)
}

fn sample_table_uniqueness(
    conn: &Connection,
    table: &str,
    columns: &[(String, String, JoinStorageFamily)],
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<Vec<JoinColumnStats>, PreviewRefusal> {
    if columns.is_empty() {
        return Ok(Vec::new());
    }
    let inner_cols: Vec<String> = columns.iter().map(|(name, _, _)| quote(name)).collect();
    let agg_cols: Vec<String> = columns
        .iter()
        .map(|(name, _, family)| {
            let q = quote(name);
            if *family == JoinStorageFamily::Text {
                let trimmed = format!("NULLIF(trim(CAST({q} AS VARCHAR)), '')");
                format!("count({trimmed}), count(DISTINCT {trimmed})")
            } else {
                format!("count({q}), count(DISTINCT {q})")
            }
        })
        .collect();
    let sql = format!(
        "SELECT {} FROM (SELECT {} FROM {} LIMIT {JOIN_SAMPLE_ROW_LIMIT}) AS __bf_u",
        agg_cols.join(", "),
        inner_cols.join(", "),
        quote(table),
    );
    let mut stmt = conn.prepare(&sql).map_err(refused)?;
    let mut rows = stmt.query([]).map_err(refused)?;
    let Some(row) = rows.next().map_err(refused)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(columns.len());
    for (idx, (name, storage_type, family)) in columns.iter().enumerate() {
        let non_null: i64 = row.get(idx * 2).map_err(refused)?;
        let distinct: i64 = row.get(idx * 2 + 1).map_err(refused)?;
        let non_null_rows = u64::try_from(non_null).unwrap_or(0);
        let distinct_count = u64::try_from(distinct).unwrap_or(0);
        if non_null_rows == 0 || distinct_count == 0 {
            continue;
        }
        out.push(JoinColumnStats {
            name: name.clone(),
            storage_type: storage_type.clone(),
            family: *family,
            non_null_rows,
            distinct_count,
        });
    }
    Ok(out)
}

fn sample_join_candidates_watched(
    conn: &Connection,
    req: &JoinSampleRequest<'_>,
    stop: &PreviewStop,
    watch: &Watchdog,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<JoinSampleStats, PreviewRefusal> {
    let left_described = describe_join_columns(
        conn,
        req.left_table,
        req.left_columns,
        req.left_priority,
        refused,
    )?;
    if let Some(why) = watch.refusal(JOIN_SAMPLE_DEADLINE) {
        return Err(why);
    }
    let right_described = describe_join_columns(
        conn,
        req.right_table,
        req.right_columns,
        req.right_priority,
        refused,
    )?;
    if let Some(why) = watch.refusal(JOIN_SAMPLE_DEADLINE) {
        return Err(why);
    }
    let left_columns = sample_table_uniqueness(conn, req.left_table, &left_described, refused)?;
    if let Some(why) = watch.refusal(JOIN_SAMPLE_DEADLINE) {
        return Err(why);
    }
    let right_columns = sample_table_uniqueness(conn, req.right_table, &right_described, refused)?;
    if let Some(why) = watch.refusal(JOIN_SAMPLE_DEADLINE) {
        return Err(why);
    }

    let mut candidate_pairs: Vec<(u8, usize, usize)> = Vec::new();
    for (li, left) in left_columns.iter().enumerate() {
        let left_u = (left.distinct_count as f64 / left.non_null_rows as f64).min(1.0);
        for (ri, right) in right_columns.iter().enumerate() {
            if !left.family.compatible_with(right.family) {
                continue;
            }
            let right_u = (right.distinct_count as f64 / right.non_null_rows as f64).min(1.0);
            let is_semantic = req.semantic_pairs.iter().any(|(l, r)| {
                l.eq_ignore_ascii_case(&left.name) && r.eq_ignore_ascii_case(&right.name)
            });
            let same_name = left.name.eq_ignore_ascii_case(&right.name);
            let on_cursor = req
                .cursor_column
                .is_some_and(|c| c.eq_ignore_ascii_case(&left.name));
            let priority = if is_semantic {
                0
            } else if same_name {
                1
            } else if on_cursor && right_u >= 0.95 {
                2
            } else if left_u.max(right_u) >= 0.95 {
                3
            } else {
                4
            };
            candidate_pairs.push((priority, li, ri));
        }
    }
    candidate_pairs.sort_unstable();
    candidate_pairs.truncate(MAX_JOIN_OVERLAP_PAIRS);

    let left_q = quote(req.left_table);
    let right_q = quote(req.right_table);
    let mut pairs = Vec::with_capacity(candidate_pairs.len());
    for (_, li, ri) in candidate_pairs {
        if stop.is_stopped() {
            return Err(PreviewRefusal::Superseded);
        }
        if watch.refusal(JOIN_SAMPLE_DEADLINE).is_some() {
            // Preserve the highest-priority pairs already measured if the
            // sampling deadline expires partway through a wide table.
            break;
        }
        let left = &left_columns[li];
        let right = &right_columns[ri];
        let l_col = quote(&left.name);
        let r_col = quote(&right.name);
        let cast_text = left.family == JoinStorageFamily::Text;
        let (l_expr, l_filter) = if cast_text {
            let expr = format!("CAST({l_col} AS VARCHAR)");
            let filter = format!("{l_col} IS NOT NULL AND length(trim({expr})) > 0");
            (expr, filter)
        } else {
            (l_col.clone(), format!("{l_col} IS NOT NULL"))
        };
        let (r_expr, r_filter) = if cast_text {
            let expr = format!("CAST({r_col} AS VARCHAR)");
            let filter = format!("{r_col} IS NOT NULL AND length(trim({expr})) > 0");
            (expr, filter)
        } else {
            (r_col.clone(), format!("{r_col} IS NOT NULL"))
        };
        let sql = format!(
            "WITH \
             __l_all AS (SELECT DISTINCT {l_expr} AS v FROM (SELECT {l_col} FROM {left_q} LIMIT {JOIN_SAMPLE_ROW_LIMIT}) WHERE {l_filter}), \
             __l AS (SELECT v FROM __l_all ORDER BY hash(v), v LIMIT {JOIN_SAMPLE_DISTINCT_LIMIT}), \
             __r_all AS (SELECT DISTINCT {r_expr} AS v FROM (SELECT {r_col} FROM {right_q} LIMIT {JOIN_SAMPLE_ROW_LIMIT}) WHERE {r_filter}), \
             __r AS (SELECT v FROM __r_all ORDER BY hash(v), v LIMIT {JOIN_SAMPLE_DISTINCT_LIMIT}) \
             SELECT \
               (SELECT count(*) FROM __l), \
               (SELECT count(*) FROM __l WHERE v IN (SELECT v FROM __r_all)), \
               (SELECT count(*) FROM __r), \
               (SELECT count(*) FROM __r WHERE v IN (SELECT v FROM __l_all))"
        );
        let row = conn.query_row(&sql, [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        });
        match row {
            Ok((ls, lir, rs, ril)) => {
                pairs.push(JoinPairOverlap {
                    left_column: left.name.clone(),
                    right_column: right.name.clone(),
                    left_sampled: u64::try_from(ls).unwrap_or(0),
                    left_in_right: u64::try_from(lir).unwrap_or(0),
                    right_sampled: u64::try_from(rs).unwrap_or(0),
                    right_in_left: u64::try_from(ril).unwrap_or(0),
                });
            }
            Err(_) => {
                if stop.is_stopped() {
                    return Err(PreviewRefusal::Superseded);
                }
                if watch.refusal(JOIN_SAMPLE_DEADLINE).is_some() {
                    break;
                }
                // Skip an individual pair that DuckDB cannot compare directly
                // while keeping all remaining candidate pairs.
            }
        }
    }
    Ok(JoinSampleStats {
        left_columns,
        right_columns,
        pairs,
    })
}

/// Parameters for [`preview_ddl_stoppable`].
pub struct DdlPreview<'a> {
    /// The Protocol's root data file.
    pub data: &'a Path,
    /// The reader for `data`.
    pub reader: FileReader,
    /// The root table name.
    pub root_table: &'a str,
    /// Upstream steps required before running the DDL step.
    pub upstream: &'a [(String, PreviewOp)],
    /// The DDL step's name.
    pub name: &'a str,
    /// The [`PreviewOp::Ddl`] to run and validate.
    pub op: &'a PreviewOp,
    /// Maximum rows to return in the preview page.
    pub limit: u64,
    /// Resource and cancellation bounds.
    pub bounds: PreviewBounds<'a>,
    /// Extensions to verify and load before locking the preview connection.
    pub extensions: PreviewExtensions<'a>,
}

/// Run a local acquisition draft (`read-delimited`, `list-files`,
/// `read-columnar`, or one of [`LocalReader`]'s operations) on a bounded
/// in-memory DuckDB connection and return its preview page, row count, and
/// per-column missing counts.
///
/// # Errors
///
/// As [`preview_first_page_stoppable`].
pub fn preview_local_model_stoppable(
    name: &str,
    op: &PreviewOp,
    limit: u64,
    bounds: PreviewBounds<'_>,
    extensions: PreviewExtensions<'_>,
) -> Result<WarmPage, PreviewRefusal> {
    if bounds.stop.is_stopped() {
        return Err(PreviewRefusal::Superseded);
    }
    let bytes = match op {
        PreviewOp::ReadDelimited { path, .. } => size_within(path, bounds.file_limit_bytes)?,
        PreviewOp::ListFiles { .. }
        | PreviewOp::ReadColumnar { .. }
        | PreviewOp::ReadLocal { .. } => 0,
        PreviewOp::NotPreviewed(why) => return Err(PreviewRefusal::Engine(why.clone())),
        _ => {
            return Err(PreviewRefusal::Engine(
                "local model preview expects a step that reads a local file or lists files"
                    .to_owned(),
            ))
        }
    };
    let conn = Connection::open_in_memory().map_err(|e| refusal(&e.to_string(), bytes))?;
    let watch = Watchdog::start(&conn, bounds.deadline, bounds.stop.clone());
    let refused = |e: duckdb::Error| {
        watch
            .refusal(bounds.deadline)
            .unwrap_or_else(|| refusal(&e.to_string(), bytes))
    };
    conn.execute_batch(&format!(
        "SET memory_limit='{PREVIEW_MEMORY_LIMIT}'; SET max_temp_directory_size='0B';"
    ))
    .map_err(&refused)?;
    let loaded = load_preview_extensions(&conn, extensions, &refused, || {
        watch.refusal(bounds.deadline)
    })?;
    match op {
        PreviewOp::ReadDelimited { path, model } => {
            let validated = validate_local_file_model(
                &conn,
                name,
                model,
                &["read_csv", "read_text"],
                path,
                &BTreeSet::new(),
            )?;
            conn.execute_batch(&validated.sql).map_err(&refused)?;
        }
        PreviewOp::ListFiles { path, model } => {
            let validated = validate_local_file_model(
                &conn,
                name,
                model,
                &["read_blob"],
                path,
                &BTreeSet::new(),
            )?;
            if validated.selects_content {
                check_list_files_size(
                    &conn,
                    &validated.reader_arg,
                    bounds.file_limit_bytes,
                    &refused,
                )?;
            }
            conn.execute_batch(&validated.sql).map_err(&refused)?;
        }
        PreviewOp::ReadColumnar { path, model } => {
            let validated = validate_local_file_model(
                &conn,
                name,
                model,
                READ_COLUMNAR_FUNCS,
                path,
                &loaded.all,
            )?;
            check_reader_path_size(
                &conn,
                "read-columnar",
                path,
                &validated.reader_arg,
                bounds.file_limit_bytes,
                &refused,
            )?;
            conn.execute_batch(&validated.sql).map_err(&refused)?;
        }
        PreviewOp::ReadLocal {
            reader,
            path,
            model,
        } => {
            let validated = validate_local_file_model(
                &conn,
                name,
                model,
                &[reader.function()],
                path,
                &loaded.all,
            )?;
            check_reader_path_size(
                &conn,
                reader.long_name(),
                path,
                &validated.reader_arg,
                bounds.file_limit_bytes,
                &refused,
            )?;
            conn.execute_batch(&validated.sql).map_err(&refused)?;
        }
        _ => unreachable!(),
    }
    lock_preview_connection(&conn, &refused)?;
    made_its_table(&conn, name).map_err(|e| match e {
        Some(e) => refused(e),
        None => PreviewRefusal::Engine(no_table_of_its_name(name)),
    })?;
    let page = warm_page_of(&conn, name, None, limit, &refused)?;
    if let Some(why) = watch.refusal(bounds.deadline) {
        return Err(why);
    }
    Ok(page)
}

/// Run a standalone model (`generate-rows`, or `manage-ddl` reading no
/// upstream table such as `create_table`) on a fresh shut-and-locked in-memory
/// DuckDB connection without loading the Protocol's root data file.
///
/// # Errors
///
/// As [`preview_first_page_stoppable`].
pub fn preview_standalone_model_stoppable(
    name: &str,
    op: &PreviewOp,
    limit: u64,
    bounds: PreviewBounds<'_>,
    extensions: PreviewExtensions<'_>,
) -> Result<Option<WarmPage>, PreviewRefusal> {
    if bounds.stop.is_stopped() {
        return Err(PreviewRefusal::Superseded);
    }
    let conn = Connection::open_in_memory().map_err(|e| refusal(&e.to_string(), 0))?;
    let watch = Watchdog::start(&conn, bounds.deadline, bounds.stop.clone());
    let refused = |e: duckdb::Error| {
        watch
            .refusal(bounds.deadline)
            .unwrap_or_else(|| refusal(&e.to_string(), 0))
    };
    conn.execute_batch(&format!(
        "SET memory_limit='{PREVIEW_MEMORY_LIMIT}'; SET max_temp_directory_size='0B';"
    ))
    .map_err(&refused)?;
    let loaded = load_preview_extensions(&conn, extensions, &refused, || {
        watch.refusal(bounds.deadline)
    })?;
    let geometry_always_xy = loaded.all.contains("spatial") && op_needs_geometry_always_xy(op);
    if geometry_always_xy {
        conn.execute_batch(GEOMETRY_ALWAYS_XY_LINE)
            .map_err(&refused)?;
    }
    lock_preview_connection(&conn, &refused)?;
    let page = match op {
        PreviewOp::Model(model) => {
            let sql = prepare_preview_model_sql(
                model,
                &loaded.query_farm,
                &loaded.versions,
                geometry_always_xy,
            );
            conn.execute_batch(&sql).map_err(&refused)?;
            made_its_table(&conn, name).map_err(|e| match e {
                Some(e) => refused(e),
                None => PreviewRefusal::Engine(no_table_of_its_name(name)),
            })?;
            Some(warm_page_of(&conn, name, None, limit, &refused)?)
        }
        PreviewOp::Ddl { model, inspect, .. } => {
            let sql = prepare_preview_model_sql(
                model,
                &loaded.query_farm,
                &loaded.versions,
                geometry_always_xy,
            );
            conn.execute_batch(&sql).map_err(&refused)?;
            match inspect.as_deref() {
                Some(target) => {
                    made_its_table(&conn, target).map_err(|e| match e {
                        Some(e) => refused(e),
                        None => PreviewRefusal::Engine(no_table_of_its_name(target)),
                    })?;
                    Some(warm_page_of(&conn, target, None, limit, &refused)?)
                }
                None => None,
            }
        }
        PreviewOp::NotPreviewed(why) => return Err(PreviewRefusal::Engine(why.clone())),
        _ => {
            return Err(PreviewRefusal::Engine(
                "standalone preview expects a model or DDL operation".to_owned(),
            ))
        }
    };
    if let Some(why) = watch.refusal(bounds.deadline) {
        return Err(why);
    }
    Ok(page)
}

/// Run a `manage-ddl` draft on an isolated in-memory DuckDB connection over the
/// Protocol's upstream chain so mutating DDL never alters a persistent warm
/// connection across edits. Returns `Ok(Some(page))` when the DDL creates,
/// alters, renames, or truncates a queryable table/view, or `Ok(None)` when the
/// DDL validates cleanly and leaves no table to display (drops and indexes).
///
/// # Errors
///
/// As [`preview_first_page_stoppable`].
pub fn preview_ddl_stoppable(params: DdlPreview<'_>) -> Result<Option<WarmPage>, PreviewRefusal> {
    let inspect = match params.op {
        PreviewOp::Ddl { inspect, .. } => inspect.clone(),
        PreviewOp::NotPreviewed(why) => return Err(PreviewRefusal::Engine(why.clone())),
        _ => {
            return Err(PreviewRefusal::Engine(
                "DDL preview expects a manage-ddl operation".to_owned(),
            ))
        }
    };
    let mut chain = params.upstream.to_vec();
    chain.push((params.name.to_owned(), params.op.clone()));
    with_chain(
        ChainInput {
            data: params.data,
            reader: params.reader,
            root_table: params.root_table,
            steps: &chain,
            file_limit_bytes: params.bounds.file_limit_bytes,
            extensions: params.extensions,
            geometry_always_xy: chain.iter().any(|(_, op)| op_needs_geometry_always_xy(op)),
        },
        params.bounds,
        |conn, _last, refused, _| match inspect.as_deref() {
            Some(target) => warm_page_of(conn, target, None, params.limit, refused).map(Some),
            None => Ok(None),
        },
    )
}

/// Read the preview page, total row count, optional input row count, and
/// per-column missing counts of `table` on an autocommit `conn`.
pub(crate) fn warm_page_of(
    conn: &Connection,
    table: &str,
    on: Option<&str>,
    limit: u64,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<WarmPage, PreviewRefusal> {
    warm_page_of_inner(conn, table, on, limit, false, refused)
}

/// Same as [`warm_page_of`], for callers that already hold an open DuckDB
/// transaction (such as [`WarmPreview::read_ddl`] and
/// [`WarmPreview::preview_step_script`]).
pub(crate) fn warm_page_of_in_tx(
    conn: &Connection,
    table: &str,
    on: Option<&str>,
    limit: u64,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<WarmPage, PreviewRefusal> {
    warm_page_of_inner(conn, table, on, limit, true, refused)
}

fn warm_page_of_inner(
    conn: &Connection,
    table: &str,
    on: Option<&str>,
    limit: u64,
    in_tx: bool,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<WarmPage, PreviewRefusal> {
    let count = |name: &str| -> Result<u64, PreviewRefusal> {
        let rows: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {}", quote(name)), [], |r| {
                r.get(0)
            })
            .map_err(refused)?;
        Ok(u64::try_from(rows).unwrap_or(0))
    };
    let rows = count(table)?;
    let rows_in = match on {
        Some(on) => count(on)?,
        None => 0,
    };
    let described_cols = describe_table_columns(conn, table, refused)?;
    let mut missing = Vec::with_capacity(described_cols.len());
    if !described_cols.is_empty() {
        let counts: Vec<String> = described_cols
            .iter()
            .map(|(c, _)| format!("count(*) FILTER (WHERE {} IS NULL)", quote(c)))
            .collect();
        let sql = format!("SELECT {} FROM {}", counts.join(", "), quote(table));
        let nulls: Vec<i64> = conn
            .query_row(&sql, [], |r| {
                (0..described_cols.len())
                    .map(|i| r.get::<_, i64>(i))
                    .collect()
            })
            .map_err(refused)?;
        for ((column, _), nulls) in described_cols.iter().zip(nulls) {
            missing.push((column.clone(), u64::try_from(nulls).unwrap_or(0)));
        }
    }
    let page_sql = format!(
        "{} LIMIT {limit}",
        display_select_for_columns(table, &described_cols)
    );
    let (schema, batches) = if in_tx {
        crate::query_arrow_batches_in_tx(conn, &page_sql)
    } else {
        crate::query_arrow_batches(conn, &page_sql)
    }
    .map_err(refused)?;
    let (schema, mut batches) = tag_geometry_wkt_batches(schema, batches, &described_cols);
    if batches.is_empty() && !schema.fields().is_empty() {
        batches.push(RecordBatch::new_empty(schema));
    }
    Ok(WarmPage {
        batches,
        rows,
        rows_in,
        missing,
    })
}

/// Checked SQL produced by [`validate_local_file_model`]: executing `sql`
/// directly omits stripped comment headers when handing SQL to DuckDB.
struct ValidatedLocalModel {
    sql: String,
    reader_arg: String,
    selects_content: bool,
}

/// Check that the total size of files matching a `list-files` glob fits within
/// `file_limit_bytes` before reading raw bytes via `read_blob`.
fn check_list_files_size(
    conn: &Connection,
    pattern: &str,
    file_limit_bytes: u64,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<(), PreviewRefusal> {
    let mut stmt = conn.prepare("SELECT file FROM glob(?)").map_err(refused)?;
    let paths: Vec<String> = stmt
        .query_map([pattern], |r| r.get::<_, String>(0))
        .map_err(refused)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(refused)?;
    let mut total: u64 = 0;
    for path in paths {
        if let Ok(meta) = std::fs::metadata(&path) {
            total = total.saturating_add(meta.len());
            if total > file_limit_bytes {
                return Err(PreviewRefusal::TooLarge { bytes: total });
            }
        }
    }
    Ok(())
}

/// Check that the local target (single file or glob) of the file reader
/// `long_name` (`read-columnar`, or one of [`LocalReader`]'s operations) fits
/// within `file_limit_bytes` before executing the reader query.
fn check_reader_path_size(
    conn: &Connection,
    long_name: &str,
    path: &Path,
    reader_arg: &str,
    file_limit_bytes: u64,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<u64, PreviewRefusal> {
    if reader_arg.contains(['*', '?', '[']) {
        check_list_files_size(conn, reader_arg, file_limit_bytes, refused)?;
        return Ok(0);
    }
    let meta = std::fs::metadata(path)
        .map_err(|e| PreviewRefusal::Engine(format!("{}: {e}", path.display())))?;
    if meta.is_dir() {
        return Err(PreviewRefusal::Engine(format!(
            "{}: {long_name} preview expects a local file or glob, not a directory; Run reads it.",
            path.display()
        )));
    }
    let bytes = meta.len();
    if bytes > file_limit_bytes {
        return Err(PreviewRefusal::TooLarge { bytes });
    }
    Ok(bytes)
}

/// Verify that a pre-shut local acquisition model (`read-delimited`,
/// `list-files`, `read-columnar`, or one of [`LocalReader`]'s operations)
/// opens with optional verified pre-loaded
/// `LOAD <ext>;` lines followed strictly by `CREATE OR REPLACE TABLE "<name>" AS`
/// and one read-only `SELECT` whose sole external table function is in
/// `allowed_funcs` and passes the checked string literal `expected_path`, with
/// no other base table, side-effect statement, bare carriage return, or
/// unexpected external-access function call
/// (`a_read_delimited_model_with_extra_statement_is_refused_and_writes_no_file`
/// in `tests/preview_model.rs`).
fn validate_local_file_model(
    conn: &Connection,
    step_name: &str,
    model: &str,
    allowed_funcs: &[&str],
    expected_path: &Path,
    preloaded_extensions: &BTreeSet<String>,
) -> Result<ValidatedLocalModel, PreviewRefusal> {
    let normalised = model.replace("\r\n", "\n");
    if normalised.contains('\r') {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model cannot contain bare carriage returns"
        )));
    }
    let mut lines = normalised.lines().peekable();
    while lines.peek().is_some_and(|l| {
        let t = l.trim();
        t.is_empty()
            || t.starts_with("--")
            || crate::extensions::is_single_preloaded_load_line(t, preloaded_extensions)
    }) {
        lines.next();
    }
    let want_create = format!("CREATE OR REPLACE TABLE {} AS", quote(step_name));
    let Some(first) = lines.next() else {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model is empty"
        )));
    };
    if first.trim() != want_create {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model must open with `{want_create}`"
        )));
    }
    let query: String = lines.collect::<Vec<_>>().join("\n");
    crate::read_only_statement(&query).map_err(|why| {
        PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model is refused before running: {why}"
        ))
    })?;
    let tree = crate::sql_gate::serialized_sql(conn, &query)
        .map_err(|why| PreviewRefusal::Engine(format!("{step_name}: {why}")))?;

    let scoped_ctes = std::collections::BTreeSet::new();
    let mut table_funcs: Vec<(String, Option<String>)> = Vec::new();
    let mut unexpected_tables: Vec<String> = Vec::new();
    let mut forbidden_funcs: Vec<String> = Vec::new();
    inspect_local_ast(
        &tree,
        &scoped_ctes,
        allowed_funcs,
        &mut table_funcs,
        &mut unexpected_tables,
        &mut forbidden_funcs,
    );
    if !unexpected_tables.is_empty() {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model references unexpected table(s): {}",
            unexpected_tables.join(", ")
        )));
    }
    if !forbidden_funcs.is_empty() {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model calls disallowed external function(s): {}",
            forbidden_funcs.join(", ")
        )));
    }
    if table_funcs.len() != 1 {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model must call exactly one reader function, found {}",
            table_funcs.len()
        )));
    }
    let (func_name, first_arg) = &table_funcs[0];
    if !allowed_funcs
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(func_name))
    {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model reader `{func_name}` is not allowed here"
        )));
    }
    let want = expected_path.to_string_lossy();
    let Some(actual) = first_arg.as_deref() else {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model reader path must be a string literal matching the checked local path"
        )));
    };
    if actual != want.as_ref() {
        return Err(PreviewRefusal::Engine(format!(
            "{step_name}: local acquisition model reader path does not match the checked local path"
        )));
    }
    let selects_content = ast_references_content(&tree);
    Ok(ValidatedLocalModel {
        sql: format!("{want_create}\n{query}"),
        reader_arg: actual.to_owned(),
        selects_content,
    })
}

/// Whether `tree` selects `content` or `*` (which includes `read_blob`'s
/// `content` column).
fn ast_references_content(node: &serde_json::Value) -> bool {
    match node {
        serde_json::Value::Object(map) => {
            match map.get("type").and_then(serde_json::Value::as_str) {
                Some("STAR") => return true,
                Some("COLUMN_REF")
                    if map
                        .get("column_names")
                        .and_then(serde_json::Value::as_array)
                        .is_some_and(|names| {
                            names.iter().any(|n| {
                                n.as_str()
                                    .is_some_and(|s| s.eq_ignore_ascii_case("content"))
                            })
                        }) =>
                {
                    return true;
                }
                _ => {}
            }
            map.values().any(ast_references_content)
        }
        serde_json::Value::Array(items) => items.iter().any(ast_references_content),
        _ => false,
    }
}

/// Non-internal tables and views currently present in `conn`'s active schema,
/// lowercased for case-insensitive lookup.
pub(crate) fn live_relations(
    conn: &Connection,
) -> Result<std::collections::BTreeSet<String>, duckdb::Error> {
    let mut stmt = conn.prepare(
        "SELECT table_name FROM duckdb_tables() \
         WHERE NOT internal AND schema_name = current_schema() \
         UNION \
         SELECT view_name FROM duckdb_views() \
         WHERE NOT internal AND schema_name = current_schema()",
    )?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(names.into_iter().map(|s| s.to_lowercase()).collect())
}

fn inspect_local_ast(
    node: &serde_json::Value,
    scoped_ctes: &std::collections::BTreeSet<String>,
    allowed_funcs: &[&str],
    table_funcs: &mut Vec<(String, Option<String>)>,
    unexpected_tables: &mut Vec<String>,
    forbidden_funcs: &mut Vec<String>,
) {
    match node {
        serde_json::Value::Object(map) => {
            let ty = map.get("type").and_then(serde_json::Value::as_str);
            if ty == Some("BASE_TABLE") {
                if let Some(name) = map.get("table_name").and_then(serde_json::Value::as_str) {
                    let qualified = map
                        .get("schema_name")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                        || map
                            .get("catalog_name")
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|s| !s.is_empty());
                    if qualified || !scoped_ctes.contains(&name.to_ascii_lowercase()) {
                        unexpected_tables.push(name.to_string());
                    }
                }
            }
            if ty == Some("TABLE_FUNCTION") {
                if let Some(func) = map.get("function").and_then(serde_json::Value::as_object) {
                    let fname = func
                        .get("function_name")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let args_val = func.get("arguments").or_else(|| func.get("children"));
                    let first_arg = args_val
                        .and_then(serde_json::Value::as_array)
                        .and_then(|args| args.first())
                        .and_then(|arg| {
                            let expr = arg.get("expression").unwrap_or(arg);
                            expr.get("literal")
                                .and_then(|l| {
                                    (l.get("kind").and_then(serde_json::Value::as_str)
                                        == Some("STRING"))
                                    .then(|| l.get("text").and_then(serde_json::Value::as_str))
                                    .flatten()
                                })
                                .or_else(|| {
                                    expr.get("value")
                                        .and_then(|v| v.get("value"))
                                        .and_then(serde_json::Value::as_str)
                                })
                        })
                        .map(str::to_string);
                    table_funcs.push((fname, first_arg));
                    if let Some(args) = args_val {
                        inspect_local_ast(
                            args,
                            scoped_ctes,
                            allowed_funcs,
                            table_funcs,
                            unexpected_tables,
                            forbidden_funcs,
                        );
                    }
                    return;
                }
            }
            if ty == Some("FUNCTION") {
                if let Some(fname) = map.get("function_name").and_then(serde_json::Value::as_str) {
                    let lower = fname.to_ascii_lowercase();
                    let sensitive = lower.starts_with("read_")
                        || matches!(
                            lower.as_str(),
                            "glob"
                                | "getenv"
                                | "current_setting"
                                | "parquet_scan"
                                | "csv_scan"
                                | "sqlite_scan"
                                | "delta_scan"
                                | "iceberg_scan"
                                | "duckdb_secrets"
                                | "query"
                                | "query_table"
                        );
                    if sensitive && !allowed_funcs.iter().any(|a| a.eq_ignore_ascii_case(&lower)) {
                        forbidden_funcs.push(fname.to_string());
                    }
                }
            }
            // Scope CTE bindings lexically: each CTE's body sees only outer and
            // earlier sibling CTEs (never itself), and the node's remaining
            // clauses see the CTEs defined on this node.
            if let Some(entries) = map
                .get("cte_map")
                .and_then(|v| v.get("map"))
                .and_then(serde_json::Value::as_array)
            {
                let mut local_ctes = scoped_ctes.clone();
                for entry in entries {
                    if let Some(cte_val) = entry.get("value") {
                        inspect_local_ast(
                            cte_val,
                            &local_ctes,
                            allowed_funcs,
                            table_funcs,
                            unexpected_tables,
                            forbidden_funcs,
                        );
                    }
                    if let Some(key) = entry.get("key").and_then(serde_json::Value::as_str) {
                        local_ctes.insert(key.to_ascii_lowercase());
                    }
                }
                for (k, value) in map {
                    if k == "cte_map" {
                        continue;
                    }
                    inspect_local_ast(
                        value,
                        &local_ctes,
                        allowed_funcs,
                        table_funcs,
                        unexpected_tables,
                        forbidden_funcs,
                    );
                }
                return;
            }
            for value in map.values() {
                inspect_local_ast(
                    value,
                    scoped_ctes,
                    allowed_funcs,
                    table_funcs,
                    unexpected_tables,
                    forbidden_funcs,
                );
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                inspect_local_ast(
                    item,
                    scoped_ctes,
                    allowed_funcs,
                    table_funcs,
                    unexpected_tables,
                    forbidden_funcs,
                );
            }
        }
        _ => {}
    }
}

/// Drop `name` whether it is a table or a view on `conn`.
fn drop_relation(
    conn: &Connection,
    name: &str,
    refused: &dyn Fn(duckdb::Error) -> PreviewRefusal,
) -> Result<(), PreviewRefusal> {
    let is_view: i64 = conn
        .query_row(
            "SELECT count(*) FROM duckdb_views() WHERE NOT internal AND lower(view_name) = lower(?)",
            [name],
            |r| r.get(0),
        )
        .map_err(refused)?;
    if is_view > 0 {
        conn.execute_batch(&format!("DROP VIEW IF EXISTS {};", quote(name)))
            .map_err(refused)?;
    } else {
        conn.execute_batch(&format!("DROP TABLE IF EXISTS {};", quote(name)))
            .map_err(refused)?;
    }
    Ok(())
}

/// The longest the watch waits before looking at its stop again, so a stop is
/// heard within about this long.
const STOP_POLL: Duration = Duration::from_millis(10);

/// The watch has not fired.
const NOT_FIRED: u8 = 0;
/// The watch fired at the deadline.
const FIRED_AT_DEADLINE: u8 = 1;
/// The watch fired because its stop was stopped.
const FIRED_BY_STOP: u8 = 2;

/// **Interrupts a connection that is still working at its deadline, or once
/// its stop is stopped.**
///
/// A thread waits out the deadline in slices of at most [`STOP_POLL`],
/// looking at the stop between them; at whichever comes first, if the read
/// has not finished, it records which one fired and interrupts the
/// connection, and keeps interrupting it every few milliseconds until the
/// read gives up, because an interrupt that lands between two statements
/// stops neither. Dropping the watch tells the thread the read is over and
/// waits for it to go.
pub(crate) struct Watchdog {
    fired: Arc<AtomicU8>,
    done: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watchdog {
    pub(crate) fn start(conn: &Connection, deadline: Duration, stop: PreviewStop) -> Self {
        let handle = conn.interrupt_handle();
        let fired = Arc::new(AtomicU8::new(NOT_FIRED));
        let (done, over) = std::sync::mpsc::channel::<()>();
        let flag = fired.clone();
        let thread = std::thread::spawn(move || {
            let started = Instant::now();
            let why = loop {
                if stop.is_stopped() {
                    break FIRED_BY_STOP;
                }
                let left = deadline.saturating_sub(started.elapsed());
                if left.is_zero() {
                    break FIRED_AT_DEADLINE;
                }
                if over.recv_timeout(left.min(STOP_POLL))
                    != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                {
                    return;
                }
            };
            flag.store(why, Ordering::SeqCst);
            loop {
                handle.interrupt();
                if over.recv_timeout(Duration::from_millis(5))
                    != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                {
                    return;
                }
            }
        });
        Self {
            fired,
            done: Some(done),
            thread: Some(thread),
        }
    }

    /// The refusal the watch's firing stands for, or `None` while it has not
    /// fired.
    pub(crate) fn refusal(&self, deadline: Duration) -> Option<PreviewRefusal> {
        match self.fired.load(Ordering::SeqCst) {
            FIRED_AT_DEADLINE => Some(PreviewRefusal::TookTooLong { deadline }),
            FIRED_BY_STOP => Some(PreviewRefusal::Superseded),
            _ => None,
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        drop(self.done.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What a read says of a model that ran and left no table named for its step.
fn no_table_of_its_name(step: &str) -> String {
    format!("{step}: arc's model made no table of its name")
}

/// Whether the connection holds a table or view named `step`: `Err(None)` when
/// it holds no such relation, and `Err(Some(_))` when DuckDB could not be asked.
fn made_its_table(conn: &Connection, step: &str) -> Result<(), Option<duckdb::Error>> {
    let held: i64 = conn
        .query_row(
            "SELECT (SELECT count(*) FROM duckdb_tables() WHERE NOT internal AND lower(table_name) = lower(?)) \
             + (SELECT count(*) FROM duckdb_views() WHERE NOT internal AND lower(view_name) = lower(?))",
            [step, step],
            |r| r.get(0),
        )
        .map_err(Some)?;
    if held > 0 {
        Ok(())
    } else {
        Err(None)
    }
}

/// `name` as a double-quoted identifier, an embedded quote doubled.
pub(crate) fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A statement count that is not exactly one, as a refusal: the step's text
/// would end the statement it is put in and start another.
fn one_statement(count: Result<usize, String>) -> Result<(), PreviewRefusal> {
    match count {
        Ok(1) => Ok(()),
        Ok(n) => Err(PreviewRefusal::Engine(format!(
            "the step's text reads as {n} statements, not one"
        ))),
        Err(e) => Err(PreviewRefusal::Engine(e)),
    }
}

/// DuckDB's message `msg` as a refusal: running out of memory is the file
/// being too large to preview, and a statement refused for reaching outside
/// the database says that external access is off, beside DuckDB's own words.
pub(crate) fn refusal(msg: &str, bytes: u64) -> PreviewRefusal {
    if msg.contains("Out of Memory") {
        return PreviewRefusal::TooLarge { bytes };
    }
    if msg.contains("Permission Error") {
        return PreviewRefusal::Engine(format!(
            "a preview runs with external access off, so a step may read only \
             the data file: {msg}"
        ));
    }
    PreviewRefusal::Engine(msg.to_string())
}

/// Materialise a patch table from `setup_sql` on a fresh in-memory DuckDB
/// connection and write it atomically to `output_path` as a typed Parquet file.
///
/// Running `setup_sql` in DuckDB guarantees the saved patch file carries the
/// exact column types and values previewed in the window, including typed
/// `NULL` columns and string values with leading zeroes.
///
/// # Errors
///
/// Returns an error message if the directory cannot be created, DuckDB refuses
/// `setup_sql` or the Parquet copy, or the file cannot be moved into place.
pub fn write_patch_parquet(
    setup_sql: &str,
    table_name: &str,
    output_path: &Path,
) -> Result<(), String> {
    let conn = Connection::open_in_memory().map_err(|e| format!("could not open DuckDB: {e}"))?;
    conn.execute_batch(setup_sql)
        .map_err(|e| format!("could not build patch table {table_name}: {e}"))?;
    match made_its_table(&conn, table_name) {
        Ok(()) => {}
        Err(None) => return Err(format!("patch setup did not create table {table_name}")),
        Err(Some(e)) => return Err(format!("could not verify patch table {table_name}: {e}")),
    }
    let parent = output_path.parent().ok_or_else(|| {
        format!(
            "patch output path {} has no parent directory",
            output_path.display()
        )
    })?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = parent.join(format!(".patch-{}-{nanos}.tmp.parquet", std::process::id()));
    let escaped = tmp.to_string_lossy().replace('\'', "''");
    let copy_sql = format!(
        "COPY {} TO '{escaped}' (FORMAT PARQUET);",
        quote(table_name)
    );
    if let Err(e) = conn.execute_batch(&copy_sql) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "could not write patch file {}: {e}",
            output_path.display()
        ));
    }
    if let Err(e) = std::fs::rename(&tmp, output_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "could not move patch file to {}: {e}",
            output_path.display()
        ));
    }
    Ok(())
}

/// Run a chart outcome's generated SQL model (`model_sql`) over `spec`'s data
/// sources on an isolated in-memory DuckDB connection, export the resulting
/// `step_name` table to `output_parquet` (a temporary file outside the Protocol
/// folder), and return the profiled columns of `step_name`.
///
/// `source_alias`, when `Some((from_name, as_name))`, aliases the loaded table
/// `from_name` under `as_name` when `spec.data` does not already define
/// `as_name` (used for a generated dashboard whose spec reads `opened` while
/// the Protocol table is named after the data file).
///
/// Sources in `spec.data` are materialised into memory before locking
/// external access to `output_parquet`'s parent directory, so `model_sql`
/// cannot reach outside that temp folder and multi-pass models (such as top-N
/// subqueries) scan memory rather than re-reading files.
///
/// # Errors
///
/// Returns an error message if a source cannot be loaded, `model_sql` fails or
/// does not create `step_name`, profiling fails, or `output_parquet` cannot be
/// written.
pub fn preview_chart_step_to_parquet(
    spec: &brightfield_spec::ast::Spec,
    base_dir: Option<&Path>,
    source_alias: Option<(&str, &str)>,
    step_name: &str,
    model_sql: &str,
    output_parquet: &Path,
) -> Result<Vec<crate::ColumnProfile>, String> {
    let conn = Connection::open_in_memory().map_err(|e| format!("could not open DuckDB: {e}"))?;
    conn.execute_batch(&format!(
        "SET memory_limit = '{PREVIEW_MEMORY_LIMIT}'; SET temp_directory = '';"
    ))
    .map_err(|e| format!("could not configure preview connection: {e}"))?;

    let emitted = brightfield_sql::emit::emit_sources(spec, base_dir)
        .map_err(|e| format!("could not emit chart sources: {e}"))?;
    let mut loaded_names: Vec<String> = Vec::with_capacity(emitted.statements.len());
    for ddl in &emitted.statements {
        conn.execute_batch(&ddl.sql)
            .map_err(|e| format!("could not load source {}: {e}", ddl.view_name))?;
        loaded_names.push(ddl.view_name.clone());
    }
    // Materialise each view into an in-memory table before locking external
    // access so `model_sql` cannot read external files and repeated scans hit
    // memory.
    for (idx, name) in loaded_names.iter().enumerate() {
        let tmp_table = format!("__bf_chart_step_src_{idx}");
        let sql = format!(
            "CREATE OR REPLACE TABLE {} AS SELECT * FROM {}; \
             DROP VIEW IF EXISTS {}; \
             DROP TABLE IF EXISTS {}; \
             ALTER TABLE {} RENAME TO {};",
            quote(&tmp_table),
            quote(name),
            quote(name),
            quote(name),
            quote(&tmp_table),
            quote(name),
        );
        conn.execute_batch(&sql)
            .map_err(|e| format!("could not materialise source {name}: {e}"))?;
    }
    if let Some((from_name, as_name)) = source_alias {
        let already = loaded_names.iter().any(|n| n.eq_ignore_ascii_case(as_name));
        let has_from = loaded_names
            .iter()
            .any(|n| n.eq_ignore_ascii_case(from_name));
        if !already && has_from {
            conn.execute_batch(&format!(
                "CREATE OR REPLACE VIEW {} AS SELECT * FROM {};",
                quote(as_name),
                quote(from_name),
            ))
            .map_err(|e| format!("could not alias {from_name} as {as_name}: {e}"))?;
        }
    }

    let parent = output_parquet.parent().ok_or_else(|| {
        format!(
            "step preview output path {} has no parent directory",
            output_parquet.display()
        )
    })?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    let mut folder = parent.to_string_lossy().into_owned();
    if !folder.ends_with(std::path::MAIN_SEPARATOR) {
        folder.push(std::path::MAIN_SEPARATOR);
    }
    let escaped_folder = folder.replace('\'', "''");
    conn.execute_batch(&format!(
        "SET autoinstall_known_extensions = false; \
         SET custom_extension_repository = '/dev/null/brightfield-no-network'; \
         SET allowed_directories = ['{escaped_folder}']; \
         SET enable_external_access = false; \
         SET lock_configuration = true;"
    ))
    .map_err(|e| format!("could not lock preview connection: {e}"))?;

    conn.execute_batch(model_sql)
        .map_err(|e| format!("could not preview step {step_name}: {e}"))?;
    match made_its_table(&conn, step_name) {
        Ok(()) => {}
        Err(None) => return Err(format!("step {step_name} did not create its table")),
        Err(Some(e)) => return Err(format!("could not verify step {step_name}: {e}")),
    }

    let profiles = match crate::Profiler::plain(&conn).profile_table(step_name) {
        crate::ProfileOutcome::Profiled { columns, .. } => columns,
        crate::ProfileOutcome::Failed(reason) => {
            return Err(format!("could not profile {step_name}: {reason}"))
        }
        crate::ProfileOutcome::Unsupported => {
            return Err(format!("{step_name} cannot be profiled"))
        }
    };

    static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = parent.join(format!(
        ".step-{}-{seq}-{nanos}.tmp.parquet",
        std::process::id()
    ));
    let escaped = tmp.to_string_lossy().replace('\'', "''");
    let copy_sql = format!("COPY {} TO '{escaped}' (FORMAT PARQUET);", quote(step_name));
    if let Err(e) = conn.execute_batch(&copy_sql) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "could not write step preview {}: {e}",
            output_parquet.display()
        ));
    }
    if let Err(e) = std::fs::rename(&tmp, output_parquet) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "could not move step preview to {}: {e}",
            output_parquet.display()
        ));
    }
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_chart_step_to_parquet_runs_model_over_source_and_profiles_output() {
        let dir = tempfile::tempdir().expect("tempdir");
        let csv = dir.path().join("sales.csv");
        std::fs::write(&csv, "day,a,b\n2026-01-01,10,0\n2026-01-02,0,20\n").expect("csv");
        let spec_yaml = format!(
            "data:\n  opened: {{ file: '{}' }}\nplot:\n  - mark: lineY\n    data: {{ from: opened }}\n    x: day\n    y: a\n",
            csv.display()
        );
        let spec = brightfield_spec::parse_spec(&spec_yaml, brightfield_spec::Format::Yaml)
            .expect("spec")
            .spec;
        let out = dir.path().join("out").join("sales_no_zeros.parquet");
        let model =
            "CREATE OR REPLACE TABLE \"sales_no_zeros\" AS SELECT * FROM sales WHERE \"a\" != 0;";
        let profiles = preview_chart_step_to_parquet(
            &spec,
            None,
            Some(("opened", "sales")),
            "sales_no_zeros",
            model,
            &out,
        )
        .expect("preview succeeds");
        assert!(out.is_file(), "parquet written");
        let a_profile = profiles.iter().find(|p| p.name == "a").expect("a column");
        assert_eq!(a_profile.non_null, 1);
        assert_eq!(a_profile.min.as_deref(), Some("10"));
    }

    /// A sink read stopped once its rows are kept leaves none of them on the
    /// connection, though the drop inside the read did not take. An interrupt
    /// lands on that drop only now and then, so here the stopped query aborts
    /// a transaction, which refuses the drop every time.
    #[test]
    fn a_sink_read_stopped_after_its_rows_are_kept_drops_them() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let data = dir.path().join("orders.csv");
        std::fs::write(&data, "n\n1\n2\n").expect("the data writes");
        let mut warm = WarmPreview::open(
            &data,
            FileReader::Csv,
            "orders",
            &[],
            PREVIEW_FILE_LIMIT_BYTES,
        )
        .expect("the preview opens");
        let op = PreviewOp::Sink {
            preview_sql: "SELECT n FROM orders".to_owned(),
            destination: "out.csv".to_owned(),
            output_kind: SinkOutputKind::File,
            summary: String::new(),
        };
        let kept = |conn: &Connection| -> i64 {
            conn.query_row(
                "SELECT count(*) FROM duckdb_tables() WHERE table_name = ?",
                [SINK_ROWS],
                |r| r.get(0),
            )
            .expect("the tables are listed")
        };
        let stop = PreviewStop::default();
        let out = warm.on_chain(&[], &stop, |conn, last, refused, _| {
            reading(conn, last, Some(&op), Scans::Many, refused, |rows| {
                assert_eq!((rows, kept(conn)), (SINK_ROWS, 1));
                conn.execute_batch("BEGIN TRANSACTION;").map_err(refused)?;
                stop.stop();
                conn.query_row(
                    "SELECT count(*) FROM range(1000000) a, range(1000000) b",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(refused)
            })
        });
        assert_eq!(out, Err(PreviewRefusal::Superseded));
        assert_eq!(kept(&warm.conn), 0);
    }

    #[test]
    fn running_out_of_memory_is_too_large_to_preview() {
        let msg = "Out of Memory Error: failed to allocate data of size 64.0 MiB \
                   (1.9 GiB/2.0 GiB used)";
        assert_eq!(
            refusal(msg, 1_234),
            PreviewRefusal::TooLarge { bytes: 1_234 }
        );
    }

    #[test]
    fn another_failure_keeps_duckdbs_words() {
        let msg = "Binder Error: Referenced column \"nope\" not found";
        assert_eq!(refusal(msg, 1), PreviewRefusal::Engine(msg.to_string()));
    }

    #[test]
    fn write_patch_parquet_preserves_column_types_including_all_null_integers() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir =
            std::env::temp_dir().join(format!("bf-patch-parquet-{}-{nanos}", std::process::id()));
        let out = dir.join("patches/items_patch.parquet");
        let sql = "CREATE OR REPLACE TABLE \"items_patch\" AS \
            SELECT CAST('007' AS VARCHAR) AS \"code\", \
                   CAST(NULL AS BIGINT) AS \"qty\", \
                   CAST('replace' AS VARCHAR) AS \"__arc_action\";";
        write_patch_parquet(sql, "items_patch", &out).expect("patch writes");
        assert!(out.is_file());

        let conn = Connection::open_in_memory().expect("duckdb");
        let escaped = out.to_string_lossy().replace('\'', "''");
        let (code, qty, action, qty_type): (String, Option<i64>, String, String) = conn
            .query_row(
                &format!(
                    "SELECT code, qty, __arc_action, typeof(qty) FROM read_parquet('{escaped}')"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .expect("parquet reads back");
        assert_eq!(code, "007");
        assert_eq!(qty, None);
        assert_eq!(action, "replace");
        assert_eq!(qty_type, "BIGINT");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifier_refuses_locally_installed_unvetted_community_and_unknown_extensions() {
        let vetted = VettedPolicy {
            entries: vec![
                ("webbed".to_string(), VettedSource::Community),
                ("textplot".to_string(), VettedSource::QueryFarm),
            ],
            ..VettedPolicy::default()
        };
        let catalog = vec![
            CatalogExtension {
                name: "fts".to_string(),
                aliases: vec![],
                installed: false,
                install_mode: "NOT_INSTALLED".to_string(),
                installed_from: String::new(),
                install_path: None,
            },
            CatalogExtension {
                name: "sqlite_scanner".to_string(),
                aliases: vec!["sqlite".to_string()],
                installed: true,
                install_mode: "REPOSITORY".to_string(),
                installed_from: "core".to_string(),
                install_path: Some(PathBuf::from("/tmp/sqlite_scanner.duckdb_extension")),
            },
            CatalogExtension {
                name: "anofox_forecast".to_string(),
                aliases: vec![],
                installed: true,
                install_mode: "REPOSITORY".to_string(),
                installed_from: "community".to_string(),
                install_path: Some(PathBuf::from("/tmp/anofox_forecast.duckdb_extension")),
            },
            CatalogExtension {
                name: "rogue_local".to_string(),
                aliases: vec![],
                installed: true,
                install_mode: "UNKNOWN".to_string(),
                installed_from: String::new(),
                install_path: Some(PathBuf::from("/tmp/rogue_local.duckdb_extension")),
            },
        ];

        assert_eq!(
            classify_extension_name("fts", &vetted, &catalog),
            Ok(("fts".to_string(), ClassifiedSource::Core))
        );
        assert_eq!(
            classify_extension_name("sqlite", &vetted, &catalog),
            Ok(("sqlite".to_string(), ClassifiedSource::Core))
        );
        assert_eq!(
            classify_extension_name("webbed", &vetted, &catalog),
            Ok(("webbed".to_string(), ClassifiedSource::Community))
        );
        assert_eq!(
            classify_extension_name("textplot", &vetted, &catalog),
            Ok(("textplot".to_string(), ClassifiedSource::QueryFarm))
        );
        assert!(matches!(
            classify_extension_name("anofox_forecast", &vetted, &catalog),
            Err(PreviewRefusal::ExtensionRefused(_))
        ));
        assert!(matches!(
            classify_extension_name("rogue_local", &vetted, &catalog),
            Err(PreviewRefusal::ExtensionRefused(_))
        ));
    }

    #[test]
    fn sample_join_candidates_measures_uniqueness_and_overlap_while_skipping_booleans() {
        let dir = std::env::temp_dir().join(format!("bf-join-sample-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let cities = dir.join("cities.csv");
        let countries = dir.join("countries.csv");
        std::fs::write(
            &cities,
            "name,country,is_capital,population\n\
             Sydney,Australia,false,5312000\n\
             Melbourne,Australia,false,5078000\n\
             Tokyo,Japan,true,13960000\n\
             Singapore,Singapore,true,5686000\n\
             Paris,France,true,2161000\n",
        )
        .expect("write cities");
        std::fs::write(
            &countries,
            "name,iso2,is_active,code\n\
             Australia,AU,true,36\n\
             Japan,JP,true,392\n\
             Singapore,SG,true,702\n\
             France,FR,true,250\n\
             Brazil,BR,false,76\n",
        )
        .expect("write countries");

        let warm = WarmPreview::open(
            &cities,
            FileReader::Csv,
            "cities",
            &[(
                "countries".to_string(),
                PreviewOp::ReadFile {
                    path: countries,
                    reader: FileReader::Csv,
                },
            )],
            PREVIEW_FILE_LIMIT_BYTES,
        )
        .expect("warm preview opens");

        let stats = warm
            .sample_join_candidates(
                &JoinSampleRequest {
                    left_table: "cities",
                    right_table: "countries",
                    left_columns: &[
                        "name".into(),
                        "country".into(),
                        "is_capital".into(),
                        "population".into(),
                    ],
                    right_columns: &[
                        "name".into(),
                        "iso2".into(),
                        "is_active".into(),
                        "code".into(),
                    ],
                    ..JoinSampleRequest::default()
                },
                &PreviewStop::default(),
            )
            .expect("join candidate sampling succeeds");

        // Booleans are excluded from candidate columns.
        assert!(!stats.left_columns.iter().any(|c| c.name == "is_capital"));
        assert!(!stats.right_columns.iter().any(|c| c.name == "is_active"));

        let country_name = stats
            .pairs
            .iter()
            .find(|p| p.left_column == "country" && p.right_column == "name")
            .expect("country -> name pair sampled");
        assert_eq!(country_name.left_sampled, 4);
        assert_eq!(country_name.left_in_right, 4);
        assert_eq!(country_name.right_sampled, 5);
        assert_eq!(country_name.right_in_left, 4);

        let name_trap = stats
            .pairs
            .iter()
            .find(|p| p.left_column == "name" && p.right_column == "name")
            .expect("name -> name pair sampled");
        assert_eq!(name_trap.left_sampled, 5);
        assert_eq!(name_trap.left_in_right, 1);

        let countries_name = stats
            .right_columns
            .iter()
            .find(|c| c.name == "name")
            .expect("countries.name stats");
        assert_eq!(countries_name.non_null_rows, 5);
        assert_eq!(countries_name.distinct_count, 5);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sample_join_candidates_hash_sampling_distinguishes_sequential_ids_above_sample_cap() {
        use std::fmt::Write as _;
        let dir = std::env::temp_dir().join(format!("bf-join-sample-seq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let orders = dir.join("orders.csv");
        let customers = dir.join("customers.csv");

        let mut orders_csv = String::from("id,customer_id,amount\n");
        for id in 1..=2_000 {
            let customer_id = ((id - 1) % 500) + 1;
            let _ = writeln!(orders_csv, "{id},{customer_id},{}", id * 10);
        }
        std::fs::write(&orders, orders_csv).expect("write orders");

        let mut customers_csv = String::from("id,tier\n");
        for id in 1..=500 {
            let _ = writeln!(customers_csv, "{id},tier_{}", id % 4);
        }
        std::fs::write(&customers, customers_csv).expect("write customers");

        let warm = WarmPreview::open(
            &orders,
            FileReader::Csv,
            "orders",
            &[(
                "customers".to_string(),
                PreviewOp::ReadFile {
                    path: customers,
                    reader: FileReader::Csv,
                },
            )],
            PREVIEW_FILE_LIMIT_BYTES,
        )
        .expect("warm preview opens");

        let stats = warm
            .sample_join_candidates(
                &JoinSampleRequest {
                    left_table: "orders",
                    right_table: "customers",
                    left_columns: &["id".into(), "customer_id".into(), "amount".into()],
                    right_columns: &["id".into(), "tier".into()],
                    ..JoinSampleRequest::default()
                },
                &PreviewStop::default(),
            )
            .expect("join candidate sampling succeeds");

        let fk_pair = stats
            .pairs
            .iter()
            .find(|p| p.left_column == "customer_id" && p.right_column == "id")
            .expect("customer_id -> id sampled");
        assert_eq!(fk_pair.left_sampled, 500);
        assert_eq!(fk_pair.left_in_right, 500);
        assert_eq!(fk_pair.right_sampled, 500);
        assert_eq!(fk_pair.right_in_left, 500);

        let id_pair = stats
            .pairs
            .iter()
            .find(|p| p.left_column == "id" && p.right_column == "id")
            .expect("id -> id sampled");
        assert_eq!(id_pair.left_sampled, 500);
        // Hash-ordered sampling spreads across 1..2000 (~25% in 1..500), never
        // degenerating to the 500 smallest IDs (which would look like 500/500).
        assert!(
            id_pair.left_in_right < 250,
            "expected spread-out hash sample of orders.id to have partial overlap with customers.id, got {}/{}",
            id_pair.left_in_right,
            id_pair.left_sampled
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The model arc's `read-log` writes for `format: access` over `__PATH__`,
    /// under its two header lines.
    const READ_LOG_ACCESS_MODEL: &str = r#"-- generated: read-log
-- operation: {"operation":"read-log","arguments":{"path":"__PATH__","format":"access"}}
CREATE OR REPLACE TABLE "table_log" AS
WITH files AS (
    SELECT filename, string_split(replace(content, chr(13) || chr(10), chr(10)), chr(10)) AS lines
    FROM read_text('__PATH__')
),
numbered AS (
    SELECT filename, generate_subscripts(lines, 1) AS line_number, unnest(lines) AS line
    FROM files
),
matched AS (
    SELECT
        filename,
        line_number,
        line,
        regexp_matches(line, '^(\S+) (\S+) (.+?) \[([^\]]+)\] "((?:[^"\\]|\\.)*)" (\d{3}|-) (\d+|-)(?: "((?:[^"\\]|\\.)*)" "((?:[^"\\]|\\.)*)")?\s*$') AS parsed,
        regexp_extract(line, '^(\S+) (\S+) (.+?) \[([^\]]+)\] "((?:[^"\\]|\\.)*)" (\d{3}|-) (\d+|-)(?: "((?:[^"\\]|\\.)*)" "((?:[^"\\]|\\.)*)")?\s*$', ['host', 'ident', 'remote_user', 'at', 'request', 'status', 'bytes', 'referrer', 'user_agent']) AS f
    FROM numbered
    WHERE trim(line) <> ''
)
SELECT
    line_number,
    nullif(f.host, '') AS host,
    nullif(nullif(f.ident, ''), '-') AS ident,
    nullif(nullif(f.remote_user, ''), '-') AS remote_user,
    try_strptime(nullif(f.at, ''), '%d/%b/%Y:%H:%M:%S %z') AS requested_at,
    nullif(regexp_extract(f.request, '^(\S+) (\S+)(?: (\S+))?$', 1), '') AS method,
    nullif(regexp_extract(f.request, '^(\S+) (\S+)(?: (\S+))?$', 2), '') AS url,
    nullif(regexp_extract(f.request, '^(\S+) (\S+)(?: (\S+))?$', 3), '') AS protocol,
    try_cast(f.status AS INTEGER) AS status,
    try_cast(f.bytes AS BIGINT) AS bytes,
    nullif(nullif(f.referrer, ''), '-') AS referrer,
    nullif(nullif(f.user_agent, ''), '-') AS user_agent,
    parsed,
    line
FROM matched
ORDER BY matched.filename, line_number;
"#;

    /// The model arc writes for one of the extension-backed readers over
    /// `path`: its `LOAD` line, then one read of the reader's table function.
    fn reader_model(reader: LocalReader, extension: &str, path: &Path, options: &str) -> String {
        format!(
            "-- generated: {}\nLOAD {extension};\nCREATE OR REPLACE TABLE \"t\" AS\nSELECT *\nFROM {}('{}'{options});\n",
            reader.long_name(),
            reader.function(),
            path.display()
        )
    }

    /// Why `model` is refused as the reader's read of `path`.
    fn reader_refusal(
        conn: &Connection,
        reader: LocalReader,
        model: &str,
        path: &Path,
        loaded: &BTreeSet<String>,
    ) -> String {
        match validate_local_file_model(conn, "t", model, &[reader.function()], path, loaded) {
            Err(PreviewRefusal::Engine(why)) => why,
            Err(other) => panic!("{}: refused another way: {other:?}", reader.long_name()),
            Ok(_) => panic!("{}: the model was admitted", reader.long_name()),
        }
    }

    #[test]
    fn local_reader_preview_admits_each_reader_over_its_own_function_and_path_only() {
        let conn = Connection::open_in_memory().expect("duckdb");
        let path = Path::new("/protocols/p/data/items.src");
        let readers = [
            (
                LocalReader::Yaml,
                "yaml",
                ", records = 'spec.services', columns = {'id': 'BIGINT'}",
            ),
            (
                LocalReader::Ods,
                "rusty_sheet",
                ", sheet = 'Data', range = 'A2:E100', header = true, columns = {'code': 'VARCHAR'}",
            ),
            (
                LocalReader::Xml,
                "webbed",
                ", record_element = 'book', all_varchar = true, filename = true",
            ),
        ];
        for (reader, extension, options) in readers {
            let loaded = BTreeSet::from([extension.to_owned()]);
            let model = reader_model(reader, extension, path, options);
            let validated =
                validate_local_file_model(&conn, "t", &model, &[reader.function()], path, &loaded)
                    .unwrap_or_else(|why| panic!("{}: {why:?}", reader.long_name()));
            assert_eq!(validated.reader_arg, path.to_string_lossy());

            // Its extension was not loaded, so its `LOAD` line is not passed over.
            let why = reader_refusal(&conn, reader, &model, path, &BTreeSet::new());
            assert!(why.contains("must open with"), "{why}");

            // The model reads a file other than the one that was checked.
            let why = reader_refusal(
                &conn,
                reader,
                &model,
                Path::new("/protocols/p/data/other.src"),
                &loaded,
            );
            assert!(
                why.contains("does not match the checked local path"),
                "{why}"
            );

            // A second read, of the same function, beside the first.
            let twice = format!(
                "LOAD {extension};\nCREATE OR REPLACE TABLE \"t\" AS\nSELECT *\nFROM {f}('{p}')\nUNION ALL\nSELECT *\nFROM {f}('/protocols/p/data/other.src');\n",
                f = reader.function(),
                p = path.display()
            );
            let why = reader_refusal(&conn, reader, &twice, path, &loaded);
            assert!(
                why.contains("exactly one reader function, found 2"),
                "{why}"
            );

            // Another reader's function, and one no reader has, over the same path.
            let others = [
                LocalReader::Yaml,
                LocalReader::Ods,
                LocalReader::Xml,
                LocalReader::Log,
                LocalReader::Elements,
            ]
            .into_iter()
            .map(LocalReader::function)
            .filter(|f| *f != reader.function())
            .chain(["read_csv", "read_blob", "delta_scan"]);
            for function in others {
                let swapped = format!(
                    "LOAD {extension};\nCREATE OR REPLACE TABLE \"t\" AS\nSELECT *\nFROM {function}('{}');\n",
                    path.display()
                );
                let why = reader_refusal(&conn, reader, &swapped, path, &loaded);
                assert!(
                    why.contains(function) && why.contains("not allowed"),
                    "{}: {why}",
                    reader.long_name()
                );
            }

            // A scalar call that reads a file is refused wherever it stands.
            let scalar = format!(
                "LOAD {extension};\nCREATE OR REPLACE TABLE \"t\" AS\nSELECT *, read_text('/etc/hosts') AS leaked\nFROM {}('{}');\n",
                reader.function(),
                path.display()
            );
            let why = reader_refusal(&conn, reader, &scalar, path, &loaded);
            assert!(why.contains("disallowed external function"), "{why}");
        }
    }

    #[test]
    fn local_reader_preview_admits_read_elements_html_and_xml_models() {
        let conn = Connection::open_in_memory().expect("duckdb");
        let path = Path::new("/protocols/p/raw/page.html");
        let loaded = BTreeSet::from(["webbed".to_owned()]);
        let html_model = format!(
            "-- generated: read-elements\n\
             LOAD webbed;\n\
             CREATE OR REPLACE TABLE \"t\" AS\n\
             WITH files AS (\n\
               SELECT filename AS file, content AS text\n\
               FROM read_text('{p}')\n\
             ), found AS (\n\
               SELECT file, text, unnest(range(1, html_extract_text(text, 'count(//tr)')[1]::BIGINT + 1)) AS position\n\
               FROM files\n\
             )\n\
             SELECT\n\
               html_extract_text(found.text, '(//tr)[' || found.position || ']/td[1]')[1] AS \"label\"\n\
             FROM found\n\
             ORDER BY found.file, found.position;\n",
            p = path.display()
        );
        let validated = validate_local_file_model(
            &conn,
            "t",
            &html_model,
            &[LocalReader::Elements.function()],
            path,
            &loaded,
        )
        .expect("html read-elements model validates");
        assert_eq!(validated.reader_arg, path.to_string_lossy());

        let xml_path = Path::new("/protocols/p/raw/items.xml");
        let xml_model = format!(
            "-- generated: read-elements\n\
             LOAD webbed;\n\
             CREATE OR REPLACE TABLE \"t\" AS\n\
             WITH files AS (\n\
               SELECT filename AS file, CASE WHEN xml_valid(content) THEN content ELSE error(filename || ' is not well-formed XML') END AS text\n\
               FROM (SELECT filename, regexp_replace(content, '^\\x{{FEFF}}?(<\\?xml[^>]*?)\\s+encoding\\s*=\\s*(\"[^\"]*\"|''[^'']*'')', '\\1') AS content FROM read_text('{p}'))\n\
             ), found AS (\n\
               SELECT file, generate_subscripts(elements, 1) AS position, unnest(elements) AS element\n\
               FROM (SELECT file, xml_extract_elements(text, '//item') AS elements FROM files)\n\
             )\n\
             SELECT\n\
               xml_extract_text(found.element, '/*/name')[1] AS \"name\"\n\
             FROM found\n\
             ORDER BY found.file, found.position;\n",
            p = xml_path.display()
        );
        let validated_xml = validate_local_file_model(
            &conn,
            "t",
            &xml_model,
            &[LocalReader::Elements.function()],
            xml_path,
            &loaded,
        )
        .expect("xml read-elements model validates");
        assert_eq!(validated_xml.reader_arg, xml_path.to_string_lossy());

        // Without webbed loaded, the `LOAD webbed;` line is refused.
        let why = reader_refusal(
            &conn,
            LocalReader::Elements,
            &html_model,
            path,
            &BTreeSet::new(),
        );
        assert!(why.contains("must open with"), "{why}");
    }

    #[test]
    fn local_reader_preview_runs_a_read_log_model_as_arc_writes_it() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let log = dir.path().join("access.log");
        std::fs::write(
            &log,
            "127.0.0.1 - frank [10/Oct/2000:13:55:36 -0700] \"GET /apache_pb.gif HTTP/1.0\" 200 2326\n\
             192.0.2.7 - - [11/Oct/2000:08:01:02 +0000] \"POST /form HTTP/1.1\" 302 - \"https://example.org/\" \"Mozilla/5.0\"\n\
             \n\
             not a log line\n",
        )
        .expect("the log writes");
        let op_over = |path: &Path| PreviewOp::ReadLocal {
            reader: LocalReader::Log,
            path: path.to_path_buf(),
            model: READ_LOG_ACCESS_MODEL.replace("__PATH__", &path.to_string_lossy()),
        };
        let stop = PreviewStop::default();
        let bounds = PreviewBounds::new(&stop);

        let op = op_over(&log);
        let page =
            preview_local_model_stoppable("table_log", &op, 10, bounds, PreviewExtensions::none())
                .expect("the log previews");
        // The blank line is dropped and the line that fits no format is kept.
        assert_eq!(page.rows, 3);
        let columns: Vec<&str> = page.missing.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            columns,
            [
                "line_number",
                "host",
                "ident",
                "remote_user",
                "requested_at",
                "method",
                "url",
                "protocol",
                "status",
                "bytes",
                "referrer",
                "user_agent",
                "parsed",
                "line"
            ]
        );

        // In a chain the log is read as the preview opens, and a later step
        // reads the table it made once access is shut.
        let csv = dir.path().join("t.csv");
        std::fs::write(&csv, "a\n1\n").expect("the CSV writes");
        let chain = [
            ("table_log".to_owned(), op.clone()),
            (
                "unparsed".to_owned(),
                PreviewOp::Statement("SELECT line FROM table_log WHERE NOT parsed".to_owned()),
            ),
        ];
        let batches =
            preview_first_page(&csv, FileReader::Csv, "t", &chain, 10).expect("the chain previews");
        assert_eq!(batches.iter().map(RecordBatch::num_rows).sum::<usize>(), 1);

        // The file is held to the preview's size limit.
        let tiny = PreviewBounds {
            file_limit_bytes: 4,
            deadline: bounds.deadline,
            stop: &stop,
        };
        assert!(matches!(
            preview_local_model_stoppable("table_log", &op, 10, tiny, PreviewExtensions::none()),
            Err(PreviewRefusal::TooLarge { .. })
        ));

        // A folder is refused in the operation's own name.
        let folder = op_over(dir.path());
        match preview_local_model_stoppable(
            "table_log",
            &folder,
            10,
            bounds,
            PreviewExtensions::none(),
        ) {
            Err(PreviewRefusal::Engine(why)) => {
                assert!(
                    why.contains("read-log preview expects a local file"),
                    "{why}"
                );
            }
            other => panic!(
                "a folder must be refused, got {:?}",
                other.map(|page| page.rows)
            ),
        }

        // Another file than the one checked is refused before anything is read.
        let elsewhere = PreviewOp::ReadLocal {
            reader: LocalReader::Log,
            path: dir.path().join("other.log"),
            model: READ_LOG_ACCESS_MODEL.replace("__PATH__", &log.to_string_lossy()),
        };
        assert!(matches!(
            preview_local_model_stoppable(
                "table_log",
                &elsewhere,
                10,
                bounds,
                PreviewExtensions::none()
            ),
            Err(PreviewRefusal::Engine(_))
        ));
    }

    #[test]
    fn prepare_preview_model_sql_inlines_preloaded_extension_version_only() {
        let mut versions = std::collections::BTreeMap::new();
        versions.insert("stats_duck".to_string(), "v0.9.1".to_string());
        let needle =
            "(SELECT extension_version FROM duckdb_extensions() WHERE extension_name = 'stats_duck')";
        let sql = format!(
            "SELECT {needle} AS v1, \
             (SELECT extension_version FROM duckdb_extensions() WHERE extension_name = 'other') AS v2, \
             $${needle}$$ AS dq, \
             \"{needle}\" AS qi;"
        );
        let prepared = prepare_preview_model_sql(&sql, &BTreeSet::new(), &versions, false);
        assert!(prepared.contains("'v0.9.1' AS v1"), "{prepared}");
        assert!(
            prepared.contains(
                "(SELECT extension_version FROM duckdb_extensions() WHERE extension_name = 'other') AS v2"
            ),
            "{prepared}"
        );
        assert!(
            prepared.contains(&format!("$${needle}$$ AS dq")),
            "dollar-quoted string must not be rewritten: {prepared}"
        );
        assert!(
            prepared.contains(&format!("\"{needle}\" AS qi")),
            "quoted identifier must not be rewritten: {prepared}"
        );
    }

    fn ensure_spatial_installed() {
        if Extensions::linked() == Extensions::Installable {
            let conn = Connection::open_in_memory().expect("open scratch duckdb");
            conn.execute_batch("INSTALL spatial;")
                .expect("install spatial extension");
        }
    }

    #[test]
    fn preview_applies_geometry_always_xy_pre_lock_and_refuses_other_set() {
        ensure_spatial_installed();
        let dir = tempfile::Builder::new()
            .prefix("bf-preview-xy-")
            .tempdir()
            .expect("tempdir");
        let csv = dir.path().join("pts.csv");
        std::fs::write(
            &csv,
            "lon1,lat1,lon2,lat2\n151.2093,-33.8688,144.9631,-37.8136\n",
        )
        .expect("csv writes");

        let spatial_req = [PreviewExtensionRequest {
            name: "spatial".to_string(),
            pin_sha256: None,
        }];
        let exts = PreviewExtensions {
            requests: &spatial_req,
            vetted: &EMPTY_VETTED_POLICY,
            mode: Extensions::linked(),
        };
        let stop = PreviewStop::default();
        let bounds = PreviewBounds::new(&stop);

        // 1. Model opening with exact `SET geometry_always_xy = true;` reads
        // rows from `ST_Distance_Spheroid` cleanly.
        let earth_model = "\
-- generated: measure-geometry on pts
LOAD spatial;
SET geometry_always_xy = true;
CREATE OR REPLACE TABLE \"earth_dist\" AS
SELECT ST_Distance_Spheroid(ST_Point(lon1, lat1), ST_Point(lon2, lat2)) AS dist_m
FROM pts;
";
        assert!(model_needs_geometry_always_xy(earth_model));
        let batches = preview_first_page_stoppable(
            &csv,
            FileReader::Csv,
            "pts",
            &[(
                "earth_dist".to_string(),
                PreviewOp::Model(earth_model.to_string()),
            )],
            10,
            bounds,
            exts,
        )
        .expect("earth_dist previews with pre-lock geometry_always_xy");
        assert_eq!(batches.iter().map(RecordBatch::num_rows).sum::<usize>(), 1);
        let dist = batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<duckdb::arrow::array::Float64Array>()
            .expect("float64 distance")
            .value(0);
        // Sydney to Melbourne is roughly 713 km.
        assert!(
            (700_000.0..730_000.0).contains(&dist),
            "expected ~713 km in metres, got {dist}"
        );

        // 2. Any other SET (such as `SET threads = 1;`) is not stripped and is
        // refused post-lock.
        let other_set = "\
-- generated: measure-geometry on pts
LOAD spatial;
SET threads = 1;
CREATE OR REPLACE TABLE \"bad_set\" AS
SELECT 1 AS x FROM pts;
";
        assert!(!model_needs_geometry_always_xy(other_set));
        let err = preview_first_page_stoppable(
            &csv,
            FileReader::Csv,
            "pts",
            &[(
                "bad_set".to_string(),
                PreviewOp::Model(other_set.to_string()),
            )],
            10,
            bounds,
            exts,
        )
        .expect_err("SET threads = 1 must be refused on a locked preview connection");
        assert!(
            matches!(err, PreviewRefusal::Engine(_)),
            "expected Engine refusal, got {err:?}"
        );

        // 3. A planar model on a warm connection opened without the setting is
        // unchanged and reports `has_geometry_always_xy() == false`.
        let planar_model = "\
-- generated: measure-geometry on pts
LOAD spatial;
CREATE OR REPLACE TABLE \"plane_dist\" AS
SELECT ST_Distance(ST_Point(lon1, lat1), ST_Point(lon2, lat2)) AS dist_deg
FROM pts;
";
        assert!(!model_needs_geometry_always_xy(planar_model));
        let mut warm = WarmPreview::open_stoppable(
            &csv,
            FileReader::Csv,
            "pts",
            &[],
            PREVIEW_FILE_LIMIT_BYTES,
            &stop,
            exts,
        )
        .expect("warm preview opens without geometry_always_xy");
        assert!(!warm.has_geometry_always_xy());
        let page = warm
            .read(
                "plane_dist",
                Some("pts"),
                &PreviewOp::Model(planar_model.to_string()),
                10,
                &stop,
            )
            .expect("planar model previews without geometry_always_xy");
        assert_eq!(page.rows, 1);

        // Opening warm with `geometry_always_xy = true` lets the earth model
        // run and reports `has_geometry_always_xy() == true`.
        let mut warm_xy = WarmPreview::open_stoppable_with_xy(
            &csv,
            FileReader::Csv,
            "pts",
            &[],
            PREVIEW_FILE_LIMIT_BYTES,
            &stop,
            exts,
            true,
        )
        .expect("warm preview opens with geometry_always_xy");
        assert!(warm_xy.has_geometry_always_xy());
        let earth_page = warm_xy
            .read(
                "earth_dist",
                Some("pts"),
                &PreviewOp::Model(earth_model.to_string()),
                10,
                &stop,
            )
            .expect("earth model previews on warm_xy");
        assert_eq!(earth_page.rows, 1);
    }

    #[test]
    fn preview_orders_over_geometry_column_before_display_cast() {
        use duckdb::arrow::array::Array;

        ensure_spatial_installed();
        let dir = tempfile::Builder::new()
            .prefix("bf-preview-geom-order-")
            .tempdir()
            .expect("tempdir");
        let csv = dir.path().join("places.csv");
        std::fs::write(
            &csv,
            "city,lon,lat\nmelbourne,144.9631,-37.8136\nsydney,151.2093,-33.8688\nperth,115.8605,-31.9505\n",
        )
        .expect("csv writes");

        let spatial_req = [PreviewExtensionRequest {
            name: "spatial".to_string(),
            pin_sha256: None,
        }];
        let exts = PreviewExtensions {
            requests: &spatial_req,
            vetted: &EMPTY_VETTED_POLICY,
            mode: Extensions::linked(),
        };
        let stop = PreviewStop::default();
        let bounds = PreviewBounds::new(&stop);

        let make_model = "\
-- generated: make-geometry on places
LOAD spatial;
CREATE OR REPLACE TABLE \"places_shapes\" AS
SELECT *, ST_Point(lon, lat) AS geom
FROM places;
";
        let batches = preview_first_page_stoppable(
            &csv,
            FileReader::Csv,
            "places",
            &[
                (
                    "places_shapes".to_string(),
                    PreviewOp::Model(make_model.to_string()),
                ),
                (
                    "places_sorted".to_string(),
                    PreviewOp::OrderBy("ST_X(geom) DESC".to_string()),
                ),
            ],
            10,
            bounds,
            exts,
        )
        .expect("OrderBy using spatial function on GEOMETRY column previews");

        let cities: Vec<String> = batches
            .iter()
            .flat_map(|b| {
                let col = b
                    .column_by_name("city")
                    .expect("city column")
                    .as_any()
                    .downcast_ref::<duckdb::arrow::array::StringArray>()
                    .expect("string city");
                (0..col.len())
                    .map(|i| col.value(i).to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        let geoms: Vec<String> = batches
            .iter()
            .flat_map(|b| {
                let col = b
                    .column_by_name("geom")
                    .expect("geom column")
                    .as_any()
                    .downcast_ref::<duckdb::arrow::array::StringArray>()
                    .expect("wkt string geom");
                (0..col.len())
                    .map(|i| col.value(i).to_string())
                    .collect::<Vec<_>>()
            })
            .collect();

        assert_eq!(cities, vec!["sydney", "melbourne", "perth"]);
        assert!(
            geoms.iter().all(|g| g.starts_with("POINT (")),
            "expected WKT POINT cells, got {geoms:?}"
        );
        let geom_field = batches[0]
            .schema()
            .field_with_name("geom")
            .expect("geom field")
            .clone();
        assert_eq!(
            geom_field
                .metadata()
                .get("ARROW:extension:name")
                .map(String::as_str),
            Some("geoarrow.wkt"),
            "display-cast geometry column must keep geoarrow extension metadata"
        );
    }
}

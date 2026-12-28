//! Structured errors for the DuckDB execution engine.

use brightfield_sql::error::EmitError;

/// Errors that can occur during spec execution.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// DuckDB connection setup failed.
    #[error("connection failed: {cause}")]
    ConnectionFailed {
        /// The underlying DuckDB error.
        cause: duckdb::Error,
    },

    /// A source's SQL installs a DuckDB extension, updates extensions, or
    /// loads one that is not built in, on a session whose extensions are
    /// built in ([`crate::Extensions::BuiltIn`]); or, on such a session, a
    /// source reads as more than one statement. Nothing of it ran.
    #[error("'{source_name}' was not read: {refusal}")]
    ExtensionRefused {
        /// The data source name from the spec.
        source_name: String,
        /// The sentence the analyst reads, naming the extension.
        refusal: String,
    },

    /// A data source DDL statement failed to execute.
    #[error("DDL failed for source '{source_name}': {cause}\n  SQL: {sql}")]
    DdlFailed {
        /// The data source name from the spec.
        source_name: String,
        /// The SQL statement that failed.
        sql: String,
        /// The underlying DuckDB error.
        cause: duckdb::Error,
    },

    /// A source was not read into memory because the copy could not be
    /// **bounded**, and an unbounded copy is not something this engine makes.
    ///
    /// Distinct from a copy DuckDB refused, which arrives as
    /// [`Self::ConnectionFailed`] carrying DuckDB's own words: this one means
    /// the guard could not be put in place, so the copy was not attempted.
    /// The source is untouched down both routes and still serves the file.
    #[error("'{source_name}' was not read into memory: {reason}")]
    CopyUnbounded {
        /// The source that stayed a view.
        source_name: String,
        /// Why the budget could not be established.
        reason: String,
    },

    /// A per-mark query failed to execute.
    #[error("query failed for mark {mark_index} ({mark_kind}): {cause}\n  SQL: {sql}")]
    QueryFailed {
        /// The depth-first mark index.
        mark_index: usize,
        /// The mark kind wire name (e.g. "dot", "lineY").
        mark_kind: String,
        /// The SQL statement that failed.
        sql: String,
        /// The underlying DuckDB error.
        cause: duckdb::Error,
    },

    /// A condition handed to a step-rows read was refused before any SQL
    /// holding it reached the connection, so nothing in it ran.
    ///
    /// Distinct from [`Self::QueryFailed`], which is DuckDB refusing a query
    /// the engine did send: this one means the engine did not send it.
    #[error("the condition `{condition}` was refused: {refusal}")]
    ConditionRefused {
        /// The condition, exactly as it was handed to the read.
        condition: String,
        /// Which rule refused it.
        refusal: ConditionRefusal,
    },

    /// A step-rows read was handed an order that would put a second statement
    /// on the session's connection, or that DuckDB cannot parse as one.
    ///
    /// The rule is [`Self::ConditionRefused`]'s, probed as
    /// `SELECT 1 ORDER BY <order>`.
    #[error("the order `{order}` was refused: {refusal}")]
    OrderRefused {
        /// The order, exactly as it was handed to the read.
        order: String,
        /// Which rule refused it.
        refusal: ConditionRefusal,
    },

    /// A cell was asked for in a row past the end of the view.
    #[error("the view has no row {row}")]
    NoSuchRow {
        /// The row asked for, counting from 0.
        row: u64,
    },

    /// Upstream SQL emission failed.
    #[error("emit failed: {cause}")]
    EmitFailed {
        /// The emission error from brightfield-sql.
        cause: EmitError,
    },

    /// A spec declares a remote (network-reached) data source, but the
    /// DuckDB extension it needs could not be loaded — so remote sources
    /// are disabled rather than served wrong. Local file specs are
    /// unaffected: they never attempt an extension load and never touch
    /// the network.
    #[error(
        "remote source '{source_name}' ({location}) is disabled: {reason} — \
         remote data needs the network; local file specs still work offline"
    )]
    RemoteDisabled {
        /// The data source name from the spec.
        source_name: String,
        /// The remote location the spec pointed at.
        location: String,
        /// Why the extension is unavailable (the DuckDB load error).
        reason: String,
    },

    /// A LOCAL data source (a `.ducklake` catalog on disk) needs a DuckDB
    /// extension that could not be loaded. Distinct from
    /// [`Self::RemoteDisabled`] because the data itself is local — it is
    /// the extension INSTALL, not the data, that needs the network, and
    /// the message must not claim otherwise.
    #[error(
        "source '{source_name}' ({location}) is disabled: {reason} — \
         the catalog is local, but reading it needs the DuckDB \
         '{extension}' extension; sources that don't need it still work"
    )]
    ExtensionUnavailable {
        /// The data source name from the spec.
        source_name: String,
        /// The local catalog location the spec pointed at.
        location: String,
        /// The extension this source needs (e.g. `ducklake`).
        extension: String,
        /// Why the extension is unavailable (the DuckDB load error).
        reason: String,
    },

    /// A channel's transform needs a DuckDB extension this session does not
    /// have, so its mark is not drawn. The page's other marks are.
    #[error("this chart needs the DuckDB '{extension}' extension: {reason}")]
    TransformUnavailable {
        /// The extension the transform is worked out with.
        extension: String,
        /// Why the session does not have it.
        reason: String,
    },

    /// A remote data source's SQL executed and failed — the network fetch
    /// itself is the cause (unreachable host, connection refused, an HTTP
    /// error from the far end). Raised for a failing source DDL at load
    /// AND for a failing query over a remote-backed mark mid-session (a
    /// remote view re-fetches on every execution, so the network can drop
    /// long after a successful load). Named separately from
    /// [`Self::DdlFailed`] / [`Self::QueryFailed`] so the surface names
    /// the network, never showing plausible-and-wrong local data instead.
    #[error(
        "remote source '{source_name}' could not be reached over the \
         network ({location}): {cause}"
    )]
    RemoteSourceFailed {
        /// The data source name from the spec.
        source_name: String,
        /// The remote location that could not be fetched.
        location: String,
        /// The underlying DuckDB error.
        cause: duckdb::Error,
    },

    /// The count of a table's rows that matched no shape could not be read
    /// ([`crate::Session::unmatched`]): a table or column that is not there,
    /// or a read DuckDB refused.
    #[error("the unmatched rows of {table} could not be counted: {reason}")]
    UnmatchedFailed {
        /// The table whose rows were counted.
        table: String,
        /// DuckDB's own words, or what did not read.
        reason: String,
    },

    /// A distinct-values options query failed (input widgets) —
    /// a bad column name, a vanished source, or a column type with no
    /// [`brightfield_spec::ast::SpecValue`] mapping. Per-input isolated:
    /// the caller warns and skips the one widget, never the dashboard.
    #[error("distinct values failed for {source_name}.{column}: {reason}")]
    DistinctFailed {
        /// The data source name from the spec.
        source_name: String,
        /// The column whose distinct values were requested.
        column: String,
        /// The underlying failure, stringified (a DuckDB error or an
        /// unsupported-type explanation).
        reason: String,
    },
}

/// Why a step-rows read refused its condition — see
/// [`EngineError::ConditionRefused`].
///
/// The rule is the one `arc` applies before it records a condition: probed as
/// `SELECT 1 WHERE <condition>`, the condition must be exactly one statement to
/// DuckDB's own parser. Each variant is one way of failing that rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConditionRefusal {
    /// DuckDB cannot parse the probe at all.
    #[error("{message}")]
    Unparseable {
        /// DuckDB's own parser message, verbatim.
        message: String,
    },

    /// DuckDB parses the probe as more than one statement: the condition holds
    /// a `;` outside a string or a comment, and whatever follows it would run
    /// on the connection as a statement of its own.
    #[error(
        "DuckDB reads it as {statements} statements — a `;` outside a string or a comment \
         ends the read's statement and begins another"
    )]
    SecondStatement {
        /// How many statements DuckDB split the probe into.
        statements: usize,
    },
}

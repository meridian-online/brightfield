//! What opening a data file costs: how many times it is read, and how long
//! the wait is.
//!
//! # Why this is measured separately from the interaction baseline
//!
//! Everything else in this harness times a gesture on a table that is already
//! open. This times the wait before the first picture — the one an analyst
//! meets first — and it is dominated by a different thing. A `file:` source is
//! a DuckDB view over `read_csv`, so **a statement issued over it reads and
//! re-parses the file**; the cost of an open is therefore a count of
//! statements times the cost of one read, and the count is what this module
//! reports.
//!
//! # The two numbers
//!
//! **The scan count** is what
//! [`Session::profile_sources_counting_scans`][counting] reports: the leaves of
//! DuckDB's physical plan for each statement the profile pass issues, summed.
//! It does not vary with the row count, so a test can read it off a small
//! fixture in a second and hold it to
//! [`brightfield_engine::profile::SCANS_PER_SOURCE`].
//!
//! **The wall time** is the whole of `brightfield_shell::data_file::open` —
//! the profile pass, the dashboard the profile chooses, and the first
//! composition over it — and it needs the full row count to be worth reading.
//!
//! [counting]: brightfield_engine::Session::profile_sources_counting_scans

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{
    profile, ColumnProfile, Engine, LoadOptions, ProfileOutcome, ScanTally, Session, SqlPredicate,
};
use brightfield_shell::dashboard::Dashboard;
use brightfield_shell::data_file;
use brightfield_shell::pipeline;
use brightfield_spec::analysis::{analyse_spec, build_brushable_bindings};
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::emit::emit_sources;
use brightfield_sql::ir::ScalarValue;
use duckdb::arrow::array::{Array, Int64Array};

use crate::stats::Stats;

/// Repeats used when `--quick` is passed to `--suite open-and-profile`.
pub const QUICK_REPEATS: usize = 1;

/// Minimum on-disk size for the deterministic heavy CSV fixture (1 GiB).
pub const HEAVY_1GIB_MIN_CSV_BYTES: u64 = 1024 * 1024 * 1024;

/// Binary MiB memory limit matching [`data_file::MATERIALISE_BUDGET_BYTES`]
/// (`512 * 1024 * 1024`) for the heavy materialised-spill comparison arm.
pub const HEAVY_1GIB_MEMORY_LIMIT_MIB: u64 = 512;

/// Empirical per-row CSV byte rate for [`heavy_dataset_select`], passed to
/// [`heavy_1gib_target_rows`] to derive [`heavy_1gib_rows`].
const ESTIMATED_HEAVY_CSV_BYTES_PER_ROW: f64 = 140.0;

/// Empirical per-row Parquet byte rate for [`heavy_dataset_select`], passed to
/// [`heavy_1gib_target_rows`] to derive [`heavy_1gib_rows`].
const ESTIMATED_HEAVY_PARQUET_BYTES_PER_ROW: f64 = 80.0;

/// Deterministic row count for `benchmarks/.data/heavy-1gib.{csv,parquet}`,
/// derived by [`heavy_1gib_target_rows`] from the calibrated per-row byte
/// rates so the CSV is at least 1 GiB (with 5% margin) and the matching
/// Parquet exceeds twice the 64 MiB [`data_file::MATERIALISE_UNDER_BYTES`]
/// pre-check.
#[must_use]
pub fn heavy_1gib_rows() -> u64 {
    heavy_1gib_target_rows(
        ESTIMATED_HEAVY_CSV_BYTES_PER_ROW,
        ESTIMATED_HEAVY_PARQUET_BYTES_PER_ROW,
    )
    .expect("calibrated per-row byte rates are finite and positive")
}

/// Round a millisecond figure or ratio to 3 decimal places for stable JSON.
fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// A table to open: how many rows, and how the columns divide by type.
///
/// The types are separated because the profile pass treats them differently —
/// only a numeric column carries moments and therefore a distribution, so a
/// numeric column is the one that used to add a read.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Shape {
    /// The fixture's name, and the stem of the CSV written for it.
    pub name: &'static str,
    /// Rows in the file.
    pub rows: u64,
    /// Numeric columns. The first takes [`BOUNDED_DISTINCT`] distinct values
    /// and no more, so both branches of the distribution are counted —
    /// `the_fixture_carries_a_bounded_column_and_a_wide_one` reads that back.
    pub numeric: usize,
    /// VARCHAR columns.
    pub text: usize,
    /// TIMESTAMP columns. These carry bounds and no moments, so they are the
    /// case that must NOT add a distribution.
    pub timestamps: usize,
}

impl Shape {
    /// Columns in the file.
    #[must_use]
    pub fn columns(&self) -> usize {
        self.numeric + self.text + self.timestamps
    }
}

/// A narrow table: two numeric columns, one of them bounded, and a label.
pub const NARROW: Shape = Shape {
    name: "narrow",
    rows: 14_133,
    numeric: 2,
    text: 1,
    timestamps: 0,
};

/// The wide table, at the row and column count of the file that motivated
/// this measurement: fourteen thousand rows and twenty-two columns.
///
/// **The row and column counts are the motivating file's; the type split is
/// not, and nothing here can check that it is.** Fourteen numeric, six text
/// and two temporal is a plausible split for a public measurement feed and it
/// is chosen for what it exercises: the numeric count is what the distribution
/// pass scales with, and the two temporal columns are the case that carries
/// bounds and must add no distribution at all. The fixture's size on disk is
/// not stated here either — [`Measured::bytes`] carries what the generator
/// actually wrote, so the record answers it and this sentence cannot go stale
/// against it.
pub const WIDE: Shape = Shape {
    name: "wide",
    rows: 14_133,
    numeric: 14,
    text: 6,
    timestamps: 2,
};

/// The shapes the harness reports, in report order.
pub const SHAPES: &[Shape] = &[NARROW, WIDE];

/// How many distinct values the bounded numeric column takes.
///
/// Under [`profile::VALUE_BAR_LIMIT`] on purpose: the distribution has two
/// branches, and `the_fixture_carries_a_bounded_column_and_a_wide_one` reads
/// back that this fixture reaches both of them. Both branches ride the same
/// statement now, which is why one that reached the binned branch alone would
/// leave half of it unexercised.
const BOUNDED_DISTINCT: u64 = 12;

/// One statement the profile pass issued, as it goes into the record.
#[derive(Debug, Clone, Serialize)]
pub struct StatementRecord {
    /// The statement's leaf count, or `null` where DuckDB declined to explain
    /// it.
    pub scans: Option<u32>,
    /// The statement, truncated for the record — the shape is the evidence,
    /// and a wide table's aggregate SELECT is thousands of characters of it.
    pub sql: String,
}

/// How far into a statement the record keeps.
const SQL_RECORDED: usize = 160;

/// One shape, opened and measured.
#[derive(Debug, Clone, Serialize)]
pub struct Measured {
    /// The shape this row is for.
    pub shape: Shape,
    /// Columns in the file.
    pub columns: usize,
    /// The CSV's size on disk, bytes.
    pub bytes: u64,
    /// Scan leaves summed over every statement the profile pass issued, or
    /// `null` where any one of them went unexplained.
    pub scans: Option<u32>,
    /// The bound `scans` is held to — [`profile::SCANS_PER_SOURCE`], carried
    /// into the record so a reader is not comparing against a number they have
    /// to go and look up.
    pub scan_bound: u32,
    /// Statements the pass issued, in order.
    pub statements: Vec<StatementRecord>,
    /// `Session::profile_sources` alone, milliseconds.
    pub profile: Option<Stats>,
    /// The whole of `data_file::open`, milliseconds.
    pub open: Option<Stats>,
    /// Tiles the dashboard chose for the file.
    pub tiles: usize,
    /// DuckDB executes the first composition performed — the queries marks
    /// are drawn from, which is **not** the number of times the table was
    /// read. See [`Measured::composition_scans`].
    pub composition_queries: usize,
    /// Scan leaves summed over every statement the first composition issued,
    /// or `null` where any one of them went unexplained.
    ///
    /// The counterpart of [`Measured::scans`] for the other term of the wait,
    /// taken through the same `EXPLAIN` and counted the same way. It is the
    /// larger of the two numbers on this row and the one the wait tracks: a
    /// mark query is one execute and its plan may read the table more than
    /// once, and the queries the composition issues *beside* the marks — the
    /// status band's two counts, the sample facts — are not executes at all.
    pub composition_scans: Option<u32>,
    /// Of those leaves, how many read the **file** rather than a relation the
    /// session holds in memory.
    ///
    /// **This is the number the claim about opening a data file is made in,
    /// and it is the one held to a bound.** A leaf is a leaf whatever it
    /// scans, and after [`brightfield_shell::data_file::open`] has read the
    /// file into a session-scoped table the composition's leaves are scans of
    /// that table — the same count, three orders of magnitude apart in cost.
    pub composition_file_reads: Option<u32>,
    /// The bound `composition_file_reads` is held to —
    /// [`brightfield_shell::pipeline::COMPOSITION_FILE_READS`], carried into
    /// the record so a reader is not comparing against a number they have to
    /// go and look up.
    pub composition_file_read_bound: u32,
    /// Whether the file was read into memory before composing — `false` above
    /// [`brightfield_shell::data_file::MATERIALISE_UNDER_BYTES`] on disk and
    /// `false` again where the copy did not fit
    /// [`brightfield_shell::data_file::MATERIALISE_BUDGET_BYTES`], and then
    /// `composition_file_reads` is under no bound.
    pub materialised: bool,
    /// The one read of the file, milliseconds — the term
    /// [`Measured::composition`] no longer carries. `null` when the file was
    /// not materialised.
    pub materialise: Option<Stats>,
    /// **What the copy cost in memory**, bytes, as DuckDB accounts for it —
    /// the figure the budget is denominated in, so this record says what an
    /// ordinary open of this shape spends rather than leaving it to be
    /// inferred from `bytes`, which is the file on disk and a different unit.
    /// `null` when the file was not materialised, or where DuckDB declined the
    /// question.
    pub materialise_bytes: Option<u64>,
    /// Statements the first composition issued, in order.
    pub composition_statements: Vec<StatementRecord>,
    /// `LiveDashboard::present` alone, milliseconds — the composition's own
    /// clock, taken from the same uncounted open [`Measured::open`] is.
    pub composition: Option<Stats>,
    /// Bare DuckDB SQL floor distribution, milliseconds: running Brightfield's
    /// plain profile SQL directly on a raw `duckdb::Connection` without
    /// FineType classification, view setup, or composition.
    pub duckdb_floor: Option<Stats>,
    /// Median bare DuckDB SQL floor, milliseconds (`duckdb_floor.p50_ms`).
    pub duckdb_floor_ms: Option<f64>,
    /// Ratio of median Brightfield open wall time (`total_open_ms`) to median
    /// bare DuckDB floor (`duckdb_floor_ms`).
    pub overhead_ratio: Option<f64>,
    /// Median ingest / materialise phase duration, milliseconds.
    pub ingest_or_materialise_ms: Option<f64>,
    /// Median incremental FineType semantic-classification phase duration,
    /// milliseconds (`0.0` when no FineType bundle is active).
    pub finetype_classify_ms: Option<f64>,
    /// Median column-profile pass duration without FineType, milliseconds.
    pub column_profile_ms: Option<f64>,
    /// Median first-composition duration (`composition.p50_ms`), milliseconds.
    pub first_compose_ms: Option<f64>,
    /// Median whole-open duration (`open.p50_ms`), milliseconds.
    pub total_open_ms: Option<f64>,
}

/// One caller-supplied `--dataset <path>` file, opened and measured with the
/// same bare DuckDB floor, scan counts, and phase breakdown as [`Measured`].
#[derive(Debug, Clone, Serialize)]
pub struct DatasetMeasured {
    /// File basename (never a full host path).
    pub name: String,
    /// Lowercased file extension (`csv`, `tsv`, `parquet`).
    pub format: String,
    /// Row count observed by the profile pass.
    pub rows: u64,
    /// Column count observed by the profile pass.
    pub columns: usize,
    /// File size on disk, bytes.
    pub bytes: u64,
    /// Profile scan leaves summed over every statement the profile pass issued.
    pub scans: Option<u32>,
    /// [`profile::SCANS_PER_SOURCE`].
    pub scan_bound: u32,
    /// Truncated SQL statements issued by the profile pass.
    pub statements: Vec<StatementRecord>,
    /// `Session::profile_sources` alone, milliseconds.
    pub profile: Option<Stats>,
    /// Whole `data_file::open_traced` duration, milliseconds.
    pub open: Option<Stats>,
    /// Tiles chosen for the dataset.
    pub tiles: usize,
    /// DuckDB mark executes on the first composition.
    pub composition_queries: usize,
    /// Total plan leaves across the first composition.
    pub composition_scans: Option<u32>,
    /// Plan leaves reading the file directly during the first composition.
    pub composition_file_reads: Option<u32>,
    /// [`pipeline::COMPOSITION_FILE_READS`].
    pub composition_file_read_bound: u32,
    /// Whether `data_file::open_traced` materialised the file into memory.
    pub materialised: bool,
    /// Materialisation copy duration, milliseconds (`null` if not materialised).
    pub materialise: Option<Stats>,
    /// DuckDB `IN_MEMORY_TABLE` bytes after materialisation (`null` when not materialised).
    pub materialise_bytes: Option<u64>,
    /// Truncated SQL statements issued by the first composition.
    pub composition_statements: Vec<StatementRecord>,
    /// `LiveDashboard::present` alone, milliseconds.
    pub composition: Option<Stats>,
    /// Bare DuckDB SQL floor distribution, milliseconds.
    pub duckdb_floor: Option<Stats>,
    /// Median bare DuckDB SQL floor, milliseconds.
    pub duckdb_floor_ms: Option<f64>,
    /// Ratio of `total_open_ms` to `duckdb_floor_ms`.
    pub overhead_ratio: Option<f64>,
    /// Median ingest / materialise phase duration, milliseconds.
    pub ingest_or_materialise_ms: Option<f64>,
    /// Median FineType classification delta, milliseconds.
    pub finetype_classify_ms: Option<f64>,
    /// Median column-profile pass duration without FineType, milliseconds.
    pub column_profile_ms: Option<f64>,
    /// Median first-composition duration, milliseconds.
    pub first_compose_ms: Option<f64>,
    /// Median whole-open duration, milliseconds.
    pub total_open_ms: Option<f64>,
}

/// Timings and non-vacuity checks for the heavy `read_in_place` arm (`file:` view).
#[derive(Debug, Clone, Serialize)]
pub struct HeavyArmResult {
    /// Whole open duration (`data_file::open_traced` with materialisation disabled), milliseconds.
    pub open_ms: f64,
    /// First crossfilter brush duration (`LiveDashboard::apply`), milliseconds.
    pub first_brush_ms: f64,
    /// Combined `open_ms + first_brush_ms`, milliseconds.
    pub total_ms: f64,
    /// Tiles composed on the dashboard.
    pub tiles: usize,
    /// Always `false` for the read-in-place arm.
    pub materialised: bool,
    /// Row count matching the brush interval (must be strictly inside `(0, unfiltered_rows)`).
    pub brushed_rows: u64,
    /// Unfiltered table row count.
    pub unfiltered_rows: u64,
}

/// Timings and spill telemetry for the heavy `materialised_spill` arm.
#[derive(Debug, Clone, Serialize)]
pub struct HeavySpillArmResult {
    /// Whole open duration (one file parse into session table under `memory_limit`,
    /// profile, dashboard selection, and first composition), milliseconds.
    pub open_ms: f64,
    /// Duration of the `CREATE TABLE ... AS SELECT * FROM "opened"` copy alone, milliseconds.
    pub materialise_ms: f64,
    /// First crossfilter brush duration (`LiveDashboard::apply`), milliseconds.
    pub first_brush_ms: f64,
    /// Combined `open_ms + first_brush_ms`, milliseconds.
    pub total_ms: f64,
    /// Tiles composed on the dashboard.
    pub tiles: usize,
    /// Always `true` when table creation succeeds.
    pub materialised: bool,
    /// Whether DuckDB wrote spill files or temporary storage under `temp_directory`.
    pub spill_files_written: bool,
    /// Peak observed bytes in `temp_directory` / DuckDB temporary storage.
    pub spill_bytes_peak: u64,
    /// Configured `SET memory_limit = '<N>MiB'` limit (512 MiB in production).
    pub memory_limit_mib: u64,
    /// Thread cap applied while `memory_limit_mib` is enforced (`CREATE TABLE`,
    /// dashboard composition, and first brush; lifted to baseline alongside
    /// `memory_limit` while `profile_sources()` runs) so per-thread reader
    /// buffers and query state stay within `memory_limit_mib`.
    pub spill_threads: u64,
    /// DuckDB `IN_MEMORY_TABLE` accounting after composition, bytes.
    pub in_memory_table_bytes: Option<u64>,
    /// Row count matching the brush interval.
    pub brushed_rows: u64,
    /// Unfiltered table row count.
    pub unfiltered_rows: u64,
}

/// Read-in-place vs. materialised-with-spill comparison for one heavy file format.
#[derive(Debug, Clone, Serialize)]
pub struct HeavyComparison {
    /// File format (`"csv"` or `"parquet"`).
    pub format: String,
    /// Row count of the heavy fixture.
    pub rows: u64,
    /// Column count of the heavy fixture.
    pub columns: usize,
    /// On-disk file size, bytes.
    pub bytes: u64,
    /// Memory limit enforced on the materialised arm, binary MiB (512).
    pub memory_limit_mib: u64,
    /// File kept as a view (`read_csv` / `read_parquet` on each statement).
    pub read_in_place: HeavyArmResult,
    /// File copied once into a session table under `memory_limit` with spill enabled.
    pub materialised_spill: HeavySpillArmResult,
    /// Whether the materialised arm triggered DuckDB disk spilling.
    pub spill_files_written: bool,
    /// Faster arm for `open_ms` alone (`"read_in_place"` or `"materialised_spill"`).
    pub faster_open_mode: &'static str,
    /// Faster arm for `first_brush_ms` alone (`"read_in_place"` or `"materialised_spill"`).
    pub faster_first_brush_mode: &'static str,
    /// Faster arm overall for `open_ms + first_brush_ms`.
    pub faster_mode: &'static str,
}

/// Write (or reuse) the CSV for `shape` under `dir`.
///
/// Each column is a pure function of the row index — the numeric and text
/// ones through DuckDB's `hash()`, as the interaction harness's datasets are,
/// and the temporal ones as the index counted in seconds from a fixed
/// timestamp. So a present file IS the fixture, and regeneration could only
/// reproduce it.
///
/// # Errors
///
/// The directory could not be created, or DuckDB would not write the file.
pub fn ensure_csv(conn: &duckdb::Connection, dir: &Path, shape: &Shape) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let path = dir.join(format!(
        "open_{}_{}x{}.csv",
        shape.name,
        shape.rows,
        shape.columns()
    ));
    if path.exists() {
        return Ok(path);
    }
    let writing = crate::data::writing_path(&path);
    let mut selects: Vec<String> = Vec::with_capacity(shape.columns());
    for c in 0..shape.numeric {
        if c == 0 {
            // The bounded column: few enough distinct values to take the
            // per-value branch.
            selects.push(format!(
                "(hash(i * 11 + 7) % {BOUNDED_DISTINCT})::DOUBLE AS measure_{c}"
            ));
        } else {
            selects.push(format!(
                "((hash(i * {} + {c}) % 1000000) / 1000.0)::DOUBLE AS measure_{c}",
                c * 7 + 3
            ));
        }
    }
    for c in 0..shape.text {
        selects.push(format!(
            "('label{c}_' || (hash(i * {} + {c}) % 500))::VARCHAR AS label_{c}",
            c * 13 + 5
        ));
    }
    for c in 0..shape.timestamps {
        selects.push(format!(
            "(TIMESTAMP '2020-01-01' + INTERVAL (i + {c}) SECOND) AS at_{c}"
        ));
    }
    let sql = format!(
        "COPY (SELECT {} FROM range({}) AS r(i)) TO '{}' (FORMAT CSV, HEADER)",
        selects.join(", "),
        shape.rows,
        writing.display()
    );
    conn.execute_batch(&sql).map_err(|e| {
        let _ = std::fs::remove_file(&writing);
        format!("generate {}: {e}", path.display())
    })?;
    crate::data::put_in_place(&writing, &path)?;
    Ok(path)
}

/// The open this run is measuring: the app's own, or the one a file too large
/// to copy takes.
///
/// **The second is here so the before-and-after is one binary run twice.**
/// Reading the file into memory is what the composition figures are about, and
/// comparing them against a number measured on another day, on another build,
/// under another machine's load is how a speed-up gets claimed that the change
/// did not produce. `--open-scan-no-materialise` measures the other branch,
/// minutes apart, on the same machine.
fn options(materialise: bool) -> data_file::OpenOptions {
    if materialise {
        data_file::OpenOptions::default()
    } else {
        data_file::OpenOptions {
            materialise_under_bytes: 0,
            ..data_file::OpenOptions::default()
        }
    }
}

/// The scan tally for one file, and the columns the profile found.
///
/// Runs the profile pass with counting on, which asks DuckDB to explain each
/// statement before issuing it. Timing anything from this run would be timing
/// the explaining, which is why the timed runs below are separate.
#[cfg(test)]
fn tally(path: &Path) -> Result<(ScanTally, usize), String> {
    let (tally, columns, _rows) = tally_with_rows(path, &LoadOptions::packaged())?;
    Ok((tally, columns))
}

fn tally_with_rows(
    path: &Path,
    load_options: &LoadOptions,
) -> Result<(ScanTally, usize, u64), String> {
    let spec = data_file::source_spec(path);
    let parsed = parse_spec(&spec, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let analysis = analyse_spec(&parsed.spec).map_err(|e| format!("analysis: {e}"))?;
    let load = Engine::new()
        .load_spec_with(parsed.spec, analysis, None, load_options)
        .map_err(|e| format!("load: {e}"))?;
    let (profiles, tally) = load.session.profile_sources_counting_scans();
    let (columns, rows) = profiles
        .iter()
        .find(|p| p.name == data_file::SOURCE)
        .map_or((0, 0), |p| match &p.outcome {
            ProfileOutcome::Profiled {
                columns, row_count, ..
            } => (columns.len(), *row_count),
            _ => (0, 0),
        });
    Ok((tally, columns, rows))
}

/// Capture the source view DDL and plain profile SQL statements for `path`
/// without FineType classification so the bare DuckDB floor runs the exact
/// profile SQL on a raw `duckdb::Connection`.
fn plain_profile_sql(path: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let spec = data_file::source_spec(path);
    let parsed = parse_spec(&spec, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let ddl = emit_sources(&parsed.spec, None)
        .map_err(|e| format!("emit sources: {e}"))?
        .statements
        .into_iter()
        .map(|s| s.sql)
        .collect::<Vec<_>>();
    let (plain_tally, _, _) = tally_with_rows(path, &LoadOptions::default())?;
    let stmts: Vec<String> = plain_tally.statements.into_iter().map(|s| s.sql).collect();
    if stmts.is_empty() {
        return Err(format!(
            "{}: plain profile pass emitted no SQL statements for bare DuckDB floor",
            path.display()
        ));
    }
    Ok((ddl, stmts))
}

/// One timed bare DuckDB SQL floor sample on a raw `duckdb::Connection`.
///
/// Returns `(view_ddl_ms, floor_ms)`. View DDL executes on the already-open
/// connection before the floor clock starts so connection setup and view setup
/// are excluded from the bare engine floor; every profile SQL statement is
/// prepared and drained to completion inside the floor clock.
fn time_duckdb_floor_once(ddl: &[String], stmts: &[String]) -> Result<(f64, f64), String> {
    let conn = duckdb::Connection::open_in_memory().map_err(|e| format!("duckdb: {e}"))?;
    let ddl_at = Instant::now();
    for sql in ddl {
        conn.execute_batch(sql)
            .map_err(|e| format!("floor view setup: {e}"))?;
    }
    let view_ddl_ms = ddl_at.elapsed().as_secs_f64() * 1000.0;
    let at = Instant::now();
    for sql in stmts {
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("floor prepare: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| format!("floor query: {e}"))?;
        while rows
            .next()
            .map_err(|e| format!("floor next: {e}"))?
            .is_some()
        {}
    }
    let floor_ms = at.elapsed().as_secs_f64() * 1000.0;
    Ok((view_ddl_ms, floor_ms))
}

/// One timed profile sample splitting plain DuckDB column profiling and
/// incremental FineType semantic classification.
struct ProfilePhaseSample {
    column_profile_ms: f64,
    finetype_classify_ms: f64,
    profile_total_ms: f64,
}

fn time_profile_phases(path: &Path) -> Result<ProfilePhaseSample, String> {
    let spec = data_file::source_spec(path);
    let parsed_plain = parse_spec(&spec, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
    let analysis_plain = analyse_spec(&parsed_plain.spec).map_err(|e| format!("analysis: {e}"))?;

    let plain_load = Engine::new()
        .load_spec_with(
            parsed_plain.spec,
            analysis_plain,
            None,
            &LoadOptions::default(),
        )
        .map_err(|e| format!("load: {e}"))?;

    let prof_at = Instant::now();
    let plain_profiles = plain_load.session.profile_sources();
    let column_profile_ms = prof_at.elapsed().as_secs_f64() * 1000.0;
    if plain_profiles.is_empty() {
        return Err("the profile pass reported no source".to_string());
    }

    let packaged = LoadOptions::packaged();
    if packaged.type_source.is_some() {
        let parsed_ft = parse_spec(&spec, Format::Yaml).map_err(|e| format!("parse: {e}"))?;
        let analysis_ft = analyse_spec(&parsed_ft.spec).map_err(|e| format!("analysis: {e}"))?;
        let ft_load = Engine::new()
            .load_spec_with(parsed_ft.spec, analysis_ft, None, &packaged)
            .map_err(|e| format!("load packaged: {e}"))?;
        let ft_at = Instant::now();
        let ft_profiles = ft_load.session.profile_sources();
        let profile_total_ms = ft_at.elapsed().as_secs_f64() * 1000.0;
        if ft_profiles.is_empty() {
            return Err("the packaged profile pass reported no source".to_string());
        }
        let finetype_classify_ms = (profile_total_ms - column_profile_ms).max(0.0);
        Ok(ProfilePhaseSample {
            column_profile_ms,
            finetype_classify_ms,
            profile_total_ms,
        })
    } else {
        Ok(ProfilePhaseSample {
            column_profile_ms,
            finetype_classify_ms: 0.0,
            profile_total_ms: column_profile_ms,
        })
    }
}

/// Common measurement output shared by synthetic shapes and `--dataset` files.
struct FileMeasurement {
    rows: u64,
    columns: usize,
    bytes: u64,
    scans: Option<u32>,
    statements: Vec<StatementRecord>,
    profile: Option<Stats>,
    open: Option<Stats>,
    tiles: usize,
    composition_queries: usize,
    composition_scans: Option<u32>,
    composition_file_reads: Option<u32>,
    materialised: bool,
    materialise: Option<Stats>,
    materialise_bytes: Option<u64>,
    composition_statements: Vec<StatementRecord>,
    composition: Option<Stats>,
    duckdb_floor: Option<Stats>,
    duckdb_floor_ms: Option<f64>,
    overhead_ratio: Option<f64>,
    ingest_or_materialise_ms: Option<f64>,
    finetype_classify_ms: Option<f64>,
    column_profile_ms: Option<f64>,
    first_compose_ms: Option<f64>,
    total_open_ms: Option<f64>,
}

fn measure_file_inner(
    path: &Path,
    label: &str,
    repeats: usize,
    materialise: bool,
) -> Result<FileMeasurement, String> {
    let bytes = std::fs::metadata(path)
        .map_err(|e| format!("stat {}: {e}", path.display()))?
        .len();
    let chosen = path.to_str().ok_or("fixture path is not UTF-8")?;

    let (tally, columns, rows) = tally_with_rows(path, &LoadOptions::packaged())?;

    // The composition's count, taken once and untimed for the same reason the
    // profile pass's is: the `EXPLAIN` before each statement is what makes the
    // count readable and is not what an open pays.
    let counting = data_file::OpenOptions {
        count_scans: true,
        ..options(materialise)
    };
    let (counted, composition_tally) =
        data_file::open_traced(chosen, &counting).map_err(|e| format!("{label}: {e}"))?;
    let mut tiles = counted.dashboard.tiles().len();
    let mut composition_queries = counted.live.executes();
    drop(counted);

    let mut profile_ms = Vec::with_capacity(repeats);
    let mut open_ms = Vec::with_capacity(repeats);
    let mut composition_ms = Vec::with_capacity(repeats);
    let mut materialise_ms = Vec::with_capacity(repeats);
    let mut floor_ms = Vec::with_capacity(repeats);
    let mut ingest_or_mat_ms = Vec::with_capacity(repeats);
    let mut finetype_ms = Vec::with_capacity(repeats);
    let mut col_profile_ms = Vec::with_capacity(repeats);

    if repeats > 0 {
        let (floor_ddl, floor_stmts) = plain_profile_sql(path)?;
        for _ in 0..repeats {
            let (view_ddl_ms, floor_sample_ms) = time_duckdb_floor_once(&floor_ddl, &floor_stmts)?;
            floor_ms.push(floor_sample_ms);

            let phase = time_profile_phases(path)?;
            profile_ms.push(phase.profile_total_ms);
            col_profile_ms.push(phase.column_profile_ms);
            finetype_ms.push(phase.finetype_classify_ms);

            let at = Instant::now();
            let (opened, trace) = data_file::open_traced(chosen, &options(materialise))
                .map_err(|e| format!("{label}: {e}"))?;
            open_ms.push(at.elapsed().as_secs_f64() * 1000.0);
            composition_ms.push(trace.composition_ms);
            if trace.materialised {
                materialise_ms.push(trace.materialise_ms);
                ingest_or_mat_ms.push(trace.materialise_ms);
            } else {
                ingest_or_mat_ms.push(view_ddl_ms);
            }
            tiles = opened.dashboard.tiles().len();
            composition_queries = opened.live.executes();
        }
    }

    let profile = Stats::from_ms(profile_ms);
    let open = Stats::from_ms(open_ms);
    let composition = Stats::from_ms(composition_ms);
    let materialise_stats = Stats::from_ms(materialise_ms);
    let duckdb_floor = Stats::from_ms(floor_ms);
    let duckdb_floor_ms = duckdb_floor.as_ref().map(|s| s.p50_ms);
    let total_open_ms = open.as_ref().map(|s| s.p50_ms);
    let first_compose_ms = composition.as_ref().map(|s| s.p50_ms);
    let ingest_or_materialise_ms = Stats::from_ms(ingest_or_mat_ms).map(|s| s.p50_ms);
    let finetype_classify_ms = Stats::from_ms(finetype_ms).map(|s| s.p50_ms);
    let column_profile_ms = Stats::from_ms(col_profile_ms).map(|s| s.p50_ms);
    let overhead_ratio = match (total_open_ms, duckdb_floor_ms) {
        (Some(open_p50), Some(floor_p50)) if floor_p50 > 0.0 => Some(round3(open_p50 / floor_p50)),
        _ => None,
    };

    Ok(FileMeasurement {
        rows,
        columns,
        bytes,
        scans: tally.scans(),
        statements: tally
            .statements
            .iter()
            .map(|s| StatementRecord {
                scans: s.scans,
                sql: s.sql.chars().take(SQL_RECORDED).collect(),
            })
            .collect(),
        profile,
        open,
        tiles,
        composition_queries,
        composition_scans: composition_tally.composition.scans(),
        composition_file_reads: composition_tally.composition.file_reads(),
        materialised: composition_tally.materialised,
        materialise: materialise_stats,
        // Taken from the counted open rather than from a timed repeat, for two
        // reasons: it is a size and not a duration, so the `EXPLAIN`ing that
        // makes the counted open the wrong place to read a clock does not
        // touch it; and `--repeats 0` is a legitimate way to run this suite
        // for its counts alone, and the loop above does not execute then.
        materialise_bytes: composition_tally.materialise_bytes,
        composition_statements: composition_tally
            .composition
            .statements
            .iter()
            .map(|s| StatementRecord {
                scans: s.scans,
                sql: s.sql.chars().take(SQL_RECORDED).collect(),
            })
            .collect(),
        composition,
        duckdb_floor,
        duckdb_floor_ms,
        overhead_ratio,
        ingest_or_materialise_ms,
        finetype_classify_ms,
        column_profile_ms,
        first_compose_ms,
        total_open_ms,
    })
}

/// Open `shape` and report what it cost.
///
/// `repeats` timed samples of each of the timed quantities; the scan tally
/// is taken once whatever `repeats` says, because it is a property of the plan
/// and not of the clock. **`repeats: 0` takes the tally and skips the clock
/// entirely**, which is what the tests below want: the scan count is the same
/// number on a 240-row fixture as on a 14,133-row one, and opening the wide
/// shape for real is seconds of tile queries that say nothing about it.
///
/// `materialise` is the open being measured — see [`options`]. `false` is the
/// branch a file too large to copy takes, and it is what the before-and-after
/// of reading the file into memory is measured against.
///
/// # Errors
///
/// The fixture could not be written, or the file would not open.
pub fn measure(
    conn: &duckdb::Connection,
    dir: &Path,
    shape: &Shape,
    repeats: usize,
    materialise: bool,
) -> Result<Measured, String> {
    let path = ensure_csv(conn, dir, shape)?;
    let inner = measure_file_inner(&path, shape.name, repeats, materialise)?;
    if inner.columns != shape.columns() {
        return Err(format!(
            "{}: the profile found {} columns and the fixture has {}",
            shape.name,
            inner.columns,
            shape.columns()
        ));
    }

    Ok(Measured {
        shape: *shape,
        columns: inner.columns,
        bytes: inner.bytes,
        scans: inner.scans,
        scan_bound: profile::SCANS_PER_SOURCE,
        statements: inner.statements,
        profile: inner.profile,
        open: inner.open,
        tiles: inner.tiles,
        composition_queries: inner.composition_queries,
        composition_scans: inner.composition_scans,
        composition_file_reads: inner.composition_file_reads,
        composition_file_read_bound: pipeline::COMPOSITION_FILE_READS,
        materialised: inner.materialised,
        materialise: inner.materialise,
        materialise_bytes: inner.materialise_bytes,
        composition_statements: inner.composition_statements,
        composition: inner.composition,
        duckdb_floor: inner.duckdb_floor,
        duckdb_floor_ms: inner.duckdb_floor_ms,
        overhead_ratio: inner.overhead_ratio,
        ingest_or_materialise_ms: inner.ingest_or_materialise_ms,
        finetype_classify_ms: inner.finetype_classify_ms,
        column_profile_ms: inner.column_profile_ms,
        first_compose_ms: inner.first_compose_ms,
        total_open_ms: inner.total_open_ms,
    })
}

/// Measure a caller-supplied flat data file (`--dataset <path>`).
///
/// Records only the file basename (never an absolute host path) alongside
/// bare DuckDB floor, scan counts, and phase breakdown.
///
/// # Errors
///
/// Returns an error if `path` is missing, refused by [`data_file::accept`],
/// not a flat CSV/TSV/Parquet file, or fails to open.
pub fn measure_dataset(
    path: &Path,
    repeats: usize,
    materialise: bool,
) -> Result<DatasetMeasured, String> {
    let chosen = path
        .to_str()
        .ok_or_else(|| format!("{}: path is not UTF-8", path.display()))?;
    let accepted = data_file::accept(chosen)?;
    let ext = accepted
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !data_file::FLAT_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!(
            "{}: --dataset expects a flat .csv, .tsv, or .parquet file",
            accepted.display()
        ));
    }
    let name = accepted
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dataset".to_string());

    let inner = measure_file_inner(&accepted, &name, repeats, materialise)?;
    Ok(DatasetMeasured {
        name,
        format: ext,
        rows: inner.rows,
        columns: inner.columns,
        bytes: inner.bytes,
        scans: inner.scans,
        scan_bound: profile::SCANS_PER_SOURCE,
        statements: inner.statements,
        profile: inner.profile,
        open: inner.open,
        tiles: inner.tiles,
        composition_queries: inner.composition_queries,
        composition_scans: inner.composition_scans,
        composition_file_reads: inner.composition_file_reads,
        composition_file_read_bound: pipeline::COMPOSITION_FILE_READS,
        materialised: inner.materialised,
        materialise: inner.materialise,
        materialise_bytes: inner.materialise_bytes,
        composition_statements: inner.composition_statements,
        composition: inner.composition,
        duckdb_floor: inner.duckdb_floor,
        duckdb_floor_ms: inner.duckdb_floor_ms,
        overhead_ratio: inner.overhead_ratio,
        ingest_or_materialise_ms: inner.ingest_or_materialise_ms,
        finetype_classify_ms: inner.finetype_classify_ms,
        column_profile_ms: inner.column_profile_ms,
        first_compose_ms: inner.first_compose_ms,
        total_open_ms: inner.total_open_ms,
    })
}

/// Compute the minimum deterministic row count so the heavy CSV exceeds 1 GiB
/// (with a 5% margin) and the matching Parquet exceeds twice the 64 MiB
/// [`data_file::MATERIALISE_UNDER_BYTES`] pre-check.
///
/// # Errors
///
/// Returns an error if either per-row byte rate is non-positive or non-finite.
pub fn heavy_1gib_target_rows(
    csv_bytes_per_row: f64,
    parquet_bytes_per_row: f64,
) -> Result<u64, String> {
    if !csv_bytes_per_row.is_finite() || csv_bytes_per_row <= 0.0 {
        return Err(format!("invalid csv_bytes_per_row: {csv_bytes_per_row}"));
    }
    if !parquet_bytes_per_row.is_finite() || parquet_bytes_per_row <= 0.0 {
        return Err(format!(
            "invalid parquet_bytes_per_row: {parquet_bytes_per_row}"
        ));
    }
    let rows_for_csv = ((HEAVY_1GIB_MIN_CSV_BYTES as f64 * 1.05) / csv_bytes_per_row).ceil() as u64;
    let rows_for_parquet =
        (((data_file::MATERIALISE_UNDER_BYTES as f64) * 2.0) / parquet_bytes_per_row).ceil() as u64;
    Ok(rows_for_csv.max(rows_for_parquet).max(1))
}

/// SQL SELECT body for the deterministic heavy dataset at `rows` rows.
///
/// Combines a bounded brushable measure (`measure_0`), six high-entropy
/// `DOUBLE` columns and two 16-hex-character strings (so the matching Parquet
/// stays well above the 64 MiB pre-check and exceeds 512 MiB in memory), a
/// categorical label, and a timestamp.
fn heavy_dataset_select(rows: u64) -> String {
    format!(
        "SELECT
            i::BIGINT AS id,
            (hash(i * 11 + 7) % 40)::DOUBLE AS measure_0,
            ((hash(i * 13 + 1) % 1000000000) / 1000.0)::DOUBLE AS measure_1,
            ((hash(i * 17 + 2) % 1000000000) / 1000.0)::DOUBLE AS measure_2,
            ((hash(i * 19 + 3) % 1000000000) / 1000.0)::DOUBLE AS measure_3,
            ((hash(i * 23 + 4) % 1000000000) / 1000.0)::DOUBLE AS measure_4,
            ((hash(i * 29 + 5) % 1000000000) / 1000.0)::DOUBLE AS measure_5,
            ((hash(i * 31 + 6) % 1000000000) / 1000.0)::DOUBLE AS measure_6,
            printf('%016x', hash(i * 37 + 7))::VARCHAR AS code_0,
            printf('%016x', hash(i * 41 + 8))::VARCHAR AS code_1,
            ('cat_' || (hash(i * 43 + 9) % 50))::VARCHAR AS label_0,
            (TIMESTAMP '2020-01-01' + INTERVAL (i % 86400000) SECOND) AS at_0
        FROM range({rows}) AS r(i)"
    )
}

/// Write a deterministic CSV and matching Parquet of `rows` rows under `dir`
/// as `<stem>.csv` and `<stem>.parquet`.
///
/// # Errors
///
/// Returns an error if the directory cannot be created or DuckDB fails to copy.
pub fn write_heavy_dataset_rows(
    conn: &duckdb::Connection,
    dir: &Path,
    stem: &str,
    rows: u64,
) -> Result<(PathBuf, PathBuf), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let csv_path = dir.join(format!("{stem}.csv"));
    let parquet_path = dir.join(format!("{stem}.parquet"));
    let select = heavy_dataset_select(rows);

    let writing_csv = crate::data::writing_path(&csv_path);
    let csv_sql = format!(
        "COPY ({select}) TO '{}' (FORMAT CSV, HEADER)",
        writing_csv.display()
    );
    conn.execute_batch(&csv_sql).map_err(|e| {
        let _ = std::fs::remove_file(&writing_csv);
        format!("generate {}: {e}", csv_path.display())
    })?;
    crate::data::put_in_place(&writing_csv, &csv_path)?;

    let writing_pq = crate::data::writing_path(&parquet_path);
    let pq_sql = format!(
        "COPY ({select}) TO '{}' (FORMAT PARQUET)",
        writing_pq.display()
    );
    conn.execute_batch(&pq_sql).map_err(|e| {
        let _ = std::fs::remove_file(&writing_pq);
        format!("generate {}: {e}", parquet_path.display())
    })?;
    crate::data::put_in_place(&writing_pq, &parquet_path)?;

    Ok((csv_path, parquet_path))
}

/// Generate (or reuse) deterministic `heavy-1gib.csv` (>= 1 GiB) and matching
/// `heavy-1gib.parquet` (> 64 MiB) under `data_dir`.
///
/// # Errors
///
/// Returns an error if generation fails or the resulting files do not meet the
/// 1 GiB CSV and > 64 MiB Parquet size invariants.
pub fn ensure_heavy_1gib(
    conn: &duckdb::Connection,
    data_dir: &Path,
) -> Result<(PathBuf, PathBuf), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("create {}: {e}", data_dir.display()))?;
    let csv_path = data_dir.join("heavy-1gib.csv");
    let parquet_path = data_dir.join("heavy-1gib.parquet");

    let csv_ok = std::fs::metadata(&csv_path)
        .map(|m| m.len() >= HEAVY_1GIB_MIN_CSV_BYTES)
        .unwrap_or(false);
    let pq_ok = std::fs::metadata(&parquet_path)
        .map(|m| m.len() > data_file::MATERIALISE_UNDER_BYTES)
        .unwrap_or(false);
    if csv_ok && pq_ok {
        return Ok((csv_path, parquet_path));
    }

    let (csv_path, parquet_path) =
        write_heavy_dataset_rows(conn, data_dir, "heavy-1gib", heavy_1gib_rows())?;
    let csv_bytes = std::fs::metadata(&csv_path)
        .map_err(|e| format!("stat {}: {e}", csv_path.display()))?
        .len();
    let pq_bytes = std::fs::metadata(&parquet_path)
        .map_err(|e| format!("stat {}: {e}", parquet_path.display()))?
        .len();
    if csv_bytes < HEAVY_1GIB_MIN_CSV_BYTES {
        return Err(format!(
            "heavy-1gib.csv is {csv_bytes} bytes, under 1 GiB ({HEAVY_1GIB_MIN_CSV_BYTES})"
        ));
    }
    if pq_bytes <= data_file::MATERIALISE_UNDER_BYTES {
        return Err(format!(
            "heavy-1gib.parquet is {pq_bytes} bytes, not above MATERIALISE_UNDER_BYTES ({})",
            data_file::MATERIALISE_UNDER_BYTES
        ));
    }
    Ok((csv_path, parquet_path))
}

fn scalar_i64(session: &mut Session, sql: &str) -> Result<i64, String> {
    let batches = session
        .execute_uncached(sql)
        .map_err(|e| format!("sql `{sql}`: {e}"))?;
    let batch = batches
        .into_iter()
        .find(|b| b.num_rows() > 0)
        .ok_or_else(|| format!("sql `{sql}` returned no rows"))?;
    let col = batch.column(0);
    if let Some(arr) = col.as_any().downcast_ref::<Int64Array>() {
        return Ok(arr.value(0));
    }
    Err(format!(
        "sql `{sql}` returned unexpected type {:?}",
        col.data_type()
    ))
}

/// Recursively count files and total bytes currently present under `dir`.
fn dir_file_stats(dir: &Path) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let (sub_files, sub_bytes) = dir_file_stats(&path);
            files += sub_files;
            bytes = bytes.saturating_add(sub_bytes);
        } else if let Ok(meta) = entry.metadata() {
            files += 1;
            bytes = bytes.saturating_add(meta.len());
        }
    }
    (files, bytes)
}

fn observe_spill(
    session: &mut Session,
    spill_dir: &Path,
    spill_files_written: &mut bool,
    spill_bytes_peak: &mut u64,
) {
    let (files, dir_bytes) = dir_file_stats(spill_dir);
    let temp_storage_bytes = scalar_i64(
        session,
        "SELECT COALESCE(SUM(temporary_storage_bytes), 0)::BIGINT FROM duckdb_memory()",
    )
    .ok()
    .and_then(|n| u64::try_from(n).ok())
    .unwrap_or(0);
    if files > 0 || dir_bytes > 0 || temp_storage_bytes > 0 {
        *spill_files_written = true;
    }
    *spill_bytes_peak = (*spill_bytes_peak).max(dir_bytes).max(temp_storage_bytes);
}

/// Apply the first interior interval brush on `live` and verify non-vacuity.
///
/// Returns `(first_brush_ms, unfiltered_rows, brushed_rows)`.
fn time_first_brush(
    live: &mut pipeline::LiveDashboard,
    dashboard: &Dashboard,
    columns: &[ColumnProfile],
) -> Result<(f64, u64, u64), String> {
    let spec_text = dashboard.to_spec();
    let parsed =
        parse_spec(&spec_text, Format::Yaml).map_err(|e| format!("parse brush spec: {e}"))?;
    let bindings = build_brushable_bindings(&parsed.spec);

    let (binding, col_name, lo, hi) = bindings
        .into_iter()
        .find_map(|b| {
            let col = b.channels.x.as_ref()?.column()?.to_string();
            let profile = columns.iter().find(|c| c.name == col)?;
            let moments = profile.moments.as_ref()?;
            if !moments.min.is_finite() || !moments.max.is_finite() || moments.max <= moments.min {
                return None;
            }
            let span = moments.max - moments.min;
            let lo = moments.min + span * 0.25;
            let hi = moments.min + span * 0.65;
            Some((b, col, lo, hi))
        })
        .ok_or_else(|| "no brushable numeric column with non-degenerate extent".to_string())?;

    let escaped_col = col_name.replace('"', "\"\"");
    let unfiltered_rows = u64::try_from(scalar_i64(
        live.coordinator().session_mut(),
        &format!("SELECT COUNT(*)::BIGINT FROM \"{}\"", data_file::SOURCE),
    )?)
    .map_err(|_| "negative unfiltered row count".to_string())?;
    let brushed_rows = u64::try_from(scalar_i64(
        live.coordinator().session_mut(),
        &format!(
            "SELECT COUNT(*)::BIGINT FROM \"{}\" WHERE \"{escaped_col}\" >= {lo:?} AND \"{escaped_col}\" <= {hi:?}",
            data_file::SOURCE
        ),
    )?)
    .map_err(|_| "negative brushed row count".to_string())?;
    if brushed_rows == 0 || brushed_rows >= unfiltered_rows {
        return Err(format!(
            "non-vacuity failure on brush {col_name} in [{lo}, {hi}]: matched {brushed_rows} of {unfiltered_rows} rows"
        ));
    }

    let interaction = Interaction::Select {
        name: binding.selection.clone(),
        contributor: binding.parent_plot,
        predicate: SqlPredicate::Interval {
            column: col_name,
            lo: ScalarValue::Float(lo),
            hi: ScalarValue::Float(hi),
            meta: None,
        },
    };
    let executes_before = live.executes();
    let at = Instant::now();
    let _composed = live.apply(interaction)?;
    let first_brush_ms = round3(at.elapsed().as_secs_f64() * 1000.0);
    if live.executes() <= executes_before {
        return Err("first brush issued no sibling tile queries".to_string());
    }
    Ok((first_brush_ms, unfiltered_rows, brushed_rows))
}

/// Time the heavy `read_in_place` arm (`file:` view, no materialisation).
///
/// Mirrors [`measure_materialised_spill_arm`] in query sequence (same plain
/// DuckDB profiling without semantic classification, same `Dashboard::of`,
/// same `reload_str` + `present`, and same first brush) at the session's
/// default DuckDB `memory_limit` and thread settings (left unchanged) so the
/// comparison reflects the trade-off between reading in place and spilling
/// under a 512 MiB cap.
///
/// # Errors
///
/// Returns an error if the file fails to open, has no drawable tiles, or the
/// first brush fails non-vacuity checks.
pub fn measure_read_in_place_arm(path: &Path) -> Result<HeavyArmResult, String> {
    let open_start = Instant::now();
    let source_spec = data_file::source_spec(path);
    let mut live = pipeline::LiveDashboard::load_str_unsampled(&source_spec, None)?.sampled();

    let columns = match live
        .coordinator()
        .session()
        .profile_sources()
        .into_iter()
        .find(|p| p.name == data_file::SOURCE)
        .map(|p| p.outcome)
    {
        Some(ProfileOutcome::Profiled { columns, .. }) => columns,
        Some(ProfileOutcome::Failed(reason)) => {
            return Err(format!(
                "{}: profile over file view failed: {reason}",
                path.display()
            ));
        }
        other => {
            return Err(format!(
                "{}: profile over file view failed: {other:?}",
                path.display()
            ));
        }
    };

    let dashboard = Dashboard::of(path, &columns);
    if dashboard.tiles().is_empty() {
        return Err(format!("{}: dashboard chose no tiles", path.display()));
    }
    let tiles = dashboard.tiles().len();
    let spec = dashboard.to_spec();
    let parsed_dash =
        parse_spec(&spec, Format::Yaml).map_err(|e| format!("parse dashboard spec: {e}"))?;
    if parsed_dash.spec.data.contains_key(data_file::ROWS) {
        let ddl = emit_sources(&parsed_dash.spec, None)
            .map_err(|e| format!("emit derived view ddl: {e}"))?;
        let session = live.coordinator().session_mut();
        for stmt in ddl.statements {
            session
                .execute_uncached(&stmt.sql)
                .map_err(|e| format!("setup derived file view: {e}"))?;
        }
    }
    live.reload_str(&spec)?;
    let _composed = live.present()?;
    let open_ms = round3(open_start.elapsed().as_secs_f64() * 1000.0);

    let (first_brush_ms, unfiltered_rows, brushed_rows) =
        time_first_brush(&mut live, &dashboard, &columns)?;

    Ok(HeavyArmResult {
        open_ms,
        first_brush_ms,
        total_ms: round3(open_ms + first_brush_ms),
        tiles,
        materialised: false,
        brushed_rows,
        unfiltered_rows,
    })
}

/// Compute the thread cap for a memory-limited spill session so per-thread
/// reader buffers, hash-aggregate tables, and buffer-pool working sets fit
/// inside `memory_limit_mib` without raising parallelism above
/// `baseline_threads`.
#[must_use]
pub fn spill_arm_threads(memory_limit_mib: u64, baseline_threads: u64) -> u64 {
    let budget_threads = (memory_limit_mib / 128).clamp(1, 4);
    if baseline_threads == 0 {
        budget_threads
    } else {
        baseline_threads.min(budget_threads)
    }
}

/// Captured baseline DuckDB session settings restored temporarily around
/// `Session::profile_sources()` (whose exact `quantile_cont` / `quantile_disc`
/// accumulators hold unspillable per-column value buffers that exceed 512 MiB
/// across 8M rows even on a single thread).
#[derive(Debug, Clone)]
struct SpillSessionBaseline {
    memory_limit: String,
    threads: u64,
    preserve_insertion_order: String,
}

/// Apply the spill-arm memory, thread, and insertion-order cap on `session`
/// and verify that the spill settings (including the previously configured
/// `temp_directory`) read back as active.
fn apply_spill_cap(
    session: &mut Session,
    memory_limit_mib: u64,
    spill_threads: u64,
) -> Result<(), String> {
    session
        .execute_uncached(&format!("SET memory_limit = '{memory_limit_mib}MiB'"))
        .map_err(|e| format!("set memory_limit: {e}"))?;
    session
        .execute_uncached(&format!("SET threads = {spill_threads}"))
        .map_err(|e| format!("set spill threads: {e}"))?;
    session
        .execute_uncached("SET preserve_insertion_order = false")
        .map_err(|e| format!("set preserve_insertion_order: {e}"))?;

    verify_spill_session_settings(session, memory_limit_mib, spill_threads)
}

/// Restore the baseline memory, thread, and insertion-order settings captured
/// before [`apply_spill_cap`] (leaving `temp_directory` configured).
fn restore_spill_baseline(
    session: &mut Session,
    baseline: &SpillSessionBaseline,
) -> Result<(), String> {
    let quoted_memory = baseline.memory_limit.replace('\'', "''");
    session
        .execute_uncached(&format!("SET memory_limit = '{quoted_memory}'"))
        .map_err(|e| format!("restore memory_limit: {e}"))?;
    session
        .execute_uncached(&format!("SET threads = {}", baseline.threads))
        .map_err(|e| format!("restore threads: {e}"))?;
    session
        .execute_uncached(&format!(
            "SET preserve_insertion_order = {}",
            baseline.preserve_insertion_order
        ))
        .map_err(|e| format!("restore preserve_insertion_order: {e}"))?;
    Ok(())
}

/// Parse DuckDB's human-formatted byte settings (such as `"512.0 MiB"`,
/// `"512MiB"`, or `"1.0 GiB"`) into bytes so [`verify_spill_session_settings`]
/// checks the active limit numerically rather than checking non-emptiness.
fn parse_duckdb_memory_bytes(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let split_at = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_str = trimmed[..split_at].trim();
    let unit = trimmed[split_at..].trim();
    let value: f64 = num_str.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scale: f64 = match unit {
        "" | "B" | "bytes" => 1.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "KB" => 1_000.0,
        "MB" => 1_000_000.0,
        "GB" => 1_000_000_000.0,
        "TB" => 1_000_000_000_000.0,
        _ => return None,
    };
    Some((value * scale).round() as u64)
}

/// Capture baseline settings, apply the spill cap, and return
/// `(baseline, spill_threads)`.
fn configure_spill_session(
    session: &mut Session,
    spill_dir: &Path,
    memory_limit_mib: u64,
) -> Result<(SpillSessionBaseline, u64), String> {
    let baseline_memory_limit = session
        .duckdb_setting("memory_limit")
        .map_err(|e| format!("read baseline memory_limit: {e}"))?;
    let baseline_threads_raw = session
        .duckdb_setting("threads")
        .map_err(|e| format!("read baseline threads: {e}"))?;
    let baseline_threads: u64 = baseline_threads_raw
        .trim()
        .parse()
        .map_err(|e| format!("parse baseline threads `{baseline_threads_raw}`: {e}"))?;
    let baseline_preserve = session
        .duckdb_setting("preserve_insertion_order")
        .map_err(|e| format!("read baseline preserve_insertion_order: {e}"))?;
    let baseline = SpillSessionBaseline {
        memory_limit: baseline_memory_limit,
        threads: baseline_threads,
        preserve_insertion_order: baseline_preserve,
    };
    let spill_threads = spill_arm_threads(memory_limit_mib, baseline.threads);
    // DuckDB forbids re-setting `temp_directory` once spill files have been
    // written to it, so configure it once up front and leave it active when
    // re-applying the memory/thread cap after `profile_sources()`.
    let escaped_spill = spill_dir.to_string_lossy().replace('\'', "''");
    session
        .execute_uncached(&format!("SET temp_directory = '{escaped_spill}'"))
        .map_err(|e| format!("set temp_directory: {e}"))?;
    apply_spill_cap(session, memory_limit_mib, spill_threads)?;
    Ok((baseline, spill_threads))
}

/// Confirm the spill-arm DuckDB settings are active rather than assuming `SET`
/// took effect or survived subsequent session work.
fn verify_spill_session_settings(
    session: &Session,
    expected_memory_limit_mib: u64,
    expected_threads: u64,
) -> Result<(), String> {
    let configured_temp = session
        .duckdb_setting("temp_directory")
        .map_err(|e| format!("read temp_directory: {e}"))?;
    if configured_temp.trim().is_empty() {
        return Err("temp_directory setting read back empty".to_string());
    }
    let configured_memory = session
        .duckdb_setting("memory_limit")
        .map_err(|e| format!("read memory_limit: {e}"))?;
    let expected_bytes = expected_memory_limit_mib.saturating_mul(1024 * 1024);
    let actual_bytes = parse_duckdb_memory_bytes(&configured_memory)
        .ok_or_else(|| format!("could not parse memory_limit setting `{configured_memory}`"))?;
    // Allow 5% rounding tolerance (min 1 MiB) for DuckDB's 1-decimal-place
    // GiB formatting (e.g. 1500 MiB formatted as "1.5 GiB").
    let tolerance = (expected_bytes / 20).max(1024 * 1024);
    if actual_bytes.abs_diff(expected_bytes) > tolerance {
        return Err(format!(
            "expected memory_limit ~{expected_memory_limit_mib}MiB ({expected_bytes} B), got `{configured_memory}` ({actual_bytes} B)"
        ));
    }
    let active_threads = session
        .duckdb_setting("threads")
        .map_err(|e| format!("read threads: {e}"))?;
    let expected_threads_str = expected_threads.to_string();
    if active_threads.trim() != expected_threads_str {
        return Err(format!(
            "expected spill threads to be {expected_threads_str}, got {active_threads}"
        ));
    }
    let active_preserve = session
        .duckdb_setting("preserve_insertion_order")
        .map_err(|e| format!("read preserve_insertion_order: {e}"))?;
    if !active_preserve.trim().eq_ignore_ascii_case("false") {
        return Err(format!(
            "expected preserve_insertion_order to be false under spill cap, got {active_preserve}"
        ));
    }
    Ok(())
}

/// Time the heavy `materialised_spill` arm: bypasses `MATERIALISE_UNDER_BYTES`,
/// sets `memory_limit = '<memory_limit_mib>MiB'`, `temp_directory = spill_dir`,
/// `threads = spill_arm_threads(memory_limit_mib, baseline_threads)`, and
/// `preserve_insertion_order = false` for materialisation (`CREATE TABLE`),
/// dashboard composition (`present`), and first crossfilter brush
/// (`time_first_brush`).
///
/// Baseline memory and thread settings are restored around
/// `Session::profile_sources()` because DuckDB's exact `quantile_cont` and
/// `quantile_disc` accumulators buffer non-null values in memory without
/// spilling (exceeding 512 MiB on the 8M-row, 9-quantile-column heavy fixture
/// even on a single thread). Immediately after `profile_sources()` returns,
/// the `memory_limit`, `threads`, and `preserve_insertion_order` spill cap is
/// re-applied so DuckDB evicts blocks back to `temp_directory` before
/// composition and first-brush measurement.
///
/// # Errors
///
/// Returns an error if DuckDB fails to configure settings, create the session
/// table, profile the materialised table, compose the dashboard, or execute a
/// non-vacuous first brush.
pub fn measure_materialised_spill_arm(
    path: &Path,
    spill_dir: &Path,
    memory_limit_mib: u64,
) -> Result<HeavySpillArmResult, String> {
    if memory_limit_mib == 0 {
        return Err("memory_limit_mib must be non-zero".to_string());
    }
    let _ = std::fs::remove_dir_all(spill_dir);
    std::fs::create_dir_all(spill_dir)
        .map_err(|e| format!("create spill dir {}: {e}", spill_dir.display()))?;

    let result = (|| -> Result<HeavySpillArmResult, String> {
        let open_start = Instant::now();
        let source_spec = data_file::source_spec(path);
        let mut live = pipeline::LiveDashboard::load_str_unsampled(&source_spec, None)?.sampled();

        let mat_table = format!("{}__bf_materialised", data_file::SOURCE);
        let mat_start = Instant::now();
        let (baseline, spill_threads) = {
            let session = live.coordinator().session_mut();
            let (baseline, spill_threads) =
                configure_spill_session(session, spill_dir, memory_limit_mib)?;

            session
                .execute_uncached(&format!(
                    "CREATE TABLE \"{mat_table}\" AS SELECT * FROM \"{}\"",
                    data_file::SOURCE
                ))
                .map_err(|e| format!("materialise with spill: {e}"))?;

            session
                .execute_uncached(&format!(
                    "CREATE OR REPLACE VIEW \"{}\" AS SELECT * FROM \"{mat_table}\"",
                    data_file::SOURCE
                ))
                .map_err(|e| format!("repoint view to materialised table: {e}"))?;

            let created = scalar_i64(
                session,
                &format!(
                    "SELECT COUNT(*)::BIGINT FROM duckdb_tables() WHERE table_name = '{mat_table}'"
                ),
            )?;
            if created != 1 {
                return Err(format!(
                    "expected session table `{mat_table}` to exist after materialisation, found {created}"
                ));
            }
            (baseline, spill_threads)
        };
        let materialise_ms = round3(mat_start.elapsed().as_secs_f64() * 1000.0);

        let mut spill_files_written = false;
        let mut spill_bytes_peak = 0u64;
        observe_spill(
            live.coordinator().session_mut(),
            spill_dir,
            &mut spill_files_written,
            &mut spill_bytes_peak,
        );

        // Temporarily lift the spill cap around `profile_sources()` because
        // Brightfield's profile pass evaluates exact `quantile_cont` /
        // `quantile_disc` across numeric and temporal columns in one pass,
        // which buffers ~580+ MiB of unspillable state on the 1 GiB fixture
        // even at `threads = 1`. Re-apply the spill cap immediately afterwards
        // so DuckDB evicts back under `memory_limit_mib` before dashboard
        // composition and first-brush timing.
        restore_spill_baseline(live.coordinator().session_mut(), &baseline)?;
        let profile_outcome = live
            .coordinator()
            .session()
            .profile_sources()
            .into_iter()
            .find(|p| p.name == data_file::SOURCE)
            .map(|p| p.outcome);

        let columns = match profile_outcome {
            Some(ProfileOutcome::Profiled { columns, .. }) => columns,
            Some(ProfileOutcome::Failed(reason)) => {
                return Err(format!(
                    "{}: profile over materialised table failed: {reason}",
                    path.display()
                ));
            }
            other => {
                return Err(format!(
                    "{}: profile over materialised table failed: {other:?}",
                    path.display()
                ));
            }
        };
        apply_spill_cap(
            live.coordinator().session_mut(),
            memory_limit_mib,
            spill_threads,
        )?;

        let dashboard = Dashboard::of(path, &columns);
        if dashboard.tiles().is_empty() {
            return Err(format!("{}: dashboard chose no tiles", path.display()));
        }
        let tiles = dashboard.tiles().len();
        let spec = dashboard.to_spec();
        // When the dashboard derives columns (e.g. timestamp buckets), its
        // generated spec declares `opened_rows` as the raw file and `opened`
        // as a SQL projection over `opened_rows`. Rebind both views onto the
        // materialised table so reload_str keeps the copy and every derived
        // column binds without re-reading the file.
        let parsed_dash =
            parse_spec(&spec, Format::Yaml).map_err(|e| format!("parse dashboard spec: {e}"))?;
        if parsed_dash.spec.data.contains_key(data_file::ROWS) {
            if let Some(opened_src) = parsed_dash.spec.data.get(data_file::SOURCE) {
                if let brightfield_spec::ast::DataSourceKind::Shorthand(sql)
                | brightfield_spec::ast::DataSourceKind::Query(sql) = &opened_src.kind
                {
                    let session = live.coordinator().session_mut();
                    session
                        .execute_uncached(&format!(
                            "CREATE OR REPLACE VIEW \"{}\" AS SELECT * FROM \"{mat_table}\"",
                            data_file::ROWS
                        ))
                        .map_err(|e| format!("repoint derived base view: {e}"))?;
                    session
                        .execute_uncached(&format!(
                            "CREATE OR REPLACE VIEW \"{}\" AS {sql}",
                            data_file::SOURCE
                        ))
                        .map_err(|e| format!("repoint derived projection view: {e}"))?;
                }
            }
        }
        live.reload_str(&spec)?;
        let _composed = live.present()?;
        let open_ms = round3(open_start.elapsed().as_secs_f64() * 1000.0);

        observe_spill(
            live.coordinator().session_mut(),
            spill_dir,
            &mut spill_files_written,
            &mut spill_bytes_peak,
        );
        let in_memory_table_bytes = live.coordinator().session().in_memory_table_bytes();

        let (first_brush_ms, unfiltered_rows, brushed_rows) =
            time_first_brush(&mut live, &dashboard, &columns)?;
        observe_spill(
            live.coordinator().session_mut(),
            spill_dir,
            &mut spill_files_written,
            &mut spill_bytes_peak,
        );
        verify_spill_session_settings(
            live.coordinator().session(),
            memory_limit_mib,
            spill_threads,
        )?;

        Ok(HeavySpillArmResult {
            open_ms,
            materialise_ms,
            first_brush_ms,
            total_ms: round3(open_ms + first_brush_ms),
            tiles,
            materialised: true,
            spill_files_written,
            spill_bytes_peak,
            memory_limit_mib,
            spill_threads,
            in_memory_table_bytes,
            brushed_rows,
            unfiltered_rows,
        })
    })();

    let _ = std::fs::remove_dir_all(spill_dir);
    result
}

/// Compare `read_in_place` against `materialised_spill` on `path`.
///
/// # Errors
///
/// Returns an error if either arm fails.
pub fn measure_heavy_comparison(
    path: &Path,
    format: &str,
    spill_root: &Path,
    memory_limit_mib: u64,
) -> Result<HeavyComparison, String> {
    let bytes = std::fs::metadata(path)
        .map_err(|e| format!("stat {}: {e}", path.display()))?
        .len();
    let (_tally, columns, rows) = tally_with_rows(path, &LoadOptions::default())?;
    let read_in_place = measure_read_in_place_arm(path)?;
    let spill_dir = spill_root.join(format!("{format}-{}", std::process::id()));
    let materialised_spill = measure_materialised_spill_arm(path, &spill_dir, memory_limit_mib)?;

    let faster_open_mode = if read_in_place.open_ms <= materialised_spill.open_ms {
        "read_in_place"
    } else {
        "materialised_spill"
    };
    let faster_first_brush_mode =
        if read_in_place.first_brush_ms <= materialised_spill.first_brush_ms {
            "read_in_place"
        } else {
            "materialised_spill"
        };
    let faster_mode = if read_in_place.total_ms <= materialised_spill.total_ms {
        "read_in_place"
    } else {
        "materialised_spill"
    };

    Ok(HeavyComparison {
        format: format.to_string(),
        rows,
        columns,
        bytes,
        memory_limit_mib,
        spill_files_written: materialised_spill.spill_files_written,
        read_in_place,
        materialised_spill,
        faster_open_mode,
        faster_first_brush_mode,
        faster_mode,
    })
}

/// Generate (or reuse) `heavy-1gib.{csv,parquet}` under `data_dir` and run
/// the read-in-place vs. materialised-with-spill comparison for both formats
/// with `SET memory_limit = '512MiB'` and `temp_directory` under
/// `<data_dir>/spill`.
///
/// # Errors
///
/// Returns an error if generation or either format's comparison fails.
pub fn run_heavy_1gib(
    conn: &duckdb::Connection,
    data_dir: &Path,
) -> Result<Vec<HeavyComparison>, String> {
    let (csv_path, parquet_path) = ensure_heavy_1gib(conn, data_dir)?;
    let spill_root = data_dir.join("spill");
    let mut out = Vec::with_capacity(2);
    for (format, path) in [("csv", csv_path), ("parquet", parquet_path)] {
        eprintln!(
            "heavy-1gib {format}: comparing read-in-place vs materialised ({HEAVY_1GIB_MEMORY_LIMIT_MIB}MiB spill) ..."
        );
        out.push(measure_heavy_comparison(
            &path,
            format,
            &spill_root,
            HEAVY_1GIB_MEMORY_LIMIT_MIB,
        )?);
    }
    Ok(out)
}

/// The measured shapes, as the lines the run prints.
#[must_use]
pub fn report(rows: &[Measured]) -> String {
    let mut out = String::new();
    out.push_str(
        "shape   rows    cols  numeric  bytes      tiles  profile      floor p50    \
         ratio  compose  reads/bound  in-memory  compose p50  open p50\n",
    );
    for m in rows {
        let p50 = |s: &Option<Stats>| {
            s.as_ref()
                .map_or_else(|| "?".to_string(), |s| format!("{:.1} ms", s.p50_ms))
        };
        let ms_opt = |v: Option<f64>| v.map_or_else(|| "?".to_string(), |v| format!("{v:.1} ms"));
        let ratio_opt = |v: Option<f64>| v.map_or_else(|| "?".to_string(), |v| format!("{v:.2}x"));
        let bounded = |scans: Option<u32>, bound: u32| {
            format!(
                "{}/{bound}",
                scans.map_or_else(|| "?".to_string(), |s| s.to_string())
            )
        };
        let _ = writeln!(
            out,
            "{:<7} {:<7} {:<5} {:<8} {:<10} {:<6} {:<12} {:<12} {:<6} {:<8} {:<12} {:<10} {:<12} {}",
            m.shape.name,
            m.shape.rows,
            m.columns,
            m.shape.numeric,
            m.bytes,
            m.tiles,
            bounded(m.scans, m.scan_bound),
            ms_opt(m.duckdb_floor_ms),
            ratio_opt(m.overhead_ratio),
            m.composition_scans
                .map_or_else(|| "?".to_string(), |s| s.to_string()),
            bounded(m.composition_file_reads, m.composition_file_read_bound),
            if m.materialised { "yes" } else { "no" },
            p50(&m.composition),
            p50(&m.open)
        );
    }
    out
}

/// Print-friendly summary for `--dataset` and `--heavy-1gib` rows.
#[must_use]
pub fn report_extras(datasets: &[DatasetMeasured], heavy: &[HeavyComparison]) -> String {
    let mut out = String::new();
    if !datasets.is_empty() {
        out.push_str("\ndataset                   fmt      rows      cols  scans  floor p50    open p50     ratio\n");
        for d in datasets {
            let scans = d
                .scans
                .map_or_else(|| "?".to_string(), |s| format!("{s}/{}", d.scan_bound));
            let floor = d
                .duckdb_floor_ms
                .map_or_else(|| "?".to_string(), |v| format!("{v:.1} ms"));
            let open = d
                .total_open_ms
                .map_or_else(|| "?".to_string(), |v| format!("{v:.1} ms"));
            let ratio = d
                .overhead_ratio
                .map_or_else(|| "?".to_string(), |v| format!("{v:.2}x"));
            let _ = writeln!(
                out,
                "{:<25} {:<8} {:<9} {:<5} {:<6} {:<12} {:<12} {}",
                d.name, d.format, d.rows, d.columns, scans, floor, open, ratio
            );
        }
    }
    if !heavy.is_empty() {
        out.push_str(
            "\nheavy-1gib  bytes        rip open     rip brush    mat open     mat brush    spill  faster\n",
        );
        for h in heavy {
            let _ = writeln!(
                out,
                "{:<11} {:<12} {:<12} {:<12} {:<12} {:<12} {:<6} {}",
                h.format,
                h.bytes,
                format!("{:.1} ms", h.read_in_place.open_ms),
                format!("{:.1} ms", h.read_in_place.first_brush_ms),
                format!("{:.1} ms", h.materialised_spill.open_ms),
                format!("{:.1} ms", h.materialised_spill.first_brush_ms),
                if h.spill_files_written { "yes" } else { "no" },
                h.faster_mode
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixture small enough to open inside a test, at each shape's column
    /// split.
    ///
    /// **The row count is dropped and the column split is not**, because the
    /// scan count is a property of the statement the pass writes and the
    /// statement is written from the columns. A test that needed the full
    /// fourteen thousand rows to see the defect would be a test nobody runs.
    /// **The declared shapes are fixed here, against literals, and this is
    /// the only place they are.**
    ///
    /// Every other test in this module is written in terms of `shape.numeric`
    /// and `shape.columns()` — `moments.len() == shape.numeric`,
    /// `binned == shape.numeric - 1` — so each of them holds the profiled
    /// output against the DECLARED shape and would pass at any declaration.
    /// Checking a declaration against itself is not a pin, and a test that
    /// re-derives a number from the number is one an author can cite as
    /// though it were.
    ///
    /// What the pin is for: `WIDE` is not an arbitrary big table. Its row and
    /// column counts are the ones from the file this whole measurement
    /// started at, and the committed record, the harness's printed table and
    /// the pull request all quote them. A shape that drifted would leave all
    /// of those describing a file nobody opened, with nothing red.
    ///
    /// `NARROW` is pinned for a nearer reason: the guard's vacuity check
    /// compares the two shapes' numeric counts, and raising the narrow shape
    /// is the cheapest wrong way to quiet a red guard.
    #[test]
    fn the_two_shapes_are_fixed_at_the_counts_they_were_chosen_for() {
        assert_eq!(
            WIDE.rows, 14_133,
            "the wide fixture's row count is the motivating file's and is \
             quoted in the committed record"
        );
        assert_eq!(
            WIDE.numeric, 14,
            "the wide fixture's numeric column count is what the distribution \
             pass scales with, so it is the count every figure about this \
             measurement rests on"
        );
        assert_eq!(WIDE.text, 6, "the wide fixture's VARCHAR column count");
        assert_eq!(
            WIDE.timestamps, 2,
            "the wide fixture's temporal column count — the columns that carry \
             bounds and must add no distribution"
        );
        assert_eq!(
            WIDE.columns(),
            22,
            "the wide fixture's column count is the motivating file's, and the \
             three counts above have to add up to it"
        );
        assert_eq!(
            NARROW.numeric, 2,
            "the narrow fixture's numeric column count, which the guard's \
             vacuity check is stated against"
        );
        assert_eq!(NARROW.columns(), 3, "the narrow fixture's column count");
    }

    fn small(shape: &Shape) -> Shape {
        Shape {
            rows: 240,
            ..*shape
        }
    }

    /// The tally for a shape, with the clock left out — see [`measure`] on
    /// why `repeats: 0` is the right call for a scan assertion.
    fn counted(shape: &Shape) -> Measured {
        let dir = std::env::temp_dir().join(format!(
            "bf-open-scan-{}-{}",
            std::process::id(),
            shape.name
        ));
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        measure(&conn, &dir, shape, 0, true).expect("measure")
    }

    /// **Opening a file reads it a bounded number of times, and the bound does
    /// not move with the column count.**
    ///
    /// Two assertions, and they fail for different reasons. The first is the
    /// bound: [`profile::SCANS_PER_SOURCE`] reads, whatever the table. The
    /// second is the shape of the old defect — a read per numeric column —
    /// and it is stated as the two shapes agreeing rather than as a number,
    /// because a bound alone cannot tell a constant from a count that happens
    /// to fit under it today.
    ///
    /// The vacuity guard is the third assertion: the wide shape has to carry
    /// materially more numeric columns than the narrow one, or "they agree"
    /// is a sentence about one table written twice.
    #[test]
    fn a_wide_table_is_read_no_more_often_than_a_narrow_one() {
        let narrow = counted(&small(&NARROW));
        let wide = counted(&small(&WIDE));

        assert!(
            wide.shape.numeric >= narrow.shape.numeric * 5,
            "the wide shape carries {} numeric columns against the narrow \
             shape's {} — too close for their agreeing to mean anything",
            wide.shape.numeric,
            narrow.shape.numeric
        );

        // The class first, the number second. This one holds however the
        // bound is written, so raising the bound to cover a count that has
        // gone proportional again does not buy the raise anything.
        assert_eq!(
            wide.scans, narrow.scans,
            "the {}-numeric-column table is read {:?} times and the \
             {}-numeric-column one {:?}, so the count tracks the columns: \
             {:#?}",
            wide.shape.numeric, wide.scans, narrow.shape.numeric, narrow.scans, wide.statements
        );
        assert_eq!(
            narrow.scans,
            Some(profile::SCANS_PER_SOURCE),
            "the narrow table's open read it {:?} times against a bound of {}: \
             {:#?}",
            narrow.scans,
            profile::SCANS_PER_SOURCE,
            narrow.statements
        );
        assert_eq!(
            wide.scans,
            Some(profile::SCANS_PER_SOURCE),
            "the {}-column table's open read it {:?} times against a bound of \
             {} — a read per numeric column is what this bound exists to \
             catch: {:#?}",
            wide.columns,
            wide.scans,
            profile::SCANS_PER_SOURCE,
            wide.statements
        );
    }

    /// **Composing the first screen reads the data file the same number of
    /// times whatever the tile count, and that number is
    /// [`pipeline::COMPOSITION_FILE_READS`].**
    ///
    /// Three assertions in a deliberate order, and they fail for different
    /// reasons.
    ///
    /// The **vacuity guard** comes first: the wide shape has to draw
    /// materially more tiles than the narrow one, or "they agree" is a
    /// sentence about one dashboard written twice. It is stated on the tiles
    /// rather than on the columns because tiles are what the composition
    /// issues statements for — a table of twenty columns that drew two tiles
    /// would satisfy a column-count guard and prove nothing.
    ///
    /// The **class** comes second: the two shapes agree. This holds however
    /// the bound is written, so raising the bound to cover a count that has
    /// gone proportional again does not buy the raise anything. It is the
    /// assertion that catches a composition reading the file once per tile,
    /// which is the defect the whole measurement started at.
    ///
    /// The **number** comes last. Restoring the per-tile shape reddens the
    /// assertion above it even if this literal is raised to fit.
    ///
    /// The second witness is the one that keeps the first honest:
    /// `composition_scans` — the leaf count, rather than the file-read subset
    /// of it — is asserted to be *larger* on the wide shape than on the
    /// narrow one. The
    /// composition still issues a statement per tile and their plans still
    /// have leaves; what changed is what those leaves read. Without this the
    /// file-read count could read zero because the attribution had stopped
    /// working, and a test that cannot tell "reads nothing" from "counts
    /// nothing" is testing nothing.
    #[test]
    fn composing_a_wide_dashboard_reads_the_file_no_more_often_than_a_narrow_one() {
        let narrow = counted(&small(&NARROW));
        let wide = counted(&small(&WIDE));

        assert!(
            wide.materialised && narrow.materialised,
            "the fixtures were not read into memory (narrow {}, wide {}), so              the bound below is not the thing this test is about",
            narrow.materialised,
            wide.materialised
        );
        assert!(
            wide.tiles >= narrow.tiles * 5,
            "the wide dashboard draws {} tiles against the narrow one's {} —              too close for their agreeing to mean anything",
            wide.tiles,
            narrow.tiles
        );

        // The class first, the number second.
        assert_eq!(
            wide.composition_file_reads, narrow.composition_file_reads,
            "composing {} tiles read the file {:?} times and composing {} read              it {:?}, so the count tracks the tiles: {:#?}",
            wide.tiles,
            wide.composition_file_reads,
            narrow.tiles,
            narrow.composition_file_reads,
            wide.composition_statements
        );
        assert_eq!(
            narrow.composition_file_reads,
            Some(pipeline::COMPOSITION_FILE_READS),
            "the narrow dashboard's composition read the file {:?} times              against a bound of {}: {:#?}",
            narrow.composition_file_reads,
            pipeline::COMPOSITION_FILE_READS,
            narrow.composition_statements
        );
        assert_eq!(
            wide.composition_file_reads,
            Some(pipeline::COMPOSITION_FILE_READS),
            "the {}-tile dashboard's composition read the file {:?} times              against a bound of {} — a read per tile is what this bound exists              to catch: {:#?}",
            wide.tiles,
            wide.composition_file_reads,
            pipeline::COMPOSITION_FILE_READS,
            wide.composition_statements
        );

        // The witness. The statements are still there and still have leaves;
        // a file-read count of zero that came from counting nothing would sit
        // beside a leaf count of zero, and this is what tells them apart.
        let (Some(wide_scans), Some(narrow_scans)) =
            (wide.composition_scans, narrow.composition_scans)
        else {
            panic!(
                "a composition statement went unexplained, so the file-read                  count above is reading past a hole: {:#?}",
                wide.composition_statements
            );
        };
        assert!(
            wide_scans > narrow_scans,
            "the wide composition planned {wide_scans} leaves and the narrow              one {narrow_scans}. The composition still issues a statement per              tile, so the wide one must plan more leaves than the narrow one —              equal counts here mean the leaf counter has stopped counting, and              then the file-read count above is zero for the wrong reason"
        );
        assert!(
            narrow_scans > 0,
            "the narrow composition planned no leaves at all, so both counts              above are about a composition that issued nothing"
        );
    }

    /// **The file-read count is a real subset and not a constant zero.**
    ///
    /// The bound above is zero, and a counter hard-wired to zero would pass
    /// it on both shapes. This is the case that must NOT be zero: the profile
    /// pass runs before the source has been materialised, over a view on
    /// `read_csv`, so its leaves are reads of the file and the two counts have
    /// to agree.
    ///
    /// It is also what pins the exclusion rule. If DuckDB stopped carrying a
    /// `Table` key, every leaf would count as a file read and this test would
    /// still pass — that is the safe direction. If the rule inverted, or the
    /// walk stopped finding leaves, this is where it goes red.
    #[test]
    fn the_profile_pass_reads_the_file_at_every_leaf_it_plans() {
        let shape = small(&WIDE);
        let dir = std::env::temp_dir().join(format!("bf-open-attrib-{}", std::process::id()));
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        let path = ensure_csv(&conn, &dir, &shape).expect("fixture");
        let (tally, _) = tally(&path).expect("tally");

        assert_eq!(
            tally.file_reads(),
            tally.scans(),
            "the profile pass runs before anything is materialised, so every              leaf it plans is a read of the file — {:?} of {:?} were counted              as one: {:#?}",
            tally.file_reads(),
            tally.scans(),
            tally.statements
        );
        assert_eq!(
            tally.file_reads(),
            Some(profile::SCANS_PER_SOURCE),
            "the profile pass read the file {:?} times against its own bound              of {}",
            tally.file_reads(),
            profile::SCANS_PER_SOURCE
        );
    }

    /// **A statement DuckDB would not explain is not a statement that cost
    /// nothing.**
    ///
    /// The tally carries an unexplained statement out as an absence rather
    /// than as a zero, and the bound above compares against `Some(_)` so the
    /// absence fails it. This is the assertion that says the absence is
    /// reachable at all — if every statement is explained, as it is here, the
    /// list is empty and the bound above is measuring something.
    #[test]
    fn every_statement_the_profile_pass_issues_is_explained() {
        let wide = counted(&small(&WIDE));
        let unexplained: Vec<&str> = wide
            .statements
            .iter()
            .filter(|s| s.scans.is_none())
            .map(|s| s.sql.as_str())
            .collect();
        assert!(
            unexplained.is_empty(),
            "DuckDB declined to explain {} of the {} statements, so the scan \
             count above is reading past a hole: {unexplained:#?}",
            unexplained.len(),
            wide.statements.len()
        );
        // Every statement carries at least one leaf, so the statement count
        // can never exceed the scan count — `<=` rather than `==` because
        // folding two of these statements into one would be a good change and
        // this is not the test that should refuse it.
        assert!(
            wide.statements.len() <= profile::SCANS_PER_SOURCE as usize,
            "the pass issued {} statements against a bound of {} reads: {:#?}",
            wide.statements.len(),
            profile::SCANS_PER_SOURCE,
            wide.statements
        );
    }

    /// **The wide fixture reaches both branches of the distribution.**
    ///
    /// One statement now carries the per-value branch and the binned branch
    /// together, so a fixture that reached only one of them would leave half
    /// the statement unexercised — and the half it left out is the half a
    /// mutation could break silently.
    #[test]
    fn the_fixture_carries_a_bounded_column_and_a_wide_one() {
        let shape = small(&WIDE);
        let dir = std::env::temp_dir().join(format!("bf-open-branches-{}", std::process::id()));
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        let path = ensure_csv(&conn, &dir, &shape).expect("fixture");

        let spec = data_file::source_spec(&path);
        let parsed = parse_spec(&spec, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analysis");
        let load = Engine::new()
            .load_spec_with(parsed.spec, analysis, None, &LoadOptions::packaged())
            .expect("load");
        let profiles = load.session.profile_sources();
        let columns = match &profiles
            .iter()
            .find(|p| p.name == data_file::SOURCE)
            .expect("the source")
            .outcome
        {
            ProfileOutcome::Profiled { columns, .. } => columns.clone(),
            other => panic!("the fixture did not profile: {other:?}"),
        };

        let moments: Vec<_> = columns.iter().filter_map(|c| c.moments.as_ref()).collect();
        assert_eq!(
            moments.len(),
            shape.numeric,
            "{} of the fixture's {} numeric columns carry moments",
            moments.len(),
            shape.numeric
        );

        let per_value = moments
            .iter()
            .filter(|m| matches!(m.distribution, brightfield_engine::Distribution::Values(_)))
            .count();
        let binned = moments
            .iter()
            .filter(|m| matches!(m.distribution, brightfield_engine::Distribution::Bins(_)))
            .count();
        assert_eq!(
            per_value, 1,
            "the bounded column should be the one taking the per-value branch"
        );
        assert_eq!(
            binned,
            shape.numeric - 1,
            "every other numeric column should be binned"
        );

        // Every row is counted exactly once, on both branches — the property
        // a combined statement could break by dropping a column's entries or
        // by counting one column's rows against another's slot.
        for (column, m) in columns.iter().filter(|c| c.moments.is_some()).zip(&moments) {
            let counted: u64 = match &m.distribution {
                brightfield_engine::Distribution::Values(v) => v.iter().map(|(_, n)| *n).sum(),
                brightfield_engine::Distribution::Bins(b) => b.iter().sum(),
            };
            assert_eq!(
                counted, column.non_null,
                "{}: the distribution counts {counted} rows and the column has \
                 {} non-null",
                column.name, column.non_null
            );
        }
    }

    /// **The harness itself opens a file and comes back with figures.**
    ///
    /// The two tests above take `repeats: 0`, which never calls
    /// `data_file::open` — so without this one the timed half of [`measure`]
    /// could be broken outright and the suite would stay green. The narrow
    /// shape, because what is proved here is that the path runs, and the
    /// narrow shape runs it with the fewest tiles.
    #[test]
    fn the_timed_half_of_the_harness_opens_a_file_and_reports() {
        let dir = std::env::temp_dir().join(format!("bf-open-timed-{}", std::process::id()));
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        let m = measure(&conn, &dir, &small(&NARROW), 1, true).expect("measure");

        let profile = m.profile.as_ref().expect("a timed profile sample");
        let open = m.open.as_ref().expect("a timed open sample");
        assert_eq!(profile.n, 1);
        assert_eq!(open.n, 1);
        assert!(
            open.min_ms >= profile.min_ms,
            "the whole open ({} ms) came in under the profile pass inside it \
             ({} ms), so one of the two is not timing what it says",
            open.min_ms,
            profile.min_ms
        );
        assert!(
            m.tiles > 0,
            "the dashboard chose no tile, so `open` timed a composition of \
             nothing"
        );
        assert_eq!(
            m.composition_queries, m.tiles,
            "{} tiles issued {} queries on the first composition",
            m.tiles, m.composition_queries
        );
        assert!(
            m.bytes > 0,
            "the fixture is empty, so every figure above is about no file"
        );
        assert!(
            report(&[m]).contains("narrow"),
            "the printed report does not name the shape it measured"
        );
    }

    #[test]
    fn phase_split_and_duckdb_floor_are_recorded_on_narrow_and_wide() {
        let dir = std::env::temp_dir().join(format!("bf-open-phases-{}", std::process::id()));
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");

        for shape in [small(&NARROW), small(&WIDE)] {
            let m = measure(&conn, &dir, &shape, 1, true).expect("measure");
            let floor = m
                .duckdb_floor_ms
                .expect("duckdb_floor_ms must be populated on timed runs");
            let ratio = m
                .overhead_ratio
                .expect("overhead_ratio must be populated on timed runs");
            let ingest = m
                .ingest_or_materialise_ms
                .expect("ingest_or_materialise_ms must be populated");
            let finetype = m
                .finetype_classify_ms
                .expect("finetype_classify_ms must be populated");
            let col_profile = m
                .column_profile_ms
                .expect("column_profile_ms must be populated");
            let compose = m
                .first_compose_ms
                .expect("first_compose_ms must be populated");
            let total = m.total_open_ms.expect("total_open_ms must be populated");

            assert!(floor > 0.0, "{}: duckdb_floor_ms was {floor}", shape.name);
            assert!(ratio > 0.0, "{}: overhead_ratio was {ratio}", shape.name);
            assert!(
                ingest >= 0.0,
                "{}: ingest_or_materialise_ms was {ingest}",
                shape.name
            );
            assert!(
                finetype >= 0.0,
                "{}: finetype_classify_ms was {finetype}",
                shape.name
            );
            assert!(
                col_profile > 0.0,
                "{}: column_profile_ms was {col_profile}",
                shape.name
            );
            assert!(
                compose > 0.0,
                "{}: first_compose_ms was {compose}",
                shape.name
            );
            assert!(total > 0.0, "{}: total_open_ms was {total}", shape.name);
            assert!(
                m.scans.is_some_and(|s| s <= profile::SCANS_PER_SOURCE),
                "{}: scans {:?} exceeded bound {}",
                shape.name,
                m.scans,
                profile::SCANS_PER_SOURCE
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn materialised_spill_arm_bypasses_precheck_sets_512mib_limit_and_tracks_spill() {
        let dir = std::env::temp_dir().join(format!("bf-open-spill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");

        // Compact Parquet fixture (~4 MiB on disk, ~90 MiB uncompressed in
        // DuckDB memory across 200k rows with 16k-row groups so each Parquet
        // decompression buffer stays ~8 MiB). Spills reliably under a tight
        // 64 MiB limit while leaving headroom for default-thread profiling on
        // high-core hosts and sitting far below the 512 MiB limit.
        let parquet_path = dir.join("spill_fixture.parquet");
        let sql = format!(
            "COPY (
                SELECT
                    i::BIGINT AS id,
                    (hash(i * 11 + 7) % 12)::DOUBLE AS measure_0,
                    ((hash(i * 17 + 3) % 1000) / 10.0)::DOUBLE AS measure_1,
                    (repeat('a', 420) || i::VARCHAR)::VARCHAR AS payload_0
                FROM range(200000) AS r(i)
            ) TO '{}' (FORMAT PARQUET, ROW_GROUP_SIZE 16384)",
            parquet_path.display()
        );
        conn.execute_batch(&sql).expect("generate spill fixture");

        // 1. Default 512 MiB limit: creates the session table under the spill
        //    cap and stays comfortably in memory without writing spill files.
        let spill_generous = dir.join("spill-generous");
        let generous = measure_materialised_spill_arm(
            &parquet_path,
            &spill_generous,
            HEAVY_1GIB_MEMORY_LIMIT_MIB,
        )
        .expect("generous spill arm");
        assert!(generous.materialised);
        assert_eq!(generous.memory_limit_mib, 512);
        assert!(generous.spill_threads >= 1 && generous.spill_threads <= 4);
        assert!(generous.open_ms > 0.0);
        assert!(generous.first_brush_ms > 0.0);
        assert!(generous.brushed_rows > 0 && generous.brushed_rows < generous.unfiltered_rows);
        assert!(
            !generous.spill_files_written,
            "a ~90 MiB table under 512 MiB limit should not spill"
        );

        // 2. Tight 64 MiB limit on the same fixture: proves temp_directory is
        //    configured, spill_threads drops to 1, and spill telemetry detects
        //    written spill files under the 64 MiB cap across materialisation,
        //    composition, and first brush while profile_sources() runs with
        //    the cap lifted.
        let spill_tight = dir.join("spill-tight");
        let tight = measure_materialised_spill_arm(&parquet_path, &spill_tight, 64)
            .expect("tight spill arm");
        assert!(tight.materialised);
        assert_eq!(tight.memory_limit_mib, 64);
        assert_eq!(tight.spill_threads, 1);
        assert!(tight.open_ms > 0.0);
        assert!(tight.first_brush_ms > 0.0);
        assert!(tight.brushed_rows > 0 && tight.brushed_rows < tight.unfiltered_rows);
        assert!(
            tight.spill_files_written,
            "tight 64 MiB memory limit over a ~90 MiB table must trigger DuckDB spill"
        );
        assert!(
            tight.spill_bytes_peak > 0,
            "spill_bytes_peak must be non-zero when spill_files_written is true"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spill_arm_thread_and_memory_policy_bounds_high_core_hosts_and_reapplies_cap_after_profile() {
        // High-core hosts (16 / 18 cores) are capped to 4 threads at 512 MiB
        // and 1 thread at 64 MiB; low-core hosts are never raised above baseline.
        assert_eq!(spill_arm_threads(512, 16), 4);
        assert_eq!(spill_arm_threads(512, 18), 4);
        assert_eq!(spill_arm_threads(64, 16), 1);
        assert_eq!(spill_arm_threads(256, 16), 2);
        assert_eq!(spill_arm_threads(512, 2), 2);
        assert_eq!(spill_arm_threads(512, 1), 1);
        assert_eq!(spill_arm_threads(4096, 16), 4);
        assert_eq!(spill_arm_threads(512, 0), 4);

        // Memory-limit readback parser handles DuckDB's formatted outputs and
        // rejects unparseable strings.
        assert_eq!(
            parse_duckdb_memory_bytes("512.0 MiB"),
            Some(512 * 1024 * 1024)
        );
        assert_eq!(parse_duckdb_memory_bytes("512MiB"), Some(512 * 1024 * 1024));
        assert_eq!(
            parse_duckdb_memory_bytes("1.0 GiB"),
            Some(1024 * 1024 * 1024)
        );
        assert_eq!(parse_duckdb_memory_bytes(""), None);
        assert_eq!(parse_duckdb_memory_bytes("not-a-size"), None);

        // Drive the real session transition: configure spill cap -> materialise
        // with spill -> lift to baseline for profile_sources() -> re-apply spill
        // cap without failing on an already-used temp_directory -> verify
        // verification catches any drifted setting.
        let dir = std::env::temp_dir().join(format!("bf-spill-policy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let spill_dir = dir.join("spill");
        std::fs::create_dir_all(&spill_dir).expect("create spill dir");
        let parquet_path = dir.join("wide_spill.parquet");
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        conn.execute_batch(&format!(
            "COPY (
                SELECT
                    i::BIGINT AS id,
                    (hash(i * 11 + 7) % 12)::DOUBLE AS measure_0,
                    ((hash(i * 13 + 1) % 100000) / 10.0)::DOUBLE AS measure_1,
                    ((hash(i * 17 + 2) % 100000) / 10.0)::DOUBLE AS measure_2,
                    ((hash(i * 19 + 3) % 100000) / 10.0)::DOUBLE AS measure_3,
                    (repeat('x', 360) || i::VARCHAR)::VARCHAR AS payload_0
                FROM range(120000) AS r(i)
            ) TO '{}' (FORMAT PARQUET, ROW_GROUP_SIZE 16384)",
            parquet_path.display()
        ))
        .expect("write parquet");

        let source_spec = data_file::source_spec(&parquet_path);
        let mut live = pipeline::LiveDashboard::load_str_unsampled(&source_spec, None)
            .expect("load source")
            .sampled();
        let session = live.coordinator().session_mut();
        let (baseline, spill_threads) =
            configure_spill_session(session, &spill_dir, 48).expect("configure spill");
        assert_eq!(spill_threads, 1);

        session
            .execute_uncached(&format!(
                "CREATE TABLE \"{}__bf_materialised\" AS SELECT * FROM \"{}\"",
                data_file::SOURCE,
                data_file::SOURCE
            ))
            .expect("materialise with spill");
        session
            .execute_uncached(&format!(
                "CREATE OR REPLACE VIEW \"{}\" AS SELECT * FROM \"{}__bf_materialised\"",
                data_file::SOURCE,
                data_file::SOURCE
            ))
            .expect("repoint view");

        let mut spilled = false;
        let mut peak = 0u64;
        observe_spill(session, &spill_dir, &mut spilled, &mut peak);
        assert!(
            spilled && peak > 0,
            "48 MiB limit over ~55 MiB table must spill to temp_directory"
        );

        // Lifting to baseline restores baseline threads/memory_limit so
        // profile_sources() runs cleanly, and verify_spill_session_settings
        // rejects the lifted state (non-vacuity check on the verifier).
        restore_spill_baseline(session, &baseline).expect("restore baseline");
        assert!(
            verify_spill_session_settings(session, 48, spill_threads).is_err(),
            "verifier must fail when spill cap is lifted back to baseline"
        );
        let profiled = live
            .coordinator()
            .session()
            .profile_sources()
            .into_iter()
            .find(|p| p.name == data_file::SOURCE)
            .expect("profile source");
        assert!(
            matches!(profiled.outcome, ProfileOutcome::Profiled { .. }),
            "profile_sources over spilled table should succeed: {:?}",
            profiled.outcome
        );

        // Re-applying the spill cap after temp_directory has already been used
        // must succeed (without attempting to switch temp_directory) and keep
        // memory_limit, threads, and preserve_insertion_order enforced.
        let session = live.coordinator().session_mut();
        apply_spill_cap(session, 48, spill_threads).expect("re-apply spill cap");
        verify_spill_session_settings(session, 48, spill_threads).expect("verify spill cap");

        // Verifier must also reject preserve_insertion_order = true under cap.
        session
            .execute_uncached("SET preserve_insertion_order = true")
            .expect("flip preserve_insertion_order");
        assert!(
            verify_spill_session_settings(session, 48, spill_threads).is_err(),
            "verifier must reject preserve_insertion_order = true under spill cap"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dataset_and_heavy_comparison_helpers_cover_csv_and_parquet() {
        let dir = std::env::temp_dir().join(format!("bf-open-ds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");

        // Compact 4-column fixture (2 numeric, 1 text, 1 timestamp so derived
        // temporal bucket views are also exercised) written to CSV and Parquet.
        let csv_path = dir.join("sample.csv");
        let parquet_path = dir.join("sample.parquet");
        let select = "SELECT
                (hash(i * 11 + 7) % 12)::DOUBLE AS measure_0,
                ((hash(i * 17 + 3) % 1000000) / 1000.0)::DOUBLE AS measure_1,
                ('cat_' || (hash(i * 13 + 5) % 8))::VARCHAR AS label_0,
                (TIMESTAMP '2020-01-01' + INTERVAL ((i % 10) * 60) SECOND) AS at_0
            FROM range(120) AS r(i)";
        conn.execute_batch(&format!(
            "COPY ({select}) TO '{}' (FORMAT CSV, HEADER);
             COPY ({select}) TO '{}' (FORMAT PARQUET);",
            csv_path.display(),
            parquet_path.display()
        ))
        .expect("write fixtures");

        for (path, expected_fmt) in [(&csv_path, "csv"), (&parquet_path, "parquet")] {
            let ds = measure_dataset(path, 1, true).expect("measure_dataset");
            assert_eq!(ds.format, expected_fmt);
            assert_eq!(ds.rows, 120);
            assert!(
                !ds.name.contains('/') && !ds.name.contains('\\'),
                "dataset name must be basename only, got {}",
                ds.name
            );
            assert!(ds.duckdb_floor_ms.is_some_and(|v| v > 0.0));
            assert!(ds.overhead_ratio.is_some_and(|v| v > 0.0));
            assert!(ds.total_open_ms.is_some_and(|v| v > 0.0));
            assert!(ds.scans.is_some_and(|s| s <= profile::SCANS_PER_SOURCE));

            let cmp = measure_heavy_comparison(
                path,
                expected_fmt,
                &dir.join("spill"),
                HEAVY_1GIB_MEMORY_LIMIT_MIB,
            )
            .expect("measure_heavy_comparison");
            assert_eq!(cmp.format, expected_fmt);
            assert_eq!(cmp.memory_limit_mib, 512);
            assert!(!cmp.read_in_place.materialised);
            assert!(cmp.materialised_spill.materialised);
            assert!(cmp.read_in_place.open_ms > 0.0);
            assert!(cmp.read_in_place.first_brush_ms > 0.0);
            assert!(cmp.materialised_spill.open_ms > 0.0);
            assert!(cmp.materialised_spill.first_brush_ms > 0.0);
            let expected_faster = if cmp.read_in_place.total_ms <= cmp.materialised_spill.total_ms {
                "read_in_place"
            } else {
                "materialised_spill"
            };
            assert_eq!(cmp.faster_mode, expected_faster);
        }

        // Non-existent file must fail loudly.
        assert!(measure_dataset(&dir.join("missing.csv"), 1, true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn heavy_1gib_csv_generator_target_exceeds_one_gib_and_parquet_exceeds_64mib() {
        let dir = std::env::temp_dir().join(format!("bf-heavy-sizing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");

        // Write a 20,000-row sample with the exact heavy_1gib SQL and measure
        // actual empirical bytes per row for both CSV and Parquet.
        let sample_rows = 20_000u64;
        let (csv_sample, parquet_sample) =
            write_heavy_dataset_rows(&conn, &dir, "heavy-sample", sample_rows)
                .expect("write heavy sample");
        let csv_bytes = std::fs::metadata(&csv_sample).expect("stat csv").len();
        let parquet_bytes = std::fs::metadata(&parquet_sample)
            .expect("stat parquet")
            .len();

        let csv_bpr = csv_bytes as f64 / sample_rows as f64;
        let parquet_bpr = parquet_bytes as f64 / sample_rows as f64;

        let computed_rows = heavy_1gib_target_rows(csv_bpr, parquet_bpr).expect("target row count");
        assert!(
            (computed_rows as f64 * csv_bpr) >= HEAVY_1GIB_MIN_CSV_BYTES as f64,
            "computed rows {computed_rows} * {csv_bpr:.2} B/row < 1 GiB"
        );
        assert!(
            (computed_rows as f64 * parquet_bpr) > data_file::MATERIALISE_UNDER_BYTES as f64,
            "computed rows {computed_rows} * {parquet_bpr:.2} B/row <= 64 MiB"
        );

        // Also check the derived production row count against the empirical sample.
        let prod_rows = heavy_1gib_rows();
        let projected_csv = (prod_rows as f64 * csv_bpr) as u64;
        let projected_parquet = (prod_rows as f64 * parquet_bpr) as u64;
        assert!(
            projected_csv >= HEAVY_1GIB_MIN_CSV_BYTES,
            "heavy_1gib_rows() ({prod_rows}) projects {projected_csv} CSV bytes (< 1 GiB)"
        );
        assert!(
            projected_parquet > data_file::MATERIALISE_UNDER_BYTES,
            "heavy_1gib_rows() ({prod_rows}) projects {projected_parquet} Parquet bytes (<= 64 MiB)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

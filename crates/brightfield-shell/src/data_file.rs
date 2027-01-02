//! Opening a data file the user chose: a CSV or a Parquet, straight to a
//! queryable table.
//!
//! Until this existed the app could be pointed at a chart spec or at a
//! protocol manifest and at nothing else. There was no file dialog anywhere in
//! the tree and no dependency that could raise one, so the only way to see your
//! own data was to write a spec describing it first — which is asking someone
//! to author a document about a file before they are allowed to look at the
//! file.
//!
//! # What opening a file means here
//!
//! The file becomes a **DuckDB view in a live session**, exactly as a `file:`
//! source in a hand-written spec would: [`open`] synthesises a spec whose one
//! `data:` entry is the chosen path, loads it live, and hands back the session
//! and its first composition. The rows do not come back into Rust on the way —
//! the Data pane beside the chart reads `SELECT * FROM <view>` through the
//! engine's windowed row seam, a page at a time.
//!
//! A small file is then copied into DuckDB before the first picture is drawn,
//! and the section below is why. A file whose table does not fit the memory
//! budget is not copied, and it opens off the view exactly as it did before
//! any of this existed.
//!
//! # Why a small file is copied into DuckDB first, and a large one is not
//!
//! A view over `read_csv` is re-read and re-parsed by **each statement issued
//! over it**, so the wait before the first picture is a count of statements
//! times the cost of one read — and the dashboard [`crate::dashboard`] chooses
//! is a tile per column, which makes that count grow with the table's width.
//! Measured on an Apple M1 Pro against DuckDB v1.5.2, the version built in then, on a
//! 2,967,637-byte CSV of 14,133 rows and 22 columns: the first composition read
//! the file 46 times and took 8,199.1 ms of a 9,033.6 ms open — the record is
//! `benchmarks/results/open-scan/2026-09-07-apple-m1-pro-from-the-file.json`,
//! and `--open-scan-no-materialise` is how the harness measures that branch
//! again. Fourteen of those tiles are histograms and each costs three reads:
//! one for the rows and two more for the bin extent, which is a `min` and a
//! `max` the profile pass has already taken.
//!
//! So [`open`] reads the file **once**, into a session-scoped table, and points
//! the view at that ([`brightfield_engine::Session::materialise_source`]). A
//! tile's query is byte-identical and scans memory — the rows it draws are
//! compared down both branches by
//! `every_mark_draws_the_same_rows_down_both_branches_of_the_threshold`. The
//! composition then reads the file no times, which is what
//! [`crate::pipeline::COMPOSITION_FILE_READS`] states,
//! `composing_a_wide_dashboard_reads_the_file_no_more_often_than_a_narrow_one`
//! holds, and the open-scan harness measures — the same file, the same
//! machine, eight seconds earlier: 52.7 ms of a 998.5 ms open, in
//! `benchmarks/results/open-scan/2026-09-07-apple-m1-pro.json`. Both records
//! carry the load average they were taken under, because these are wall times
//! and the machine was not idle.
//!
//! # What decides whether a file is copied, and in which unit
//!
//! Two things decide it, and they are in two different units because they are
//! answering two different questions.
//!
//! [`MATERIALISE_BUDGET_BYTES`] is the **memory** the copy may cost, and it is
//! the guard. It is not a prediction: it is handed to DuckDB as a
//! `memory_limit` for the duration of the copy, with spilling shut off, so a
//! table that does not fit it comes back as an error rather than as a swap
//! storm — [`brightfield_engine::Session::materialise_source`] carries the
//! measurement, and `data_file::open` then leaves the source as a view and
//! composes off the file. That branch is what a file too big to copy takes,
//! and `a_file_whose_table_exceeds_the_budget_opens_off_the_view` drives it
//! through a real open.
//!
//! [`MATERIALISE_UNDER_BYTES`] is the file's size **on disk**, and what it
//! decides is whether the copy is worth attempting. It makes no claim about
//! memory, and it could not. The fixture that shows why is committed —
//! `widening_parquet` in `crates/brightfield-shell/tests/open_materialise.rs`,
//! four low-cardinality columns over 500,000 rows written as ZSTD — and
//! `the_size_on_disk_and_the_footer_both_understate_what_the_copy_costs`
//! measures it: 12,419 bytes on disk, 24,649,728 bytes as a table, which is
//! 1,985 times its size on disk. What the threshold does buy is the reading a
//! doomed attempt would have done before the budget stopped it.
//!
//! The two errors are not symmetric, which is why one of these is generous and
//! the other is not. Refusing to copy a file that would have fitted costs a
//! slower open of a big table, which is what happened before and is
//! survivable; copying one that does not fit costs the open entirely, on the
//! table where a `file:` source was the whole point.
//!
//! # A `file:` session is a snapshot taken at open
//!
//! This is a real consequence of the copy and it is worth stating plainly. A
//! file that was copied is read once, at open. Editing that file on disk
//! afterwards changes nothing on screen — before the copy, a brush or a page
//! turn re-read the view and picked the edit up (torn against the SQL cache,
//! but picked it up). Reopening the file is what shows an edit now.
//!
//! [`crate::watch`] still raises its standing *data changed on disk* notice
//! when the file's fingerprint moves, and that notice offers no reload action;
//! it tells the reader the thing on screen is now behind the file, which is
//! true, and reopening is the way forward.
//!
//! # The other half: what was opened, as a Protocol
//!
//! [`open`] also builds the **spec** that says what was opened — one SQL step
//! reading the file, one table, and the file's columns — so the navigator,
//! Steps and inspector rails have something to draw. The shape of that spec
//! is [`crate::one_step`]'s business rather than this module's; what is here
//! is the route.
//!
//! **What is drawn on it is [`crate::dashboard`]'s decision, not this
//! module's**: a tile per column, each chosen from what that column means. This
//! module owns the route — what may be opened, how the schema is read, and
//! where the generated spec is written for the reader — and holds no opinion
//! about pictures.
//!
//! # Why the schema is read before the spec is written
//!
//! A spec has to name columns, and nobody knows the columns of a file they have
//! not opened. So [`open`] loads twice: once over a **root-less** spec that
//! declares only the source (no plot, no marks — nothing executes), which is
//! what makes `profile_sources` able to answer what the columns are and what
//! they hold; and once over the spec that first answer lets it write. The cost
//! is a profile pass over the table before the first picture, and it buys a
//! dashboard chosen from the data rather than guessed at.
//!
//! # Why a URL is refused
//!
//! This opens a file on this machine. DuckDB will happily bind a view over an
//! `https://` Parquet through `httpfs`, so a path box that passed the string on
//! would fetch instead — and succeed, with nothing red anywhere. [`accept`]
//! refuses anything carrying a URL scheme, before the engine is involved at
//! all, and says so.
//!
//! # Why a name the reader would take as a pattern is refused
//!
//! A chosen path crosses two languages on its way to DuckDB: it is written into
//! a YAML scalar, and it is handed to `read_csv` / `read_parquet`, which resolve
//! it as a **glob**. Each has characters that mean something other than
//! themselves, and in both the failure is the same and it is silent — the file
//! that opens is not the file that was picked, under a window titled with the
//! picked name.
//!
//! Measured against DuckDB v1.5.2 (`SELECT version()` reported `v1.5.2`),
//! with `sales1.csv` sitting beside `sales[1].csv`: `read_csv` on the second
//! path returns the first file's rows. `glob()` is what decides it, and the
//! danger is exactly *`glob(p)` matching a non-empty set that is not `{p}`* —
//! when nothing matches, DuckDB falls back to the literal path, which is why
//! most punctuation is harmless. There is no way to turn this off. Measured on
//! the same build: no reader keyword disables it, the list form
//! `read_csv([…])` still globs, a `file://` prefix still globs, and `\[` is not
//! an escape — it matches nothing rather than matching the bracket.
//!
//! So [`accept`] **refuses** these names rather than escaping them, and the
//! reason is that the escape is not ours to rely on. The one spelling that does
//! work today, rewriting `[` as the character class `[[]`, is undocumented
//! dialect: if a DuckDB bump changed it the app would go back to opening the
//! wrong file silently, which is the one outcome that is not allowed here.
//! Escaping in the emitter was rejected for a second reason — `brightfield-sql`
//! is shared, and a glob in a hand-written spec's `file:` is a feature there,
//! so that seam cannot tell a pattern from a name. A refusal naming the file
//! and the character is the answer that cannot silently be wrong, and it is the
//! same answer a URL gets.
//!
//! A load step is different: Brightfield writes its SQL itself, so it knows the
//! path is a name, and it does write that spelling
//! ([`brightfield_engine::file_pattern`]), held to it by a test over each reader.
//!
//! The control-character half is the YAML side: a line break inside a
//! single-quoted scalar is **folded to a space** by the parser, so
//! `sales<LF>2026.csv` would come back as `sales 2026.csv` and open that file
//! instead. It is refused in the same place and for the same reason.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use brightfield_engine::semantic::TypeSourceSpec;
use brightfield_engine::{ColumnProfile, Engine, LoadOptions, ProfileOutcome, ScanTally};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::{parse_spec, Format};

use crate::dashboard::Dashboard;
use crate::design::Mode;
use crate::flat_cast::{CastCopy, CastPlan};
use crate::pipeline::{Composed, LiveDashboard};

/// The file extensions the front door accepts, lowercased and without the dot.
///
/// The first three are single flat files, which [`open`] reads as one table;
/// `tsv` rides the same reader as `csv`. A workbook, or a DuckDB or SQLite
/// database file, holds several tables and opens through [`open_any`] as a
/// model of them, as a folder does. JSON and the DuckLake attach forms are
/// deliberately absent: each carries behaviour this door has no answer for.
pub const OPENABLE_EXTENSIONS: &[&str] =
    &["csv", "tsv", "parquet", "xlsx", "duckdb", "db", "sqlite"];

/// The extensions of a single flat file, the ones [`open`] reads and the
/// one-table route is written for; the rest of [`OPENABLE_EXTENSIONS`] opens
/// as a model.
pub const FLAT_EXTENSIONS: &[&str] = &["csv", "tsv", "parquet"];

/// Whether `path` names a single flat file by its extension.
pub(crate) fn is_flat_name(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|e| FLAT_EXTENSIONS.contains(&e.as_str()))
}

/// **The largest file [`open`] will attempt to read into memory before
/// composing**, measured on disk. Above it the file stays a DuckDB view over
/// `read_csv` / `read_parquet` and each statement re-reads it —
/// `a_parquet_over_the_threshold_opens_without_being_copied` holds that branch
/// open and `the_shipped_threshold_is_what_decides_an_ordinary_open` is what
/// reads this number.
///
/// 64 MiB. **This is a judgement about time, not about memory**, and the
/// distinction is the whole reason there are two constants. On-disk size does
/// not predict a table's width in memory and cannot be made to: the committed
/// `widening_parquet` fixture is 12,419 bytes on disk and 24,649,728 bytes as
/// a table, and
/// `the_size_on_disk_and_the_footer_both_understate_what_the_copy_costs`
/// measures both. Bounding memory is [`MATERIALISE_BUDGET_BYTES`]'s job, and
/// it is enforced rather than estimated.
///
/// What this bounds is the reading a copy that will be refused does before it
/// is refused. The budget stops an over-large copy once the copy has grown
/// past it, so the wasted work is real but paid in file reads; declining to
/// start on a file this size keeps that off the biggest files, where it is
/// most expensive and least likely to be worth it.
///
/// The lower end is not in doubt. A dashboard over the 2,967,637-byte CSV in
/// the open-scan harness issued 46 reads of it and spent 8,199.1 ms doing so —
/// about 178 ms a read — so anything in that range is worth copying many times
/// over. The figures are the committed
/// `benchmarks/results/open-scan/2026-09-07-apple-m1-pro-from-the-file.json`.
///
/// It is deliberately not derived from the machine's free memory: a threshold
/// that moved with the host would make an open fast on one machine and slow on
/// another with nothing to read that off.
pub const MATERIALISE_UNDER_BYTES: u64 = 64 * 1024 * 1024;

/// **The memory one copy may cost.** A file whose table does not fit this is
/// not copied: the source stays a view on the file, the open costs what it
/// cost before any of this existed, and the rows served are the same rows.
///
/// 512 MiB, and unlike [`MATERIALISE_UNDER_BYTES`] this one is a bound and not
/// a guess. It is imposed on DuckDB as a `memory_limit` around the copy, with
/// spilling shut off so that exceeding it is an error instead of a write to
/// disk — [`brightfield_engine::Session::materialise_source`] holds the
/// mechanism and the measurements behind it, and
/// `a_file_whose_table_exceeds_the_budget_opens_off_the_view` drives the
/// refusal through a real open.
///
/// **Why 512 MiB rather than a number tied to the host.** It has to sit far
/// above what an ordinary open costs, so that an ordinary open is not refused,
/// and far below a laptop's memory, so that spending it is unremarkable. The
/// first is measured rather than asserted: the open-scan harness records each
/// shape's copy as `materialise_bytes`, and
/// `every_recorded_open_spends_far_less_than_the_budget_allows` reads those
/// committed records and holds each of them to a thirty-second of this
/// number. The second is the judgement, and it is the same one the old prose
/// here made about a threshold that could not keep it.
///
/// `the_shipped_budget_is_what_decides_an_ordinary_open` is what reads this
/// constant: two Parquets either side of it, both opened through
/// [`OpenOptions::default`].
pub const MATERIALISE_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

/// The `data:` key the chosen file is declared under, and therefore the name of
/// the DuckDB view it becomes.
///
/// A fixed name rather than one derived from the file: a view name is a SQL
/// identifier that the synthesised spec, the emitted DDL and every mark query
/// have to agree on, and deriving it from a user-chosen file name means
/// deriving it from arbitrary bytes. The user never sees this string — the
/// window is titled from the file name.
pub const SOURCE: &str = "opened";

/// The prefix of the name a cast column's text, as the file wrote it, is kept under in the copy:
/// `__raw__revenue` beside `revenue`. The grid does not list these columns. It goes by the name
/// a spec's source SQL gives a column, so a hand-written spec that aliases a column into this
/// prefix also has it hidden from the grid.
pub const RAW_PREFIX: &str = "__raw__";

/// Everything opening a file produced: the live session over it, the first
/// composition, the dashboard that was chosen for it, and where the generated
/// spec was written for the reader.
///
/// A struct rather than a tuple because the fourth thing is optional and the
/// third is what a caller asks questions of — which tiles, which columns were
/// left out, and why.
pub struct OpenedFile {
    /// The session holding the file as a DuckDB view.
    pub live: LiveDashboard,
    /// The **Protocol** this file opened as: one SQL step reading it, one
    /// table, and the columns the rails list under that table. The spec is in
    /// memory and unsaved — see [`crate::one_step`].
    pub protocol: crate::one_step::OneStepProtocol,
    /// The first composition over it.
    pub composed: Composed,
    /// The dashboard [`crate::dashboard::Dashboard::of`] chose: a tile per
    /// column, and the columns it declined.
    pub dashboard: Dashboard,
    /// Where the generated spec was written so the editor pane can open it —
    /// `None` when the scratch write failed, which is not a reason to refuse a
    /// file that opened.
    pub spec_file: Option<PathBuf>,
}

/// What the wait inside [`open_traced`] was spent on: the first composition's
/// clock, and how many times it read the table.
///
/// **The two terms of an open are the profile pass and the composition, and
/// they are reported apart on purpose.** A single number for the whole open
/// hides which of them moved, and the two are bounded by different things —
/// the profile pass by [`brightfield_engine::profile::SCANS_PER_SOURCE`] and
/// the composition by [`crate::pipeline::COMPOSITION_FILE_READS`].
pub struct OpenTrace {
    /// [`crate::pipeline::LiveDashboard::present`] alone, milliseconds — the
    /// term the profile pass is not.
    ///
    /// **Inflated when [`open_traced`] was asked to count**, because counting
    /// `EXPLAIN`s each statement before running it.
    pub composition_ms: f64,
    /// Leaves of DuckDB's physical plan for each statement the first
    /// composition issued. Empty when [`open_traced`] was not asked to count.
    pub composition: ScanTally,
    /// Whether the file was read into a session-scoped table before composing.
    ///
    /// `false` down two branches: a file over [`MATERIALISE_UNDER_BYTES`] on
    /// disk, where no copy was attempted, and a copy DuckDB refused because
    /// the table did not fit [`MATERIALISE_BUDGET_BYTES`]. Both compose off
    /// the view exactly as they did before this existed.
    pub materialised: bool,
    /// The one read of the file, milliseconds — the clock around the copy, and
    /// `0.0` when there was no copy to time.
    ///
    /// It is a measurement and not a placeholder in the materialised case:
    /// `a_materialised_open_reports_the_time_the_copy_took` reads it back and
    /// reddens on a hard-wired zero.
    pub materialise_ms: f64,
    /// The chosen file's size on disk, bytes — what the threshold was applied
    /// to, carried out so a reader is not re-stat-ing the file to find out
    /// which side of it this open fell.
    pub bytes: u64,
    /// **What the copy actually cost in memory**, bytes, read back out of
    /// DuckDB after the fact — see
    /// [`brightfield_engine::Session::in_memory_table_bytes`].
    ///
    /// `None` when there was no copy. This is the figure
    /// [`MATERIALISE_BUDGET_BYTES`] is denominated in, so an open reports what
    /// it spent beside what it was allowed to spend, and neither number has to
    /// be inferred from the file's size on disk.
    pub materialise_bytes: Option<u64>,
    /// Whether the open took the file as already cast: asked for in
    /// [`OpenOptions::already_cast`], or found by [`settled`].
    pub already_cast: bool,
    /// What the cast copy cost, statement by statement: the copy through the casting source and
    /// the aggregates over it. Filled when [`open_traced`] was asked to count and made a cast
    /// copy, whether or not any of its casts then stood; empty otherwise.
    /// `cast_open_reads_the_file_once` reads it.
    pub cast: ScanTally,
}

// ---------------------------------------------------------------------------
// What may be opened
// ---------------------------------------------------------------------------

/// The characters this build refuses in a chosen path because DuckDB's file
/// readers resolve a path as a **glob**, where each of them means something
/// other than itself: `*` and `?` are wildcards, `[…]` is a character class and
/// `{…}` is an alternation.
///
/// Wider than what this DuckDB was measured mis-resolving, deliberately. On
/// `v1.5.2` only `*`, `?` and a `[` that closes into a class were observed
/// selecting a different file; `]`, `{` and `}` resolved to themselves. They
/// are refused anyway because they are the closing halves of the same two
/// constructs, and the cost of the two errors is not symmetric — refusing a
/// name that would have worked is a sentence the user can act on, while
/// accepting one that stops working on a DuckDB bump is a wrong table nobody
/// sees. `every_character_this_duckdb_reads_as_a_pattern_is_refused` in
/// `tests/data_file.rs` asks DuckDB itself, so a bump that widens the dialect
/// past this list reddens rather than shipping.
const PATTERN_CHARACTERS: &[char] = &['*', '?', '[', ']', '{', '}'];

/// The chosen location as a path this build will open, or the words to show
/// the user for refusing it.
///
/// Five refusals, each with its own sentence, and all five happen **before**
/// the engine exists — a refusal that arrived as a DuckDB binder error would
/// name a SQL view rather than the thing the user picked.
///
/// What the last two defend is the invariant the rest of this module rests on:
/// **the path that reaches DuckDB names the file the user chose.** See the
/// module docs for the two measured ways it can stop being true.
///
/// # Errors
///
/// A URL rather than a local path; a path with no extension or an extension
/// this build does not read; a path the reader would resolve as a pattern
/// (see `PATTERN_CHARACTERS`) or one carrying a control character; or a path
/// naming something that is neither a file nor a folder.
pub fn accept(chosen: &str) -> Result<PathBuf, String> {
    accept_with_json(chosen, false)
}

/// [`accept`], also admitting `.json` and `.ndjson` source files explicitly
/// chosen in the sources browser (outside the front door's `.json` chart-spec
/// route).
fn accept_source(chosen: &str) -> Result<PathBuf, String> {
    accept_with_json(chosen, true)
}

fn accept_with_json(chosen: &str, allow_json: bool) -> Result<PathBuf, String> {
    if let Some(scheme) = url_scheme(chosen) {
        return Err(format!(
            "{chosen}: Brightfield opens files on this machine, and `{scheme}:` \
             is a URL. Download the file and open it from disk."
        ));
    }
    let path = PathBuf::from(chosen);
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match extension {
        // A folder is opened for what is in it, whatever its name ends in.
        _ if path.is_dir() => {}
        Some(ext) if OPENABLE_EXTENSIONS.contains(&ext.as_str()) => {}
        Some(ext) if allow_json && matches!(ext.as_str(), "json" | "ndjson") => {}
        Some(ext) => {
            return Err(format!(
                "{chosen}: Brightfield opens {}; this is a .{ext}.",
                openable_prose()
            ))
        }
        None => {
            return Err(format!(
                "{chosen}: Brightfield opens {}, and this path names no file \
                 type at all.",
                openable_prose()
            ))
        }
    }
    if let Some(found) = chosen.chars().find(|c| PATTERN_CHARACTERS.contains(c)) {
        return Err(format!(
            "{chosen}: Brightfield cannot open this path, because `{found}` is \
             pattern syntax to the reader underneath: it would match the name \
             rather than read it, and could open a different file. Rename the \
             file without it, or move it to a folder whose name has none."
        ));
    }
    if chosen.chars().any(char::is_control) {
        return Err(format!(
            "{}: Brightfield cannot open this path, because it contains a \
             control character (a line break or a similar invisible one), and \
             there is no way to write that into a spec without it naming a \
             different file. Rename the file without it.",
            chosen.escape_debug()
        ));
    }
    if !path.is_file() && !path.is_dir() {
        return Err(format!("{chosen}: there is no file there to open."));
    }
    Ok(path)
}

/// `.csv, .tsv, .parquet, … and .sqlite files`, written from the one list so
/// the sentence cannot describe a set this build does not read.
fn openable_prose() -> String {
    let dotted: Vec<String> = OPENABLE_EXTENSIONS
        .iter()
        .map(|e| format!(".{e}"))
        .collect();
    match dotted.split_last() {
        Some((last, rest)) if !rest.is_empty() => {
            format!("{} and {last} files", rest.join(", "))
        }
        Some((last, _)) => format!("{last} files"),
        None => "no files".to_string(),
    }
}

/// The URL scheme `chosen` carries, if it carries one.
///
/// A scheme is `[A-Za-z][A-Za-z0-9+.-]*` before a `:`, per RFC 3986 — with one
/// narrowing that is not pedantry: a **single-letter** scheme is not treated as
/// one, because `C:\Users\…` is a Windows path and refusing it as a URL would
/// be a worse answer than opening it. Two letters is the shortest real scheme
/// in use, and no drive letter is two characters.
///
/// Both the `scheme://host/…` and the bare `scheme:…` forms are caught: the
/// second is how DuckDB spells a DuckLake catalog, and it reaches the network
/// exactly as the first does.
fn url_scheme(chosen: &str) -> Option<&str> {
    let colon = chosen.find(':')?;
    let scheme = &chosen[..colon];
    if scheme.len() < 2 {
        return None;
    }
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
        return None;
    }
    Some(scheme)
}

// ---------------------------------------------------------------------------
// The synthesised spec
// ---------------------------------------------------------------------------

/// The root-less spec that declares `path` as a source and nothing else.
///
/// No `plot:`, so no mark and no query executes when it loads — the source's
/// DDL is a `CREATE OR REPLACE VIEW`, which for both a CSV and a Parquet reads
/// metadata rather than the table. This is what the schema is read through.
#[must_use]
pub fn source_spec(path: &Path) -> String {
    source_spec_deriving(path, &[])
}

/// The `data:` key the rows are read into when a column has to be **derived**
/// beside them, and therefore the name of the first of the two views.
///
/// A second name rather than a second `data:` block on the same one: a source
/// entry is one view, and [`SOURCE`] has to stay the name every tile reads or
/// the tiles would not share a table to cross-filter over. The test over the
/// kinds is `every_kind_reads_the_files_own_view` below, and the one over the
/// tiles is `every_tile_reads_the_one_table_however_many_columns_are_derived`
/// in [`crate::dashboard`].
pub const ROWS: &str = "opened_rows";

/// The root-less spec that declares `path` as a source, with `derived` extra
/// columns projected beside its own.
///
/// With nothing to derive this is [`source_spec`] exactly — one entry, the file
/// under [`SOURCE`] — and that is the shape a table of measures, categories and
/// dates opens as, which the test
/// `a_table_with_nothing_to_derive_declares_the_file_and_nothing_else` in
/// [`crate::dashboard`] reads off the emitted source.
///
/// With something to derive, the file is read under [`ROWS`] and [`SOURCE`]
/// becomes a `SELECT *` over it carrying the extra projections. Two views
/// rather than one because the `file:` entry is what dispatches on the
/// extension, and writing the `read_csv`/`read_parquet` call here would be a
/// second copy of `emit_file` in `brightfield-sql`.
///
/// **Every tile still reads one table**, which is the property the crossfilter
/// rests on: a clause published by one tile is applied to every other, so a
/// tile drawing a column its siblings' table lacks would take their queries
/// down with it.
#[must_use]
pub fn source_spec_deriving(path: &Path, derived: &[String]) -> String {
    let file = yaml_quoted(&path.to_string_lossy());
    if derived.is_empty() {
        return format!("data:\n  {SOURCE}:\n    file: {file}\n");
    }
    let sql = format!("SELECT *, {} FROM \"{ROWS}\"", derived.join(", "));
    format!(
        "data:\n  {ROWS}:\n    file: {file}\n  {SOURCE}: {}\n",
        yaml_quoted(&sql)
    )
}

/// `value` as a YAML single-quoted scalar.
///
/// Single-quoted rather than double-quoted because the only escape a
/// single-quoted YAML scalar has is a doubled quote — no backslashes, no
/// interpretation — so a Windows path or a column name full of punctuation
/// survives verbatim.
///
/// What single-quoting cannot carry is a **line break**: YAML folds one inside
/// a quoted scalar to a space, so a value holding one would parse back as a
/// different string. Two guards keep such a value from reaching here, and this
/// function is correct only because both do — `accept`'s control-character
/// refusal for a path, and `chart_kinds::fields_of`'s name check for a column,
/// which is what stops an unwritable name reaching a chart kind's builder.
fn yaml_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// What the window is titled for an opened file: its file name, which is what
/// the person who picked it was looking at — not the absolute path they never
/// typed.
pub(crate) fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

// ---------------------------------------------------------------------------
// Opening
// ---------------------------------------------------------------------------

/// Open `chosen` as a live table: the session holding the file as a DuckDB
/// view, the first composition over it, **the dashboard that was chosen for
/// it** — a tile per column — and the file the generated spec was written to.
///
/// The dashboard is [`crate::dashboard::Dashboard::of`]'s, which is where the
/// per-column choice and the layout live. This function's own job is the two
/// loads either side of it: the root-less one that answers what the columns
/// are, and the real one over the spec that answer let it write.
///
/// # Errors
///
/// Every failure carries the chosen path and the reason, because the window
/// raises this string as a banner and a banner that says only "could not open"
/// is a blank frame with a sentence on it. The reasons are: the location was
/// refused (see `accept`); DuckDB would not read the file, in which case its
/// own words come through; or the table has no columns. A table none of whose
/// columns can be charted is not a failure: it opens on its rows.
pub fn open(chosen: &str) -> Result<OpenedFile, String> {
    open_traced(chosen, &OpenOptions::default()).map(|(opened, _)| opened)
}

/// [`open`], with the first composition inked for `mode` rather than
/// [`Mode::Light`].
///
/// # Errors
///
/// As [`open`].
pub fn open_in_mode(chosen: &str, mode: Mode) -> Result<OpenedFile, String> {
    open_traced(
        chosen,
        &OpenOptions {
            mode,
            ..OpenOptions::default()
        },
    )
    .map(|(opened, _)| opened)
}

/// Which countries backdrop a generated point map draws behind its points.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CountriesBackdrop {
    /// Lazily resolve and draw the bundled offline countries backdrop
    /// ([`crate::boundaries::bundled_backdrop_copy`]) whenever the generated
    /// dashboard contains a point map.
    #[default]
    Bundled,
    /// Draw the countries table from this specific Parquet file (such as a
    /// Protocol's [`crate::boundaries::backdrop_copy`]).
    File(PathBuf),
    /// Draw no countries backdrop (for tests that specifically exercise a
    /// backdrop-free map).
    None,
}

impl CountriesBackdrop {
    /// Resolve the countries Parquet file to attach to a generated dashboard
    /// that contains a point map, or `None` when disabled or unavailable.
    #[must_use]
    pub(crate) fn resolve(&self) -> Option<PathBuf> {
        match self {
            Self::Bundled => crate::boundaries::bundled_backdrop_copy(),
            Self::File(path) => Some(path.clone()),
            Self::None => None,
        }
    }
}

/// What [`open_traced`] may do differently from [`open`].
///
/// [`OpenOptions::default`] **is** what [`open`] does, so a caller that wants
/// the app's own open and a trace of it has no field to set.
#[derive(Debug, Clone)]
pub struct OpenOptions {
    /// Ask DuckDB to explain each statement the first composition issues
    /// before running it, and count the leaves of those plans into
    /// [`OpenTrace::composition`].
    ///
    /// Counting roughly doubles the statements issued and so inflates
    /// [`OpenTrace::composition_ms`]. Take the clock from a run with this off
    /// and the count from a run with it on, as
    /// [`brightfield_engine::Session::profile_sources_counting_scans`] and the
    /// harness's `time_profile` already do for the profile pass.
    pub count_scans: bool,
    /// The largest size on disk a file may have for a copy to be attempted —
    /// [`MATERIALISE_UNDER_BYTES`] by default. A file of exactly this many
    /// bytes is still copied, which is the `<=` in [`open_traced`] and what
    /// `a_file_of_exactly_the_threshold_is_copied_and_one_byte_under_it_is_not`
    /// drives from both sides; the constant's name reads as the rule rather
    /// than as the boundary.
    ///
    /// **It is a parameter and not only a constant so that the other branch
    /// is reachable.** A file over the threshold composes off the view, one
    /// read per statement; a test that could not ask for that would be left
    /// asserting in prose that it still works. Passing `0` takes it on any
    /// file.
    pub materialise_under_bytes: u64,
    /// The memory one copy may cost — [`MATERIALISE_BUDGET_BYTES`] by
    /// default, and enforced by DuckDB rather than estimated here.
    ///
    /// A parameter for the same reason as the field above: the refusal branch
    /// is the one the larger-than-memory claim rests on, and a small budget
    /// with a small fixture drives the same code far more cheaply than a
    /// large one. It is not the *only* thing that drives it —
    /// `the_shipped_budget_is_what_decides_an_ordinary_open` puts a fixture
    /// over the shipped 512 MiB through [`OpenOptions::default`], because a
    /// branch reached only by a parameter leaves the constant read by nothing.
    ///
    /// Values under [`brightfield_engine::MATERIALISE_BUDGET_FLOOR_BYTES`] are
    /// raised to it, because a small enough `memory_limit` stops DuckDB being
    /// able to lift it again.
    pub materialise_budget_bytes: u64,
    /// Where an answer to "what does this column MEAN" comes from, as opposed
    /// to what DuckDB stored it as — [`LoadOptions::type_source`], handed to
    /// the profile pass in `columns_of`.
    ///
    /// The default is [`LoadOptions::packaged`]'s: the FineType bundle a
    /// packaged build carries beside its own executable, and `None` for a
    /// build without one. So [`open`] does what it did when this was written
    /// inline, and a caller that wants the app's own open still has no field
    /// to set. That the default keeps finding the packaged bundle is asked by
    /// `--check-type-source` in [`crate`]'s binary, which runs in the one
    /// process that has a bundle where the application looks for it.
    ///
    /// **A field rather than a call, and the difference is what a test can
    /// reach.** [`LoadOptions::packaged`] resolves the bundle from
    /// `current_exe` behind a process-wide `OnceLock`, so a test binary — with
    /// no bundle beside it and no way to move its own executable — cannot
    /// drive the labelled branch through it, and setting the once-cell would
    /// let one case in a suite answer for the cases after it. This is per
    /// call, which
    /// `one_process_opens_one_file_with_a_type_source_and_without_one` in
    /// `crates/brightfield-shell/tests/column_header_band.rs` drives: two
    /// opens of one file in one process, carrying two sources, getting two
    /// answers.
    ///
    /// It reaches the profile load rather than the composition load beside it.
    /// The labels the rails and the grid's header band draw come off the
    /// profile — see `columns_of` and [`crate::one_step::ColumnFacts`] — so
    /// bringing a native extension up a second time would cost the open twice
    /// for a second answer no caller here reads.
    pub type_source: Option<TypeSourceSpec>,
    /// Where DuckDB looks for an already-installed extension — its
    /// `extension_directory`, [`LoadOptions::extension_directory`], handed to
    /// the same profile load as [`Self::type_source`].
    ///
    /// `None` is DuckDB's own default, `~/.duckdb`, which is what the
    /// application uses and what a developer's machine has years of extensions
    /// sitting in.
    ///
    /// **It is here so a test can be COLD.** That warm per-user directory is
    /// outside the repository and outside the checkout, so a test that needs
    /// an extension it does not carry passes on the machine that has one and
    /// aborts on the machine that does not — which is what
    /// `the_full_band_names_what_a_varchar_column_means` did between a
    /// developer's laptop and a CI runner. Pointing this at an empty directory
    /// per test makes the test carry its own cache, so a warm machine can no
    /// longer answer a question the code is supposed to.
    pub extension_directory: Option<PathBuf>,
    /// Labels already settled for the file's columns, column name to label,
    /// handed to the profile as [`LoadOptions::given_labels`] so the type
    /// source is not asked about them. [`open_traced`] adds to these what it
    /// finds for the file itself (see [`settled`]); one named here wins.
    pub given_labels: BTreeMap<String, String>,
    /// The file's columns were cast from their labels when it was written,
    /// as a Protocol's grid copy is, so the open must not cast them again.
    /// [`open_traced`] also sets it for a file it recognises as such (see
    /// [`settled`]).
    ///
    /// A lone file's source casts each column FineType's projection casts
    /// (see `docs/column-formats.md`); an already-cast file's casts nothing, so a
    /// rate is not divided by 100 twice.
    pub already_cast: bool,
    /// Which countries backdrop any generated point map draws behind its
    /// points. Defaults to [`CountriesBackdrop::Bundled`], resolving the
    /// bundled offline countries Parquet lazily only when the opened table
    /// actually produces a point-map tile; callers over a Protocol may pass
    /// [`CountriesBackdrop::File`] or fall back to [`CountriesBackdrop::Bundled`],
    /// and tests may pass [`CountriesBackdrop::None`] to exercise a
    /// backdrop-free map without touching disk.
    pub countries: CountriesBackdrop,
    /// The light or dark mode the first composition is inked in. Defaults to
    /// [`Mode::Light`].
    pub mode: Mode,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            count_scans: false,
            materialise_under_bytes: MATERIALISE_UNDER_BYTES,
            materialise_budget_bytes: MATERIALISE_BUDGET_BYTES,
            type_source: LoadOptions::packaged().type_source,
            extension_directory: None,
            given_labels: BTreeMap::new(),
            already_cast: false,
            countries: CountriesBackdrop::Bundled,
            mode: Mode::Light,
        }
    }
}

/// [`open`], and what the wait inside it was spent on.
///
/// One route, not a second one — this **is** [`open`], and [`open`] is this
/// under [`OpenOptions::default`]. A harness that reproduced the open
/// sequence to time it would be timing a sequence the app does not perform,
/// which is the way an open-cost measurement goes quietly wrong.
///
/// # Errors
///
/// As [`open`].
pub fn open_traced(chosen: &str, options: &OpenOptions) -> Result<(OpenedFile, OpenTrace), String> {
    let path = accept(chosen)?;
    if !path.is_file() || !is_flat_name(&path) {
        return Err(format!(
            "{chosen}: this opens a single CSV, TSV or Parquet file as one table; a folder, \
             workbook or database opens as a model of its tables from the front door."
        ));
    }
    // The first flat open of a process clears the records of lone files that have gone, without
    // waiting for it.
    crate::column_record::prune_once_in_background();
    let mut options = options.clone();
    let found = settled(&path);
    for (column, label) in found.given_labels {
        options.given_labels.entry(column).or_insert(label);
    }
    options.already_cast |= found.already_cast;
    let options = &options;
    let columns = columns_of(&path, options)?;
    // A path that cannot be stat-ed reads as `u64::MAX`, which is over any
    // threshold, so an unreadable size declines the copy rather than assuming
    // one is safe.
    let bytes = std::fs::metadata(&path)
        .map(|m| m.len())
        .unwrap_or(u64::MAX);
    let copying = bytes <= options.materialise_under_bytes;
    // The columns the copy casts as it reads them. None for a file already
    // cast, and none for a file that will not be copied: a file over the
    // threshold opens off the view, as it did before anything was cast.
    let plan = if options.already_cast || !copying {
        CastPlan::default()
    } else {
        CastPlan::of(
            &columns,
            &brightfield_protocol::silver::FinetypeTransforms::vendored(),
        )
    };
    let mut materialised = false;
    let mut materialise_ms = 0.0;
    let mut materialise_bytes = None;
    let mut cast = ScanTally::default();

    // A file with something to cast is opened in the order the cast needs:
    // the copy through a source that casts every candidate, one aggregate
    // over the copy, and only then the dashboard, chosen from the cast
    // columns' profiles. Its spec declares the casts that stood, as SQL over
    // the file (see `crate::flat_cast`), so a session loaded from the spec
    // later reads the same columns; here it is swapped into the session that
    // holds the copy, so the file is still read once. A file with nothing to
    // cast takes the order below, which draws the same dashboard either way,
    // because the copy changes no column.
    let mut cast_open = None;
    if !plan.is_empty() {
        match crate::flat_cast::cast_copy(&path, &columns, &plan, options) {
            Ok(done) => cast_open = Some(done),
            Err(e) => eprintln!(
                "warning: {}: opening it uncast, because its cast copy could not be made \
                 within {} bytes: {e}",
                path.display(),
                options.materialise_budget_bytes
            ),
        }
    }
    // A lone file's record is checked against the file on every open, cast or not, so a changed
    // file does not keep what was read from its old values; it is brought up to date before the
    // dashboard is chosen, which shows each column as the record says. A file cast before it was
    // opened is shown as the record its casts were made from says.
    let fields = if options.already_cast {
        found.fields
    } else {
        let written = cast_open
            .as_ref()
            .map(|done| done.written.clone())
            .unwrap_or_default();
        crate::flat_cast::keep_record(&path, &written)
    };
    let (mut live, columns, dashboard, spec) = if let Some(done) = cast_open {
        let CastCopy {
            mut live,
            columns,
            stood,
            put_back,
            tally,
            ms,
            written: _,
        } = done;
        let plain = dashboard_for(&path, &columns)?
            .with_casts(stood)
            .with_records(fields, options.already_cast);
        // The session holding the copy was loaded before the dashboard was chosen, and swapping
        // the spec in makes no views, so the countries' is made here.
        let dashboard = match countries_behind(&plain, options) {
            None => plain,
            Some(file) => match live
                .coordinator()
                .session_mut()
                .add_parquet_source(crate::boundaries::COUNTRIES, &file)
            {
                Ok(()) => plain.with_countries(file),
                Err(e) => {
                    warn_no_countries(&path, &e.to_string());
                    plain
                }
            },
        };
        let spec = dashboard.to_spec();
        live.reload_str(&spec)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        // The copy was made through a source that cast every candidate. Its
        // view now reads what the spec declares: a cast that did not stand
        // reads the column's text in its place, and a derived column is
        // projected over the cast ones.
        let derived = dashboard.derived_columns();
        if !put_back.is_empty() || !derived.is_empty() {
            live.coordinator()
                .session_mut()
                .reshape_copy(SOURCE, &put_back, &derived)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        materialised = true;
        materialise_ms = ms;
        materialise_bytes = live.coordinator().session().in_memory_table_bytes();
        cast = tally;
        (live, columns, dashboard, spec)
    } else {
        let load = |dashboard: Dashboard| {
            let spec = dashboard.to_spec();
            // Loaded unsampled: the count that decides a sample reads the source, so it waits for
            // the copy below and reads that.
            LiveDashboard::load_str_unsampled(&spec, None)
                .map(|loaded| (dashboard, spec, loaded))
                .map_err(|e| format!("{}: {e}", path.display()))
        };
        let plain = dashboard_for(&path, &columns)?.with_records(fields, options.already_cast);
        let (dashboard, spec, mut loaded) = match countries_behind(&plain, options) {
            None => load(plain)?,
            // A load fails whole when any source does. One that succeeds without the countries
            // failed for them alone; otherwise the file's own error is the one to give.
            Some(file) => match load(plain.clone().with_countries(file)) {
                Ok(loaded) => loaded,
                Err(e) => {
                    let loaded = load(plain)?;
                    warn_no_countries(&path, &e);
                    loaded
                }
            },
        };
        // The one read. What the composition issues after this scans a table,
        // so the tile count stops multiplying the cost of a read — see the
        // module header for the measurement that decided it.
        //
        // TWO conditions, in two units, and they are not interchangeable.
        // `materialise_under_bytes` is on disk and decides whether the copy is
        // worth attempting; `materialise_budget_bytes` is the memory the copy
        // may cost and is enforced inside `materialise_source`, which returns
        // `Err` when the table does not fit it.
        //
        // A file DuckDB will not copy is not a file that failed to open: the
        // view is still there and still correct, so a refusal here costs the
        // old slow open and nothing else. That is the branch a table larger
        // than the budget takes, and
        // `a_file_whose_table_exceeds_the_budget_opens_off_the_view` drives it.
        //
        // A file whose cast copy could not be made comes here too and is
        // copied plain: the cast copy is wider, by each cast column's text,
        // and may have failed for a reason the plain copy does not meet.
        if copying {
            let at = std::time::Instant::now();
            match loaded.materialise_source(SOURCE, options.materialise_budget_bytes) {
                Ok(()) => {
                    materialised = true;
                    materialise_ms = at.elapsed().as_secs_f64() * 1000.0;
                }
                Err(e) => eprintln!(
                    "warning: {}: composing from the file directly, because it \
                     could not be read into memory within {} bytes: {e}",
                    path.display(),
                    options.materialise_budget_bytes
                ),
            }
        }
        let mut live = loaded.sampled();
        if materialised {
            materialise_bytes = live.coordinator().session().in_memory_table_bytes();
        }
        (live, columns, dashboard, spec)
    };

    let _ = live.set_plot_placements(Some(crate::pipeline::opening_placements(
        dashboard.tiles().len(),
    )));
    let _ = live.set_mode(options.mode);

    let at = std::time::Instant::now();
    let (composed, composition) = if options.count_scans {
        live.present_counting_scans()
    } else {
        live.present().map(|c| (c, ScanTally::default()))
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let composition_ms = at.elapsed().as_secs_f64() * 1000.0;
    let spec_file = write_spec_file(&path, &spec);
    // The other document. Built from the same profile the dashboard was chosen
    // from, so the columns the rails list and the columns the tiles draw are
    // one walk over one table rather than two that could disagree.
    let mut protocol = crate::one_step::OneStepProtocol::of(&path, &columns, &dashboard);
    protocol.type_source.clone_from(&options.type_source);
    protocol
        .extension_directory
        .clone_from(&options.extension_directory);
    // The bundle the types were answered from is also where their display
    // titles are read, so a band names a type only for a session that had one.
    if let Some(TypeSourceSpec::Bundle(dir)) = &options.type_source {
        if let Some(catalogue) = brightfield_engine::semantic::catalogue_in(dir) {
            protocol.name_types(&catalogue);
        }
    }
    Ok((
        OpenedFile {
            live,
            composed,
            dashboard,
            spec_file,
            protocol,
        },
        OpenTrace {
            composition_ms,
            composition,
            materialised,
            materialise_ms,
            bytes,
            materialise_bytes,
            already_cast: options.already_cast,
            cast,
        },
    ))
}

/// The file of the countries [`OpenOptions::countries`] names, to draw behind `dashboard`'s point
/// map, or `None` when it has no such map or the file is not to be had.
fn countries_behind(dashboard: &Dashboard, options: &OpenOptions) -> Option<PathBuf> {
    dashboard
        .has_point_map()
        .then(|| options.countries.resolve())
        .flatten()
}

/// Log that the map of `path` is drawn without the countries behind its points, and `why`. The
/// window raises no notice for it, since the file's own rows loaded.
fn warn_no_countries(path: &Path, why: &str) {
    eprintln!(
        "warning: {}: drawing the map without the countries behind it, because they could not be \
         loaded: {why}",
        path.display()
    );
}

/// The dashboard [`Dashboard::of`] chooses for `columns`.
///
/// A table none of whose columns can be charted has a dashboard of no tiles and
/// opens all the same: its rows are shown in the grid, and the dashboard's
/// spec names each column left out and why. Only a table with no columns is
/// refused, since it has neither a chart nor rows to show.
pub(crate) fn dashboard_for(path: &Path, columns: &[ColumnProfile]) -> Result<Dashboard, String> {
    if columns.is_empty() {
        return Err(format!(
            "{}: opened, but there is nothing here to show: it declares no columns at all.",
            path.display()
        ));
    }
    Ok(Dashboard::of(path, columns))
}

/// The directory generated specs are written to, per process.
///
/// The temp directory rather than beside the data file: opening a file to look
/// at it must not write into the folder it came from. Per process rather than a
/// fixed name, so two runs cannot edit each other's copy and nothing inherits a
/// directory another user created.
///
/// Both of those separate one run from another run, and the specs from the
/// data. The third axis is inside a single run and neither reaches it: one
/// process opens several data files, and two of them can be named the same. It
/// is [`spec_scratch_path`] that keys those apart — this directory is where it
/// puts what it names, and is deliberately a part of the key rather than the
/// whole of it.
fn spec_scratch_dir() -> PathBuf {
    std::env::temp_dir().join(format!("brightfield-generated-{}", std::process::id()))
}

/// Remove the directory this process wrote its generated specs to, which a
/// process calls as it ends: its name holds the process id, so no later run
/// reads it.
pub fn remove_generated_specs() {
    let _ = std::fs::remove_dir_all(spec_scratch_dir());
}

/// Whether `path` is a generated spec's temporary file rather than one the
/// analyst or a Protocol keeps.
pub(crate) fn is_generated_spec(path: &Path) -> bool {
    path.starts_with(spec_scratch_dir())
}

/// Where `data`'s generated spec is written: one path per data file, and the
/// same path each time that file is opened, however the caller spelled it.
///
/// **Keyed by the file's whole path rather than by its name.** A stem is not an
/// identity — an analyst comparing two months opens `jan/readings.csv` and then
/// `feb/readings.csv`, and under a name-keyed path the second write landed on
/// the first file's spec and replaced it with no warning, leaving one document
/// drawing January's chart beside February's source. The digest separates two
/// files a stem cannot, and the pair is held apart by
/// `two_data_files_with_one_name_keep_their_own_generated_specs` in
/// `crates/brightfield-shell/tests/data_file.rs`.
///
/// A **digest rather than a counter**, because re-opening one file has to land
/// back on its own spec instead of accumulating a second copy beside it — see
/// `a_scratch_path_is_per_data_file_and_stable_across_re_opens` below. It is
/// taken over the canonicalized path, so two spellings of one file are one key
/// — `two_spellings_of_one_data_file_are_one_scratch_path` below; over the path
/// as given when canonicalizing fails, which is what a file that has gone
/// missing since it was opened gets.
///
/// The digest names the **directory** and the resolved path's own stem names
/// the file — the same canonicalized path the digest is taken over, not the
/// caller's typed path, so a file opened under two spellings that a
/// case-folding filesystem treats as one lands on one filename too, not two
/// — `two_case_spellings_of_one_data_file_produce_one_generated_spec_file`
/// below. The editor pane's tab and header title itself from that file name —
/// see `describe` in [`crate::editor`] — so a reader sees `readings.yaml`
/// there, not a hex string; the breadcrumb ahead of it names the digest
/// directory too, and that crumb is the hex string.
fn spec_scratch_path(data: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
    let mut hasher = DefaultHasher::new();
    resolved.hash(&mut hasher);
    let stem = resolved.file_stem().unwrap_or(resolved.as_os_str());
    spec_scratch_dir()
        .join(format!("{:016x}", hasher.finish()))
        .join(stem)
        .with_extension("yaml")
}

/// Write `spec` where the editor pane can open it, and hand back the path.
///
/// **The bytes are the bytes that composed the picture**, not a re-rendering of
/// them — which is what makes the file evidence rather than documentation: a
/// reader comparing the chart to the spec is comparing it to what ran.
///
/// `None` on any failure. A scratch write that did not land is a spec the reader
/// cannot open; it is not a reason to refuse a file that opened, so the caller
/// carries on without one.
fn write_spec_file(data: &Path, spec: &str) -> Option<PathBuf> {
    let path = spec_scratch_path(data);
    std::fs::create_dir_all(path.parent()?).ok()?;
    std::fs::write(&path, spec).ok()?;
    Some(path)
}

/// The profiled columns of `path`, read through a root-less spec, with
/// `type_source` deciding where each column's MEANING is answered from.
///
/// The two answers a profile carries are made here and they come from
/// different places: `ColumnProfile::type_name` is what DuckDB stored the
/// column as, and `ColumnProfile::semantic` is what `type_source` said it
/// means. With no source the second is `SemanticType::NotAsked` and the grid's
/// header band falls back to the first, which is the `VARCHAR   VARCHAR` a
/// build carrying no bundle draws — see
/// [`crate::one_step::ColumnFacts::leaf`].
///
/// # Errors
///
/// The engine's own words, prefixed with the path — this is where a file that
/// is not really a Parquet, or a CSV whose rows do not line up, is caught, and
/// DuckDB's message is the whole of what the reader needs.
pub(crate) fn columns_of(path: &Path, options: &OpenOptions) -> Result<Vec<ColumnProfile>, String> {
    let spec = source_spec(path);
    let parsed = parse_spec(&spec, Format::Yaml)
        .map_err(|e| format!("{}: parse error: {e}", path.display()))?;
    let analysis = analyse_spec(&parsed.spec)
        .map_err(|e| format!("{}: analysis error: {e}", path.display()))?;
    // The one load in this crate that carries a type source, which is why
    // `OpenOptions::type_source` documents itself as reaching this and not the
    // composition load below.
    let load_options = LoadOptions {
        type_source: options.type_source.clone(),
        extension_directory: options.extension_directory.clone(),
        given_labels: options.given_labels.clone(),
        ..LoadOptions::default()
    };
    let mut load = Engine::new()
        .load_spec_with(parsed.spec, analysis, None, &load_options)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // The profile is one aggregate over the source and then a check of each column a type was
    // answered for, and over a view each of those statements reads the file again, so a small
    // file is read once into this session first, as `open_traced` reads it before composing. A
    // copy DuckDB refuses leaves the view, and the profile reads the file as it did.
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX);
    if bytes <= options.materialise_under_bytes {
        let _ = load
            .session
            .materialise_source(SOURCE, options.materialise_budget_bytes);
    }
    let profile = load
        .session
        .profile_sources()
        .into_iter()
        .find(|p| p.name == SOURCE)
        .ok_or_else(|| {
            format!(
                "{}: the engine loaded the file but reported no source to \
                 profile.",
                path.display()
            )
        })?;
    match profile.outcome {
        ProfileOutcome::Profiled { columns, .. } => Ok(columns),
        ProfileOutcome::Failed(reason) => Err(format!("{}: {reason}", path.display())),
        ProfileOutcome::Unsupported => Err(format!(
            "{}: this build cannot read the schema of that source.",
            path.display()
        )),
    }
}

/// What an open takes as settled about a file before profiling it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settled {
    /// Labels taken as given, column name to label.
    pub given_labels: BTreeMap<String, String>,
    /// Whether the file's columns were already cast from their labels.
    pub already_cast: bool,
    /// The record's fields for a file already cast, column name to field: what its casts were
    /// made from, and how its source wrote each column. Empty for a lone file, whose record the
    /// open itself brings up to date.
    pub fields: BTreeMap<String, crate::column_record::FieldRecord>,
}

/// What is already known about the columns of the file at `path`, from the record kept for it.
///
/// A file in the `.grid/` folder of a Protocol (a folder holding an `arcform.yaml`) was written
/// from the Protocol's silver tables, so it is already cast. When its stem names a resource in
/// the Protocol's `packages/`, it is the grid copy of that table and every label recorded on the
/// resource is given: the copy was cast from those labels, and asking the classifier about the
/// cast values would lose them. Any other file, including a raw `.profile/` snapshot, is a lone
/// file: the labels an analyst accepted (`nominated`) in its record under
/// [`crate::column_record::flat_record_path`] are given, and it is not cast.
///
/// A record that cannot be read is reported and treated as empty; it never stops an open.
#[must_use]
pub fn settled(path: &Path) -> Settled {
    if let Some(protocol) = grid_folder_protocol(path) {
        let resource = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut fields = protocol_fields(&protocol, &resource);
        if let Ok(text) = std::fs::read_to_string(protocol.join("model.ossie.yaml")) {
            if let Ok(model) = brightfield_ossie::read(&text) {
                for fold in brightfield_protocol::silver::fold_columns(&model, &resource) {
                    let folded_fields = protocol_fields(&protocol, &fold.dataset);
                    for field in &fold.fields {
                        if let Some(record) = folded_fields.get(field) {
                            fields
                                .entry(format!("{}.{}", fold.column, field))
                                .and_modify(|existing| {
                                    if existing.label.is_none() {
                                        existing.label = record.label.clone();
                                    }
                                    existing.nominated |= record.nominated;
                                    if existing.written.currency_symbol.is_none() {
                                        existing.written.currency_symbol =
                                            record.written.currency_symbol.clone();
                                    }
                                    if existing.written.negatives.is_none() {
                                        existing.written.negatives = record.written.negatives;
                                    }
                                    if existing.prefer.number_format.is_none() {
                                        existing.prefer.number_format =
                                            record.prefer.number_format.clone();
                                    }
                                    if existing.prefer.date_format.is_none() {
                                        existing.prefer.date_format =
                                            record.prefer.date_format.clone();
                                    }
                                })
                                .or_insert_with(|| record.clone());
                        }
                    }
                }
            }
        }
        return Settled {
            given_labels: labels_of(&fields),
            already_cast: true,
            fields,
        };
    }
    let record = crate::column_record::flat_record_path(path)
        .and_then(|package| crate::column_record::read_record(&package, SOURCE));
    let given_labels = match record {
        Ok(record) => record
            .into_iter()
            .flat_map(|r| r.fields)
            .filter(|(_, f)| f.nominated)
            .filter_map(|(column, f)| Some((column, f.label?)))
            .collect(),
        Err(e) => {
            eprintln!(
                "warning: {}: its column record was not read, so its columns are profiled \
                 afresh: {e}",
                path.display()
            );
            BTreeMap::new()
        }
    };
    Settled {
        given_labels,
        already_cast: false,
        fields: BTreeMap::new(),
    }
}

/// The Protocol folder `path` is a grid snapshot of: the parent of the `.grid/` folder `path` is
/// in, when that parent holds an `arcform.yaml`.
fn grid_folder_protocol(path: &Path) -> Option<PathBuf> {
    let folder = path.parent()?;
    if folder.file_name()? != crate::model_inspector::GRID_DIR {
        return None;
    }
    let protocol = folder.parent()?;
    protocol
        .join("arcform.yaml")
        .is_file()
        .then(|| protocol.to_path_buf())
}

/// The label each of `fields` records, column name to label.
fn labels_of(
    fields: &BTreeMap<String, crate::column_record::FieldRecord>,
) -> BTreeMap<String, String> {
    fields
        .iter()
        .filter_map(|(column, f)| Some((column.clone(), f.label.clone()?)))
        .collect()
}

/// Every field recorded on the resource `resource` in the data packages under `protocol`'s
/// `packages/`, column name to field. Empty when no package names the resource.
fn protocol_fields(
    protocol: &Path,
    resource: &str,
) -> BTreeMap<String, crate::column_record::FieldRecord> {
    let Ok(folders) = std::fs::read_dir(protocol.join("packages")) else {
        return BTreeMap::new();
    };
    let mut packages: Vec<PathBuf> = folders
        .flatten()
        .map(|e| e.path().join("datapackage.json"))
        .filter(|p| p.is_file())
        .collect();
    packages.sort();
    for package in packages {
        match crate::column_record::read_record(&package, resource) {
            Ok(Some(record)) => return record.fields,
            Ok(None) => {}
            Err(e) => eprintln!("warning: {e}"),
        }
    }
    BTreeMap::new()
}

/// Where the record of the columns of the file at `path` is kept, as the open reads it
/// ([`settled`]): the package and the resource in it. A Protocol's grid copy is recorded on the
/// resource its stem names, in whichever of the Protocol's packages holds it; a lone file in
/// its own record under [`crate::column_record::flat_record_path`].
///
/// # Errors
///
/// A grid copy no package of its Protocol names, or a lone file whose path cannot be resolved.
pub fn record_location(path: &Path) -> Result<(PathBuf, String), String> {
    let Some(protocol) = grid_folder_protocol(path) else {
        return Ok((
            crate::column_record::flat_record_path(path)?,
            SOURCE.to_string(),
        ));
    };
    let resource = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    protocol_record(&protocol, &resource)
}

/// The package of the Protocol in `protocol` that records the table `resource`, and the resource.
fn protocol_record(protocol: &Path, resource: &str) -> Result<(PathBuf, String), String> {
    let mut packages: Vec<PathBuf> = std::fs::read_dir(protocol.join("packages"))
        .map_err(|e| format!("{}: {e}", protocol.join("packages").display()))?
        .flatten()
        .map(|e| e.path().join("datapackage.json"))
        .filter(|p| p.is_file())
        .collect();
    packages.sort();
    for package in packages {
        if crate::column_record::read_record(&package, resource)?.is_some() {
            return Ok((package, resource.to_string()));
        }
    }
    Err(format!(
        "{}: no package of the Protocol records the table {resource}",
        protocol.display()
    ))
}

/// Record `prefer` as the analyst's preferred format of `column` of the file at `path`, in the
/// record the next open of the file reads ([`record_location`]). Everything else the record holds
/// is left as it was.
///
/// # Errors
///
/// The record cannot be found, read or written.
pub fn set_preference(
    path: &Path,
    column: &str,
    prefer: crate::column_record::Prefer,
) -> Result<(), String> {
    set_preference_record(path, column, prefer).map(|_| ())
}

/// As [`set_preference`], returning the updated [`crate::column_record::FieldRecord`] for `column`
/// so callers can recompute its [`crate::representation::Representation`] immediately.
///
/// # Errors
///
/// The record cannot be found, read or written.
pub fn set_preference_record(
    path: &Path,
    column: &str,
    prefer: crate::column_record::Prefer,
) -> Result<crate::column_record::FieldRecord, String> {
    let (package, resource) = record_location(path)?;
    let mut record = crate::column_record::read_record(&package, &resource)?.unwrap_or_default();
    let updated = {
        let entry = record.fields.entry(column.to_string()).or_default();
        entry.prefer = prefer;
        entry.clone()
    };
    crate::column_record::write_record(&package, &resource, &record)?;
    Ok(updated)
}

/// File-metadata stamp (`modified`, `len`) for a column-record package file (`None` when the file
/// does not exist yet).
pub type PackageStamp = Option<(Option<std::time::SystemTime>, u64)>;

/// Read the current [`PackageStamp`] of `package` from filesystem metadata.
#[must_use]
pub fn package_stamp(package: &Path) -> PackageStamp {
    let meta = std::fs::metadata(package).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

/// Snapshot of a file's column-record package location, its filesystem stamp, and the recorded
/// column preferences read from it (`None` when the package could not be parsed).
#[derive(Debug, Clone)]
pub struct PreferencesSnapshot {
    pub package: PathBuf,
    pub stamp: PackageStamp,
    pub preferences: Option<BTreeMap<String, crate::column_record::Prefer>>,
}

/// Resolve the column-record package for `path`, its current [`PackageStamp`], and its recorded
/// column preferences. Returns `None` when `path` has no lasting column record
/// ([`record_location`]). Returns a snapshot with `preferences: None` when the package path exists
/// but could not be read, so a caller caching by `(package, stamp)` retries when the file changes.
#[must_use]
pub fn preferences_snapshot(path: &Path) -> Option<PreferencesSnapshot> {
    let (package, resource) = record_location(path).ok()?;
    let stamp = package_stamp(&package);
    let preferences = crate::column_record::read_record(&package, &resource)
        .ok()
        .map(|record| {
            record
                .map(|r| {
                    r.fields
                        .into_iter()
                        .filter(|(_, field)| {
                            field.prefer.number_format.is_some()
                                || field.prefer.date_format.is_some()
                        })
                        .map(|(name, field)| (name, field.prefer))
                        .collect()
                })
                .unwrap_or_default()
        });
    Some(PreferencesSnapshot {
        package,
        stamp,
        preferences,
    })
}

/// Recorded column preferences of the file at `path`: `None` when `path` has no lasting column
/// record ([`record_location`]) or its package cannot be read, `Some(map)` otherwise (with an
/// empty map when no column records a preference yet).
#[must_use]
pub fn preferences_of(path: &Path) -> Option<BTreeMap<String, crate::column_record::Prefer>> {
    preferences_snapshot(path).and_then(|snap| snap.preferences)
}

/// What the record of the file at `path` prefers for `column`: empty when it records none, or
/// the record cannot be found or read.
#[must_use]
pub fn preference_of(path: &Path, column: &str) -> crate::column_record::Prefer {
    preferences_of(path)
        .and_then(|mut prefs| prefs.remove(column))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Opening anything the door accepts
// ---------------------------------------------------------------------------

/// What [`open_any`] made of the path it was given.
// A flat file's open is the larger value, and one `Opened` lives at a time.
#[allow(clippy::large_enum_variant)]
pub enum Opened {
    /// A single table, opened on its grid and dashboard as [`open`] opens a flat file, and the
    /// Protocol of one source it was read through.
    OneTable(OpenedFile, crate::own_files::OwnProtocol),
    /// A folder, workbook or database: a Protocol folder holding a load step per table, the raw
    /// tables, the silver tables and the model that relates them.
    Model(crate::own_files::OwnProtocol),
}

/// Open `path` (a file, a folder, a workbook or a database file) as a new Protocol in the
/// Protocols folder, with what it holds as the Protocol's sources.
///
/// A path that holds one table, whether a lone CSV or Parquet, one sheet of a workbook or one
/// table of a database, lands on its grid and dashboard: its Protocol is made and run as below,
/// with no model written, and the silver table is opened on the flat route from a Parquet copy in
/// the Protocol folder, as already cast and with the labels its data package records (see
/// [`settled`]). The file itself is read where it is, and nothing is written beside it. Anything
/// else takes the own-files flow: the Protocol is made and run, the raw tables are
/// profiled, a model is discovered from the sample pass and written beside the Protocol, and the
/// silver steps for it are run. The full pass is the model pane's to run once it opens
/// ([`crate::model_pane::ModelPane::start_full_pass`]), so the first model shows without waiting
/// for it. `runner` runs the Protocol's steps, as it does for [`crate::own_files::run_loads`].
///
/// # Errors
///
/// The reason the path was refused (see [`accept`]), held no table Brightfield reads, or a step
/// of the flow failed. Each carries the path or the folder it concerns.
pub fn open_any(path: &Path, runner: &crate::run::Runner) -> Result<Opened, String> {
    open_any_with(path, runner, &crate::discovery::Dovetail::new(runner))
}

/// [`open_any`] with the discoverer for several tables named, so a test can make it fail.
///
/// # Errors
///
/// As [`open_any`]; a failed sample pass is not one, as the stand-in's sample is used instead.
pub fn open_any_with(
    path: &Path,
    runner: &crate::run::Runner,
    dovetail: &dyn crate::discovery::Discovery,
) -> Result<Opened, String> {
    open_all_with(std::slice::from_ref(&path.to_path_buf()), runner, dovetail)
}

/// Open everything in `paths` together as one new Protocol, named after the first, with every
/// table in them as its sources: what one gesture handed over at once. The rest is [`open_any`]'s:
/// one table lands on its grid and dashboard, and several open the model.
///
/// # Errors
///
/// As [`open_any`], for the first path refused or the first step that failed.
pub fn open_all(paths: &[PathBuf], runner: &crate::run::Runner) -> Result<Opened, String> {
    open_all_in_mode(paths, runner, Mode::Light)
}

/// [`open_all`], with a single-table dashboard composed directly in `mode`.
///
/// # Errors
///
/// As [`open_all`].
pub(crate) fn open_all_in_mode(
    paths: &[PathBuf],
    runner: &crate::run::Runner,
    mode: Mode,
) -> Result<Opened, String> {
    open_all_in_mode_cancellable(paths, runner, mode, None)
}

/// [`open_all_in_mode`], stopping early when `cancel` is signalled on window
/// teardown.
pub(crate) fn open_all_in_mode_cancellable(
    paths: &[PathBuf],
    runner: &crate::run::Runner,
    mode: Mode,
    cancel: Option<&crate::own_files::OpenCancel>,
) -> Result<Opened, String> {
    open_all_inner(
        paths,
        runner,
        &crate::discovery::Dovetail::new(runner),
        OpenAllOptions {
            joins: &[],
            name_as: None,
            allow_json: false,
            type_source: LoadOptions::packaged().type_source,
            mode,
            cancel,
        },
    )
}

/// [`open_any`] with an explicit semantic type source, so a test can exercise semantic typing and
/// failed-cast surfacing without a FineType bundle beside the test binary.
///
/// # Errors
///
/// As [`open_any`].
pub fn open_any_with_type_source(
    path: &Path,
    runner: &crate::run::Runner,
    type_source: Option<TypeSourceSpec>,
) -> Result<Opened, String> {
    open_all_with_type_source(
        std::slice::from_ref(&path.to_path_buf()),
        runner,
        &crate::discovery::Dovetail::new(runner),
        type_source,
        Mode::Light,
    )
}

/// [`open_all`] with the discoverer for several tables named.
fn open_all_with(
    paths: &[PathBuf],
    runner: &crate::run::Runner,
    dovetail: &dyn crate::discovery::Discovery,
) -> Result<Opened, String> {
    open_all_with_type_source(
        paths,
        runner,
        dovetail,
        LoadOptions::packaged().type_source,
        Mode::Light,
    )
}

/// Options shared by [`open_all_with_type_source`] and
/// [`open_selected_in_mode_cancellable`].
struct OpenAllOptions<'a> {
    joins: &'a [crate::own_files::AcceptedJoin],
    name_as: Option<&'a Path>,
    allow_json: bool,
    type_source: Option<TypeSourceSpec>,
    mode: Mode,
    cancel: Option<&'a crate::own_files::OpenCancel>,
}

/// Open files explicitly selected in the sources browser as one new Protocol,
/// accepting `.json`/`.ndjson` files, writing `joins` as decided by the analyst
/// and naming the Protocol after `name_as` when given, stopping early when
/// `cancel` is signalled on window teardown.
///
/// # Errors
///
/// As [`open_all`].
pub(crate) fn open_selected_in_mode_cancellable(
    paths: &[PathBuf],
    joins: &[crate::own_files::AcceptedJoin],
    name_as: Option<&Path>,
    runner: &crate::run::Runner,
    mode: Mode,
    cancel: Option<&crate::own_files::OpenCancel>,
) -> Result<Opened, String> {
    open_all_inner(
        paths,
        runner,
        &crate::discovery::Dovetail::new(runner),
        OpenAllOptions {
            joins,
            name_as,
            allow_json: true,
            type_source: LoadOptions::packaged().type_source,
            mode,
            cancel,
        },
    )
}

/// [`open_all_with`] with an explicit semantic type source handed to both the raw-table profile
/// and the opened grid copy.
fn open_all_with_type_source(
    paths: &[PathBuf],
    runner: &crate::run::Runner,
    dovetail: &dyn crate::discovery::Discovery,
    type_source: Option<TypeSourceSpec>,
    mode: Mode,
) -> Result<Opened, String> {
    open_all_inner(
        paths,
        runner,
        dovetail,
        OpenAllOptions {
            joins: &[],
            name_as: None,
            allow_json: false,
            type_source,
            mode,
            cancel: None,
        },
    )
}

fn open_all_inner(
    paths: &[PathBuf],
    runner: &crate::run::Runner,
    dovetail: &dyn crate::discovery::Discovery,
    options: OpenAllOptions<'_>,
) -> Result<Opened, String> {
    let OpenAllOptions {
        joins,
        name_as,
        allow_json,
        type_source,
        mode,
        cancel,
    } = options;
    if cancel.is_some_and(crate::own_files::OpenCancel::is_cancelled) {
        return Err(crate::own_files::OPEN_CANCELLED.to_string());
    }
    // A path refused among several is passed over with its reason, as a folder passes over a file
    // it cannot read, and the rest open; only a gesture none of whose paths is accepted fails.
    let mut accepted = Vec::new();
    let mut refused = Vec::new();
    for path in paths {
        let checked = if allow_json {
            accept_source(&path.to_string_lossy())
        } else {
            accept(&path.to_string_lossy())
        };
        match checked {
            Ok(path) => accepted.push(path),
            Err(why) if paths.len() > 1 => {
                // Recorded as discovery records a file it passes over: the reason alone, since the
                // list it goes in names the file.
                let named = format!("{}: ", path.to_string_lossy());
                let why = why.strip_prefix(&named).map_or(why.clone(), str::to_string);
                refused.push((path.clone(), why));
            }
            Err(why) => return Err(why),
        }
    }
    if accepted.is_empty() {
        let line = crate::model_pane::skipped_line_of(&refused).unwrap_or_default();
        return Err(format!("Brightfield opens none of these files. {line}."));
    }
    let found = brightfield_engine::sources::discover_all(&accepted)?;
    let one_part = match found.tables.as_slice() {
        [table] => Some(table.name.clone()),
        _ => None,
    };

    use crate::own_files as own;
    let mut protocol = own::create_all_named(&accepted, name_as, refused)?;
    // The folder is in the Protocols folder from here on, where the door lists it and the reopen
    // rule reads its sources, so an open that fails after this takes it away again rather than
    // leave a Protocol half made (`a_failed_open_leaves_no_protocol_behind`).
    let made = (|| -> Result<Option<OpenedFile>, String> {
        own::run_loads_cancellable(&protocol, runner, cancel)?;
        let profile_options = LoadOptions {
            type_source: type_source.clone(),
            ..LoadOptions::default()
        };
        own::profile_with_cancel(&mut protocol, &profile_options, cancel)?;
        if cancel.is_some_and(own::OpenCancel::is_cancelled) {
            return Err(own::OPEN_CANCELLED.to_string());
        }
        own::write_packages(&protocol)?;
        // A single table has nothing to relate, so dovetail is not asked about it. When
        // dovetail's sample pass fails, the open still shows the tables, each unclear with no
        // joins, rather than leaving the Protocol folder behind with no window; the pane's full
        // pass runs dovetail again and says why in the status line if it fails too.
        let stand_in = crate::discovery::StandIn;
        let model = if one_part.is_none() {
            let sample = match cancel {
                Some(c) => crate::discovery::sample_pass_unless_cancelled(
                    dovetail,
                    &protocol,
                    &crate::discovery::Cancel::from_flag(c.shared_flag()),
                ),
                None => crate::discovery::sample_pass(dovetail, &protocol),
            };
            if cancel.is_some_and(own::OpenCancel::is_cancelled) {
                return Err(own::OPEN_CANCELLED.to_string());
            }
            let mut model = sample.or_else(|e| {
                eprintln!("dovetail's sample pass failed, so the tables open unclear: {e}");
                crate::discovery::sample_pass(&stand_in, &protocol)
            })?;
            for join in joins {
                model = own::accept_join_if_present(&model, join)?;
            }
            model
        } else {
            // The stand-in is the discoverer here, so its failure is the open's, not one to retry.
            crate::discovery::sample_pass(&stand_in, &protocol)?
        };
        if cancel.is_some_and(own::OpenCancel::is_cancelled) {
            return Err(own::OPEN_CANCELLED.to_string());
        }
        // A single table has nothing to relate, so no model is written for it, and its folder is
        // not one the door lists as an own-files Protocol.
        if one_part.is_none() {
            crate::discovery::write_model_file(&protocol.dir, &brightfield_ossie::write(&model))?;
        }
        own::write_silver(&protocol, &model)?;
        // A single table with a coordinate pair opens on a map, and the map draws the countries
        // from this Protocol's own copy of them.
        if one_part.is_some() {
            own::add_countries_for_a_map(&protocol, runner);
        }
        own::run_loads_cancellable(&protocol, runner, cancel)?;
        if cancel.is_some_and(own::OpenCancel::is_cancelled) {
            return Err(own::OPEN_CANCELLED.to_string());
        }
        one_part
            .as_ref()
            .map(|_| open_one_table_with(&protocol, type_source.clone(), mode))
            .transpose()
    })();
    match made {
        Ok(Some(opened)) => Ok(Opened::OneTable(opened, protocol)),
        Ok(None) => Ok(Opened::Model(protocol)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&protocol.dir);
            Err(e)
        }
    }
}

/// Read the own-files Protocol of one source in `dir` again from its source file, and open its
/// table: what Reload does for a table opened from such a Protocol.
///
/// The raw table is loaded and profiled afresh ([`crate::own_files::reload_one_source`]), and the
/// rest is what a new open does with a profile: the data packages and the silver steps are written
/// again from it, so a column the file gained is cast and shown and one it renamed or dropped is
/// no longer asked for. The steps recorded after the silver steps are kept. Then the Protocol is
/// run and its table opened ([`open_one_table`]).
///
/// # Errors
///
/// The reason when a step of that fails, naming the folder or file it concerns.
pub fn reload_one_table(
    dir: &Path,
    runner: &crate::run::Runner,
) -> Result<(OpenedFile, crate::own_files::OwnProtocol), String> {
    reload_one_table_in_mode(dir, runner, Mode::Light)
}

/// [`reload_one_table`], composing the opened table's first scene directly in `mode`.
///
/// # Errors
///
/// As [`reload_one_table`].
pub(crate) fn reload_one_table_in_mode(
    dir: &Path,
    runner: &crate::run::Runner,
    mode: Mode,
) -> Result<(OpenedFile, crate::own_files::OwnProtocol), String> {
    use crate::own_files as own;
    let protocol = own::reload_one_source(dir, runner)?;
    own::write_packages(&protocol)?;
    let model = one_table_model(&protocol)?;
    own::write_silver(&protocol, &model)?;
    own::drop_unmade_silver(&protocol, &model)?;
    own::add_countries_for_a_map(&protocol, runner);
    own::run_loads(&protocol, runner)?;
    open_one_table_in_mode(&protocol, mode).map(|opened| (opened, protocol))
}

/// The model the silver step of `protocol`, an own-files Protocol of one table, is written from:
/// each column typed as it was profiled, or as the type an analyst chose for it, which its data
/// package keeps ([`retype_one_table`]). No file holds this model.
///
/// # Errors
///
/// The reason when a model file beside the Protocol cannot be read.
pub(crate) fn one_table_model(
    protocol: &crate::own_files::OwnProtocol,
) -> Result<brightfield_ossie::Model, String> {
    let mut model = crate::discovery::sample_pass(&crate::discovery::StandIn, protocol)?;
    keep_chosen_types(&protocol.dir, &mut model);
    Ok(model)
}

/// Type each column of `model` an analyst chose a type for as the data packages of the Protocol
/// in `dir` record it.
pub(crate) fn keep_chosen_types(dir: &Path, model: &mut brightfield_ossie::Model) {
    for dataset in &mut model.datasets {
        let recorded = protocol_fields(dir, &dataset.name);
        for field in &mut dataset.fields {
            let chosen = recorded.get(&field.name).filter(|record| record.nominated);
            if let Some(label) = chosen.and_then(|record| record.label.clone()) {
                field.meta.finetype = Some(label);
                field.meta.decided_by = brightfield_ossie::DecidedBy::Analyst;
            }
        }
    }
}

/// Read `column` of the one table of `protocol` as `finetype` from now on: the choice is kept in
/// the table's data package, where Reload finds it, and the silver steps are written again with
/// it. Run the Protocol afterwards to make the table. When a file cannot be written, the folder is
/// put back as it was, and otherwise the files as they were are given back, for a run that fails.
///
/// # Errors
///
/// The reason when a silver step's file has been edited by hand, no package records the table, or a file cannot be read or written.
pub(crate) fn retype_one_table(
    protocol: &crate::own_files::OwnProtocol,
    column: &str,
    finetype: &str,
) -> Result<crate::own_files::FilesBefore, String> {
    let [table] = protocol.sources.tables.as_slice() else {
        return Err(format!(
            "{}: does not hold one table",
            protocol.dir.display()
        ));
    };
    if crate::own_files::silver_edited(protocol, &one_table_model(protocol)?, &table.name) {
        return Err("the step's SQL has been edited, so change the type there.".to_string());
    }
    let (package, resource) = protocol_record(&protocol.dir, &table.name)?;
    let mut record = crate::column_record::read_record(&package, &resource)?.unwrap_or_default();
    let field = record.fields.entry(column.to_string()).or_default();
    field.label = Some(finetype.to_string());
    field.nominated = true;
    crate::own_files::put_back_on_failure(&protocol.dir, || {
        crate::column_record::write_record(&package, &resource, &record)?;
        let model = one_table_model(protocol)?;
        crate::own_files::write_silver(protocol, &model)?;
        // How the column was written, its currency sign say, is read again for its new type.
        crate::own_files::write_packages(protocol).map(|_| ())
    })
}

/// The grid and dashboard of the one table of `protocol`, an own-files Protocol that has been
/// run: the table is copied to a Parquet file in the Protocol's `.grid/` folder and opened from
/// there on the flat route.
///
/// The copy is under `.grid/`, so [`settled`] finds the labels the Protocol's package records for
/// it and opens it as already cast, reading the packages once. The opened Protocol's directory is
/// the Protocol folder, not the copy's, so a Save writes the Protocol's own files and nothing
/// lands beside the copy.
///
/// # Errors
///
/// The reason when `protocol` does not hold exactly one table, or the copy or the open fails.
pub fn open_one_table(protocol: &crate::own_files::OwnProtocol) -> Result<OpenedFile, String> {
    open_one_table_in_mode(protocol, Mode::Light)
}

/// [`open_one_table`], composing the first scene directly in `mode`.
///
/// # Errors
///
/// As [`open_one_table`].
pub(crate) fn open_one_table_in_mode(
    protocol: &crate::own_files::OwnProtocol,
    mode: Mode,
) -> Result<OpenedFile, String> {
    open_one_table_with(protocol, LoadOptions::packaged().type_source, mode)
}

/// [`open_one_table`] with an explicit semantic type source for the opened grid copy.
fn open_one_table_with(
    protocol: &crate::own_files::OwnProtocol,
    type_source: Option<TypeSourceSpec>,
    mode: Mode,
) -> Result<OpenedFile, String> {
    let [table] = protocol.sources.tables.as_slice() else {
        return Err(format!(
            "{}: holds {} tables, not one",
            protocol.dir.display(),
            protocol.sources.tables.len()
        ));
    };
    let rows = crate::own_files::grid_copy(protocol, &table.name)?;
    open_grid_copy_with(&rows, protocol, type_source, mode)
}

/// The grid and dashboard of `rows`, the grid copy of `protocol`'s one table already written,
/// opened as [`open_one_table`] opens it without writing the copy again: how the window shows a
/// change to the copy's record, which the copy's values do not depend on.
///
/// # Errors
///
/// The reason when the open fails.
pub fn open_grid_copy(
    rows: &Path,
    protocol: &crate::own_files::OwnProtocol,
) -> Result<OpenedFile, String> {
    open_grid_copy_in_mode(rows, protocol, Mode::Light)
}

/// [`open_grid_copy`], composing the first scene directly in `mode`.
///
/// # Errors
///
/// As [`open_grid_copy`].
pub(crate) fn open_grid_copy_in_mode(
    rows: &Path,
    protocol: &crate::own_files::OwnProtocol,
    mode: Mode,
) -> Result<OpenedFile, String> {
    open_grid_copy_with(rows, protocol, LoadOptions::packaged().type_source, mode)
}

/// [`open_grid_copy`] with an explicit semantic type source.
fn open_grid_copy_with(
    rows: &Path,
    protocol: &crate::own_files::OwnProtocol,
    type_source: Option<TypeSourceSpec>,
    mode: Mode,
) -> Result<OpenedFile, String> {
    let options = OpenOptions {
        countries: crate::boundaries::backdrop_copy(&protocol.dir)
            .map_or(CountriesBackdrop::Bundled, CountriesBackdrop::File),
        type_source,
        mode,
        ..OpenOptions::default()
    };
    let (mut opened, _) = open_traced(&rows.to_string_lossy(), &options)?;
    opened.protocol.dir.clone_from(&protocol.dir);
    Ok(opened)
}

/// The DuckDB extensions opening `path` is likely to need, judged from its name or, for a folder,
/// from the names of what is in it. Cheap and approximate: it decides whether to say a fetch is
/// coming, not what is loaded.
#[must_use]
pub fn extensions_likely_needed(path: &Path) -> Vec<&'static str> {
    let names: Vec<PathBuf> = if path.is_dir() {
        std::fs::read_dir(path)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    } else {
        vec![path.to_path_buf()]
    };
    let has = |exts: &[&str]| {
        names.iter().any(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| exts.contains(&e.to_ascii_lowercase().as_str()))
        })
    };
    let mut needed = Vec::new();
    if has(&["xlsx"]) {
        needed.push("excel");
    }
    if has(&["sqlite", "db"]) {
        needed.push("sqlite");
    }
    needed
}

/// The names of the DuckDB extensions installed on this machine, as `duckdb_extensions()` reports
/// them; empty when the question cannot be asked.
#[must_use]
pub fn installed_extensions() -> Vec<String> {
    let Ok(conn) = duckdb::Connection::open_in_memory() else {
        return Vec::new();
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT extension_name FROM duckdb_extensions() WHERE installed")
    else {
        return Vec::new();
    };
    stmt.query_map([], |row| row.get::<_, String>(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// What the canvas says while a load needs extensions that are not installed yet: the ones
/// `needed` that `installed` lacks, named, and when the wait happens. `None` when those are
/// installed.
#[must_use]
pub fn fetch_message(needed: &[&str], installed: &[String]) -> Option<String> {
    let parts: Vec<String> = needed
        .iter()
        .filter(|ext| !installed.iter().any(|i| i == *ext))
        .map(|ext| {
            let first = match *ext {
                "excel" => "a workbook",
                "sqlite" => "a SQLite file",
                _ => "a file that needs it",
            };
            format!("Fetching DuckDB's {ext} extension, the first time {first} is opened")
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(". "))
}

/// **Ask the operating system for data files or folders, and push what is chosen onto `queue`**
/// as the request `make` builds from the chosen paths; a cancel pushes nothing.
///
/// On the Mac this is one open panel that takes files and folders alike
/// ([`crate::mac_open::begin_open_panel`]), and it returns at once: the panel runs from the event
/// loop the window draws in, the queue wakes the window when the analyst chooses, and the window
/// takes the request on its next frame as it takes a file dropped on the Dock icon. Asking first
/// whether to pick a file or a folder, in a system alert of its own, was a question Brightfield
/// did not need to ask, and the modal loops of that alert and of the picker behind it held the
/// window's frames until the analyst answered. Elsewhere, where no picker takes both, the analyst
/// is asked whether to open files or folders and the picker for that is raised; both block until
/// the user answers.
///
/// No headless test drives the dialog itself: what a test needs to know about opening a path is
/// decided after it, by `accept`, `open_any` and the dashboard `open` chooses. Files
/// are filtered to the extensions `accept` will take, so the common refusal is seldom shown: a
/// picker that offers a `.txt` and then declines it is a picker arguing with itself.
pub fn pick(
    queue: &crate::open_queue::OpenQueue,
    make: fn(Vec<PathBuf>) -> Option<crate::open_queue::OpenRequest>,
) {
    #[cfg(target_os = "macos")]
    {
        let queue = queue.clone();
        crate::mac_open::begin_open_panel(
            "Open a data file, or a folder of them",
            OPENABLE_EXTENSIONS,
            move |paths| {
                if let Some(request) = make(paths) {
                    queue.push_with_how(request, crate::telemetry::events::OpenHow::Picker);
                }
            },
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        // No picker here takes files and folders in one, so the analyst is asked which first.
        let chosen = match ask_pick_kind() {
            Some(PickKind::File) => rfd::FileDialog::new()
                .set_title("Open a data file")
                .add_filter("Data files", OPENABLE_EXTENSIONS)
                .pick_files(),
            Some(PickKind::Folder) => rfd::FileDialog::new()
                .set_title("Open a folder of data files")
                .pick_folders(),
            None => None,
        };
        if let Some(request) = make(chosen.unwrap_or_default()) {
            queue.push_with_how(request, crate::telemetry::events::OpenHow::Picker);
        }
    }
}

/// What the picker off the Mac is asked to pick.
#[cfg(not(target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickKind {
    File,
    Folder,
}

/// Ask whether to pick files or folders, blocking until the user answers; `None` when they
/// cancel. Off the Mac only, where the picker takes one or the other.
#[cfg(not(target_os = "macos"))]
fn ask_pick_kind() -> Option<PickKind> {
    use rfd::MessageDialogResult as Answer;
    let answer = rfd::MessageDialog::new()
        .set_title("Open")
        .set_description("Open a data file, or a folder of them?")
        .set_buttons(rfd::MessageButtons::YesNoCancelCustom(
            "A file".into(),
            "A folder".into(),
            "Cancel".into(),
        ))
        .show();
    match answer {
        Answer::Yes => Some(PickKind::File),
        Answer::No => Some(PickKind::Folder),
        Answer::Custom(label) if label == "A file" => Some(PickKind::File),
        Answer::Custom(label) if label == "A folder" => Some(PickKind::Folder),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Unit tests — the pure decisions. The engine-backed path is exercised in
// `tests/data_file.rs` against real files on disk.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_workbench::registry::Field;

    /// A page of no charts composes as a blank page both ways it is asked for:
    /// with placements, as an open asks, and whole, as a mode change does. The
    /// second is where a page none of whose marks drew is refused.
    #[test]
    fn a_page_of_no_charts_composes_with_placements_and_whole() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("flags.csv");
        std::fs::write(&path, "status,code\nready,7007\nready,7007\n").expect("the file");
        let mut opened = open(&path.to_string_lossy()).expect("the file opens on its rows");
        assert!(opened.dashboard.tiles().is_empty());
        assert_eq!(opened.dashboard.omitted().len(), 2);
        assert!(opened.composed.plots.is_empty());
        let _ = opened.live.set_plot_placements(None);
        let whole = opened.live.present().expect("the page composes whole");
        assert!(whole.plots.is_empty());
        assert_eq!((whole.width, whole.height), (1, 1));
    }

    /// Every URL form a path box realistically receives is refused, and the
    /// refusal says the word — what this defends is that the box opens a file
    /// on this machine, so "it happens to fail later" is not the same answer.
    #[test]
    fn a_url_is_refused_by_scheme_not_by_hostname() {
        for url in [
            "https://openlake.meridian.online/library/edgar_lei.parquet",
            "http://example.com/data.csv",
            "s3://bucket/key.parquet",
            "gs://bucket/key.parquet",
            "ducklake:https://example.com/catalog.ducklake",
            "file:///Users/someone/data.csv",
        ] {
            let refusal = accept(url).expect_err("a URL is not a local file");
            assert!(
                refusal.contains("URL"),
                "the refusal of {url} has to say what it refused: {refusal}"
            );
            assert!(
                refusal.contains(url),
                "the refusal of {url} has to name it: {refusal}"
            );
        }
    }

    /// …and a Windows drive letter is not a URL scheme. The single-letter
    /// narrowing is the whole of what stops `C:\data.csv` reading as one.
    #[test]
    fn a_drive_letter_is_not_a_scheme() {
        assert_eq!(url_scheme("C:\\Users\\hugh\\data.csv"), None);
        assert_eq!(url_scheme("/Users/hugh/data.csv"), None);
        assert_eq!(url_scheme("data.csv"), None);
        assert_eq!(url_scheme("https://x/y.csv"), Some("https"));
        assert_eq!(url_scheme("ducklake:x"), Some("ducklake"));
    }

    /// An extension this build does not read is refused by name, and the
    /// sentence lists what it does read — written from the one list, so it
    /// cannot describe a set that does not exist.
    #[test]
    fn an_unreadable_extension_is_refused_with_the_list_it_is_not_on() {
        let refusal = accept("/tmp/notes.txt").expect_err(".txt is not openable");
        assert!(refusal.contains(".txt"), "{refusal}");
        for ext in OPENABLE_EXTENSIONS {
            assert!(
                refusal.contains(&format!(".{ext}")),
                "the refusal has to name .{ext} as openable: {refusal}"
            );
        }
    }

    /// A path the reader would resolve as a pattern is refused by name and by
    /// character, and the refusal happens without touching the disk — these
    /// paths are not written anywhere, so a check that needed the file to exist
    /// would be gating the wrong thing.
    ///
    /// The sentence has to carry the character, because "rename it" is useless
    /// advice when the user cannot see which byte is the problem.
    #[test]
    fn a_path_the_reader_would_take_as_a_pattern_is_refused_by_character() {
        for (path, offender) in [
            ("/tmp/sales[1].csv", '['),
            ("/tmp/sales].csv", ']'),
            ("/tmp/sales*.csv", '*'),
            ("/tmp/sales?.csv", '?'),
            ("/tmp/sales{a,b}.csv", '{'),
            ("/tmp/sales}.csv", '}'),
            // A folder is resolved by the same glob the file name is.
            ("/tmp/quarter[1]/sales.csv", '['),
        ] {
            let refusal = accept(path).unwrap_err_or_else_message(path);
            assert!(
                refusal.contains(path),
                "the refusal must name it: {refusal}"
            );
            assert!(
                refusal.contains(offender),
                "the refusal of {path} must name `{offender}`: {refusal}"
            );
            assert!(
                refusal.contains("pattern"),
                "the refusal of {path} must say why: {refusal}"
            );
        }
    }

    /// `expect_err` with a sentence naming the path, so a regression reads as
    /// "this path opened" rather than as an `unwrap` backtrace.
    trait RefusalExt {
        fn unwrap_err_or_else_message(self, path: &str) -> String;
    }

    impl RefusalExt for Result<PathBuf, String> {
        fn unwrap_err_or_else_message(self, path: &str) -> String {
            match self {
                Err(message) => message,
                Ok(accepted) => panic!(
                    "{path} is pattern syntax to the reader underneath and must \
                     not be accepted — it was, as {}",
                    accepted.display()
                ),
            }
        }
    }

    /// …and a path carrying a control character is refused too, with the
    /// character shown escaped rather than raw — a banner holding a real line
    /// break is a banner that does not read as one line.
    #[test]
    fn a_path_with_a_control_character_is_refused_and_shown_escaped() {
        let refusal = accept("/tmp/sales\n2026.csv").expect_err("a line break is not openable");
        assert!(
            refusal.contains("/tmp/sales\\n2026.csv"),
            "the refusal names the path with the control character escaped: {refusal}"
        );
        assert!(
            !refusal.contains('\n'),
            "…and holds no raw line break of its own: {refusal:?}"
        );
        assert!(refusal.contains("control character"), "{refusal}");
        assert!(accept("/tmp/sales\r2026.csv").is_err());
        assert!(accept("/tmp/sales\t2026.csv").is_err());
    }

    /// An ordinary path with punctuation that means nothing to either language
    /// is NOT refused by these two checks — they are narrow on purpose, and a
    /// guard that turned away `Hugh's data (final).csv` would be a worse answer
    /// than the defect it prevents.
    ///
    /// Asserted by the message, because a path that does not exist is refused
    /// by `is_file` at the end regardless: what is gated is *which* sentence.
    #[test]
    fn ordinary_punctuation_is_not_mistaken_for_a_pattern() {
        for path in [
            "/tmp/Hugh's data (final).csv",
            "/tmp/sales+2026.csv",
            "/tmp/sales@2026 #2.csv",
            "/tmp/100% of sales, £ & $.csv",
            "C:\\Users\\hugh\\sales.csv",
        ] {
            let refusal = accept(path).expect_err("none of these exist on disk");
            assert!(
                refusal.contains("there is no file there to open"),
                "{path} must reach the last refusal, not a pattern one: {refusal}"
            );
        }
    }

    /// **Every kind the registry ships** parses under this module's header and
    /// names the file's own view as its source — not the two that happened to
    /// exist when this was written.
    ///
    /// Stated over the registry rather than over a list of shapes because that
    /// is the only form of the claim a kind added later has to satisfy: the
    /// Data pane tabulates `SELECT * FROM <the first mark's source>`, so a kind
    /// pointing its mark at a rolled-up view would put summary rows in the grid
    /// where the user is entitled to their file, and no assertion written
    /// against `rectY` and `cell` would notice.
    #[test]
    fn every_kind_reads_the_files_own_view() {
        let path = PathBuf::from("/tmp/t.parquet");
        for kind in crate::chart_kinds::registry().kinds() {
            let fields: Vec<Field> = kind
                .slots
                .iter()
                .filter(|slot| slot.required)
                .enumerate()
                .map(|(i, slot)| Field::new(format!("c{i}"), slot.accepts[0]))
                .collect();
            let binding = kind.bind(&fields).expect("a kind binds its own slots");
            let block = kind
                .spec(&binding, &kind.options())
                .expect("a kind builds from its own binding");
            let spec = format!("{}{block}", source_spec(&path));
            let parsed = parse_spec(&spec, Format::Yaml)
                .unwrap_or_else(|e| panic!("{}: does not parse: {e}\n{spec}", kind.id));
            let marks = brightfield_sql::collect_marks(&parsed.spec);
            assert!(!marks.is_empty(), "{}: declares no mark", kind.id);
            for mark in marks {
                // The world's countries a map draws behind its own marks are
                // the one other table a kind reads.
                if matches!(
                    &mark.data,
                    Some(brightfield_spec::ast::MarkData::From { source, .. })
                        if source == crate::boundaries::COUNTRIES
                ) {
                    continue;
                }
                let from = format!("{:?}", mark.data);
                assert!(
                    from.contains(SOURCE),
                    "{}: a mark must read the file's own view, not a rolled-up \
                     one: {from}",
                    kind.id
                );
            }
        }
    }

    /// **The spec the reader opens is the spec that ran**, byte for byte.
    ///
    /// The whole of what makes a generated dashboard inspectable rather than
    /// opaque is that the file is a copy of the source the picture was composed
    /// from. A writer that re-rendered the spec — reordered a key, dropped the
    /// comments that say why each tile is the tile it is — would produce a
    /// document that reads plausibly and is not evidence of anything.
    #[test]
    fn the_written_spec_is_the_source_that_composed_the_picture() {
        let data = PathBuf::from("/tmp/bf-written-spec/readings.csv");
        let spec = "meta:\n  title: 'readings.csv'\n# why this tile\nplot: []\n";
        let written = write_spec_file(&data, spec).expect("the scratch write lands");
        assert_eq!(
            std::fs::read_to_string(&written).expect("the file reads back"),
            spec
        );
        assert_eq!(
            written.extension().and_then(|e| e.to_str()),
            Some("yaml"),
            "the editor opens it as a spec, so it has to be named like one: {}",
            written.display()
        );
        assert!(
            written.starts_with(std::env::temp_dir()),
            "a file opened to be looked at must not write beside itself: {}",
            written.display()
        );
        std::fs::remove_file(&written).ok();
    }

    /// **A data file's scratch path is its own**, and it is the same path each
    /// time that file is opened.
    ///
    /// The two halves of one choice, so one test: keying on the whole path is
    /// what gives two files a stem cannot tell apart two specs, and keying on
    /// something stable is what stops re-opening one file leaving a second copy
    /// beside the first. A counter would buy the first and lose the second.
    ///
    /// Neither path exists on disk, which is the point — this is the branch
    /// where canonicalizing fails and the path as given is the key.
    #[test]
    fn a_scratch_path_is_per_data_file_and_stable_across_re_opens() {
        let jan = PathBuf::from("/tmp/bf-scratch-key/jan/readings.csv");
        let feb = PathBuf::from("/tmp/bf-scratch-key/feb/readings.csv");
        assert_ne!(
            spec_scratch_path(&jan),
            spec_scratch_path(&feb),
            "two data files with one name share a generated spec, so the \
             second to be opened overwrites the first"
        );
        assert_eq!(
            spec_scratch_path(&jan),
            spec_scratch_path(&jan),
            "re-opening one data file writes a second copy of its spec instead \
             of rewriting the one it already has"
        );
        assert_eq!(
            spec_scratch_path(&jan).file_name().and_then(|n| n.to_str()),
            Some("readings.yaml"),
            "the editor pane titles itself from the file name, so the name has \
             to stay the data file's own: {}",
            spec_scratch_path(&jan).display()
        );
        assert!(
            spec_scratch_path(&jan).starts_with(spec_scratch_dir()),
            "a generated spec belongs to this process's scratch directory: {}",
            spec_scratch_path(&jan).display()
        );
    }

    /// **Two spellings of one data file are one scratch path.** The key is the
    /// file, not the string the file arrived as.
    ///
    /// A real file, because this is the branch `std::fs::canonicalize`
    /// succeeds on: the detour through `..` is a different string that names
    /// the same file, and a reader who opened it twice should find their spec
    /// where they left it rather than in a second place.
    #[test]
    fn two_spellings_of_one_data_file_are_one_scratch_path() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-scratch-spelling-{}-{nanos}",
            std::process::id()
        ));
        let inner = dir.join("jan");
        std::fs::create_dir_all(&inner).expect("a temp directory for the fixture");
        let direct = inner.join("readings.csv");
        std::fs::write(&direct, "region,reading\nnorth,12\n").expect("the fixture writes");
        let detour = inner.join("..").join("jan").join("readings.csv");

        assert_eq!(
            spec_scratch_path(&direct),
            spec_scratch_path(&detour),
            "one file named two ways got two generated specs: {} and {}",
            direct.display(),
            detour.display()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **Two case spellings of one on-disk data file are one generated spec
    /// file, not two.** The regression this closes: the digest directory was
    /// keyed on the canonicalized path, so it was already shared across
    /// spellings, but the filename was taken from the caller's typed path, so
    /// opening `readings.csv` and later `READINGS.CSV` for the same file wrote
    /// `readings.yaml` beside `READINGS.yaml` in that one directory.
    ///
    /// macOS only — this needs a case-folding filesystem to mean anything.
    /// That holds by default on APFS, which is what `test.yml`'s `macos-15`
    /// runner gives it. In-repo precedent for a filesystem-conditioned test
    /// rather than an unconditional one: `spec_save.rs:399`, `:420`,
    /// `protocol_degrade_channel.rs:28`, `mem.rs:98`/`:103`.
    #[cfg(target_os = "macos")]
    #[test]
    fn two_case_spellings_of_one_data_file_produce_one_generated_spec_file() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-scratch-case-fold-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        let lower = dir.join("readings.csv");
        std::fs::write(&lower, "region,reading\nnorth,12\n").expect("the fixture writes");
        let upper = dir.join("READINGS.CSV");
        assert!(
            std::fs::canonicalize(&upper).is_ok(),
            "this filesystem does not fold case — {} does not resolve",
            upper.display()
        );

        let lower_generated = spec_scratch_path(&lower);
        let upper_generated = spec_scratch_path(&upper);

        assert_eq!(
            lower_generated,
            upper_generated,
            "one on-disk file opened as {} and as {} produced two generated \
             specs, {} and {}, instead of one",
            lower.display(),
            upper.display(),
            lower_generated.display(),
            upper_generated.display()
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

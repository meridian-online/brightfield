//! The headless exports: `export-pdf`, `export-png` and `export-data` run the
//! shipped binary with no window over a Protocol that has run, and write its
//! bound report with charts, tables, guards, and provenance in place, what one
//! chart, dashboard or panel draws, or what it reads.
//!
//! `export-pdf` resolves the bound report with `arc::spec::resolve_report` and
//! renders its referenced charts via [`crate::protocol_panels::load_report_charts`].
//! `export-png` draws a chart, dashboard or panel: a panel from the Parquet
//! snapshot [`crate::protocol_panels::load`] makes, a chart or dashboard
//! through [`crate::protocol_panels::load_report_charts`], as `export-pdf` does.
//! `export-data` finds its file by the same names, and writes each table it
//! reads from the database, a dashboard's including those of the charts it
//! names, through [`export_table_in`]. That and [`export_table`] attach the
//! Protocol's database read-only, copy the requested table out, and detach
//! before returning so the handle is released after each export.

use std::collections::{BTreeSet, HashMap};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use arc::spec::{
    report_path, resolve_report, Error as ArcError, GuardStatus, Manifest, ResolvedBlock,
    ResolvedChart, RunSummary, TableSource, DEFAULT_REPORT_FILENAME, MANIFEST_FILENAME,
};
use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
use brightfield_report::{
    compile_pdf, BoundTable, ChartImage, GuardNotice, Provenance, ProvenanceAsset, ProvenanceStep,
    ReportInput, ReportSegment,
};
use brightfield_spec::layout::Rect;
use sha2::{Digest, Sha256};

use crate::capture::{headless_device, render_export, DEFAULT_SCALE};
use crate::design::Mode;
use crate::protocol_panels::{
    chart_tables, load_in, load_report_charts, parquet_name, protocol_tables, sql_string,
    yaml_paths, OpenProblem, PanelProblem, ProtocolPanels, ReloadCancel, ReportChartSource,
    PANELS_DIR,
};
use crate::sql_ident::quote;

/// One headless export, as the command line asked for it.
#[derive(Clone, Debug, PartialEq)]
pub enum Export {
    /// `export-pdf <dir> [--out PATH] [--allow-failed-guards]`: the Protocol's
    /// bound report (`report.md` or `arcform.yaml`'s `report:`), with inline
    /// bindings, tables, charts, guard callouts, and provenance.
    Pdf {
        /// The Protocol folder, or its `arcform.yaml`.
        dir: PathBuf,
        /// Where to write; `<dir>/report.pdf` when none.
        out: Option<PathBuf>,
        /// Export with a top notice and inline callouts even when a guard failed.
        allow_failed_guards: bool,
    },
    /// `export-png <dir> <panel> [--out PATH] [--scale N] [--theme light|dark]`.
    Png {
        /// The Protocol folder, or its `arcform.yaml`.
        dir: PathBuf,
        /// The chart, dashboard or panel, as `x`, `x.yaml`, or either with
        /// its folder (`charts/`, `dashboards/` or `panels/`) in front.
        panel: String,
        /// Where to write; `<dir>/exports/<name>.png` when none.
        out: Option<PathBuf>,
        /// Device pixels to a logical pixel.
        scale: f32,
        /// The theme the picture is drawn in; light when none is asked for.
        mode: Mode,
    },
    /// `export-data <dir> <panel> [--format csv|parquet|xlsx] [--out PATH]`.
    Data {
        /// The Protocol folder, or its `arcform.yaml`.
        dir: PathBuf,
        /// The chart, dashboard or panel, named as for `export-png`.
        panel: String,
        /// The file format.
        format: DataFormat,
        /// A file for one table, a directory for several; `<dir>/exports/` when none.
        out: Option<PathBuf>,
    },
}

/// The formats `export-data` writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataFormat {
    /// Comma-separated values with a header row.
    Csv,
    /// Parquet.
    Parquet,
    /// An Excel workbook with a header row.
    Xlsx,
}

impl DataFormat {
    /// The file extension for this format, without the leading dot.
    #[must_use]
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Parquet => "parquet",
            Self::Xlsx => "xlsx",
        }
    }

    fn copy_options(self) -> &'static str {
        match self {
            Self::Csv => "FORMAT csv, HEADER",
            Self::Parquet => "FORMAT parquet",
            Self::Xlsx => "FORMAT xlsx, HEADER true",
        }
    }
}

/// The most data rows an Excel worksheet holds: a sheet holds 1,048,576 rows
/// in total and the header takes one of them.
pub const XLSX_MAX_ROWS: u64 = 1_048_575;

/// Whether a table of `rows` data rows fits in one Excel worksheet alongside
/// its header row.
#[must_use]
pub fn fits_a_sheet(rows: u64) -> bool {
    rows <= XLSX_MAX_ROWS
}

/// Whether `name` is one of the export subcommands.
#[must_use]
pub fn is_export_command(name: &str) -> bool {
    matches!(name, "export-pdf" | "export-png" | "export-data")
}

/// Read the arguments after the subcommand `name`.
///
/// # Errors
///
/// A usage message: a missing or extra argument, a flag that is not the
/// subcommand's, or a value that does not parse.
pub fn parse_export(name: &str, args: impl Iterator<Item = String>) -> Result<Export, String> {
    let mut args = args;
    let mut positional: Vec<String> = Vec::new();
    let mut out: Option<PathBuf> = None;
    let mut allow_failed_guards = false;
    let mut scale = DEFAULT_SCALE;
    let mut mode = Mode::Light;
    let mut format = DataFormat::Csv;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => {
                out = Some(PathBuf::from(
                    args.next().ok_or(format!("{name}: --out needs a path"))?,
                ));
            }
            "--allow-failed-guards" if name == "export-pdf" => {
                allow_failed_guards = true;
            }
            "--scale" if name == "export-png" => {
                let v = args
                    .next()
                    .ok_or(format!("{name}: --scale needs a number"))?;
                scale = v
                    .parse::<f32>()
                    .ok()
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .ok_or(format!("{name}: --scale needs a positive number, not {v}"))?;
            }
            "--theme" if name == "export-png" => {
                let v = args
                    .next()
                    .ok_or(format!("{name}: --theme needs light or dark"))?;
                mode = match v.as_str() {
                    "light" => Mode::Light,
                    "dark" => Mode::Dark,
                    _ => return Err(format!("{name}: --theme is light or dark, not {v}")),
                };
            }
            "--format" if name == "export-data" => {
                let v = args
                    .next()
                    .ok_or(format!("{name}: --format needs csv, parquet or xlsx"))?;
                format = match v.as_str() {
                    "csv" => DataFormat::Csv,
                    "parquet" => DataFormat::Parquet,
                    "xlsx" => DataFormat::Xlsx,
                    _ => return Err(format!("{name}: --format is csv, parquet or xlsx, not {v}")),
                };
            }
            flag if flag.starts_with("--") => {
                return Err(format!("{name}: unknown option {flag}"));
            }
            _ => positional.push(a),
        }
    }
    let want = if name == "export-pdf" { 1 } else { 2 };
    let usage = match name {
        "export-pdf" => "export-pdf <protocol> [--out PATH] [--allow-failed-guards]",
        "export-png" => {
            "export-png <protocol> <panel> [--out PATH] [--scale N] [--theme light|dark]"
        }
        _ => "export-data <protocol> <panel> [--format csv|parquet|xlsx] [--out PATH]",
    };
    if positional.len() != want {
        return Err(format!("usage: {usage}"));
    }
    let mut positional = positional.into_iter();
    let dir = PathBuf::from(positional.next().expect("counted above"));
    let panel = positional.next().unwrap_or_default();
    Ok(match name {
        "export-pdf" => Export::Pdf {
            dir,
            out,
            allow_failed_guards,
        },
        "export-png" => Export::Png {
            dir,
            panel,
            out,
            scale,
            mode,
        },
        _ => Export::Data {
            dir,
            panel,
            format,
            out,
        },
    })
}

/// Run the export. Answers the paths written, or one line per problem for
/// stderr.
///
/// # Errors
///
/// The lines to print, one per problem as `<file>: <message>`: the Protocol did
/// not open, the name is unknown or names two files, the file did not draw (for
/// `export-data`, only an unreadable file, a missing table or column, or a
/// chart or dashboard file arc's check refuses stops the export), there is no
/// GPU, or a file could not be written.
pub fn run_export(export: &Export) -> Result<Vec<PathBuf>, Vec<String>> {
    match export {
        Export::Pdf {
            dir,
            out,
            allow_failed_guards,
        } => export_pdf(dir, out.as_deref(), *allow_failed_guards),
        Export::Png {
            dir,
            panel,
            out,
            scale,
            mode,
        } => export_png(dir, panel, out.as_deref(), *scale, *mode),
        Export::Data {
            dir,
            panel,
            format,
            out,
        } => export_data(dir, panel, *format, out.as_deref()),
    }
}

/// Run the export for the command line: each written path on stdout, each
/// problem on stderr. The process's exit code.
#[must_use]
pub fn run_cli(export: &Export) -> i32 {
    match run_export(export) {
        Ok(paths) => {
            for path in paths {
                println!("{}", path.display());
            }
            0
        }
        Err(problems) => {
            for problem in problems {
                eprintln!("{problem}");
            }
            1
        }
    }
}

/// The folders `export-png` and `export-data` read a named file from.
const PICTURE_DIRS: [&str; 3] = [CHARTS_DIR, DASHBOARDS_DIR, PANELS_DIR];

/// The chart, dashboard or panel file `name` names in the Protocol at `dir`,
/// as `charts/x.yaml`, `dashboards/x.yaml` or `panels/x.yaml`. `name` is `x`
/// or `x.yaml`, looked for in all three folders, or either with its folder in
/// front, looked for in that folder only.
///
/// # Errors
///
/// No such file, with the message naming the files there are; or a bare name
/// more than one folder holds, with the message naming each.
pub fn resolve_picture(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let dir = protocol_dir(dir);
    let (folders, wanted): (Vec<&str>, &str) = match name.split_once('/') {
        Some((folder, rest)) if PICTURE_DIRS.contains(&folder) => (vec![folder], rest),
        _ => (PICTURE_DIRS.to_vec(), name),
    };
    let wanted = wanted.strip_suffix(".yaml").unwrap_or(wanted);
    let file = format!("{wanted}.yaml");
    let mut existing: Vec<(&str, String)> = Vec::new();
    for folder in PICTURE_DIRS {
        for path in yaml_paths(&dir, folder) {
            if let Some(n) = path.file_name() {
                existing.push((folder, n.to_string_lossy().into_owned()));
            }
        }
    }
    let found: Vec<PathBuf> = existing
        .iter()
        .filter(|(folder, n)| folders.contains(folder) && *n == file)
        .map(|(folder, n)| Path::new(folder).join(n))
        .collect();
    match found.as_slice() {
        [one] => return Ok(one.clone()),
        [] => {}
        several => {
            let named: Vec<String> = several.iter().map(|p| p.display().to_string()).collect();
            return Err(format!(
                "{name} names more than one file: {}; put its folder in front, as {}",
                named.join(", "),
                several[0].with_extension("").display()
            ));
        }
    }
    let names: Vec<String> = existing
        .iter()
        .map(|(folder, n)| format!("{folder}/{}", n.strip_suffix(".yaml").unwrap_or(n)))
        .collect();
    Err(if names.is_empty() {
        format!(
            "no chart, dashboard or panel named {name}: {} has none",
            dir.display()
        )
    } else {
        format!(
            "no chart, dashboard or panel named {name}; there are {}",
            names.join(", ")
        )
    })
}

/// The Protocol folder `dir` names: itself, or the folder of its `arcform.yaml`.
fn protocol_dir(dir: &Path) -> PathBuf {
    if dir.is_file() && dir.file_name().is_some_and(|n| n == MANIFEST_FILENAME) {
        return dir
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    }
    dir.to_path_buf()
}

/// Open the Protocol, its panels composed in `mode`, and find the tile for
/// the panel at `file` (`panels/x.yaml`), whether or not it drew.
fn find_tile(dir: &Path, file: &Path, mode: Mode) -> Result<(ProtocolPanels, usize), Vec<String>> {
    let panels = load_in(dir, Rect::zero(), mode, &ReloadCancel::default())
        .map_err(|p| vec![p.message()])?;
    let index = panels
        .tiles
        .iter()
        .position(|t| t.file == file)
        .ok_or_else(|| vec![format!("no panel named {}", file.display())])?;
    Ok((panels, index))
}

/// Open the Protocol, its panels composed in `mode`, and find the tile for
/// the panel at `file`; its problems are the export's lines when it did not draw.
fn open_tile(dir: &Path, file: &Path, mode: Mode) -> Result<(ProtocolPanels, usize), Vec<String>> {
    let (panels, index) = find_tile(dir, file, mode)?;
    if let Err(problems) = &panels.tiles[index].outcome {
        return Err(lines(file, problems));
    }
    Ok((panels, index))
}

/// Whether `problem` stops `export-data`: an unreadable panel, or a table or
/// column arc's check reported missing. Drawing problems (an unsupported mark,
/// a composition failure, or a snapshot copy error) do not stop exporting the
/// rows the panel reads from the database, so an agent can inspect them.
fn blocks_data_export(problem: &PanelProblem) -> bool {
    matches!(
        problem,
        PanelProblem::Unreadable(_)
            | PanelProblem::MissingTable { .. }
            | PanelProblem::MissingColumn { .. }
    )
}

fn lines(file: &Path, problems: &[PanelProblem]) -> Vec<String> {
    problems
        .iter()
        .map(|p| format!("{}: {}", file.display(), p.message()))
        .collect()
}

/// Say on stderr, as a problem is said, each thing the panel's load had to say:
/// that its colours repeat, that it sets an option nothing draws, any part of
/// it that did not draw. Warnings, not failures: the export still draws and
/// exits 0, and an agent reading the output learns what the picture leaves out.
///
/// The lines are the panel tile's notes ([`LoadDiagnostics::notes`]), so the
/// window and the exports say the same about a panel.
///
/// [`LoadDiagnostics::notes`]: brightfield_conformance::LoadDiagnostics::notes
fn warn_diagnostics(file: &Path, composed: &crate::pipeline::Composed) {
    for note in composed.diagnostics.notes() {
        eprintln!("{}: {note}", file.display());
    }
}

/// The problem when headless export cannot draw: a locked Mac screen (reported
/// directly, not as a missing GPU) or no GPU device (`require_gpu_distinguishes_locked_screen_from_missing_gpu`).
fn require_gpu() -> Result<(), Vec<String>> {
    require_gpu_with(
        || brightfield_render::screen_lock::check_unlocked_allowing_sandbox("headless export"),
        || headless_device().map(|_| ()),
    )
}

fn require_gpu_with(
    check_screen: impl FnOnce() -> Result<(), String>,
    check_device: impl FnOnce() -> Result<(), String>,
) -> Result<(), Vec<String>> {
    check_screen().map_err(|e| vec![e])?;
    check_device().map_err(|e| vec![no_gpu_message(&e)])
}

fn no_gpu_message(cause: &str) -> String {
    format!("no GPU is available; headless export draws with the GPU and needs one ({cause})")
}

fn panel_stem(file: &Path) -> String {
    file.file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

fn write_problem(path: &Path, e: &dyn std::fmt::Display) -> Vec<String> {
    vec![format!("could not write {}: {e}", path.display())]
}

fn make_parent(path: &Path) -> Result<(), Vec<String>> {
    match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => std::fs::create_dir_all(parent).map_err(|e| write_problem(parent, &e)),
        None => Ok(()),
    }
}

/// The Protocol's database, which its first run makes.
fn ran_db(dir: &Path) -> Result<PathBuf, Vec<String>> {
    let db = arc::spec::protocol_db_path(dir).map_err(|e| vec![e.to_string()])?;
    if db.is_file() {
        Ok(db)
    } else {
        Err(vec![OpenProblem::NotRun {
            dir: dir.to_path_buf(),
        }
        .message()])
    }
}

/// `file`'s parts joined with `/`, since `validate_report_chart_rel` refuses a
/// backslash in a chart path.
fn slashed(file: &Path) -> String {
    let parts: Vec<String> = file
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

/// Compose the chart or dashboard at `file` (`charts/x.yaml` or
/// `dashboards/x.yaml`) in `mode` from the Protocol's database, as `export-pdf` composes
/// the charts a report names: arc's check of that one file first, then the
/// tables it reads, with a dashboard's `chart:` entries read from `charts/`.
fn compose_chart(
    dir: &Path,
    file: &Path,
    mode: Mode,
) -> Result<crate::pipeline::Composed, Vec<String>> {
    let db = ran_db(dir)?;
    let mut tiles = load_report_charts(
        dir,
        &[slashed(file)],
        ReportChartSource::Database(&db),
        Rect::zero(),
        mode,
        false,
    )?;
    Ok(tiles.remove(0).composed)
}

fn export_png(
    dir: &Path,
    panel: &str,
    out: Option<&Path>,
    scale: f32,
    mode: Mode,
) -> Result<Vec<PathBuf>, Vec<String>> {
    let dir = protocol_dir(dir);
    if !dir.join(MANIFEST_FILENAME).is_file() {
        return Err(vec![OpenProblem::NotAProtocol(dir).message()]);
    }
    let file = resolve_picture(&dir, panel).map_err(|m| vec![m])?;
    let composed = if file.starts_with(PANELS_DIR) {
        let (mut panels, index) = open_tile(&dir, &file, mode)?;
        let Ok(composed) = panels.tiles.remove(index).outcome else {
            unreachable!("open_tile answers a tile that drew");
        };
        composed
    } else {
        compose_chart(&dir, &file, mode)?
    };
    require_gpu()?;
    let path = out.map_or_else(
        || {
            dir.join("exports")
                .join(format!("{}.png", panel_stem(&file)))
        },
        Path::to_path_buf,
    );
    warn_diagnostics(&file, &composed);
    let image = render_export(&composed, scale).map_err(|e| vec![e])?;
    make_parent(&path)?;
    image.save(&path).map_err(|e| write_problem(&path, &e))?;
    Ok(vec![path])
}

/// The catalog name [`export_table`] attaches a Protocol's database under while
/// copying one table out.
const EXPORT_ATTACHED: &str = "__export";

/// The SQL that makes DuckDB's `excel` extension ready for `extensions`:
/// `INSTALL` and `LOAD` in the full edition, and an empty string in the
/// managed one where `excel` is compiled in
/// (`excel_load_sql_installs_only_when_installable`).
fn excel_load_sql(extensions: brightfield_engine::Extensions) -> &'static str {
    if extensions.installs() {
        "INSTALL excel; LOAD excel;"
    } else {
        ""
    }
}

/// Export `table` from the DuckDB database at `db` into `out` in `format`,
/// returning `out` on success.
///
/// Opens an in-memory DuckDB, attaches `db` read-only, copies `table` out, and
/// detaches before returning. For [`DataFormat::Xlsx`], checks the row count
/// against [`XLSX_MAX_ROWS`] before loading the `excel` extension or touching
/// `out` (`export_table_refuses_a_table_over_the_sheet_limit`).
///
/// Omits Brightfield's internal staging lineage columns from non-quarantine
/// tables when at least one other column remains. Use [`export_table_in`] when
/// a Protocol directory is available so declared raw load tables retain their
/// lineage columns.
///
/// # Errors
///
/// Returns a plain message when `db` cannot be attached, `table` is missing,
/// an Excel export exceeds [`XLSX_MAX_ROWS`], the `excel` extension cannot be
/// loaded, the parent directory cannot be created, or DuckDB fails to write
/// `out`.
pub fn export_table(
    db: &Path,
    table: &str,
    format: DataFormat,
    out: &Path,
) -> Result<PathBuf, String> {
    export_table_with_raw_tables(db, table, format, out, &BTreeSet::new())
}

/// As [`export_table`], reading declared raw load tables from the Protocol in
/// `dir` (`protocol_panels::raw_load_tables`) so both declared raw load tables
/// and `*__failed` quarantine tables retain their internal lineage columns.
///
/// # Errors
///
/// As [`export_table`].
pub fn export_table_in(
    dir: &Path,
    db: &Path,
    table: &str,
    format: DataFormat,
    out: &Path,
) -> Result<PathBuf, String> {
    let raw_tables = crate::protocol_panels::raw_load_tables(dir);
    export_table_with_raw_tables(db, table, format, out, &raw_tables)
}

/// An in-memory DuckDB with the database at `db` attached read-only as
/// [`EXPORT_ATTACHED`].
fn attach_for_export(db: &Path) -> Result<duckdb::Connection, String> {
    let conn =
        duckdb::Connection::open_in_memory().map_err(|e| format!("could not start DuckDB: {e}"))?;
    conn.execute_batch(&format!(
        "ATTACH {} AS {} (READ_ONLY)",
        sql_string(&db.to_string_lossy()),
        quote(EXPORT_ATTACHED),
    ))
    .map_err(|e| format!("could not open {}: {e}", db.display()))?;
    Ok(conn)
}

/// Check that the database at `db` holds each of `tables`, so an export of
/// several writes none when one is missing. arc's check looks at the tables
/// marks read and not at those a `data:` query names
/// (`data_of_a_query_over_a_missing_table_writes_nothing`).
///
/// # Errors
///
/// One line for each table that is missing, or the one line saying why the
/// database could not be read.
fn all_tables_present(db: &Path, tables: &[String]) -> Result<(), Vec<String>> {
    let conn = attach_for_export(db).map_err(|e| vec![e])?;
    let missing: Vec<String> = tables
        .iter()
        .filter_map(|table| resolve_attached_table(&conn, db, table).err())
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing)
    }
}

fn export_table_with_raw_tables(
    db: &Path,
    table: &str,
    format: DataFormat,
    out: &Path,
    raw_tables: &BTreeSet<String>,
) -> Result<PathBuf, String> {
    let conn = attach_for_export(db)?;
    let result = copy_attached_table(&conn, db, table, format, out, raw_tables);
    let detach = conn.execute_batch(&format!("DETACH {}", quote(EXPORT_ATTACHED)));
    let path = result?;
    detach.map_err(|e| format!("could not close {}: {e}", db.display()))?;
    Ok(path)
}

fn copy_attached_table(
    conn: &duckdb::Connection,
    db: &Path,
    table: &str,
    format: DataFormat,
    out: &Path,
    raw_tables: &BTreeSet<String>,
) -> Result<PathBuf, String> {
    let (schema, name) = resolve_attached_table(conn, db, table)?;
    let qualified = format!(
        "{}.{}.{}",
        quote(EXPORT_ATTACHED),
        quote(&schema),
        quote(&name),
    );
    if format == DataFormat::Xlsx {
        let rows: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {qualified}"), [], |r| {
                r.get(0)
            })
            .map_err(|e| format!("could not count the rows of {}: {e}", quote(table)))?;
        let rows = u64::try_from(rows).unwrap_or(0);
        if !fits_a_sheet(rows) {
            return Err(format!(
                "{table} has {} rows, more than an Excel sheet holds; save it as CSV.",
                crate::column_header::thousands(rows)
            ));
        }
        let load_sql = excel_load_sql(brightfield_engine::Extensions::linked());
        if !load_sql.is_empty() {
            conn.execute_batch(load_sql)
                .map_err(|e| format!("could not load DuckDB's excel extension: {e}"))?;
        }
    }
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not write {}: {e}", parent.display()))?;
    }
    let select =
        crate::protocol_panels::select_without_lineage(conn, &qualified, &name, raw_tables);
    let existed = out.exists();
    if let Err(e) = conn.execute_batch(&format!(
        "COPY ({select}) TO {} ({})",
        sql_string(&out.to_string_lossy()),
        format.copy_options(),
    )) {
        if !existed {
            let _ = std::fs::remove_file(out);
        }
        return Err(format!("could not write the rows of {}: {e}", quote(table)));
    }
    Ok(out.to_path_buf())
}

/// Resolve `table` in the attached database, matching `protocol_panels`:
/// `schema.table` case-insensitively, or a bare name preferring `main` then
/// the first schema holding it.
fn resolve_attached_table(
    conn: &duckdb::Connection,
    db: &Path,
    table: &str,
) -> Result<(String, String), String> {
    let mut stmt = conn
        .prepare(
            "SELECT table_schema, table_name FROM information_schema.tables \
             WHERE table_catalog = ? ORDER BY table_schema, table_name",
        )
        .map_err(|e| format!("could not list tables in {}: {e}", db.display()))?;
    let present: Vec<(String, String)> = stmt
        .query_map([EXPORT_ATTACHED], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| format!("could not list tables in {}: {e}", db.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("could not list tables in {}: {e}", db.display()))?;
    let lowered = table.to_lowercase();
    let exact_bare = || {
        present
            .iter()
            .find(|(s, t)| s == "main" && t.to_lowercase() == lowered)
            .or_else(|| present.iter().find(|(_, t)| t.to_lowercase() == lowered))
    };
    let found = match lowered.split_once('.') {
        Some((schema, name)) => present
            .iter()
            .find(|(s, t)| s.to_lowercase() == schema && t.to_lowercase() == name)
            .or_else(exact_bare),
        None => exact_bare(),
    };
    found
        .cloned()
        .ok_or_else(|| format!("table {} was not found in {}", quote(table), db.display()))
}

/// The tables the panel at `file` reads from the database, unless a problem
/// [`blocks_data_export`] names stops the export.
fn panel_tables(dir: &Path, file: &Path) -> Result<Vec<String>, Vec<String>> {
    let (panels, index) = find_tile(dir, file, Mode::Light)?;
    let tile = &panels.tiles[index];
    if let Err(problems) = &tile.outcome {
        let blocking: Vec<PanelProblem> = problems
            .iter()
            .filter(|p| blocks_data_export(p))
            .cloned()
            .collect();
        if !blocking.is_empty() {
            return Err(lines(file, &blocking));
        }
    }
    Ok(protocol_tables(&tile.source))
}

fn export_data(
    dir: &Path,
    panel: &str,
    format: DataFormat,
    out: Option<&Path>,
) -> Result<Vec<PathBuf>, Vec<String>> {
    let dir = protocol_dir(dir);
    if !dir.join(MANIFEST_FILENAME).is_file() {
        return Err(vec![OpenProblem::NotAProtocol(dir).message()]);
    }
    let file = resolve_picture(&dir, panel).map_err(|m| vec![m])?;
    let db = ran_db(&dir)?;
    let read = if file.starts_with(PANELS_DIR) {
        panel_tables(&dir, &file)?
    } else {
        chart_tables(&dir, &db, &slashed(&file))?
    };
    let mut seen = BTreeSet::new();
    let tables: Vec<String> = read
        .into_iter()
        .filter(|t| seen.insert(t.to_lowercase()))
        .collect();
    if tables.is_empty() {
        return Err(vec![format!(
            "{}: the file reads no table from the database, so there are no rows to export",
            file.display()
        )]);
    }
    let into_dir = match out {
        Some(out) => tables.len() > 1 || names_a_directory(out),
        None => true,
    };
    if tables.len() > 1 && out.is_some_and(|o| o.exists() && !o.is_dir()) {
        return Err(vec![format!(
            "{}: the file reads {} tables ({}); --out must be a directory",
            file.display(),
            tables.len(),
            tables.join(", ")
        )]);
    }
    all_tables_present(&db, &tables).map_err(|missing| {
        missing
            .iter()
            .map(|m| format!("{}: {m}", file.display()))
            .collect::<Vec<_>>()
    })?;
    let folder = out.map_or_else(|| dir.join("exports"), Path::to_path_buf);
    let mut written = Vec::new();
    for table in &tables {
        let path = if into_dir {
            folder.join(format!(
                "{}.{}",
                parquet_name(table).trim_end_matches(".parquet"),
                format.extension()
            ))
        } else {
            folder.clone()
        };
        export_table_in(&dir, &db, table, format, &path)
            .map_err(|e| vec![format!("{}: {e}", file.display())])?;
        written.push(path);
    }
    Ok(written)
}

/// Whether `--out` names a folder to write into: one that is there, or a path
/// written with a trailing separator (`rows/`), which names a folder whether
/// or not it exists yet.
fn names_a_directory(out: &Path) -> bool {
    let text = out.as_os_str().to_string_lossy();
    out.is_dir() || text.ends_with('/') || text.ends_with(std::path::MAIN_SEPARATOR)
}

/// The name of the read-me a Protocol's folder may hold.
const README_FILE: &str = "README.md";

/// Run summary filename written under `.results/` for confined/offline report preview.
const RUN_SUMMARY_FILE: &str = "run-summary.json";

/// Device pixels to a logical pixel for a chart in the PDF: a 760-pixel-wide
/// panel set to the text width is then drawn at about 340 dots to the inch.
const PDF_CHART_SCALE: f32 = 3.0;

/// Owned inputs passed to [`brightfield_report::ReportInput`] when rendering or
/// previewing a bound report.
#[derive(Clone, Debug)]
pub struct OwnedReportInput {
    /// Ordered resolved report segments.
    pub segments: Vec<ReportSegment>,
    /// Rendered pictures for each referenced chart.
    pub charts: Vec<ChartImage>,
    /// Optional top-of-page-1 notice banner.
    pub banner: Option<String>,
    /// Heading the report opens with, and the PDF's document title.
    pub title: Option<String>,
    /// Line set small under the opening heading.
    pub subtitle: Option<String>,
    /// Optional run provenance appendix (`How this was derived` and `Run`).
    pub provenance: Option<Provenance>,
}

/// A resolved bound report ready to compile to PDF or rasterise to preview pages.
#[derive(Clone, Debug)]
pub struct PreparedReport {
    /// Owned report inputs borrowed by [`Self::input`].
    pub input_owned: OwnedReportInput,
    /// Failed or unrun narrative guard checks surfaced in the report.
    pub failed_guards: Vec<GuardNotice>,
    /// Resolved path to the report Markdown file on disk.
    pub report_file: PathBuf,
}

/// Classified failure when preparing a Protocol's bound report for preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportLoadProblem {
    /// The Protocol has not run yet, its latest run failed, or a manifest/SQL step changed after its latest run.
    NeedsRun { heading: String, detail: String },
    /// Parsing, binding resolution, missing-report, chart loading/rendering, GPU, or IO error.
    Error(Vec<String>),
}

impl ReportLoadProblem {
    /// Flatten this problem into plain lines for CLI/error display.
    #[must_use]
    pub fn into_errors(self) -> Vec<String> {
        match self {
            Self::NeedsRun { detail, .. } => vec![detail],
            Self::Error(lines) => lines,
        }
    }
}

/// Cache key for rendered chart PNG bytes in [`ReportChartCache`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReportChartCacheKey {
    /// Canonical or workspace Protocol folder owning the chart.
    pub dir: PathBuf,
    /// Relative chart/dashboard/panel path referenced by the report.
    pub path: String,
    /// SHA-256 over the chart YAML and any resolved child charts under `charts/`.
    pub chart_hash: [u8; 32],
    /// Run identifier (or provenance run ID) the chart was rendered against.
    pub run_id: String,
    /// Whether the report was resolved in confined results mode.
    pub confined: bool,
}

/// Reusable cache of rendered report chart PNGs across preview renders.
#[derive(Clone, Debug, Default)]
pub struct ReportChartCache {
    epoch: u64,
    entries: HashMap<ReportChartCacheKey, ChartImage>,
    /// Number of cached chart reuses served without GPU re-capture.
    pub hits: usize,
    /// Number of chart captures executed on the GPU.
    pub captures: usize,
}

impl ReportChartCache {
    /// Clear all cached entries and counters, bumping the cache epoch so in-flight captures
    /// started before the clear are not re-inserted afterwards.
    pub fn clear(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.entries.clear();
        self.hits = 0;
        self.captures = 0;
    }

    fn record_captures(
        &mut self,
        snapshot_epoch: u64,
        captured: Vec<(ReportChartCacheKey, ChartImage)>,
    ) {
        if self.epoch == snapshot_epoch {
            self.captures += captured.len();
            for (key, chart) in captured {
                self.entries.insert(key, chart);
            }
        }
    }
}

impl PreparedReport {
    /// The input `brightfield-report` sets.
    #[must_use]
    pub fn input(&self) -> ReportInput<'_> {
        ReportInput {
            segments: &self.input_owned.segments,
            charts: &self.input_owned.charts,
            banner: self.input_owned.banner.as_deref(),
            title: self.input_owned.title.as_deref(),
            subtitle: self.input_owned.subtitle.as_deref(),
            provenance: self.input_owned.provenance.as_ref(),
        }
    }
}

/// The name the report opens with: the first heading of the Protocol's
/// `README.md` when it has one, else the name its manifest gives it.
fn protocol_title(dir: &Path, name: &str) -> String {
    let readme_path = dir.join(README_FILE);
    let readme = match (dir.canonicalize(), readme_path.canonicalize()) {
        (Ok(canon_dir), Ok(canon_readme))
            if canon_readme.starts_with(&canon_dir) && canon_readme.is_file() =>
        {
            std::fs::read_to_string(&canon_readme).unwrap_or_default()
        }
        _ => String::new(),
    };
    let mut fenced = false;
    for line in readme.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let heading = trimmed[hashes..].trim().trim_end_matches('#').trim();
            if !heading.is_empty() {
                return heading.to_string();
            }
        }
    }
    name.to_string()
}

/// `2026-10-16T21:15:10Z` as `16 October 2026`; `None` when the text does not
/// start with a date, as arc's `not recorded` does not.
fn run_date(finished: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let date = finished.get(..10).unwrap_or(finished);
    let parts: Vec<&str> = date.split('-').collect();
    match parts.as_slice() {
        [year, month, day] if year.len() == 4 => {
            let month = month
                .parse::<usize>()
                .ok()
                .and_then(|m| MONTHS.get(m.checked_sub(1)?));
            let day = day.parse::<u32>().ok().filter(|d| (1..=31).contains(d));
            year.parse::<u32>().ok()?;
            Some(format!("{} {} {year}", day?, month?))
        }
        _ => None,
    }
}

fn read_confined_results(dir: &Path) -> Result<(PathBuf, RunSummary), ReportLoadProblem> {
    let canon_dir = dir.canonicalize().map_err(|e| {
        ReportLoadProblem::Error(vec![format!("could not read {}: {e}", dir.display())])
    })?;
    let results_raw = dir.join(crate::share_protocol::RESULTS_DIR);
    let canon_results = results_raw
        .canonicalize()
        .map_err(|_| ReportLoadProblem::NeedsRun {
            heading: "Protocol results are missing".to_string(),
            detail: format!(
                "the Protocol at {} has not run yet (no {} directory with shipped results)",
                dir.display(),
                crate::share_protocol::RESULTS_DIR
            ),
        })?;
    if !canon_results.starts_with(&canon_dir) || !canon_results.is_dir() {
        return Err(ReportLoadProblem::Error(vec![format!(
            "{} resolves outside the Protocol folder",
            results_raw.display()
        )]));
    }
    let summary_raw = canon_results.join(RUN_SUMMARY_FILE);
    let canon_summary = summary_raw
        .canonicalize()
        .map_err(|_| ReportLoadProblem::NeedsRun {
            heading: "Protocol run summary is missing".to_string(),
            detail: format!(
                "the Protocol at {} has no {}/{} run summary",
                dir.display(),
                crate::share_protocol::RESULTS_DIR,
                RUN_SUMMARY_FILE
            ),
        })?;
    if !canon_summary.starts_with(&canon_dir) || !canon_summary.is_file() {
        return Err(ReportLoadProblem::Error(vec![format!(
            "{} resolves outside the Protocol folder",
            summary_raw.display()
        )]));
    }
    let text = std::fs::read_to_string(&canon_summary).map_err(|e| {
        ReportLoadProblem::Error(vec![format!(
            "could not read {}: {e}",
            canon_summary.display()
        )])
    })?;
    let summary: RunSummary = serde_json::from_str(&text).map_err(|e| {
        ReportLoadProblem::Error(vec![format!(
            "{} is unreadable: {e}",
            canon_summary.display()
        )])
    })?;
    Ok((canon_results, summary))
}

fn guard_risk(manifest: &Manifest, name: &str) -> String {
    manifest
        .leaves()
        .into_iter()
        .find(|step| step.name == name && step.check.is_some())
        .and_then(|step| step.risk.as_deref())
        .map(str::trim)
        .unwrap_or_default()
        .to_string()
}

fn guard_notice_from_status(status: &GuardStatus, manifest: &Manifest) -> Option<GuardNotice> {
    match status {
        GuardStatus::Passed => None,
        GuardStatus::Failed {
            name,
            risk,
            rows_returned,
        } => Some(GuardNotice {
            name: name.clone(),
            risk: risk.clone(),
            rows_returned: Some(*rows_returned),
            not_run: false,
        }),
        GuardStatus::NotRun { name } => Some(GuardNotice {
            name: name.clone(),
            risk: guard_risk(manifest, name),
            rows_returned: None,
            not_run: true,
        }),
    }
}

fn convert_block(block: &ResolvedBlock, manifest: &Manifest) -> ReportSegment {
    match block {
        ResolvedBlock::Markdown(md) => ReportSegment::Markdown(md.clone()),
        ResolvedBlock::Table(table) => ReportSegment::Table(BoundTable {
            name: table.name.clone(),
            columns: table.columns.clone(),
            numeric_columns: table.numeric_columns.clone(),
            rows: table.rows.clone(),
            total_rows: table.total_rows,
            truncated: table.truncated,
        }),
        ResolvedBlock::Chart(chart) => ReportSegment::Chart {
            path: chart.path.clone(),
            caption: chart.caption.clone(),
        },
        ResolvedBlock::Guarded { statuses, children } => ReportSegment::Guarded {
            failed: statuses
                .iter()
                .filter_map(|status| guard_notice_from_status(status, manifest))
                .collect(),
            children: children
                .iter()
                .map(|child| convert_block(child, manifest))
                .collect(),
        },
    }
}

fn convert_provenance(summary: &RunSummary) -> Provenance {
    Provenance {
        run_id: summary.run_id.clone(),
        finished: summary.finished_at.clone(),
        outcome: summary.outcome.clone(),
        steps: summary
            .steps
            .iter()
            .map(|step| ProvenanceStep {
                name: step.name.clone(),
                description: step.description.clone(),
                state: step.state.clone(),
                made: step.made.clone(),
            })
            .collect(),
        assets: summary
            .assets
            .iter()
            .map(|asset| ProvenanceAsset {
                id: if asset.kind.is_empty() {
                    asset.name.clone()
                } else {
                    format!("{}:{}", asset.kind, asset.name)
                },
                hash: asset.content_hash.clone(),
            })
            .collect(),
    }
}

fn error_lines(err: &dyn std::fmt::Display) -> Vec<String> {
    let lines: Vec<String> = err
        .to_string()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect();
    if lines.is_empty() {
        vec![err.to_string()]
    } else {
        lines
    }
}

/// Human-readable status for a failed or unrun guard (`1 row`, `N rows`, or `not run`).
#[must_use]
pub fn guard_status_text(guard: &GuardNotice) -> String {
    if guard.not_run {
        "not run".to_string()
    } else if let Some(rows) = guard.rows_returned {
        if rows == 1 {
            "1 row".to_string()
        } else {
            format!("{} rows", crate::column_header::thousands(rows))
        }
    } else {
        "failed".to_string()
    }
}

fn guard_detail(guard: &GuardNotice) -> String {
    guard_status_text(guard)
}

fn failed_guard_errors(guards: &[GuardNotice]) -> Vec<String> {
    guards
        .iter()
        .map(|guard| {
            let risk = guard.risk.trim();
            if guard.not_run {
                let risk_suffix = if risk.is_empty() {
                    String::new()
                } else {
                    format!(": {risk}")
                };
                format!(
                    "premise check '{}' did not run{risk_suffix}; pass --allow-failed-guards to export anyway",
                    guard.name
                )
            } else {
                let detail = guard_detail(guard);
                let risk_suffix = if risk.is_empty() {
                    String::new()
                } else {
                    format!("; risk: {risk}")
                };
                format!(
                    "premise check '{}' failed ({detail}{risk_suffix}); pass --allow-failed-guards to export anyway",
                    guard.name
                )
            }
        })
        .collect()
}

fn failed_guards_banner(guards: &[GuardNotice]) -> String {
    let heading = if guards.len() == 1 {
        "Exported with 1 failed premise check (--allow-failed-guards):".to_string()
    } else {
        format!(
            "Exported with {} failed premise checks (--allow-failed-guards):",
            guards.len()
        )
    };
    let mut lines = vec![heading];
    for guard in guards {
        let detail = guard_detail(guard);
        let risk = guard.risk.trim();
        if risk.is_empty() {
            lines.push(format!("- {} ({detail})", guard.name));
        } else {
            lines.push(format!("- {} ({detail}): {risk}", guard.name));
        }
    }
    lines.join("\n")
}

fn classify_arc_error(err: &ArcError) -> ReportLoadProblem {
    match err {
        ArcError::ReportRunNotGreen { outcome, .. } => ReportLoadProblem::NeedsRun {
            heading: format!("Latest run did not succeed ({outcome})"),
            detail: err.to_string(),
        },
        ArcError::ReportStale { .. } => ReportLoadProblem::NeedsRun {
            heading: "Protocol changed after its last run".to_string(),
            detail: err.to_string(),
        },
        ArcError::Io(io_err)
            if io_err.kind() == std::io::ErrorKind::InvalidInput
                && io_err.to_string().contains("has not run") =>
        {
            ReportLoadProblem::NeedsRun {
                heading: "Protocol has not run yet".to_string(),
                detail: err.to_string(),
            }
        }
        _ => ReportLoadProblem::Error(error_lines(err)),
    }
}

fn report_chart_content_hash(dir: &Path, rel_str: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(rel_str.as_bytes());
    let full = dir.join(rel_str);
    if let Ok(bytes) = std::fs::read(&full) {
        hasher.update([0]);
        hasher.update(&bytes);
        if let Ok(raw) = std::str::from_utf8(&bytes) {
            if let Ok(resolved) = crate::dashboard_file::resolve(raw, &dir.join(CHARTS_DIR)) {
                hasher.update([1]);
                hasher.update(resolved.text.as_bytes());
            }
        }
    }
    hasher.finalize().into()
}

/// Resolve the bound report of the Protocol at `dir` and draw each chart it
/// embeds, returning a structured [`ReportLoadProblem`] so UI callers can distinguish
/// unrun/failed/stale Protocols from syntax or binding errors.
///
/// # Errors
///
/// [`ReportLoadProblem::NeedsRun`] when the Protocol has not run, its latest run
/// failed or was partial, or a SQL step/manifest changed after its latest run;
/// [`ReportLoadProblem::Error`] on missing/invalid report, unresolved bindings,
/// chart errors, GPU unavailability, or IO failures.
pub fn prepare_report_classified(
    dir: &Path,
    confined: bool,
    chart_cache: Option<&Mutex<ReportChartCache>>,
) -> Result<PreparedReport, ReportLoadProblem> {
    prepare_report_inner(dir, confined, false, chart_cache)
}

/// Resolve the bound report of the Protocol at `dir` and draw each chart it
/// embeds.
///
/// When `confined` is `true` (or when no `.duckdb` exists and
/// `.results/run-summary.json` is present), reads only from `.results/` Parquet
/// snapshots and `.results/run-summary.json`, never opening the Protocol's
/// `.duckdb` database. Otherwise reads the Protocol's latest green run and
/// DuckDB database.
///
/// What a chart's load had to say is printed to stderr and the chart still
/// drawn; a chart whose colours repeat has that note set under its caption.
///
/// # Errors
///
/// One line per problem: no configured report file, the Protocol has not run,
/// the latest run did not succeed or a SQL step was edited after it ran,
/// unresolved bindings, a missing/broken chart, or no GPU when charts exist.
pub fn prepare_report(dir: &Path, confined: bool) -> Result<PreparedReport, Vec<String>> {
    prepare_report_inner(dir, confined, false, None).map_err(ReportLoadProblem::into_errors)
}

fn prepare_report_inner(
    dir: &Path,
    confined: bool,
    refuse_failed_guards: bool,
    chart_cache: Option<&Mutex<ReportChartCache>>,
) -> Result<PreparedReport, ReportLoadProblem> {
    let dir = protocol_dir(dir);
    let rel = match report_path(&dir) {
        Ok(Some(rel)) => rel,
        Ok(None) => {
            return Err(ReportLoadProblem::Error(vec![format!(
                "no {DEFAULT_REPORT_FILENAME} in {}; write one with arc report write",
                dir.display()
            )]));
        }
        Err(e) => return Err(classify_arc_error(&e)),
    };
    let report_file = dir.join(&rel);
    let manifest = Manifest::load(&dir).map_err(|e| classify_arc_error(&e))?;

    enum SelectedSource {
        Database(PathBuf),
        ParquetResults(PathBuf, RunSummary),
    }

    let selected = if confined {
        let (results_dir, summary) = read_confined_results(&dir)?;
        SelectedSource::ParquetResults(results_dir, summary)
    } else {
        let db_path = arc::spec::protocol_db_path(&dir).map_err(|e| classify_arc_error(&e))?;
        if db_path.is_file() {
            SelectedSource::Database(db_path)
        } else if dir
            .join(crate::share_protocol::RESULTS_DIR)
            .join(RUN_SUMMARY_FILE)
            .is_file()
        {
            let (results_dir, summary) = read_confined_results(&dir)?;
            SelectedSource::ParquetResults(results_dir, summary)
        } else {
            return Err(ReportLoadProblem::NeedsRun {
                heading: "Protocol has not run yet".to_string(),
                detail: OpenProblem::NotRun { dir }.message(),
            });
        }
    };

    // Hold one contiguous read guard across `resolve_report` and `load_report_charts` whenever
    // reading the Protocol's DuckDB database so `Run::begin` waits until DuckDB reads finish.
    let db_read_guard = matches!(selected, SelectedSource::Database(_))
        .then(|| crate::protocol_panels::DbReadGuard::enter(&dir));

    let resolved = match &selected {
        SelectedSource::Database(db) => {
            let source = TableSource::Database(db.clone());
            resolve_report(&dir, &source).map_err(|e| classify_arc_error(&e))?
        }
        SelectedSource::ParquetResults(results_dir, summary) => {
            let source = TableSource::ParquetResults {
                results_dir: results_dir.clone(),
                summary: summary.clone(),
            };
            resolve_report(&dir, &source).map_err(|e| classify_arc_error(&e))?
        }
    };

    let failed_guards: Vec<GuardNotice> = resolved
        .failed_guards
        .iter()
        .filter_map(|status| guard_notice_from_status(status, &manifest))
        .collect();
    if refuse_failed_guards && !failed_guards.is_empty() {
        return Err(ReportLoadProblem::Error(failed_guard_errors(
            &failed_guards,
        )));
    }

    let mut charts: Vec<ChartImage> = Vec::new();
    if !resolved.charts.is_empty() {
        let mut slots: Vec<Option<ChartImage>> = vec![None; resolved.charts.len()];
        let keyed: Vec<(usize, &ResolvedChart, ReportChartCacheKey)> = resolved
            .charts
            .iter()
            .enumerate()
            .map(|(idx, meta)| {
                let key = ReportChartCacheKey {
                    dir: dir.clone(),
                    path: meta.path.clone(),
                    chart_hash: report_chart_content_hash(&dir, &meta.path),
                    run_id: resolved.provenance.run_id.clone(),
                    confined,
                };
                (idx, meta, key)
            })
            .collect();

        // Snapshot hits under a brief lock; keep the mutex unlocked during DuckDB & GPU work.
        let mut snapshot_epoch = 0;
        let mut misses: Vec<(usize, &ResolvedChart, ReportChartCacheKey)> = Vec::new();
        if let Some(cache_lock) = chart_cache {
            let mut cache = cache_lock.lock().unwrap_or_else(PoisonError::into_inner);
            snapshot_epoch = cache.epoch;
            for (idx, meta, key) in keyed {
                if let Some(cached) = cache.entries.get(&key) {
                    let mut reused = cached.clone();
                    reused.title.clone_from(&meta.caption);
                    slots[idx] = Some(reused);
                    cache.hits += 1;
                } else {
                    misses.push((idx, meta, key));
                }
            }
        } else {
            misses = keyed;
        }

        if !misses.is_empty() {
            let chart_paths: Vec<String> = misses.iter().map(|(_, m, _)| m.path.clone()).collect();
            let chart_source = match &selected {
                SelectedSource::Database(db) => ReportChartSource::Database(db),
                SelectedSource::ParquetResults(results_dir, _) => {
                    ReportChartSource::ParquetResults(results_dir)
                }
            };
            let tiles = load_report_charts(
                &dir,
                &chart_paths,
                chart_source,
                Rect::zero(),
                Mode::Light,
                true,
            )
            .map_err(ReportLoadProblem::Error)?;
            drop(db_read_guard);
            require_gpu().map_err(ReportLoadProblem::Error)?;

            let mut captured = Vec::with_capacity(misses.len());
            for ((idx, meta, key), tile) in misses.into_iter().zip(tiles) {
                let file = Path::new(&tile.path);
                warn_diagnostics(file, &tile.composed);
                let note = tile
                    .composed
                    .diagnostics
                    .colours_repeat()
                    .map(str::to_string);
                let image = render_export(&tile.composed, PDF_CHART_SCALE)
                    .map_err(|e| ReportLoadProblem::Error(vec![format!("{}: {e}", tile.path)]))?;
                let mut png = Vec::new();
                image
                    .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                    .map_err(|e| {
                        ReportLoadProblem::Error(vec![format!(
                            "{}: the chart could not be encoded: {e}",
                            tile.path
                        )])
                    })?;
                let chart = ChartImage {
                    path: tile.path,
                    title: meta.caption.clone(),
                    png,
                    width_px: image.width(),
                    height_px: image.height(),
                    note,
                };
                slots[idx] = Some(chart.clone());
                captured.push((key, chart));
            }
            if let Some(cache_lock) = chart_cache {
                let mut cache = cache_lock.lock().unwrap_or_else(PoisonError::into_inner);
                cache.record_captures(snapshot_epoch, captured);
            }
        } else {
            drop(db_read_guard);
        }
        charts = slots
            .into_iter()
            .map(|c| c.expect("every chart slot is filled"))
            .collect();
    } else {
        drop(db_read_guard);
    }

    let title = resolved
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| protocol_title(&dir, &manifest.name));
    let subtitle = resolved
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            resolved
                .provenance
                .finished_at
                .as_deref()
                .and_then(run_date)
                .map(|date| format!("Run finished {date}"))
        });
    let provenance = resolved
        .provenance_enabled
        .then(|| convert_provenance(&resolved.provenance));
    let segments = resolved
        .blocks
        .iter()
        .map(|block| convert_block(block, &manifest))
        .collect();

    Ok(PreparedReport {
        input_owned: OwnedReportInput {
            segments,
            charts,
            banner: None,
            title: Some(title),
            subtitle,
            provenance,
        },
        failed_guards,
        report_file,
    })
}

/// Compile an already-prepared bound report to PDF and write it to `out`.
///
/// Refuses when any narrative guard check failed or did not run unless
/// `allow_failed_guards` is `true`, in which case a top-of-page-1 warning banner
/// and inline failed-guard callouts are included in the PDF.
///
/// # Errors
///
/// Guard refusal when `allow_failed_guards` is `false` and a guard failed,
/// Typst compilation errors, or file write errors.
pub fn write_prepared_report_pdf(
    report: &mut PreparedReport,
    out: &Path,
    allow_failed_guards: bool,
) -> Result<(), Vec<String>> {
    write_prepared_report_pdf_cancellable(report, out, allow_failed_guards, None)
}

/// [`write_prepared_report_pdf`], aborting without touching `out` if `cancelled`
/// becomes `true` before or during Typst compilation.
pub(crate) fn write_prepared_report_pdf_cancellable(
    report: &mut PreparedReport,
    out: &Path,
    allow_failed_guards: bool,
    cancelled: Option<&AtomicBool>,
) -> Result<(), Vec<String>> {
    if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(vec!["Export was cancelled.".to_string()]);
    }
    if !allow_failed_guards && !report.failed_guards.is_empty() {
        return Err(failed_guard_errors(&report.failed_guards));
    }
    if !report.failed_guards.is_empty() {
        report.input_owned.banner = Some(failed_guards_banner(&report.failed_guards));
    }
    let pdf = compile_pdf(&report.input())
        .map_err(|e| e.lines().map(str::to_string).collect::<Vec<_>>())?;
    write_compiled_pdf_if_not_cancelled(out, &pdf, cancelled)
}

fn write_compiled_pdf_if_not_cancelled(
    out: &Path,
    pdf: &[u8],
    cancelled: Option<&AtomicBool>,
) -> Result<(), Vec<String>> {
    if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(vec!["Export was cancelled.".to_string()]);
    }
    make_parent(out)?;
    std::fs::write(out, pdf).map_err(|e| write_problem(out, &e))?;
    Ok(())
}

/// Resolve the bound report of the Protocol at `dir` and write the PDF to `out`.
///
/// Refuses when any narrative guard check failed or did not run unless
/// `allow_failed_guards` is `true`, in which case a top-of-page-1 warning banner
/// and inline failed-guard callouts are included in the PDF.
///
/// # Errors
///
/// As [`prepare_report`], plus failed-guard refusal when `allow_failed_guards`
/// is `false`, Typst compilation errors, or file write errors.
pub fn export_pdf_to(
    dir: &Path,
    out: &Path,
    allow_failed_guards: bool,
    confined: bool,
) -> Result<(), Vec<String>> {
    let mut report = prepare_report_inner(dir, confined, !allow_failed_guards, None)
        .map_err(ReportLoadProblem::into_errors)?;
    write_prepared_report_pdf(&mut report, out, allow_failed_guards)
}

fn export_pdf(
    dir: &Path,
    out: Option<&Path>,
    allow_failed_guards: bool,
) -> Result<Vec<PathBuf>, Vec<String>> {
    let dir = protocol_dir(dir);
    let path = out.map_or_else(|| dir.join("report.pdf"), Path::to_path_buf);
    export_pdf_to(&dir, &path, allow_failed_guards, false)?;
    Ok(vec![path])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_export_handles_allow_failed_guards_only_for_export_pdf() {
        let parsed = parse_export(
            "export-pdf",
            ["proto", "--allow-failed-guards", "--out", "out.pdf"]
                .into_iter()
                .map(str::to_string),
        )
        .expect("parses export-pdf with --allow-failed-guards");
        assert_eq!(
            parsed,
            Export::Pdf {
                dir: PathBuf::from("proto"),
                out: Some(PathBuf::from("out.pdf")),
                allow_failed_guards: true,
            }
        );

        let default_parsed = parse_export("export-pdf", ["proto"].into_iter().map(str::to_string))
            .expect("parses export-pdf without flag");
        assert_eq!(
            default_parsed,
            Export::Pdf {
                dir: PathBuf::from("proto"),
                out: None,
                allow_failed_guards: false,
            }
        );

        let err = parse_export(
            "export-png",
            ["proto", "panel", "--allow-failed-guards"]
                .into_iter()
                .map(str::to_string),
        )
        .expect_err("export-png must reject --allow-failed-guards");
        assert!(
            err.contains("unknown option --allow-failed-guards"),
            "{err}"
        );
    }

    #[test]
    fn failed_guard_errors_and_banner_name_check_rows_and_risk() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join(MANIFEST_FILENAME),
            "\
name: check_risk
engine: duckdb
steps:
  - name: skipped_check
    check: checks/skipped.sql
    severity: warn
    risk: Premise was not checked in latest run
",
        )
        .expect("writes manifest");
        let manifest = Manifest::load(dir.path()).expect("loads manifest");
        let looked_up = guard_notice_from_status(
            &GuardStatus::NotRun {
                name: "skipped_check".to_string(),
            },
            &manifest,
        )
        .expect("NotRun yields GuardNotice");
        assert!(looked_up.not_run);
        assert_eq!(looked_up.risk, "Premise was not checked in latest run");
        assert_eq!(looked_up.rows_returned, None);

        let guards = vec![
            GuardNotice {
                name: "every_g7_below_1990".to_string(),
                risk: "G7 premise broken".to_string(),
                rows_returned: Some(1),
                not_run: false,
            },
            GuardNotice {
                name: "missing_check".to_string(),
                risk: String::new(),
                rows_returned: None,
                not_run: true,
            },
            looked_up,
        ];
        let errors = failed_guard_errors(&guards);
        assert_eq!(errors.len(), 3);
        assert!(
            errors[0].contains("every_g7_below_1990")
                && errors[0].contains("1 row")
                && errors[0].contains("risk: G7 premise broken"),
            "{:?}",
            errors[0]
        );
        assert_eq!(
            errors[1],
            "premise check 'missing_check' did not run; pass --allow-failed-guards to export anyway"
        );
        assert_eq!(
            errors[2],
            "premise check 'skipped_check' did not run: Premise was not checked in latest run; pass --allow-failed-guards to export anyway"
        );

        let banner = failed_guards_banner(&guards);
        assert!(banner.contains("3 failed premise checks"), "{banner}");
        assert!(
            banner.contains("every_g7_below_1990 (1 row): G7 premise broken"),
            "{banner}"
        );
        assert!(banner.contains("missing_check (not run)"), "{banner}");
        assert!(
            banner.contains("skipped_check (not run): Premise was not checked in latest run"),
            "{banner}"
        );
    }

    #[test]
    fn chart_cache_ignores_stale_epoch_captures() {
        let mut cache = ReportChartCache::default();
        let snapshot_epoch = cache.epoch;
        cache.clear();
        let key = ReportChartCacheKey {
            dir: PathBuf::from("proto"),
            path: "charts/a.yaml".to_string(),
            chart_hash: [7u8; 32],
            run_id: "run-1".to_string(),
            confined: false,
        };
        let chart = ChartImage {
            path: "charts/a.yaml".to_string(),
            title: "Chart A".to_string(),
            png: vec![1, 2, 3],
            width_px: 10,
            height_px: 10,
            note: None,
        };
        cache.record_captures(snapshot_epoch, vec![(key.clone(), chart.clone())]);
        assert_eq!(cache.captures, 0);
        assert!(cache.entries.is_empty());

        let current_epoch = cache.epoch;
        cache.record_captures(current_epoch, vec![(key, chart)]);
        assert_eq!(cache.captures, 1);
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn the_no_gpu_message_keeps_the_adapter_error() {
        let message = no_gpu_message("no adapter found");
        assert!(message.starts_with("no GPU is available;"), "{message}");
        assert!(message.ends_with("(no adapter found)"), "{message}");
    }

    #[test]
    fn the_run_date_reads_as_words() {
        assert_eq!(
            run_date("2026-10-16T21:15:10Z").as_deref(),
            Some("16 October 2026")
        );
        // arc writes this when it has no time; the subtitle is left out.
        assert_eq!(run_date("not recorded"), None);
        assert_eq!(run_date("2026-13-01"), None);
    }

    #[test]
    fn the_title_is_the_readme_heading_or_the_name() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(protocol_title(dir.path(), "co2"), "co2");
        std::fs::write(
            dir.path().join(README_FILE),
            "```\n# not this\n```\n\n## CO2 per capita ##\n\nText.\n",
        )
        .expect("writes");
        assert_eq!(protocol_title(dir.path(), "co2"), "CO2 per capita");
    }

    #[test]
    fn the_header_row_counts_against_the_sheet() {
        assert!(fits_a_sheet(1_048_575));
        assert!(!fits_a_sheet(1_048_576));
    }

    #[test]
    fn excel_load_sql_installs_only_when_installable() {
        assert_eq!(
            excel_load_sql(brightfield_engine::Extensions::Installable),
            "INSTALL excel; LOAD excel;"
        );
        assert_eq!(excel_load_sql(brightfield_engine::Extensions::BuiltIn), "");
    }

    #[test]
    fn data_export_is_stopped_only_by_unreadable_or_missing_table_or_column() {
        assert!(blocks_data_export(&PanelProblem::Unreadable(
            "bad yaml".into()
        )));
        assert!(blocks_data_export(&PanelProblem::MissingTable {
            from: "t".into(),
        }));
        assert!(blocks_data_export(&PanelProblem::MissingColumn {
            from: "t".into(),
            column: "c".into(),
        }));
        assert!(!blocks_data_export(&PanelProblem::Unsupported(vec![
            "rule".into()
        ])));
        assert!(!blocks_data_export(&PanelProblem::Failed(
            "parse error".into()
        )));
        assert!(!blocks_data_export(&PanelProblem::UnreadableTable {
            from: "t".into(),
            reason: "unsupported parquet type".into(),
        }));
    }

    #[test]
    fn export_table_refuses_a_table_over_the_sheet_limit() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let db = dir.path().join("big.duckdb");
        {
            let conn = duckdb::Connection::open(&db).expect("opens db");
            conn.execute_batch("CREATE TABLE too_big AS SELECT range AS n FROM range(1048576);")
                .expect("creates 1,048,576-row table");
        }
        let out = dir.path().join("out").join("too_big.xlsx");
        let err = export_table(&db, "too_big", DataFormat::Xlsx, &out)
            .expect_err("1,048,576 data rows exceeds the sheet limit");
        assert_eq!(
            err,
            "too_big has 1,048,576 rows, more than an Excel sheet holds; save it as CSV."
        );
        assert!(!out.exists(), "a refused export leaves no file behind");
    }

    #[test]
    fn require_gpu_distinguishes_locked_screen_from_missing_gpu() {
        let locked = require_gpu_with(
            || {
                Err(brightfield_render::screen_lock::locked_message(
                    "headless export",
                ))
            },
            || unreachable!("device probe must not run when the screen is locked"),
        )
        .unwrap_err();
        assert_eq!(locked.len(), 1);
        assert!(
            locked[0].contains("CGSSessionScreenIsLocked = Yes"),
            "{locked:?}"
        );
        assert!(!locked[0].contains("no GPU is available"), "{locked:?}");
        assert!(!locked[0].contains("tests"), "{locked:?}");

        let missing = require_gpu_with(|| Ok(()), || Err("no adapter".to_owned())).unwrap_err();
        assert_eq!(missing.len(), 1);
        assert!(
            missing[0].starts_with("no GPU is available;"),
            "{missing:?}"
        );
        assert!(missing[0].contains("no adapter"), "{missing:?}");
    }

    #[test]
    fn write_compiled_pdf_if_not_cancelled_writes_nothing_when_cancelled() {
        let dir = tempfile::tempdir().expect("temp dir");
        let out = dir.path().join("nested/cancelled.pdf");
        let cancelled = AtomicBool::new(true);
        let err = write_compiled_pdf_if_not_cancelled(&out, b"%PDF-1.4\n", Some(&cancelled))
            .expect_err("cancelled export must not write file");
        assert_eq!(err, vec!["Export was cancelled.".to_string()]);
        assert!(
            !out.exists(),
            "cancelled export must not write file to disk"
        );
        assert!(
            !dir.path().join("nested").exists(),
            "cancelled export must not create parent directory"
        );
    }

    #[test]
    fn export_table_omits_lineage_from_derived_steps_and_keeps_it_for_quarantine() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("models")).expect("models dir");
        std::fs::write(
            dir.path().join("models/01_load_raw_orders.sql"),
            "SELECT 1;\n",
        )
        .expect("writes model");
        std::fs::write(
            dir.path().join("arcform.yaml"),
            "name: orders\nengine: duckdb\ndb: orders.duckdb\nsteps:\n  - name: load_raw_orders\n    sql: models/01_load_raw_orders.sql\n    produces:\n      - raw_raw_orders\n",
        )
        .expect("writes manifest");
        let db = dir.path().join("orders.duckdb");
        {
            let conn = duckdb::Connection::open(&db).expect("opens db");
            conn.execute_batch(
                "CREATE TABLE orders_filtered_by_status AS \
                 SELECT 'orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
                 2::BIGINT AS __source_row, 101 AS order_id, 'returned' AS status; \
                 CREATE TABLE raw_orders AS \
                 SELECT 'raw_orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
                 1::BIGINT AS __source_row, 101 AS order_id, 'returned' AS status; \
                 CREATE TABLE raw_raw_orders AS \
                 SELECT 'raw_orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
                 1::BIGINT AS __source_row, '101' AS order_id; \
                 CREATE TABLE orders__failed AS \
                 SELECT 'orders.csv' AS __source_file, NULL::VARCHAR AS __source_part, \
                 3::BIGINT AS __source_row, 'status' AS \"column\", 'bad' AS \"value\";",
            )
            .expect("creates tables");
        }
        let header_of = |table: &str, out_name: &str| {
            let out = dir.path().join(out_name);
            export_table_in(dir.path(), &db, table, DataFormat::Csv, &out)
                .expect("export succeeds");
            std::fs::read_to_string(&out)
                .expect("reads csv")
                .lines()
                .next()
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(
            header_of("orders_filtered_by_status", "filtered.csv"),
            "order_id,status"
        );
        assert_eq!(
            header_of("raw_orders", "raw_orders.csv"),
            "order_id,status",
            "silver table whose own name starts with raw_ omits lineage on export"
        );
        assert_eq!(
            header_of("raw_raw_orders", "raw_raw_orders.csv"),
            "__source_file,__source_part,__source_row,order_id",
            "declared raw load table keeps lineage on export"
        );
        assert_eq!(
            header_of("orders__failed", "failed.csv"),
            "__source_file,__source_part,__source_row,column,value"
        );
    }
}

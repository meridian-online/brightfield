//! Finding the tables in what an analyst opened (a folder, a workbook, a database file) and the
//! SQL that loads each one with row lineage.
//!
//! Discovery asks DuckDB what is readable: each candidate file is probed through the reader that
//! will later load it, a database's tables come from `duckdb_tables()` after a read-only `ATTACH`,
//! and a workbook's sheets are probed with `read_xlsx`. The SQL [`load_sql`] returns is
//! self-contained, because a Protocol step runs it in a DuckDB of its own.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use duckdb::Connection;

use crate::extensions::Extensions;
use crate::file_pattern::{check_readable_as_pattern, reader_path};

/// What a file holds: each table's schema (unset for the main schema, or for a file with no
/// schemas), its sheet or table name (unset for a flat file) and the reader that loads it.
type Parts = Vec<(Option<String>, Option<String>, Reader)>;

/// How a table's rows are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Csv,
    Tsv,
    Parquet,
    Json,
    XlsxSheet,
    SqliteTable,
    DuckdbTable,
}

/// One table found in what was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceTable {
    /// The table's name, without the `raw_` prefix its load step gives it.
    pub name: String,
    /// The file the rows come from (absolute).
    pub file: PathBuf,
    /// The sheet or database table inside `file`; `None` for a flat file.
    pub part: Option<String>,
    /// The schema holding a DuckDB table when it is not `main`; `None` otherwise. Kept apart from
    /// `part` because a schema or table name may itself contain a `.`.
    pub schema: Option<String>,
    pub reader: Reader,
}

/// The tables found, and what was passed over with the reason.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SourceSet {
    pub tables: Vec<SourceTable>,
    pub skipped: Vec<(PathBuf, String)>,
}

/// The tables in `path`: a folder's top level (no recursion), or a single workbook or database
/// file. A file that cannot be opened is skipped with the reason, never fatal. A folder's hidden
/// entries (a name starting with `.`, such as the `.DS_Store` a file manager leaves) are passed
/// over without a word: they are the file system's, not files the analyst chose.
pub fn discover(path: &Path) -> Result<SourceSet, String> {
    Ok(discover_files(listed(path)?))
}

/// The tables in `paths`, as [`discover`] finds them in each, taken together: what
/// one gesture handed over at once, such as several files chosen in Finder. A table whose name
/// another took first takes a numbered one, as two in one folder do.
///
/// # Errors
///
/// The first path that names neither a file nor a folder, or a folder that will not list.
pub fn discover_all(paths: &[PathBuf]) -> Result<SourceSet, String> {
    let mut files = Vec::new();
    for path in paths {
        files.extend(listed(path)?);
    }
    Ok(discover_files(files))
}

/// The candidate files `path` names: a folder's visible top-level entries, sorted, or the file.
/// Each entry pairs its path with whether it was picked explicitly (`true` for a single file,
/// `false` for a folder scan).
fn listed(path: &Path) -> Result<Vec<(PathBuf, bool)>, String> {
    let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let files = if path.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("{}: {e}", path.display()))?
            .into_iter()
            .filter(|p| {
                !p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .collect();
        entries.sort();
        entries.into_iter().map(|p| (p, false)).collect()
    } else if path.is_file() {
        vec![(path, true)]
    } else {
        return Err(format!("{}: no such file or folder", path.display()));
    };
    Ok(files)
}

/// The tables in `files`, each probed through the reader that will load it.
fn discover_files(files: Vec<(PathBuf, bool)>) -> SourceSet {
    let mut probe = Probe::new();
    let mut set = SourceSet::default();
    let mut found: Vec<(PathBuf, Parts)> = Vec::new();
    for (file, explicit) in files {
        if file.is_dir() {
            set.skipped
                .push((file, "folder (subfolders are not read)".into()));
            continue;
        }
        let ext = file
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        // A file whose own name has pattern syntax is left out. One in a folder whose name has it
        // is read, by a path written so that it names that file alone ([`reader_literal`]).
        if let Some(found) = file
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.chars().find(|c| PATTERN_CHARACTERS.contains(c)))
        {
            set.skipped.push((
                file,
                format!("`{found}` in its name is pattern syntax to the reader; rename the file"),
            ));
            continue;
        }
        let parts = match ext.as_str() {
            "csv" => probe.flat(&file, Reader::Csv),
            "tsv" => probe.flat(&file, Reader::Tsv),
            "parquet" => probe.flat(&file, Reader::Parquet),
            "ndjson" => probe.flat(&file, Reader::Json),
            "json" if explicit => probe.flat(&file, Reader::Json),
            "json" => Err("JSON file (pick the file directly to add it as a table)".to_string()),
            "xlsx" => probe.workbook(&file, &mut set.skipped),
            "duckdb" | "db" | "sqlite" => probe.database(&file),
            _ => Err("not a kind of file Brightfield reads".to_string()),
        };
        match parts {
            Ok(parts) if parts.is_empty() => set.skipped.push((file, "no tables".into())),
            Ok(parts) => found.push((file, parts)),
            Err(why) => set.skipped.push((file, why)),
        }
    }

    let mut taken = HashSet::new();
    for (file, parts) in found {
        let stem = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        for (schema, part, reader) in parts {
            let base = match (&schema, &part) {
                (Some(schema), Some(part)) => format!("{stem}_{schema}_{part}"),
                (None, Some(part)) => format!("{stem}_{part}"),
                _ => stem.clone(),
            };
            set.tables.push(SourceTable {
                name: unique_name(&base, &mut taken),
                file: file.clone(),
                part,
                schema,
                reader,
            });
        }
    }
    set
}

/// Characters a DuckDB file reader reads as pattern syntax rather than as themselves.
const PATTERN_CHARACTERS: &[char] = &['*', '?', '[', ']', '{', '}'];

/// The DuckDB extensions loading `set` needs, in a fixed order.
pub fn extensions_needed(set: &SourceSet) -> Vec<&'static str> {
    let mut needed = Vec::new();
    for (reader, ext) in [
        (Reader::XlsxSheet, "excel"),
        (Reader::SqliteTable, "sqlite"),
    ] {
        if set.tables.iter().any(|t| t.reader == reader) {
            needed.push(ext);
        }
    }
    needed
}

/// The SQL that loads `table` as `"raw_<name>"` with the three lineage columns: the file (relative
/// to `protocol_dir` when it lies inside, else absolute), the sheet or table, and the 1-based row.
/// The lineage names the file by its plain path, where the reader's own argument may be written as
/// a pattern ([`crate::file_pattern`]).
///
/// A step that needs an extension starts with its `INSTALL` and `LOAD`, so the Protocol records it,
/// unless this build's extensions are built in: see [`load_sql_for`].
pub fn load_sql(table: &SourceTable, protocol_dir: &Path) -> String {
    load_sql_for(table, protocol_dir, Extensions::linked())
}

/// [`load_sql`], for a session whose extensions come from `extensions`.
///
/// With [`Extensions::BuiltIn`] the step names no extension
/// (`a_built_in_load_step_names_no_extension`), because the managed edition's DuckDB is built
/// without its extension installer and refuses any `INSTALL`, even of an extension that is
/// compiled in. Its reader is then found by DuckDB:
/// compiled in, in the managed edition's DuckDB, and installed and loaded on first use by DuckDB's
/// release command line, whose automatic install and load are on. So a Protocol made in the
/// managed edition runs in the full one. A step that says only `LOAD excel` would not: on a
/// machine that has never installed excel, the release command line refuses it.
pub fn load_sql_for(table: &SourceTable, protocol_dir: &Path, extensions: Extensions) -> String {
    let (excel, sqlite) = if extensions.installs() {
        (
            "INSTALL excel; LOAD excel; ",
            "INSTALL sqlite; LOAD sqlite; ",
        )
    } else {
        ("", "")
    };
    let shown = table.file.strip_prefix(protocol_dir).unwrap_or(&table.file);
    let file = match table.reader {
        Reader::Csv | Reader::Tsv | Reader::Parquet | Reader::Json | Reader::XlsxSheet => {
            reader_literal(&table.file)
        }
        // These two take a path as it is, never as a pattern.
        Reader::SqliteTable | Reader::DuckdbTable => literal(&table.file.to_string_lossy()),
    };
    let lineage_file = literal(&shown.to_string_lossy());
    // The lineage part is the table's name; one outside `main` is `schema.table`. A name holding a
    // `.` is quoted, so `"sales.2024"` in `main` and `sales."2024"`-style pairs stay distinct.
    let dotted = |n: &str| {
        if n.contains('.') {
            ident(n)
        } else {
            n.to_string()
        }
    };
    let part = match (&table.schema, &table.part) {
        (Some(schema), Some(part)) => literal(&format!("{}.{}", dotted(schema), dotted(part))),
        (None, Some(part)) => literal(&dotted(part)),
        _ => "NULL::VARCHAR".to_string(),
    };
    let target = format!(
        "CREATE OR REPLACE TABLE {} AS",
        ident(&format!("raw_{}", table.name))
    );
    let lead = format!("{lineage_file} AS __source_file, {part} AS __source_part");
    let row_number = "row_number() OVER () AS __source_row";
    let part_name = table.part.as_deref().unwrap_or_default();
    match table.reader {
        Reader::Csv | Reader::Tsv => {
            let delim = if table.reader == Reader::Tsv { ", delim = '\\t'" } else { "" };
            format!(
                "SET preserve_insertion_order = true; \
                 {target} SELECT {lead}, {row_number}, * FROM read_csv({file}{delim});"
            )
        }
        Reader::Parquet => format!(
            "{target} SELECT {lead}, file_row_number + 1 AS __source_row, * EXCLUDE (file_row_number) \
             FROM read_parquet({file}, file_row_number = true);"
        ),
        Reader::Json => format!(
            "SET preserve_insertion_order = true; \
             {target} SELECT {lead}, {row_number}, * FROM read_json_auto({file}, format = 'auto');"
        ),
        Reader::XlsxSheet => format!(
            "{excel}SET preserve_insertion_order = true; \
             {target} SELECT {lead}, {row_number}, * \
             FROM read_xlsx({file}, sheet = {}, header = true, all_varchar = true);",
            literal(part_name)
        ),
        Reader::SqliteTable => format!(
            "{sqlite}SET preserve_insertion_order = true; \
             {target} SELECT {lead}, {row_number}, * FROM sqlite_scan({file}, {});",
            literal(part_name)
        ),
        Reader::DuckdbTable => format!(
            "SET preserve_insertion_order = true; \
             DETACH DATABASE IF EXISTS __source; ATTACH {file} AS __source (READ_ONLY); \
             {target} SELECT {lead}, {row_number}, * FROM {}; \
             DETACH DATABASE __source;",
            qualified("__source", table.schema.as_deref().unwrap_or("main"), part_name)
        ),
    }
}

/// A SQL string literal.
fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The argument that has a file reader read `file` alone. Discovery leaves out a file no pattern
/// can name ([`check_readable_as_pattern`]), so the plain path stands in only for a table that
/// discovery did not find.
fn reader_literal(file: &Path) -> String {
    let plain = file.to_string_lossy();
    literal(&reader_path(&plain).unwrap_or_else(|| plain.into_owned()))
}

/// A quoted SQL identifier.
fn ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// `db.schema.table`, each part quoted.
fn qualified(db: &str, schema: &str, table: &str) -> String {
    format!("{db}.{}.{}", ident(schema), ident(table))
}

/// The names a table called `name` gives the tables and steps of its Protocol: its raw, silver and
/// failed-value tables, and the load, silver and failed-value steps that make them. arc refuses a
/// Protocol where two steps share a name or make one table, so no two source tables may share any
/// of these.
fn derived_names(name: &str) -> [String; 6] {
    [
        name.to_string(),
        format!("raw_{name}"),
        format!("{name}__failed"),
        format!("load_{name}"),
        format!("silver_{name}"),
        format!("failed_{name}"),
    ]
}

/// The table arc keeps its record of each step's last success in, which no step may make.
const ARC_STATE_TABLE: &str = "_arcform_state";

/// Lower-cased, with each non-alphanumeric turned to `_`; a name any of whose
/// [`derived_names`] is already taken, by an earlier table's own or derived names, gets `_2`,
/// `_3`, in the order the tables are discovered. So `raw_orders.csv` beside `orders.csv` becomes
/// `raw_orders_2`, since `orders` loads into a table called `raw_orders`.
fn unique_name(base: &str, taken: &mut HashSet<String>) -> String {
    let clean: String = base
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    taken.insert(ARC_STATE_TABLE.to_string());
    let mut name = clean.clone();
    let mut n = 2;
    while derived_names(&name).iter().any(|d| taken.contains(d)) {
        name = format!("{clean}_{n}");
        n += 1;
    }
    taken.extend(derived_names(&name));
    name
}

/// A DuckDB connection that discovery asks its questions of, loading extensions on first need.
struct Probe {
    conn: Result<Connection, String>,
    loaded: HashSet<&'static str>,
}

impl Probe {
    fn new() -> Self {
        let conn = crate::open_in_memory_default_user_agent(duckdb::Config::default())
            .map_err(|e| e.to_string());
        Probe {
            conn,
            loaded: HashSet::new(),
        }
    }

    fn conn(&self) -> Result<&Connection, String> {
        self.conn.as_ref().map_err(Clone::clone)
    }

    fn extension(&mut self, ext: &'static str) -> Result<(), String> {
        // Compiled in, and already loaded: the managed edition's DuckDB refuses any `INSTALL`.
        if self.loaded.contains(ext) || !Extensions::linked().installs() {
            return Ok(());
        }
        self.conn()?
            .execute_batch(&format!("INSTALL {ext}; LOAD {ext};"))
            .map_err(|e| format!("the {ext} extension is unavailable: {e}"))?;
        self.loaded.insert(ext);
        Ok(())
    }

    /// Reads the first row through the reader that will load the file; whatever DuckDB refuses
    /// (an unreadable encoding, a truncated Parquet) is the reason it is skipped.
    fn flat(&self, file: &Path, reader: Reader) -> Result<Parts, String> {
        check_readable_as_pattern(file)?;
        let f = reader_literal(file);
        let from = match reader {
            Reader::Tsv => format!("read_csv({f}, delim = '\\t')"),
            Reader::Parquet => format!("read_parquet({f})"),
            Reader::Json => format!("read_json_auto({f}, format = 'auto')"),
            _ => format!("read_csv({f})"),
        };
        self.ask(&format!("SELECT * FROM {from} LIMIT 1"))?;
        Ok(vec![(None, None, reader)])
    }

    fn workbook(
        &mut self,
        file: &Path,
        skipped: &mut Vec<(PathBuf, String)>,
    ) -> Result<Parts, String> {
        check_readable_as_pattern(file)?;
        self.extension("excel")?;
        let f = reader_literal(file);
        let mut parts = Vec::new();
        for sheet in workbook_sheets(file)? {
            let sql = format!(
                "SELECT * FROM read_xlsx({f}, sheet = {}, all_varchar = true) LIMIT 1",
                literal(&sheet)
            );
            match self.ask(&sql) {
                Ok(()) => parts.push((None, Some(sheet), Reader::XlsxSheet)),
                // A sheet with no cells at all is the one failure DuckDB names this way.
                Err(e) if e.contains("No rows found") => {
                    skipped.push((file.to_path_buf(), format!("empty sheet ({sheet})")));
                }
                Err(e) => skipped.push((file.to_path_buf(), format!("sheet {sheet}: {e}"))),
            }
        }
        Ok(parts)
    }

    fn database(&mut self, file: &Path) -> Result<Parts, String> {
        let (reader, attach) = if is_sqlite(file)? {
            self.extension("sqlite")?;
            (Reader::SqliteTable, "(TYPE sqlite, READ_ONLY)")
        } else {
            (Reader::DuckdbTable, "(READ_ONLY)")
        };
        let conn = self.conn()?;
        let f = literal(&file.to_string_lossy());
        conn.execute_batch(&format!(
            "DETACH DATABASE IF EXISTS __probe; ATTACH {f} AS __probe {attach};"
        ))
        .map_err(|e| e.to_string())?;
        let listed = (|| -> duckdb::Result<Parts> {
            let mut stmt = conn.prepare(
                "SELECT schema_name, table_name FROM duckdb_tables() \
                 WHERE database_name = '__probe' ORDER BY schema_name, table_name",
            )?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.map(|r| {
                r.map(|(schema, table)| {
                    let schema = (schema != "main").then_some(schema);
                    (schema, Some(table), reader)
                })
            })
            .collect()
        })();
        let _ = conn.execute_batch("DETACH DATABASE __probe;");
        listed.map_err(|e| e.to_string())
    }

    /// Runs a query that may return nothing, as a check that DuckDB can read what it names.
    fn ask(&self, sql: &str) -> Result<(), String> {
        match self.conn()?.query_row(sql, [], |_| Ok(())) {
            Ok(()) | Err(duckdb::Error::QueryReturnedNoRows) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Whether `file` starts with SQLite's magic header; a `.db` file may be either engine's.
fn is_sqlite(file: &Path) -> Result<bool, String> {
    let mut head = [0u8; 16];
    let mut f = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let n = f.read(&mut head).map_err(|e| e.to_string())?;
    Ok(&head[..n] == b"SQLite format 3\0")
}

/// The sheet names of a workbook, in workbook order.
///
/// DuckDB's excel extension cannot list a workbook's sheets: `read_xlsx` is the one function that
/// reads a workbook, and it takes a sheet to read rather than naming them. So calamine names them
/// and DuckDB reads the data.
fn workbook_sheets(path: &Path) -> Result<Vec<String>, String> {
    use calamine::Reader;
    let book = calamine::open_workbook_auto(path).map_err(|e| format!("not a workbook: {e}"))?;
    Ok(book.sheet_names())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workbook_sheets_keep_order_and_decode_entities() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/named_sheets.xlsx");
        assert_eq!(workbook_sheets(&path).unwrap(), ["Q1 & Q2", "It's", "Last"]);
    }

    #[test]
    fn a_file_that_is_not_a_workbook_is_named_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plain.xlsx");
        std::fs::write(&path, "not a zip").unwrap();
        let err = workbook_sheets(&path).unwrap_err();
        assert!(err.starts_with("not a workbook: "), "{err}");
    }

    #[test]
    fn names_are_cleaned_and_collisions_numbered() {
        let mut taken = HashSet::new();
        assert_eq!(unique_name("Sales 2026", &mut taken), "sales_2026");
        assert_eq!(unique_name("sales_2026", &mut taken), "sales_2026_2");
        assert_eq!(unique_name("sales-2026", &mut taken), "sales_2026_3");
    }

    #[test]
    fn a_name_another_table_derives_is_numbered() {
        let mut taken = HashSet::new();
        // In discovery order: `orders` makes `raw_orders` and `orders__failed`, and `orders_2`
        // makes `raw_orders_2`, so each later name is moved on past what an earlier one makes.
        assert_eq!(unique_name("orders", &mut taken), "orders");
        assert_eq!(
            unique_name("orders__failed", &mut taken),
            "orders__failed_2"
        );
        assert_eq!(unique_name("raw_orders", &mut taken), "raw_orders_2");
        assert_eq!(
            unique_name("_arcform_state", &mut taken),
            "_arcform_state_2"
        );
        // A later table whose own derived names an earlier name already holds.
        let mut taken = HashSet::new();
        assert_eq!(unique_name("raw_items", &mut taken), "raw_items");
        assert_eq!(unique_name("items", &mut taken), "items_2");
    }
}

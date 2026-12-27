//! **What a SQL file's statements do, as arc reads them.** A preview leaves out
//! the statements that write a file and asks whether a step rebuilds its tables
//! from scratch, the sink checks ask where a step writes, and the stale-edit check
//! compares a step's text less its file writes with what a preview ran. Each asks
//! arc's SQL reader ([`arc::spec::read_sql_statements`]), the one `arc run` reads
//! the same file with, rather than a reader of Brightfield's own: a statement's
//! form (`COPY ... TO`, `EXPORT DATABASE`, `CREATE OR REPLACE`, a session
//! statement), its byte range, its case-preserved destination and whether it calls
//! a dynamic table function all come from that reading.
//!
//! arc reads DuckDB SQL by asking the DuckDB command line, a process per file, so
//! each reading is kept by its text ([`statements`]), and a Protocol's load hands
//! over the readings arc already made of its steps ([`remember`]). A caller on the
//! window's frame looks for the words first ([`may_write_a_file`]): SQL that says
//! neither `COPY` nor `EXPORT` writes no file, and is not read for one
//! (`sql_without_either_word_may_not_write_a_file`).
//!
//! What arc cannot classify fails closed: a statement it could not read that says
//! either word sets [`FileWrites::may_write_more`] while [`file_writes`] still
//! lists the writes arc could read (`None` means arc refused the whole SQL), so a
//! caller that must leave out those writes refuses on that flag, and [`rebuilds`]
//! answers no.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use arc::spec::{StatementForm, StatementReading};

/// How many SQL texts' readings are kept before the store starts again.
const KEPT: usize = 512;

/// How long a refusal or a reading made without DuckDB is kept, matching arc's
/// own lifetime for a DuckDB it could not start: long enough that redrawing the
/// window does not spawn a failing process per frame, short enough to recover
/// once DuckDB answers.
const FALLBACK_TTL: Duration = Duration::from_secs(30);

type Readings = Arc<[StatementReading]>;

struct Cached {
    reading: Option<Readings>,
    expires_at: Option<Instant>,
}

/// The readings kept, by the SQL text each is of.
fn store() -> &'static Mutex<HashMap<String, Cached>> {
    static STORE: OnceLock<Mutex<HashMap<String, Cached>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Whether `statements` is a reading DuckDB answered for: one statement it read at
/// least. A reading made without it, because its command line could not be started,
/// is kept for [`FALLBACK_TTL`] (`a_reading_is_kept_by_its_text`), so a later call
/// asks again once it expires.
fn duckdb_answered(statements: &[StatementReading]) -> bool {
    statements.iter().any(|s| s.read_by == "duckdb")
}

fn keep(sql: &str, reading: Option<Readings>, expires_at: Option<Instant>) {
    let mut kept = store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if kept.len() >= KEPT && !kept.contains_key(sql) {
        kept.clear();
    }
    kept.insert(
        sql.to_string(),
        Cached {
            reading,
            expires_at,
        },
    );
}

/// arc's reading of each statement of `sql` as DuckDB SQL, or `None` when arc
/// refuses to read it. A reading DuckDB answered for is kept indefinitely; a
/// refusal, or a reading made without DuckDB, is kept for `FALLBACK_TTL` (30
/// seconds) so redraws do not spawn DuckDB per frame and is asked for again once
/// that expires (`a_reading_is_kept_by_its_text`).
#[must_use]
pub fn statements(sql: &str) -> Option<Readings> {
    {
        let kept = store()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = kept.get(sql) {
            if entry.expires_at.is_none_or(|at| at > Instant::now()) {
                return entry.reading.clone();
            }
        }
    }
    // Read outside the lock: a reading may wait on the DuckDB command line.
    let options = arc::spec::ReadOptions {
        duckdb: crate::run::reading_duckdb(),
    };
    let reading = arc::spec::read_sql_statements(sql, "duckdb", &options)
        .ok()
        .map(Readings::from);
    let expires_at = match &reading {
        Some(statements) if duckdb_answered(statements) => None,
        _ => Some(Instant::now() + FALLBACK_TTL),
    };
    keep(sql, reading.clone(), expires_at);
    reading
}

/// Keep `statements`, arc's reading of a Protocol step whose SQL is `sql`, so a
/// later [`statements`] of the same text is not read again. A reading is kept when
/// DuckDB answered for it (`only_a_reading_duckdb_made_is_remembered`), as
/// [`statements`] keeps its own.
pub fn remember(sql: &str, statements: &[StatementReading]) {
    if duckdb_answered(statements) {
        keep(sql, Some(Readings::from(statements)), None);
    }
}

/// Whether `sql` holds a word that writes a file, `COPY` or `EXPORT`, anywhere,
/// in any case. SQL that holds neither writes no file.
#[must_use]
pub fn may_write_a_file(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    sql.contains("copy") || sql.contains("export")
}

/// One statement of a SQL file that writes a file rather than a table: a
/// `COPY ... TO` or an `EXPORT DATABASE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWrite {
    /// Byte range of the statement in the SQL.
    pub range: (usize, usize),
    /// Where it writes, as written, when that is a string and not an expression.
    pub to: Option<String>,
    /// Whether the target is a directory (`EXPORT DATABASE`, a target ending in
    /// `/`, or `COPY ... TO` with `PARTITION_BY`, `PER_THREAD_OUTPUT`,
    /// `FILE_SIZE_BYTES`, or `ROW_GROUPS_PER_FILE`).
    pub is_dir: bool,
}

/// What a SQL file writes outside its database ([`file_writes`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileWrites {
    /// The statements that write a file, in order.
    pub writes: Vec<FileWrite>,
    /// Whether another statement may change the database: one that is neither a
    /// query nor a session statement.
    pub makes_more: bool,
    /// Whether a statement arc could not read, or could not place, says `COPY` or
    /// `EXPORT`, so it may write a file `writes` does not list. A preview, which
    /// must leave every file write out, refuses such SQL; a check of where SQL
    /// writes still has the writes that are listed.
    pub may_write_more: bool,
}

impl FileWrites {
    /// The SQL `sql`, which these were read from, without the statements that
    /// write a file.
    #[must_use]
    pub fn cut_from(&self, sql: &str) -> String {
        let mut text = sql.to_string();
        for FileWrite { range, .. } in self.writes.iter().rev() {
            let (start, end) = *range;
            // The semicolon goes too, so no empty statement is left.
            let rest = &sql[end..];
            let gap = rest.len() - rest.trim_start().len();
            let end = if rest.trim_start().starts_with(';') {
                end + gap + 1
            } else {
                end
            };
            text.replace_range(start..end, "");
        }
        text
    }
}

/// The text of `statement` in `sql`, or the whole of `sql` when arc could not
/// place it.
fn text_of<'a>(sql: &'a str, statement: &StatementReading) -> &'a str {
    statement
        .byte_range
        .and_then(|(start, end)| sql.get(start..end))
        .unwrap_or(sql)
}

/// The statements of `sql` that write a file, as arc reads them, or `None` when arc
/// refuses `sql`. A statement that writes a file arc cannot place, or one it could
/// not read that says `COPY` or `EXPORT`, sets [`FileWrites::may_write_more`].
#[must_use]
pub fn file_writes(sql: &str) -> Option<FileWrites> {
    let statements = statements(sql)?;
    let mut out = FileWrites::default();
    for statement in statements.iter() {
        match statement.form {
            StatementForm::CopyTo | StatementForm::ExportDatabase => {
                let Some((range, text)) = statement
                    .byte_range
                    .and_then(|range| Some((range, sql.get(range.0..range.1)?)))
                else {
                    out.may_write_more = true;
                    continue;
                };
                let to = statement.file_destination.clone();
                let is_dir = statement.form == StatementForm::ExportDatabase
                    || to.as_deref().is_some_and(|to| to.ends_with('/'))
                    || brightfield_protocol::sql_assets::copy_writes_a_directory(text);
                out.writes.push(FileWrite { range, to, is_dir });
            }
            StatementForm::Query | StatementForm::Session => {}
            StatementForm::Other if may_write_a_file(text_of(sql, statement)) => {
                out.may_write_more = true;
                out.makes_more = true;
            }
            StatementForm::Create
            | StatementForm::CreateOrReplace
            | StatementForm::Mutate
            | StatementForm::Other => out.makes_more = true,
        }
    }
    Some(out)
}

/// Whether `sql` rebuilds what it makes from scratch, so that a second run
/// leaves the database as the first did: its statements other than those that
/// write a file or leave nothing behind are each a `CREATE OR REPLACE` of one
/// relation, or of a macro, function or other object that is no relation, over a
/// name the SQL has not mentioned before, said once in its own statement, and none
/// calls a table function that reads a table named in a string.
///
/// Blunt on purpose. A wrong yes adds rows twice with no error, and a wrong no
/// only leaves a step to the analyst's Run, so SQL that is safe for a subtler
/// reason, such as an `INSERT INTO` a table it has just replaced, is a no.
#[must_use]
pub fn rebuilds(sql: &str) -> bool {
    if !brightfield_protocol::sql_assets::tokenises(sql) {
        return false;
    }
    let Some(statements) = statements(sql) else {
        return false;
    };
    let dynamic_calls: BTreeSet<String> = ["query", "query_table", "json_execute_serialized_sql"]
        .into_iter()
        .map(String::from)
        .collect();
    let mut mentioned: Vec<&str> = Vec::new();
    let mut earlier_texts: Vec<&str> = Vec::new();
    // An `EXPORT DATABASE` reads each table and names none.
    let mut exported = false;
    for statement in statements.iter() {
        if statement.dynamic_table_calls {
            return false;
        }
        let Some(stmt_text) = statement
            .byte_range
            .and_then(|(start, end)| sql.get(start..end))
        else {
            return false;
        };
        let names = || {
            statement
                .reads
                .iter()
                .chain(&statement.creates)
                .chain(&statement.changes)
                .chain(&statement.destroys)
                .map(String::as_str)
        };
        match statement.form {
            StatementForm::CopyTo | StatementForm::ExportDatabase => {
                exported |= statement.form == StatementForm::ExportDatabase;
                mentioned.extend(names());
                earlier_texts.push(stmt_text);
                continue;
            }
            StatementForm::Query | StatementForm::Session => {
                mentioned.extend(names());
                earlier_texts.push(stmt_text);
                continue;
            }
            StatementForm::CreateOrReplace if !exported => {}
            _ => return false,
        }
        // A macro, function, type or secret makes no relation, and replacing it
        // again leaves it as it was, unless its body calls a dynamic table
        // function that arc did not inspect inside it.
        if statement.creates.is_empty() && statement.read_by == "duckdb" {
            if brightfield_protocol::sql_assets::mentions(stmt_text, &dynamic_calls) {
                return false;
            }
            mentioned.extend(names());
            earlier_texts.push(stmt_text);
            continue;
        }
        let [made] = statement.creates.as_slice() else {
            return false;
        };
        // A macro body or table function may name a table arc did not list as a
        // read: `made` said in an earlier statement, or more than once in its own
        // statement, is a no.
        if brightfield_protocol::sql_assets::word_or_string_count(stmt_text, made) != Some(1)
            || earlier_texts.iter().any(|prev| {
                brightfield_protocol::sql_assets::word_or_string_count(prev, made) != Some(0)
            })
        {
            return false;
        }
        // `t` and `main.t` may be one table; `raw.t` and `clean.t` are two.
        let same = |name: &&str| {
            *name == made
                || name.ends_with(&format!(".{made}"))
                || made.ends_with(&format!(".{name}"))
        };
        let read_here = statement
            .reads
            .iter()
            .chain(&statement.changes)
            .chain(&statement.destroys)
            .map(String::as_str);
        if mentioned.iter().any(same) || read_here.collect::<Vec<_>>().iter().any(same) {
            return false;
        }
        mentioned.extend(names());
        earlier_texts.push(stmt_text);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_statement_that_writes_a_file_is_told_from_one_that_does_not() {
        let targets = |sql: &str| -> Vec<Option<String>> {
            file_writes(sql)
                .unwrap_or_else(|| panic!("arc reads {sql}"))
                .writes
                .into_iter()
                .map(|w| w.to)
                .collect()
        };
        let to = |path: &str| vec![Some(path.to_string())];
        for (sql, expected) in [
            ("COPY orders TO 'out.csv' (HEADER);", to("out.csv")),
            (
                "COPY orders TO 'Out/Report.CSV' (HEADER);",
                to("Out/Report.CSV"),
            ),
            ("copy \"to\" to 'it''s.csv'", to("it's.csv")),
            (
                "COPY(SELECT a AS \"to\" FROM t)TO's3://b/k'",
                to("s3://b/k"),
            ),
            ("-- why\nCOPY t (a, b) TO 'x.parquet'", to("x.parquet")),
            ("EXPLAIN ANALYZE COPY t TO 'x.csv'", to("x.csv")),
            ("EXPORT DATABASE 'all' (FORMAT parquet)", to("all")),
            ("COPY t TO (getvariable('p'))", vec![None]),
            ("COPY t FROM 'in.csv'", vec![]),
            ("-- COPY t TO 'x.csv'\nSELECT 'COPY t TO x'", vec![]),
        ] {
            assert_eq!(targets(sql), expected, "{sql}");
        }
        assert!(file_writes("COPY t TO 'unended").is_some_and(|f| f.may_write_more));
        // arc does not read a copy between databases, and a statement it cannot
        // read that says `COPY` is taken as one that may write a file, beside the
        // writes it can read.
        let beside = file_writes("COPY FROM DATABASE a TO b; COPY t TO '/tmp/Out.csv';")
            .expect("arc reads it");
        assert!(beside.may_write_more);
        assert_eq!(beside.writes.len(), 1);
        assert_eq!(beside.writes[0].to.as_deref(), Some("/tmp/Out.csv"));
    }

    #[test]
    fn a_directory_write_is_told_from_a_file_write() {
        for (sql, expected) in [
            ("COPY orders TO 'out/a.parquet' (FORMAT PARQUET);", false),
            ("COPY (SELECT 1 AS partition_by) TO 'out/a.csv';", false),
            ("COPY orders TO 'out/2025/' (FORMAT PARQUET);", true),
            (
                "COPY orders TO 'out/2025' (FORMAT PARQUET, PARTITION_BY (region));",
                true,
            ),
            (
                "COPY orders TO 'out/2025' (FORMAT PARQUET, PER_THREAD_OUTPUT);",
                true,
            ),
            (
                "COPY orders TO 'out/2025' (FORMAT PARQUET, FILE_SIZE_BYTES 1000000);",
                true,
            ),
            (
                "COPY orders TO 'out/2025' (FORMAT PARQUET, ROW_GROUPS_PER_FILE 1);",
                true,
            ),
            ("EXPORT DATABASE 'exports' (FORMAT PARQUET);", true),
        ] {
            let writes = file_writes(sql).expect("arc reads it").writes;
            assert_eq!(writes.len(), 1, "{sql}");
            assert_eq!(writes[0].is_dir, expected, "{sql}");
        }
    }

    #[test]
    fn a_file_write_beside_a_table_says_more_is_made() {
        let sql = "LOAD httpfs;\nCREATE TABLE a AS SELECT 1;\nCOPY a TO 'a.csv';";
        let mixed = file_writes(sql).unwrap();
        assert!(mixed.makes_more);
        let (start, end) = mixed.writes[0].range;
        assert!(
            sql[start..end].starts_with("COPY a TO 'a.csv'"),
            "{}",
            &sql[start..end]
        );
        assert_eq!(
            mixed.cut_from(sql).trim_end(),
            "LOAD httpfs;\nCREATE TABLE a AS SELECT 1;"
        );
        let alone = file_writes("LOAD httpfs; SET VARIABLE x = 1; COPY a TO 'a.csv';").unwrap();
        assert!(!alone.makes_more);
        assert!(!alone.may_write_more);
    }

    #[test]
    fn sql_rebuilds_its_tables_only_when_it_replaces_each_unread() {
        for (sql, expected) in [
            ("CREATE OR REPLACE TABLE a AS FROM b", true),
            ("create or replace temp table \"A\" as from b", true),
            (
                "LOAD httpfs; CREATE OR REPLACE TABLE a AS FROM b; COPY a TO 'a.csv'; \
                 CREATE OR REPLACE VIEW c AS SELECT a.n FROM a;",
                true,
            ),
            // arc names a table by its last part, so `clean.a` made from `raw.a`
            // reads as `a` made from itself: a no, which leaves it to Run.
            ("CREATE OR REPLACE TABLE clean.a AS FROM raw.a", false),
            ("CREATE TABLE a AS SELECT 1", false),
            ("CREATE TABLE IF NOT EXISTS a (n INT)", false),
            ("INSERT INTO a VALUES (1)", false),
            ("-- why\nUPDATE a SET n = n + 1", false),
            ("COPY a FROM 'a.csv'", false),
            (
                "CREATE OR REPLACE TABLE a (n INT); INSERT INTO a FROM b",
                false,
            ),
            (
                "CREATE OR REPLACE TABLE a AS FROM a UNION ALL FROM b",
                false,
            ),
            ("CREATE OR REPLACE TABLE main.a AS PIVOT a ON n", false),
            (
                "CREATE OR REPLACE TEMP TABLE m AS FROM a UNION ALL FROM b; \
                 CREATE OR REPLACE TABLE a AS FROM m",
                false,
            ),
            (
                "CREATE OR REPLACE TEMP TABLE m AS WITH a AS (FROM a) FROM a UNION ALL FROM b; \
                 CREATE OR REPLACE TABLE a AS FROM m",
                false,
            ),
            ("CREATE OR REPLACE TABLE a AS FROM query_table('a')", false),
            ("CREATE OR REPLACE TABLE b AS FROM a; TRUNCATE a", false),
            (
                "CREATE OR REPLACE TABLE a AS (WITH a AS (FROM a) FROM a UNION ALL FROM b)",
                false,
            ),
            // `raw` may be the database's own name, so this may be one table.
            ("CREATE OR REPLACE TABLE a AS FROM raw.a", false),
            (
                "CREATE OR REPLACE TABLE a AS SELECT 1; EXPORT DATABASE 'all'",
                true,
            ),
            (
                "EXPORT DATABASE 'all'; CREATE OR REPLACE TABLE a AS SELECT 1",
                false,
            ),
            (
                "CREATE OR REPLACE MACRO f(x) AS x * 2; \
                 CREATE OR REPLACE TABLE t AS SELECT f(n) AS n FROM b; COPY t TO 't.csv'",
                true,
            ),
            (
                "CREATE OR REPLACE MACRO prior() AS TABLE SELECT * FROM totals; \
                 CREATE OR REPLACE TABLE totals AS SELECT * FROM prior() UNION ALL SELECT * FROM new_rows; \
                 COPY totals TO 'totals.csv'",
                false,
            ),
            (
                "CREATE OR REPLACE MACRO dyn() AS TABLE SELECT * FROM query_table('a'); \
                 CREATE OR REPLACE TABLE b AS FROM dyn()",
                false,
            ),
            (
                "CREATE OR REPLACE TEMP TABLE m AS FROM some_extension_fn(\"totals\"); \
                 CREATE OR REPLACE TABLE totals AS FROM m",
                false,
            ),
            (
                "CREATE OR REPLACE TABLE a AS SELECT * FROM some_extension_fn(\"a\")",
                false,
            ),
            ("CREATE OR REPLACE", false),
            ("CREATE OR REPLACE TABLE", false),
            ("SELECT 'unended", false),
        ] {
            assert_eq!(rebuilds(sql), expected, "{sql}");
        }
    }

    #[test]
    fn a_reading_is_kept_by_its_text() {
        let sql = "CREATE OR REPLACE TABLE kept_by_text AS SELECT 1; COPY kept_by_text TO 'k.csv';";
        let first = statements(sql).expect("arc reads it");
        let again = statements(sql).expect("arc reads it");
        assert!(Arc::ptr_eq(&first, &again));
        assert!(
            store()
                .lock()
                .unwrap()
                .get(sql)
                .is_some_and(|entry| entry.expires_at.is_none()),
            "DuckDB-answered readings stay without expiry"
        );

        // A text DuckDB did not answer for is kept with a short expiry so
        // redraws hit the store, and asked for again once that expiry passes.
        let unread = "COPY kept_by_text TO 'unended";
        let reading = statements(unread).expect("arc returns an unread entry");
        assert!(reading.iter().all(|s| s.read_by != "duckdb"));
        let cached_again = statements(unread).expect("cached fallback answers within TTL");
        assert!(Arc::ptr_eq(&reading, &cached_again));
        {
            let mut guard = store().lock().unwrap();
            let entry = guard.get_mut(unread).expect("fallback entry stored");
            assert!(entry.expires_at.is_some());
            entry.expires_at = Some(Instant::now() - Duration::from_secs(1));
        }
        let refreshed = statements(unread).expect("expired fallback asks arc again");
        assert!(!Arc::ptr_eq(&reading, &refreshed));
    }

    #[test]
    fn only_a_reading_duckdb_made_is_remembered() {
        let sql = "SELECT 'remembered only from duckdb'";
        let mut statement = statements("SELECT 1").expect("arc reads it")[0].clone();
        statement.read_by = "brightfield".to_string();
        remember(sql, std::slice::from_ref(&statement));
        assert!(store().lock().unwrap().get(sql).is_none());
    }

    #[test]
    fn sql_without_either_word_may_not_write_a_file() {
        assert!(!may_write_a_file("CREATE TABLE a AS SELECT 1"));
        assert!(may_write_a_file("copy a to 'a.csv'"));
        assert!(may_write_a_file("EXPORT DATABASE 'x'"));
    }
}

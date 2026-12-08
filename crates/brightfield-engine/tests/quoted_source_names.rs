//! A data source's name holding a `"` loads as one view under that exact name.
//!
//! The source DDL puts the spec's name inside a quoted identifier. Without the
//! quote doubled, a name such as `a" AS SELECT 1; CREATE TABLE ...` ends the
//! identifier early and the rest is read as further statements. Each case here
//! runs the emitted DDL against the bundled DuckDB and checks what the catalog
//! holds afterwards, since only executing it shows whether the name stayed one
//! identifier.

use brightfield_spec::{parse_spec, Format};
use brightfield_sql::emit::{emit_all_queries, emit_sources};
use duckdb::Connection;

/// A name that, put into `"..."` unescaped, closes the identifier and runs a
/// `CREATE TABLE` of its own before reopening one for the rest of the DDL.
const HOSTILE: &str = "a\" AS SELECT 1; CREATE TABLE pwned AS SELECT 1; CREATE VIEW \"b";

/// The name in YAML's single-quoted form, which keeps `"` as written.
fn yaml_key(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}

/// Run every source statement of `spec_yaml` on a fresh connection.
fn load(spec_yaml: &str) -> Connection {
    let spec = parse_spec(spec_yaml, Format::Yaml)
        .expect("spec parses")
        .spec;
    let conn = Connection::open_in_memory().expect("in-memory duckdb");
    for ddl in emit_sources(&spec, None).expect("sources emit").statements {
        conn.execute_batch(&ddl.sql).expect("ddl runs");
    }
    conn
}

/// The names of the tables and views in the main schema, sorted.
fn catalog(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT table_name FROM information_schema.tables \
             WHERE table_schema = 'main' ORDER BY table_name",
        )
        .unwrap();
    stmt.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[test]
fn an_inline_source_with_a_quote_in_its_name_is_one_view() {
    let conn = load(&format!(
        "data:\n  {}: [{{ x: 1 }}, {{ x: 5 }}]\nplot:\n- mark: dot\n  data: {{ from: t }}\n  x: x\n",
        yaml_key(HOSTILE)
    ));
    assert_eq!(catalog(&conn), vec![HOSTILE.to_string()]);
    let total: i64 = conn
        .query_row(
            &format!("SELECT sum(x) FROM {}", quoted(HOSTILE)),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(total, 6);
}

#[test]
fn an_inline_column_with_a_quote_in_its_name_keeps_it() {
    let conn = load(
        "data:\n  t: [{ 'a\"b': 1 }, { 'a\"b': 2 }]\nplot:\n- mark: dot\n  data: { from: t }\n  x: x\n",
    );
    let total: i64 = conn
        .query_row("SELECT sum(\"a\"\"b\") FROM t", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 3);
}

#[test]
fn a_query_source_with_a_quote_in_its_name_is_one_view() {
    let conn = load(&format!(
        "data:\n  {}:\n    query: SELECT 7 AS x\nplot:\n- mark: dot\n  data: {{ from: t }}\n  x: x\n",
        yaml_key(HOSTILE)
    ));
    assert_eq!(catalog(&conn), vec![HOSTILE.to_string()]);
}

#[test]
fn a_file_source_with_a_quote_in_its_name_is_one_view() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rows.parquet");
    Connection::open_in_memory()
        .unwrap()
        .execute_batch(&format!(
            "COPY (SELECT 1 AS x UNION ALL SELECT 2) TO '{}' (FORMAT parquet)",
            path.display()
        ))
        .unwrap();
    let conn = load(&format!(
        "data:\n  {}:\n    file: {}\nplot:\n- mark: dot\n  data: {{ from: t }}\n  x: x\n",
        yaml_key(HOSTILE),
        yaml_key(&path.display().to_string())
    ));
    assert_eq!(catalog(&conn), vec![HOSTILE.to_string()]);
}

/// The marks whose lowering reads the source's extent in a subquery of its
/// own, naming the source again there rather than through the plan's `FROM`.
const EXTENT_MARKS: [&str; 4] = [
    "- mark: densityX\n  data: { from: t }\n  x: x\n",
    "- mark: density\n  data: { from: t }\n  x: x\n  y: y\n",
    "- mark: hexbin\n  data: { from: t }\n  x: x\n  y: y\n  fill: { count: }\n",
    "- mark: rectY\n  data: { from: t }\n  x: { bin: x }\n  y: { count: }\n  fill: steelblue\n",
];

#[test]
fn marks_that_read_a_quoted_sources_extent_run_as_one_query() {
    for mark in EXTENT_MARKS {
        let mark = mark.replace("from: t", &format!("from: {}", yaml_key(HOSTILE)));
        let spec_yaml = format!(
            "data:\n  {}: [{{ x: 1, y: 2 }}, {{ x: 3, y: 5 }}, {{ x: 4, y: 1 }}]\nplot:\n{mark}",
            yaml_key(HOSTILE)
        );
        let conn = load(&spec_yaml);
        let spec = parse_spec(&spec_yaml, Format::Yaml)
            .expect("spec parses")
            .spec;
        let query = emit_all_queries(&spec, None)
            .into_iter()
            .next()
            .expect("one mark")
            .unwrap_or_else(|e| panic!("{mark}: lowers: {e}"));
        let rows = conn
            .prepare(&query.sql)
            .and_then(|mut stmt| stmt.query_map([], |_| Ok(())).map(|r| r.count()))
            .unwrap_or_else(|e| panic!("{mark}: query runs: {e}\n{}", query.sql));
        assert!(rows > 0, "{mark}: no rows from {}", query.sql);
        assert_eq!(catalog(&conn), vec![HOSTILE.to_string()], "{mark}");
    }
}

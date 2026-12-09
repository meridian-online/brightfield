//! CSV `columns:`/`types:` struct keys and inline nested object keys are quoted
//! as single-quoted SQL literals with embedded `'` doubled.
//!
//! Without quoting, a key holding a space or punctuation emits invalid SQL, and
//! an unquoted key holding `a: 'VARCHAR'}); CREATE TABLE ...` closes the struct
//! and reader call and runs a second statement. Without doubling `'`, a quoted
//! key holding `a': 'VARCHAR'}); CREATE TABLE ...` does the same. Each test runs
//! the emitted DDL against the bundled DuckDB and inspects the catalog and
//! returned values.

use brightfield_spec::{parse_spec, Format};
use brightfield_sql::emit::emit_sources;
use duckdb::Connection;

/// Breaks out of `{k: v}` if keys are emitted unquoted.
const UNQUOTED_BREAKOUT: &str = "a: 'VARCHAR'}); CREATE TABLE pwned AS SELECT 1; --";

/// Breaks out of `'{k}': v` if keys are single-quoted without doubling `'`.
const QUOTED_BREAKOUT: &str = "a': 'VARCHAR'}); CREATE TABLE pwned AS SELECT 1; --";

/// Format a YAML single-quoted scalar, doubling embedded `'`.
fn yaml_single(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Format a DuckDB double-quoted identifier, doubling embedded `"`.
fn quoted_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Run every source statement of `spec_yaml` on a fresh in-memory DuckDB.
fn load(spec_yaml: &str) -> Connection {
    let spec = parse_spec(spec_yaml, Format::Yaml)
        .expect("spec parses")
        .spec;
    let conn = Connection::open_in_memory().expect("in-memory duckdb");
    for ddl in emit_sources(&spec, None).expect("sources emit").statements {
        conn.execute_batch(&ddl.sql)
            .unwrap_or_else(|e| panic!("ddl runs: {e}\n{}", ddl.sql));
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

#[test]
fn csv_columns_keys_with_spaces_quotes_and_breakout_stay_one_view() {
    let dir = tempfile::tempdir().unwrap();
    let csv_path = dir.path().join("items.csv");
    std::fs::write(&csv_path, "alpha,42,ok,fine\nbeta,8,done,good\n").unwrap();

    let spec_yaml = format!(
        "data:\n  items:\n    file: {}\n    header: false\n    columns:\n      'first col': VARCHAR\n      'user''s id': INTEGER\n      {}: VARCHAR\n      {}: VARCHAR\nplot:\n- mark: dot\n  data: {{ from: items }}\n  x: 'first col'\n",
        yaml_single(&csv_path.display().to_string()),
        yaml_single(UNQUOTED_BREAKOUT),
        yaml_single(QUOTED_BREAKOUT),
    );
    let conn = load(&spec_yaml);

    assert_eq!(catalog(&conn), vec!["items".to_string()]);
    let total: i64 = conn
        .query_row("SELECT sum(\"user's id\") FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 50);

    let (unquoted_val, quoted_val): (String, String) = conn
        .query_row(
            &format!(
                "SELECT {}, {} FROM items WHERE \"first col\" = 'alpha'",
                quoted_ident(UNQUOTED_BREAKOUT),
                quoted_ident(QUOTED_BREAKOUT),
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(unquoted_val, "ok");
    assert_eq!(quoted_val, "fine");
}

#[test]
fn csv_types_keys_with_spaces_quotes_and_breakout_override_column_types() {
    let dir = tempfile::tempdir().unwrap();
    let csv_path = dir.path().join("codes.csv");
    let header = format!(
        "\"first col\",\"user's code\",\"{}\",\"{}\"\n",
        UNQUOTED_BREAKOUT.replace('"', "\"\""),
        QUOTED_BREAKOUT.replace('"', "\"\""),
    );
    std::fs::write(&csv_path, format!("{header}a,007,008,009\n")).unwrap();

    let spec_yaml = format!(
        "data:\n  codes:\n    file: {}\n    types:\n      'user''s code': VARCHAR\n      {}: VARCHAR\n      {}: VARCHAR\nplot:\n- mark: dot\n  data: {{ from: codes }}\n  x: 'first col'\n",
        yaml_single(&csv_path.display().to_string()),
        yaml_single(UNQUOTED_BREAKOUT),
        yaml_single(QUOTED_BREAKOUT),
    );
    let conn = load(&spec_yaml);

    assert_eq!(catalog(&conn), vec!["codes".to_string()]);
    // Leading zeros only survive if DuckDB applied the VARCHAR type override
    // rather than auto-detecting the columns as integers.
    let (user_code, unquoted_code, quoted_code): (String, String, String) = conn
        .query_row(
            &format!(
                "SELECT \"user's code\", {}, {} FROM codes",
                quoted_ident(UNQUOTED_BREAKOUT),
                quoted_ident(QUOTED_BREAKOUT),
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(user_code, "007");
    assert_eq!(unquoted_code, "008");
    assert_eq!(quoted_code, "009");
}

#[test]
fn inline_nested_object_keys_with_spaces_quotes_and_breakout_stay_one_view() {
    let spec_yaml = format!(
        "data:\n  rows:\n    - id: 1\n      meta:\n        'first key': hello\n        'user''s tag': world\n        {}: 7\n        {}: {{ 'inner''s val': 99 }}\nplot:\n- mark: dot\n  data: {{ from: rows }}\n  x: id\n",
        yaml_single(UNQUOTED_BREAKOUT),
        yaml_single(QUOTED_BREAKOUT),
    );
    let conn = load(&spec_yaml);

    assert_eq!(catalog(&conn), vec!["rows".to_string()]);
    let (first, tag, unquoted_val, inner): (String, String, i64, i64) = conn
        .query_row(
            &format!(
                "SELECT meta.\"first key\", meta.\"user's tag\", meta.{}, meta.{}.\"inner's val\" FROM rows",
                quoted_ident(UNQUOTED_BREAKOUT),
                quoted_ident(QUOTED_BREAKOUT),
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(first, "hello");
    assert_eq!(tag, "world");
    assert_eq!(unquoted_val, 7);
    assert_eq!(inner, 99);
}

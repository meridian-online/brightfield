//! A column name holding a `"` stays one identifier through every mark lowerer
//! and through pre-aggregation cube derivation.
//!
//! Lowerers emit column names inside quoted SQL identifiers (`"..."`). Without
//! doubling any `"` inside the name, a column such as `x" AS a; CREATE TABLE
//! pwned AS SELECT 1; SELECT "b` ends the identifier early and either breaks
//! the mark's query or injects further SQL. Each test here runs the emitted
//! SQL against the bundled DuckDB and verifies both that the query executes
//! cleanly over the quoted columns and that the catalog stays unchanged.

use brightfield_engine::{Engine, Extensions, LoadOptions};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::cube::derive_cube;
use brightfield_sql::emit::{emit_all_queries, emit_query_keyed, emit_sources, lower_mark_plan};
use brightfield_sql::ir::{Predicate, ScalarValue};
use brightfield_sql::lower::{GeometryKey, SourceFacts};
use duckdb::Connection;
use indexmap::IndexMap;

const HOSTILE_X: &str = "x\" AS a; CREATE TABLE pwned AS SELECT 1; SELECT \"b";
const HOSTILE_Y: &str = "y\" AS c; CREATE TABLE pwned AS SELECT 1; SELECT \"d";
const HOSTILE_CAT: &str = "g\" AS e; CREATE TABLE pwned AS SELECT 1; SELECT \"f";
const HOSTILE_VAL: &str = "v\" AS g; CREATE TABLE pwned AS SELECT 1; SELECT \"h";
const HOSTILE_GEOM: &str = "geom\" AS i; CREATE TABLE pwned AS SELECT 1; SELECT \"j";

/// YAML single-quoted string preserving `"` verbatim.
fn yaml_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// SQL double-quoted identifier with embedded `"` doubled.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Load a spec's data sources into a fresh in-memory DuckDB connection.
fn load_sources(spec_yaml: &str) -> Connection {
    let spec = parse_spec(spec_yaml, Format::Yaml)
        .expect("spec parses")
        .spec;
    let conn = Connection::open_in_memory().expect("in-memory duckdb");
    for ddl in emit_sources(&spec, None).expect("sources emit").statements {
        conn.execute_batch(&ddl.sql).expect("ddl runs");
    }
    conn
}

/// Sorted table/view names in the main schema.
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

/// Run a query in DuckDB, returning `(row_count, column_names)`.
fn run_query(conn: &Connection, sql: &str, label: &str) -> (usize, Vec<String>) {
    let mut stmt = conn
        .prepare(sql)
        .unwrap_or_else(|e| panic!("{label}: prepare failed: {e}\nSQL: {sql}"));
    let mut rows = stmt
        .query([])
        .unwrap_or_else(|e| panic!("{label}: query failed: {e}\nSQL: {sql}"));
    let col_names = rows.as_ref().expect("statement ref").column_names();
    let mut count = 0usize;
    while rows
        .next()
        .unwrap_or_else(|e| panic!("{label}: row read failed: {e}\nSQL: {sql}"))
        .is_some()
    {
        count += 1;
    }
    (count, col_names)
}

/// Inline numeric + categorical data source using all four hostile column names.
fn numeric_data_yaml() -> String {
    let x = yaml_str(HOSTILE_X);
    let y = yaml_str(HOSTILE_Y);
    let cat = yaml_str(HOSTILE_CAT);
    let val = yaml_str(HOSTILE_VAL);
    format!(
        "data:\n  t:\n\
         \x20   - {{ {x}: 1, {y}: 2, {cat}: 'alpha', {val}: 10 }}\n\
         \x20   - {{ {x}: 2, {y}: 4, {cat}: 'alpha', {val}: 20 }}\n\
         \x20   - {{ {x}: 3, {y}: 5, {cat}: 'beta', {val}: 30 }}\n\
         \x20   - {{ {x}: 4, {y}: 9, {cat}: 'beta', {val}: 40 }}\n"
    )
}

/// Emit and execute every mark in `spec_yaml`, asserting each produces rows and
/// leaves only `expected_catalog` in `main`.
fn run_all_marks(spec_yaml: &str, expected_catalog: &[&str]) -> Vec<(usize, Vec<String>)> {
    let conn = load_sources(spec_yaml);
    let spec = parse_spec(spec_yaml, Format::Yaml)
        .expect("spec parses")
        .spec;
    let queries = emit_all_queries(&spec, None);
    assert!(!queries.is_empty(), "expected at least one mark");
    let mut results = Vec::with_capacity(queries.len());
    for (idx, q) in queries.into_iter().enumerate() {
        let emitted = q.unwrap_or_else(|e| panic!("mark {idx} failed to lower: {e}"));
        let (rows, cols) = run_query(&conn, &emitted.sql, &format!("mark {idx}"));
        assert!(
            rows > 0,
            "mark {idx} returned no rows\nSQL: {}",
            emitted.sql
        );
        results.push((rows, cols));
    }
    let expected: Vec<String> = expected_catalog.iter().map(|s| (*s).to_string()).collect();
    assert_eq!(catalog(&conn), expected);
    results
}

#[test]
fn density_lowerers_escape_quoted_column_names() {
    let x = yaml_str(HOSTILE_X);
    let y = yaml_str(HOSTILE_Y);
    let spec_yaml = format!(
        "{}plot:\n\
         - mark: densityX\n  data: {{ from: t }}\n  x: {x}\n\
         - mark: densityY\n  data: {{ from: t }}\n  y: {y}\n\
         - mark: density\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n\
         - mark: raster\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n\
         - mark: heatmap\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n\
         - mark: contour\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n",
        numeric_data_yaml()
    );
    let results = run_all_marks(&spec_yaml, &["t"]);
    assert!(results[0].1.iter().any(|c| c == HOSTILE_X));
    assert!(results[1].1.iter().any(|c| c == HOSTILE_Y));
    for (_, cols) in &results[2..] {
        assert!(cols.iter().any(|c| c == HOSTILE_X));
        assert!(cols.iter().any(|c| c == HOSTILE_Y));
    }
}

#[test]
fn hexbin_lowerer_escapes_quoted_column_names() {
    let x = yaml_str(HOSTILE_X);
    let y = yaml_str(HOSTILE_Y);
    let val = yaml_str(HOSTILE_VAL);
    let spec_yaml = format!(
        "{}plot:\n\
         - mark: hexbin\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n  fill: {{ count: }}\n\
         - mark: hexbin\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n  fill: {{ avg: {val} }}\n",
        numeric_data_yaml()
    );
    let results = run_all_marks(&spec_yaml, &["t"]);
    assert!(results[0].1.iter().any(|c| c == HOSTILE_X));
    assert!(results[0].1.iter().any(|c| c == HOSTILE_Y));
    assert!(results[1].1.iter().any(|c| c == HOSTILE_VAL));
}

#[test]
fn regression_lowerer_escapes_quoted_column_names() {
    let x = yaml_str(HOSTILE_X);
    let y = yaml_str(HOSTILE_Y);
    let cat = yaml_str(HOSTILE_CAT);
    let spec_yaml = format!(
        "{}plot:\n\
         - mark: regressionY\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n\
         - mark: regressionX\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n\
         - mark: regressionY\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n  stroke: {cat}\n",
        numeric_data_yaml()
    );
    let results = run_all_marks(&spec_yaml, &["t"]);
    assert_eq!(results[0].0, 1);
    assert_eq!(results[1].0, 1);
    assert_eq!(results[2].0, 2);
    assert!(results[2].1.iter().any(|c| c == HOSTILE_CAT));
}

#[test]
fn rect_lowerer_escapes_quoted_column_names() {
    let x = yaml_str(HOSTILE_X);
    let y = yaml_str(HOSTILE_Y);
    let cat = yaml_str(HOSTILE_CAT);
    let spec_yaml = format!(
        "{}vconcat:\n\
         - plot:\n\
         \x20 - mark: rectY\n\
         \x20   data: {{ from: t }}\n\
         \x20   x: {{ bin: {x} }}\n\
         \x20   y: {{ count: }}\n\
         \x20   fill: {cat}\n\
         - plot:\n\
         \x20 - mark: rectX\n\
         \x20   data: {{ from: t }}\n\
         \x20   y: {{ bin: {y} }}\n\
         \x20   x: {{ count: }}\n\
         \x20   fill: {cat}\n\
         \x20 stackOffset: normalize\n",
        numeric_data_yaml()
    );
    let results = run_all_marks(&spec_yaml, &["t"]);
    assert!(results[0].1.iter().any(|c| c == HOSTILE_X));
    assert!(results[0].1.iter().any(|c| c == HOSTILE_CAT));
    assert!(results[1].1.iter().any(|c| c == HOSTILE_Y));
    assert!(results[1].1.iter().any(|c| c == HOSTILE_CAT));
}

#[test]
fn bar_lowerer_escapes_quoted_column_names() {
    let cat = yaml_str(HOSTILE_CAT);
    let val = yaml_str(HOSTILE_VAL);
    let spec_yaml = format!(
        "{}plot:\n\
         - mark: barX\n  data: {{ from: t }}\n  x: {val}\n  y: {cat}\n  sort: {{ y: -x, limit: 2 }}\n\
         - mark: barX\n  data: {{ from: t }}\n  x: {{ sum: {val} }}\n  y: {cat}\n  sort: {{ y: -x, limit: 2 }}\n\
         - mark: barY\n  data: {{ from: t }}\n  x: {cat}\n  y: {{ count: }}\n",
        numeric_data_yaml()
    );
    let results = run_all_marks(&spec_yaml, &["t"]);
    // The limit keeps two categories, each with both of its rows.
    assert_eq!(results[0].0, 4);
    assert_eq!(results[1].0, 2);
    assert!(results[1].1.iter().any(|c| c == HOSTILE_CAT));
    assert!(results[1].1.iter().any(|c| c == HOSTILE_VAL));
    assert_eq!(results[2].0, 2);
    assert!(results[2].1.iter().any(|c| c == HOSTILE_CAT));
}

#[test]
fn cell_lowerer_escapes_quoted_column_names() {
    let x = yaml_str(HOSTILE_X);
    let cat = yaml_str(HOSTILE_CAT);
    let val = yaml_str(HOSTILE_VAL);
    let spec_yaml = format!(
        "{}plot:\n\
         - mark: cell\n  data: {{ from: t }}\n  x: {cat}\n  y: {x}\n  fill: {{ count: }}\n\
         - mark: cell\n  data: {{ from: t }}\n  x: {cat}\n  y: {x}\n  fill: {{ avg: {val} }}\n",
        numeric_data_yaml()
    );
    let results = run_all_marks(&spec_yaml, &["t"]);
    assert!(results[0].1.iter().any(|c| c == HOSTILE_CAT));
    assert!(results[0].1.iter().any(|c| c == HOSTILE_X));
    assert!(results[1].1.iter().any(|c| c == HOSTILE_VAL));
}

#[test]
fn geo_lowerer_escapes_quoted_column_names() {
    let geom = yaml_str(HOSTILE_GEOM);
    let val = yaml_str(HOSTILE_VAL);
    let key_col = yaml_str(HOSTILE_CAT);
    let shape_key = yaml_str(HOSTILE_X);
    let poly_a = "'{\"type\":\"Polygon\",\"coordinates\":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}'";
    let poly_b = "'{\"type\":\"Polygon\",\"coordinates\":[[[2,0],[3,0],[3,1],[2,1],[2,0]]]}'";

    // Non-aggregating custom geometry column and portable aggregating geo.
    let portable_yaml = format!(
        "data:\n  areas:\n\
         \x20   - {{ {geom}: {poly_a}, {val}: 5 }}\n\
         \x20   - {{ {geom}: {poly_b}, {val}: 9 }}\n\
         plot:\n\
         - mark: geo\n  data: {{ from: areas }}\n  geometry: {geom}\n\
         - mark: geo\n  data: {{ from: areas }}\n  geometry: {geom}\n  fill: {{ sum: {val} }}\n"
    );
    let results = run_all_marks(&portable_yaml, &["areas"]);
    assert_eq!(results[0].0, 2);
    assert!(results[0].1.iter().any(|c| c == "geom"));
    assert_eq!(results[1].0, 2);
    assert!(results[1].1.iter().any(|c| c == HOSTILE_VAL));

    // Keyed aggregating geo with quotes in every table and column identifier.
    let keyed_yaml = format!(
        "data:\n  shapes:\n\
         \x20   - {{ geom: {poly_a}, {shape_key}: 'A', name: 'Alpha' }}\n\
         \x20   - {{ geom: {poly_b}, {shape_key}: 'B', name: 'Beta' }}\n\
         \x20 rows:\n\
         \x20   - {{ {key_col}: 'A', {val}: 12 }}\n\
         \x20   - {{ {key_col}: 'A', {val}: 8 }}\n\
         plot:\n\
         - mark: geo\n  data: {{ from: rows }}\n  fill: {{ sum: {val} }}\n"
    );
    let conn = load_sources(&keyed_yaml);
    let spec = parse_spec(&keyed_yaml, Format::Yaml)
        .expect("spec parses")
        .spec;
    let mut keys = IndexMap::new();
    keys.insert(
        "rows".to_string(),
        GeometryKey {
            key: HOSTILE_CAT.to_string(),
            shapes: "shapes".to_string(),
            shapes_key: HOSTILE_X.to_string(),
        },
    );
    let facts = SourceFacts {
        geometry_keys: keys,
        ..SourceFacts::default()
    };
    let emitted = emit_query_keyed(&spec, 0, None, None, &[], None, &facts).expect("keyed lowers");
    let (rows, cols) = run_query(&conn, &emitted.sql, "keyed geo");
    assert_eq!(rows, 2);
    assert!(cols.iter().any(|c| c == HOSTILE_X));
    assert!(cols.iter().any(|c| c == HOSTILE_VAL));
    assert_eq!(
        catalog(&conn),
        vec!["rows".to_string(), "shapes".to_string()]
    );
}

#[test]
fn simple_lowerer_and_line_marks_escape_quoted_column_names() {
    let x = yaml_str(HOSTILE_X);
    let y = yaml_str(HOSTILE_Y);
    let spec_yaml = format!(
        "{}plot:\n\
         - mark: line\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n\
         - mark: lineY\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n\
         - mark: dot\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n",
        numeric_data_yaml()
    );
    let results = run_all_marks(&spec_yaml, &["t"]);
    for (rows, cols) in results {
        assert_eq!(rows, 4);
        assert!(cols.iter().any(|c| c == HOSTILE_X));
        assert!(cols.iter().any(|c| c == HOSTILE_Y));
    }
}

#[test]
fn cube_derivation_and_execution_preserve_quoted_column_names() {
    let x = yaml_str(HOSTILE_X);
    let y = yaml_str(HOSTILE_Y);
    let cat = yaml_str(HOSTILE_CAT);
    let val = yaml_str(HOSTILE_VAL);
    let spec_yaml = format!(
        "{}plot:\n\
         - mark: barX\n  data: {{ from: t }}\n  x: {{ sum: {val} }}\n  y: {cat}\n  sort: {{ y: -x }}\n\
         - mark: regressionY\n  data: {{ from: t }}\n  x: {x}\n  y: {y}\n  stroke: {cat}\n\
         - mark: densityX\n  data: {{ from: t }}\n  x: {x}\n\
         - mark: cell\n  data: {{ from: t }}\n  x: {cat}\n  y: {x}\n  fill: {{ avg: {val} }}\n\
         - mark: rectY\n  data: {{ from: t }}\n  x: {{ bin: {x} }}\n  y: {{ count: }}\n  fill: steelblue\n",
        numeric_data_yaml()
    );
    let conn = load_sources(&spec_yaml);
    let spec = parse_spec(&spec_yaml, Format::Yaml)
        .expect("spec parses")
        .spec;
    let direct_queries = emit_all_queries(&spec, None);
    let active = Predicate::Interval {
        column: quoted(HOSTILE_X),
        lo: ScalarValue::Float(1.0),
        hi: ScalarValue::Float(4.0),
        meta: None,
    };

    for (mark_idx, cube_table) in [
        (0, "cube_bar"),
        (1, "cube_regr"),
        (2, "cube_density"),
        (3, "cube_cell"),
        (4, "cube_rect"),
    ] {
        let direct_sql = direct_queries[mark_idx]
            .as_ref()
            .expect("direct query lowers")
            .sql
            .as_str();
        let (direct_rows, direct_cols) =
            run_query(&conn, direct_sql, &format!("direct mark {mark_idx}"));

        let (plan, _) = lower_mark_plan(&spec, mark_idx).expect("mark lowers");
        let derivation = derive_cube(&plan, &active, None)
            .unwrap_or_else(|| panic!("mark {mark_idx} should derive a cube"));
        let centers: Vec<f64> = match derivation.probe_sql() {
            Some(probe) => {
                let mut stmt = conn.prepare(probe).expect("probe prepares");
                let col_count = stmt.column_count();
                stmt.query_row([], |row| {
                    (0..col_count).map(|i| row.get::<_, f64>(i)).collect()
                })
                .expect("probe runs")
            }
            None => Vec::new(),
        };
        let sqls = derivation.finalize(&centers).expect("cube finalises");
        // Matches preagg.rs, which materialises the cube with `execute_batch`.
        let create = format!(
            "CREATE TEMP TABLE \"{cube_table}\" AS {}",
            sqls.build_select
        );
        conn.execute_batch(&create)
            .unwrap_or_else(|e| panic!("mark {mark_idx}: cube build failed: {e}\nSQL: {create}"));
        let requery = sqls
            .query_select(cube_table)
            .expect("cube re-query renders");
        let (rows, cols) = run_query(&conn, &requery, &format!("cube mark {mark_idx}"));
        assert!(rows > 0, "mark {mark_idx} cube returned no rows");
        assert_eq!(
            rows, direct_rows,
            "mark {mark_idx} row count matches direct"
        );
        assert_eq!(cols, direct_cols, "mark {mark_idx} schema matches direct");
    }

    // Check the catalog holds the cube tables and source view, without `pwned`.
    assert_eq!(
        catalog(&conn),
        vec![
            "cube_bar".to_string(),
            "cube_cell".to_string(),
            "cube_density".to_string(),
            "cube_rect".to_string(),
            "cube_regr".to_string(),
            "t".to_string(),
        ]
    );
}

#[test]
fn engine_executes_quoted_column_marks_on_built_in_session_without_side_effects() {
    let x = "x\" AS a; SET autoinstall_known_extensions = true; SELECT \"b";
    let y = "y\" AS c; SET autoinstall_known_extensions = true; SELECT \"d";
    let cat = "g\" AS e; SET autoinstall_known_extensions = true; SELECT \"f";
    let x_y = yaml_str(x);
    let y_y = yaml_str(y);
    let cat_y = yaml_str(cat);
    let spec_yaml = format!(
        "data:\n  t:\n\
         \x20   - {{ {x_y}: 1, {y_y}: 2, {cat_y}: 'a' }}\n\
         \x20   - {{ {x_y}: 3, {y_y}: 5, {cat_y}: 'b' }}\n\
         plot:\n\
         - mark: densityX\n  data: {{ from: t }}\n  x: {x_y}\n\
         - mark: hexbin\n  data: {{ from: t }}\n  x: {x_y}\n  y: {y_y}\n  fill: {{ count: }}\n\
         - mark: regressionY\n  data: {{ from: t }}\n  x: {x_y}\n  y: {y_y}\n  stroke: {cat_y}\n\
         - mark: barX\n  data: {{ from: t }}\n  x: {{ sum: {y_y} }}\n  y: {cat_y}\n  sort: {{ y: -x }}\n"
    );
    let options = LoadOptions {
        extensions: Extensions::BuiltIn,
        ..LoadOptions::default()
    };
    let parsed = parse_spec(&spec_yaml, Format::Yaml).expect("spec parses");
    let analysis = analyse_spec(&parsed.spec).expect("spec analyses");
    let mut session = Engine::new()
        .load_spec_with(parsed.spec, analysis, None, &options)
        .expect("spec loads")
        .session;
    for (idx, result) in session.execute_all().into_iter().enumerate() {
        let batches = result.unwrap_or_else(|e| panic!("mark {idx} failed in engine: {e}"));
        let total_rows: usize = batches.iter().map(|b| b.num_rows()).sum();
        assert!(total_rows > 0, "mark {idx} returned no rows");
    }
    assert_eq!(
        session
            .duckdb_setting("autoinstall_known_extensions")
            .expect("setting reads"),
        "false"
    );
}

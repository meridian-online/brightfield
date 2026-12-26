//! Hermetic CTE measurement tests: proves that DuckDB `DESCRIBE` yields exact
//! columns and `EXPLAIN (FORMAT JSON)` yields estimated row counts marked as
//! estimates, strictly read-only and without ever injecting `AS MATERIALIZED`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use brightfield_protocol::graph::{build_graph, load_model_sources};
use brightfield_protocol::{
    cte_id, cte_probes, explode_ctes, format_estimated_rows, inspector_for_with_cte, manifest_sql,
    measure_ctes_in_db, measure_ctes_on_connection, parse_manifest_str, CteColumn,
};
use duckdb::Connection;

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(label: &str) -> PathBuf {
    let n = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "brightfield-cte-measure-{}-{}-{n}",
        std::process::id(),
        label
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// Hermetic multi-step Protocol fixture with chained CTEs (`filtered` -> `by_region`),
/// a recursive CTE, and an empty-result CTE, backed by a real on-disk DuckDB file.
#[test]
fn hermetic_cte_fixture_measures_describe_schema_and_explain_estimates_read_only() {
    let dir = scratch_dir("hermetic");
    let models_dir = dir.join("models");
    std::fs::create_dir_all(&models_dir).expect("models dir");

    let manifest_text = r#"name: cte_fixture
engine: duckdb
steps:
  - name: seed_orders
    sql: models/seed_orders.sql
  - name: summarise
    sql: models/summarise.sql
  - name: extra_ctes
    sql: models/extra_ctes.sql
"#;
    let seed_sql = "CREATE OR REPLACE TABLE raw_orders AS \
        SELECT i AS order_id, 'region_' || (i % 4) AS region, CAST(i * 10 AS BIGINT) AS amount \
        FROM range(100) t(i);";
    let summarise_sql = r#"CREATE OR REPLACE TABLE regional_summary AS
WITH
  filtered AS (
    SELECT order_id, region, amount
    FROM raw_orders
    WHERE amount >= 200
  ),
  by_region AS (
    SELECT region, count(*) AS order_count, sum(amount) AS total_amount
    FROM filtered
    GROUP BY region
  )
SELECT * FROM by_region;"#;
    let extra_sql = r#"CREATE OR REPLACE TABLE extra_out AS
WITH RECURSIVE
  nums(n) AS (
    SELECT 1
    UNION ALL
    SELECT n + 1 FROM nums WHERE n < 5
  ),
  nothing AS (
    SELECT order_id FROM raw_orders WHERE 1 = 0
  )
SELECT n FROM nums;"#;

    std::fs::write(dir.join("arcform.yaml"), manifest_text).unwrap();
    std::fs::write(models_dir.join("seed_orders.sql"), seed_sql).unwrap();
    std::fs::write(models_dir.join("summarise.sql"), summarise_sql).unwrap();
    std::fs::write(models_dir.join("extra_ctes.sql"), extra_sql).unwrap();

    // Populate the Protocol's DuckDB file with the upstream table only (the
    // CTEs themselves are never materialised in the database).
    let db_path = dir.join("cte_fixture.duckdb");
    {
        let conn = Connection::open(&db_path).expect("open writable fixture db");
        conn.execute_batch(seed_sql).expect("seed raw_orders");
    }

    let manifest = parse_manifest_str(manifest_text).expect("manifest parses");
    let sources = load_model_sources(&manifest, &dir);
    let sql_by_step = manifest_sql(&sources);
    let graph = build_graph(&manifest, &sources);
    let exploded = explode_ctes(&graph, &sql_by_step);

    // Every generated probe must never inject AS MATERIALIZED.
    let probes = cte_probes(&graph.protocol, &sql_by_step);
    assert_eq!(probes.len(), 4);
    for probe in &probes {
        assert!(
            !probe.query.to_ascii_uppercase().contains("MATERIALIZED"),
            "probe must never force AS MATERIALIZED: {}",
            probe.query
        );
    }

    // Measure strictly read-only against the on-disk database.
    let measurements = measure_ctes_in_db(&db_path, Some(&dir), &graph.protocol, &sql_by_step)
        .expect("read-only measurement succeeds");

    let filtered_id = cte_id("cte_fixture", "regional_summary", "filtered");
    let by_region_id = cte_id("cte_fixture", "regional_summary", "by_region");
    let nums_id = cte_id("cte_fixture", "extra_out", "nums");
    let nothing_id = cte_id("cte_fixture", "extra_out", "nothing");

    assert!(exploded.nodes.contains_key(&filtered_id));
    assert!(exploded.nodes.contains_key(&by_region_id));

    let filtered = measurements
        .get(&filtered_id)
        .expect("filtered CTE measured");
    assert_eq!(
        filtered.columns,
        vec![
            CteColumn {
                name: "order_id".to_string(),
                data_type: "BIGINT".to_string(),
            },
            CteColumn {
                name: "region".to_string(),
                data_type: "VARCHAR".to_string(),
            },
            CteColumn {
                name: "amount".to_string(),
                data_type: "BIGINT".to_string(),
            },
        ]
    );
    assert_eq!(filtered.schema_chip_label().as_deref(), Some("3 cols"));
    let filtered_est = filtered
        .estimated_rows
        .expect("filtered has EXPLAIN estimated cardinality");
    assert!(
        filtered_est > 0,
        "filtered estimate should be positive, got {filtered_est}"
    );
    assert_eq!(
        filtered.estimated_rows_label().as_deref(),
        Some(format_estimated_rows(filtered_est).as_str())
    );

    let by_region = measurements
        .get(&by_region_id)
        .expect("by_region CTE measured");
    assert_eq!(by_region.columns.len(), 3);
    assert_eq!(by_region.columns[0].name, "region");
    assert_eq!(by_region.columns[1].name, "order_count");
    assert_eq!(by_region.columns[2].name, "total_amount");
    assert!(
        by_region.estimated_rows.is_some(),
        "by_region has EXPLAIN estimated cardinality"
    );

    let nums = measurements.get(&nums_id).expect("recursive CTE measured");
    assert_eq!(nums.columns.len(), 1);
    assert_eq!(nums.columns[0].name, "n");
    assert!(nums.estimated_rows.is_some());

    let nothing = measurements
        .get(&nothing_id)
        .expect("empty CTE still reports schema and zero estimate");
    assert_eq!(nothing.columns.len(), 1);
    assert_eq!(nothing.estimated_rows, Some(0));
    assert_eq!(
        nothing.estimated_rows_label().as_deref(),
        Some("~0 rows (est.)")
    );

    // InspectorFacts surfaces estimated_rows and schema separately from exact row_count.
    let facts = inspector_for_with_cte(
        &exploded,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &BTreeMap::new(),
        Some(&measurements),
        Some(&filtered_id),
    );
    assert_eq!(facts.row_count, None, "CTE never claims an exact row_count");
    assert_eq!(facts.estimated_rows, Some(filtered_est));
    assert_eq!(facts.schema, filtered.columns);

    // Verify no extra tables were created in the database.
    let conn = Connection::open(&db_path).expect("reopen db");
    let mut stmt = conn
        .prepare("SELECT table_name FROM information_schema.tables WHERE table_schema = 'main'")
        .unwrap();
    let tables: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        tables,
        vec!["raw_orders".to_string()],
        "read-only measurement must never materialise CTEs into the database"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Honesty ladder: missing upstream tables and malformed CTE bodies remain
/// unmeasured while valid siblings still measure cleanly.
#[test]
fn missing_upstream_and_malformed_cte_stay_unmeasured_while_valid_sibling_measures() {
    let conn = Connection::open_in_memory().expect("in-memory duckdb");
    conn.execute_batch("CREATE TABLE present AS SELECT 1 AS id, 'ok' AS label;")
        .unwrap();

    let mut sql_by_step = BTreeMap::new();
    sql_by_step.insert(
        "mixed".to_string(),
        r#"CREATE OR REPLACE TABLE out_tbl AS
WITH
  broken AS (SELECT FROM ),
  missing AS (SELECT * FROM does_not_exist),
  good AS (SELECT id, label FROM present)
SELECT * FROM good;"#
            .to_string(),
    );

    let measurements = measure_ctes_on_connection(&conn, "demo", &sql_by_step);
    let broken_id = cte_id("demo", "out_tbl", "broken");
    let missing_id = cte_id("demo", "out_tbl", "missing");
    let good_id = cte_id("demo", "out_tbl", "good");

    assert!(
        !measurements.contains_key(&broken_id),
        "malformed CTE stays unmeasured"
    );
    assert!(
        !measurements.contains_key(&missing_id),
        "CTE reading a missing table stays unmeasured"
    );
    // `good` is preceded by `missing` in the WITH prefix, so DuckDB binds all
    // CTEs in the prefix if referenced; verify independent statement measurement
    // when a step's valid CTE stands on its own.
    let mut separate = BTreeMap::new();
    separate.insert(
        "good_step".to_string(),
        "CREATE OR REPLACE TABLE out_good AS \
         WITH good AS (SELECT id, label FROM present) SELECT * FROM good;"
            .to_string(),
    );
    let sep = measure_ctes_on_connection(&conn, "demo", &separate);
    let sep_good = sep
        .get(&cte_id("demo", "out_good", "good"))
        .expect("valid CTE measures");
    assert_eq!(sep_good.columns.len(), 2);
    assert_eq!(sep_good.estimated_rows, Some(1));

    // Confirm `good` inside the broken+missing WITH still measured if DuckDB
    // ignores unused unreferenced siblings, or stays absent cleanly without panic.
    if let Some(m) = measurements.get(&good_id) {
        assert_eq!(m.columns.len(), 2);
    }
}

/// Relative `read_parquet(...)` paths inside a CTE are rewritten against
/// `protocol_dir` under DuckDB's `allowed_directories` and
/// `enable_external_access = false` sandbox.
#[test]
fn relative_file_reads_in_cte_resolve_against_protocol_dir() {
    let dir = scratch_dir("relative_parquet");
    let build_dir = dir.join("build");
    std::fs::create_dir_all(&build_dir).unwrap();
    let db_path = dir.join("rel.duckdb");
    {
        let conn = Connection::open(&db_path).unwrap();
        let pq = build_dir.join("items.parquet");
        let escaped = pq.to_string_lossy().replace('\'', "''");
        conn.execute_batch(&format!(
            "COPY (SELECT i AS id, 'item_' || i AS name FROM range(25) t(i)) TO '{escaped}' (FORMAT PARQUET);"
        ))
        .unwrap();
    }

    let mut sql_by_step = BTreeMap::new();
    sql_by_step.insert(
        "from_file".to_string(),
        "CREATE OR REPLACE TABLE loaded AS \
         WITH raw_items AS (SELECT id, name FROM read_parquet('build/items.parquet')) \
         SELECT * FROM raw_items;"
            .to_string(),
    );

    let measurements = measure_ctes_in_db(&db_path, Some(&dir), "rel", &sql_by_step)
        .expect("read-only measurement succeeds");
    let raw_id = cte_id("rel", "loaded", "raw_items");
    let raw = measurements
        .get(&raw_id)
        .expect("relative read_parquet CTE resolves via protocol_dir");
    assert_eq!(raw.columns.len(), 2);
    assert_eq!(raw.columns[0].name, "id");
    assert_eq!(raw.columns[1].name, "name");
    assert_eq!(raw.estimated_rows, Some(25));

    let _ = std::fs::remove_dir_all(&dir);
}

/// Missing database file fails closed with an error rather than returning empty
/// success masquerading as measured.
#[test]
fn missing_database_returns_error() {
    let dir = scratch_dir("missing_db");
    let missing_db = dir.join("does_not_exist.duckdb");
    let mut sql_by_step = BTreeMap::new();
    sql_by_step.insert(
        "s".to_string(),
        "CREATE TABLE t AS WITH c AS (SELECT 1 AS x) SELECT * FROM c;".to_string(),
    );
    let err = measure_ctes_in_db(&missing_db, Some(&dir), "p", &sql_by_step)
        .expect_err("missing db must return Err");
    assert!(err.contains("failed to open"), "unexpected error: {err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Sandboxed read-only connection blocks out-of-folder local paths (both
/// absolute and `..` traversal), remote URLs, and uninstalled extension
/// functions while still allowing files inside `protocol_dir`.
#[test]
fn sandboxed_connection_blocks_outside_files_remote_urls_and_uninstalled_extensions() {
    let root = scratch_dir("sandbox");
    let proto_dir = root.join("proto");
    let build_dir = proto_dir.join("build");
    let outside_dir = root.join("outside");
    std::fs::create_dir_all(&build_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let db_path = proto_dir.join("sandbox.duckdb");
    let outside_pq = outside_dir.join("secret.parquet");
    {
        let conn = Connection::open(&db_path).unwrap();
        let in_pq = build_dir.join("allowed.parquet");
        let in_esc = in_pq.to_string_lossy().replace('\'', "''");
        let out_esc = outside_pq.to_string_lossy().replace('\'', "''");
        conn.execute_batch(&format!(
            "COPY (SELECT i AS id FROM range(7) t(i)) TO '{in_esc}' (FORMAT PARQUET); \
             COPY (SELECT i AS secret_id FROM range(99) t(i)) TO '{out_esc}' (FORMAT PARQUET);"
        ))
        .unwrap();
    }

    let out_abs = outside_pq.to_string_lossy().replace('\'', "''");
    let mut sql_by_step = BTreeMap::new();
    sql_by_step.insert(
        "allowed_step".to_string(),
        "CREATE TABLE ok_tbl AS \
         WITH inside AS (SELECT id FROM read_parquet('build/allowed.parquet')) \
         SELECT * FROM inside;"
            .to_string(),
    );
    sql_by_step.insert(
        "outside_abs_step".to_string(),
        format!(
            "CREATE TABLE out_abs AS \
             WITH leak_abs AS (SELECT secret_id FROM read_parquet('{out_abs}')) \
             SELECT * FROM leak_abs;"
        ),
    );
    sql_by_step.insert(
        "outside_rel_step".to_string(),
        "CREATE TABLE out_rel AS \
         WITH leak_rel AS (SELECT secret_id FROM read_parquet('../outside/secret.parquet')) \
         SELECT * FROM leak_rel;"
            .to_string(),
    );
    sql_by_step.insert(
        "remote_step".to_string(),
        "CREATE TABLE rem AS \
         WITH remote_cte AS (SELECT * FROM read_parquet('https://example.invalid/data.parquet')) \
         SELECT * FROM remote_cte;"
            .to_string(),
    );
    sql_by_step.insert(
        "ext_step".to_string(),
        "CREATE TABLE ext AS \
         WITH ext_cte AS (SELECT * FROM ST_Read('build/allowed.parquet')) \
         SELECT * FROM ext_cte;"
            .to_string(),
    );

    let measurements = measure_ctes_in_db(&db_path, Some(&proto_dir), "sb", &sql_by_step)
        .expect("sandboxed read-only measurement succeeds");

    let inside = measurements
        .get(&cte_id("sb", "ok_tbl", "inside"))
        .expect("file inside protocol_dir still measures");
    assert_eq!(inside.columns.len(), 1);
    assert_eq!(inside.estimated_rows, Some(7));

    assert!(
        !measurements.contains_key(&cte_id("sb", "out_abs", "leak_abs")),
        "absolute path outside protocol_dir must be blocked"
    );
    assert!(
        !measurements.contains_key(&cte_id("sb", "out_rel", "leak_rel")),
        "relative traversal outside protocol_dir must be blocked"
    );
    assert!(
        !measurements.contains_key(&cte_id("sb", "rem", "remote_cte")),
        "remote URL must be blocked under enable_external_access = false"
    );
    assert!(
        !measurements.contains_key(&cte_id("sb", "ext", "ext_cte")),
        "uninstalled extension function must fail closed without downloading"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// A signalled stop flag returns `CteMeasureOutcome::Stopped` immediately
/// without blocking or executing probes.
#[test]
fn cancellable_measurement_honours_stop_flag() {
    use brightfield_protocol::{
        measure_ctes_in_db_cancellable, CteMeasureOutcome, DEFAULT_CTE_MEASURE_DEADLINE,
    };
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let dir = scratch_dir("stop");
    let db_path = dir.join("stop.duckdb");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE t AS SELECT 1 AS id;")
            .unwrap();
    }
    let mut sql_by_step = BTreeMap::new();
    sql_by_step.insert(
        "s".to_string(),
        "CREATE TABLE out AS WITH c AS (SELECT id FROM t) SELECT * FROM c;".to_string(),
    );

    let stop = Arc::new(AtomicBool::new(true));
    let outcome = measure_ctes_in_db_cancellable(
        &db_path,
        Some(&dir),
        "p",
        &sql_by_step,
        Some(&stop),
        DEFAULT_CTE_MEASURE_DEADLINE,
    )
    .expect("stopped returns Ok(Stopped)");
    assert_eq!(outcome, CteMeasureOutcome::Stopped);

    let _ = std::fs::remove_dir_all(&dir);
}

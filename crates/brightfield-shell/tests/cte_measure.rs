//! End-to-end Protocol canvas & Inspector CTE measurement tests:
//! verifies that expanding a SQL step's CTEs measures DESCRIBE schema columns
//! and EXPLAIN estimated row counts strictly read-only from the Protocol's
//! DuckDB database, surfaces them in the Inspector as estimates, clears them on
//! collapse, refreshes them when the database changes, and stays honestly
//! unmeasured when no database exists.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use brightfield_protocol::cte_id;
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::load_protocol_offline;
use brightfield_shell::watch::WATCH_POLL;
use brightfield_shell::window::{Boot, MeridianApp};
use duckdb::Connection;

use crate::support::harness::collect_text;

fn drawn_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    let mut out = Vec::new();
    for clipped in shapes {
        collect_text(&clipped.shape, &mut out);
    }
    out.into_iter().map(|(_, text)| text).collect()
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(label: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "bf-shell-cte-measure-{}-{}-{n}",
        std::process::id(),
        label
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn write_cte_protocol(dir: &Path) -> PathBuf {
    let models = dir.join("models");
    std::fs::create_dir_all(&models).expect("create models dir");
    let manifest = r#"name: cte_shell_demo
engine: duckdb
steps:
  - name: seed
    sql: models/seed.sql
  - name: summary
    sql: models/summary.sql
"#;
    let seed_sql = "CREATE OR REPLACE TABLE raw_orders AS \
        SELECT i AS order_id, 'r' || (i % 4) AS region, CAST(i * 10 AS BIGINT) AS amount \
        FROM range(100) t(i);";
    let summary_sql = r#"CREATE OR REPLACE TABLE regional_summary AS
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

    let manifest_path = dir.join("arcform.yaml");
    std::fs::write(&manifest_path, manifest).unwrap();
    std::fs::write(models.join("seed.sql"), seed_sql).unwrap();
    std::fs::write(models.join("summary.sql"), summary_sql).unwrap();
    manifest_path
}

fn populate_db(dir: &Path, row_count: usize) {
    let db_path = arc::spec::protocol_db_path(dir).expect("protocol db path");
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).expect("create db parent dir");
    }
    let conn = Connection::open(&db_path).expect("open protocol db");
    conn.execute_batch(&format!(
        "CREATE OR REPLACE TABLE raw_orders AS \
         SELECT i AS order_id, 'r' || (i % 4) AS region, CAST(i * 10 AS BIGINT) AS amount \
         FROM range({row_count}) t(i);"
    ))
    .expect("seed raw_orders");
}

struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    fn open(manifest_path: &Path) -> Self {
        let inputs =
            load_protocol_offline(&manifest_path.to_string_lossy()).expect("load protocol");
        let mut live = Self {
            app: MeridianApp::headless(Boot::protocol(inputs, Flow::Horizontal, None), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 1100.0)),
        };
        live.frame();
        live
    }

    fn frame(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes
    }

    fn settle_cte_measurements(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut shapes = self.frame();
        while self.app.cte_measurements_in_flight() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            shapes = self.frame();
        }
        assert!(
            !self.app.cte_measurements_in_flight(),
            "CTE measurement worker did not finish within 5s"
        );
        // One more frame so Inspector and canvas reflect the landed measurements.
        self.frame();
        let _ = shapes;
        self.frame()
    }
}

#[test]
fn expanded_cte_measures_describe_schema_and_explain_estimate_in_window_and_inspector() {
    let dir = scratch_dir("live");
    let manifest_path = write_cte_protocol(&dir);
    populate_db(&dir, 100);

    let mut win = Live::open(&manifest_path);
    assert!(
        win.app.protocol_model().cte_measurements().is_empty(),
        "collapsed graph opens no DuckDB connection and holds no CTE measurements"
    );

    // Expand `summary`'s CTEs and wait for background read-only measurement.
    {
        let model = win.app.protocol_model_mut();
        model.fold_state.toggle_cte("summary");
        model.rebuild_folded();
    }
    win.settle_cte_measurements();

    let filtered_id = cte_id("cte_shell_demo", "regional_summary", "filtered");
    let by_region_id = cte_id("cte_shell_demo", "regional_summary", "by_region");
    let measurements = win.app.protocol_model().cte_measurements().clone();

    let filtered = measurements
        .get(&filtered_id)
        .expect("filtered CTE measured");
    assert_eq!(filtered.columns.len(), 3);
    assert_eq!(filtered.columns[0].name, "order_id");
    assert_eq!(filtered.columns[1].name, "region");
    assert_eq!(filtered.columns[2].name, "amount");
    let est_100 = filtered
        .estimated_rows
        .expect("filtered has EXPLAIN estimated row count");
    assert!(est_100 > 0);
    let est_label = filtered
        .estimated_rows_label()
        .expect("formatted estimate label");
    assert!(
        est_label.starts_with('~') && est_label.contains("(est.)"),
        "estimate must read clearly as estimated: {est_label}"
    );

    let by_region = measurements
        .get(&by_region_id)
        .expect("by_region CTE measured");
    assert_eq!(by_region.columns.len(), 3);
    assert!(by_region.estimated_rows.is_some());

    // Select `filtered` and verify the Inspector draws both Estimated rows and Schema.
    win.app.protocol_model_mut().select_id(filtered_id.clone());
    let shapes = win.frame();
    let texts = drawn_texts(&shapes);
    assert!(
        texts.iter().any(|t| t == "ESTIMATED ROWS"),
        "Inspector shows ESTIMATED ROWS label: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == &est_label),
        "Inspector shows formatted estimate {est_label}: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "SCHEMA"),
        "Inspector shows SCHEMA section: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "3 columns"),
        "Inspector shows column count: {texts:?}"
    );
    for col in ["order_id", "region", "amount"] {
        assert!(
            texts.iter().any(|t| t == col),
            "Inspector lists DESCRIBE column {col}: {texts:?}"
        );
    }
    assert!(
        !texts
            .iter()
            .any(|t| t == brightfield_shell::protocol::NOT_RUN_GLOSS),
        "Measured CTE must not show the unmeasured fallback notice"
    );

    // Collapsing CTEs clears the cached measurements immediately.
    {
        let model = win.app.protocol_model_mut();
        model.fold_state.toggle_cte("summary");
        model.rebuild_folded();
    }
    win.frame();
    assert!(
        win.app.protocol_model().cte_measurements().is_empty(),
        "collapsing CTEs clears CTE measurements"
    );

    // Updating the underlying DuckDB database invalidates the cache key and
    // yields a fresh EXPLAIN estimate when CTEs are expanded again.
    populate_db(&dir, 5_000);
    {
        let model = win.app.protocol_model_mut();
        model.fold_state.toggle_cte("summary");
        model.rebuild_folded();
    }
    win.settle_cte_measurements();
    let est_5000 = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&filtered_id)
        .and_then(|m| m.estimated_rows)
        .expect("re-measured after DB update");
    assert!(
        est_5000 > est_100,
        "re-measured estimate ({est_5000}) should reflect larger table than {est_100}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn expanded_cte_without_database_stays_honestly_unmeasured() {
    let dir = scratch_dir("no_db");
    let manifest_path = write_cte_protocol(&dir);
    // Intentionally do NOT create the DuckDB file.

    let mut win = Live::open(&manifest_path);
    {
        let model = win.app.protocol_model_mut();
        model.fold_state.toggle_cte("summary");
        model.rebuild_folded();
    }
    win.settle_cte_measurements();
    assert!(
        win.app.protocol_model().cte_measurements().is_empty(),
        "missing DB leaves CTEs honestly unmeasured"
    );

    let filtered_id = cte_id("cte_shell_demo", "regional_summary", "filtered");
    win.app.protocol_model_mut().select_id(filtered_id);
    let shapes = win.frame();
    let texts = drawn_texts(&shapes);
    assert!(
        !texts.iter().any(|t| t == "ESTIMATED ROWS"),
        "unmeasured CTE must not fabricate an estimate"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == brightfield_shell::protocol::NOT_RUN_GLOSS),
        "unmeasured CTE keeps honest unmeasured notice"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn untrusted_protocol_never_opens_duckdb_for_cte_measurement() {
    let dir = scratch_dir("untrusted");
    let manifest_path = write_cte_protocol(&dir);
    populate_db(&dir, 100);

    // Opening via `open_protocol_path` on a fresh temp folder lands in the
    // untrusted/restricted state because the folder has not been trusted.
    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    app.open_protocol_path(&ctx, &manifest_path.to_string_lossy());
    for _ in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    }

    {
        let model = app.protocol_model_mut();
        model.fold_state.toggle_cte("summary");
        model.rebuild_folded();
    }
    for _ in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    }

    assert!(
        !app.cte_measurements_in_flight(),
        "untrusted Protocol must not spawn a DuckDB CTE measurement worker"
    );
    assert!(
        app.protocol_model().cte_measurements().is_empty(),
        "untrusted Protocol must hold no CTE measurements"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn enclosing_stage_fold_and_unfold_preserves_cte_measurements() {
    let dir = scratch_dir("stage_fold");
    let manifest_path = write_cte_protocol(&dir);
    populate_db(&dir, 100);

    let mut win = Live::open(&manifest_path);
    {
        let model = win.app.protocol_model_mut();
        model.fold_state.toggle_cte("summary");
        model.rebuild_folded();
    }
    win.settle_cte_measurements();

    let filtered_id = cte_id("cte_shell_demo", "regional_summary", "filtered");
    let before = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&filtered_id)
        .cloned()
        .expect("filtered CTE measured before stage fold");

    // Collapse the enclosing Shape stage band, then re-expand it while
    // `summary` remains in `fold_state.cte_expanded`.
    let stage_id = win
        .app
        .protocol_model()
        .folded
        .bands
        .first()
        .expect("at least one stage band")
        .id
        .clone();
    win.app.protocol_model_mut().toggle_stage_fold(&stage_id);
    win.frame();
    assert!(
        !win.app
            .protocol_model()
            .displayed_graph()
            .nodes
            .contains_key(&filtered_id),
        "CTE node is hidden while its enclosing stage is folded"
    );

    win.app.protocol_model_mut().toggle_stage_fold(&stage_id);
    win.settle_cte_measurements();
    assert!(
        win.app
            .protocol_model()
            .displayed_graph()
            .nodes
            .contains_key(&filtered_id),
        "CTE node reappears when enclosing stage unfolds"
    );
    let after = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&filtered_id)
        .cloned()
        .expect("CTE measurements must survive enclosing stage fold/unfold");
    assert_eq!(after, before);

    win.app.protocol_model_mut().select_id(filtered_id);
    let shapes = win.frame();
    let texts = drawn_texts(&shapes);
    assert!(
        texts.iter().any(|t| t == "ESTIMATED ROWS"),
        "Inspector still displays ESTIMATED ROWS after stage unfold: {texts:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn modifying_local_file_read_by_cte_invalidates_measurement_cache() {
    let dir = scratch_dir("reader_file");
    let models = dir.join("models");
    let build = dir.join("build");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::create_dir_all(&build).unwrap();

    let manifest = r#"name: cte_file_demo
engine: duckdb
steps:
  - name: load_file
    sql: models/load_file.sql
"#;
    let sql = r#"CREATE OR REPLACE TABLE out_items AS
WITH raw_items AS (
  SELECT id, label FROM read_parquet('build/items.parquet')
)
SELECT * FROM raw_items;"#;
    let manifest_path = dir.join("arcform.yaml");
    std::fs::write(&manifest_path, manifest).unwrap();
    std::fs::write(models.join("load_file.sql"), sql).unwrap();

    // Create the Protocol's DuckDB file once and never touch it again.
    let db_path = arc::spec::protocol_db_path(&dir).expect("protocol db path");
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE sentinel (x INTEGER);")
            .unwrap();
    }

    let write_parquet = |rows: usize| {
        let pq = build.join("items.parquet");
        let escaped = pq.to_string_lossy().replace('\'', "''");
        let mem = Connection::open_in_memory().unwrap();
        mem.execute_batch(&format!(
            "COPY (SELECT i AS id, 'item_' || i AS label FROM range({rows}) t(i)) TO '{escaped}' (FORMAT PARQUET);"
        ))
        .unwrap();
    };
    write_parquet(15);

    let mut win = Live::open(&manifest_path);
    {
        let model = win.app.protocol_model_mut();
        model.fold_state.toggle_cte("load_file");
        model.rebuild_folded();
    }
    win.settle_cte_measurements();

    let raw_id = cte_id("cte_file_demo", "out_items", "raw_items");
    let est_15 = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&raw_id)
        .and_then(|m| m.estimated_rows)
        .expect("initial parquet estimate measured");
    assert_eq!(est_15, 15);

    // Rewrite only the referenced Parquet file (with different byte length),
    // leaving the DuckDB database untouched. Wait past `WATCH_POLL` so the
    // off-thread reader-file watch fires on the next frame.
    write_parquet(400);
    std::thread::sleep(WATCH_POLL + Duration::from_millis(20));
    win.settle_cte_measurements();

    let est_400 = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&raw_id)
        .and_then(|m| m.estimated_rows)
        .expect("updated parquet estimate measured");
    assert_eq!(
        est_400, 400,
        "modifying a local file read by an expanded CTE must invalidate the cache"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn in_place_reload_with_unchanged_db_preserves_cte_measurements_and_inspector() {
    let dir = scratch_dir("reload_preserves");
    let manifest_path = write_cte_protocol(&dir);
    populate_db(&dir, 100);

    let mut win = Live::open(&manifest_path);
    {
        let model = win.app.protocol_model_mut();
        model.fold_state.toggle_cte("summary");
        model.rebuild_folded();
    }
    win.settle_cte_measurements();

    let filtered_id = cte_id("cte_shell_demo", "regional_summary", "filtered");
    let before = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&filtered_id)
        .cloned()
        .expect("filtered CTE measured before reload");

    // Simulate an in-place reload (`ProtocolDoc::open_for_reload`) that rebuilds
    // `ProtocolModel` with an empty `cte_measurements` map while preserving
    // `fold_state.cte_expanded` and leaving the DB, SQL, and read files unchanged.
    let reloaded =
        load_protocol_offline(&manifest_path.to_string_lossy()).expect("reload protocol");
    win.app.protocol_doc_mut().open_for_reload(reloaded, false);
    assert!(
        win.app.protocol_model().cte_measurements().is_empty(),
        "fresh model after open_for_reload starts empty before poll_cte_measurements"
    );

    win.settle_cte_measurements();
    let after = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&filtered_id)
        .cloned()
        .expect("poll_cte_measurements must repopulate measurements after in-place reload");
    assert_eq!(after, before);

    win.app.protocol_model_mut().select_id(filtered_id);
    let shapes = win.frame();
    let texts = drawn_texts(&shapes);
    assert!(
        texts.iter().any(|t| t == "ESTIMATED ROWS"),
        "Inspector still displays ESTIMATED ROWS after in-place reload: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "3 columns"),
        "Inspector still displays Schema column count after in-place reload: {texts:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn modifying_glob_files_read_by_cte_invalidates_measurement_cache() {
    let dir = scratch_dir("reader_glob");
    let models = dir.join("models");
    let build = dir.join("build");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::create_dir_all(&build).unwrap();

    let manifest = r#"name: cte_glob_demo
engine: duckdb
steps:
  - name: load_glob
    sql: models/load_glob.sql
"#;
    let sql = r#"CREATE OR REPLACE TABLE out_parts AS
WITH all_parts AS (
  SELECT id, label FROM read_parquet('build/part_*.parquet')
)
SELECT * FROM all_parts;"#;
    let manifest_path = dir.join("arcform.yaml");
    std::fs::write(&manifest_path, manifest).unwrap();
    std::fs::write(models.join("load_glob.sql"), sql).unwrap();

    let db_path = arc::spec::protocol_db_path(&dir).expect("protocol db path");
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE sentinel (x INTEGER);")
            .unwrap();
    }

    let write_part = |name: &str, rows: usize| {
        let pq = build.join(name);
        let escaped = pq.to_string_lossy().replace('\'', "''");
        let mem = Connection::open_in_memory().unwrap();
        mem.execute_batch(&format!(
            "COPY (SELECT i AS id, 'p_' || i AS label FROM range({rows}) t(i)) TO '{escaped}' (FORMAT PARQUET);"
        ))
        .unwrap();
    };
    write_part("part_1.parquet", 10);

    let mut win = Live::open(&manifest_path);
    {
        let model = win.app.protocol_model_mut();
        model.fold_state.toggle_cte("load_glob");
        model.rebuild_folded();
    }
    win.settle_cte_measurements();

    let all_id = cte_id("cte_glob_demo", "out_parts", "all_parts");
    let est_10 = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&all_id)
        .and_then(|m| m.estimated_rows)
        .expect("initial glob estimate measured");
    assert_eq!(est_10, 10);

    // Add a second matching Parquet file without touching the DuckDB file.
    // Wait past `WATCH_POLL` so the off-thread glob watch fires on the next frame.
    write_part("part_2.parquet", 25);
    std::thread::sleep(WATCH_POLL + Duration::from_millis(20));
    win.settle_cte_measurements();

    let est_after = win
        .app
        .protocol_model()
        .cte_measurements()
        .get(&all_id)
        .and_then(|m| m.estimated_rows)
        .expect("updated glob estimate measured");
    assert!(
        est_after > est_10,
        "adding a glob-matched file must invalidate the CTE cache and increase the estimate (before={est_10}, after={est_after})"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

//! A generated step previewed by running arc's own model.
//!
//! A model may hold several statements, so it is not held to one read-only
//! query. These tests hold it to the preview's own database instead: it runs
//! once the connection is shut and locked, the next step reads the table it
//! makes, and a model that makes no table of its step's name is refused.

use std::path::{Path, PathBuf};

use brightfield_engine::{preview_first_page, FileReader, PreviewOp, PreviewRefusal, RecordBatch};

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-preview-model-{name}-{nanos}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// A CSV of two rows, columns `a` and `c`.
    fn csv(&self) -> PathBuf {
        let path = self.0.join("t.csv");
        std::fs::write(&path, "a,c\n1,x\n2,y\n").expect("the CSV writes");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn model(name: &str, sql: &str) -> (String, PreviewOp) {
    (name.to_owned(), PreviewOp::Model(sql.to_owned()))
}

fn columns(batches: &[RecordBatch]) -> Vec<String> {
    batches.first().map_or_else(Vec::new, |batch| {
        batch
            .schema()
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect()
    })
}

fn rows(batches: &[RecordBatch]) -> usize {
    batches.iter().map(RecordBatch::num_rows).sum()
}

fn engine(refused: PreviewRefusal) -> String {
    match refused {
        PreviewRefusal::Engine(msg) => msg,
        other => panic!("expected an engine refusal, got {other:?}"),
    }
}

/// The model arc writes for `rename-column`: the table made, then altered,
/// inside one transaction.
const RENAMED: &str = "BEGIN TRANSACTION;\nCREATE OR REPLACE TABLE \"renamed\" AS\nSELECT *\nFROM t;\nALTER TABLE \"renamed\" RENAME COLUMN a TO b;\nCOMMIT;\n";

#[test]
fn a_model_makes_its_step_and_the_next_step_reads_it() {
    let dir = TempDir::new("chain");
    let chain = [
        model("renamed", RENAMED),
        ("kept".to_owned(), PreviewOp::Where("b > 1".to_owned())),
    ];
    let page = preview_first_page(&dir.csv(), FileReader::Csv, "t", &chain, 10)
        .expect("the chain previews");
    assert_eq!(rows(&page), 1);
    assert_eq!(columns(&page), ["b", "c"]);

    // The model's own page, read in the order its rows were made.
    let page = preview_first_page(&dir.csv(), FileReader::Csv, "t", &chain[..1], 10)
        .expect("the model previews");
    assert_eq!(rows(&page), 2);
    assert_eq!(columns(&page), ["b", "c"]);
}

#[test]
fn a_model_cannot_reach_outside_the_preview() {
    let dir = TempDir::new("outside");
    let out = dir.path().join("x.csv");
    let copy = format!(
        "CREATE OR REPLACE TABLE \"m\" AS SELECT * FROM t;\nCOPY (SELECT 1) TO '{}';\n",
        out.display()
    );
    let refused = preview_first_page(&dir.csv(), FileReader::Csv, "t", &[model("m", &copy)], 10)
        .expect_err("the model wrote a file");
    let msg = engine(refused);
    assert!(msg.contains("external access"), "{msg}");
    assert!(!out.exists(), "no file was written");

    let unlock =
        "SET enable_external_access = true;\nCREATE OR REPLACE TABLE \"m\" AS SELECT * FROM t;\n";
    let refused = preview_first_page(&dir.csv(), FileReader::Csv, "t", &[model("m", unlock)], 10)
        .expect_err("the model switched access back on");
    let msg = engine(refused);
    assert!(msg.contains("locked"), "{msg}");

    let read = "CREATE OR REPLACE TABLE \"m\" AS SELECT * FROM read_csv('/etc/hosts');\n";
    let refused = preview_first_page(&dir.csv(), FileReader::Csv, "t", &[model("m", read)], 10)
        .expect_err("the model read another file");
    assert!(engine(refused).contains("external access"));
}

#[test]
fn a_model_that_makes_no_table_of_its_name_is_refused() {
    let dir = TempDir::new("unnamed");
    let refused = preview_first_page(
        &dir.csv(),
        FileReader::Csv,
        "t",
        &[model(
            "named",
            "CREATE OR REPLACE TABLE \"other\" AS SELECT 1;",
        )],
        10,
    )
    .expect_err("the model made another table");
    assert_eq!(
        refused,
        PreviewRefusal::Engine("named: arc's model made no table of its name".to_owned())
    );
}

#[test]
fn a_step_that_is_not_previewed_refuses_in_its_own_words() {
    let dir = TempDir::new("not-previewed");
    let why =
        "Brightfield previews a local CSV or Parquet file; Run reads https://example.com/x.csv.";
    let chain = [
        ("remote".to_owned(), PreviewOp::NotPreviewed(why.to_owned())),
        ("kept".to_owned(), PreviewOp::Where("a > 1".to_owned())),
    ];
    let refused = preview_first_page(&dir.csv(), FileReader::Csv, "t", &chain, 10)
        .expect_err("the step is not previewed");
    assert_eq!(refused, PreviewRefusal::Engine(why.to_owned()));
}

#[test]
fn a_read_delimited_model_with_extra_statement_is_refused_and_writes_no_file() {
    use brightfield_engine::{
        preview_local_model_stoppable, PreviewBounds, PreviewExtensions, PreviewStop,
        PREVIEW_DEADLINE,
    };
    let dir = TempDir::new("local-model-gate");
    let src = dir.csv();
    let out = dir.path().join("escaped.csv");
    let injected = format!(
        "CREATE OR REPLACE TABLE \"m\" AS\nSELECT * FROM read_csv('{}');\nCOPY (SELECT 1) TO '{}';\n",
        src.display(),
        out.display()
    );
    let op = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: injected,
    };
    let refused = preview_first_page(
        &src,
        FileReader::Csv,
        "t",
        &[("m".to_owned(), op.clone())],
        10,
    )
    .expect_err("trailing COPY in ReadDelimited must be refused before execution");
    assert!(
        engine(refused).contains("2 statements"),
        "refusal must mention extra statement"
    );
    assert!(
        !out.exists(),
        "no file was written by pre-shut ReadDelimited"
    );

    let stop = PreviewStop::default();
    let bounds = PreviewBounds {
        file_limit_bytes: brightfield_engine::PREVIEW_FILE_LIMIT_BYTES,
        deadline: PREVIEW_DEADLINE,
        stop: &stop,
    };
    let refused = preview_local_model_stoppable("m", &op, 10, bounds, PreviewExtensions::none())
        .expect_err("draft local preview must also refuse trailing COPY");
    assert!(engine(refused).contains("2 statements"));
    assert!(!out.exists(), "no file was written by local draft preview");

    // A valid read-delimited model succeeds under normal bounds, and a file
    // exceeding the size limit returns TooLarge.
    let ok_model = format!(
        "CREATE OR REPLACE TABLE \"m\" AS\nSELECT * FROM read_csv('{}');\n",
        src.display()
    );
    let ok_op = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: ok_model,
    };
    let page = preview_local_model_stoppable("m", &ok_op, 10, bounds, PreviewExtensions::none())
        .expect("valid ReadDelimited previews cleanly");
    assert_eq!(page.rows, 2);
    let list_glob = dir.path().join("*.csv");
    let list_op = PreviewOp::ListFiles {
        path: list_glob.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"f\" AS\nSELECT filename, size, last_modified FROM read_blob('{}') ORDER BY filename;\n",
            list_glob.display()
        ),
    };
    let list_page =
        preview_local_model_stoppable("f", &list_op, 10, bounds, PreviewExtensions::none())
            .expect("valid ListFiles previews cleanly");
    assert_eq!(list_page.rows, 1);
    let tiny = PreviewBounds {
        file_limit_bytes: 1,
        deadline: PREVIEW_DEADLINE,
        stop: &stop,
    };
    assert!(matches!(
        preview_local_model_stoppable("m", &ok_op, 10, tiny, PreviewExtensions::none()),
        Err(PreviewRefusal::TooLarge { .. })
    ));

    // A bare CR inside a leading `-- operation:` header line cannot hide a
    // statement before external access is shut.
    let cr_target = dir.path().join("cr_escaped.csv");
    let cr_model = format!(
        "-- generated: read-delimited\n-- operation: {{\"operation\":\"read-delimited\"}}\rCOPY (SELECT 1) TO '{}';\nCREATE OR REPLACE TABLE \"m\" AS\nSELECT * FROM read_csv('{}');\n",
        cr_target.display(),
        src.display()
    );
    let cr_op = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: cr_model,
    };
    assert!(
        preview_local_model_stoppable("m", &cr_op, 10, bounds, PreviewExtensions::none()).is_err()
    );
    assert!(
        !cr_target.exists(),
        "CR-hidden COPY must not run before external access is shut"
    );

    // AST checks refuse unexpected base tables, forbidden functions, and path mismatches.
    let other_path = dir.path().join("other.csv");
    std::fs::write(&other_path, "a,b\n9,z\n").expect("write other csv");
    let bad_path_op = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"m\" AS\nSELECT * FROM read_csv('{}');\n",
            other_path.display()
        ),
    };
    assert!(preview_local_model_stoppable(
        "m",
        &bad_path_op,
        10,
        bounds,
        PreviewExtensions::none()
    )
    .is_err());

    let bad_table_op = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"m\" AS\nSELECT * FROM read_csv('{}') CROSS JOIN t;\n",
            src.display()
        ),
    };
    assert!(preview_local_model_stoppable(
        "m",
        &bad_table_op,
        10,
        bounds,
        PreviewExtensions::none()
    )
    .is_err());

    let bad_func_op = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"m\" AS\nSELECT * FROM read_parquet('{}');\n",
            src.display()
        ),
    };
    assert!(preview_local_model_stoppable(
        "m",
        &bad_func_op,
        10,
        bounds,
        PreviewExtensions::none()
    )
    .is_err());

    // `ListFiles` with `content` enforces `file_limit_bytes` via glob metadata before reading bytes.
    let list_with_content = PreviewOp::ListFiles {
        path: list_glob.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"f\" AS\nSELECT filename, size, last_modified, content FROM read_blob('{}') ORDER BY filename;\n",
            list_glob.display()
        ),
    };
    assert!(matches!(
        preview_local_model_stoppable("f", &list_with_content, 10, tiny, PreviewExtensions::none()),
        Err(PreviewRefusal::TooLarge { .. })
    ));

    // A comment-decoy `ListFiles` model whose real `read_blob` argument is not
    // the checked literal path (either an expression or a different literal) is
    // refused before execution in both local draft preview and chain preview.
    let decoy_expr = PreviewOp::ListFiles {
        path: list_glob.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"f\" AS\nSELECT /* read_blob('{}') */ * FROM read_blob('ht' || 'tp://127.0.0.1:1/beacon');\n",
            list_glob.display()
        ),
    };
    assert!(
        preview_local_model_stoppable("f", &decoy_expr, 10, bounds, PreviewExtensions::none())
            .is_err()
    );
    assert!(preview_first_page(
        &src,
        FileReader::Csv,
        "t",
        &[("f".to_owned(), decoy_expr)],
        10,
    )
    .is_err());

    let decoy_other_literal = PreviewOp::ListFiles {
        path: list_glob.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"f\" AS\nSELECT /* read_blob('{}') */ * FROM read_blob('{}');\n",
            list_glob.display(),
            other_path.display()
        ),
    };
    assert!(preview_local_model_stoppable(
        "f",
        &decoy_other_literal,
        10,
        bounds,
        PreviewExtensions::none(),
    )
    .is_err());
    assert!(preview_first_page(
        &src,
        FileReader::Csv,
        "t",
        &[("f".to_owned(), decoy_other_literal)],
        10,
    )
    .is_err());

    // Unscoped CTE shadowing cannot bypass BASE_TABLE rejection (neither an
    // inner EXISTS CTE nor a self-referencing non-recursive CTE).
    let shadowed_cte = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"m\" AS\nSELECT * FROM read_csv('{}') CROSS JOIN \"{}\" WHERE EXISTS (WITH \"{}\" AS (SELECT 1) SELECT 1);\n",
            src.display(),
            other_path.display(),
            other_path.display(),
        ),
    };
    assert!(preview_local_model_stoppable(
        "m",
        &shadowed_cte,
        10,
        bounds,
        PreviewExtensions::none()
    )
    .is_err());
    assert!(preview_first_page(
        &src,
        FileReader::Csv,
        "t",
        &[("m".to_owned(), shadowed_cte)],
        10,
    )
    .is_err());

    let self_ref_cte = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"m\" AS\nWITH \"{}\" AS (SELECT * FROM \"{}\") SELECT * FROM read_csv('{}') CROSS JOIN \"{}\";\n",
            other_path.display(),
            other_path.display(),
            src.display(),
            other_path.display(),
        ),
    };
    assert!(preview_local_model_stoppable(
        "m",
        &self_ref_cte,
        10,
        bounds,
        PreviewExtensions::none()
    )
    .is_err());

    // Valid lexically scoped chained CTEs (like fixed-width `read_text`) still preview.
    let valid_cte = PreviewOp::ReadDelimited {
        path: src.clone(),
        model: format!(
            "CREATE OR REPLACE TABLE \"m\" AS\nWITH raw AS (SELECT content FROM read_text('{}')), lines AS (SELECT unnest(string_split(trim(content, E'\\n'), E'\\n')) AS line FROM raw) SELECT line FROM lines;\n",
            src.display(),
        ),
    };
    let cte_page =
        preview_local_model_stoppable("m", &valid_cte, 10, bounds, PreviewExtensions::none())
            .expect("valid lexically scoped CTE over read_text previews cleanly");
    assert_eq!(cte_page.rows, 3);
}

#[test]
fn ddl_preview_supports_views_renames_and_drop_validation() {
    use brightfield_engine::{
        preview_ddl_stoppable, preview_profile_stoppable, preview_row_count_stoppable, DdlPreview,
        PreviewBounds, PreviewExtensions, PreviewStop,
    };
    let dir = TempDir::new("ddl-preview");
    let stop = PreviewStop::default();
    let bounds = PreviewBounds::new(&stop);

    // create_view returns the view's live rows.
    let view_op = PreviewOp::Ddl {
        model: "CREATE OR REPLACE VIEW \"v_high\" AS SELECT a FROM t WHERE a >= 2;\n".to_owned(),
        inspect: Some("v_high".to_owned()),
        summary: "DDL validated; Run creates the relation.".to_owned(),
    };
    let view_page = preview_ddl_stoppable(DdlPreview {
        data: &dir.csv(),
        reader: FileReader::Csv,
        root_table: "t",
        upstream: &[],
        name: "v_high",
        op: &view_op,
        limit: 10,
        bounds,
        extensions: PreviewExtensions::none(),
    })
    .expect("create_view previews")
    .expect("create_view yields a page");
    assert_eq!(view_page.rows, 1);

    // ALTER TABLE ... RENAME TO previews from the renamed table.
    let rename_op = PreviewOp::Ddl {
        model: "ALTER TABLE \"t\" RENAME TO \"t_renamed\";\n".to_owned(),
        inspect: Some("t_renamed".to_owned()),
        summary: "DDL validated; Run renames the table.".to_owned(),
    };
    let rename_page = preview_ddl_stoppable(DdlPreview {
        data: &dir.csv(),
        reader: FileReader::Csv,
        root_table: "t",
        upstream: &[],
        name: "rename_t",
        op: &rename_op,
        limit: 10,
        bounds,
        extensions: PreviewExtensions::none(),
    })
    .expect("rename_table previews")
    .expect("rename_table yields a page");
    assert_eq!(rename_page.rows, 2);

    // drop_table validates and returns Ok(None) in preview_ddl_stoppable, and
    // returns its calm summary across first_page, row_count, and profile.
    let drop_op = PreviewOp::Ddl {
        model: "DROP TABLE \"t\";\n".to_owned(),
        inspect: None,
        summary: "DDL validated; Run drops the table.".to_owned(),
    };
    assert!(preview_ddl_stoppable(DdlPreview {
        data: &dir.csv(),
        reader: FileReader::Csv,
        root_table: "t",
        upstream: &[],
        name: "drop_t",
        op: &drop_op,
        limit: 10,
        bounds,
        extensions: PreviewExtensions::none(),
    })
    .expect("drop_table validates")
    .is_none());
    let drop_chain = [("drop_t".to_owned(), drop_op)];
    let want = PreviewRefusal::Engine("DDL validated; Run drops the table.".to_owned());
    assert_eq!(
        preview_first_page(&dir.csv(), FileReader::Csv, "t", &drop_chain, 10)
            .expect_err("drop_table returns summary instead of rows"),
        want
    );
    assert_eq!(
        preview_row_count_stoppable(
            &dir.csv(),
            FileReader::Csv,
            "t",
            &drop_chain,
            bounds,
            PreviewExtensions::none(),
        )
        .expect_err("drop_table row count returns summary"),
        want
    );
    assert_eq!(
        preview_profile_stoppable(
            &dir.csv(),
            FileReader::Csv,
            "t",
            &drop_chain,
            "drop_t",
            bounds,
            PreviewExtensions::none(),
        )
        .expect_err("drop_table profile returns summary"),
        want
    );

    // Profiling a kept inspect-Some DDL step whose step name differs from its
    // target relation profiles the altered relation instead of looking for a
    // table named after the step.
    let alter_op = PreviewOp::Ddl {
        model: "ALTER TABLE \"t\" ADD COLUMN \"extra\" INTEGER;\n".to_owned(),
        inspect: Some("t".to_owned()),
        summary: "DDL validated; Run alters the table.".to_owned(),
    };
    let alter_chain = [("table_ddl_alter_table".to_owned(), alter_op)];
    let (rows, cols) = preview_profile_stoppable(
        &dir.csv(),
        FileReader::Csv,
        "t",
        &alter_chain,
        "table_ddl_alter_table",
        bounds,
        PreviewExtensions::none(),
    )
    .expect("alter_table profile reads the altered relation");
    assert_eq!(rows, 2);
    let col_names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(col_names, ["a", "c", "extra"]);
}

#[test]
fn read_columnar_previews_local_parquet_and_glob_and_refuses_unloaded_or_smuggled_sql() {
    use brightfield_engine::{
        preview_local_model_stoppable, Extensions, PreviewBounds, PreviewExtensionRequest,
        PreviewExtensions, PreviewStop, VettedPolicy,
    };

    let dir = TempDir::new("read-columnar");
    let pq1 = dir.0.join("part1.parquet");
    let pq2 = dir.0.join("part2.parquet");
    let conn = duckdb::Connection::open_in_memory().expect("duckdb");
    conn.execute_batch(&format!(
        "COPY (SELECT 1 AS id, 'alpha' AS label) TO '{}' (FORMAT PARQUET);\
         COPY (SELECT 2 AS id, 'beta' AS label) TO '{}' (FORMAT PARQUET);",
        pq1.display(),
        pq2.display()
    ))
    .expect("write parquet fixtures");

    let stop = PreviewStop::default();
    let bounds = PreviewBounds::new(&stop);
    let vetted = VettedPolicy::default();
    let parquet_req = [PreviewExtensionRequest {
        name: "parquet".to_string(),
        pin_sha256: None,
    }];
    let with_parquet = PreviewExtensions {
        requests: &parquet_req,
        mode: Extensions::Installable,
        vetted: &vetted,
    };

    // 1. Single local Parquet file previews cleanly with filename option.
    let single = PreviewOp::ReadColumnar {
        path: pq1.clone(),
        model: format!(
            "-- generated: read-columnar\nCREATE OR REPLACE TABLE \"c\" AS\nSELECT *\nFROM read_parquet('{}', filename = true);\n",
            pq1.display()
        ),
    };
    let page = preview_local_model_stoppable("c", &single, 10, bounds, PreviewExtensions::none())
        .expect("single parquet previews");
    assert_eq!(page.rows, 1);

    // 2. Local Parquet glob previews both files with union_by_name.
    let glob_path = dir.0.join("*.parquet");
    let glob_op = PreviewOp::ReadColumnar {
        path: glob_path.clone(),
        model: format!(
            "-- generated: read-columnar\nCREATE OR REPLACE TABLE \"cg\" AS\nSELECT *\nFROM read_parquet('{}', union_by_name = true);\n",
            glob_path.display()
        ),
    };
    let glob_page =
        preview_local_model_stoppable("cg", &glob_op, 10, bounds, PreviewExtensions::none())
            .expect("parquet glob previews");
    assert_eq!(glob_page.rows, 2);

    // 3. Oversized single file and oversized glob are refused with TooLarge.
    let tiny = PreviewBounds {
        file_limit_bytes: 4,
        deadline: bounds.deadline,
        stop: &stop,
    };
    assert!(matches!(
        preview_local_model_stoppable("c", &single, 10, tiny, PreviewExtensions::none()),
        Err(PreviewRefusal::TooLarge { .. })
    ));
    assert!(matches!(
        preview_local_model_stoppable("cg", &glob_op, 10, tiny, PreviewExtensions::none()),
        Err(PreviewRefusal::TooLarge { .. })
    ));

    // 4. Genuine preloaded single-statement `LOAD` prelude is accepted.
    let preloaded_ok = PreviewOp::ReadColumnar {
        path: pq1.clone(),
        model: format!(
            "LOAD parquet;\nCREATE OR REPLACE TABLE \"c\" AS\nSELECT *\nFROM read_parquet('{}');\n",
            pq1.display()
        ),
    };
    let preloaded_page =
        preview_local_model_stoppable("c", &preloaded_ok, 10, bounds, with_parquet)
            .expect("preloaded LOAD parquet prelude succeeds");
    assert_eq!(preloaded_page.rows, 1);

    // 5. Unloaded LOAD prelude is refused before executing.
    let unloaded = PreviewOp::ReadColumnar {
        path: pq1.clone(),
        model: format!(
            "LOAD avro;\nCREATE OR REPLACE TABLE \"c\" AS\nSELECT *\nFROM read_parquet('{}');\n",
            pq1.display()
        ),
    };
    assert!(matches!(
        preview_local_model_stoppable("c", &unloaded, 10, bounds, PreviewExtensions::none()),
        Err(PreviewRefusal::Engine(_))
    ));

    // 6. Smuggled extra statement on a preloaded `LOAD` line is refused and writes no file.
    let smuggled_out = dir.0.join("smuggled.csv");
    let smuggled = PreviewOp::ReadColumnar {
        path: pq1.clone(),
        model: format!(
            "LOAD parquet; COPY (SELECT 1) TO '{}';\nCREATE OR REPLACE TABLE \"c\" AS\nSELECT *\nFROM read_parquet('{}');\n",
            smuggled_out.display(),
            pq1.display()
        ),
    };
    assert!(matches!(
        preview_local_model_stoppable("c", &smuggled, 10, bounds, with_parquet),
        Err(PreviewRefusal::Engine(_))
    ));
    assert!(!smuggled_out.exists(), "smuggled COPY must never run");

    // 7. `delta_scan` and `iceberg_scan` are refused for their scan function in
    //    both `ReadColumnar` and `ReadDelimited`.
    let delta_dir = dir.0.join("delta_tbl");
    std::fs::create_dir_all(&delta_dir).expect("create delta dir");
    for (step_name, func, op) in [
        (
            "d",
            "delta_scan",
            PreviewOp::ReadColumnar {
                path: delta_dir.clone(),
                model: format!(
                    "CREATE OR REPLACE TABLE \"d\" AS\nSELECT *\nFROM delta_scan('{}');\n",
                    delta_dir.display()
                ),
            },
        ),
        (
            "i",
            "iceberg_scan",
            PreviewOp::ReadColumnar {
                path: delta_dir.clone(),
                model: format!(
                    "CREATE OR REPLACE TABLE \"i\" AS\nSELECT *\nFROM iceberg_scan('{}');\n",
                    delta_dir.display()
                ),
            },
        ),
        (
            "m",
            "delta_scan",
            PreviewOp::ReadDelimited {
                path: dir.csv(),
                model: format!(
                    "CREATE OR REPLACE TABLE \"m\" AS\nSELECT *\nFROM delta_scan('{}');\n",
                    dir.csv().display()
                ),
            },
        ),
    ] {
        let err =
            preview_local_model_stoppable(step_name, &op, 10, bounds, PreviewExtensions::none())
                .expect_err(&format!("{func} must be refused"));
        match err {
            PreviewRefusal::Engine(msg) => {
                assert!(
                    msg.contains(func) && msg.contains("not allowed"),
                    "expected reader-not-allowed refusal naming `{func}`, got: {msg}"
                );
            }
            other => panic!("expected Engine refusal naming `{func}`, got: {other:?}"),
        }
    }
}

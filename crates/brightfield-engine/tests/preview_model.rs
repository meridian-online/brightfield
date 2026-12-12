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
        preview_local_model_stoppable, PreviewBounds, PreviewStop, PREVIEW_DEADLINE,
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
    let refused = preview_local_model_stoppable("m", &op, 10, bounds)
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
    let page = preview_local_model_stoppable("m", &ok_op, 10, bounds)
        .expect("valid ReadDelimited previews cleanly");
    assert_eq!(page.rows, 2);
    let list_op = PreviewOp::ListFiles {
        model: format!(
            "CREATE OR REPLACE TABLE \"f\" AS\nSELECT filename, size, last_modified FROM read_blob('{}/*.csv') ORDER BY filename;\n",
            dir.path().display()
        ),
    };
    let list_page = preview_local_model_stoppable("f", &list_op, 10, bounds)
        .expect("valid ListFiles previews cleanly");
    assert_eq!(list_page.rows, 1);
    let tiny = PreviewBounds {
        file_limit_bytes: 1,
        deadline: PREVIEW_DEADLINE,
        stop: &stop,
    };
    assert!(matches!(
        preview_local_model_stoppable("m", &ok_op, 10, tiny),
        Err(PreviewRefusal::TooLarge { .. })
    ));
}

#[test]
fn ddl_preview_supports_views_renames_and_drop_validation() {
    use brightfield_engine::{preview_ddl_stoppable, DdlPreview, PreviewBounds, PreviewStop};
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
    })
    .expect("rename_table previews")
    .expect("rename_table yields a page");
    assert_eq!(rename_page.rows, 2);

    // drop_table validates and returns Ok(None) in preview_ddl_stoppable, and
    // returns its calm summary in preview_first_page.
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
    })
    .expect("drop_table validates")
    .is_none());
    let refused = preview_first_page(
        &dir.csv(),
        FileReader::Csv,
        "t",
        &[("drop_t".to_owned(), drop_op)],
        10,
    )
    .expect_err("drop_table returns summary instead of rows");
    assert_eq!(
        refused,
        PreviewRefusal::Engine("DDL validated; Run drops the table.".to_owned())
    );
}

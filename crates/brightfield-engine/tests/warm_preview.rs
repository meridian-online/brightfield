//! A preview connection kept open while a step is being made.
//!
//! The table is loaded once and each read runs the draft alone, on the terms
//! the cold reads hold to: the connection is shut and locked before a draft's
//! text runs, and a second file is read before that.

use std::path::{Path, PathBuf};

use brightfield_engine::{
    FileReader, PreviewExtensions, PreviewOp, PreviewRefusal, PreviewStop, RecordBatch,
    WarmPreview, PREVIEW_FILE_LIMIT_BYTES,
};

/// The file with a missing `house_age`, and columns whose names need quotes.
const WITH_NULLS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../brightfield-shell/tests/data/with_nulls.csv"
);

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-warm-preview-{name}-{nanos}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("the file writes");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn model(sql: &str) -> PreviewOp {
    PreviewOp::Model(sql.to_owned())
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

fn open(data: &Path, upstream: &[(String, PreviewOp)]) -> WarmPreview {
    WarmPreview::open(
        data,
        FileReader::Csv,
        "t",
        upstream,
        PREVIEW_FILE_LIMIT_BYTES,
    )
    .expect("the preview opens")
}

#[test]
fn the_table_is_loaded_once_and_each_read_runs_only_the_draft() {
    let dir = TempDir::new("once");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let mut warm = open(&data, &[]);
    let stop = PreviewStop::default();

    let hidden = model("CREATE OR REPLACE TABLE \"d\" AS\nSELECT * EXCLUDE (c)\nFROM t;\n");
    let page = warm
        .read("d", Some("t"), &hidden, 10, &stop)
        .expect("the first draft reads");
    assert_eq!(columns(&page.batches), ["a"]);
    assert_eq!((page.rows, page.rows_in), (2, 2));

    // The file changes under the preview; the table it holds does not.
    std::fs::write(&data, "a,c\n1,x\n2,y\n3,z\n4,w\n").expect("the file is rewritten");
    let kept = model("CREATE OR REPLACE TABLE \"d\" AS\nSELECT *\nFROM t\nWHERE a > 1;\n");
    let page = warm
        .read("d", Some("t"), &kept, 10, &stop)
        .expect("the second draft reads");
    assert_eq!(columns(&page.batches), ["a", "c"]);
    assert_eq!((page.rows, page.rows_in), (1, 2));

    // A draft under another name leaves no table of the last one behind.
    let other = model("CREATE OR REPLACE TABLE \"e\" AS\nSELECT *\nFROM t;\n");
    warm.read("e", Some("t"), &other, 10, &stop)
        .expect("the renamed draft reads");
    let reads_d = model("CREATE OR REPLACE TABLE \"f\" AS\nSELECT *\nFROM d;\n");
    let refused = warm
        .read("f", Some("t"), &reads_d, 10, &stop)
        .expect_err("the last draft's table is gone");
    assert!(engine(refused).contains('d'));
}

#[test]
fn a_read_reports_the_rows_the_rows_it_read_and_each_columns_missing_count() {
    let mut warm = open(Path::new(WITH_NULLS), &[]);
    let stop = PreviewStop::default();

    let as_is = model("CREATE OR REPLACE TABLE \"d\" AS\nSELECT *\nFROM t;\n");
    let page = warm
        .read("d", Some("t"), &as_is, 10, &stop)
        .expect("the table reads");
    let missing = |page: &brightfield_engine::WarmPage, column: &str| {
        page.missing
            .iter()
            .find(|(name, _)| name == column)
            .map(|(_, n)| *n)
    };
    assert_eq!(missing(&page, "house_age"), Some(1));
    let names: Vec<&str> = page.missing.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["city", "house_age", "order", "median income"]);

    let filled = model(
        "CREATE OR REPLACE TABLE \"d\" AS\nSELECT * REPLACE (coalesce(house_age, 0) AS house_age)\nFROM t;\n",
    );
    let page = warm
        .read("d", Some("t"), &filled, 10, &stop)
        .expect("the fill reads");
    assert_eq!((page.rows, page.rows_in), (3, 3));
    assert_eq!(rows(&page.batches), 3);
    assert_eq!(missing(&page, "house_age"), Some(0));
    assert_eq!(missing(&page, "median income"), Some(0));

    // The page is the first rows and the count is the table's.
    let page = warm
        .read("d", Some("t"), &as_is, 2, &stop)
        .expect("a short page reads");
    assert_eq!(rows(&page.batches), 2);
    assert_eq!(page.rows, 3);
}

#[test]
fn a_second_file_is_read_before_access_is_shut() {
    let dir = TempDir::new("second");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let other = dir.file("u.csv", "a,n\n1,10\n2,20\n");
    let upstream = [
        (
            "u".to_owned(),
            PreviewOp::ReadFile {
                path: other,
                reader: FileReader::Csv,
            },
        ),
        ("big".to_owned(), PreviewOp::Where("n > 10".to_owned())),
    ];
    let mut warm = open(&data, &upstream);
    let joined = model("CREATE OR REPLACE TABLE \"j\" AS\nSELECT *\nFROM t\nJOIN big USING (a);\n");
    let page = warm
        .read("j", Some("t"), &joined, 10, &PreviewStop::default())
        .expect("the join reads");
    assert_eq!(columns(&page.batches), ["a", "c", "n"]);
    assert_eq!((page.rows, page.rows_in), (1, 2));

    // A second file over the limit is refused as the data file is.
    let refused = WarmPreview::open(&data, FileReader::Csv, "t", &upstream[..1], 13)
        .expect_err("the second file is over the limit");
    assert!(
        matches!(refused, PreviewRefusal::TooLarge { .. }),
        "{refused:?}"
    );
}

#[test]
fn a_draft_cannot_reach_outside_the_preview() {
    let dir = TempDir::new("outside");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let mut warm = open(&data, &[]);
    let stop = PreviewStop::default();

    let out = dir.path().join("x.csv");
    let copy = model(&format!(
        "CREATE OR REPLACE TABLE \"d\" AS SELECT * FROM t;\nCOPY (SELECT 1) TO '{}';\n",
        out.display()
    ));
    let refused = warm
        .read("d", Some("t"), &copy, 10, &stop)
        .expect_err("the draft wrote a file");
    assert!(engine(refused).contains("external access"));
    assert!(!out.exists(), "no file was written");

    let unlock = model(
        "SET enable_external_access = true;\nCREATE OR REPLACE TABLE \"d\" AS SELECT * FROM t;\n",
    );
    let refused = warm
        .read("d", Some("t"), &unlock, 10, &stop)
        .expect_err("the draft switched access back on");
    assert!(engine(refused).contains("locked"));

    // A draft that fails inside its transaction leaves the next one a clean start.
    let broken = model(
        "BEGIN TRANSACTION;\nCREATE OR REPLACE TABLE \"d\" AS\nSELECT *\nFROM t;\nALTER TABLE \"d\" RENAME COLUMN nope TO b;\nCOMMIT;\n",
    );
    let refused = warm
        .read("d", Some("t"), &broken, 10, &stop)
        .expect_err("there is no column nope");
    assert!(engine(refused).contains("nope"));
    let renamed = model(
        "BEGIN TRANSACTION;\nCREATE OR REPLACE TABLE \"d\" AS\nSELECT *\nFROM t;\nALTER TABLE \"d\" RENAME COLUMN a TO b;\nCOMMIT;\n",
    );
    let page = warm
        .read("d", Some("t"), &renamed, 10, &stop)
        .expect("the next draft reads");
    assert_eq!(columns(&page.batches), ["b", "c"]);

    // A read whose stop is already stopped ends as superseded.
    let stopped = PreviewStop::default();
    stopped.stop();
    let refused = warm
        .read("d", Some("t"), &renamed, 10, &stopped)
        .expect_err("the read was stopped");
    assert_eq!(refused, PreviewRefusal::Superseded);
    let page = warm
        .read("d", Some("t"), &renamed, 10, &stop)
        .expect("a read after a stopped one reads");
    assert_eq!(page.rows, 2);
}

#[test]
fn a_draft_named_for_a_table_it_stands_on_is_refused_and_drops_no_table() {
    let dir = TempDir::new("named");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let upstream = [("kept".to_owned(), PreviewOp::Where("a > 1".to_owned()))];
    let mut warm = open(&data, &upstream);
    let stop = PreviewStop::default();
    for name in ["t", "T", "Kept"] {
        let as_is = model(&format!(
            "CREATE OR REPLACE TABLE \"{name}\" AS\nSELECT *\nFROM t;\n"
        ));
        let refused = warm
            .read(name, Some("t"), &as_is, 10, &stop)
            .expect_err("the name is a table the open made");
        assert!(engine(refused).contains("cannot be previewed under that name"));
    }
    // Both tables are still there for a draft under a free name.
    let both = model(
        "CREATE OR REPLACE TABLE \"d\" AS\nSELECT * FROM t\nUNION ALL\nSELECT * FROM kept;\n",
    );
    let page = warm
        .read("d", Some("t"), &both, 10, &stop)
        .expect("a free name reads");
    assert_eq!((page.rows, page.rows_in), (3, 2));
}

#[test]
fn an_open_that_is_stopped_ends_as_superseded() {
    let dir = TempDir::new("stopped-open");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let stop = PreviewStop::default();
    stop.stop();
    let refused = WarmPreview::open_stoppable(
        &data,
        FileReader::Csv,
        "t",
        &[],
        PREVIEW_FILE_LIMIT_BYTES,
        &stop,
        PreviewExtensions::none(),
    )
    .expect_err("the open was stopped before it began");
    assert_eq!(refused, PreviewRefusal::Superseded);
}

fn statement(sql: &str) -> PreviewOp {
    PreviewOp::Statement(sql.to_owned())
}

/// The values of the first column of `batches`, as text.
fn first_column(batches: &[RecordBatch]) -> Vec<String> {
    batches
        .iter()
        .flat_map(|batch| {
            let column = batch.column(0);
            (0..batch.num_rows()).map(move |row| {
                duckdb::arrow::util::display::array_value_to_string(column, row)
                    .expect("the value prints")
            })
        })
        .collect()
}

#[test]
fn a_chain_read_reuses_the_steps_the_last_one_made() {
    let dir = TempDir::new("chain-reuse");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n3,z\n");
    let mut warm = open(&data, &[]);
    let stop = PreviewStop::default();
    // `random()` gives other values each time the step runs, so the same
    // values read again say its table was kept and not made again.
    let drawn = [(
        "s".to_owned(),
        statement("SELECT random() AS r, a FROM t ORDER BY a"),
    )];
    let first = first_column(&warm.chain_page(&drawn, 10, &stop).expect("the page reads"));
    assert_eq!(first.len(), 3);
    assert_eq!(warm.chain_row_count(&drawn, &stop), Ok(3));
    let again = first_column(&warm.chain_page(&drawn, 10, &stop).expect("it reads again"));
    assert_eq!(again, first, "the same steps read the table they made");

    // A step after them reads the kept table.
    let mut on_it = drawn.to_vec();
    on_it.push(("f".to_owned(), PreviewOp::Where("a > 1".to_owned())));
    let filtered = first_column(
        &warm
            .chain_page(&on_it, 10, &stop)
            .expect("the filter reads"),
    );
    let mut kept: Vec<String> = first[1..].to_vec();
    kept.sort();
    assert_eq!(
        filtered, kept,
        "the filter reads the kept rows, in ORDER BY ALL"
    );

    // Other text is run, and its table replaces the last.
    let other = [(
        "s".to_owned(),
        statement("SELECT random() AS r, a FROM t ORDER BY a "),
    )];
    let fresh = first_column(
        &warm
            .chain_page(&other, 10, &stop)
            .expect("the new text reads"),
    );
    assert_ne!(fresh, first, "changed text runs again");
    assert_eq!(warm.chain_row_count(&on_it[1..], &stop), Ok(2));

    // A chain under a name of its own leaves the statement's table standing:
    // the statement read after it is not run again.
    let beside = [("g".to_owned(), PreviewOp::Where("a > 2".to_owned()))];
    assert_eq!(warm.chain_row_count(&beside, &stop), Ok(1));
    let after = first_column(&warm.chain_page(&other, 10, &stop).expect("it reads again"));
    assert_eq!(
        after, fresh,
        "the statement's table was kept beside the filter's"
    );

    // A filter made over the statement goes when the statement is remade.
    let over = [
        other[0].clone(),
        ("h".to_owned(), PreviewOp::Where("a > 1".to_owned())),
    ];
    let before = first_column(&warm.chain_page(&over, 10, &stop).expect("over it"));
    let changed = [(
        "s".to_owned(),
        statement("SELECT random() AS r, a FROM t ORDER BY a  "),
    )];
    warm.chain_page(&changed, 10, &stop)
        .expect("the statement is remade");
    let mut remade = changed.to_vec();
    remade.push(over[1].clone());
    let now = first_column(
        &warm
            .chain_page(&remade, 10, &stop)
            .expect("over the new one"),
    );
    assert_ne!(
        now, before,
        "the filter over the old statement was not kept"
    );
}

#[test]
fn a_chain_page_is_the_page_a_cold_read_gives() {
    let stop = PreviewStop::default();
    let chains = [
        vec![(
            "o".to_owned(),
            PreviewOp::OrderBy("\"order\" DESC".to_owned()),
        )],
        vec![(
            "w".to_owned(),
            PreviewOp::Where("house_age > 20".to_owned()),
        )],
        vec![
            (
                "w".to_owned(),
                PreviewOp::Where("house_age IS NULL OR house_age > 20".to_owned()),
            ),
            ("o".to_owned(), PreviewOp::OrderBy("city".to_owned())),
        ],
        vec![(
            "s".to_owned(),
            statement("SELECT city, count(*) AS n FROM t GROUP BY city ORDER BY city"),
        )],
    ];
    let mut warm = open(Path::new(WITH_NULLS), &[]);
    for chain in &chains {
        let cold = brightfield_engine::preview_first_page(
            Path::new(WITH_NULLS),
            FileReader::Csv,
            "t",
            chain,
            10,
        )
        .expect("the cold read");
        let warm_page = warm.chain_page(chain, 10, &stop).expect("the warm read");
        assert_eq!(warm_page, cold, "{chain:?}");
        let cold_count = brightfield_engine::preview_row_count_stoppable(
            Path::new(WITH_NULLS),
            FileReader::Csv,
            "t",
            chain,
            brightfield_engine::PreviewBounds::new(&stop),
            PreviewExtensions::none(),
        )
        .expect("the cold count");
        assert_eq!(
            warm.chain_row_count(chain, &stop),
            Ok(cold_count),
            "{chain:?}"
        );
        let (rows, _) = warm
            .chain_profile(chain, &chain.last().expect("a step").0, &stop)
            .expect("the profile");
        assert_eq!(rows, cold_count, "{chain:?}");
    }
}

#[test]
fn a_chain_read_refuses_a_table_the_open_made_and_a_file() {
    let dir = TempDir::new("chain-refuse");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let upstream = [("kept".to_owned(), PreviewOp::Where("a > 1".to_owned()))];
    let mut warm = open(&data, &upstream);
    let stop = PreviewStop::default();
    let refused = warm
        .chain_page(&[("KEPT".to_owned(), statement("SELECT 1"))], 10, &stop)
        .expect_err("the name is a table the open made");
    assert!(engine(refused).contains("cannot be previewed under that name"));
    let file = [(
        "f".to_owned(),
        PreviewOp::ReadFile {
            path: data.clone(),
            reader: FileReader::Csv,
        },
    )];
    let refused = warm
        .chain_page(&file, 10, &stop)
        .expect_err("a file is read at the open");
    assert!(engine(refused).contains("when the preview opens"));
    // The first step reads the last table the open made.
    let page = warm
        .chain_page(
            &[("w".to_owned(), PreviewOp::Where("true".to_owned()))],
            10,
            &stop,
        )
        .expect("a step over the upstream");
    assert_eq!(rows(&page), 1);
}

#[test]
fn a_stopped_chain_read_leaves_the_next_one_whole() {
    let dir = TempDir::new("chain-stopped");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let mut warm = open(&data, &[]);
    let slow = [(
        "s".to_owned(),
        statement("SELECT sum(range) AS n FROM range(1000000000000000)"),
    )];
    let stop = PreviewStop::default();
    let stopper = stop.clone();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        stopper.stop();
    });
    let refused = warm
        .chain_page(&slow, 10, &stop)
        .expect_err("the read was stopped");
    timer.join().expect("the timer");
    assert_eq!(refused, PreviewRefusal::Superseded);

    let fresh = PreviewStop::default();
    let quick = [("s".to_owned(), statement("SELECT a FROM t"))];
    assert_eq!(warm.chain_row_count(&quick, &fresh), Ok(2));
    // A read stopped before it starts leaves the tables a newer read made.
    let drawn = [("s".to_owned(), statement("SELECT random() AS r FROM t"))];
    let first = first_column(&warm.chain_page(&drawn, 10, &fresh).expect("drawn"));
    let stop = PreviewStop::default();
    stop.stop();
    assert_eq!(
        warm.chain_row_count(&slow, &stop),
        Err(PreviewRefusal::Superseded)
    );
    let again = first_column(&warm.chain_page(&drawn, 10, &fresh).expect("drawn again"));
    assert_eq!(again, first, "the stopped read did not replace the table");
}

#[test]
fn a_table_four_reads_in_a_row_did_not_ask_for_is_dropped() {
    let dir = TempDir::new("chain-dropped");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n3,z\n");
    let mut warm = open(&data, &[]);
    let stop = PreviewStop::default();
    let filter = [("g".to_owned(), PreviewOp::Where("a > 2".to_owned()))];
    let other = [("s".to_owned(), statement("SELECT a FROM t"))];
    let reads_g = [("x".to_owned(), statement("SELECT * FROM g"))];
    assert_eq!(warm.chain_row_count(&filter, &stop), Ok(1));
    // Three reads that do not ask for it, and the next may still read it, as
    // the profile after a filter's count and page reads the statement's.
    for _ in 0..3 {
        assert_eq!(warm.chain_row_count(&other, &stop), Ok(3));
    }
    assert_eq!(warm.chain_row_count(&reads_g, &stop), Ok(1));
    // Four that do not, and it is gone.
    for _ in 0..4 {
        assert_eq!(warm.chain_row_count(&other, &stop), Ok(3));
    }
    let refused = warm
        .chain_row_count(&reads_g, &stop)
        .expect_err("the filter's table was dropped");
    let why = engine(refused);
    assert!(why.contains("Table with name g does not exist"), "{why}");
}

#[test]
fn redrafting_a_step_that_previously_made_a_view_drops_the_view_cleanly() {
    let dir = TempDir::new("warm-view-redraft");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let mut warm = open(&data, &[]);
    let stop = PreviewStop::default();
    let first = warm
        .read(
            "d",
            Some("t"),
            &PreviewOp::Model(
                "CREATE OR REPLACE VIEW \"d\" AS SELECT a FROM t WHERE a = 1;".to_owned(),
            ),
            10,
            &stop,
        )
        .expect("first draft makes a view");
    assert_eq!(first.rows, 1);
    let second = warm
        .read(
            "d",
            Some("t"),
            &PreviewOp::Model(
                "CREATE OR REPLACE TABLE \"d\" AS SELECT a FROM t WHERE a = 2;".to_owned(),
            ),
            10,
            &stop,
        )
        .expect("redrafting over a prior view drops the view and makes the table");
    assert_eq!(second.rows, 1);
}

#[test]
fn warm_read_ddl_rolls_back_mutations_so_the_base_table_stays_whole() {
    let dir = TempDir::new("warm-ddl-rollback");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let mut warm = open(&data, &[]);
    let stop = PreviewStop::default();
    assert!(warm.has_table("t"));

    let alter = PreviewOp::Ddl {
        model: "ALTER TABLE \"t\" ADD COLUMN \"extra\" INTEGER DEFAULT (7);\n".to_owned(),
        inspect: Some("t".to_owned()),
        summary: "DDL validated; Run alters the table.".to_owned(),
    };
    let page = warm
        .read_ddl(&alter, 10, &stop)
        .expect("alter previews")
        .expect("alter returns page");
    assert_eq!(page.rows, 2);
    assert_eq!(page.missing.len(), 3);

    let truncate = PreviewOp::Ddl {
        model: "TRUNCATE TABLE \"t\";\n".to_owned(),
        inspect: Some("t".to_owned()),
        summary: "DDL validated; Run truncates the table.".to_owned(),
    };
    let trunc_page = warm
        .read_ddl(&truncate, 10, &stop)
        .expect("truncate previews")
        .expect("truncate returns page");
    assert_eq!(trunc_page.rows, 0);

    let drop = PreviewOp::Ddl {
        model: "DROP TABLE \"t\";\n".to_owned(),
        inspect: None,
        summary: "DDL validated; Run drops the table.".to_owned(),
    };
    assert!(warm
        .read_ddl(&drop, 10, &stop)
        .expect("drop validates")
        .is_none());

    let idx = PreviewOp::Ddl {
        model: "CREATE INDEX \"idx_t\" ON \"t\" (\"a\");\n".to_owned(),
        inspect: None,
        summary: "DDL validated; Run creates the index.".to_owned(),
    };
    assert!(warm
        .read_ddl(&idx, 10, &stop)
        .expect("index validates")
        .is_none());

    // After all four rolled-back DDL edits, `t` still holds its original 2 rows and 2 columns.
    let after = warm
        .read(
            "check_t",
            Some("t"),
            &PreviewOp::Model("CREATE OR REPLACE TABLE \"check_t\" AS SELECT * FROM t;".to_owned()),
            10,
            &stop,
        )
        .expect("base table remains intact after rolled-back DDL edits");
    assert_eq!(after.rows, 2);
    assert_eq!(after.missing.len(), 2);

    // An interrupted DDL preview drops its watchdog before rolling back, so
    // the base table stays intact and a subsequent `read_ddl` can open a fresh
    // transaction cleanly.
    let stop_slow = PreviewStop::default();
    let stopper = stop_slow.clone();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(80));
        stopper.stop();
    });
    let slow_ddl = PreviewOp::Ddl {
        model: "TRUNCATE TABLE \"t\";\nCREATE OR REPLACE VIEW \"v_slow\" AS SELECT sum(range) AS n FROM range(1000000000000000);\n".to_owned(),
        inspect: Some("v_slow".to_owned()),
        summary: "DDL validated.".to_owned(),
    };
    let interrupted = warm
        .read_ddl(&slow_ddl, 10, &stop_slow)
        .expect_err("slow DDL preview is interrupted");
    timer.join().expect("timer joins");
    assert_eq!(interrupted, PreviewRefusal::Superseded);

    let fresh = PreviewStop::default();
    let still_intact = warm
        .read(
            "after_interrupt",
            Some("t"),
            &PreviewOp::Model(
                "CREATE OR REPLACE TABLE \"after_interrupt\" AS SELECT * FROM t;".to_owned(),
            ),
            10,
            &fresh,
        )
        .expect("base table is intact after interrupted truncate DDL");
    assert_eq!(still_intact.rows, 2);

    let follow_up = warm
        .read_ddl(&alter, 10, &fresh)
        .expect("subsequent read_ddl starts a fresh transaction cleanly")
        .expect("alter yields page");
    assert_eq!(follow_up.rows, 2);
    assert_eq!(follow_up.missing.len(), 3);
}

#[test]
fn warm_preview_open_tracks_upstream_ddl_targets_and_chain_steps() {
    let dir = TempDir::new("warm-ddl-upstream");
    let data = dir.file("t.csv", "a,c\n1,x\n2,y\n");
    let stop = PreviewStop::default();

    // Upstream `create_index` (`inspect: None`) keeps `previous` on `"t"` so
    // downstream `chain_page` and `chain_row_count` read `"t"` cleanly.
    let index_op = PreviewOp::Ddl {
        model: "CREATE INDEX \"idx_t_a\" ON \"t\" (\"a\");\n".to_owned(),
        inspect: None,
        summary: "DDL validated; Run creates the index.".to_owned(),
    };
    let mut warm_idx = open(&data, &[("table_ddl_create_index".to_owned(), index_op)]);
    let filt = [("filtered".to_owned(), PreviewOp::Where("a > 1".to_owned()))];
    let page = warm_idx
        .chain_page(&filt, 10, &stop)
        .expect("chain_page after create_index reads root table");
    assert_eq!(rows(&page), 1);
    assert_eq!(
        warm_idx
            .chain_row_count(&filt, &stop)
            .expect("chain_row_count after create_index"),
        1
    );

    // Upstream `alter_table` whose step name differs from `"t"` points `top`
    // at `"t"` so downstream relative steps read the altered table.
    let alter_op = PreviewOp::Ddl {
        model: "ALTER TABLE \"t\" ADD COLUMN \"extra\" INTEGER;\n".to_owned(),
        inspect: Some("t".to_owned()),
        summary: "DDL validated; Run alters the table.".to_owned(),
    };
    let mut warm_alter = open(&data, &[("table_ddl_alter_table".to_owned(), alter_op)]);
    let alter_page = warm_alter
        .chain_page(&filt, 10, &stop)
        .expect("chain_page after alter_table reads altered table");
    assert_eq!(columns(&alter_page), ["a", "c", "extra"]);
    assert_eq!(rows(&alter_page), 1);

    // Upstream `create_table` with custom `target` and `rename_table` update
    // `has_table` from DuckDB's live catalog (tracking created/renamed tables
    // and dropping stale renamed-away names).
    let create_op = PreviewOp::Ddl {
        model: "CREATE TABLE \"custom_t\" (\"k\" INTEGER);\n".to_owned(),
        inspect: Some("custom_t".to_owned()),
        summary: "DDL validated; Run creates the relation.".to_owned(),
    };
    let rename_op = PreviewOp::Ddl {
        model: "ALTER TABLE \"t\" RENAME TO \"t_renamed\";\n".to_owned(),
        inspect: Some("t_renamed".to_owned()),
        summary: "DDL validated; Run renames the table.".to_owned(),
    };
    let warm_created = open(
        &data,
        &[
            ("step_create_custom".to_owned(), create_op),
            ("step_rename_t".to_owned(), rename_op),
        ],
    );
    assert!(warm_created.has_table("custom_t"));
    assert!(warm_created.has_table("t_renamed"));
    assert!(!warm_created.has_table("t"));
    assert!(!warm_created.has_table("step_create_custom"));
}

// ---------------------------------------------------------------------------
// Multi-step Protocol DB warm preview, prefix replay cache, in-place guard,
// and schema introspection tests
// ---------------------------------------------------------------------------

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use brightfield_engine::{PrefixStatement, ProtocolDbGate, ProtocolPreviewOpen};

fn create_duckdb_with_sql(path: &Path, sql: &str) {
    let conn = duckdb::Connection::open(path).expect("open DuckDB file");
    conn.execute_batch(sql).expect("seed DuckDB file");
}

fn scalar_i64(batches: &[RecordBatch], col: &str) -> i64 {
    let batch = batches.first().expect("at least one batch");
    let idx = batch
        .schema()
        .index_of(col)
        .unwrap_or_else(|_| panic!("column {col} present"));
    let text = duckdb::arrow::util::display::array_value_to_string(batch.column(idx), 0)
        .expect("value formats");
    text.parse::<i64>()
        .unwrap_or_else(|_| panic!("expected i64 for {col}, got {text:?}"))
}

fn col_strings(batches: &[RecordBatch], col: &str) -> Vec<String> {
    batches
        .iter()
        .flat_map(|batch| {
            let idx = batch
                .schema()
                .index_of(col)
                .unwrap_or_else(|_| panic!("column {col} present"));
            let array = batch.column(idx);
            (0..batch.num_rows()).map(move |row| {
                duckdb::arrow::util::display::array_value_to_string(array, row)
                    .expect("value formats")
            })
        })
        .collect()
}

fn prefix(sql: &str, target_table: Option<&str>, reads: &[&str]) -> PrefixStatement {
    PrefixStatement {
        sql: sql.to_owned(),
        target_table: target_table.map(str::to_owned),
        read_tables: reads.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn open_protocol(
    db_path: Option<&Path>,
    tables: &[String],
    later_in_place_tables: &BTreeSet<String>,
    protocol_dir: Option<&Path>,
    params: &BTreeMap<String, String>,
    step_sql: &str,
    gate: &ProtocolDbGate,
) -> Result<WarmPreview, PreviewRefusal> {
    let stop = PreviewStop::default();
    WarmPreview::open_from_protocol_db(ProtocolPreviewOpen {
        db_path,
        tables,
        later_in_place_tables,
        protocol_dir,
        granted_paths: &[],
        params,
        step_sql,
        upstream: &[],
        file_limit: PREVIEW_FILE_LIMIT_BYTES,
        stop: &stop,
        extensions: PreviewExtensions::none(),
        db_gate: gate,
        snapshot_revision: 1,
    })
}

#[test]
fn protocol_db_warm_preview_copies_tables_detaches_and_locks_external_access() {
    let dir = TempDir::new("proto-copy-detach-lock");
    let db_path = dir.path().join("protocol.duckdb");
    let ungranted = dir.file("secret.csv", "k\n99\n");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE orders (id INTEGER, amount INTEGER); \
         INSERT INTO orders VALUES (1, 10), (2, 20), (3, 30);",
    );
    let gate = ProtocolDbGate::new();
    let tables = vec!["orders".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "SELECT sum(amount) AS total, count(*) AS n FROM orders",
        &gate,
    )
    .expect("protocol db preview opens");

    assert!(
        !warm.attached_databases().iter().any(|d| d == "__bf_src"),
        "source database must be detached after copy, got {:?}",
        warm.attached_databases()
    );
    assert_eq!(warm.snapshot_revision(), 1);
    assert!(warm.loaded_tables().contains("orders"));

    let stop = PreviewStop::default();
    let result = warm
        .preview_step_script(
            &[],
            "SELECT sum(amount) AS total, count(*) AS n FROM orders",
            &BTreeSet::from(["orders".to_owned()]),
            &empty_set,
            10,
            &stop,
        )
        .expect("aggregate query previews");
    assert_eq!(result.total_rows, 1);
    assert_eq!(scalar_i64(&result.page.batches, "total"), 60);
    assert_eq!(scalar_i64(&result.page.batches, "n"), 3);
    assert_eq!(result.profiles.len(), 2);

    let ungranted_sql = format!(
        "SELECT * FROM read_csv('{}')",
        ungranted.to_string_lossy().replace('\'', "''")
    );
    let refused = warm
        .preview_step_script(&[], &ungranted_sql, &empty_set, &empty_set, 10, &stop)
        .expect_err("ungranted read_csv must fail when external access is locked");
    let msg = engine(refused);
    assert!(
        msg.contains("external access") || msg.contains("Permission Error"),
        "unexpected refusal message: {msg}"
    );
}

#[test]
fn protocol_db_warm_preview_preloads_local_files_and_substitutes_arc_params() {
    let dir = TempDir::new("proto-preload-params");
    let proto_dir = dir.path().join("proto");
    std::fs::create_dir_all(proto_dir.join("data")).expect("data dir");
    std::fs::write(proto_dir.join("data/in.csv"), "id,val\n1,10\n2,20\n3,30\n")
        .expect("write local csv");
    let ungranted = dir.file("outside.csv", "id\n1\n");

    let step_sql = "SELECT id, val FROM read_csv('data/in.csv') ORDER BY id LIMIT CAST(getenv('ARC_PARAM_LIMIT') AS INTEGER)";
    let params = BTreeMap::from([("LIMIT".to_owned(), "2".to_owned())]);
    let gate = ProtocolDbGate::new();
    let empty_set = BTreeSet::new();
    let mut warm = open_protocol(
        None,
        &[],
        &empty_set,
        Some(&proto_dir),
        &params,
        step_sql,
        &gate,
    )
    .expect("protocol preview opens with preloaded csv");

    let stop = PreviewStop::default();
    let result = warm
        .preview_step_script(&[], step_sql, &empty_set, &empty_set, 10, &stop)
        .expect("preloaded csv and ARC_PARAM_LIMIT substitute cleanly");
    assert_eq!(result.total_rows, 2);
    assert_eq!(col_strings(&result.page.batches, "id"), ["1", "2"]);
    assert_eq!(col_strings(&result.page.batches, "val"), ["10", "20"]);

    let ungranted_sql = format!(
        "SELECT * FROM read_csv('{}')",
        ungranted.to_string_lossy().replace('\'', "''")
    );
    let refused = warm
        .preview_step_script(&[], &ungranted_sql, &empty_set, &empty_set, 10, &stop)
        .expect_err("ungranted file remains blocked after preload");
    let msg = engine(refused);
    assert!(
        msg.contains("external access") || msg.contains("Permission Error"),
        "unexpected refusal message: {msg}"
    );
}

#[test]
fn multi_statement_self_referential_script_does_not_drift_across_repeated_previews() {
    let gate = ProtocolDbGate::new();
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(None, &[], &empty_set, None, &empty_params, "", &gate)
        .expect("empty protocol preview opens");

    let stmts = vec![
        prefix(
            "CREATE TABLE a AS SELECT unnest([1, 2, 3]) AS x;",
            Some("a"),
            &[],
        ),
        prefix(
            "CREATE OR REPLACE TABLE a AS SELECT x + 1 AS x FROM a;",
            Some("a"),
            &["a"],
        ),
    ];
    let reads_a = BTreeSet::from(["a".to_owned()]);
    let stop = PreviewStop::default();

    let first = warm
        .preview_step_script(
            &stmts,
            "SELECT sum(x) AS total FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("first preview");
    let second = warm
        .preview_step_script(
            &stmts,
            "SELECT sum(x) AS total FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("second preview");
    let edited = warm
        .preview_step_script(
            &stmts,
            "SELECT sum(x) + 10 AS total FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("edited preview");

    let first_total = scalar_i64(&first.page.batches, "total");
    let second_total = scalar_i64(&second.page.batches, "total");
    let edited_total = scalar_i64(&edited.page.batches, "total");
    assert_eq!(first_total, 9);
    assert_eq!(second_total, first_total);
    assert_eq!(edited_total, first_total + 10);
}

#[test]
fn single_self_referential_step_on_protocol_db_returns_in_place_refusal() {
    let dir = TempDir::new("proto-in-place-single");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE orders (id INTEGER); INSERT INTO orders VALUES (1);",
    );

    let gate = ProtocolDbGate::new();
    let tables = vec!["orders".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens");

    let script_in_place = BTreeSet::from(["orders".to_owned()]);
    let refused = warm
        .preview_step_script(
            &[],
            "SELECT * FROM orders",
            &BTreeSet::from(["orders".to_owned()]),
            &script_in_place,
            10,
            &PreviewStop::default(),
        )
        .expect_err("self-referential step on existing table must refuse");
    assert_eq!(
        refused,
        PreviewRefusal::InPlaceMutation {
            table: "orders".to_owned()
        }
    );
}

#[test]
fn self_referential_prefix_read_then_replace_or_later_step_mutation_returns_in_place_refusal() {
    let dir = TempDir::new("proto-in-place-cases");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE orders (id INTEGER, ok BOOLEAN); INSERT INTO orders VALUES (1, true);",
    );

    let gate = ProtocolDbGate::new();
    let tables = vec!["orders".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let reads_orders = BTreeSet::from(["orders".to_owned()]);
    let stop = PreviewStop::default();

    let mut warm = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens");

    // Case (a): prefix statement 1 replaces `orders` while reading `orders`.
    let case_a = vec![prefix(
        "CREATE OR REPLACE TABLE orders AS SELECT id + 1 AS id, ok FROM orders;",
        Some("orders"),
        &["orders"],
    )];
    let refused_a = warm
        .preview_step_script(
            &case_a,
            "SELECT * FROM orders",
            &reads_orders,
            &empty_set,
            10,
            &stop,
        )
        .expect_err("case (a) must refuse");
    assert_eq!(
        refused_a,
        PreviewRefusal::InPlaceMutation {
            table: "orders".to_owned()
        }
    );

    // Case (b): active query (stmt 1) reads `orders` and stmt 2 replaces `orders`.
    let refused_b = warm
        .preview_step_script(
            &[],
            "SELECT * FROM orders WHERE ok",
            &reads_orders,
            &BTreeSet::from(["orders".to_owned()]),
            10,
            &stop,
        )
        .expect_err("case (b) must refuse");
    assert_eq!(
        refused_b,
        PreviewRefusal::InPlaceMutation {
            table: "orders".to_owned()
        }
    );

    // Case (c): a later step in the Protocol mutates `orders` in place.
    let later = BTreeSet::from(["orders".to_owned()]);
    let mut warm_later = open_protocol(
        Some(&db_path),
        &tables,
        &later,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens with later_in_place_tables");
    let refused_c = warm_later
        .preview_step_script(
            &[],
            "SELECT * FROM orders",
            &reads_orders,
            &empty_set,
            10,
            &stop,
        )
        .expect_err("case (c) must refuse");
    assert_eq!(
        refused_c,
        PreviewRefusal::InPlaceMutation {
            table: "orders".to_owned()
        }
    );
}

#[test]
fn warm_preview_introspect_schema_returns_tables_columns_and_functions() {
    let dir = TempDir::new("proto-introspect");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE metrics (id INTEGER, label VARCHAR); INSERT INTO metrics VALUES (1, 'ok');",
    );

    let gate = ProtocolDbGate::new();
    let tables = vec!["metrics".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens");

    let initial = warm.introspect_schema();
    let metrics = initial
        .tables
        .iter()
        .find(|(t, _)| t == "metrics")
        .expect("metrics table present");
    assert_eq!(
        metrics.1,
        vec![
            ("id".to_owned(), "INTEGER".to_owned()),
            ("label".to_owned(), "VARCHAR".to_owned()),
        ]
    );
    for builtin in ["coalesce", "count", "sum"] {
        assert!(
            initial.functions.iter().any(|f| f == builtin),
            "missing builtin {builtin}"
        );
    }

    let stop = PreviewStop::default();
    let with_macro = vec![prefix("CREATE MACRO double_it(n) AS n * 2;", None, &[])];
    warm.preview_step_script(
        &with_macro,
        "SELECT double_it(id) AS d FROM metrics",
        &BTreeSet::from(["metrics".to_owned()]),
        &empty_set,
        10,
        &stop,
    )
    .expect("macro prefix previews");
    assert!(
        warm.introspect_schema()
            .functions
            .iter()
            .any(|f| f == "double_it"),
        "prefix-defined macro must appear in introspect_schema"
    );

    warm.preview_step_script(
        &[],
        "SELECT id FROM metrics",
        &BTreeSet::from(["metrics".to_owned()]),
        &empty_set,
        10,
        &stop,
    )
    .expect("empty prefix previews after macro teardown");
    assert!(
        !warm
            .introspect_schema()
            .functions
            .iter()
            .any(|f| f == "double_it"),
        "torn-down macro must disappear from introspect_schema"
    );
}

struct ChildGuard(Option<Child>, Option<std::process::ChildStdin>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        drop(self.1.take());
        if let Some(mut child) = self.0.take() {
            let _ = child.wait();
        }
    }
}

#[test]
#[ignore = "helper child process for cross-process DuckDB file lock contention test"]
fn helper_hold_duckdb_write_lock() {
    let db_path = std::env::var("BF_TEST_LOCK_DB").expect("BF_TEST_LOCK_DB");
    let conn = duckdb::Connection::open(&db_path).expect("open db read-write");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS lock_t (x INTEGER); \
         BEGIN TRANSACTION; \
         INSERT INTO lock_t VALUES (1);",
    )
    .expect("hold write lock");
    let mut stdout = std::io::stdout();
    writeln!(stdout, "LOCKED").expect("signal locked");
    stdout.flush().expect("flush stdout");
    let mut buf = [0u8; 1];
    let _ = std::io::stdin().read(&mut buf);
    let _ = conn.execute_batch("ROLLBACK;");
}

#[test]
fn protocol_db_warm_preview_skips_attach_when_run_active_and_handles_external_lock() {
    let dir = TempDir::new("proto-gate-and-lock");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1);",
    );

    // Case (a): request constructed before guard is acquired still returns RunInProgress.
    let gate = ProtocolDbGate::for_db(&db_path);
    let tables = vec!["t".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let stop = PreviewStop::default();
    let open = ProtocolPreviewOpen {
        db_path: Some(&db_path),
        tables: &tables,
        later_in_place_tables: &empty_set,
        protocol_dir: None,
        granted_paths: &[],
        params: &empty_params,
        step_sql: "",
        upstream: &[],
        file_limit: PREVIEW_FILE_LIMIT_BYTES,
        stop: &stop,
        extensions: PreviewExtensions::none(),
        db_gate: &gate,
        snapshot_revision: 1,
    };
    let run_guard = gate.begin_run_guard();
    assert!(gate.is_run_active());
    let refused =
        WarmPreview::open_from_protocol_db(open).expect_err("must skip attach when run active");
    assert_eq!(refused, PreviewRefusal::RunInProgress);
    drop(run_guard);
    assert!(!gate.is_run_active());

    // Case (b): symlinked non-existent path resolves to the same Arc as the canonical path after creation.
    #[cfg(unix)]
    {
        let real_parent = dir.path().join("real_parent");
        std::fs::create_dir_all(&real_parent).expect("create real_parent");
        let link_parent = dir.path().join("link_parent");
        std::os::unix::fs::symlink(&real_parent, &link_parent).expect("create symlink");
        let via_link = link_parent.join("nested").join("future.duckdb");
        let g_before = ProtocolDbGate::for_db(&via_link);
        std::fs::create_dir_all(real_parent.join("nested")).expect("create nested dir");
        let real_db = real_parent.join("nested").join("future.duckdb");
        create_duckdb_with_sql(&real_db, "CREATE TABLE x (a INTEGER);");
        let g_after = ProtocolDbGate::for_db(&real_db);
        assert!(
            Arc::ptr_eq(&g_before, &g_after),
            "symlinked pre-creation path must share gate Arc with canonical post-creation path"
        );
    }

    // Case (c): cross-process DuckDB write lock produces a clean refusal without hanging.
    let lock_db = dir.path().join("locked.duckdb");
    create_duckdb_with_sql(&lock_db, "CREATE TABLE lock_t (x INTEGER);");
    let exe = std::env::current_exe().expect("current test binary");
    let mut child = Command::new(exe)
        .arg("--ignored")
        .arg("--exact")
        .arg("helper_hold_duckdb_write_lock")
        .arg("--nocapture")
        .env("BF_TEST_LOCK_DB", &lock_db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn lock holder child");
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().expect("child stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let mut locked = false;
    while reader.read_line(&mut line).expect("read child stdout") > 0 {
        if line.trim() == "LOCKED" {
            locked = true;
            break;
        }
        line.clear();
    }
    let _child_guard = ChildGuard(Some(child), stdin);
    assert!(locked, "lock holder child must report LOCKED");

    let lock_gate = ProtocolDbGate::new();
    assert!(!lock_gate.is_run_active());
    let started = std::time::Instant::now();
    let lock_tables = vec!["lock_t".to_owned()];
    let lock_refused = open_protocol(
        Some(&lock_db),
        &lock_tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &lock_gate,
    )
    .expect_err("externally locked DuckDB file must fail cleanly");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "external lock refusal must not hang (took {:?})",
        started.elapsed()
    );
    let msg = engine(lock_refused);
    assert!(
        msg.to_lowercase().contains("lock"),
        "expected lock refusal message, got: {msg}"
    );
}

#[test]
fn prefix_cache_rebuild_drops_non_replace_views_types_macros_and_variables() {
    let gate = ProtocolDbGate::new();
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(None, &[], &empty_set, None, &empty_params, "", &gate)
        .expect("empty protocol preview opens");

    let stmt1 = prefix(
        "CREATE VIEW v AS SELECT 1 AS x; CREATE TYPE mood AS ENUM ('ok', 'bad');",
        None,
        &[],
    );
    let stmt2 = prefix(
        "CREATE MACRO bump(n) AS n + 1; SET VARIABLE k = 5;",
        None,
        &[],
    );
    let stop = PreviewStop::default();

    let full = warm
        .preview_step_script(
            &[stmt1.clone(), stmt2.clone()],
            "SELECT bump(x) + getvariable('k') AS ans FROM v",
            &BTreeSet::from(["v".to_owned()]),
            &empty_set,
            10,
            &stop,
        )
        .expect("full 3-statement prefix previews");
    assert_eq!(scalar_i64(&full.page.batches, "ans"), 7);
    assert!(warm
        .introspect_schema()
        .functions
        .iter()
        .any(|f| f == "bump"));

    // Move cursor back to statement 2 (shorter prefix: only stmt1 runs).
    let shorter = warm
        .preview_step_script(
            std::slice::from_ref(&stmt1),
            "SELECT x FROM v",
            &BTreeSet::from(["v".to_owned()]),
            &empty_set,
            10,
            &stop,
        )
        .expect("shorter prefix rebuilds without already-exists errors");
    assert_eq!(scalar_i64(&shorter.page.batches, "x"), 1);
    assert!(
        !warm
            .introspect_schema()
            .functions
            .iter()
            .any(|f| f == "bump"),
        "bump macro must be dropped after shrinking prefix"
    );
    assert!(
        warm.preview_step_script(
            std::slice::from_ref(&stmt1),
            "SELECT bump(1)",
            &empty_set,
            &empty_set,
            10,
            &stop
        )
        .is_err(),
        "statement 2 must not see bump defined only in statement 2"
    );
    let var_check = warm.preview_step_script(
        std::slice::from_ref(&stmt1),
        "SELECT getvariable('k') IS NULL AS k_is_null",
        &empty_set,
        &empty_set,
        10,
        &stop,
    );
    match var_check {
        Err(_) => {}
        Ok(res) => assert_eq!(
            col_strings(&res.page.batches, "k_is_null"),
            ["true"],
            "statement 2 must not see variable k defined only in statement 2"
        ),
    }

    // Move cursor back to statement 3 again.
    let again = warm
        .preview_step_script(
            &[stmt1, stmt2],
            "SELECT bump(x) + getvariable('k') AS ans FROM v",
            &BTreeSet::from(["v".to_owned()]),
            &empty_set,
            10,
            &stop,
        )
        .expect("re-expanding prefix succeeds with zero already-exists errors");
    assert_eq!(scalar_i64(&again.page.batches, "ans"), 7);
    assert!(warm
        .introspect_schema()
        .functions
        .iter()
        .any(|f| f == "bump"));
}

#[test]
fn prefix_cache_rebuild_rolls_back_cleanly_on_mid_rebuild_error_or_stop() {
    let dir = TempDir::new("proto-prefix-rollback");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE a (x INTEGER); INSERT INTO a VALUES (10), (20);",
    );

    let gate = ProtocolDbGate::new();
    let tables = vec!["a".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens");

    let stmt1 = prefix(
        "CREATE VIEW v AS SELECT 1 AS vx; SET VARIABLE k = 5; CREATE OR REPLACE TABLE a AS SELECT 100 AS x;",
        Some("a"),
        &[],
    );
    let stop = PreviewStop::default();
    let reads_a_v = BTreeSet::from(["a".to_owned(), "v".to_owned()]);

    let first = warm
        .preview_step_script(
            std::slice::from_ref(&stmt1),
            "SELECT sum(x) AS s, getvariable('k') AS k, (SELECT vx FROM v) AS vx FROM a",
            &reads_a_v,
            &empty_set,
            10,
            &stop,
        )
        .expect("initial prefix succeeds");
    assert_eq!(scalar_i64(&first.page.batches, "s"), 100);
    assert_eq!(scalar_i64(&first.page.batches, "k"), 5);
    assert_eq!(scalar_i64(&first.page.batches, "vx"), 1);

    // Trigger a rebuild that fails mid-way (after teardown has reset variable k).
    let broken_stmt2 = prefix(
        "CREATE TABLE bad AS SELECT * FROM missing_tbl;",
        Some("bad"),
        &[],
    );
    assert!(
        warm.preview_step_script(
            &[stmt1.clone(), broken_stmt2],
            "SELECT 1",
            &empty_set,
            &empty_set,
            10,
            &stop,
        )
        .is_err(),
        "broken statement 2 must fail"
    );

    // Revert to the original prefix: must rebuild cleanly (stale flag set), restoring k = 5 and zero already-exists errors.
    let reverted = warm
        .preview_step_script(
            std::slice::from_ref(&stmt1),
            "SELECT sum(x) AS s, getvariable('k') AS k, (SELECT vx FROM v) AS vx FROM a",
            &reads_a_v,
            &empty_set,
            10,
            &stop,
        )
        .expect("reverted prefix rebuilds cleanly after failed rebuild");
    assert_eq!(scalar_i64(&reverted.page.batches, "s"), 100);
    assert_eq!(scalar_i64(&reverted.page.batches, "k"), 5);
    assert_eq!(scalar_i64(&reverted.page.batches, "vx"), 1);

    // Trigger a stopped mid-rebuild (after teardown has reset variable k).
    let slow_stmt2 = prefix(
        "CREATE TABLE slow_t AS SELECT sum(range) AS n FROM range(1000000000000000);",
        Some("slow_t"),
        &[],
    );
    let stop_slow = PreviewStop::default();
    let stopper = stop_slow.clone();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(80));
        stopper.stop();
    });
    let stopped_res = warm.preview_step_script(
        &[stmt1.clone(), slow_stmt2],
        "SELECT 1",
        &empty_set,
        &empty_set,
        10,
        &stop_slow,
    );
    timer.join().expect("timer thread joins");
    assert_eq!(
        stopped_res.expect_err("stopped rebuild must refuse"),
        PreviewRefusal::Superseded
    );

    // Revert to the original prefix again after stop: still clean with k = 5 and zero already-exists errors.
    let after_stop = warm
        .preview_step_script(
            &[stmt1],
            "SELECT sum(x) AS s, getvariable('k') AS k, (SELECT vx FROM v) AS vx FROM a",
            &reads_a_v,
            &empty_set,
            10,
            &stop,
        )
        .expect("reverted prefix rebuilds cleanly after stopped rebuild");
    assert_eq!(scalar_i64(&after_stop.page.batches, "s"), 100);
    assert_eq!(scalar_i64(&after_stop.page.batches, "k"), 5);
    assert_eq!(scalar_i64(&after_stop.page.batches, "vx"), 1);

    // Empty prefix must show identical pristine rows from base table `a`.
    let pristine = warm
        .preview_step_script(
            &[],
            "SELECT sum(x) AS s FROM a",
            &BTreeSet::from(["a".to_owned()]),
            &empty_set,
            10,
            &stop,
        )
        .expect("empty prefix restores pristine base table");
    assert_eq!(scalar_i64(&pristine.page.batches, "s"), 30);
}

#[test]
fn preload_rejects_crafted_reader_options_and_accepts_literal_options() {
    let dir = TempDir::new("proto-preload-options");
    let proto_dir = dir.path().join("proto");
    std::fs::create_dir_all(proto_dir.join("data")).expect("data dir");
    std::fs::write(proto_dir.join("data/in.csv"), "id,val\n1,10\n2,NA\n3,30\n")
        .expect("write local csv");
    let outside = dir.file("secret.csv", "k\n42\n");
    let outside_escaped = outside.to_string_lossy().replace('\'', "''");

    let crafted_subquery = format!(
        "SELECT * FROM read_csv('data/in.csv', header=(SELECT count(*) > 0 FROM read_csv('{outside_escaped}')))"
    );
    let crafted_getenv = "SELECT * FROM read_csv('data/in.csv', nullstr=getenv('SECRET'))";
    let crafted_fn = "SELECT * FROM read_csv('data/in.csv', delim=concat(',', ''))";
    let safe_literal = "SELECT id, val FROM read_csv('data/in.csv', header=true, delim=',', skip=0, nullstr=['NA', ''], types={'id': 'INTEGER'}) ORDER BY id";
    let combined = format!("{crafted_subquery};\n{crafted_getenv};\n{crafted_fn};\n{safe_literal}");

    let gate = ProtocolDbGate::new();
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(
        None,
        &[],
        &empty_set,
        Some(&proto_dir),
        &empty_params,
        &combined,
        &gate,
    )
    .expect("crafted options are skipped pre-lock instead of executed");

    let stop = PreviewStop::default();
    let refused_subquery = warm
        .preview_step_script(&[], &crafted_subquery, &empty_set, &empty_set, 10, &stop)
        .expect_err("subquery option must remain blocked post-lock");
    let sub_msg = engine(refused_subquery);
    assert!(
        sub_msg.contains("external access")
            || sub_msg.contains("Permission Error")
            || sub_msg.contains("cannot contain subqueries"),
        "unexpected subquery refusal: {sub_msg}"
    );

    let refused_getenv = warm
        .preview_step_script(&[], crafted_getenv, &empty_set, &empty_set, 10, &stop)
        .expect_err("getenv option must remain blocked post-lock");
    let env_msg = engine(refused_getenv);
    assert!(
        env_msg.contains("external access")
            || env_msg.contains("Permission Error")
            || env_msg.contains("getenv does not exist"),
        "unexpected getenv refusal: {env_msg}"
    );

    // A valid scalar expression in options must still be rejected pre-lock and
    // therefore fail with external access off when queried post-lock.
    let refused_fn = warm
        .preview_step_script(&[], crafted_fn, &empty_set, &empty_set, 10, &stop)
        .expect_err("function-call option must not be pre-loaded");
    let fn_msg = engine(refused_fn);
    assert!(
        fn_msg.contains("external access") || fn_msg.contains("Permission Error"),
        "unexpected function-option refusal: {fn_msg}"
    );

    let ok = warm
        .preview_step_script(&[], safe_literal, &empty_set, &empty_set, 10, &stop)
        .expect("safe literal options still pre-load cleanly");
    assert_eq!(ok.total_rows, 3);
    assert_eq!(col_strings(&ok.page.batches, "id"), ["1", "2", "3"]);
    assert_eq!(col_strings(&ok.page.batches, "val"), ["10", "", "30"]);
}

#[test]
fn protocol_db_open_does_not_materialise_views_referencing_external_files() {
    let dir = TempDir::new("proto-skip-views");
    let outside = dir.file("outside.csv", "k\n99\n");
    let outside_escaped = outside.to_string_lossy().replace('\'', "''");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        &format!(
            "CREATE TABLE orders (id INTEGER); \
             INSERT INTO orders VALUES (7); \
             CREATE VIEW ext_view AS SELECT * FROM read_csv('{outside_escaped}');"
        ),
    );

    let gate = ProtocolDbGate::new();
    let tables = vec!["orders".to_owned(), "ext_view".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("base table copies while view is skipped");

    assert!(warm.loaded_tables().contains("orders"));
    assert!(!warm.loaded_tables().contains("ext_view"));

    let stop = PreviewStop::default();
    assert!(
        warm.preview_step_script(
            &[],
            "SELECT * FROM ext_view",
            &BTreeSet::from(["ext_view".to_owned()]),
            &empty_set,
            10,
            &stop,
        )
        .is_err(),
        "skipped view must not exist on the warm connection"
    );
}

#[test]
fn multi_statement_query_sql_is_refused_without_leaking_variables() {
    let gate = ProtocolDbGate::new();
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(None, &[], &empty_set, None, &empty_params, "", &gate)
        .expect("empty protocol preview opens");
    let stop = PreviewStop::default();

    let refused = warm
        .preview_step_script(
            &[],
            "SELECT 1; SET VARIABLE leaked = 42",
            &empty_set,
            &empty_set,
            10,
            &stop,
        )
        .expect_err("multi-statement query_sql must be refused");
    assert!(
        engine(refused).contains("single statement"),
        "expected single-statement refusal"
    );

    let check = warm
        .preview_step_script(
            &[],
            "SELECT getvariable('leaked') IS NULL AS is_missing",
            &empty_set,
            &empty_set,
            10,
            &stop,
        )
        .expect("variable check runs");
    assert_eq!(col_strings(&check.page.batches, "is_missing"), ["true"]);
}

#[test]
fn protocol_db_gate_stops_all_concurrent_registered_stops() {
    let gate = ProtocolDbGate::new();
    let stop1 = PreviewStop::default();
    let stop2 = PreviewStop::default();
    gate.register_stop(&stop1);
    gate.register_stop(&stop2);

    gate.begin_run();
    assert!(stop1.is_stopped(), "first registered stop must fire");
    assert!(stop2.is_stopped(), "second registered stop must fire");
    gate.end_run();

    // Opening and completing a preview must not unregister an unrelated stop.
    let dir = TempDir::new("proto-gate-concurrent");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(&db_path, "CREATE TABLE t (x INTEGER);");
    let stop3 = PreviewStop::default();
    gate.register_stop(&stop3);
    let tables = vec!["t".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let _warm = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("preview opens");
    assert!(!stop3.is_stopped());
    gate.begin_run();
    assert!(stop3.is_stopped(), "concurrent stop must remain registered");
    gate.end_run();
}

#[test]
fn create_temp_table_matching_base_name_tears_down_without_corrupting_base() {
    let dir = TempDir::new("proto-temp-base-shadow");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE a (x INTEGER); INSERT INTO a VALUES (10), (20);",
    );

    let gate = ProtocolDbGate::new();
    let tables = vec!["a".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let mut warm = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens");

    let stop = PreviewStop::default();
    let reads_a = BTreeSet::from(["a".to_owned()]);
    let temp_stmt = prefix("CREATE TEMP TABLE a AS SELECT 999 AS x;", Some("a"), &[]);

    let with_temp = warm
        .preview_step_script(
            std::slice::from_ref(&temp_stmt),
            "SELECT sum(x) AS s FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("CREATE TEMP TABLE a previews");
    assert_eq!(scalar_i64(&with_temp.page.batches, "s"), 999);

    let after_temp = warm
        .preview_step_script(
            &[],
            "SELECT sum(x) AS s FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("empty prefix drops temp table without harming base table");
    assert_eq!(scalar_i64(&after_temp.page.batches, "s"), 30);

    // Also verify replacing main.a AND creating temp.main.a in the same prefix.
    let replace_stmt = prefix(
        "CREATE OR REPLACE TABLE a AS SELECT 100 AS x;",
        Some("a"),
        &[],
    );
    let combo = warm
        .preview_step_script(
            &[replace_stmt.clone(), temp_stmt.clone()],
            "SELECT sum(x) AS s FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("combo replace + temp previews");
    assert_eq!(scalar_i64(&combo.page.batches, "s"), 999);

    let restored = warm
        .preview_step_script(
            &[],
            "SELECT sum(x) AS s FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("empty prefix drops temp.main.a and restores main.a");
    assert_eq!(scalar_i64(&restored.page.batches, "s"), 30);

    // Reverse order: temp.main.a exists before CREATE OR REPLACE TABLE a shadows main.a.
    let reverse_combo = warm
        .preview_step_script(
            &[temp_stmt, replace_stmt],
            "SELECT sum(x) AS s FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("reverse combo temp + replace previews");
    assert_eq!(scalar_i64(&reverse_combo.page.batches, "s"), 999);

    let restored_after_reverse = warm
        .preview_step_script(
            &[],
            "SELECT sum(x) AS s FROM a",
            &reads_a,
            &empty_set,
            10,
            &stop,
        )
        .expect("empty prefix after reverse combo drops temp.main.a and restores main.a");
    assert_eq!(
        scalar_i64(&restored_after_reverse.page.batches, "s"),
        30,
        "main.a must not be overwritten with temp.main.a rows"
    );
}

#[test]
fn create_table_if_not_exists_does_not_bypass_in_place_guard() {
    let dir = TempDir::new("proto-if-not-exists-guard");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE orders (id INTEGER); INSERT INTO orders VALUES (1);",
    );

    let gate = ProtocolDbGate::new();
    let tables = vec!["orders".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let reads_orders = BTreeSet::from(["orders".to_owned()]);
    let stop = PreviewStop::default();
    let if_not_exists = prefix(
        "CREATE TABLE IF NOT EXISTS orders AS SELECT 999 AS id;",
        Some("orders"),
        &[],
    );

    let mut warm_script = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens");
    let refused_script = warm_script
        .preview_step_script(
            std::slice::from_ref(&if_not_exists),
            "SELECT * FROM orders",
            &reads_orders,
            &BTreeSet::from(["orders".to_owned()]),
            10,
            &stop,
        )
        .expect_err("IF NOT EXISTS must not bypass script_in_place_tables guard");
    assert_eq!(
        refused_script,
        PreviewRefusal::InPlaceMutation {
            table: "orders".to_owned()
        }
    );

    let mut warm_later = open_protocol(
        Some(&db_path),
        &tables,
        &BTreeSet::from(["orders".to_owned()]),
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens with later_in_place_tables");
    let refused_later = warm_later
        .preview_step_script(
            std::slice::from_ref(&if_not_exists),
            "SELECT * FROM orders",
            &reads_orders,
            &empty_set,
            10,
            &stop,
        )
        .expect_err("IF NOT EXISTS must not bypass later_in_place_tables guard");
    assert_eq!(
        refused_later,
        PreviewRefusal::InPlaceMutation {
            table: "orders".to_owned()
        }
    );
}

#[test]
fn create_temp_table_does_not_bypass_in_place_guard_for_main_read() {
    let dir = TempDir::new("proto-temp-main-guard");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE orders (id INTEGER); INSERT INTO orders VALUES (1);",
    );

    let gate = ProtocolDbGate::new();
    let tables = vec!["orders".to_owned()];
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let reads_orders = BTreeSet::from(["orders".to_owned()]);
    let stop = PreviewStop::default();
    let temp_stmt = prefix(
        "CREATE TEMP TABLE orders AS SELECT 999 AS id;",
        Some("orders"),
        &[],
    );

    let mut warm_later = open_protocol(
        Some(&db_path),
        &tables,
        &BTreeSet::from(["orders".to_owned()]),
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens with later_in_place_tables");
    let refused_later = warm_later
        .preview_step_script(
            std::slice::from_ref(&temp_stmt),
            "SELECT * FROM main.orders",
            &reads_orders,
            &empty_set,
            10,
            &stop,
        )
        .expect_err("CREATE TEMP TABLE must not bypass later_in_place_tables guard");
    assert_eq!(
        refused_later,
        PreviewRefusal::InPlaceMutation {
            table: "orders".to_owned()
        }
    );

    let mut warm_script = open_protocol(
        Some(&db_path),
        &tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens");
    let refused_script = warm_script
        .preview_step_script(
            std::slice::from_ref(&temp_stmt),
            "SELECT * FROM main.orders",
            &reads_orders,
            &BTreeSet::from(["orders".to_owned()]),
            10,
            &stop,
        )
        .expect_err("CREATE TEMP TABLE must not bypass script_in_place_tables guard");
    assert_eq!(
        refused_script,
        PreviewRefusal::InPlaceMutation {
            table: "orders".to_owned()
        }
    );
}

#[test]
fn upstream_create_view_recreates_post_lock_and_external_view_is_unpreviewable() {
    let dir = TempDir::new("proto-upstream-view");
    let db_path = dir.path().join("protocol.duckdb");
    let outside = dir.file("secret.csv", "k\n99\n");
    let outside_escaped = outside.to_string_lossy().replace('\'', "''");
    create_duckdb_with_sql(
        &db_path,
        &format!(
            "CREATE TABLE base_orders (id INTEGER, amount INTEGER); \
             INSERT INTO base_orders VALUES (1, 10), (2, 25); \
             CREATE VIEW v_inner AS SELECT id, amount FROM base_orders WHERE amount > 15; \
             CREATE VIEW v_outer AS SELECT id, amount * 2 AS doubled FROM v_inner; \
             CREATE VIEW v_external AS SELECT k FROM read_csv('{outside_escaped}');"
        ),
    );

    let gate = ProtocolDbGate::new();
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();
    let stop = PreviewStop::default();

    // Request only the outer view: transitive inner view and base table must be
    // resolved without executing any view pre-lock, then recreated post-lock.
    let mut warm_ok = open_protocol(
        Some(&db_path),
        &["v_outer".to_owned()],
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens for upstream view");
    assert!(
        warm_ok.loaded_tables().contains("v_outer"),
        "expected v_outer in loaded_tables: {:?}",
        warm_ok.loaded_tables()
    );
    assert!(warm_ok.unpreviewable_views().is_empty());
    assert!(
        !warm_ok.attached_databases().iter().any(|d| d == "__bf_src"),
        "source DB must be detached: {:?}",
        warm_ok.attached_databases()
    );

    let res = warm_ok
        .preview_step_script(
            &[],
            "SELECT doubled FROM v_outer",
            &BTreeSet::from(["v_outer".to_owned()]),
            &empty_set,
            10,
            &stop,
        )
        .expect("downstream query over recreated view succeeds");
    assert_eq!(res.total_rows, 1);
    assert_eq!(scalar_i64(&res.page.batches, "doubled"), 50);

    // An external-file view is not materialised pre-lock and is recorded in
    // `unpreviewable_views` rather than appearing missing.
    let warm_ext = open_protocol(
        Some(&db_path),
        &["v_external".to_owned()],
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens safely when view is unpreviewable");
    assert!(
        warm_ext.unpreviewable_views().contains("v_external"),
        "expected v_external in unpreviewable_views: {:?}",
        warm_ext.unpreviewable_views()
    );
    assert!(
        !warm_ext.loaded_tables().contains("v_external"),
        "unpreviewable view must not be in loaded_tables"
    );
    assert!(
        !warm_ext
            .attached_databases()
            .iter()
            .any(|d| d == "__bf_src"),
        "source DB must be detached: {:?}",
        warm_ext.attached_databases()
    );
}

/// What the step pane does with a script and a cursor: read the script around
/// the cursor, then preview the statement it found.
fn preview_at(
    warm: &mut WarmPreview,
    sql: &str,
    cursor: usize,
) -> Result<brightfield_engine::StepPreviewResult, PreviewRefusal> {
    let parser = duckdb::Connection::open_in_memory().expect("a parser connection");
    let at = brightfield_engine::analyse_cursor(&parser, sql, cursor);
    warm.preview_step_script(
        &at.prefix_statements,
        &at.preview_sql,
        &at.query_read_tables,
        &at.script_in_place_tables,
        10,
        &PreviewStop::default(),
    )
}

/// A warm preview of the load step `sql`, over the Protocol folder `dir`.
fn open_load_step(dir: &Path, sql: &str) -> Result<WarmPreview, PreviewRefusal> {
    open_protocol(
        None,
        &[],
        &BTreeSet::new(),
        Some(dir),
        &BTreeMap::new(),
        sql,
        &ProtocolDbGate::new(),
    )
}

#[test]
fn a_load_step_previews_its_rows_wherever_the_cursor_is() {
    let dir = TempDir::new("load-step");
    dir.file("comma.csv", "id,item\n1,apple\n2,pear\n3,plum\n");
    dir.file("tabbed.tsv", "id\titem\n1\tapple\n2\tpear\n3\tplum\n");
    dir.file(
        "lines.ndjson",
        "{\"id\":1,\"item\":\"apple\"}\n{\"id\":2,\"item\":\"pear\"}\n{\"id\":3,\"item\":\"plum\"}\n",
    );
    let set = brightfield_engine::sources::discover(dir.path()).expect("the folder is read");
    assert_eq!(set.tables.len(), 3, "{set:?}");
    for table in &set.tables {
        previews_the_three_fruits(table, dir.path());
    }
}

/// The load step of `table`, a file of the three fruits, previews them from each
/// place the cursor may be.
fn previews_the_three_fruits(table: &brightfield_engine::sources::SourceTable, dir: &Path) {
    let sql = brightfield_engine::sources::load_sql(table, dir);
    let mut warm = open_load_step(dir, &sql)
        .unwrap_or_else(|why| panic!("{}: does not open: {why:?}", table.name));
    for cursor in [
        0,
        sql.find("preserve_insertion_order").expect("the setting"),
        sql.find("CREATE").expect("the statement") + 3,
        sql.len(),
    ] {
        let shown = preview_at(&mut warm, &sql, cursor)
            .unwrap_or_else(|why| panic!("{} at {cursor}: {why:?}", table.name));
        assert_eq!(shown.total_rows, 3, "{} at {cursor}", table.name);
        assert_eq!(
            col_strings(&shown.page.batches, "item"),
            ["apple", "pear", "plum"]
        );
        assert_eq!(
            col_strings(&shown.page.batches, "__source_row"),
            ["1", "2", "3"]
        );
    }
}

/// A workbook previews where DuckDB's `excel` extension is on hand, as it always
/// is in the managed edition, and elsewhere the preview names what is missing.
#[test]
fn a_workbooks_load_step_previews_its_rows_or_names_the_missing_extension() {
    let dir = TempDir::new("workbook-load-step");
    let book = dir.path().join("book.xlsx");
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/book.xlsx"),
        &book,
    )
    .expect("copy the workbook");
    let table = brightfield_engine::sources::SourceTable {
        name: "book_orders".to_owned(),
        file: book,
        part: Some("Orders".to_owned()),
        schema: None,
        reader: brightfield_engine::sources::Reader::XlsxSheet,
    };
    let conn = duckdb::Connection::open_in_memory().expect("a connection");
    let on_hand = if brightfield_engine::Extensions::linked().installs() {
        conn.execute_batch("INSTALL excel; LOAD excel;").is_ok()
    } else {
        conn.execute_batch("LOAD excel;")
            .expect("excel is built into the managed edition");
        true
    };
    if on_hand {
        previews_the_three_fruits(&table, dir.path());
    } else {
        let sql = brightfield_engine::sources::load_sql(&table, dir.path());
        assert_eq!(
            open_load_step(dir.path(), &sql).err(),
            Some(PreviewRefusal::ExtensionsMissing(vec!["excel".to_owned()]))
        );
    }
}

/// `json` is linked into every build, so this needs no network.
#[test]
fn a_preview_passes_over_the_install_and_load_of_an_extension_it_has_loaded() {
    let sql = "INSTALL json; LOAD json; CREATE OR REPLACE TABLE t AS SELECT 7 AS x;";
    let requests = [brightfield_engine::PreviewExtensionRequest {
        name: "json".to_owned(),
        pin_sha256: None,
    }];
    let mut warm = WarmPreview::open_from_protocol_db(ProtocolPreviewOpen {
        db_path: None,
        tables: &[],
        later_in_place_tables: &BTreeSet::new(),
        protocol_dir: None,
        granted_paths: &[],
        params: &BTreeMap::new(),
        step_sql: sql,
        upstream: &[],
        file_limit: PREVIEW_FILE_LIMIT_BYTES,
        stop: &PreviewStop::default(),
        extensions: PreviewExtensions {
            requests: &requests,
            ..PreviewExtensions::none()
        },
        db_gate: &ProtocolDbGate::new(),
        snapshot_revision: 1,
    })
    .expect("opens with json loaded");
    let shown = preview_at(&mut warm, sql, 0).expect("previews");
    assert_eq!(col_strings(&shown.page.batches, "x"), ["7"]);
}

#[test]
fn a_preview_passes_over_one_setting_and_no_other() {
    let dir = TempDir::new("one-setting");
    let query = "CREATE OR REPLACE TABLE t AS SELECT 1 AS x;";
    let at_query = |lead: &str| {
        let sql = format!("{lead}; {query}");
        let mut warm = open_load_step(dir.path(), &sql).expect("opens");
        let cursor = sql.find("CREATE").expect("the statement");
        preview_at(&mut warm, &sql, cursor)
    };
    at_query("SET preserve_insertion_order = true").expect("the load step's own setting");
    at_query("set Preserve_Insertion_Order = TRUE").expect("in any case");
    for lead in [
        "SET preserve_insertion_order = false",
        "SET GLOBAL preserve_insertion_order = true",
        "SET preserve_insertion_order = (SELECT true)",
        "SET enable_external_access = true",
        "SET memory_limit = '64GB'",
        "RESET preserve_insertion_order",
        "INSTALL excel",
        "LOAD excel",
        "INSTALL sqlite",
        "ATTACH 'other.duckdb' AS other",
    ] {
        let why = engine(at_query(lead).expect_err(lead));
        assert!(
            why.starts_with("A preview does not run `")
                && why.ends_with("Run the Protocol to see this step's rows."),
            "{lead}: {why}"
        );
    }
}

#[test]
fn a_database_load_step_says_why_it_has_no_preview() {
    let dir = TempDir::new("database-load");
    let table = |reader, file: &str| brightfield_engine::sources::SourceTable {
        name: "orders".to_owned(),
        file: dir.path().join(file),
        part: Some("orders".to_owned()),
        schema: None,
        reader,
    };
    use brightfield_engine::sources::Reader;
    let sqlite = |extensions| {
        brightfield_engine::sources::load_sql_for(
            &table(Reader::SqliteTable, "shop.sqlite"),
            dir.path(),
            extensions,
        )
    };
    let installing = sqlite(brightfield_engine::Extensions::Installable);
    let built_in = sqlite(brightfield_engine::Extensions::BuiltIn);
    let duckdb = brightfield_engine::sources::load_sql(
        &table(Reader::DuckdbTable, "shop.duckdb"),
        dir.path(),
    );
    for (sql, names) in [
        (installing, "`INSTALL sqlite`"),
        (built_in, "`sqlite_scan`"),
        (duckdb, "`DETACH DATABASE`"),
    ] {
        let mut warm = open_load_step(dir.path(), &sql).expect("opens");
        let why = engine(preview_at(&mut warm, &sql, 0).expect_err("no preview"));
        assert_eq!(
            why,
            format!("A preview does not run {names}. Run the Protocol to see this step's rows.")
        );
    }
}

#[test]
fn step_preview_treats_accented_table_names_like_ascii_names() {
    let dir = TempDir::new("accented-table-names");
    let db_path = dir.path().join("protocol.duckdb");
    create_duckdb_with_sql(
        &db_path,
        "CREATE TABLE cafe (x INTEGER); INSERT INTO cafe VALUES (10), (20); \
         CREATE TABLE café (x INTEGER); INSERT INTO café VALUES (10), (20); \
         CREATE TABLE größe (x INTEGER); INSERT INTO größe VALUES (10), (20); \
         CREATE TABLE été (x INTEGER); INSERT INTO été VALUES (10), (20);",
    );

    let names = ["cafe", "café", "größe", "été"];
    let all_tables: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
    let all_later: BTreeSet<String> = names.iter().map(|s| (*s).to_owned()).collect();
    let gate = ProtocolDbGate::new();
    let empty_set = BTreeSet::new();
    let empty_params = BTreeMap::new();

    let mut fresh_warm = open_protocol(None, &[], &empty_set, None, &empty_params, "", &gate)
        .expect("empty protocol preview opens");
    let mut base_warm = open_protocol(
        Some(&db_path),
        &all_tables,
        &empty_set,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens over base tables");
    let mut later_warm = open_protocol(
        Some(&db_path),
        &all_tables,
        &all_later,
        None,
        &empty_params,
        "",
        &gate,
    )
    .expect("protocol preview opens with later_in_place_tables");

    for name in names {
        // 1. Freshly creating a table, replacing it from itself, and reading it
        //    must succeed and stay stable across repeated previews.
        let fresh_script = format!(
            "CREATE TABLE {name} AS SELECT unnest([1, 2, 3]) AS x;\n\
             CREATE OR REPLACE TABLE {name} AS SELECT x + 1 AS x FROM {name};\n\
             SELECT sum(x) AS total FROM {name};"
        );
        let cursor = fresh_script.rfind("SELECT").expect("final SELECT");
        let first = preview_at(&mut fresh_warm, &fresh_script, cursor)
            .unwrap_or_else(|why| panic!("{name}: fresh create+replace+read failed: {why:?}"));
        let second = preview_at(&mut fresh_warm, &fresh_script, cursor)
            .unwrap_or_else(|why| panic!("{name}: repeated preview failed: {why:?}"));
        assert_eq!(scalar_i64(&first.page.batches, "total"), 9, "{name}");
        assert_eq!(scalar_i64(&second.page.batches, "total"), 9, "{name}");

        // 2. Existing base table: self-referential replace refuses in-place,
        //    and non-self-referential prefix replace shadows and restores base.
        let self_ref = format!("CREATE OR REPLACE TABLE {name} AS SELECT x + 1 AS x FROM {name};");
        let refused_single = preview_at(&mut base_warm, &self_ref, self_ref.len())
            .expect_err("self-referential replace must refuse");
        assert_eq!(
            refused_single,
            PreviewRefusal::InPlaceMutation {
                table: name.to_owned()
            },
            "{name}: single self-referential replace"
        );

        let prefix_self_ref = format!(
            "CREATE OR REPLACE TABLE {name} AS SELECT x + 1 AS x FROM {name};\n\
             SELECT sum(x) AS total FROM {name};"
        );
        let refused_prefix = preview_at(
            &mut base_warm,
            &prefix_self_ref,
            prefix_self_ref.rfind("SELECT").expect("final SELECT"),
        )
        .expect_err("prefix self-referential replace must refuse");
        assert_eq!(
            refused_prefix,
            PreviewRefusal::InPlaceMutation {
                table: name.to_owned()
            },
            "{name}: prefix self-referential replace"
        );

        let shadow_script = format!(
            "CREATE OR REPLACE TABLE {name} AS SELECT 100 AS x;\n\
             SELECT sum(x) AS total FROM {name};"
        );
        let shadowed = preview_at(
            &mut base_warm,
            &shadow_script,
            shadow_script.rfind("SELECT").expect("final SELECT"),
        )
        .unwrap_or_else(|why| panic!("{name}: shadowing prefix failed: {why:?}"));
        assert_eq!(scalar_i64(&shadowed.page.batches, "total"), 100, "{name}");

        let restore_query = format!("SELECT sum(x) AS total FROM {name};");
        let restored = preview_at(&mut base_warm, &restore_query, restore_query.len())
            .unwrap_or_else(|why| panic!("{name}: restore read failed: {why:?}"));
        assert_eq!(
            scalar_i64(&restored.page.batches, "total"),
            30,
            "{name}: pristine base table must be restored after prefix teardown"
        );

        // 3. When a later step mutates `name` in place, reading the existing
        //    table refuses, IF NOT EXISTS / TEMP do not bypass the refusal,
        //    and a fresh CREATE OR REPLACE TABLE in the prefix overrides it.
        let read_existing = format!("SELECT sum(x) AS total FROM {name};");
        assert_eq!(
            preview_at(&mut later_warm, &read_existing, read_existing.len()).expect_err("refuses"),
            PreviewRefusal::InPlaceMutation {
                table: name.to_owned()
            },
            "{name}: later_in_place_tables read"
        );

        let ine_script = format!(
            "CREATE TABLE IF NOT EXISTS {name} AS SELECT 999 AS x;\n\
             SELECT sum(x) AS total FROM {name};"
        );
        assert_eq!(
            preview_at(
                &mut later_warm,
                &ine_script,
                ine_script.rfind("SELECT").expect("final SELECT"),
            )
            .expect_err("IF NOT EXISTS must not bypass guard"),
            PreviewRefusal::InPlaceMutation {
                table: name.to_owned()
            },
            "{name}: IF NOT EXISTS guard"
        );

        let temp_script = format!(
            "CREATE TEMP TABLE {name} AS SELECT 999 AS x;\n\
             SELECT sum(x) AS total FROM main.{name};"
        );
        assert_eq!(
            preview_at(
                &mut later_warm,
                &temp_script,
                temp_script.rfind("SELECT").expect("final SELECT"),
            )
            .expect_err("CREATE TEMP TABLE must not bypass guard"),
            PreviewRefusal::InPlaceMutation {
                table: name.to_owned()
            },
            "{name}: CREATE TEMP guard"
        );

        let fresh_override = format!(
            "CREATE OR REPLACE TABLE {name} AS SELECT 7 AS x;\n\
             SELECT sum(x) AS total FROM {name};"
        );
        let overridden = preview_at(
            &mut later_warm,
            &fresh_override,
            fresh_override.rfind("SELECT").expect("final SELECT"),
        )
        .unwrap_or_else(|why| panic!("{name}: fresh create override failed: {why:?}"));
        assert_eq!(scalar_i64(&overridden.page.batches, "total"), 7, "{name}");
    }
}

#[test]
fn step_preview_handles_comments_colon_equals_keyword_options_escape_strings_and_backticks() {
    let dir = TempDir::new("lexer-edge-cases");
    let proto_dir = dir.path().join("proto");
    std::fs::create_dir_all(proto_dir.join("data")).expect("data dir");
    std::fs::write(proto_dir.join("data/in.csv"), "id,val\n1,10\n2,20\n3,30\n")
        .expect("write local csv");

    // Exercises: block/line comments, `E'...'` escape strings in `read_csv` and
    // `getenv`, grouped `:=` assignment operator, SQL-keyword option name
    // (`columns`), and backtick-quoted accented table name (`` `café` ``).
    let step_sql = "\
        /* lead */ CREATE OR REPLACE TABLE `café` AS\n\
        SELECT id, val\n\
        FROM read_csv(/* path */ E'data/in.csv', header := true, columns = {'id': 'INTEGER', 'val': 'INTEGER'})\n\
        ORDER BY id\n\
        LIMIT CAST(getenv(E'ARC_PARAM_LIMIT') AS INTEGER); -- end\n\
        SELECT sum(val) AS total FROM `café`;";
    let params = BTreeMap::from([("LIMIT".to_owned(), "2".to_owned())]);
    let gate = ProtocolDbGate::new();
    let mut warm = open_protocol(
        None,
        &[],
        &BTreeSet::from(["café".to_owned()]),
        Some(&proto_dir),
        &params,
        step_sql,
        &gate,
    )
    .expect("protocol preview opens with escape string and := options");

    let cursor = step_sql.rfind("SELECT").expect("final SELECT");
    let shown = preview_at(&mut warm, step_sql, cursor)
        .expect("backtick-quoted accented table and escape-string reader preview cleanly");
    assert_eq!(scalar_i64(&shown.page.batches, "total"), 30);
}

#[test]
fn protocol_preview_handles_geometry_always_xy_with_and_without_spatial() {
    let earth_sql = "\
LOAD spatial;
SET geometry_always_xy = true;
CREATE OR REPLACE TABLE earth_dist AS
SELECT round(ST_Distance_Spheroid(ST_Point(151.2093, -33.8688), ST_Point(144.9631, -37.8136)))::BIGINT AS dist_m;
SELECT dist_m FROM earth_dist;";
    let cursor = earth_sql.rfind("SELECT").expect("final SELECT");

    // Without `spatial` requested (the step pane's default), opening succeeds
    // without a raw DuckDB unknown-setting error, schema introspection works,
    // and previewing returns the calm Run-the-Protocol refusal for `LOAD spatial`.
    let mut without_spatial = WarmPreview::open_from_protocol_db(ProtocolPreviewOpen {
        db_path: None,
        tables: &[],
        later_in_place_tables: &BTreeSet::new(),
        protocol_dir: None,
        granted_paths: &[],
        params: &BTreeMap::new(),
        step_sql: earth_sql,
        upstream: &[],
        file_limit: PREVIEW_FILE_LIMIT_BYTES,
        stop: &PreviewStop::default(),
        extensions: PreviewExtensions::none(),
        db_gate: &ProtocolDbGate::new(),
        snapshot_revision: 1,
    })
    .expect("opens cleanly without spatial loaded");
    assert!(!without_spatial.has_geometry_always_xy());
    let why = engine(preview_at(&mut without_spatial, earth_sql, cursor).expect_err("refused"));
    assert!(
        why.starts_with("A preview does not run `LOAD spatial`")
            && why.ends_with("Run the Protocol to see this step's rows."),
        "unexpected refusal without spatial: {why}"
    );

    // Without `spatial` loaded, a bare `SET geometry_always_xy = true` is also
    // refused by `already_so`.
    let set_only_sql = "SET geometry_always_xy = true; CREATE OR REPLACE TABLE t AS SELECT 1 AS x;";
    let mut set_only_warm = WarmPreview::open_from_protocol_db(ProtocolPreviewOpen {
        db_path: None,
        tables: &[],
        later_in_place_tables: &BTreeSet::new(),
        protocol_dir: None,
        granted_paths: &[],
        params: &BTreeMap::new(),
        step_sql: set_only_sql,
        upstream: &[],
        file_limit: PREVIEW_FILE_LIMIT_BYTES,
        stop: &PreviewStop::default(),
        extensions: PreviewExtensions::none(),
        db_gate: &ProtocolDbGate::new(),
        snapshot_revision: 1,
    })
    .expect("opens without spatial");
    let why_set = engine(
        preview_at(
            &mut set_only_warm,
            set_only_sql,
            set_only_sql.find("CREATE").expect("create"),
        )
        .expect_err("SET geometry_always_xy refused when not applied"),
    );
    assert!(
        why_set.starts_with("A preview does not run `SET geometry_always_xy`")
            && why_set.ends_with("Run the Protocol to see this step's rows."),
        "unexpected refusal for SET without spatial: {why_set}"
    );

    // With `spatial` requested, `SET geometry_always_xy = true;` is applied
    // pre-lock, passed over by `already_so`, and the earth step previews.
    if brightfield_engine::Extensions::linked() == brightfield_engine::Extensions::Installable {
        let conn = duckdb::Connection::open_in_memory().expect("open scratch duckdb");
        conn.execute_batch("INSTALL spatial;")
            .expect("install spatial extension");
    }
    let spatial_req = [brightfield_engine::PreviewExtensionRequest {
        name: "spatial".to_owned(),
        pin_sha256: None,
    }];
    let spatial_exts = PreviewExtensions {
        requests: &spatial_req,
        mode: brightfield_engine::Extensions::linked(),
        ..PreviewExtensions::none()
    };
    let mut with_spatial = WarmPreview::open_from_protocol_db(ProtocolPreviewOpen {
        db_path: None,
        tables: &[],
        later_in_place_tables: &BTreeSet::new(),
        protocol_dir: None,
        granted_paths: &[],
        params: &BTreeMap::new(),
        step_sql: earth_sql,
        upstream: &[],
        file_limit: PREVIEW_FILE_LIMIT_BYTES,
        stop: &PreviewStop::default(),
        extensions: spatial_exts,
        db_gate: &ProtocolDbGate::new(),
        snapshot_revision: 1,
    })
    .expect("opens with spatial loaded");
    assert!(with_spatial.has_geometry_always_xy());
    let shown = preview_at(&mut with_spatial, earth_sql, cursor)
        .expect("earth step previews when spatial is loaded");
    let dist_m = scalar_i64(&shown.page.batches, "dist_m");
    assert!(
        (700_000..=730_000).contains(&dist_m),
        "expected ~713 km in metres, got {dist_m}"
    );

    // Setting `geometry_always_xy = false` or any other `SET` remains refused
    // even when `geometry_always_xy` was enabled pre-lock.
    for bad in [
        "SET geometry_always_xy = false; CREATE OR REPLACE TABLE t AS SELECT 1 AS x;",
        "SET threads = 1; CREATE OR REPLACE TABLE t AS SELECT 1 AS x;",
    ] {
        let why_bad = engine(
            preview_at(&mut with_spatial, bad, bad.find("CREATE").expect("create")).expect_err(bad),
        );
        assert!(
            why_bad.starts_with("A preview does not run `SET ")
                && why_bad.ends_with("Run the Protocol to see this step's rows."),
            "{bad}: {why_bad}"
        );
    }
}

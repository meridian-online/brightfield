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

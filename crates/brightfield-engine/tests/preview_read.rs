//! The first page of a generated step's rows, read on a connection of its own.
//!
//! A step arc generated and nobody has run has no table to read, so the grid
//! previews it: the data file is loaded into a fresh in-memory database, that
//! database is shut to anything outside itself, and only then do the steps'
//! conditions and orders run, each as its own table, the last read one page
//! deep. These tests hold the page to the step's effect, the connection to
//! its lock, and the size limit to being checked before anything is read.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use brightfield_engine::{
    preview_first_page, preview_first_page_stoppable, preview_first_page_with_limit,
    preview_first_page_within, preview_profile_stoppable, preview_row_count_stoppable, FileReader,
    PreviewBounds, PreviewExtensions, PreviewOp, PreviewRefusal, PreviewStop, RecordBatch,
    PREVIEW_FILE_LIMIT_BYTES,
};
use duckdb::arrow::array::{Array, Float64Array};

/// The housing file the shell's first start opens.
const HOUSING: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../brightfield-shell/tests/data/california_housing.parquet"
);

/// The table the housing file's load makes.
const ROOT: &str = "california_housing";

fn housing() -> PathBuf {
    PathBuf::from(HOUSING)
}

/// The values of a `DOUBLE` column across `batches`.
fn doubles(batches: &[RecordBatch], column: &str) -> Vec<f64> {
    let mut out = Vec::new();
    for batch in batches {
        let index = batch
            .schema()
            .index_of(column)
            .unwrap_or_else(|_| panic!("no column {column}"));
        let values = batch
            .column(index)
            .as_any()
            .downcast_ref::<Float64Array>()
            .expect("a DOUBLE column");
        out.extend((0..values.len()).map(|i| values.value(i)));
    }
    out
}

fn rows(batches: &[RecordBatch]) -> usize {
    batches.iter().map(RecordBatch::num_rows).sum()
}

fn filter(name: &str, condition: &str) -> (String, PreviewOp) {
    (name.to_owned(), PreviewOp::Where(condition.to_owned()))
}

fn sort(name: &str, order: &str) -> (String, PreviewOp) {
    (name.to_owned(), PreviewOp::OrderBy(order.to_owned()))
}

fn statement(name: &str, sql: &str) -> (String, PreviewOp) {
    (name.to_owned(), PreviewOp::Statement(sql.to_owned()))
}

/// The largest `median_income` in the file, read on a connection of the
/// test's own.
fn top_income() -> f64 {
    let conn = duckdb::Connection::open_in_memory().expect("a connection");
    conn.query_row(
        &format!("SELECT max(median_income) FROM read_parquet('{HOUSING}')"),
        [],
        |r| r.get(0),
    )
    .expect("the max reads")
}

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("bf-preview-read-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_filter_previews_its_first_page() {
    let page = preview_first_page(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[filter("kept", "house_age > 28")],
        50,
    )
    .expect("the preview reads");

    // 8,831 rows keep `house_age > 28`, so a page of 50 is full.
    assert_eq!(rows(&page), 50);
    let ages = doubles(&page, "house_age");
    assert!(ages.iter().all(|a| *a > 28.0), "{ages:?}");
}

#[test]
fn a_sort_previews_in_its_own_order() {
    let page = preview_first_page(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[sort("sorted", "median_income DESC")],
        40,
    )
    .expect("the preview reads");

    let income = doubles(&page, "median_income");
    assert_eq!(income.len(), 40);
    assert!(
        income.windows(2).all(|w| w[0] >= w[1]),
        "the page is not in the step's order: {income:?}"
    );
    assert_eq!(income[0], top_income());
}

#[test]
fn a_chain_previews_through_its_chain() {
    let page = preview_first_page(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[
            filter("kept", "house_age > 28"),
            sort("sorted", "median_income DESC"),
        ],
        30,
    )
    .expect("the preview reads");

    let ages = doubles(&page, "house_age");
    let income = doubles(&page, "median_income");
    assert_eq!(ages.len(), 30);
    assert!(ages.iter().all(|a| *a > 28.0), "{ages:?}");
    assert!(
        income.windows(2).all(|w| w[0] >= w[1]),
        "the chain's sort did not order the page: {income:?}"
    );
}

#[test]
fn a_sort_whose_order_ends_in_a_comment_still_previews_one_page() {
    let page = preview_first_page(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[sort("sorted", "median_income DESC -- richest first")],
        10,
    )
    .expect("the preview reads");

    let income = doubles(&page, "median_income");
    assert_eq!(income.len(), 10, "the comment hid the LIMIT");
    assert!(income.windows(2).all(|w| w[0] >= w[1]), "{income:?}");
}

#[test]
fn a_condition_that_reads_another_file_fails() {
    let refused = preview_first_page(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[filter(
            "kept",
            "house_age > (SELECT count(*) FROM read_csv('/etc/hosts'))",
        )],
        10,
    )
    .expect_err("the condition read another file");

    match refused {
        PreviewRefusal::Engine(msg) => {
            assert!(msg.contains("external access"), "{msg}");
            assert!(
                msg.contains("/etc/hosts"),
                "DuckDB's own words are kept: {msg}"
            );
        }
        other => panic!("expected an engine refusal, got {other:?}"),
    }
}

#[test]
fn a_file_over_the_limit_is_not_read() {
    let bytes = std::fs::metadata(HOUSING).expect("the file is there").len();
    let refused = preview_first_page_with_limit(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[filter("kept", "house_age > 28")],
        10,
        1,
    )
    .expect_err("a file over the limit was read");

    assert_eq!(refused, PreviewRefusal::TooLarge { bytes });
}

#[test]
fn a_condition_that_runs_past_the_deadline_is_stopped() {
    // Almost no memory, so the memory limit never stops it: only the deadline
    // does.
    let deadline = std::time::Duration::from_millis(300);
    let started = std::time::Instant::now();
    let refused = preview_first_page_within(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[filter(
            "forever",
            "(SELECT sum(range) FROM range(1000000000000000)) > 0",
        )],
        10,
        PREVIEW_FILE_LIMIT_BYTES,
        deadline,
    )
    .expect_err("a condition counting to a quadrillion finished");

    assert_eq!(refused, PreviewRefusal::TookTooLong { deadline });
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the interrupt took {:?} to stop the read",
        started.elapsed()
    );

    // The next read is not held up by the one stopped.
    let page = preview_first_page_within(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[filter("kept", "house_age > 28")],
        5,
        PREVIEW_FILE_LIMIT_BYTES,
        std::time::Duration::from_secs(60),
    )
    .expect("the following preview reads");
    assert_eq!(rows(&page), 5);
}

#[test]
fn a_path_holding_a_quote_still_previews() {
    let root = TempDir::new("quote");
    let folder = root.path().join("it's here");
    std::fs::create_dir_all(&folder).expect("the folder");
    let data = folder.join("california_housing.parquet");
    std::fs::copy(HOUSING, &data).expect("the file copies");

    let page = preview_first_page(
        &data,
        FileReader::Parquet,
        ROOT,
        &[filter("kept", "house_age > 28")],
        5,
    )
    .expect("the preview reads");

    assert_eq!(rows(&page), 5);
}

#[test]
fn a_csv_is_read_with_the_csv_reader() {
    let root = TempDir::new("csv");
    let data = root.path().join("ages.csv");
    std::fs::write(&data, "name,age\na,10\nb,40\nc,30\n").expect("the CSV writes");
    assert_eq!(FileReader::for_path(&data), Some(FileReader::Csv));
    assert_eq!(
        FileReader::for_path(Path::new("x.PARQUET")),
        Some(FileReader::Parquet)
    );

    let page = preview_first_page(
        &data,
        FileReader::Csv,
        "ages",
        &[sort("by_age", "age DESC")],
        10,
    )
    .expect("the preview reads");

    assert_eq!(rows(&page), 3);
    let schema = page[0].schema();
    assert_eq!(schema.field(0).name(), "name");
}

#[test]
fn a_statement_previews_its_first_page() {
    let sql = "select house_age, count(*) as n from california_housing group by house_age order by house_age";
    let page = preview_first_page(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[statement("t", sql)],
        5,
    )
    .unwrap();
    assert_eq!(rows(&page), 5);
    assert_eq!(doubles(&page, "house_age"), vec![1.0, 2.0, 3.0, 4.0, 5.0]);
}

#[test]
fn a_statement_reads_an_earlier_steps_table_by_its_name() {
    let chain = [
        filter("older", "house_age > 28"),
        statement("t", "select * from older order by house_age"),
    ];
    let page = preview_first_page(&housing(), FileReader::Parquet, ROOT, &chain, 10).unwrap();
    assert!(doubles(&page, "house_age").iter().all(|a| *a > 28.0));
}

#[test]
fn a_statement_ending_in_a_semicolon_or_a_comment_previews() {
    for sql in [
        "select * from california_housing order by median_income desc;",
        "select * from california_housing order by median_income desc -- top first",
    ] {
        let page = preview_first_page(
            &housing(),
            FileReader::Parquet,
            ROOT,
            &[statement("t", sql)],
            1,
        )
        .unwrap();
        assert_eq!(doubles(&page, "median_income"), vec![top_income()], "{sql}");
    }
}

#[test]
fn a_statement_that_is_not_one_read_only_query_is_refused_before_anything_runs() {
    for sql in [
        "select 1; select 2",
        "with t as (select 1) insert into u select * from t",
    ] {
        match preview_first_page(
            &housing(),
            FileReader::Parquet,
            ROOT,
            &[statement("t", sql)],
            1,
        ) {
            Err(PreviewRefusal::Engine(msg)) => assert!(msg.starts_with("it "), "{msg}"),
            other => panic!("{sql}: {other:?}"),
        }
    }
}

#[test]
fn a_statement_reading_a_file_or_an_unknown_table_fails() {
    let file = preview_first_page(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[statement("t", "select * from read_csv('/etc/hosts')")],
        1,
    )
    .unwrap_err();
    assert!(file.to_string().contains("external access"), "{file}");
    let table = preview_first_page(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[statement("t", "select * from nowhere")],
        1,
    )
    .unwrap_err();
    assert!(table.to_string().contains("nowhere"), "{table}");
}

#[test]
fn a_stopped_read_ends_as_superseded() {
    let stop = PreviewStop::default();
    let worker = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            preview_first_page_stoppable(
                &housing(),
                FileReader::Parquet,
                ROOT,
                &[statement(
                    "t",
                    "select sum(range) from range(1000000000000000)",
                )],
                1,
                PreviewBounds {
                    file_limit_bytes: PREVIEW_FILE_LIMIT_BYTES,
                    deadline: Duration::from_secs(600),
                    stop: &stop,
                },
                PreviewExtensions::none(),
            )
        })
    };
    std::thread::sleep(Duration::from_millis(200));
    let asked = Instant::now();
    stop.stop();
    assert_eq!(
        worker.join().unwrap().unwrap_err(),
        PreviewRefusal::Superseded
    );
    assert!(asked.elapsed() < Duration::from_secs(20));
}

#[test]
fn the_rows_of_a_chain_are_counted() {
    let never = PreviewStop::default();
    let count = |chain: &[(String, PreviewOp)]| {
        preview_row_count_stoppable(
            &housing(),
            FileReader::Parquet,
            ROOT,
            chain,
            PreviewBounds {
                file_limit_bytes: PREVIEW_FILE_LIMIT_BYTES,
                deadline: Duration::from_secs(60),
                stop: &never,
            },
            PreviewExtensions::none(),
        )
        .unwrap()
    };
    assert_eq!(count(&[filter("older", "house_age > 28")]), 8_831);
    assert_eq!(
        count(&[statement(
            "t",
            "select house_age, count(*) from california_housing group by house_age"
        )]),
        52
    );
}

/// **A step's table is profiled as the file's table is**: the filter's rows
/// are counted, each column the step keeps is measured, and a numeric one
/// carries its moments, the upper quartile among them, from the step's rows
/// rather than the file's.
#[test]
fn a_steps_table_is_profiled_on_the_previews_own_connection() {
    let chain = [filter("rich", "median_income > 8")];
    let stop = PreviewStop::default();
    let (rows, columns) = preview_profile_stoppable(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &chain,
        "rich",
        PreviewBounds::new(&stop),
        PreviewExtensions::none(),
    )
    .expect("the step's table is profiled");
    let counted = preview_row_count_stoppable(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &chain,
        PreviewBounds::new(&stop),
        PreviewExtensions::none(),
    )
    .expect("the step's rows are counted");
    assert_eq!(rows, counted, "the profile counts the step's rows");
    let income = columns
        .iter()
        .find(|c| c.name == "median_income")
        .expect("the filter keeps every column");
    let moments = income.moments.as_ref().expect("a numeric column");
    assert!(
        moments.min > 8.0,
        "the minimum is the step's, not the file's: {}",
        moments.min
    );
    let upper = moments.upper_quartile.expect("an upper quartile");
    assert!(moments.median <= upper && upper <= moments.max);
}

/// **A profile that runs past its deadline says so**, as a page read does,
/// rather than handing on DuckDB's words for the interrupt. One millisecond
/// may run out during the load or during the profile, and either way the
/// answer is the deadline's.
#[test]
fn a_profile_past_its_deadline_took_too_long() {
    let deadline = Duration::from_millis(1);
    let stop = PreviewStop::default();
    let refused = preview_profile_stoppable(
        &housing(),
        FileReader::Parquet,
        ROOT,
        &[],
        ROOT,
        PreviewBounds {
            file_limit_bytes: PREVIEW_FILE_LIMIT_BYTES,
            deadline,
            stop: &stop,
        },
        PreviewExtensions::none(),
    )
    .expect_err("one millisecond is too short to load and profile the file");
    assert_eq!(refused, PreviewRefusal::TookTooLong { deadline });
}

/// **A preview whose stop is already set returns `Superseded` before touching
/// the filesystem or DuckDB.** Passing a missing path verifies that the
/// stoppable entry points return before checking file size or opening a
/// connection once stopped.
#[test]
fn an_already_stopped_preview_returns_superseded_without_opening_duckdb() {
    let missing = std::path::Path::new("no_such_preview_file_for_stopped_check.parquet");
    let stopped = PreviewStop::default();
    stopped.stop();
    assert_eq!(
        preview_first_page_stoppable(
            missing,
            FileReader::Parquet,
            ROOT,
            &[],
            10,
            PreviewBounds::new(&stopped),
            PreviewExtensions::none(),
        )
        .expect_err("stopped first-page read"),
        PreviewRefusal::Superseded
    );
    assert_eq!(
        preview_row_count_stoppable(
            missing,
            FileReader::Parquet,
            ROOT,
            &[],
            PreviewBounds::new(&stopped),
            PreviewExtensions::none(),
        )
        .expect_err("stopped row-count read"),
        PreviewRefusal::Superseded
    );
    assert_eq!(
        preview_profile_stoppable(
            missing,
            FileReader::Parquet,
            ROOT,
            &[],
            ROOT,
            PreviewBounds::new(&stopped),
            PreviewExtensions::none(),
        )
        .expect_err("stopped profile read"),
        PreviewRefusal::Superseded
    );
    assert_eq!(
        brightfield_engine::WarmPreview::open_stoppable(
            missing,
            FileReader::Parquet,
            ROOT,
            &[],
            PREVIEW_FILE_LIMIT_BYTES,
            &stopped,
            PreviewExtensions::none(),
        )
        .expect_err("stopped warm open"),
        PreviewRefusal::Superseded
    );
}

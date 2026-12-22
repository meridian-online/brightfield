//! The preview of a step that writes a file: the rows it would write, read on
//! the locked connection, with nothing written.

use std::path::{Path, PathBuf};

use brightfield_engine::{
    preview_first_page_stoppable, preview_profile_stoppable, preview_row_count_stoppable,
    FileReader, PreviewBounds, PreviewExtensions, PreviewOp, PreviewRefusal, PreviewStop,
    RecordBatch, SinkOutputKind, WarmPreview, PREVIEW_DEADLINE, PREVIEW_FILE_LIMIT_BYTES,
};
use duckdb::arrow::util::display::array_value_to_string;

/// A folder holding `orders.csv`, with `n` counting 1 to 7 and `kind` absent
/// from one row.
fn orders() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("a temp folder");
    let data = dir.path().join("orders.csv");
    std::fs::write(&data, "n,kind\n1,a\n2,b\n3,\n4,a\n5,b\n6,a\n7,b\n").expect("the data writes");
    (dir, data)
}

fn sink(preview_sql: &str, destination: &str) -> PreviewOp {
    PreviewOp::Sink {
        preview_sql: preview_sql.to_owned(),
        destination: destination.to_owned(),
        output_kind: SinkOutputKind::File,
        summary: format!("Writes CSV to {destination} on Run"),
    }
}

fn step(name: &str, op: PreviewOp) -> (String, PreviewOp) {
    (name.to_owned(), op)
}

fn open(data: &Path, upstream: &[(String, PreviewOp)]) -> WarmPreview {
    WarmPreview::open(
        data,
        FileReader::Csv,
        "orders",
        upstream,
        PREVIEW_FILE_LIMIT_BYTES,
    )
    .expect("the preview opens")
}

/// The first column of `batches`, as text.
fn first_column(batches: &[RecordBatch]) -> Vec<String> {
    batches
        .iter()
        .flat_map(|batch| {
            (0..batch.num_rows())
                .map(|row| array_value_to_string(batch.column(0), row).expect("a value"))
        })
        .collect()
}

fn bounds(stop: &PreviewStop) -> PreviewBounds<'_> {
    PreviewBounds {
        file_limit_bytes: PREVIEW_FILE_LIMIT_BYTES,
        deadline: PREVIEW_DEADLINE,
        stop,
    }
}

fn engine<T: std::fmt::Debug>(read: Result<T, PreviewRefusal>) -> String {
    match read {
        Err(PreviewRefusal::Engine(msg)) => msg,
        other => panic!("expected an engine refusal, got {other:?}"),
    }
}

#[test]
fn sink_preview_returns_exact_rows_and_count_without_writing_to_disk() {
    let (dir, data) = orders();
    let destination = dir.path().join("exports/nested/orders.csv");
    let op = sink(
        "SELECT n, kind FROM orders WHERE n > 1 ORDER BY n DESC",
        destination.to_str().expect("a UTF-8 path"),
    );
    let stop = PreviewStop::default();

    let mut warm = open(&data, &[]);
    let page = warm
        .read("export", Some("orders"), &op, 3, &stop)
        .expect("the sink reads");
    assert_eq!(first_column(&page.batches), ["7", "6", "5"]);
    assert_eq!((page.rows, page.rows_in), (6, 7));
    assert_eq!(page.missing, [("n".to_owned(), 0), ("kind".to_owned(), 1)]);

    let chain = [step("export", op)];
    let page = warm.chain_page(&chain, 2, &stop).expect("the chain reads");
    assert_eq!(first_column(&page), ["7", "6"]);
    assert_eq!(warm.chain_row_count(&chain, &stop).expect("counts"), 6);
    let (rows, columns) = warm
        .chain_profile(&chain, "export", &stop)
        .expect("the sink's rows are profiled");
    assert_eq!((rows, columns.len()), (6, 2));

    let none = PreviewExtensions::none;
    let csv = FileReader::Csv;
    let page = preview_first_page_stoppable(&data, csv, "orders", &chain, 2, bounds(&stop), none())
        .expect("the cold page reads");
    assert_eq!(first_column(&page), ["7", "6"]);
    let count = preview_row_count_stoppable(&data, csv, "orders", &chain, bounds(&stop), none());
    assert_eq!(count.expect("the cold count reads"), 6);
    let (rows, _) = preview_profile_stoppable(
        &data,
        csv,
        "orders",
        &chain,
        "export",
        bounds(&stop),
        none(),
    )
    .expect("the cold profile reads");
    assert_eq!(
        rows, 6,
        "the sink's rows, not the seven of the table it reads"
    );

    assert!(!dir.path().join("exports").exists(), "no folder was made");
    let left = warm.chain_page(
        &[step(
            "probe",
            PreviewOp::Statement("SELECT * FROM export".to_owned()),
        )],
        1,
        &stop,
    );
    assert!(engine(left).contains("export"), "the sink made no table");
}

#[test]
fn sink_preview_refuses_mutating_or_copy_preview_sql_before_duckdb() {
    let (dir, data) = orders();
    let out = dir.path().join("out.csv");
    let copy = format!("COPY orders TO '{}'", out.display());
    let stop = PreviewStop::default();
    let mut warm = open(&data, &[]);
    for sql in [
        copy.as_str(),
        "DROP TABLE orders",
        "SELECT 1; DROP TABLE orders",
        "SELECT 1) AS x; DROP TABLE orders; SELECT * FROM (SELECT 1",
    ] {
        // The gate's own words, which a refusal from the shut connection would not carry.
        let from_gate = |said: String| {
            assert!(
                said.starts_with("it is not one query that reads rows")
                    || said.contains("statements, not one"),
                "{sql}: {said}"
            );
        };
        let op = sink(sql, "out.csv");
        from_gate(engine(warm.read("export", Some("orders"), &op, 5, &stop)));
        let chain = [
            step("export", op),
            step("kept", PreviewOp::Where("n > 5".to_owned())),
        ];
        from_gate(engine(warm.chain_page(&chain[..1], 5, &stop)));
        // Refused as a step on the way, too.
        from_gate(engine(warm.chain_page(&chain, 5, &stop)));
    }
    let whole = sink("SELECT * FROM orders", "out.csv");
    let page = warm
        .read("export", Some("orders"), &whole, 5, &stop)
        .expect("the table is still there");
    assert_eq!(page.rows, 7);
    assert!(!out.exists());
}

#[test]
fn sink_preview_runs_after_external_access_is_shut() {
    let (dir, data) = orders();
    let other = dir.path().join("other.csv");
    std::fs::write(&other, "a\n1\n").expect("the other file writes");
    let op = sink(
        &format!("SELECT * FROM read_csv('{}')", other.display()),
        "out.csv",
    );
    let stop = PreviewStop::default();
    let said = engine(open(&data, &[]).read("export", None, &op, 5, &stop));
    assert!(said.contains("disabled by configuration"), "{said}");
}

#[test]
fn a_step_after_a_sink_reads_what_the_sink_read() {
    let (_dir, data) = orders();
    let stop = PreviewStop::default();
    let export = step("export", sink("SELECT n FROM orders LIMIT 1", "out.csv"));
    let kept = step("kept", PreviewOp::Where("n > 5".to_owned()));

    let mut warm = open(&data, &[]);
    let chain = [export.clone(), kept.clone()];
    assert_eq!(warm.chain_row_count(&chain, &stop).expect("counts"), 2);

    let mut warm = open(&data, std::slice::from_ref(&export));
    let page = warm
        .chain_page(std::slice::from_ref(&kept), 5, &stop)
        .expect("the filter reads");
    assert_eq!(first_column(&page), ["6", "7"]);
    // With no step after the open, the read is of the sink itself.
    assert_eq!(warm.chain_row_count(&[], &stop).expect("counts"), 1);
    let (rows, columns) = warm
        .chain_profile(&[], "export", &stop)
        .expect("the sink's rows are profiled");
    assert_eq!((rows, columns.len()), (1, 1));
}

#[test]
fn a_sink_may_share_a_tables_name_and_end_in_a_comment() {
    let (_dir, data) = orders();
    let stop = PreviewStop::default();
    let mut warm = open(&data, &[]);
    let op = sink("SELECT * FROM orders ORDER BY n; -- every order", "out.csv");
    for _ in 0..2 {
        let page = warm
            .read("orders", Some("orders"), &op, 1, &stop)
            .expect("the sink reads the table it is named for");
        assert_eq!((page.rows, page.rows_in), (7, 7));
    }
    let chain = [step("orders", op)];
    assert_eq!(warm.chain_row_count(&chain, &stop).expect("counts"), 7);
    assert!(warm.has_table("orders"));

    // A table an earlier read made under the sink's name does not outlast it.
    let made = [step("export", PreviewOp::Where("n > 5".to_owned()))];
    assert_eq!(warm.chain_row_count(&made, &stop).expect("counts"), 2);
    let chain = [
        step("export", sink("SELECT n FROM orders", "out.csv")),
        step(
            "probe",
            PreviewOp::Statement("SELECT * FROM export".to_owned()),
        ),
    ];
    assert!(engine(warm.chain_page(&chain, 1, &stop)).contains("export"));
}

#[test]
fn a_sink_reads_the_steps_before_it_whatever_they_name() {
    let (_dir, data) = orders();
    let stop = PreviewStop::default();
    // The first statement names a column as the sink is named; the second
    // chain's filter is named as its sink is.
    let mentions = [
        step(
            "rows",
            PreviewOp::Statement("SELECT n, kind AS export FROM orders WHERE n > 2".to_owned()),
        ),
        step("export", sink("SELECT n FROM rows ORDER BY n", "out.csv")),
    ];
    let shares = [
        step("kept", PreviewOp::Where("n > 5".to_owned())),
        step("kept", sink("SELECT n FROM kept ORDER BY n", "out.csv")),
    ];
    let mut warm = open(&data, &[]);
    let stale = [step("export", PreviewOp::Where("n > 6".to_owned()))];
    assert_eq!(warm.chain_row_count(&stale, &stop).expect("counts"), 1);
    for (chain, first, rows) in [(&mentions, "3", 5), (&shares, "6", 2)] {
        // Twice, since the second read finds the first one's tables.
        for _ in 0..2 {
            let page = warm.chain_page(chain, 1, &stop).expect("the sink reads");
            assert_eq!(first_column(&page), [first]);
            assert_eq!(warm.chain_row_count(chain, &stop).expect("counts"), rows);
        }
        let cold = preview_row_count_stoppable(
            &data,
            FileReader::Csv,
            "orders",
            chain,
            bounds(&stop),
            PreviewExtensions::none(),
        );
        assert_eq!(cold.expect("the cold count reads"), rows);
    }
}

#[test]
fn one_read_of_a_sampling_sink_describes_one_set_of_rows() {
    let (_dir, data) = orders();
    let stop = PreviewStop::default();
    let mut warm = open(&data, &[]);
    let op = sink(
        "SELECT a.n FROM orders a, orders b, orders c WHERE random() < 0.5",
        "out.csv",
    );
    for _ in 0..5 {
        let page = warm
            .read("export", Some("orders"), &op, 1000, &stop)
            .expect("the sink reads");
        let shown: usize = page.batches.iter().map(RecordBatch::num_rows).sum();
        assert_eq!(page.rows, shown as u64);
    }
}

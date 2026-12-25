//! A data file's `select:` and `where:` decide the rows and columns its table
//! holds, read back through DuckDB for each file type.

use brightfield_engine::{Engine, ProfileOutcome};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::parse::{parse_spec, Format};

/// The row count and column names of source `d`, whose `data:` entry is `entry`.
fn load(dir: &std::path::Path, entry: &str) -> (u64, Vec<String>) {
    let text = format!("data:\n  d: {entry}\nplot: []\n");
    let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
    let analysis = analyse_spec(&spec).expect("analyses");
    let loaded = Engine::new()
        .load_spec(spec, analysis, Some(dir))
        .expect("loads");
    match loaded.session.profile_source("d") {
        ProfileOutcome::Profiled { columns, row_count } => {
            (row_count, columns.into_iter().map(|c| c.name).collect())
        }
        other => panic!("{entry}: {other:?}"),
    }
}

#[test]
fn a_files_select_and_where_decide_its_rows_and_columns() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let at = |name: &str| dir.path().join(name).display().to_string();
    duckdb::Connection::open_in_memory()
        .expect("opens")
        .execute_batch(&format!(
            "CREATE TABLE t AS SELECT * FROM (VALUES ('AAPL', 1), ('AAPL', 2), ('IBM', 3)) \
             AS v(symbol, price);
             COPY t TO '{}' (FORMAT parquet);
             COPY t TO '{}' (FORMAT csv, HEADER);
             COPY t TO '{}' (FORMAT json);",
            at("d.parquet"),
            at("d.csv"),
            at("d.json"),
        ))
        .expect("the files are written");

    for file in ["d.parquet", "d.csv", "d.json"] {
        assert_eq!(
            load(dir.path(), &format!("{{ file: {file} }}")),
            (3, vec!["symbol".to_string(), "price".to_string()]),
            "{file} whole"
        );
        assert_eq!(
            load(
                dir.path(),
                &format!(
                    "{{ file: {file}, select: ['price * 2 AS twice'], where: \"symbol = 'AAPL'\" }}"
                )
            ),
            (2, vec!["twice".to_string()]),
            "{file} selected and filtered"
        );
    }
}

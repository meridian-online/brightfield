//! A source's loading options beyond `select:` and `where:` on a file, read
//! back through DuckDB: a CSV's `delimiter` and `sample_size`, a `type:` that
//! disagrees with the file's suffix, and rows given under `data:`.

use brightfield_engine::{Engine, ProfileOutcome};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::parse::{parse_spec, Format};

/// The row count and columns of source `d`, whose `data:` entry is `entry`, or
/// the error loading or reading it.
fn load(dir: &std::path::Path, entry: &str) -> Result<(u64, Vec<String>), String> {
    let text = format!("data:\n  d: {entry}\nplot: []\n");
    let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
    let analysis = analyse_spec(&spec).expect("analyses");
    let loaded = Engine::new()
        .load_spec(spec, analysis, Some(dir))
        .map_err(|e| e.to_string())?;
    match loaded.session.profile_source("d") {
        ProfileOutcome::Profiled { columns, row_count } => {
            Ok((row_count, columns.into_iter().map(|c| c.name).collect()))
        }
        other => Err(format!("{other:?}")),
    }
}

fn names(columns: &[&str]) -> Vec<String> {
    columns.iter().map(ToString::to_string).collect()
}

#[test]
fn a_type_and_a_delimiter_decide_how_a_file_is_read() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    // Each line splits on a comma or on a bar, so the option decides which.
    std::fs::write(dir.path().join("d.txt"), "a,b|c\n1,2|3\n4,5|6\n").expect("written");

    assert!(load(dir.path(), "{ file: d.txt }").is_err());
    assert_eq!(
        load(dir.path(), "{ file: d.txt, type: csv, delimiter: ',' }"),
        Ok((2, names(&["a", "b|c"])))
    );
    assert_eq!(
        load(dir.path(), "{ file: d.txt, type: csv, delimiter: '|' }"),
        Ok((2, names(&["a,b", "c"])))
    );
}

/// The last of 30,000 values is not a number. DuckDB's own sample of 20,480
/// rows misses it and settles on a number; every row read finds it.
#[test]
fn a_sample_size_decides_which_rows_the_types_come_from() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let mut text = String::from("a\n");
    for n in 0..30_000 {
        text.push_str(&format!("{n}\n"));
    }
    text.push_str("none\n");
    std::fs::write(dir.path().join("d.csv"), text).expect("written");

    assert!(load(dir.path(), "{ file: d.csv, sample_size: 100 }").is_err());
    assert_eq!(
        load(dir.path(), "{ file: d.csv, sample_size: -1 }"),
        Ok((30_001, names(&["a"])))
    );
}

#[test]
fn rows_under_data_load_with_their_select() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let rows = "data: [{ a: 1, b: 2 }, { a: 3, b: 4 }]";
    assert_eq!(
        load(dir.path(), &format!("{{ {rows} }}")),
        Ok((2, names(&["a", "b"])))
    );
    assert_eq!(
        load(
            dir.path(),
            &format!("{{ type: json, {rows}, select: [b, a + b AS c] }}")
        ),
        Ok((2, names(&["b", "c"])))
    );
}

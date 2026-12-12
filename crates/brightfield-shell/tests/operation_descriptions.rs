//! arc's description of each operation, read whole, and a step recorded by
//! naming each table it reads by its role.
//!
//! The runner is the `brightfield-shell` binary cargo built for this suite,
//! which becomes `arc` under the runner variable, so every shape here is read
//! from arc at the pinned rev and not from a fixture shaped like it.

use std::path::{Path, PathBuf};

use crate::support::harness::runner;
use brightfield_shell::operation::{
    self, OperationDescription, Parameter, SqlKind, StepRequest, ValueShape,
};

/// The original 13 operations whose parameter shapes are enumerated below.
const LONG_NAMES: [&str; 13] = [
    "filter-rows",
    "sort-rows",
    "hide-column",
    "rename-column",
    "derive-column",
    "cast-column",
    "fill-nulls",
    "dedupe-rows",
    "limit-rows",
    "summarise-rows",
    "join-tables",
    "append-rows",
    "read-file",
];

fn described(long_name: &str) -> OperationDescription {
    operation::describe(&runner(), long_name)
        .unwrap_or_else(|e| panic!("{long_name} describes: {e}"))
}

fn parameter<'a>(d: &'a OperationDescription, key: &str) -> &'a Parameter {
    d.parameters
        .iter()
        .find(|p| p.key == key)
        .unwrap_or_else(|| panic!("{} takes {key}: {:?}", d.long_name, d.parameters))
}

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!(
            "bf-descriptions-{name}-{nanos}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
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

/// A Protocol of two SQL steps, recorded through arc: `housing`, and `by_age`
/// counting its rows by `house_age`.
fn two_tables(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    std::fs::write(dir.path().join("arcform.yaml"), "name: probe\nsteps: []\n")
        .expect("the manifest writes");
    operation::record_sql(
        &runner(),
        dir.path(),
        "SELECT 1 AS house_age, 2 AS rooms",
        "housing",
    )
    .expect("arc records housing");
    operation::record_sql(
        &runner(),
        dir.path(),
        "SELECT house_age, count(*) AS n FROM housing GROUP BY house_age",
        "by_age",
    )
    .expect("arc records by_age");
    dir
}

/// The model arc wrote for the step `name` in `dir`.
fn model_of(dir: &Path, name: &str) -> String {
    let target = format!("CREATE OR REPLACE TABLE \"{name}\" AS");
    std::fs::read_dir(dir.join("models"))
        .expect("models")
        .map(|e| std::fs::read_to_string(e.expect("entry").path()).expect("model"))
        .find(|text| text.contains(&target))
        .unwrap_or_else(|| panic!("a model making {name}"))
}

/// Every file under `dir` with its bytes, in path order.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).expect("the folder reads") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("a file reads");
                out.push((path, bytes));
            }
        }
    }
    out.sort();
    out
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect()
}

#[test]
fn every_operation_arc_lists_is_described() {
    let mut listed = operation::list_operations(&runner()).expect("arc lists its operations");
    listed.sort();
    let mut want: Vec<String> = brightfield_shell::operation_ui::OPERATIONS
        .iter()
        .map(|(n, _)| (*n).to_string())
        .collect();
    want.sort();
    assert_eq!(listed, want);
    for (name, _) in brightfield_shell::operation_ui::OPERATIONS {
        let d = described(name);
        assert_eq!(d.long_name, name);
        assert!(!d.summary.is_empty(), "{name} has a summary");
    }
}

#[test]
fn a_description_carries_the_title_and_aliases() {
    let fill = described("fill-nulls");
    assert_eq!(fill.title, "Fill in missing values");
    assert!(!fill.sentence.is_empty(), "fill-nulls has a sentence");
    assert!(
        fill.aliases.contains(&arc::words::Alias {
            word: "fill_null".to_string(),
            source: Some("Polars".to_string()),
        }),
        "fill-nulls aliases should include fill_null in Polars: {:?}",
        fill.aliases
    );

    for name in LONG_NAMES {
        let d = described(name);
        assert!(!d.title.is_empty(), "{name} has a title");
        assert!(!d.sentence.is_empty(), "{name} has a sentence");
    }

    let filter = arc::words::Candidate::from(arc::words::of("filter-rows").expect("filter-rows"));
    let keep_lower = arc::words::rank("Keep only ", &filter).expect("Keep only matches");
    let keep_upper = arc::words::rank("KEEP ONLY", &filter).expect("KEEP ONLY matches");
    assert_eq!(keep_lower, keep_upper);
    assert_eq!(keep_lower.tier, 3);

    let cast = arc::words::Candidate::from(arc::words::of("cast-column").expect("cast-column"));
    let straight =
        arc::words::rank("Change a column's type", &cast).expect("straight apostrophe matches");
    let curly = arc::words::rank("Change a column\u{2019}s type", &cast)
        .expect("typographic apostrophe matches");
    assert_eq!(straight, curly);
    assert_eq!(straight.tier, 1);
}

#[test]
fn each_value_has_the_shape_arc_gives_it() {
    use SqlKind::{Condition, Expression, Order, Partition, SelectList, Type};
    use ValueShape::{Column, Columns, Integer, Path, Sql, Text};
    let want = [
        ("filter-rows", "where", Sql(Condition), true),
        ("sort-rows", "order_by", Sql(Order), true),
        ("hide-column", "column", Column, true),
        ("rename-column", "column", Column, true),
        ("rename-column", "to", Column, true),
        ("derive-column", "column", Column, true),
        ("derive-column", "expression", Sql(Expression), true),
        ("cast-column", "column", Column, true),
        ("cast-column", "type", Sql(Type), true),
        ("fill-nulls", "column", Column, true),
        ("fill-nulls", "value", Sql(Expression), true),
        ("dedupe-rows", "key", Sql(Partition), false),
        ("dedupe-rows", "order_by", Sql(Order), false),
        (
            "limit-rows",
            "count",
            Integer {
                minimum: Some(0),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        (
            "limit-rows",
            "offset",
            Integer {
                minimum: Some(0),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        ("limit-rows", "order_by", Sql(Order), false),
        ("summarise-rows", "aggregates", Sql(SelectList), true),
        ("summarise-rows", "group_by", Sql(SelectList), false),
        ("join-tables", "using", Columns, false),
        ("join-tables", "condition", Sql(Condition), false),
        ("join-tables", "prefix", Text, false),
        ("read-file", "path", Path, true),
    ];
    let wanted = want.len();
    for (long_name, key, shape, required) in want {
        let d = described(long_name);
        let p = parameter(&d, key);
        assert_eq!(p.shape, shape, "{long_name} {key}");
        assert_eq!(p.required, required, "{long_name} {key} required");
    }
    // Every value arc describes is one of those above, or join-tables' kind.
    let counted: usize = LONG_NAMES
        .iter()
        .map(|n| described(n).parameters.len())
        .sum();
    assert_eq!(counted, wanted + 1);

    let join = described("join-tables");
    let kind = parameter(&join, "kind");
    assert_eq!(
        kind.shape,
        ValueShape::Choice {
            words: ["left", "inner", "right", "full", "semi", "anti", "cross"]
                .iter()
                .map(|w| (*w).to_string())
                .collect(),
            default: Some("left".to_string()),
        }
    );
    assert!(!kind.required);
    assert!(described("append-rows").parameters.is_empty());

    // Parameter shapes for the 8 table-shaping and correlation operations.
    let table_ops = [
        ("pivot-table", "on", Columns, true),
        ("pivot-table", "values", Sql(SelectList), true),
        ("pivot-table", "group_by", Columns, false),
        ("unpivot-table", "columns", Columns, true),
        ("unpivot-table", "name_column", Column, false),
        ("unpivot-table", "value_column", Column, false),
        ("transpose-table", "header_column", Column, false),
        ("transpose-table", "columns", Columns, false),
        ("transpose-table", "name_column", Column, false),
        ("transpose-table", "value_type", Sql(Type), false),
        ("rollup-rows", "aggregates", Sql(SelectList), true),
        ("rollup-rows", "group_by", Columns, true),
        ("rollup-rows", "sets", Text, false),
        ("rollup-rows", "grouping_column", Column, false),
        ("window-column", "column", Column, true),
        ("window-column", "expression", Sql(Expression), true),
        ("window-column", "partition_by", Sql(Partition), false),
        ("window-column", "order_by", Sql(Order), false),
        ("window-column", "frame", Text, false),
        ("normalise-table", "group_by", Columns, true),
        ("normalise-table", "value", Column, true),
        (
            "normalise-table",
            "count",
            Integer {
                minimum: Some(1),
                maximum: Some(1000),
            },
            true,
        ),
        ("normalise-table", "order_by", Sql(Order), false),
        ("normalise-table", "prefix", Text, false),
        ("split-table", "column", Column, false),
        ("split-table", "value", Sql(Expression), false),
        (
            "split-table",
            "size",
            Integer {
                minimum: Some(1),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        (
            "split-table",
            "parts",
            Integer {
                minimum: Some(2),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        (
            "split-table",
            "part",
            Integer {
                minimum: Some(1),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        ("split-table", "condition", Sql(Condition), false),
        ("split-table", "order_by", Sql(Order), false),
        ("split-table", "split_column", Column, false),
        ("correlate-columns", "columns", Columns, true),
    ];
    for (long_name, key, shape, required) in table_ops {
        let d = described(long_name);
        let p = parameter(&d, key);
        assert_eq!(p.shape, shape, "{long_name} {key}");
        assert_eq!(p.required, required, "{long_name} {key} required");
    }

    // Parameter shapes for the 5 new row-shaping operations (limit-rows offset
    // is already checked above).
    let row_ops = [
        (
            "sample-rows",
            "count",
            Integer {
                minimum: Some(0),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        ("sample-rows", "percent", Text, false),
        (
            "sample-rows",
            "seed",
            Integer {
                minimum: Some(0),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        ("sample-rows", "stratify_by", Sql(Partition), false),
        ("sample-rows", "split_column", Column, false),
        ("sample-rows", "validation_percent", Text, false),
        ("number-rows", "column", Column, true),
        ("number-rows", "order_by", Sql(Order), false),
        ("number-rows", "partition_by", Sql(Partition), false),
        (
            "number-rows",
            "buckets",
            Integer {
                minimum: Some(1),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        (
            "number-rows",
            "start",
            Integer {
                minimum: Some(i64::MIN),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        ("fill-rows", "columns", Columns, true),
        ("fill-rows", "order_by", Sql(Order), false),
        ("fill-rows", "partition_by", Sql(Partition), false),
        ("expand-rows", "column", Column, false),
        ("expand-rows", "separator", Text, false),
        ("expand-rows", "range_start", Sql(Expression), false),
        ("expand-rows", "range_stop", Sql(Expression), false),
        ("expand-rows", "range_step", Sql(Expression), false),
        ("expand-rows", "into", Column, false),
        ("expand-rows", "keep_empty", Text, false),
        ("patch-rows", "keys", Columns, true),
        ("patch-rows", "columns", Columns, false),
        ("patch-rows", "action_column", Column, false),
    ];
    for (long_name, key, shape, required) in row_ops {
        let d = described(long_name);
        let p = parameter(&d, key);
        assert_eq!(p.shape, shape, "{long_name} {key}");
        assert_eq!(p.required, required, "{long_name} {key} required");
    }
    let patch_desc = described("patch-rows");
    let patch_role = patch_desc
        .reads
        .iter()
        .find(|r| r.name == "patch")
        .expect("patch role");
    assert!(patch_role.required && !patch_role.list, "{patch_role:?}");
    assert_eq!(patch_role.kind, "table");

    // Parameter shapes for the 8 column-shaping operations.
    let column_ops = [
        ("reorder-columns", "columns", Columns, true),
        ("reorder-columns", "keep_others", Text, false),
        ("split-column", "column", Column, true),
        ("split-column", "into", Columns, true),
        ("split-column", "delimiter", Text, false),
        ("split-column", "widths", Text, false),
        ("split-column", "starts", Text, false),
        ("split-column", "keep_source", Text, false),
        (
            "promote-headers",
            "row",
            Integer {
                minimum: Some(1),
                maximum: Some(i64::MAX),
            },
            false,
        ),
        ("set-column-metadata", "column", Column, false),
        ("set-column-metadata", "description", Text, false),
        ("set-column-metadata", "format", Text, false),
        ("set-column-metadata", "unit", Text, false),
        ("set-column-metadata", "columns", Text, false),
        ("encode-column", "column", Column, false),
        ("encode-column", "columns", Columns, false),
        ("encode-column", "into", Column, false),
        ("encode-column", "target", Column, false),
        ("encode-column", "categories", Text, false),
        ("encode-column", "prefix", Text, false),
        ("encode-column", "include_null", Text, false),
        ("encode-column", "keep_source", Text, false),
        ("scale-column", "column", Column, true),
        ("scale-column", "into", Column, false),
        ("scale-column", "partition_by", Sql(Partition), false),
        ("scale-column", "min", Text, false),
        ("scale-column", "max", Text, false),
        ("map-schema", "mapping", Text, true),
        ("map-schema", "try_cast", Text, false),
        ("map-schema", "keep_unmapped", Text, false),
        ("cluster-values", "column", Column, true),
        (
            "cluster-values",
            "max_distance",
            Integer {
                minimum: Some(1),
                maximum: Some(5),
            },
            false,
        ),
        ("cluster-values", "into", Column, false),
    ];
    for (long_name, key, shape, required) in column_ops {
        let d = described(long_name);
        let p = parameter(&d, key);
        assert_eq!(p.shape, shape, "{long_name} {key}");
        assert_eq!(p.required, required, "{long_name} {key} required");
    }

    // Parameter shapes for the 9 SQL modelling operations.
    let model_ops = [
        ("find-similar", "id_column", Column, true),
        ("find-similar", "other_id_column", Column, false),
        ("find-similar", "columns", Columns, true),
        ("find-similar", "other_columns", Columns, false),
        ("find-similar", "vector", Text, false),
        (
            "find-similar",
            "k",
            Integer {
                minimum: Some(1),
                maximum: None,
            },
            false,
        ),
        ("find-similar", "threshold", Text, false),
        ("find-similar", "score_column", Column, false),
        ("find-outliers", "column", Column, true),
        ("find-outliers", "threshold", Text, false),
        ("find-outliers", "partition_by", Sql(Partition), false),
        ("find-outliers", "flag_column", Column, false),
        ("find-outliers", "score_column", Column, false),
        ("find-itemsets", "transaction_column", Column, true),
        ("find-itemsets", "item_column", Column, true),
        (
            "find-itemsets",
            "min_count",
            Integer {
                minimum: Some(1),
                maximum: None,
            },
            false,
        ),
        ("find-itemsets", "min_support", Text, false),
        ("find-itemsets", "min_confidence", Text, false),
        ("find-itemsets", "min_lift", Text, false),
        ("find-itemsets", "normalise", Text, false),
        ("evaluate-model", "actual_column", Column, true),
        ("evaluate-model", "predicted_column", Column, true),
        ("evaluate-model", "positive_label", Text, false),
        ("evaluate-model", "group_by", Columns, false),
        ("build-features", "columns", Columns, false),
        ("build-features", "column", Column, false),
        ("build-features", "suffix", Text, false),
        ("build-features", "categories", Text, false),
        ("build-features", "prefix", Text, false),
        ("build-features", "into", Column, false),
        ("build-features", "partition_by", Sql(Partition), false),
        ("build-features", "order_by", Sql(Order), false),
        ("build-features", "lags", Text, false),
        ("build-features", "windows", Text, false),
        (
            "build-features",
            "buckets",
            Integer {
                minimum: Some(2),
                maximum: None,
            },
            false,
        ),
        ("walk-graph", "source_column", Column, false),
        ("walk-graph", "target_column", Column, false),
        ("walk-graph", "start", Sql(Expression), false),
        ("walk-graph", "directed", Text, false),
        ("walk-graph", "id_column", Column, false),
        ("walk-graph", "parent_column", Column, false),
        ("walk-graph", "label_column", Column, false),
        ("walk-graph", "separator", Text, false),
        ("walk-graph", "value_column", Column, false),
        (
            "walk-graph",
            "max_depth",
            Integer {
                minimum: Some(1),
                maximum: Some(1000),
            },
            false,
        ),
        ("fit-regression", "target_column", Column, true),
        ("fit-regression", "predictor_column", Column, true),
        ("fit-regression", "group_by", Columns, false),
        ("fit-regression", "predicted_column", Column, false),
        ("fit-regression", "residual_column", Column, false),
        ("classify-neighbours", "features", Columns, true),
        ("classify-neighbours", "train_features", Columns, false),
        ("classify-neighbours", "label_column", Column, true),
        (
            "classify-neighbours",
            "k",
            Integer {
                minimum: Some(1),
                maximum: None,
            },
            false,
        ),
        ("classify-neighbours", "standardise", Text, false),
        ("classify-neighbours", "prediction_column", Column, false),
        ("resample-series", "time_column", Column, true),
        ("resample-series", "value_column", Column, true),
        ("resample-series", "interval", Text, false),
        ("resample-series", "inserted_column", Column, false),
        (
            "resample-series",
            "lag",
            Integer {
                minimum: Some(1),
                maximum: None,
            },
            false,
        ),
        (
            "resample-series",
            "window",
            Integer {
                minimum: Some(2),
                maximum: None,
            },
            false,
        ),
        ("resample-series", "into", Column, false),
        (
            "resample-series",
            "period",
            Integer {
                minimum: Some(2),
                maximum: None,
            },
            false,
        ),
        (
            "resample-series",
            "max_lag",
            Integer {
                minimum: Some(1),
                maximum: None,
            },
            false,
        ),
        ("resample-series", "group_by", Columns, false),
    ];
    for (long_name, key, shape, required) in model_ops {
        let d = described(long_name);
        let p = parameter(&d, key);
        assert_eq!(p.shape, shape, "{long_name} {key}");
        assert_eq!(p.required, required, "{long_name} {key} required");
    }
    let knn_desc = described("classify-neighbours");
    let train_role = knn_desc
        .reads
        .iter()
        .find(|r| r.name == "train")
        .expect("train role");
    assert!(train_role.required && !train_role.list, "{train_role:?}");
    assert_eq!(train_role.kind, "table");
}

#[test]
fn the_reads_say_which_tables_and_whether_a_list() {
    for name in LONG_NAMES {
        let d = described(name);
        let table = d.reads.iter().find(|r| r.name == "table");
        if name == "read-file" {
            assert!(d.reads.is_empty(), "read-file reads nothing: {:?}", d.reads);
            continue;
        }
        let table = table.unwrap_or_else(|| panic!("{name} reads a table"));
        assert!(table.required && !table.list, "{name}: {table:?}");
        assert_eq!(table.kind, "table");
    }
    let join = described("join-tables");
    let other = join
        .reads
        .iter()
        .find(|r| r.name == "other")
        .expect("other");
    assert!(other.required && !other.list, "{other:?}");

    let append = described("append-rows");
    let other = append
        .reads
        .iter()
        .find(|r| r.name == "other")
        .expect("other");
    assert!(other.required && other.list, "{other:?}");
    assert_eq!(other.min_items, 1);
}

#[test]
fn dedupe_rows_needs_its_key_and_order_together() {
    let d = described("dedupe-rows");
    assert_eq!(
        d.needed_together,
        [
            ("key".to_string(), vec!["order_by".to_string()]),
            ("order_by".to_string(), vec!["key".to_string()]),
        ]
    );
    assert!(described("hide-column").needed_together.is_empty());
}

#[test]
fn a_request_names_each_read_by_its_role() {
    let dir = two_tables("roles");
    let join = StepRequest {
        long_name: "join-tables".to_string(),
        on: Some("housing".to_string()),
        reads: pairs(&[("other", "by_age")]),
        args: pairs(&[("using", "house_age")]),
    };
    let recorded =
        operation::record_step(&runner(), dir.path(), "j", &join).expect("arc records the join");
    assert!(!recorded.said.is_empty());
    assert!(recorded.notes.is_empty(), "{:?}", recorded.notes);
    let model = model_of(dir.path(), "j");
    assert!(
        model.contains("LEFT JOIN by_age USING (house_age)"),
        "{model}"
    );

    let append = StepRequest {
        long_name: "append-rows".to_string(),
        on: Some("housing".to_string()),
        reads: pairs(&[("other", "by_age"), ("other", "housing")]),
        args: Vec::new(),
    };
    operation::record_step(&runner(), dir.path(), "a", &append).expect("arc records the append");
    let model = model_of(dir.path(), "a");
    assert_eq!(model.matches("UNION ALL BY NAME").count(), 2, "{model}");
    let by_age = model.find("FROM by_age").expect("by_age is read");
    let again = model.rfind("FROM housing").expect("housing is read again");
    assert!(by_age < again, "by_age comes first: {model}");
}

#[test]
fn a_refused_request_returns_arcs_words_and_writes_nothing() {
    let dir = two_tables("refused");
    let before = snapshot(dir.path());
    let limit = StepRequest {
        long_name: "limit-rows".to_string(),
        on: Some("housing".to_string()),
        reads: Vec::new(),
        args: pairs(&[("count", "ten")]),
    };
    let err = operation::record_step(&runner(), dir.path(), "l", &limit)
        .expect_err("ten is no whole number");
    assert!(err.contains("is an integer, not \"ten\""), "{err}");
    assert!(!err.starts_with("error: "), "{err}");
    assert_eq!(snapshot(dir.path()), before);
}

#[test]
fn arcs_notes_are_kept_when_it_records() {
    let dir = two_tables("notes");
    let read = StepRequest {
        long_name: "read-file".to_string(),
        on: None,
        reads: Vec::new(),
        args: pairs(&[("path", "https://example.com/x.csv")]),
    };
    let recorded =
        operation::record_step(&runner(), dir.path(), "f", &read).expect("arc records the read");
    assert!(
        recorded.notes[0].contains("is read live at each run"),
        "{:?}",
        recorded.notes
    );
    assert!(!recorded.notes[0].starts_with("note: "));
    assert!(!recorded.said.contains("note: "), "{}", recorded.said);
}

#[test]
fn a_recording_keeps_its_history_where_it_is_told() {
    let dir = two_tables("history");
    let history = dir.path().join("history");
    let hide = StepRequest {
        long_name: "hide-column".to_string(),
        on: Some("housing".to_string()),
        reads: Vec::new(),
        args: pairs(&[("column", "rooms")]),
    };
    operation::record_step_with_history(&runner(), dir.path(), "h", &hide, Some(&history))
        .expect("arc records the step");
    // arc wrote its snapshots of the manifest under the folder it was given.
    let snapshots: Vec<PathBuf> = snapshot(&history)
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    assert!(
        !snapshots.is_empty(),
        "arc kept no snapshot under {history:?}"
    );
}

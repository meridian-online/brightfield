//! Three things a Mosaic chart file may write that a query has to read
//! rightly: a colour by name, a table named by a parameter, and a grid over
//! dates or times. Each runs through a session over DuckDB, as a chart does.

use brightfield_engine::{Engine, Session};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::ast::SpecValue;
use brightfield_spec::{parse_spec, Format};
use duckdb::arrow::array::{Array, Float64Array, TimestampMicrosecondArray};
use duckdb::arrow::datatypes::{DataType, TimeUnit};
use duckdb::arrow::record_batch::RecordBatch;

fn session(yaml: &str) -> Session {
    let spec = parse_spec(yaml, Format::Yaml).expect("parses").spec;
    let analysis = analyse_spec(&spec).expect("analyses");
    Engine::new()
        .load_spec(spec, analysis, None)
        .expect("loads")
        .session
}

fn column(batches: &[RecordBatch], name: &str) -> Vec<f64> {
    batches
        .iter()
        .flat_map(|batch| {
            let column = batch
                .column_by_name(name)
                .unwrap_or_else(|| panic!("no column {name} in {:?}", batch.schema()));
            let column = column
                .as_any()
                .downcast_ref::<Float64Array>()
                .unwrap_or_else(|| panic!("{name} is {:?}", column.data_type()));
            column.values().to_vec()
        })
        .collect()
}

fn rows(batches: &[RecordBatch]) -> usize {
    batches.iter().map(RecordBatch::num_rows).sum()
}

fn regression(stroke: &str) -> String {
    format!(
        "data:\n  t:\n  - {{ x: 0, y: 1, g: a }}\n  - {{ x: 1, y: 3, g: a }}\n  \
         - {{ x: 0, y: 5, g: b }}\n  - {{ x: 1, y: 5, g: b }}\n\
         plot:\n- mark: regressionY\n  data: {{ from: t }}\n  x: x\n  y: y\n  stroke: {stroke}\n"
    )
}

#[test]
fn a_named_colour_draws_one_regression_line() {
    for stroke in ["steelblue", "'#ccc'", "currentColor"] {
        let batches = session(&regression(stroke))
            .execute_mark(0)
            .unwrap_or_else(|e| panic!("{stroke}: {e}"));
        assert_eq!(column(&batches, "slope"), vec![1.0], "{stroke}");
        assert_eq!(column(&batches, "intercept"), vec![3.0], "{stroke}");
    }
}

#[test]
fn a_column_on_the_stroke_still_draws_a_line_for_each_value() {
    let batches = session(&regression("g")).execute_mark(0).expect("runs");
    let mut slopes = column(&batches, "slope");
    slopes.sort_by(f64::total_cmp);
    assert_eq!(slopes, vec![0.0, 2.0]);
}

const TWO_TABLES: &str = "
params:
  data: few
data:
  few:
  - { x: 1, y: 1 }
  - { x: 2, y: 2 }
  many:
  - { x: 1, y: 1 }
  - { x: 2, y: 2 }
  - { x: 3, y: 5 }
plot:
- mark: dot
  data: { from: $data }
  x: x
  y: y
- mark: regressionY
  data: { from: $data }
  x: x
  y: y
  stroke: gray
- mark: raster
  data: { from: $data }
  x: x
  y: y
";

#[test]
fn a_mark_reads_the_table_a_parameter_names() {
    let mut session = session(TWO_TABLES);
    assert_eq!(rows(&session.execute_mark(0).expect("dot")), 2);
    assert_eq!(
        column(&session.execute_mark(1).expect("regression"), "x_max"),
        vec![2.0]
    );
    assert_eq!(rows(&session.execute_mark(2).expect("raster")), 2);
    assert_eq!(session.table_read("$data"), "few");
    assert_eq!(session.table_read("many"), "many");
}

#[test]
fn naming_another_table_draws_every_mark_that_reads_it_again() {
    let mut session = session(TWO_TABLES);
    for mark in 0..3 {
        session.execute_mark(mark).expect("runs");
    }
    let redrawn = session.propagate_param("data", SpecValue::String("many".into()));
    let mut marks: Vec<usize> = redrawn.iter().map(|(mark, _)| *mark).collect();
    marks.sort_unstable();
    assert_eq!(marks, vec![0, 1, 2]);
    for (mark, result) in redrawn {
        let batches = result.unwrap_or_else(|e| panic!("mark {mark}: {e}"));
        if mark == 1 {
            assert_eq!(column(&batches, "x_max"), vec![3.0]);
        } else {
            assert_eq!(rows(&batches), 3, "mark {mark}");
        }
    }
    assert_eq!(session.table_read("$data"), "many");
}

#[test]
fn a_parameter_that_names_no_table_is_named_in_the_error() {
    let yaml = TWO_TABLES.replace("  data: few\n", "  other: few\n");
    let error = session(&yaml)
        .execute_mark(0)
        .expect_err("no parameter called data");
    assert!(error.to_string().contains("$data"), "{error}");
}

/// Four readings a day apart, and a raster over them, with the time column
/// cast to `kind`.
fn over_time(kind: &str, mark: &str) -> String {
    format!(
        "data:\n  t: >\n    SELECT (TIMESTAMP '2024-01-01' + to_days(i::INTEGER))::{kind} AS at,\n    \
         i::DOUBLE AS v FROM range(5) r(i)\n\
         plot:\n- mark: {mark}\n  data: {{ from: t }}\n  x: at\n  y: v\n  bins: 4\n"
    )
}

#[test]
fn a_grid_cuts_dates_and_times_as_it_cuts_numbers() {
    const DAY: i64 = 86_400_000_000;
    let start = 1_704_067_200_000_000_i64;
    for kind in ["TIMESTAMP", "DATE", "TIMESTAMP_S", "TIMESTAMP_MS"] {
        for mark in ["raster", "heatmap", "contour"] {
            let batches = session(&over_time(kind, mark))
                .execute_mark(0)
                .unwrap_or_else(|e| panic!("{mark} over {kind}: {e}"));
            let mut centres = Vec::new();
            for batch in &batches {
                let at = batch.column_by_name("at").expect("the time column");
                let at = at
                    .as_any()
                    .downcast_ref::<TimestampMicrosecondArray>()
                    .unwrap_or_else(|| panic!("{kind} comes back as {:?}", at.data_type()));
                centres.extend(at.values().iter().map(|us| us - start));
            }
            // Five days over four cells: the last day shares the top cell.
            let half = DAY / 2;
            assert_eq!(
                centres,
                vec![half, DAY + half, 2 * DAY + half, 3 * DAY + half],
                "{mark} over {kind}"
            );
            assert_eq!(column(&batches, "v"), vec![0.5, 1.5, 2.5, 3.5]);
            assert_eq!(column(&batches, "__bf_count"), vec![1.0, 1.0, 1.0, 2.0]);
        }
    }
}

#[test]
fn a_grid_over_times_with_a_zone_keeps_the_zone() {
    let batches = session(&over_time("TIMESTAMPTZ", "raster"))
        .execute_mark(0)
        .expect("runs");
    let schema = batches[0].schema();
    let field = schema.field_with_name("at").expect("the time column");
    assert!(
        matches!(
            field.data_type(),
            DataType::Timestamp(TimeUnit::Microsecond, Some(_))
        ),
        "{:?}",
        field.data_type()
    );
    assert_eq!(rows(&batches), 4);
}

#[test]
fn a_grid_follows_a_parameter_from_numbers_to_times() {
    let yaml = "
params:
  data: numbers
data:
  numbers: SELECT i::DOUBLE AS x, i::DOUBLE AS y FROM range(4) r(i)
  times: SELECT TIMESTAMP '2024-01-01' + to_days(i::INTEGER) AS x, i::DOUBLE AS y FROM range(6) r(i)
plot:
- mark: raster
  data: { from: $data }
  x: x
  y: y
";
    let mut session = session(yaml);
    assert_eq!(rows(&session.execute_mark(0).expect("numbers")), 4);
    let redrawn = session.propagate_param("data", SpecValue::String("times".into()));
    assert_eq!(rows(redrawn[0].1.as_ref().expect("times")), 6);
}

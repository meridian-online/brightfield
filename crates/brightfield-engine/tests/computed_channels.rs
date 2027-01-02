//! Filtering, hovering and navigating a mark whose channels are expressions or
//! transforms, and the options a selection is written with, each run through a
//! session over DuckDB.

use brightfield_engine::nearest::{BinProbe, NearestAxis, NearestProbe};
use brightfield_engine::semantic::{OpenTypeSource, TypeSource, TypeSourceSpec};
use brightfield_engine::{
    AxisExtent, Engine, LoadOptions, NavigationExtent, NetworkPolicy, RecordBatch, Session,
};
use brightfield_spec::analysis::{
    analyse_spec, build_brushable_bindings, ChannelField, ComponentPath,
};
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::emit::emit_query;
use brightfield_sql::ir::{Predicate, ScalarValue};
use brightfield_sql::lower::GeometryKey;
use duckdb::arrow::array::{Array, Float64Array, Int64Array, StringArray};
use duckdb::arrow::compute::cast;
use duckdb::arrow::datatypes::DataType;
use indexmap::IndexMap;

/// Six rows: two of each `kind`, a value that doubles, and a day in each of
/// three months.
const ROWS: &str = "
data:
  t:
    - { kind: a, v: 1, day: '2024-01-10' }
    - { kind: a, v: 2, day: '2024-01-20' }
    - { kind: b, v: 3, day: '2024-02-10' }
    - { kind: b, v: 4, day: '2024-02-20' }
    - { kind: c, v: 5, day: '2024-03-10' }
    - { kind: c, v: 6, day: '2024-03-20' }
";

fn session(rest: &str) -> Session {
    let spec = parse_spec(&format!("{ROWS}{rest}"), Format::Yaml)
        .expect("the spec parses")
        .spec;
    let analysis = analyse_spec(&spec).expect("the spec is analysed");
    Engine::new()
        .load_spec(spec, analysis, None)
        .expect("the spec loads")
        .session
}

fn numbers(batches: &[RecordBatch], column: &str) -> Vec<f64> {
    let mut out = Vec::new();
    for batch in batches {
        let values = batch
            .column_by_name(column)
            .unwrap_or_else(|| panic!("no `{column}` in {:?}", batch.schema()));
        let values = cast(values, &DataType::Float64).expect("a number");
        let values = values.as_any().downcast_ref::<Float64Array>().unwrap();
        out.extend((0..values.len()).map(|i| values.value(i)));
    }
    out.sort_by(f64::total_cmp);
    out
}

fn texts(batches: &[RecordBatch], column: &str) -> Vec<String> {
    let mut out = Vec::new();
    for batch in batches {
        let values = cast(batch.column_by_name(column).expect(column), &DataType::Utf8).unwrap();
        let values = values.as_any().downcast_ref::<StringArray>().unwrap();
        out.extend((0..values.len()).map(|i| values.value(i).to_string()));
    }
    out.sort();
    out
}

fn rows(batches: &[RecordBatch]) -> usize {
    batches.iter().map(RecordBatch::num_rows).sum()
}

fn at_least(column: &str, lo: f64) -> Predicate {
    Predicate::Interval {
        column: column.to_string(),
        lo: ScalarValue::Float(lo),
        hi: ScalarValue::Float(1e9),
        meta: None,
    }
}

fn plot(path: &str) -> ComponentPath {
    ComponentPath(path.to_string())
}

const TWO_PLOTS: &str = "
hconcat:
  - plot:
      - mark: dot
        data: { from: t, filterBy: $sel }
        x: v
        y: v
  - plot:
      - mark: dot
        data: { from: t, filterBy: $sel }
        x: v
        y: v
";

/// What each of the two plots draws once each has published a clause: the
/// first `v >= 3`, then the second `v >= 5`.
fn after_two_clauses(selection: &str) -> (Vec<f64>, Vec<f64>) {
    let mut session = session(&format!("params:\n  sel: {selection}\n{TWO_PLOTS}"));
    session.propagate_selection("sel", plot("root/hconcat[0]"), at_least("v", 3.0));
    session.propagate_selection("sel", plot("root/hconcat[1]"), at_least("v", 5.0));
    let first = session.execute_mark(0).expect("the first plot draws");
    let second = session.execute_mark(1).expect("the second plot draws");
    (numbers(&first, "v"), numbers(&second, "v"))
}

/// `empty: true` holds no rows until something is selected, and the clause's
/// rows once it is.
#[test]
fn a_selection_written_empty_starts_with_no_rows() {
    let mut empty = session(&format!(
        "params:\n  sel: {{ select: intersect, empty: true }}\n{TWO_PLOTS}"
    ));
    assert_eq!(rows(&empty.execute_mark(0).unwrap()), 0);
    empty.propagate_selection("sel", plot("root/hconcat[1]"), at_least("v", 5.0));
    assert_eq!(numbers(&empty.execute_mark(0).unwrap(), "v"), [5.0, 6.0]);
    empty.clear_selection("sel", plot("root/hconcat[1]"));
    assert_eq!(rows(&empty.execute_mark(0).unwrap()), 0);

    let mut plain = session(&format!(
        "params:\n  sel: {{ select: intersect }}\n{TWO_PLOTS}"
    ));
    assert_eq!(rows(&plain.execute_mark(0).unwrap()), 6);
}

/// `cross: true` leaves a plot out of its own clause under each resolution,
/// and a crossfilter does so whatever its `cross:` says.
#[test]
fn a_cross_selection_leaves_each_plot_out_of_its_own_clause() {
    let all = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let from_three = vec![3.0, 4.0, 5.0, 6.0];
    let from_five = vec![5.0, 6.0];

    let crossed = (from_five.clone(), from_three.clone());
    for selection in [
        "{ select: intersect, cross: true }",
        "{ select: union, cross: true }",
        "{ select: crossfilter }",
        "{ select: crossfilter, cross: false }",
    ] {
        assert_eq!(after_two_clauses(selection), crossed, "{selection}");
    }
    // `single` holds the second plot's clause alone, so that plot has none.
    assert_eq!(
        after_two_clauses("{ select: single, cross: true }"),
        (from_five.clone(), all)
    );
    assert_eq!(
        after_two_clauses("{ select: intersect }"),
        (from_five.clone(), from_five)
    );
    assert_eq!(
        after_two_clauses("{ select: union }"),
        (from_three.clone(), from_three)
    );
}

/// A plot left out of the only clause of an `empty: true` selection draws every
/// row: the selection holds a clause, so it is not empty.
#[test]
fn a_plot_alone_in_an_empty_cross_selection_keeps_its_rows() {
    let mut session = session(&format!(
        "params:\n  sel: {{ select: intersect, cross: true, empty: true }}\n{TWO_PLOTS}"
    ));
    session.propagate_selection("sel", plot("root/hconcat[0]"), at_least("v", 5.0));
    assert_eq!(rows(&session.execute_mark(0).unwrap()), 6);
    assert_eq!(rows(&session.execute_mark(1).unwrap()), 2);
}

/// A selection that includes others is given each clause they are, through a
/// chain of them, and gives one back when it is cleared.
#[test]
fn an_including_selection_is_given_each_clause() {
    let mut session = session(
        "
params:
  one: { select: intersect }
  two: { select: intersect, include: $one }
  all: { select: intersect, include: [$two] }
plot:
  - mark: dot
    data: { from: t, filterBy: $all }
    x: v
    y: v
",
    );
    let drawn = session.propagate_selection("one", plot("root/a"), at_least("v", 3.0));
    assert_eq!(
        drawn.len(),
        1,
        "the clause reaches the mark through two selections"
    );
    assert_eq!(rows(&session.execute_mark(0).unwrap()), 4);
    session.propagate_selection("two", plot("root/b"), at_least("v", 5.0));
    assert_eq!(rows(&session.execute_mark(0).unwrap()), 2);
    session.clear_selection("one", plot("root/a"));
    assert_eq!(rows(&session.execute_mark(0).unwrap()), 2);
    session.clear_selection("two", plot("root/b"));
    assert_eq!(rows(&session.execute_mark(0).unwrap()), 6);
}

/// Two selections that include each other have no reading, so the file is
/// refused, naming both.
#[test]
fn selections_that_include_each_other_are_refused() {
    let circular = "
params:
  one: { select: intersect, include: $two }
  two: { select: intersect, include: $one }
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
";
    let refused = parse_spec(&format!("{ROWS}{circular}"), Format::Yaml)
        .expect_err("a circle of selections")
        .to_string();
    assert!(
        refused.contains("`one`") && refused.contains("`two`"),
        "{refused}"
    );
}

/// A brush over an expression filters another plot by the expression, with the
/// value its param has now.
#[test]
fn a_brush_over_an_expression_filters_by_it_as_its_param_moves() {
    let yaml = "
params:
  sel: { select: crossfilter }
  k: 10
hconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: { sql: 'v * $k' }
        y: v
      - select: intervalX
        as: $sel
  - plot:
      - mark: dot
        data: { from: t, filterBy: $sel }
        x: v
        y: v
";
    let spec = parse_spec(&format!("{ROWS}{yaml}"), Format::Yaml)
        .unwrap()
        .spec;
    let swept = build_brushable_bindings(&spec)[0]
        .channels
        .x
        .clone()
        .expect("an expression can be brushed");
    assert!(matches!(swept, ChannelField::Expression(_)), "{swept:?}");

    let mut session = session(yaml);
    let clause = at_least(&swept.clause(str::to_string), 40.0);
    session.propagate_selection("sel", plot("root/hconcat[0]"), clause);
    assert_eq!(
        numbers(&session.execute_mark(1).unwrap(), "v"),
        [4.0, 5.0, 6.0]
    );
    session.propagate_param("k", brightfield_spec::ast::SpecValue::Integer(20));
    assert_eq!(
        numbers(&session.execute_mark(1).unwrap(), "v"),
        [2.0, 3.0, 4.0, 5.0, 6.0]
    );
}

/// A value of a group of rows, or of the rows around one, is no clause another
/// chart can work out.
#[test]
fn an_aggregate_and_a_window_cannot_be_brushed() {
    for x in [
        "{ sum: v }",
        "{ sql: 'sum(v)' }",
        "{ row_number: , orderby: v }",
    ] {
        let yaml = format!(
            "
params:
  sel: {{ select: crossfilter }}
plot:
  - mark: dot
    data: {{ from: t }}
    x: {x}
    y: kind
  - select: intervalX
    as: $sel
"
        );
        let spec = parse_spec(&format!("{ROWS}{yaml}"), Format::Yaml)
            .unwrap()
            .spec;
        for binding in build_brushable_bindings(&spec) {
            assert_eq!(binding.channels.x, None, "{x}");
        }
    }
}

/// The row under the pointer is found by an expression's value, and read back
/// with it.
#[test]
fn hover_reads_the_nearest_row_of_a_computed_channel() {
    let mut session = session(
        "
plot:
  - mark: dot
    data: { from: t }
    x: { sql: 'v * 10' }
    y: v
",
    );
    let axis = |column: &str, at: f64| NearestAxis {
        column: column.to_string(),
        at,
        per_pixel: 1.0,
    };
    let read = session
        .nearest_row(
            0,
            &NearestProbe {
                x: axis("__bf_ch_x", 41.0),
                y: axis("v", 4.0),
                read: vec!["__bf_ch_x".to_string(), "kind".to_string()],
                radius: 5.0,
            },
        )
        .expect("the read runs");
    let cells: Vec<&str> = read.cells.iter().map(|c| c.value.as_str()).collect();
    assert_eq!(cells, ["40", "b"]);
}

/// A bar over a month is found by a time in it, and says how many rows it has.
#[test]
fn hover_reads_a_bar_over_dates() {
    let mut session = session(
        "
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: { sql: 'CAST(day AS DATE)' }, interval: month }
    y: { count: }
",
    );
    let batches = session.execute_mark(0).expect("the bars draw");
    assert_eq!(numbers(&batches, "__bf_ch_y"), [2.0, 2.0, 2.0]);
    // Noon on 15 February 2024.
    let bin_at = 1_707_998_400_000_000.0;
    let read = session
        .bin_at(
            0,
            &BinProbe {
                bin_at,
                value_at: 1.0,
            },
        )
        .expect("the read runs")
        .expect("a bar is there");
    assert_eq!(read.count, 2);
    // 1 February and 1 March, in microseconds.
    assert_eq!(
        (read.low, read.high),
        (1_706_745_600_000_000.0, 1_709_251_200_000_000.0)
    );
    let above = session
        .bin_at(
            0,
            &BinProbe {
                bin_at,
                value_at: 9.0,
            },
        )
        .unwrap();
    assert!(above.is_none());
}

/// A plot split by an expression has a panel for each of its values.
#[test]
fn a_plot_splits_by_an_expression() {
    let mut session = session(
        "
plot:
  - mark: dot
    data: { from: t }
    x: v
    y: v
    fy: { sql: 'upper(kind)' }
",
    );
    let drawn = texts(&session.execute_mark(0).unwrap(), "__bf_ch_fy");
    assert_eq!(drawn, ["A", "A", "B", "B", "C", "C"]);
}

/// A transform whose extension the session does not have refuses its own mark
/// and names the extension; the mark beside it draws.
#[test]
fn a_mark_without_its_extension_is_refused_alone() {
    let spec = parse_spec(
        &format!(
            "{ROWS}
plot:
  - mark: dot
    data: {{ from: t }}
    x: kind
    y: {{ hllEstimate: {{ hllSketch: v }} }}
  - mark: dot
    data: {{ from: t }}
    x: kind
    y: v
"
        ),
        Format::Yaml,
    )
    .unwrap()
    .spec;
    let analysis = analyse_spec(&spec).unwrap();
    let options = brightfield_engine::LoadOptions {
        extensions: brightfield_engine::Extensions::BuiltIn,
        ..brightfield_engine::LoadOptions::default()
    };
    let mut session = Engine::new()
        .load_spec_with(spec, analysis, None, &options)
        .expect("the page loads")
        .session;
    let refused = session
        .execute_mark(0)
        .expect_err("no extension")
        .to_string();
    assert!(refused.contains("datasketches"), "{refused}");
    assert_eq!(rows(&session.execute_mark(1).unwrap()), 6);
}

/// Counts from a cube and counts from the table agree while a computed channel
/// is what the bars are grouped by.
#[test]
fn a_brushed_count_over_a_computed_category_is_right() {
    let mut session = session(
        "
params:
  sel: { select: crossfilter }
hconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: v
        y: v
  - plot:
      - mark: barY
        data: { from: t, filterBy: $sel }
        x: { sql: 'upper(kind)' }
        y: { count: }
",
    );
    for (lo, counts) in [(4.0, vec![1.0, 2.0]), (2.0, vec![1.0, 2.0, 2.0])] {
        let drawn = session.propagate_selection("sel", plot("root/hconcat[0]"), at_least("v", lo));
        let (_, batches) = drawn.into_iter().next().expect("the bars are asked again");
        assert_eq!(
            numbers(&batches.expect("the bars draw"), "__bf_ch_y"),
            counts
        );
    }
}

/// The two intervals Mosaic documents and its code passes to DuckDB as units
/// of time, which DuckDB refuses, so there is no SQL of Mosaic's to compare
/// with. `date` picks the unit, as no interval over a date does; `number` cuts
/// the milliseconds, here into 500,000,000s.
#[test]
fn a_date_is_binned_as_a_date_or_as_a_number() {
    let lows = |interval: &str| {
        let mut session = session(&format!(
            "
plot:
  - mark: dot
    data: {{ from: t }}
    x: {{ bin: {{ sql: 'CAST(day AS DATE)' }}{interval} }}
    y: v
"
        ));
        session.execute_mark(0).expect("the dots draw")
    };
    assert_eq!(
        texts(&lows(", interval: date"), "__bf_ch_x"),
        texts(&lows(""), "__bf_ch_x")
    );
    assert_eq!(
        numbers(&lows(", interval: number"), "__bf_ch_x"),
        [
            1_704_500_000_000.0,
            1_705_500_000_000.0,
            1_707_500_000_000.0,
            1_708_000_000_000.0,
            1_710_000_000_000.0,
            1_710_500_000_000.0,
        ]
    );
}

/// Over a number, `interval: number` is the bin with no interval. Mosaic hands
/// DuckDB `number` as a unit of time here, which it refuses, so the rows are
/// held to the plain bin, which is compared with Mosaic's.
#[test]
fn a_number_binned_as_a_number_is_the_plain_bin() {
    let lows = |interval: &str| {
        let mut session = session(&format!(
            "
plot:
  - mark: dot
    data: {{ from: t }}
    x: {{ bin: v, steps: 3{interval} }}
    y: v
"
        ));
        numbers(
            &session.execute_mark(0).expect("the dots draw"),
            "__bf_ch_x",
        )
    };
    assert_eq!(lows(", interval: number"), lows(""));
    assert_eq!(lows(""), [0.0, 2.0, 2.0, 4.0, 4.0, 6.0]);
}

/// A raster groups its rows into cells, and has a value of each cell on its
/// fill: here the kind of the largest `v`, in two cells of three rows.
#[test]
fn a_raster_measures_each_of_its_cells() {
    let cells = |fill: &str| {
        let mut session = session(&format!(
            "
plot:
  - mark: raster
    data: {{ from: t }}
    x: v
    y: {{ sql: v * 2 }}
    bins: 2
    fill: {fill}
"
        ));
        session.execute_mark(0).expect("the raster draws")
    };
    let kinds = cells("{ argmax: [kind, v] }");
    assert_eq!(texts(&kinds, "__bf_ch_fill"), ["b", "c"]);
    assert_eq!(numbers(&kinds, "__bf_count"), [3.0, 3.0]);
    assert_eq!(numbers(&cells("{ median: v }"), "__bf_ch_fill"), [2.0, 5.0]);
    assert_eq!(numbers(&cells("{ count: kind }"), "__bf_count"), [3.0, 3.0]);
}

/// A running total over grouped months: the window repeats the month's own
/// expression, which binds only against a group key written in place. The
/// totals are 3, 7 and 11, so the running ones are 3, 10 and 21.
#[test]
fn a_window_runs_over_grouped_rows() {
    let mut session = session(
        "
plot:
  - mark: dot
    data: { from: t }
    x: { sql: 'month(day::DATE)' }
    y: { sql: 'sum(sum(v)) OVER (ORDER BY month(day::DATE))' }
",
    );
    let drawn = session.execute_mark(0).expect("the running total draws");
    assert_eq!(numbers(&drawn, "__bf_ch_x"), [1.0, 2.0, 3.0]);
    assert_eq!(numbers(&drawn, "__bf_ch_y"), [3.0, 10.0, 21.0]);
}

/// A label worked out over the groups comes back under the name the renderer
/// reads it by, with a calculated channel beside it or without.
#[test]
fn a_label_over_groups_keeps_its_name_beside_a_calculation() {
    let labels = |more: &str| {
        let mut session = session(&format!(
            "
plot:
  - mark: text
    data: {{ from: t }}
    x: kind
    y: {{ sum: v }}
    text: {{ max: v }}
{more}"
        ));
        let drawn = session.execute_mark(0).expect("the labels draw");
        numbers(&drawn, "__bf_label")
    };
    assert_eq!(labels(""), [2.0, 4.0, 6.0]);
    assert_eq!(labels("    rotate: { median: v }\n"), [2.0, 4.0, 6.0]);
}

/// A histogram keeps its bins when another channel measures them too. Its
/// edges are the ones it has alone.
#[test]
fn a_histogram_keeps_its_bins_beside_another_measure() {
    let drawn = |more: &str| {
        let mut session = session(&format!(
            "
plot:
  - mark: rectY
    data: {{ from: t }}
    x: {{ bin: v, steps: 3 }}
    y: {{ count: }}
{more}"
        ));
        session.execute_mark(0).expect("the histogram draws")
    };
    let plain = drawn("");
    for more in [
        "    opacity: { avg: v }\n",
        "    opacity: { sql: 'max(v) / 6' }\n",
    ] {
        let measured = drawn(more);
        for edge in ["v", "__bf_bin_x2"] {
            assert_eq!(numbers(&measured, edge), numbers(&plain, edge), "{more}");
        }
        assert_eq!(rows(&measured), rows(&plain), "{more}");
    }
    assert!(rows(&plain) > 1, "one bin would not show a lost key");
}

/// A shape's name is not a column, so a grouped mark that writes one draws.
#[test]
fn a_shapes_name_is_not_a_group() {
    let mut session = session(
        "
plot:
  - mark: dot
    data: { from: t }
    x: kind
    y: { median: v }
    symbol: star
",
    );
    let drawn = session.execute_mark(0).expect("the dots draw");
    assert_eq!(numbers(&drawn, "__bf_ch_y"), [1.5, 3.5, 5.5]);
}

/// Rows with a missing and a non-positive value, and dates with a missing one.
const GAPS: &str = "
data:
  g:
    query: >-
      SELECT v, w, d::DATE AS d FROM (VALUES
      (1, 1, '2024-01-10'), (10, 2, '2024-02-10'), (100, 3, '2024-03-10'),
      (NULL, 4, NULL), (NULL, 5, NULL), (-5, 6, '2024-03-11')) AS rows(v, w, d)
";

fn over_gaps(plot: &str) -> Vec<RecordBatch> {
    let spec = parse_spec(&format!("{GAPS}{plot}"), Format::Yaml)
        .expect("the spec parses")
        .spec;
    let analysis = analyse_spec(&spec).expect("the spec is analysed");
    let mut session = Engine::new()
        .load_spec(spec, analysis, None)
        .expect("the spec loads")
        .session;
    session.execute_mark(0).expect("the histogram draws")
}

/// A row with no place on a histogram's axis is left out of its bins, whether
/// or not another channel measures them, so it cannot stretch the count axis.
#[test]
fn a_histogram_leaves_out_the_rows_its_axis_has_no_place_for() {
    let bars = |more: &str, scale: &str| {
        let drawn = over_gaps(&format!(
            "plot:\n  - mark: rectY\n    data: {{ from: g }}\n    x: {{ bin: v }}\n    \
             y: {{ count: }}\n{more}{scale}"
        ));
        (rows(&drawn), numbers(&drawn, "__bf_count"))
    };
    let measured = "    opacity: { avg: w }\n";
    for scale in ["", "xScale: log\n"] {
        let plain = bars("", scale);
        assert_eq!(bars(measured, scale), plain, "{scale}");
        let held: f64 = plain.1.iter().sum();
        assert_eq!(held, if scale.is_empty() { 4.0 } else { 3.0 }, "{scale}");
    }
    let dates = over_gaps(
        "plot:\n  - mark: rectY\n    data: { from: g }\n    x: { bin: d }\n    \
         y: { count: }\n",
    );
    assert_eq!(numbers(&dates, "__bf_count").iter().sum::<f64>(), 4.0);
}

/// Bins are cut in even steps of the space the axis is drawn in: the logarithm
/// to a log axis's own base, the transform with a symlog axis's own constant,
/// and the power a pow axis raises to.
#[test]
fn a_histograms_bins_follow_the_base_constant_and_exponent_of_its_axis() {
    let edges = |scale: &str| {
        let drawn = over_gaps(&format!(
            "plot:\n  - mark: rectY\n    data: {{ from: g }}\n    \
             x: {{ bin: v }}\n    y: {{ count: }}\n{scale}"
        ));
        numbers(&drawn, "__bf_bin_x2")
    };
    // A bin step is 1, 2 or 5 of a power of ten, so here each edge is a whole
    // number of tenths.
    let near = |edges: Vec<f64>, to: fn(f64) -> f64, what: &str| {
        assert!(!edges.is_empty(), "{what}");
        for edge in &edges {
            let steps = to(*edge) * 10.0;
            assert!(
                (steps - steps.round()).abs() < 1e-6,
                "{what}: {edges:?} is at {steps}"
            );
        }
    };
    near(edges("xScale: log\nxBase: 3\n"), |v| v.log(3.0), "base 3");
    near(
        edges("xScale: symlog\nxConstant: 20\n"),
        |v| v.signum() * (v.abs() / 20.0).ln_1p(),
        "constant 20",
    );
    near(
        edges("xScale: pow\nxExponent: 0.5\n"),
        |v| v.signum() * v.abs().sqrt(),
        "exponent 0.5",
    );
}

/// A histogram split by a bin of another column stacks its segments: each
/// bin's topmost ends at the count of the whole bin.
#[test]
fn a_histogram_is_stacked_by_a_bin_of_another_column() {
    let mut session = session(
        "
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: v, steps: 1 }
    y: { count: }
    fill: { bin: { sql: 'v % 2' }, step: 1 }
",
    );
    let drawn = session.execute_mark(0).expect("the stack draws");
    let tops = numbers(&drawn, "__bf_stack_y2");
    assert!(rows(&drawn) > 1, "one segment is no stack");
    assert_eq!(tops.last(), Some(&max_bin(&drawn)));
}

/// A histogram split by any channel stacks its segments, however many channels
/// split it, and the pointer reads the segment it is over.
#[test]
fn a_histogram_split_by_any_channel_is_stacked() {
    for split in [
        "stroke: kind",
        "z: kind",
        "stroke: { sql: 'upper(kind)' }",
        "opacity: v",
        "fill: { sql: 'v % 2' }\n    stroke: kind",
        "fill: { avg: v }\n    stroke: kind",
        "fill: kind\n    fx: kind\n    stroke: v",
    ] {
        for offset in ["", "stackOffset: normalize\n"] {
            let mut session = session(&format!(
                "
plot:
  - mark: rectY
    data: {{ from: t }}
    x: {{ bin: v, step: 10 }}
    y: {{ count: }}
    {split}
{offset}"
            ));
            let drawn = session
                .execute_mark(0)
                .unwrap_or_else(|e| panic!("{split}: {e}"));
            assert!(rows(&drawn) > 1, "{split}: one segment is no stack");
            let (low, high) = (
                numbers(&drawn, "__bf_stack_y1"),
                numbers(&drawn, "__bf_stack_y2"),
            );
            let panels = if split.contains("fx") { 3.0 } else { 1.0 };
            let top = match offset {
                "" => 6.0 / panels,
                _ => 1.0,
            };
            assert_eq!(low.first(), Some(&0.0), "{split} {offset}");
            assert_eq!(high.last(), Some(&top), "{split} {offset}");
            // No two segments overlap: together they are as long as the stacks.
            let length = high.iter().sum::<f64>() - low.iter().sum::<f64>();
            assert!((length - top * panels).abs() < 1e-9, "{split} {offset}");
        }
    }
    let mut session = session(
        "
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: v, step: 10 }
    y: { count: }
    stroke: kind
",
    );
    let probe = BinProbe {
        bin_at: 3.0,
        value_at: 5.5,
    };
    let read = session.bin_at(0, &probe).expect("the read runs");
    let read = read.expect("a segment is there");
    assert_eq!(read.count, 2);
    assert_eq!(read.group, Some(("kind".to_string(), "c".to_string())));
}

/// Segments below zero stack downwards from the baseline, and a share of a
/// stack that holds both is of its whole length.
#[test]
fn segments_below_zero_are_stacked_apart() {
    for (offset, sums, edges) in [
        // `a` sums to 3, `b` to -7 and `c` to 11.
        (
            "",
            "v",
            [("a", 0.0, 3.0), ("b", 0.0, -7.0), ("c", 3.0, 14.0)],
        ),
        (
            "stackOffset: normalize\n",
            "v",
            [("a", 7.0, 10.0), ("b", 7.0, 0.0), ("c", 10.0, 21.0)]
                .map(|(k, lo, hi)| (k, lo / 21.0, hi / 21.0)),
        ),
        (
            "stackOffset: normalize\n",
            "v * 0",
            [("a", 0.0, 0.0), ("b", 0.0, 0.0), ("c", 0.0, 0.0)],
        ),
    ] {
        let mut session = session(&format!(
            "
plot:
  - mark: rectY
    data: {{ from: t }}
    x: {{ bin: v, step: 10 }}
    y: {{ sum: {{ sql: \"CASE WHEN kind = 'b' THEN -({sums}) ELSE {sums} END\" }} }}
    fill: kind
{offset}"
        ));
        let drawn = session.execute_mark(0).expect("the stack draws");
        let batch = &drawn[0];
        let value = |name: &str, row: usize| {
            let held = cast(batch.column_by_name(name).expect(name), &DataType::Float64).unwrap();
            held.as_any()
                .downcast_ref::<Float64Array>()
                .unwrap()
                .value(row)
        };
        let kinds = cast(batch.column_by_name("kind").unwrap(), &DataType::Utf8).unwrap();
        let kinds = kinds.as_any().downcast_ref::<StringArray>().unwrap();
        assert_eq!(batch.num_rows(), 3);
        for row in 0..3 {
            let (_, lo, hi) = edges.iter().find(|e| e.0 == kinds.value(row)).unwrap();
            let read = (value("__bf_stack_y1", row), value("__bf_stack_y2", row));
            assert!(
                (read.0 - lo).abs() < 1e-9 && (read.1 - hi).abs() < 1e-9,
                "{offset}{}: {read:?}",
                kinds.value(row)
            );
        }
    }
}

/// The most rows any one bin of `drawn` holds, over all its segments.
fn max_bin(drawn: &[RecordBatch]) -> f64 {
    let mut held = std::collections::BTreeMap::new();
    for batch in drawn {
        let batch = std::slice::from_ref(batch);
        for row in 0..rows(batch) {
            let one = [batch[0].slice(row, 1)];
            let low = numbers(&one, "__bf_ch_x")[0].to_bits();
            let count = numbers(&one, "__bf_ch_y")[0];
            *held.entry(low).or_insert(0.0) += count;
        }
    }
    held.into_values().fold(0.0, f64::max)
}

/// One plot may hold a clause in two selections that a third includes. The
/// third holds both, and taking one away leaves the other.
#[test]
fn a_selection_keeps_each_clause_one_plot_gives_the_selections_it_includes() {
    let mut session = session(
        "
params:
  one: { select: intersect }
  two: { select: intersect }
  all: { select: intersect, include: [$one, $two] }
hconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: v
        y: v
  - plot:
      - mark: dot
        data: { from: t, filterBy: $all }
        x: v
        y: v
",
    );
    let source = || plot("root/hconcat[0]");
    let at_most = |hi: f64| Predicate::Interval {
        column: "v".to_string(),
        lo: ScalarValue::Float(-1e9),
        hi: ScalarValue::Float(hi),
        meta: None,
    };
    session.propagate_selection("one", source(), at_least("v", 3.0));
    session.propagate_selection("two", source(), at_most(5.0));
    let drawn = |session: &mut Session| numbers(&session.execute_mark(1).unwrap(), "v");
    assert_eq!(drawn(&mut session), [3.0, 4.0, 5.0]);
    let given = session.selection_contributions().to_vec();
    session.clear_selection("one", source());
    assert_eq!(drawn(&mut session), [1.0, 2.0, 3.0, 4.0, 5.0]);

    // Given again in the order they came, the clauses are what they were.
    session.clear_selection("two", source());
    for (name, contributor, predicate) in given {
        session.set_selection_state(&name, contributor, predicate);
    }
    assert_eq!(drawn(&mut session), [3.0, 4.0, 5.0]);
}

/// A session that may fetch nothing fetches no extension for a transform
/// either: one closed to the network, one confined to a folder, and one that
/// loads extensions unsigned.
#[test]
#[cfg_attr(
    feature = "managed-duckdb",
    ignore = "the managed library installs nothing in any session"
)]
fn a_session_closed_to_the_network_installs_nothing_for_a_transform() {
    let folder = tempfile::tempdir().expect("a folder");
    let closed = [
        LoadOptions {
            network: NetworkPolicy::Disabled,
            ..LoadOptions::default()
        },
        LoadOptions {
            confined_to: Some(vec![folder.path().to_path_buf()]),
            ..LoadOptions::default()
        },
        LoadOptions {
            type_source: Some(TypeSourceSpec::Other(std::sync::Arc::new(Unsigned))),
            ..LoadOptions::default()
        },
    ];
    for (at, options) in closed.into_iter().enumerate() {
        let extensions = folder.path().join(at.to_string());
        std::fs::create_dir(&extensions).expect("a folder for extensions");
        let options = LoadOptions {
            extension_directory: Some(extensions.clone()),
            ..options
        };
        let spec = parse_spec(
            &format!(
                "{ROWS}plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: {{ count: }}\n    \
                 y: {{ hllEstimate: {{ hllSketch: v }} }}\n"
            ),
            Format::Yaml,
        )
        .expect("the spec parses")
        .spec;
        let analysis = analyse_spec(&spec).expect("the spec is analysed");
        let mut session = Engine::new()
            .load_spec_with(spec, analysis, None, &options)
            .expect("the page loads without the mark")
            .session;
        assert!(session.execute_mark(0).is_err(), "case {at} drew a sketch");
        let left = std::fs::read_dir(&extensions).unwrap().count();
        assert_eq!(left, 0, "case {at} installed an extension");
    }
}

/// A type source that would load an unsigned extension, and opens none.
struct Unsigned;

impl OpenTypeSource for Unsigned {
    fn open(&self, _conn: &duckdb::Connection) -> Result<Box<dyn TypeSource>, String> {
        Err("it has none".to_string())
    }
    fn needs_unsigned_extensions(&self) -> bool {
        true
    }
}

/// A map that takes its shapes by a key, or reads them from a spatial file,
/// still does with another channel calculated.
#[test]
fn a_map_keeps_its_shapes_beside_a_calculated_channel() {
    let mut keyed = session(
        "  shapes:
    - { geom: '{\"type\":\"Point\",\"coordinates\":[0,0]}', id: a, name: Alpha }
    - { geom: '{\"type\":\"Point\",\"coordinates\":[1,1]}', id: b, name: Beta }
plot:
  - mark: geo
    data: { from: t }
    fill: { sum: v }
    opacity: { sql: 'v / 10' }
",
    );
    keyed.set_geometry_keys(IndexMap::from([(
        "t".to_string(),
        GeometryKey {
            key: "kind".to_string(),
            shapes: "shapes".to_string(),
            shapes_key: "id".to_string(),
        },
    )]));
    let drawn = keyed.execute_mark(0).expect("the map draws");
    assert_eq!(texts(&drawn, "name"), ["Alpha", "Beta"]);

    let spec = parse_spec(
        "
data:
  shapes: { type: spatial, file: shapes.geojson }
plot:
  - mark: geo
    data: { from: shapes }
    fill: { sql: 'upper(name)' }
",
        Format::Yaml,
    )
    .expect("the spec parses")
    .spec;
    let written = emit_query(&spec, 0, None, None).expect("the map lowers");
    assert!(written.sql.contains("ST_AsGeoJSON"), "{}", written.sql);
}

/// A measure written as a sum of parts is taken away whole when a stack's
/// lower edges are worked out, so the lowest segment starts at zero.
#[test]
fn a_stack_of_a_measure_in_parts_starts_at_zero() {
    let mut session = session(
        "
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: v, steps: 1 }
    y: { sql: 'sum(v) + count(*)' }
    fill: kind
",
    );
    let drawn = session.execute_mark(0).expect("the stack draws");
    assert!(rows(&drawn) > 1, "one segment is no stack");
    assert_eq!(numbers(&drawn, "__bf_stack_y1").first(), Some(&0.0));
    let lengths = numbers(&drawn, "__bf_stack_y2").iter().sum::<f64>()
        - numbers(&drawn, "__bf_stack_y1").iter().sum::<f64>();
    assert_eq!(lengths, numbers(&drawn, "__bf_ch_y").iter().sum::<f64>());
}

/// Two tables of days a param chooses between, under `plot`.
fn days(plot: &str) -> Session {
    let spec = parse_spec(
        &format!(
            "
params:
  chosen: early
data:
  early:
    query: SELECT CAST(DATE '2024-01-01' + INTERVAL (i) DAY AS DATE) AS d, i AS v FROM range(60) r(i)
  late:
    query: SELECT CAST(DATE '2025-01-01' + INTERVAL (i) DAY AS DATE) AS d, i AS v FROM range(90) r(i)
plot:
{plot}"
        ),
        Format::Yaml,
    )
    .expect("parses")
    .spec;
    let analysis = analyse_spec(&spec).expect("analyses");
    Engine::new()
        .load_spec(spec, analysis, None)
        .expect("loads")
        .session
}

/// DuckDB cannot divide one span of time by another, so a grid over a
/// calculated date has to be cut as one over a column of dates is.
#[test]
fn a_grid_over_calculated_dates_is_cut_in_time() {
    for (x, fill) in [
        ("{ sql: \"d + INTERVAL 1 DAY\" }", "{ avg: v }"),
        ("{ dateMonth: d }", "{ count: }"),
        ("{ bin: d, interval: day }", "{ count: }"),
        ("{ bin: d, interval: date }", "{ count: }"),
    ] {
        let drawn = days(&format!(
            "  - {{ mark: raster, data: {{ from: $chosen }}, x: {x}, y: v, fill: {fill} }}\n"
        ))
        .execute_mark(0)
        .unwrap_or_else(|e| panic!("{x}: {e}"));
        let field = drawn[0].schema().field_with_name("__bf_ch_x").cloned();
        assert!(
            matches!(field.expect(x).data_type(), DataType::Timestamp(..)),
            "{x} loses its time axis"
        );
    }
    // The date is a column here, and another channel is calculated beside it.
    let drawn = days("  - { mark: raster, data: { from: early }, x: d, y: { sql: v * 2 } }\n")
        .execute_mark(0)
        .expect("a plain date beside a calculated value");
    assert!(matches!(
        drawn[0].column_by_name("d").expect("d").data_type(),
        DataType::Timestamp(..)
    ));
}

/// 11 to 20 January 2024 in microseconds: ten of the early days.
const TEN_DAYS: (f64, f64) = (1_704_931_200_000_000.0, 1_705_708_800_000_000.0);

/// A pan or a zoom reads the rows again over the range in view, whether the
/// axis is drawn as time or in the milliseconds of a numeric bin.
#[test]
fn a_pan_over_dates_reads_the_days_in_view() {
    let (lo, hi) = TEN_DAYS;
    for (x, column, time) in [
        ("{ bin: d }", "d", true),
        ("{ bin: d, interval: day }", "__bf_ch_x", true),
        ("{ bin: d, interval: number }", "__bf_ch_x", false),
    ] {
        let mut session = days(&format!(
            "  - {{ mark: rectY, data: {{ from: $chosen }}, x: {x}, y: {{ count: }} }}\n"
        ));
        let units = if time { 1.0 } else { 1000.0 };
        let mut to = |lo: f64, hi: f64| {
            let x = Some(AxisExtent::new(column, lo / units, hi / units));
            session.navigate("root", NavigationExtent { x, y: None })
        };
        // Past the last day and back again: the axis holds dates throughout.
        let past = to(2.0 * hi, 3.0 * hi).remove(0).1;
        assert_eq!(rows(&past.expect("no days")), 0, "{x}");
        let drawn = to(lo, hi);
        assert_eq!(drawn.len(), 1, "{x}");
        for (_, result) in drawn {
            let bars = result.unwrap_or_else(|e| panic!("{x}: {e}"));
            let count = ["__bf_count", "__bf_ch_y"]
                .into_iter()
                .find(|name| bars[0].column_by_name(name).is_some())
                .expect("a count");
            let counted: f64 = numbers(&bars, count).iter().sum();
            assert_eq!(counted, 10.0, "{x}");
        }
    }
}

/// A running total over grouped days keeps its values as the reader pans, and
/// the page says the mark is of all the days. A plain total beside it is worked
/// out again over the days in view.
#[test]
fn a_pan_leaves_a_running_total_as_it_was() {
    let (lo, hi) = TEN_DAYS;
    let drawn = |y: &str| {
        let mut session = days(&format!(
            "  - {{ mark: lineY, data: {{ from: $chosen }}, x: d, y: {y} }}\n"
        ));
        let whole = numbers(&session.execute_mark(0).expect("the line"), "__bf_ch_y");
        let extent = NavigationExtent {
            x: Some(AxisExtent::new("d", lo, hi)),
            y: None,
        };
        let (_, panned) = session.navigate("root", extent).remove(0);
        let panned = numbers(&panned.expect("the panned line"), "__bf_ch_y");
        (whole, panned, session.declined_navigation("root").len())
    };
    let (whole, panned, declined) = drawn("{ sum: { sum: v }, orderby: d }");
    assert_eq!(whole.last(), Some(&1770.0));
    assert_eq!((panned, declined), (whole, 1));
    let (whole, panned, declined) = drawn("{ median: v }");
    assert_eq!((whole.len(), panned.len(), declined), (60, 10, 0));
}

/// A brush over dates binned as numbers compares the numbers, so the chart it
/// filters keeps the days under it.
#[test]
fn a_brush_over_dates_binned_as_numbers_keeps_the_days_under_it() {
    let (lo, hi) = TEN_DAYS;
    let spec = parse_spec(
        "
params:
  sel: { select: crossfilter }
data:
  t:
    query: SELECT CAST(DATE '2024-01-01' + INTERVAL (i) DAY AS DATE) AS d, i AS v FROM range(60) r(i)
hconcat:
  - plot:
      - { mark: rectY, data: { from: t }, x: { bin: d, interval: number }, y: { count: } }
      - { select: intervalX, as: $sel }
  - plot:
      - { mark: dot, data: { from: t, filterBy: $sel }, x: v, y: v }
",
        Format::Yaml,
    )
    .expect("parses")
    .spec;
    let analysis = analyse_spec(&spec).expect("analyses");
    let mut session = Engine::new()
        .load_spec(spec, analysis, None)
        .expect("loads")
        .session;
    let swept = session.brushable_bindings()[0].channels.x.clone();
    let clause = Predicate::Interval {
        column: swept.expect("a brush").clause(|name| format!("\"{name}\"")),
        lo: ScalarValue::Float(lo / 1000.0),
        hi: ScalarValue::Float(hi / 1000.0),
        meta: None,
    };
    session.propagate_selection("sel", plot("root/hconcat[0]"), clause);
    let kept = numbers(&session.execute_mark(1).expect("the dots"), "v");
    assert_eq!(kept, (10..20).map(f64::from).collect::<Vec<_>>());
}

/// A raster coloured by a measure of the column on one of its axes returns the
/// measure apart from the centre of the cell, under the name its fill reads.
#[test]
fn a_raster_measures_the_column_on_its_own_axis() {
    let mut session = session(
        "
plot:
  - { mark: raster, data: { from: t }, x: v, y: v, bins: 2, fill: { max: v } }
",
    );
    let drawn = session.execute_mark(0).expect("the raster draws");
    // `v` runs from 1 to 6, so its two cells centre on 2.25 and 4.75.
    assert_eq!(numbers(&drawn, "v").first(), Some(&2.25));
    assert_eq!(numbers(&drawn, "__bf_ch_fill"), [3.0, 6.0]);
}

/// A histogram of dates over the table a param names is cut by the dates of
/// that table, and reads its bars back from it.
#[test]
fn a_histogram_of_dates_follows_the_table_a_param_names() {
    let mut session = days(
        "  - mark: rectY
    data: { from: $chosen }
    x: { bin: d }
    y: { count: }
",
    );
    let first = |drawn: &[RecordBatch]| texts(drawn, "d").into_iter().min().expect("a bar");
    let early = first(&session.execute_mark(0).expect("the early days"));
    assert!(early.starts_with("2024-01-01"), "{early}");
    session.set_param_state(
        "chosen",
        brightfield_spec::ast::SpecValue::String("late".to_string()),
    );
    let late = first(&session.execute_mark(0).expect("the late days"));
    assert!(late.starts_with("2025-01-01"), "{late}");
}

/// A stack split into panels by a bin, or by an expression beside a window, is
/// stacked within each panel: the segments of a bar add up to its topmost end.
#[test]
fn a_stack_split_by_a_calculated_column_is_stacked_in_each_panel() {
    for (facet, more) in [
        ("{ bin: v, steps: 2 }", ""),
        ("{ sql: 'v % 2' }", ""),
        (
            "{ sql: 'v % 2' }",
            "    opacity: { sum: { sum: v }, orderby: kind }\n",
        ),
    ] {
        for offset in ["", "stackOffset: normalize\n"] {
            let mut session = session(&format!(
                "
plot:
  - mark: rectY
    data: {{ from: t }}
    x: {{ bin: v, step: 10 }}
    y: {{ count: }}
    fill: kind
    fx: {facet}
{more}{offset}"
            ));
            let drawn = session
                .execute_mark(0)
                .unwrap_or_else(|e| panic!("{facet} {more} {offset}: {e}"));
            let mut bars = std::collections::BTreeMap::new();
            for batch in &drawn {
                let column = |name: &str| texts(std::slice::from_ref(batch), name);
                assert!(!column("__bf_ch_fx").is_empty(), "{facet}");
                let value = |name: &str, row: usize| {
                    let held = cast(batch.column_by_name(name).expect(name), &DataType::Float64)
                        .expect("a number");
                    held.as_any()
                        .downcast_ref::<Float64Array>()
                        .unwrap()
                        .value(row)
                };
                for row in 0..batch.num_rows() {
                    // One bin across, so a panel is a bar.
                    let bar = value("__bf_ch_fx", row).to_bits();
                    let (low, high) = (value("__bf_stack_y1", row), value("__bf_stack_y2", row));
                    let held = bars.entry(bar).or_insert((f64::MAX, 0.0_f64, 0.0_f64));
                    *held = (held.0.min(low), held.1.max(high), held.2 + high - low);
                }
            }
            assert!(bars.len() > 1, "{facet}: one bar is no split");
            for (bottom, top, length) in bars.into_values() {
                assert_eq!(bottom, 0.0, "{facet} {offset}");
                assert!((top - length).abs() < 1e-9, "{facet} {offset}");
            }
        }
    }
}

/// An expression may name its table as `source`, in a plain histogram and in
/// the clause a highlight dims rows by.
#[test]
fn an_expression_may_name_its_table_in_a_histogram_and_a_highlight() {
    let mut session = session(
        "
params:
  sel: { select: intersect }
hconcat:
  - plot:
      - mark: rectY
        data: { from: t }
        x: { bin: { sql: 'source.v * 2' } }
        y: { count: }
  - plot:
      - mark: dot
        data: { from: t }
        x: { sql: 'source.v * 2' }
        y: v
      - select: highlight
        by: $sel
",
    );
    let bars = session.execute_mark(0).expect("the histogram draws");
    assert_eq!(numbers(&bars, "__bf_count").iter().sum::<f64>(), 6.0);

    let clause = Predicate::Expr("(source.v * 2) >= 8".to_string());
    session.propagate_selection("sel", plot("root/hconcat[1]"), clause);
    let dots = session.execute_mark(1).expect("the highlight draws");
    assert_eq!(rows(&dots), 6);
    assert_eq!(
        texts(&dots, "__bf_selected"),
        ["false", "false", "false", "true", "true", "true"]
    );
}

/// `offset` moves the low edge of a date bin whose width is worked out from
/// the data by that many bins.
#[test]
fn an_offset_moves_the_low_edge_of_a_date_bin() {
    let lows = |offset: &str| {
        let mut session = session(&format!(
            "
plot:
  - mark: rectY
    data: {{ from: t }}
    x: {{ bin: {{ sql: 'CAST(day AS TIMESTAMP)' }}, offset: {offset} }}
    y: {{ count: }}
"
        ));
        let drawn = session.execute_mark(0).expect("the dates draw");
        numbers(&drawn, "__bf_ch_x")
    };
    let (still, half) = (lows("0"), lows("0.5"));
    assert_eq!(still.len(), half.len());
    assert!(still.iter().zip(&half).all(|(a, b)| a < b));
}

/// A map whose outline is written `geojson:` over a spatial source writes it
/// once, and reads it ahead of the source's own `geom`.
#[test]
fn an_outline_written_as_geojson_is_written_once() {
    let sql = |geometry: &str| {
        let spec = parse_spec(
            &format!(
                "
data:
  land: {{ type: spatial, file: land.json, layer: land }}
plot:
  - mark: geo
    data: {{ from: land }}
    geometry: {geometry}
"
            ),
            Format::Yaml,
        )
        .expect("the spec parses")
        .spec;
        let written = emit_query(&spec, 0, None, None).expect("the map lowers");
        written.sql.to_lowercase()
    };
    for geometry in ["{ geojson: geom }", "{ sql: 'ST_AsGeoJSON(geom)' }"] {
        let sql = sql(geometry);
        assert_eq!(sql.matches("st_asgeojson").count(), 1, "{sql}");
        assert!(
            sql.starts_with("select \"__bf_ch_geometry\" as \"geom\""),
            "{sql}"
        );
    }
    let centre = sql("{ centroid: geom }");
    assert!(
        centre.starts_with("select st_asgeojson(\"__bf_ch_geometry\") as \"geom\""),
        "{centre}"
    );
}

/// A plain histogram over an expression needs the extension its functions come
/// from, as a dot over the same expression does.
#[test]
#[cfg_attr(
    feature = "managed-duckdb",
    ignore = "the managed library names the edition and not a folder"
)]
fn a_histogram_of_an_expression_names_the_extension_it_needs() {
    let extensions = tempfile::tempdir().expect("a folder for extensions");
    let spec = parse_spec(
        &format!(
            "{ROWS}plot:\n  - mark: rectY\n    data: {{ from: t }}\n    \
             x: {{ bin: {{ sql: 'datasketch_hll_estimate(v)' }} }}\n    y: {{ count: }}\n"
        ),
        Format::Yaml,
    )
    .expect("the spec parses")
    .spec;
    let analysis = analyse_spec(&spec).expect("the spec is analysed");
    let options = LoadOptions {
        network: NetworkPolicy::Disabled,
        extension_directory: Some(extensions.path().to_path_buf()),
        ..LoadOptions::default()
    };
    let mut session = Engine::new()
        .load_spec_with(spec, analysis, None, &options)
        .expect("the page loads")
        .session;
    let refused = session.execute_mark(0).expect_err("no sketch is to be had");
    assert!(
        matches!(
            &refused,
            brightfield_engine::error::EngineError::TransformUnavailable { extension, .. }
                if extension == "datasketches"
        ),
        "{refused}"
    );
}

/// A param written `{ date: }` is an instant in an expression, whether it names
/// a day or a time.
#[test]
fn a_date_param_is_an_instant_in_an_expression() {
    for (param, matched) in [("2024-01-10", 1.0), ("2024-01-10T00:00:00", 1.0)] {
        let mut session = session(&format!(
            "
params:
  point: {{ date: '{param}' }}
plot:
  - mark: dot
    data: {{ from: t }}
    x: v
    y: {{ sql: 'CAST(day::TIMESTAMP = $point AS INTEGER)' }}
"
        ));
        let drawn = session.execute_mark(0).expect("the dots draw");
        assert_eq!(numbers(&drawn, "__bf_ch_y").iter().sum::<f64>(), matched);
    }
}

/// A kind of mark nothing draws is refused by name when its channels are
/// computed, as it is when they are columns.
#[test]
fn a_mark_nothing_draws_is_refused_by_name() {
    let mut session = session(
        "
plot:
  - mark: rule
    data: { from: t }
    x: { sql: 'v * 2' }
    y: { count: }
",
    );
    let refused = session.execute_mark(0).expect_err("nothing draws a rule");
    assert!(refused.to_string().contains("rule"), "{refused}");
}

/// A grid of pixels over an expression is cut over the expression's values, and
/// a brush along it moves the ends of the grid, as one along a column does.
#[test]
fn a_brush_over_an_expression_moves_the_ends_of_a_pixel_grid() {
    for mark in ["denseLine", "rasterTile"] {
        for x in ["v", "{ sql: 'v * 10' }"] {
            let yaml = format!(
                "
params:
  sel: {{ select: intersect }}
hconcat:
  - plot:
      - mark: dot
        data: {{ from: t }}
        x: {x}
        y: v
      - select: intervalX
        as: $sel
  - plot:
      - mark: {mark}
        data: {{ from: t, filterBy: $sel }}
        x: {x}
        y: {{ sql: 'v + 1' }}
"
            );
            let spec = parse_spec(&format!("{ROWS}{yaml}"), Format::Yaml)
                .unwrap()
                .spec;
            let swept = build_brushable_bindings(&spec)[0]
                .channels
                .x
                .clone()
                .expect("the axis can be brushed");
            let mut session = session(&yaml);
            let ends = |session: &mut Session| {
                let cells = session.execute_mark(1).expect("the grid is read");
                ["x0", "x1", "y0", "y1"].map(|end| numbers(&cells, &format!("__bf_grid_{end}"))[0])
            };
            let scale = if x == "v" { 1.0 } else { 10.0 };
            assert_eq!(
                ends(&mut session),
                [scale, 6.0 * scale, 2.0, 7.0],
                "{mark} over {x}"
            );
            let clause = Predicate::Interval {
                column: swept.clause(str::to_string),
                lo: ScalarValue::Float(2.5 * scale),
                hi: ScalarValue::Float(4.5 * scale),
                meta: None,
            };
            session.propagate_selection("sel", plot("root/hconcat[0]"), clause);
            assert_eq!(
                ends(&mut session),
                [2.5 * scale, 4.5 * scale, 2.0, 7.0],
                "{mark} over {x}, brushed"
            );
        }
    }
}

/// A brush moves the ends of a grid whose other axis holds a window, and one on
/// a column that is neither axis narrows the rows beneath the window.
#[test]
fn a_brush_moves_the_ends_of_a_pixel_grid_beside_a_window() {
    for mark in ["denseLine", "rasterTile"] {
        let mut session = session(&format!(
            "
params:
  sel: {{ select: intersect }}
plot:
  - mark: {mark}
    data: {{ from: t, filterBy: $sel }}
    x: v
    y: {{ sum: v, orderby: v }}
"
        ));
        let ends = |session: &mut Session| {
            let cells = session.execute_mark(0).expect("the grid is read");
            ["x0", "x1", "y0", "y1"].map(|end| numbers(&cells, &format!("__bf_grid_{end}"))[0])
        };
        assert_eq!(ends(&mut session), [1.0, 6.0, 1.0, 21.0], "{mark}");
        let along = |column: &str| Predicate::Interval {
            column: column.to_string(),
            lo: ScalarValue::Float(2.5),
            hi: ScalarValue::Float(4.5),
            meta: None,
        };
        session.propagate_selection("sel", plot("root/hconcat[0]"), along("v"));
        assert_eq!(ends(&mut session), [2.5, 4.5, 1.0, 21.0], "{mark}, brushed");
        session.propagate_selection("sel", plot("root/hconcat[0]"), along("(v + 0)"));
        assert_eq!(
            ends(&mut session),
            [1.0, 6.0, 1.0, 21.0],
            "{mark}, narrowed"
        );
        // The running total of the two rows kept, 3 and 4, ends at 7; that of
        // every row is 10 by the second of them.
        let cells = session.execute_mark(0).expect("the grid is read");
        let highest = *numbers(&cells, "__bf_grid_j").last().expect("a cell");
        let total = 1.0 + 20.0 * highest / numbers(&cells, "__bf_grid_ny")[0];
        assert!((6.5..7.5).contains(&total), "{mark}: {total}");
    }
}

/// A picture's address and size are worked out for each row, and beside a value
/// of a group they are what the rows are grouped by.
#[test]
fn a_pictures_address_and_size_are_calculated() {
    let mut session = session(
        "
plot:
  - mark: image
    data: { from: t }
    x: v
    y: v
    src: { sql: \"'./' || kind || '.png'\" }
    width: { sql: 'v * 2' }
  - mark: image
    data: { from: t }
    x: { avg: v }
    y: 1
    src: kind
    width: { sql: 'length(kind) * 9' }
  - mark: image
    data: { from: t }
    x: { avg: v }
    src: ./one.png
",
    );
    let each = session.execute_mark(0).expect("a picture a row");
    assert_eq!(
        texts(&each, "__bf_ch_src"),
        ["./a.png", "./a.png", "./b.png", "./b.png", "./c.png", "./c.png"]
    );
    assert_eq!(
        numbers(&each, "__bf_ch_width"),
        [2.0, 4.0, 6.0, 8.0, 10.0, 12.0]
    );
    let grouped = session.execute_mark(1).expect("a picture a kind");
    assert_eq!(texts(&grouped, "kind"), ["a", "b", "c"]);
    assert_eq!(numbers(&grouped, "__bf_ch_width"), [9.0, 9.0, 9.0]);
    let one = session.execute_mark(2).expect("one picture");
    assert_eq!(rows(&one), 1);
}

/// A bin and a date part over times with a zone are cut in UTC, as the axis is
/// drawn, and draw in a session that can fetch nothing: DuckDB's own functions
/// over such a time are in an extension.
#[test]
fn times_with_a_zone_are_cut_in_utc_with_nothing_fetched() {
    const HOUR: i64 = 3_600_000_000;
    let start = 1_704_067_200_000_000_i64;
    // 48 hours from midnight UTC on 31 January, so the month turns half way.
    let drawn = |x: &str, column: &str| {
        let extensions = tempfile::tempdir().expect("a folder for extensions");
        let spec = parse_spec(
            &format!(
                "data:\n  t:\n    query: SELECT CAST((TIMESTAMP '2024-01-31' + INTERVAL (i) \
                 HOUR)::VARCHAR || '+00' AS TIMESTAMPTZ) AS at FROM range(48) r(i)\n\
                 plot:\n  - {{ mark: rectY, data: {{ from: t }}, x: {x}, y: {{ count: }} }}\n"
            ),
            Format::Yaml,
        )
        .expect("the spec parses")
        .spec;
        let analysis = analyse_spec(&spec).expect("the spec is analysed");
        let options = LoadOptions {
            network: NetworkPolicy::Disabled,
            extension_directory: Some(extensions.path().to_path_buf()),
            ..LoadOptions::default()
        };
        let mut session = Engine::new()
            .load_spec_with(spec, analysis, None, &options)
            .expect("the page loads")
            .session;
        let batches = session
            .execute_mark(0)
            .unwrap_or_else(|e| panic!("{x}: {e}"));
        let mut edges = Vec::new();
        for batch in &batches {
            let held = batch
                .column_by_name(column)
                .unwrap_or_else(|| panic!("{x}: no `{column}` in {:?}", batch.schema()));
            let held = cast(held, &DataType::Int64).expect("a time");
            let held = held.as_any().downcast_ref::<Int64Array>().unwrap();
            edges.extend(held.values().iter().copied());
        }
        edges.sort_unstable();
        edges
    };
    let jan_31 = start + 30 * 24 * HOUR;
    let (feb_1, day) = (jan_31 + 24 * HOUR, 24 * HOUR);
    for (x, lows, highs) in [
        (
            "{ bin: at, interval: day }",
            vec![jan_31, feb_1],
            vec![feb_1, feb_1 + day],
        ),
        (
            "{ bin: at, interval: month }",
            vec![start, feb_1],
            vec![feb_1, start + 60 * day],
        ),
    ] {
        assert_eq!(drawn(x, "__bf_ch_x"), lows, "{x}");
        assert_eq!(drawn(x, "__bf_bin_x2"), highs, "{x}");
    }
    // A unit picked from the extent, whichever it is, cuts the two days apart.
    let picked = drawn("{ bin: at }", "at");
    assert!(
        picked.contains(&jan_31) && picked.contains(&feb_1),
        "{picked:?}"
    );
    // Days since 1970: the first of January and of February 2012.
    assert_eq!(drawn("{ dateMonth: at }", "__bf_ch_x"), [15_340, 15_371]);
}

/// A grouped mark is drawn without a column its `channels` name and its table
/// does not hold, and as it is where a parameter holds the map, which is not read.
#[test]
fn a_grouped_mark_draws_without_a_readout_column_its_table_lacks() {
    for channels in ["{ Name: nowhere }", "$extra"] {
        let mut session = session(&format!(
            "params:\n  extra: {{ Name: nowhere }}\nplot:\n  - mark: barX\n    \
             data: {{ from: t }}\n    x: {{ sum: v }}\n    y: kind\n    channels: {channels}\n"
        ));
        let rows = session
            .execute_mark(0)
            .unwrap_or_else(|e| panic!("{channels}: {e}"));
        let bars: usize = rows.iter().map(RecordBatch::num_rows).sum();
        assert_eq!(bars, 3, "{channels}");
    }
}

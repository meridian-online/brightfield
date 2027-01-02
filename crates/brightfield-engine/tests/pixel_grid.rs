//! The cells `denseLine` and `rasterTile` are drawn from, held to the cells
//! Mosaic's own SQL returns for the same rows.
//!
//! `data/mosaic_pixel_grid/capture.mjs` wrote the reference, over the table
//! [`ROWS`] makes. A SQL-text assertion could not tell a line stepped along the
//! wrong axis, or a bin off by one, from the right one, so each case runs the
//! emitted query.

use std::collections::BTreeMap;

use brightfield_spec::ast::SpecValue;
use brightfield_spec::{parse_spec, Format};
use brightfield_sql::binding::ParamValues;
use brightfield_sql::emit::{
    emit_all_queries, emit_query, emit_query_keyed, plan_for_mark, plan_returns_rows,
};
use brightfield_sql::ir::{Predicate, QueryPlan, ScalarValue};
use brightfield_sql::lower::{grid_operands, SourceFacts};
use brightfield_sql::pixel_grid::{GridCells, PixelGrid};
use duckdb::Connection;

/// The rows `capture.mjs` read.
const ROWS: &str = "CREATE TABLE t AS SELECT \
    (i * 37 % 101) / 4.0 AS x, (i * i * 13 % 97) - 20.5 AS y, \
    'l' || (i % 3) AS k, 'g' || (i % 2) AS g, i % 5 + 0.5 AS w, \
    DATE '2020-01-01' + CAST(i * 37 % 101 AS INTEGER) AS d \
    FROM range(60) AS r(i);";

type Cells = BTreeMap<(String, i64, i64), f64>;

fn reference(case: &str) -> Cells {
    let all: serde_json::Value =
        serde_json::from_str(include_str!("data/mosaic_pixel_grid/reference.json"))
            .expect("the reference is JSON");
    all[case]
        .as_array()
        .unwrap_or_else(|| panic!("the reference has {case}"))
        .iter()
        .map(|r| {
            (
                (
                    r[0].as_str().expect("a group").to_string(),
                    r[1].as_i64().expect("across"),
                    r[2].as_i64().expect("up"),
                ),
                r[3].as_f64().expect("a density"),
            )
        })
        .filter(|(_, density)| *density != 0.0)
        .collect()
}

fn chart(mark: &str, options: &str) -> brightfield_spec::ast::Spec {
    let text = format!(
        "data:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\nplot:\n\
         - {{ mark: {mark}, data: {{ from: t }}, {options} }}\n"
    );
    parse_spec(&text, Format::Yaml)
        .expect("the chart parses")
        .spec
}

fn table() -> Connection {
    let conn = Connection::open_in_memory().expect("DuckDB opens");
    conn.execute_batch(ROWS).expect("the table is made");
    conn
}

fn read(conn: &Connection, sql: &str, group: bool) -> Cells {
    let group = if group { "g" } else { "''" };
    let text = format!(
        "SELECT {group}, __bf_grid_i::BIGINT, __bf_grid_j::BIGINT, __bf_count FROM ({sql})"
    );
    let rows: Vec<_> = conn
        .prepare(&text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .query_map([], |r| Ok(((r.get(0)?, r.get(1)?, r.get(2)?), r.get(3)?)))
        .expect("the query runs")
        .collect::<Result<_, _>>()
        .expect("the cells read");
    let returned = rows.len();
    let cells: Cells = rows.into_iter().collect();
    assert_eq!(cells.len(), returned, "each cell comes back once");
    cells
}

fn assert_same(case: &str, drawn: &Cells) {
    let expected = reference(case);
    assert!(expected.len() > 40, "{case} has cells to compare");
    let keys = |cells: &Cells| cells.keys().cloned().collect::<Vec<_>>();
    assert_eq!(
        keys(drawn),
        keys(&expected),
        "{case}: which cells hold anything"
    );
    for (cell, density) in &expected {
        assert!(
            (drawn[cell] - density).abs() < 1e-9,
            "{case} {cell:?}: {} is not Mosaic's {density}",
            drawn[cell]
        );
    }
}

fn check(case: &str, mark: &str, options: &str) {
    let query = emit_all_queries(&chart(mark, options), None)
        .remove(0)
        .expect("the mark lowers");
    assert_same(
        case,
        &read(&table(), &query.sql, options.contains("fill: g")),
    );
}

#[test]
fn a_dense_line_adds_up_the_cells_mosaic_does() {
    let at = "x: x, y: y, width: 101";
    check("lines", "denseLine", &format!("{at}, height: 12, z: k"));
    check(
        "lines_unnormalised",
        "denseLine",
        &format!("{at}, height: 12, z: k, normalize: false"),
    );
    check(
        "lines_unpadded",
        "denseLine",
        &format!("{at}, height: 12, z: k, pad: 0"),
    );
    check(
        "lines_grouped",
        "denseLine",
        &format!("{at}, height: 10, z: k, fill: g"),
    );
    check(
        "lines_one_series",
        "denseLine",
        &format!("{at}, height: 10"),
    );
    check(
        "lines_dates",
        "denseLine",
        "x: d, y: y, width: 101, height: 9, z: k",
    );
}

#[test]
fn a_raster_tile_counts_the_cells_mosaic_does() {
    let at = "x: x, y: y, width: 20, height: 12, origin: [0, -20.5]";
    check("points", "rasterTile", at);
    check("points_unpadded", "rasterTile", &format!("{at}, pad: 0"));
    check("points_weighted", "rasterTile", &format!("{at}, weight: w"));
    check(
        "points_linear",
        "rasterTile",
        &format!("{at}, interpolate: linear"),
    );
}

/// An `origin` that is a parameter follows the value the parameter has now, and
/// not the one the file starts it at.
#[test]
fn a_raster_tiles_origin_follows_its_parameter() {
    let cells = |origin: &str, params: &ParamValues| {
        let text = format!(
            "params:\n  at: [0, 0]\ndata:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\n\
             plot:\n- {{ mark: rasterTile, data: {{ from: t }}, x: x, y: y, width: 20, \
             height: 12, origin: {origin} }}\n"
        );
        let spec = parse_spec(&text, Format::Yaml)
            .expect("the chart parses")
            .spec;
        let query = emit_query(&spec, 0, Some(params), None).expect("the mark lowers");
        read(&table(), &query.sql, false)
    };
    let at = |x: f64, y: f64| {
        let pair = SpecValue::Array(vec![SpecValue::Float(x), SpecValue::Float(y)]);
        ParamValues::from_iter([("at".to_string(), pair)])
    };
    let moved = cells("$at", &at(0.7, -3.3));
    assert_eq!(moved, cells("[0.7, -3.3]", &at(0.0, 0.0)));
    assert_ne!(moved, cells("$at", &at(0.0, 0.0)));
}

/// A range brushed on the grid's own columns moves its ends and leaves the
/// points outside in the query, so a line is cut at the edge and not at the
/// last of its points inside.
#[test]
fn a_brushed_range_moves_the_ends_and_keeps_the_points_outside() {
    let spec = chart("denseLine", "x: x, y: y, width: 101, height: 12, z: k");
    let plan = plan_for_mark(&spec, 0, None, None, None).expect("the mark lowers");
    assert!(
        !plan_returns_rows(&plan),
        "a cell is not a row of the table"
    );
    let QueryPlan::PixelGrid { input, mut grid } = plan else {
        panic!("a dense line is a grid: {plan:?}");
    };
    let range = |column: &str, lo: f64, hi: f64| Predicate::Interval {
        column: column.to_string(),
        lo: ScalarValue::Float(lo),
        hi: ScalarValue::Float(hi),
        meta: None,
    };
    let other = Predicate::Expr("w > 0".to_string());
    let left = grid.narrow(Predicate::And(vec![
        range("x", 5.0, 15.0),
        other.clone(),
        range("\"y\"", 0.0, 40.0),
    ]));
    assert_eq!(left, other, "only the ranges on x and y are taken");
    let sql = brightfield_sql::render::render_query(
        &QueryPlan::PixelGrid { input, grid },
        &mut Vec::new(),
    );
    assert_same("lines_cut", &read(&table(), &sql, false));
}

/// The ends come back in the columns' own types, so a date axis stays one, and
/// a plot that writes its ends has a grid over them.
#[test]
fn the_ends_keep_the_columns_types_and_follow_the_plots() {
    let types = |spec: &brightfield_spec::ast::Spec| -> (String, f64) {
        let query = emit_all_queries(spec, None)
            .remove(0)
            .expect("the mark lowers");
        table()
            .query_row(
                &format!(
                    "SELECT typeof(__bf_grid_x0), __bf_grid_y1::DOUBLE FROM ({}) LIMIT 1",
                    query.sql
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("the query runs")
    };
    let mut spec = chart("denseLine", "x: d, y: y, z: k");
    assert_eq!(types(&spec), ("DATE".to_string(), 71.5));
    if let Some(brightfield_spec::ast::Component::Plot(plot)) = &mut spec.root {
        plot.attributes.insert(
            "yDomain".to_string(),
            brightfield_spec::ast::SpecValue::Array(vec![
                brightfield_spec::ast::SpecValue::Integer(0),
                brightfield_spec::ast::SpecValue::Integer(40),
            ]),
        );
    }
    assert_eq!(types(&spec), ("DATE".to_string(), 40.0));
}

/// `chart` with `attribute` set on its plot.
fn chart_with(
    mark: &str,
    options: &str,
    attribute: &str,
    value: SpecValue,
) -> brightfield_spec::ast::Spec {
    let mut spec = chart(mark, options);
    let Some(brightfield_spec::ast::Component::Plot(plot)) = &mut spec.root else {
        panic!("the chart is a plot");
    };
    plot.attributes.insert(attribute.to_string(), value);
    spec
}

/// A plot that rounds its axis has a grid over the rounded range, as Mosaic's
/// does.
#[test]
fn a_rounded_axis_rounds_the_grid() {
    let options = "x: x, y: y, width: 101, height: 12, z: k";
    let cells = |spec: &brightfield_spec::ast::Spec| {
        let query = emit_all_queries(spec, None)
            .remove(0)
            .expect("the mark lowers");
        read(&table(), &query.sql, false)
    };
    let nice = chart_with("denseLine", options, "yNice", SpecValue::Bool(true));
    assert_same("lines_nice", &cells(&nice));
    let plain = chart_with("denseLine", options, "yNice", SpecValue::Bool(false));
    assert_same("lines", &cells(&plain));
}

/// The least and greatest values, and the ends d3 7.9's
/// `scaleLinear().domain(..).nice().domain()` gives for them.
const D3_NICE: [([f64; 2], [f64; 2]); 8] = [
    ([0.0, 25.0], [0.0, 26.0]),
    ([0.0, 255_500.0], [0.0, 260_000.0]),
    ([3.0, 3.0], [3.0, 3.0]),
    ([0.8, 1.12], [0.8, 1.15]),
    ([0.1, 0.3], [0.1, 0.3]),
    ([1.1, 10.9], [1.0, 11.0]),
    (
        [0.000_131_001_546_529_714_44, 0.000_227_380_268_011_407_97],
        [0.000_13, 0.000_23],
    ),
    (
        [-5.233_186_564_261_569e-9, -4.383_142_468_945_922e-9],
        [-5.3e-9, -4.3e-9],
    ),
];

#[test]
fn rounded_ends_are_the_ones_d3_gives() {
    let spec = chart_with(
        "rasterTile",
        "x: v, y: v, width: 20, height: 12",
        "xNice",
        SpecValue::Bool(true),
    );
    let query = emit_all_queries(&spec, None)
        .remove(0)
        .expect("the mark lowers");
    for ([lo, hi], expected) in D3_NICE {
        let conn = Connection::open_in_memory().expect("DuckDB opens");
        conn.execute_batch(&format!(
            "CREATE TABLE t AS SELECT unnest([{lo:e}::DOUBLE, {hi:e}::DOUBLE]) AS v;"
        ))
        .expect("the table is made");
        let ends: [f64; 4] = conn
            .query_row(
                &format!(
                    "SELECT __bf_grid_x0, __bf_grid_x1, __bf_grid_y0, __bf_grid_y1 \
                     FROM ({}) LIMIT 1",
                    query.sql
                ),
                [],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
            )
            .expect("the query runs");
        let near = |a: f64, b: f64| (a - b).abs() <= 1e-9 * (hi - lo);
        assert!(
            near(ends[0], expected[0]) && near(ends[1], expected[1]),
            "{lo} to {hi}: {ends:?}, not {expected:?}"
        );
        assert_eq!([ends[2], ends[3]], [lo, hi], "y asks for no rounding");
    }
}

/// A date axis is not rounded, so a grid over one keeps the dates' own ends.
#[test]
fn a_rounded_axis_leaves_a_grid_of_dates_alone() {
    let spec = chart_with(
        "denseLine",
        "x: d, y: y, z: k",
        "xNice",
        SpecValue::Bool(true),
    );
    let operands = grid_operands(&spec, &SourceFacts::default());
    let date = ("t".to_string(), "\"d\"".to_string());
    assert!(operands.contains(&date), "{operands:?}");
    let facts = SourceFacts {
        dates: [date].into(),
        ..SourceFacts::default()
    };
    let query = emit_query_keyed(&spec, 0, None, None, &[], None, &facts).expect("the mark lowers");
    let kind: String = table()
        .query_row(
            &format!("SELECT typeof(__bf_grid_x0) FROM ({}) LIMIT 1", query.sql),
            [],
            |r| r.get(0),
        )
        .expect("the query runs");
    assert_eq!(kind, "DATE");
}

/// A plot that writes both its axes, and a brush over both, draw each row once.
#[test]
fn a_range_on_both_axes_counts_each_row_once() {
    let range = |column: &str, lo: f64, hi: f64| Predicate::Interval {
        column: column.to_string(),
        lo: ScalarValue::Float(lo),
        hi: ScalarValue::Float(hi),
        meta: None,
    };
    let table = table();
    let all: f64 = table
        .query_row("SELECT count(*)::DOUBLE FROM t", [], |r| r.get(0))
        .expect("the rows count");
    assert!(all > 1.0, "{all} rows");
    for mark in ["rasterTile", "denseLine"] {
        let mut spec = chart(mark, "x: x, y: y, width: 60, height: 40");
        let read_plan = |spec: &brightfield_spec::ast::Spec, brushed: bool| -> Cells {
            let plan = plan_for_mark(spec, 0, None, None, None).expect("the mark lowers");
            let QueryPlan::PixelGrid { input, mut grid } = plan else {
                panic!("{mark} is a grid: {plan:?}");
            };
            if brushed {
                grid.narrow(Predicate::And(vec![
                    range("x", -1e4, 1e4),
                    range("y", -1e4, 1e4),
                ]));
            }
            let sql = brightfield_sql::render::render_query(
                &QueryPlan::PixelGrid { input, grid },
                &mut Vec::new(),
            );
            read(&table, &sql, false)
        };
        let brushed = read_plan(&spec, true);
        if let Some(brightfield_spec::ast::Component::Plot(plot)) = &mut spec.root {
            for key in ["xDomain", "yDomain"] {
                plot.attributes.insert(
                    key.to_string(),
                    brightfield_spec::ast::SpecValue::Array(vec![
                        brightfield_spec::ast::SpecValue::Integer(-10_000),
                        brightfield_spec::ast::SpecValue::Integer(10_000),
                    ]),
                );
            }
        }
        let written = read_plan(&spec, false);
        assert!(!written.is_empty(), "{mark} fills a cell");
        assert_eq!(written, brushed, "{mark}: the same ends, the same cells");
        if mark == "rasterTile" {
            assert_eq!(written.values().sum::<f64>(), all);
        }
    }
}

/// The grid is a pixel to a cell unless the file says otherwise, and never so
/// fine that a mistyped size asks for more than a picture can hold.
#[test]
fn the_grid_is_as_fine_as_the_plot_and_no_finer_than_a_picture() {
    let cells = |options: &str| -> PixelGrid {
        match plan_for_mark(&chart("rasterTile", options), 0, None, None, None) {
            Ok(QueryPlan::PixelGrid { grid, .. }) => *grid,
            other => panic!("a tile is a grid: {other:?}"),
        }
    };
    let count = |sql: &str| -> i64 {
        table()
            .query_row(&format!("SELECT {sql}"), [], |r| r.get(0))
            .expect("the count reads")
    };
    let plain = count(&cells("x: x, y: y").x.cells);
    assert!(plain > 100, "{plain} cells across a plot");
    let halved = count(&cells("x: x, y: y, pixelSize: 2").x.cells);
    assert!((plain - 2 * halved).abs() <= 1, "{plain} and {halved}");
    assert_eq!(count(&cells("x: x, y: y, width: 1000000").x.cells), 4096);
    assert_eq!(count(&cells("x: x, y: y, pixelSize: 0").x.cells), 1);
    assert!(matches!(
        cells("x: x, y: y, weight: w").cells,
        GridCells::Points {
            weight: Some(_),
            ..
        }
    ));
}

/// A line that runs far past a narrow range costs the grid it is drawn on and
/// not its own length: these run a billion cells up between one point and the
/// next.
#[test]
fn a_line_far_past_the_brushed_range_costs_no_more_than_the_grid() {
    let table = Connection::open_in_memory().expect("a database");
    table
        .execute_batch(
            "CREATE TABLE t AS SELECT i AS x, CASE WHEN i % 2 = 0 THEN 0 ELSE 1e8 END AS y, \
             'a' AS k FROM range(400) AS r(i)",
        )
        .expect("a table");
    let spec = chart("denseLine", "x: x, y: y, width: 400, height: 10, z: k");
    let plan = plan_for_mark(&spec, 0, None, None, None).expect("the mark lowers");
    let QueryPlan::PixelGrid { input, mut grid } = plan else {
        panic!("a dense line is a grid: {plan:?}");
    };
    grid.narrow(Predicate::Interval {
        column: "y".to_string(),
        lo: ScalarValue::Float(0.0),
        hi: ScalarValue::Float(1.0),
        meta: None,
    });
    let sql = brightfield_sql::render::render_query(
        &QueryPlan::PixelGrid { input, grid },
        &mut Vec::new(),
    );
    let (cells, columns): (i64, i64) = table
        .query_row(
            &format!("SELECT count(*), count(DISTINCT __bf_grid_i) FROM ({sql})"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("the query runs");
    // Each low point's column is crossed from the bottom of the grid to the top.
    assert!(columns >= 200, "{columns} columns");
    assert!((2_000..=4_000).contains(&cells), "{cells} cells");
}

/// The two-way density marks count the same cells, each by Mosaic's defaults
/// for it: a raster a whole row to a cell, a heatmap and a contour shared among
/// the nearest four, and a density over as many cells as the grid has.
#[test]
fn a_density_that_sizes_its_cells_counts_them_as_mosaic_does() {
    let at = "x: x, y: y, width: 20, height: 12";
    check("points", "raster", at);
    check("points_unpadded", "raster", &format!("{at}, pad: 0"));
    check(
        "points_linear",
        "raster",
        &format!("{at}, interpolate: linear"),
    );
    check("points_linear", "heatmap", at);
    check("points_linear", "contour", &format!("{at}, thresholds: 4"));
    check(
        "points_unpadded",
        "density",
        &format!("{at}, interpolate: none"),
    );
}

/// Each group a density's `fill` names has cells of its own, and they add up to
/// the cells of the rows together.
#[test]
fn a_densitys_groups_add_up_to_the_whole() {
    let at = "x: x, y: y, width: 20, height: 12";
    for mark in ["raster", "heatmap", "contour", "density"] {
        let cells = |options: &str| {
            let query = emit_all_queries(&chart(mark, options), None)
                .remove(0)
                .expect("the mark lowers");
            read(&table(), &query.sql, options.contains("fill: g"))
        };
        let split = cells(&format!("{at}, fill: g"));
        let mut summed: BTreeMap<(i64, i64), f64> = BTreeMap::new();
        let mut names = std::collections::BTreeSet::new();
        for ((group, i, j), value) in split {
            names.insert(group);
            *summed.entry((i, j)).or_default() += value;
        }
        assert_eq!(names.len(), 2, "{mark}");
        for ((_, i, j), value) in cells(at) {
            assert!((summed[&(i, j)] - value).abs() < 1e-9, "{mark} {i} {j}");
        }
    }
}

/// A `fill` that sums a column gives each cell its own rows' sum, and adding
/// the cells up gives the column's.
#[test]
fn a_raster_or_a_heatmap_sums_a_column_in_each_cell() {
    let total: f64 = table()
        .query_row("SELECT sum(w) FROM t", [], |r| r.get(0))
        .expect("the sum reads");
    for (mark, options) in [
        (
            "raster",
            "x: x, y: y, width: 20, height: 12, fill: { sum: w }",
        ),
        ("heatmap", "x: x, y: y, fill: { sum: w }"),
        (
            "heatmap",
            "x: x, y: y, width: 20, height: 12, fill: { sum: w }",
        ),
    ] {
        let query = emit_all_queries(&chart(mark, options), None)
            .remove(0)
            .expect("the mark lowers");
        let cells = read(&table(), &query.sql, false);
        assert!(cells.len() > 10, "{mark} {options}");
        assert!(
            (cells.values().sum::<f64>() - total).abs() < 1e-9,
            "{mark} {options}"
        );
    }
}

/// A `densityY` that is smoothed in pixels keeps the rows it is given, in
/// each of its groups, and cuts a log axis into cells even in the logarithm.
#[test]
fn a_curves_cells_hold_every_row_and_are_even_on_its_axis() {
    let conn = Connection::open_in_memory().expect("DuckDB opens");
    conn.execute_batch(
        "CREATE TABLE t AS SELECT pow(10, i / 100.0) AS x, 'g' || (i % 2) AS g \
         FROM range(301) AS r(i)",
    )
    .expect("the table is made");
    let cells = |options: &str, plot: &str| -> Vec<(String, f64, f64)> {
        let text = format!(
            "data:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\nplot:\n\
             - {{ mark: densityY, data: {{ from: t }}, x: x, {options} }}\n{plot}"
        );
        let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
        let query = emit_query(&spec, 0, None, None).expect("the mark lowers");
        conn.prepare(&format!("SELECT g, x, __bf_count FROM ({})", query.sql))
            .expect("the query is sound")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("the query runs")
            .collect::<Result<_, _>>()
            .expect("the cells read")
    };
    let split = cells("fill: g", "");
    let rows = |name: &str| -> f64 {
        let own = split.iter().filter(|(group, ..)| group == name);
        own.map(|(_, _, count)| count).sum()
    };
    assert_eq!((rows("g0"), rows("g1")), (151.0, 150.0));

    let logged = cells("fill: g, bins: 3", "xScale: log\n");
    let mut places: Vec<f64> = logged.iter().map(|(_, x, _)| x.log10()).collect();
    places.sort_by(f64::total_cmp);
    places.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    assert_eq!(places.len(), 3, "{places:?}");
    for (place, middle) in places.iter().zip([0.5, 1.5, 2.5]) {
        assert!((place - middle).abs() < 1e-6, "{place} is not {middle}");
    }
}

/// A curve is not split by the column it is over, whichever option names it, so
/// its rows are counted into cells and not one value at a time.
#[test]
fn a_curve_over_the_column_its_colour_names_is_still_counted_into_cells() {
    let conn = Connection::open_in_memory().expect("DuckDB opens");
    conn.execute_batch("CREATE TABLE t AS SELECT i / 7.0 AS v FROM range(5000) AS r(i)")
        .expect("the table is made");
    for (mark, along) in [("densityY", "x"), ("densityX", "y")] {
        for (option, most) in [
            ("fill", 100),
            ("stroke", 100),
            ("z", 1024),
            ("filter", 1024),
        ] {
            let text = format!(
                "data:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\nplot:\n\
                 - {{ mark: {mark}, data: {{ from: t }}, {along}: v, {option}: v }}\n"
            );
            let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
            let query = emit_query(&spec, 0, None, None).expect("the mark lowers");
            let cells = conn
                .prepare(&query.sql)
                .expect("the query is sound")
                .query_arrow([])
                .expect("the query runs")
                .collect::<Vec<_>>();
            let schema = cells[0].schema();
            let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
            assert_eq!(names, ["v", "__bf_count"], "{mark} {option}");
            let rows: usize = cells.iter().map(|cells| cells.num_rows()).sum();
            assert_eq!(rows, most, "{mark} {option}");
        }
    }
}

/// A raster whose cells are named, and not measured, returns each cell's name in
/// the column's own type.
#[test]
fn a_cell_named_by_a_category_keeps_its_name() {
    let conn = table();
    conn.execute_batch(
        "CREATE TYPE grade AS ENUM ('g0', 'g1'); \
         ALTER TABLE t ADD COLUMN e grade; ALTER TABLE t ADD COLUMN s TIMESTAMP; \
         ALTER TABLE t ADD COLUMN z TIMESTAMPTZ; ALTER TABLE t ADD COLUMN c TIME; \
         UPDATE t SET e = CAST(g AS grade), s = CAST('2020-01-0' || (1 + CAST(g[2] AS INTEGER)) \
         AS TIMESTAMP), z = CAST('2020-01-0' || (1 + CAST(g[2] AS INTEGER)) AS TIMESTAMPTZ), c = MAKE_TIME(1 + CAST(g[2] AS INTEGER), 0, 0);",
    )
    .expect("the columns are made");
    for column in ["g", "e", "s", "z", "c", "d"] {
        let spec = chart(
            "raster",
            &format!("x: x, y: y, pixelSize: 40, fill: {{ mode: {column} }}"),
        );
        let query = emit_all_queries(&spec, None)
            .remove(0)
            .expect("the mark lowers");
        let cells = conn
            .prepare(&query.sql)
            .unwrap_or_else(|e| panic!("{column}: {e}"))
            .query_arrow([])
            .unwrap_or_else(|e| panic!("{column}: {e}"))
            .collect::<Vec<_>>();
        let cells = &cells[0];
        assert!(cells.num_rows() > 10, "{column}");
        let names = cells
            .column_by_name("__bf_grid_value")
            .expect("each has a name");
        assert_eq!(names.null_count(), 0, "{column}");
        if column == "g" {
            let kinds: std::collections::BTreeSet<String> = conn
                .prepare(&format!("SELECT __bf_grid_value FROM ({})", query.sql))
                .expect("the query is sound")
                .query_map([], |r| r.get(0))
                .expect("the query runs")
                .collect::<Result<_, _>>()
                .expect("each is a name");
            assert_eq!(Vec::from_iter(kinds), ["g0", "g1"]);
        }
    }
}

/// An axis of dates whose ends the plot writes in milliseconds stays one of
/// dates, and a plot's written margins take their pixels from the grid.
#[test]
fn a_written_range_of_dates_stays_dates_and_written_margins_are_left_out() {
    let conn = table();
    let ask = |plot: &str, what: &str| -> String {
        let text = format!(
            "data:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\nplot:\n\
             - {{ mark: raster, data: {{ from: t }}, x: d, y: y, pixelSize: 1 }}\n{plot}"
        );
        let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
        let facts = SourceFacts {
            dates: [("t".to_string(), "\"d\"".to_string())].into(),
            ..SourceFacts::default()
        };
        let query =
            emit_query_keyed(&spec, 0, None, None, &[], None, &facts).expect("the mark lowers");
        conn.query_row(
            &format!("SELECT ({what})::VARCHAR FROM ({}) LIMIT 1", query.sql),
            [],
            |r| r.get(0),
        )
        .expect("the query runs")
    };
    let dates = "xDomain: [1577836800000, 1580515200000]\n";
    assert_eq!(ask(dates, "__bf_grid_x0"), "2020-01-01 00:00:00");
    assert_eq!(ask(dates, "__bf_grid_x1"), "2020-02-01 00:00:00");
    let size = "width: 400\nheight: 300\n";
    assert_eq!(ask(size, "__bf_grid_nx || ' ' || __bf_grid_ny"), "340 250");
    let margins = format!("{size}marginLeft: 100\nmarginTop: 0\n");
    assert_eq!(
        ask(&margins, "__bf_grid_nx || ' ' || __bf_grid_ny"),
        "280 270"
    );
}

/// A `$param` that holds a value the mark does not take leaves the mark's own
/// default, and one that holds a value it takes is that value written out.
#[test]
fn a_param_holding_what_an_option_does_not_take_leaves_the_default() {
    let conn = table();
    let cells = |mark: &str, option: &str, held: Option<SpecValue>| {
        let text = format!(
            "params:\n  p: 1\ndata:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\n\
             plot:\n- {{ mark: {mark}, data: {{ from: t }}, x: x, y: y, {option} }}\n"
        );
        let spec = parse_spec(&text, Format::Yaml)
            .expect("the chart parses")
            .spec;
        let params = held.map(|held| ParamValues::from_iter([("p".to_string(), held)]));
        let query = emit_query(&spec, 0, params.as_ref(), None).expect("the mark lowers");
        read(&conn, &query.sql, false)
    };
    let word = |word: &str| SpecValue::String(word.to_string());
    let list = || SpecValue::Array(vec![SpecValue::Integer(3)]);
    let cases = [
        (
            "heatmap",
            "interpolate",
            word("cubic"),
            "linear",
            word("nearest"),
            "nearest",
        ),
        (
            "heatmap",
            "pixelSize",
            word("3"),
            "2",
            SpecValue::Integer(9),
            "9",
        ),
        (
            "raster",
            "pixelSize",
            SpecValue::Float(f64::INFINITY),
            "1",
            SpecValue::Float(7.5),
            "7.5",
        ),
        (
            "density",
            "pad",
            SpecValue::Integer(-1),
            "0",
            SpecValue::Integer(1),
            "1",
        ),
        (
            "rasterTile",
            "pixelSize",
            list(),
            "1",
            SpecValue::Integer(9),
            "9",
        ),
        (
            "rasterTile",
            "interpolate",
            word("nearest"),
            "none",
            word("LINEAR"),
            "linear",
        ),
        (
            "denseLine",
            "normalize",
            word("max"),
            "true",
            SpecValue::Bool(false),
            "false",
        ),
    ];
    for (mark, key, refused, default, taken, as_written) in cases {
        let held = |value| cells(mark, &format!("{key}: $p"), Some(value));
        let written = |value: &str| cells(mark, &format!("{key}: {value}"), None);
        let (default, as_written) = (written(default), written(as_written));
        assert_ne!(default, as_written, "{mark} {key} does something");
        assert_eq!(
            held(refused),
            default,
            "{mark} {key}: a value it does not take"
        );
        assert_eq!(held(taken), as_written, "{mark} {key}: a value it takes");
    }
}

/// On a grid sized in pixels, `interpolate: null`, in the file or held by a
/// `$param`, leaves the mark's own way: one that shares rows among cells still does.
#[test]
fn a_null_interpolate_leaves_the_marks_own_way() {
    let conn = table();
    let cells = |mark: &str, option: &str, held: Option<SpecValue>| {
        let text = format!(
            "params:\n  p: linear\ndata:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\n\
             plot:\n- {{ mark: {mark}, data: {{ from: t }}, x: x, y: y, pixelSize: 9{option} }}\n"
        );
        let spec = parse_spec(&text, Format::Yaml)
            .expect("the chart parses")
            .spec;
        let params = held.map(|held| ParamValues::from_iter([("p".to_string(), held)]));
        let query = emit_query(&spec, 0, params.as_ref(), None).expect("the mark lowers");
        read(&conn, &query.sql, false)
    };
    for mark in ["heatmap", "contour", "density", "raster", "rasterTile"] {
        let own = cells(mark, "", None);
        let other = match mark {
            "raster" | "rasterTile" => "linear",
            _ => "none",
        };
        let other = cells(mark, &format!(", interpolate: {other}"), None);
        assert_ne!(own, other, "{mark}: the two ways differ");
        let written = cells(mark, ", interpolate: null", None);
        assert_eq!(written, own, "{mark}: written");
        let held = cells(mark, ", interpolate: $p", Some(SpecValue::Null));
        assert_eq!(held, own, "{mark}: held");
    }
}

/// Each row's cell for a 40 by 30 grid of `mark` over `a` and `b` of `rows`, with
/// the two ends of x, and `a` known to be a date where `dated` says so.
fn logged(rows: &str, mark: &str, plot: &str, dated: bool) -> (Cells, Option<[String; 2]>) {
    let conn = Connection::open_in_memory().expect("DuckDB opens");
    conn.execute_batch(&format!("CREATE TABLE t AS {rows}"))
        .expect("the table is made");
    let text = format!(
        "data:\n  t: {{ type: table, query: 'SELECT * FROM t' }}\nplot:\n\
         - {{ mark: {mark}, data: {{ from: t }}, x: a, y: b, width: 40, height: 30 }}\n{plot}"
    );
    let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
    let facts = SourceFacts {
        dates: dated
            .then(|| ("t".to_string(), "\"a\"".to_string()))
            .into_iter()
            .collect(),
        ..SourceFacts::default()
    };
    let sql = emit_query_keyed(&spec, 0, None, None, &[], None, &facts)
        .expect("the mark lowers")
        .sql;
    let ends = conn
        .query_row(
            &format!("SELECT __bf_grid_x0::VARCHAR, __bf_grid_x1::VARCHAR FROM ({sql}) LIMIT 1"),
            [],
            |r| Ok([r.get(0)?, r.get(1)?]),
        )
        .ok();
    (read(&conn, &sql, false), ends)
}

const DENSITIES: [&str; 4] = ["raster", "heatmap", "contour", "density"];
const TILES: [&str; 2] = ["denseLine", "rasterTile"];

const ABOVE_ZERO: &str = "SELECT pow(10, i / 50.0) AS a, 1.0 + i * 37 % 101 AS b \
    FROM range(101) AS r(i)";

/// Ends through zero are refused on a log axis, so a density's grid is over its
/// rows, as the axis is. Ends above zero are the grid's.
#[test]
fn a_density_over_ends_a_log_axis_refuses_runs_over_its_rows() {
    for mark in DENSITIES {
        for (scale, other) in [("x", "y"), ("y", "x")] {
            let plain = logged(ABOVE_ZERO, mark, &format!("{scale}Scale: log\n"), false);
            assert!(plain.0.len() > 40, "{mark}: {plain:?}");
            for domain in ["[0, 100]", "[-5, 50]"] {
                let plot = format!("{scale}Scale: log\n{scale}Domain: {domain}\n");
                let refused = logged(ABOVE_ZERO, mark, &plot, false);
                assert_eq!(refused, plain, "{mark} {scale} {domain}");
            }
            let taken = format!("{scale}Scale: log\n{scale}Domain: [2, 50]\n");
            let taken = logged(ABOVE_ZERO, mark, &taken, false);
            assert!(!taken.0.is_empty() && taken != plain, "{mark} {scale}");
            let free = format!("{scale}Scale: log\n{other}Domain: [0, 100]\n");
            let free = logged(ABOVE_ZERO, mark, &free, false);
            assert!(!free.0.is_empty() && free != plain, "{mark} {other}");
        }
    }
}

/// The rows a log axis has no place for are left out of a density's ends and its
/// cells, and do not take the others with them.
#[test]
fn a_density_on_a_log_axis_leaves_out_the_rows_at_zero_and_below() {
    let mixed =
        format!("{ABOVE_ZERO} UNION ALL SELECT unnest([0, -4, 5, 6]), unnest([50, 50, 0, -3])");
    let both = "xScale: log\nyScale: log\n";
    for mark in DENSITIES {
        let plain = logged(ABOVE_ZERO, mark, both, false);
        assert!(plain.0.len() > 40, "{mark}: {plain:?}");
        assert_eq!(logged(&mixed, mark, both, false), plain, "{mark}");
        let none = "SELECT -i AS a, i AS b FROM range(5) AS r(i)";
        assert!(logged(none, mark, both, false).0.is_empty(), "{mark}");
        // The other scales have a place for each of these rows.
        for scale in ["linear", "symlog", "sqrt", "pow"] {
            let (cells, ends) = logged(&mixed, mark, &format!("xScale: {scale}\n"), false);
            assert!(!cells.is_empty(), "{mark} {scale}");
            assert_eq!(ends.expect("ends")[0], "-4.0", "{mark} {scale}");
        }
    }
}

/// A range through zero, brushed on a chart whose axis reaches it, narrows a
/// density on a log axis to the rows it has a place for.
#[test]
fn a_range_through_zero_narrows_a_density_on_a_log_axis() {
    let conn = Connection::open_in_memory().expect("DuckDB opens");
    conn.execute_batch(&format!(
        "CREATE TABLE t AS {ABOVE_ZERO} UNION ALL SELECT -4, 50"
    ))
    .expect("the table is made");
    let brushed = |lo: f64| {
        let text = "data:\n  t: { type: table, query: 'SELECT * FROM t' }\nplot:\n\
             - { mark: raster, data: { from: t }, x: a, y: b, width: 40, height: 30 }\n\
             xScale: log\n";
        let spec = parse_spec(text, Format::Yaml).expect("parses").spec;
        let plan = plan_for_mark(&spec, 0, None, None, None).expect("the mark lowers");
        let QueryPlan::PixelGrid { input, mut grid } = plan else {
            panic!("a grid: {plan:?}");
        };
        let left = grid.narrow(Predicate::Interval {
            column: "a".to_string(),
            lo: ScalarValue::Float(lo),
            hi: ScalarValue::Float(50.0),
            meta: None,
        });
        assert_eq!(left, Predicate::True);
        let plan = QueryPlan::PixelGrid { input, grid };
        let sql = brightfield_sql::render::render_query(&plan, &mut Vec::new());
        read(&conn, &sql, false)
    };
    // The least value above zero is 1.
    let from_one = brushed(1.0);
    assert!(from_one.len() > 40, "{from_one:?}");
    assert_eq!(brushed(-5.0), from_one);
    assert_eq!(brushed(0.0), from_one);
    assert_ne!(brushed(2.0), from_one);
}

const DAYS: &str = "SELECT DATE '1950-01-01' + CAST(i * 300 AS INTEGER) AS a, \
    1.0 + i * 37 % 101 AS b FROM range(101) AS r(i)";

/// A date axis is drawn even in time whatever scale the plot names, so a density's
/// cells are too, on both sides of 1970.
#[test]
fn a_density_over_dates_has_cells_even_in_time() {
    for mark in DENSITIES {
        let plain = logged(DAYS, mark, "", true);
        assert!(plain.0.len() > 40, "{mark}: {plain:?}");
        for scale in ["log", "symlog", "sqrt"] {
            let plot = format!("xScale: {scale}\n");
            assert_eq!(logged(DAYS, mark, &plot, true), plain, "{mark} {scale}");
        }
        // A written end of zero is the start of 1970 and not refused.
        let plot = "xScale: log\nxDomain: [0, 500000000000]\n";
        let (_, ends) = logged(DAYS, mark, plot, true);
        assert_eq!(ends.expect("ends")[0], "1970-01-01 00:00:00", "{mark}");
    }
}

/// A `denseLine` and a `rasterTile` draw what they drew before the densities were
/// counted on their grid: no cells where a log axis has an end at zero or below,
/// and dates on the curve of the scale the plot names.
#[test]
fn the_tiled_marks_keep_their_cells_on_a_log_axis() {
    let mixed = format!("{ABOVE_ZERO} UNION ALL SELECT 0, 50");
    for mark in TILES {
        let log = "xScale: log\n";
        assert!(logged(ABOVE_ZERO, mark, log, false).0.len() > 40, "{mark}");
        let refused = format!("{log}xDomain: [0, 100]\n");
        for (rows, plot, dated) in [
            (ABOVE_ZERO, refused.as_str(), false),
            (&mixed, log, false),
            (DAYS, log, true),
        ] {
            let (cells, _) = logged(rows, mark, plot, dated);
            assert!(cells.is_empty(), "{mark} {plot} {dated}");
        }
        let later = DAYS.replace("1950", "1971");
        let curved = logged(&later, mark, log, true).0;
        assert!(curved.len() > 40, "{mark}");
        assert_ne!(curved, logged(&later, mark, "", true).0, "{mark}");
    }
}

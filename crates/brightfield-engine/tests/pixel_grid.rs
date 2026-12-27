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

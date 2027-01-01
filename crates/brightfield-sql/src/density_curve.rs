//! The query of a `densityX` or a `densityY` that Brightfield smooths in pixels:
//! its rows counted into cells as fine as the curve drawn from them, for each
//! group its `fill` and its `stroke` name.

use brightfield_spec::layout::{ScaleCurve, ScaleType};

use crate::ir::{Predicate, QueryPlan, SortDir};
use crate::lower::{
    bin_space_expr, density_count_expr, equiwidth_bin_centre, equiwidth_bin_index,
    from_bin_space_expr, grid_axis_filter, quoted_name, sql_f64_literal, GridAxis,
};

/// The column a curve is over, and how its axis measures it.
pub(crate) struct CurveAxis<'a> {
    pub(crate) column: &'a str,
    pub(crate) measured: GridAxis,
    pub(crate) curve: ScaleCurve,
    pub(crate) domain: Option<(f64, f64)>,
}

/// Count the rows of `table` in each cell of `axis` and each group. The cells
/// are even in the space the axis's scale draws them in, so on a log axis they
/// are as wide as one another on screen.
pub(crate) fn curve_plan(
    table: &str,
    axis: &CurveAxis<'_>,
    bins: i64,
    groups: &[&str],
) -> QueryPlan {
    let column = quoted_name(axis.column);
    let linear = axis.measured != GridAxis::Number || axis.curve.kind == ScaleType::Linear;
    let mut filter = grid_axis_filter(&column, axis.domain);
    let centre = if linear {
        equiwidth_bin_centre(table, axis.column, axis.measured, axis.domain, bins)
    } else {
        let mut rows = String::new();
        if axis.curve.kind.drops_nonpositive() {
            filter.push_str(&format!(" AND {column} > 0"));
            rows = format!(" WHERE {column} > 0");
        }
        let end = |which: &str, written: Option<f64>| {
            let value = written.map_or_else(
                || {
                    format!(
                        "(SELECT {which}({column}) FROM {}{rows})",
                        quoted_name(table)
                    )
                },
                sql_f64_literal,
            );
            bin_space_expr(&value, axis.curve)
        };
        let lo = end("min", axis.domain.map(|(lo, _)| lo));
        let hi = end("max", axis.domain.map(|(_, hi)| hi));
        let index = equiwidth_bin_index(&bin_space_expr(&column, axis.curve), &lo, &hi, bins);
        let middle = format!("({lo} + ({index} + 0.5) * ({hi} - {lo}) / {bins})");
        format!(
            "CAST({} AS DOUBLE)",
            from_bin_space_expr(&middle, axis.curve)
        )
    };
    let named: Vec<String> = groups.iter().map(|group| quoted_name(group)).collect();
    let keys = named
        .iter()
        .chain(std::iter::once(&column))
        .map(|key| (key.clone(), SortDir::Asc))
        .collect();
    QueryPlan::Order {
        input: Box::new(QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Filter {
                input: Box::new(QueryPlan::Source {
                    table: table.to_string(),
                }),
                predicate: Predicate::Expr(filter),
            }),
            group_by: std::iter::once(format!("{centre} AS {column}"))
                .chain(named)
                .collect(),
            aggregates: vec![density_count_expr()],
        }),
        keys,
    }
}

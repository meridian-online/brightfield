//! Adds up the rows of a stacked bar or area, for a table too large to draw row
//! by row.
//!
//! A bar over rows that share a category ends at their total, and an area split
//! into series ends, at each place along it, at theirs. Past the number
//! of marks the renderer can draw, a row-level mark is sampled, and a sampled
//! stack would end short of the total by the rows it left out.
//! [`BarSumPass`] replaces the rows with one row for each part of a stack that
//! looks different, carrying that part's sum, so the stack still ends at its
//! total.

use brightfield_spec::analysis::{stacked_area, stacked_rows, StackedRows, SELECTED_COLUMN};
use brightfield_spec::ast::{Mark, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::{MarkFacets, NumberOrColumn};
use brightfield_spec::transform::computed_column;
use brightfield_spec::vocab::is_colour_literal;

use crate::binding::ParamValues;
use crate::ir::{AggregateExpr, Predicate, QueryPlan, SortDir};
use crate::lower::quoted_name;
use crate::passes::Pass;

/// The row's place in the order the plan returned it, so that the sums come
/// back in the order their first rows did. A band takes its categories in that
/// order and a stack its colours.
const ROW_COL: &str = "__bf_bar_row";
/// Whether the row's value is below zero. Rows below zero stack downwards from
/// the baseline, apart from the ones above it.
const BELOW_COL: &str = "__bf_bar_below";
/// The row's value as a `DOUBLE`.
const VALUE_COL: &str = "__bf_bar_value";

/// Sums a stacked mark's rows over its category and the columns that change how
/// a row is drawn. Runs last, over every filter the mark's rows take.
#[derive(Debug, Clone)]
pub struct BarSumPass {
    /// The category column, then each other column the sums are kept apart by.
    keys: Vec<String>,
    /// The column summed, which is also the name the sum comes back under.
    value: String,
}

impl BarSumPass {
    /// The pass for `mark`, or `None` when it does not stack its
    /// rows, or when the column it stacks also gives its category, panel or colour.
    ///
    /// `params` are the values the params hold now: an `opacity: $p` whose
    /// param names a column keeps that column's values apart. `facets` are the
    /// columns the mark is split into small multiples by, since a stack starts
    /// again in each panel.
    #[must_use]
    pub fn for_mark(
        mark: &Mark,
        params: Option<&ParamValues>,
        facets: &MarkFacets,
    ) -> Option<Self> {
        if brightfield_spec::layout::resolve_mark_filter(mark).is_some() {
            return None;
        }
        let StackedRows { band, value, .. } = stacked_rows(mark, params)?;
        let mut keys = vec![band];
        for facet in facets.columns() {
            if !keys.iter().any(|key| key == facet) {
                keys.push(facet.to_string());
            }
        }
        // `z` splits an area into its series, and does nothing to a bar.
        let series = stacked_area(mark, params).map(|_| "z");
        for channel in series.into_iter().chain([
            "fill",
            "stroke",
            "opacity",
            "fillOpacity",
            "strokeOpacity",
            "strokeWidth",
        ]) {
            let written = match mark.options.get(channel) {
                Some(ValueOrParamRef::Value(value)) => Some(value),
                Some(ValueOrParamRef::Param(param)) => params.and_then(|p| p.get(&param.0)),
                None => None,
            };
            let name = match (channel, written) {
                (_, Some(SpecValue::Transform(_))) => Some(computed_column(channel)),
                ("z", Some(SpecValue::String(name))) => Some(name.clone()),
                ("fill" | "stroke", Some(SpecValue::String(name))) => {
                    (!is_colour_literal(name)).then(|| name.clone())
                }
                ("z" | "fill" | "stroke", _) => None,
                (_, Some(value)) => match NumberOrColumn::read(value) {
                    Some(NumberOrColumn::Column(name)) => Some(name),
                    _ => None,
                },
                _ => None,
            };
            keys.extend(name.filter(|name| !keys.contains(name)));
        }
        (!keys.contains(&value)).then_some(Self { keys, value })
    }
}

/// Whether `plan` carries the highlight's per-row membership column, which
/// parts of a bar are then kept apart by.
fn projects_membership(plan: &QueryPlan) -> bool {
    match plan {
        QueryPlan::Projection { input, columns } => {
            columns
                .iter()
                .any(|c| c.ends_with(&format!(" AS {SELECTED_COLUMN}")))
                || projects_membership(input)
        }
        QueryPlan::Filter { input, .. }
        | QueryPlan::Order { input, .. }
        | QueryPlan::Limit { input, .. } => projects_membership(input),
        _ => false,
    }
}

impl Pass for BarSumPass {
    fn apply(&self, plan: QueryPlan) -> QueryPlan {
        let value = quoted_name(&self.value);
        let mut group_by: Vec<String> = self.keys.iter().map(|k| quoted_name(k)).collect();
        if projects_membership(&plan) {
            group_by.push(SELECTED_COLUMN.to_string());
        }
        group_by.push(BELOW_COL.to_string());
        // Rows with no category are not drawn, and their sum would stretch the
        // value axis past the bars that are.
        let drawn = QueryPlan::Filter {
            input: Box::new(plan),
            predicate: Predicate::Expr(format!("{} IS NOT NULL", group_by[0])),
        };
        let rows = QueryPlan::Projection {
            input: Box::new(drawn),
            columns: vec![
                "*".to_string(),
                format!("CAST({value} AS DOUBLE) AS {VALUE_COL}"),
                format!("CAST({value} AS DOUBLE) < 0 AS {BELOW_COL}"),
                format!("row_number() OVER () AS {ROW_COL}"),
            ],
        };
        QueryPlan::Order {
            input: Box::new(QueryPlan::Aggregation {
                input: Box::new(rows),
                group_by,
                aggregates: vec![
                    // A value that is not a number has no height, and one in a
                    // sum would leave the whole bar without one.
                    AggregateExpr::Raw(format!(
                        "SUM({VALUE_COL}) FILTER (WHERE isfinite({VALUE_COL})) AS {value}"
                    )),
                    AggregateExpr::Raw(format!("MIN({ROW_COL}) AS {ROW_COL}")),
                ],
            }),
            keys: vec![(ROW_COL.to_string(), SortDir::Asc)],
        }
    }
}

#[cfg(test)]
mod tests {
    use brightfield_spec::{parse_spec, Format};

    use super::*;
    use crate::emit::collect_marks;

    /// The columns the sums of `mark` are kept apart by.
    fn keys(mark: &str) -> Option<Vec<String>> {
        let yaml = format!("plot:\n  - {{ data: {{ from: t }}, {mark} }}\n");
        let spec = parse_spec(&yaml, Format::Yaml).expect("it parses").spec;
        let marks = collect_marks(&spec);
        BarSumPass::for_mark(marks[0], None, &MarkFacets::default()).map(|pass| pass.keys)
    }

    #[test]
    fn a_width_in_pixels_is_no_column_to_keep_sums_apart_by() {
        let bar = "mark: barY, x: k, y: v, strokeWidth";
        assert_eq!(keys(&format!("{bar}: 2px")), Some(vec!["k".to_string()]));
        let by_column = Some(vec!["k".to_string(), "n".to_string()]);
        assert_eq!(keys(&format!("{bar}: n")), by_column);
    }

    #[test]
    fn an_area_is_summed_by_place_and_series_when_it_stacks() {
        let split = |by: &str| Some(vec!["day".to_string(), by.to_string()]);
        assert_eq!(keys("mark: areaY, x: day, y: v, fill: c"), split("c"));
        assert_eq!(keys("mark: areaX, x: v, y: day, z: c"), split("c"));
        assert_eq!(keys("mark: areaY, x: day, y: v, z: red"), split("red"));
        assert_eq!(
            keys("mark: areaY, x: day, y: v, z: { sql: upper(c) }"),
            split("__bf_ch_z")
        );
        assert_eq!(keys("mark: areaY, x: day, y: v, fill: red"), None);
        assert_eq!(keys("mark: areaY, x: day, y: v, fill: c, z: null"), None);
    }

    #[test]
    fn stacked_bar_with_mark_filter_declines_bar_sum_pass() {
        let plain = parse_spec(
            "plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: val\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let filtered = parse_spec(
            "plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: val\n    filter: active\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let plain_mark = crate::emit::collect_marks(&plain)[0];
        let filtered_mark = crate::emit::collect_marks(&filtered)[0];
        assert!(BarSumPass::for_mark(plain_mark, None, &MarkFacets::default()).is_some());
        assert!(BarSumPass::for_mark(filtered_mark, None, &MarkFacets::default()).is_none());
    }
}

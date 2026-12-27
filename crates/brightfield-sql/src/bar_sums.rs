//! Adds up the rows of a stacked bar, for a table too large to draw row by row.
//!
//! A bar over rows that share a category ends at their total. Past the number
//! of marks the renderer can draw, a row-level mark is sampled, and a sampled
//! stack would end short of the total by the rows it left out.
//! [`BarSumPass`] replaces the rows with one row for each part of a bar that
//! looks different, carrying that part's sum, so the bar still ends at its
//! total.

use brightfield_spec::analysis::{stacked_bar, StackedBar, SELECTED_COLUMN};
use brightfield_spec::ast::{Mark, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::MarkFacets;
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

/// Sums a stacked bar's rows over its category and the columns that change how
/// a row is drawn. Runs last, over every filter the mark's rows take.
#[derive(Debug, Clone)]
pub struct BarSumPass {
    /// The category column, then each other column the sums are kept apart by.
    keys: Vec<String>,
    /// The column summed, which is also the name the sum comes back under.
    value: String,
}

impl BarSumPass {
    /// The pass for `mark`, or `None` when it is not a bar that stacks its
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
        let StackedBar { band, value } = stacked_bar(mark)?;
        let mut keys = vec![band];
        for facet in facets.columns() {
            if !keys.iter().any(|key| key == facet) {
                keys.push(facet.to_string());
            }
        }
        for channel in ["fill", "stroke", "opacity"] {
            let written = match mark.options.get(channel) {
                Some(ValueOrParamRef::Value(value)) => Some(value),
                Some(ValueOrParamRef::Param(param)) => params.and_then(|p| p.get(&param.0)),
                None => None,
            };
            if matches!(written, Some(SpecValue::Transform(_))) {
                keys.push(computed_column(channel));
                continue;
            }
            let Some(SpecValue::String(name)) = written else {
                continue;
            };
            let constant = match channel {
                "opacity" => name.trim().parse::<f64>().is_ok(),
                _ => is_colour_literal(name),
            };
            if !constant && !keys.contains(name) {
                keys.push(name.clone());
            }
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
    use super::*;
    use brightfield_spec::{parse_spec, Format};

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

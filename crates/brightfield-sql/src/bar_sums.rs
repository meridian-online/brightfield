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

use brightfield_spec::analysis::{
    stacked_area, stacked_rect, stacked_rows, StackedRows, SELECTED_COLUMN,
};
use brightfield_spec::ast::{Mark, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::{
    mark_row_select, read_sort_spec, read_stack_order, MarkFacets, NumberOrColumn, SortSpec,
    StackOffset,
};
use brightfield_spec::transform::{channel_output, computed_column};
use brightfield_spec::vocab::{is_colour_literal, MarkKind};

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

/// Whether the readout of `mark` is of its rows one by one, which a sum of them
/// would lose.
fn reads_out_its_rows(mark: &Mark) -> bool {
    ["title", "tip", "channels"].iter().any(|key| {
        let silent = matches!(
            mark.options.get(*key),
            None | Some(ValueOrParamRef::Value(
                SpecValue::Null | SpecValue::Bool(false)
            ))
        );
        !silent
    })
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
        plot_offset: StackOffset,
    ) -> Option<Self> {
        if brightfield_spec::layout::resolve_mark_filter(mark).is_some()
            || mark_row_select(mark, params).is_some()
            || reads_out_its_rows(mark)
        {
            return None;
        }
        let is_stacked_rect = stacked_rect(mark, params, plot_offset).is_some();
        if is_stacked_rect && mark.options.contains_key("interval") {
            return None;
        }
        let StackedRows { band, value, .. } = stacked_rows(mark, params, plot_offset)?;
        let mut keys = vec![band];
        // Unbinned stacked rects with explicit span bounds (`x1`/`x2` on
        // `rectY`, `y1`/`y2` on `rectX`) must keep both bound columns so
        // distinct spans are not collapsed together.
        if is_stacked_rect {
            let span_keys = match mark.kind {
                MarkKind::Rect | MarkKind::RectY => ["x1", "x2"],
                MarkKind::RectX => ["y1", "y2"],
                _ => unreachable!("stacked_rect only matches Rect, RectX, and RectY"),
            };
            for span_key in span_keys {
                let aggregated = matches!(
                    mark.options.get(span_key),
                    Some(ValueOrParamRef::Value(SpecValue::Transform(t))) if t.expr.aggregates()
                );
                if aggregated {
                    continue;
                }
                if let Some(output) = channel_output(mark, span_key) {
                    if !keys.contains(&output.column) {
                        keys.push(output.column);
                    }
                }
            }
        }
        for facet in facets.columns() {
            if !keys.iter().any(|key| key == facet) {
                keys.push(facet.to_string());
            }
        }
        // `z` splits areas, bars, and unbinned stacked rects into series, and
        // `order` may name a column whose row values control stack ordering.
        for channel in [
            "z",
            "fill",
            "stroke",
            "opacity",
            "fillOpacity",
            "strokeOpacity",
            "strokeWidth",
            "order",
        ] {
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
                ("order", Some(value)) => {
                    read_stack_order(value).and_then(|o| o.column().map(str::to_string))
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
        if stacked_area(mark, params).is_some() {
            let written_sort = match mark.options.get("sort") {
                Some(ValueOrParamRef::Value(v)) => Some(v),
                Some(ValueOrParamRef::Param(p)) => params.and_then(|held| held.get(&p.0)),
                None => None,
            };
            if let Some(sort) = written_sort.and_then(read_sort_spec) {
                let unkept = match sort {
                    SortSpec::Column { name, .. } => !keys.contains(&name),
                    SortSpec::Channel { channel, .. } => {
                        channel_output(mark, &channel).is_some_and(|o| !keys.contains(&o.column))
                    }
                    SortSpec::None => false,
                };
                if unkept {
                    return None;
                }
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
    use brightfield_spec::{parse_spec, Format};

    use super::*;
    use crate::emit::collect_marks;

    /// The columns the sums of `mark` are kept apart by.
    fn keys(mark: &str) -> Option<Vec<String>> {
        let yaml = format!("plot:\n  - {{ data: {{ from: t }}, {mark} }}\n");
        let spec = parse_spec(&yaml, Format::Yaml).expect("it parses").spec;
        let marks = collect_marks(&spec);
        BarSumPass::for_mark(marks[0], None, &MarkFacets::default(), StackOffset::None)
            .map(|pass| pass.keys)
    }

    #[test]
    fn a_width_in_pixels_is_no_column_to_keep_sums_apart_by() {
        let bar = "mark: barY, x: k, y: v, strokeWidth";
        assert_eq!(keys(&format!("{bar}: 2px")), Some(vec!["k".to_string()]));
        let by_column = Some(vec!["k".to_string(), "n".to_string()]);
        assert_eq!(keys(&format!("{bar}: n")), by_column);
    }

    /// A sum of the rows would lose the title each of them has.
    #[test]
    fn a_bar_that_reads_out_its_rows_keeps_them() {
        let bar = "mark: barY, x: k, y: v";
        for readout in ["title: n", "tip: true", "channels: { N: n }"] {
            assert_eq!(keys(&format!("{bar}, {readout}")), None, "{readout}");
        }
        for silent in ["tip: false", "title: null"] {
            assert!(keys(&format!("{bar}, {silent}")).is_some(), "{silent}");
        }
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
        assert!(
            BarSumPass::for_mark(plain_mark, None, &MarkFacets::default(), StackOffset::None)
                .is_some()
        );
        assert!(BarSumPass::for_mark(
            filtered_mark,
            None,
            &MarkFacets::default(),
            StackOffset::None
        )
        .is_none());
    }

    #[test]
    fn bar_sum_pass_handles_bar_z_order_interval_select_and_rect_span_bounds() {
        assert_eq!(
            keys("mark: barY, x: cat, y: val, z: series"),
            Some(vec!["cat".to_string(), "series".to_string()])
        );
        assert_eq!(
            keys("mark: barY, x: cat, y: val, order: weight_col"),
            Some(vec!["cat".to_string(), "weight_col".to_string()])
        );
        assert_eq!(
            keys("mark: barY, x: cat, y: val, order: sum"),
            Some(vec!["cat".to_string()])
        );
        assert_eq!(keys("mark: barY, x: cat, y: val, interval: 2"), None);
        assert_eq!(keys("mark: barY, x: cat, y: val, select: maxY"), None);
        assert_eq!(
            keys("mark: rectY, x1: lo, x2: hi, y: val, fill: series"),
            Some(vec![
                "lo".to_string(),
                "hi".to_string(),
                "series".to_string()
            ])
        );
        assert_eq!(
            keys("mark: rectY, x1: lo, x2: hi, y: val, fill: series, interval: 2"),
            None
        );
        // An interval-stacked rect with a plain band cannot group by raw band.
        assert_eq!(
            keys("mark: rectY, x: ts, interval: day, y: val, fill: series"),
            None
        );
        // A stacked area sorted by a column outside the sum keys skips BarSumPass,
        // while sorting by an already-kept column (such as the band) stays summed.
        assert_eq!(
            keys("mark: areaY, x: day, y: val, fill: series, sort: seq"),
            None
        );
        assert_eq!(
            keys("mark: areaY, x: day, y: val, fill: series, sort: day"),
            Some(vec!["day".to_string(), "series".to_string()])
        );

        // `$param` on `order:` resolves through `params`.
        let param_spec = parse_spec(
            "params: { ord: weight_col }\nplot:\n  - { data: { from: t }, mark: barY, x: cat, y: val, order: $ord }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let marks = collect_marks(&param_spec);
        let mut params = ParamValues::new();
        params.insert(
            "ord".to_string(),
            SpecValue::String("weight_col".to_string()),
        );
        assert_eq!(
            BarSumPass::for_mark(
                marks[0],
                Some(&params),
                &MarkFacets::default(),
                StackOffset::None,
            )
            .map(|pass| pass.keys),
            Some(vec!["cat".to_string(), "weight_col".to_string()])
        );

        // Descending built-in orders (`-sum`, `-value`) do not invent a fake
        // column key, while descending column orders (`-weight_col`) group by
        // the unprefixed column name.
        assert_eq!(
            keys("mark: barY, x: cat, y: val, fill: series, order: -sum"),
            Some(vec!["cat".to_string(), "series".to_string()])
        );
        assert_eq!(
            keys("mark: barY, x: cat, y: val, fill: series, order: -value"),
            Some(vec!["cat".to_string(), "series".to_string()])
        );
        assert_eq!(
            keys("mark: barY, x: cat, y: val, fill: series, order: -weight_col"),
            Some(vec![
                "cat".to_string(),
                "series".to_string(),
                "weight_col".to_string()
            ])
        );
    }
}

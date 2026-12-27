//! Navigation filter pass — inserts BETWEEN predicates for the visible extent.
//!
//! When the user pans or zooms, the UI layer computes a ViewExtent with the
//! new domain bounds. This pass injects a `Filter` node into the QueryPlan
//! for each navigable axis, restricting data to the visible range.
//!
//! The pass receives plain column-name + (min, max) pairs — it does NOT
//! depend on `brightfield-render` or `ViewExtent`. The caller (engine layer)
//! translates ViewExtent into these primitives.
//!
//! # Where the predicate goes, and why it is not always the top
//!
//! A navigation gesture and a brush have to mean the same thing on an
//! aggregating mark: both scope the data the aggregate is computed FROM. Wrap
//! a density plan's finished `GROUP BY` in a filter and the bins outside the
//! view disappear while every surviving bin keeps the count it had at full
//! extent — a picture that looks zoomed and is arithmetically the old one. So
//! this pass resolves each axis to one of three placements
//! ([`axis_pushdown`]):
//!
//! - [`Pushdown::Top`] — no aggregation in the plan. The mark draws rows, and
//!   filtering its rows is the whole of what navigation means.
//! - [`Pushdown::UnderGroupBy`] — the axis's column is a grouping key, so the
//!   same column exists in the aggregation's INPUT. The filter goes beneath the
//!   `GROUP BY`, exactly where the selection path puts a brush's predicate, and
//!   the aggregate is recomputed over the visible range.
//! - [`Pushdown::Decline`] — the axis's column is produced BY the aggregate
//!   (`count(*) AS …`), or the plan is a scalar aggregate with no grouping keys
//!   at all. There is no such column below the `GROUP BY` to filter on, and
//!   filtering above would drop finished bins by their own height, which is not
//!   what "show me this range" means. A mark whose channel holds a window over
//!   the grouped rows, a running total or a rank, is declined too: over the
//!   groups in view alone it has other values. The axis is dropped: nothing is
//!   emitted for it, the mark still draws, and the scale override crops it
//!   visually.
//!
//! Declining is a BAIL, not an error. A navigation gesture must never take a
//! chart down.
//!
//! # A bail has to be SAID, because the picture will not say it
//!
//! A declined axis leaves the mark's SQL byte-identical to the one it ran at
//! full extent. Put such a mark in a plot beside a row-drawing one — which
//! `examples/regression.yaml` does, a `regressionY` over a `dot` on the same
//! two columns — and one zoom produces a picture whose two halves describe
//! different data: ten points on screen under an ordinary-least-squares fit
//! computed from fifteen, spanning an x range wider than the frame. Nothing in
//! the drawing distinguishes that from a fit over the ten.
//!
//! So [`NavigationFilterPass::declined`] is not diagnostics. It is the only
//! signal that exists for the case, and it has a production consumer:
//! `Session::declined_navigation` resolves it against the very plan the emitter
//! passes here, and the chart pane rails the answer for as long as the plot is
//! held at the extent. Removing that path does not make the chart wrong — it
//! makes the chart wrong *and silent*, which is the state this pass was written
//! in and the reason this paragraph exists.

use crate::cube::find_top_level_as;
use crate::ir::{AggregateExpr, Predicate, QueryPlan, ScalarValue};
use crate::lower::quoted_name;
use crate::passes::Pass;

/// A filter specification for one axis: column name and domain bounds.
#[derive(Debug, Clone)]
pub struct AxisFilter {
    /// Column name to filter on.
    pub column: String,
    /// Inclusive lower bound.
    pub min: f64,
    /// Inclusive upper bound.
    pub max: f64,
    /// What the column holds, which decides how the bounds are written.
    pub kind: AxisKind,
}

/// What a navigated axis's column holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AxisKind {
    /// Numbers, compared as they are.
    #[default]
    Number,
    /// Dates or times, whose bounds are microseconds: DuckDB compares no date
    /// with a number.
    Time {
        /// Whether they carry a time zone. A bound without one would be read in
        /// the session's own zone.
        zoned: bool,
    },
}

impl AxisFilter {
    /// The bounds as the axis's own column is compared with them.
    fn bounds(&self) -> (ScalarValue, ScalarValue) {
        let (lo, hi) = (self.min.floor() as i64, self.max.ceil() as i64);
        match self.kind {
            AxisKind::Number => (ScalarValue::Float(self.min), ScalarValue::Float(self.max)),
            AxisKind::Time { zoned: false } => (
                ScalarValue::TimestampMicros(lo),
                ScalarValue::TimestampMicros(hi),
            ),
            AxisKind::Time { zoned: true } => (
                ScalarValue::TimestampTzMicros(lo),
                ScalarValue::TimestampTzMicros(hi),
            ),
        }
    }
}

/// Where one axis's navigation predicate can honestly go in a lowered plan.
///
/// See the module docs for why the three cases exist. Resolved by
/// [`axis_pushdown`], which is pure and takes the plan it will be applied to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pushdown {
    /// Wrap the plan — a row-drawing mark filters its own rows.
    Top,
    /// Insert beneath the aggregation, so the aggregate is RECOMPUTED over the
    /// visible range (bit-for-bit the placement a brush's predicate gets).
    UnderGroupBy,
    /// Nowhere honest — the column is an aggregate OUTPUT. Emit nothing for
    /// this axis.
    Decline,
}

/// Resolve where `column`'s navigation predicate belongs in `plan`.
///
/// Walks the structural wrappers a lowered mark plan puts above its
/// aggregation (`ORDER BY`, `LIMIT`, the highlight `Projection`, a selection
/// `Filter`) looking for the aggregation itself. A plan with none is
/// [`Pushdown::Top`]. A plan whose aggregation groups by this column is
/// [`Pushdown::UnderGroupBy`]. Anything else that aggregates is
/// [`Pushdown::Decline`].
#[must_use]
pub fn axis_pushdown(plan: &QueryPlan, column: &str) -> Pushdown {
    match plan {
        QueryPlan::Order { input, .. }
        | QueryPlan::Limit { input, .. }
        | QueryPlan::RankBands { input, .. }
        | QueryPlan::Projection { input, .. }
        | QueryPlan::Filter { input, .. } => axis_pushdown(input, column),
        QueryPlan::Aggregation {
            input,
            group_by,
            aggregates,
        } => {
            if aggregates.iter().any(runs_over_groups) {
                return Pushdown::Decline;
            }
            // A computed channel's column is not one of the source's, so a key
            // worked out in the grouping itself leaves nothing beneath it for
            // a predicate to name.
            let in_scope =
                !brightfield_spec::transform::is_computed_column(column) || computes(input, column);
            if in_scope && group_by.iter().any(|expr| group_key_provides(expr, column)) {
                Pushdown::UnderGroupBy
            } else {
                Pushdown::Decline
            }
        }
        // A scalar aggregate has no grouping keys at all — every output column
        // is an aggregate, so there is nothing a navigation extent can name.
        QueryPlan::AggregateScalar { .. } => Pushdown::Decline,
        // Shapes with grouped rows attached: the result's columns are the
        // shapes' and the aggregates', never a row-level column an extent
        // could name.
        QueryPlan::AttachShapes { .. } => Pushdown::Decline,
        // A cell is a whole number, not a value of the column.
        QueryPlan::PixelGrid { .. } => Pushdown::Decline,
        // Inline rows carried on a mark (e.g. frame-anchored annotation labels)
        // are literal mark data, never filtered by a plot navigation viewport.
        QueryPlan::InlineRows { .. } | QueryPlan::Singleton { .. } => Pushdown::Decline,
        _ => Pushdown::Top,
    }
}

/// Whether an output is a channel's own window over the grouped rows, a running
/// total or a rank: over fewer groups it has other values, so a pan would
/// change it. The edges of a stack are windows too, each within one bar, and
/// are worked out again over the rows in view.
fn runs_over_groups(output: &AggregateExpr) -> bool {
    let AggregateExpr::Raw(text) = output else {
        return false;
    };
    find_top_level_as(text).is_some_and(|at| {
        let column = text[at + 4..].trim().trim_matches('"');
        brightfield_spec::transform::is_computed_column(column)
            && brightfield_spec::transform::text_has_window(&text[..at])
    })
}

/// Whether the rows of `plan` have a computed channel's `column`.
fn computes(plan: &QueryPlan, column: &str) -> bool {
    match plan {
        QueryPlan::Compute { input, columns, .. } => {
            columns.iter().any(|expr| group_key_provides(expr, column)) || computes(input, column)
        }
        QueryPlan::Filter { input, .. } => computes(input, column),
        _ => false,
    }
}

/// Whether `plan` is a pixel grid already cut to the range `filter` names. Where
/// the plot writes an axis's ends the grid is lowered over the navigated range
/// in their place, so it holds no rows from outside the view although the pass
/// adds nothing to it.
fn grid_spans(plan: &QueryPlan, filter: &AxisFilter) -> bool {
    match plan {
        QueryPlan::Order { input, .. }
        | QueryPlan::Limit { input, .. }
        | QueryPlan::Projection { input, .. }
        | QueryPlan::Filter { input, .. } => grid_spans(input, filter),
        QueryPlan::PixelGrid { grid, .. } => {
            let ends = Some((filter.min.to_string(), filter.max.to_string()));
            let column = quoted_name(&filter.column);
            [&grid.x, &grid.y].into_iter().any(|axis| {
                (axis.column == column || axis.column == filter.column) && axis.ends == ends
            })
        }
        _ => false,
    }
}

/// Whether a `GROUP BY` expression makes `column` available as a grouping key.
///
/// Two shapes reach here, and both are produced by the lowerers rather than
/// guessed at: a bare quoted column (`"day"`, the categorical cell path) and a
/// computed expression aliased BACK to the channel's column name
/// (`floor(…) AS "latency"`, every binning path — the alias is deliberately the
/// source column's own name so scale inference treats a bin centre like any
/// positional column). In both cases the source column exists in the
/// aggregation's input, which is what makes the push-down legal.
fn group_key_provides(expr: &str, column: &str) -> bool {
    let quoted = quoted_name(column);
    let trimmed = expr.trim();
    if trimmed == quoted || trimmed == column {
        return true;
    }
    match find_top_level_as(trimmed) {
        Some(at) => {
            let alias = trimmed[at + 4..].trim();
            alias == quoted || alias == column
        }
        None => false,
    }
}

/// Insert `predicate` immediately beneath the plan's aggregation, descending
/// through the structural wrappers above it.
///
/// Only called when [`axis_pushdown`] resolved [`Pushdown::UnderGroupBy`], so
/// an aggregation is present by construction; the fallthrough returns the plan
/// untouched rather than inventing a placement.
fn insert_under_aggregation(plan: QueryPlan, predicate: Predicate) -> QueryPlan {
    match plan {
        QueryPlan::Order { input, keys } => QueryPlan::Order {
            input: Box::new(insert_under_aggregation(*input, predicate)),
            keys,
        },
        QueryPlan::Limit {
            input,
            limit,
            offset,
        } => QueryPlan::Limit {
            input: Box::new(insert_under_aggregation(*input, predicate)),
            limit,
            offset,
        },
        QueryPlan::Projection { input, columns } => QueryPlan::Projection {
            input: Box::new(insert_under_aggregation(*input, predicate)),
            columns,
        },
        QueryPlan::Filter {
            input,
            predicate: outer,
        } => QueryPlan::Filter {
            input: Box::new(insert_under_aggregation(*input, predicate)),
            predicate: outer,
        },
        QueryPlan::Aggregation {
            input,
            group_by,
            aggregates,
        } => QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Filter { input, predicate }),
            group_by,
            aggregates,
        },
        other => other,
    }
}

/// Pass that inserts Filter nodes for the visible navigation extent.
///
/// Constructed with zero or more axis filters. Each axis resolves its own
/// placement through [`axis_pushdown`]; an axis that resolves to
/// [`Pushdown::Decline`] contributes nothing.
///
/// When no axis filters are present, the pass is a no-op (identity).
#[derive(Debug, Clone)]
pub struct NavigationFilterPass {
    filters: Vec<AxisFilter>,
}

impl NavigationFilterPass {
    /// Create a new pass with the given axis filters.
    pub fn new(filters: Vec<AxisFilter>) -> Self {
        Self { filters }
    }

    /// Create a pass from optional x/y axis specifications.
    ///
    /// Both axes are taken as numbers. The engine layer builds its filters with
    /// [`Self::new`], which says what each axis holds.
    pub fn from_extents(x: Option<(&str, f64, f64)>, y: Option<(&str, f64, f64)>) -> Self {
        let mut filters = Vec::new();
        if let Some((col, min, max)) = x {
            filters.push(AxisFilter {
                column: col.to_string(),
                min,
                max,
                kind: AxisKind::Number,
            });
        }
        if let Some((col, min, max)) = y {
            filters.push(AxisFilter {
                column: col.to_string(),
                min,
                max,
                kind: AxisKind::Number,
            });
        }
        Self { filters }
    }

    /// The axes this pass would emit nothing for against `plan` — the bail
    /// list, exposed so a caller can say so rather than let a gesture look
    /// applied when it was not.
    ///
    /// Answer it against the plan the pass is actually applied to
    /// ([`plan_for_mark`](crate::emit::plan_for_mark)), never against a
    /// re-derivation of it: the whole value here is that the report and the
    /// emission cannot disagree.
    #[must_use]
    pub fn declined(&self, plan: &QueryPlan) -> Vec<String> {
        self.filters
            .iter()
            .filter(|f| axis_pushdown(plan, &f.column) == Pushdown::Decline)
            .filter(|f| !grid_spans(plan, f))
            .map(|f| f.column.clone())
            .collect()
    }

    /// The axes this pass DOES push beneath the `GROUP BY` of `plan`, expressed
    /// as structured [`Predicate::Interval`] clauses — the key derivation the
    /// automatic pre-aggregation layer builds a *navigation* cube from.
    ///
    /// A cube keys off a structured clause, and an extent already is one. What
    /// this function exists to get right is **which** axes may enter it, because
    /// a cube whose active dimensions do not match the predicate the emitter
    /// actually lands would serve a different row set under the same SQL — the
    /// one failure mode in this area worse than a slow query.
    ///
    /// So each axis is resolved through the same [`axis_pushdown`] the emission
    /// uses, against the same plan, and the three answers are treated
    /// differently:
    ///
    /// - [`Pushdown::UnderGroupBy`] — the predicate filters the aggregation's
    ///   INPUT rows, which is exactly what an active cube dimension filters.
    ///   The axis becomes a clause.
    /// - [`Pushdown::Decline`] — the pass emits nothing for this axis, so the
    ///   cube must not filter on it either. Dropped, silently, the same way the
    ///   emission drops it.
    /// - [`Pushdown::Top`] — the predicate would wrap the FINISHED plan, which
    ///   is not what an active dimension does. A row-level plan (the only shape
    ///   that resolves this way today) decomposes into no cube at all, so this
    ///   is unreachable in practice; it returns `None` for the whole pass rather
    ///   than dropping one axis, because a mix of placements is the shape that
    ///   would silently under-filter, and bailing costs nothing but a direct
    ///   query.
    ///
    /// `None` also when no axis pushes down — there is nothing for a cube to be
    /// keyed on, and the caller runs the direct query.
    ///
    /// Answer it against the plan the pass is applied to
    /// ([`plan_for_mark`](crate::emit::plan_for_mark)), for the same reason
    /// [`Self::declined`] must be.
    #[must_use]
    pub fn cube_active_clauses(&self, plan: &QueryPlan) -> Option<Vec<Predicate>> {
        let mut out = Vec::with_capacity(self.filters.len());
        for f in &self.filters {
            match axis_pushdown(plan, &f.column) {
                // The quoting matches `Pass::apply`'s predicate exactly, and both
                // write the bounds `AxisFilter::bounds` gives. The two forms render
                // byte-identically; `a_cube_clause_renders_exactly_what_the_pass_emits`
                // holds them to it.
                Pushdown::UnderGroupBy => {
                    let (lo, hi) = f.bounds();
                    out.push(Predicate::Interval {
                        column: quoted_name(&f.column),
                        lo,
                        hi,
                        meta: None,
                    });
                }
                Pushdown::Decline => {}
                Pushdown::Top => return None,
            }
        }
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    }
}

impl Pass for NavigationFilterPass {
    fn apply(&self, plan: QueryPlan) -> QueryPlan {
        let mut result = plan;
        for filter in &self.filters {
            let quoted = quoted_name(&filter.column);
            let (lo, hi) = filter.bounds();
            let predicate = Predicate::And(vec![
                Predicate::Expr(format!("{quoted} >= {}", lo.to_sql_literal())),
                Predicate::Expr(format!("{quoted} <= {}", hi.to_sql_literal())),
            ]);
            result = match axis_pushdown(&result, &filter.column) {
                Pushdown::Top => QueryPlan::Filter {
                    input: Box::new(result),
                    predicate,
                },
                Pushdown::UnderGroupBy => insert_under_aggregation(result, predicate),
                // The bail: this axis names an aggregate output. Emit nothing
                // rather than a predicate that would either fail to bind below
                // the GROUP BY or silently drop finished bins above it.
                Pushdown::Decline => result,
            };
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source_plan() -> QueryPlan {
        QueryPlan::Source {
            table: "flights".to_string(),
        }
    }

    #[test]
    fn empty_filters_is_identity() {
        let pass = NavigationFilterPass::new(vec![]);
        let plan = source_plan();
        let result = pass.apply(plan.clone());
        assert_eq!(result, plan);
    }

    #[test]
    fn x_only_inserts_one_filter() {
        let pass = NavigationFilterPass::from_extents(Some(("x", 2.0, 4.0)), None);
        let result = pass.apply(source_plan());

        match &result {
            QueryPlan::Filter { input, predicate } => {
                // Input should be the original source.
                assert!(matches!(input.as_ref(), QueryPlan::Source { .. }));
                // Predicate should be AND of two conditions on "x".
                let pred_str = format!("{predicate}");
                assert!(pred_str.contains("\"x\" >= 2"), "got: {pred_str}");
                assert!(pred_str.contains("\"x\" <= 4"), "got: {pred_str}");
            }
            other => panic!("expected Filter, got: {other:?}"),
        }
    }

    #[test]
    fn y_only_inserts_one_filter() {
        let pass = NavigationFilterPass::from_extents(None, Some(("y", 10.0, 50.0)));
        let result = pass.apply(source_plan());

        match &result {
            QueryPlan::Filter { predicate, .. } => {
                let pred_str = format!("{predicate}");
                assert!(pred_str.contains("\"y\" >= 10"), "got: {pred_str}");
                assert!(pred_str.contains("\"y\" <= 50"), "got: {pred_str}");
            }
            other => panic!("expected Filter, got: {other:?}"),
        }
    }

    #[test]
    fn both_axes_inserts_two_nested_filters() {
        let pass =
            NavigationFilterPass::from_extents(Some(("x", 1.0, 3.0)), Some(("y", 10.0, 30.0)));
        let result = pass.apply(source_plan());

        // Outermost should be y filter (applied second).
        match &result {
            QueryPlan::Filter { input, predicate } => {
                let outer_pred = format!("{predicate}");
                assert!(
                    outer_pred.contains("\"y\""),
                    "outer should be y filter, got: {outer_pred}"
                );

                // Inner should be x filter.
                match input.as_ref() {
                    QueryPlan::Filter {
                        input: inner_input,
                        predicate: inner_pred,
                    } => {
                        let inner_pred_str = format!("{inner_pred}");
                        assert!(
                            inner_pred_str.contains("\"x\""),
                            "inner should be x filter, got: {inner_pred_str}"
                        );
                        assert!(matches!(inner_input.as_ref(), QueryPlan::Source { .. }));
                    }
                    other => panic!("expected inner Filter, got: {other:?}"),
                }
            }
            other => panic!("expected outer Filter, got: {other:?}"),
        }
    }

    #[test]
    fn predicate_uses_column_names_from_channel_map() {
        // Simulate ChannelMap providing "timestamp" for x and "price" for y.
        let pass = NavigationFilterPass::from_extents(
            Some(("timestamp", 1000.0, 2000.0)),
            Some(("price", 50.0, 150.0)),
        );
        let result = pass.apply(source_plan());

        let debug = format!("{result:?}");
        assert!(
            debug.contains("timestamp"),
            "should use channel-mapped column name 'timestamp'"
        );
        assert!(
            debug.contains("price"),
            "should use channel-mapped column name 'price'"
        );
    }

    #[test]
    fn none_extent_is_noop() {
        let pass = NavigationFilterPass::from_extents(None, None);
        let plan = source_plan();
        let result = pass.apply(plan.clone());
        assert_eq!(result, plan, "no filters should mean identity");
    }

    // -----------------------------------------------------------------------
    // Aggregating plans — the placement that makes zoom and brush agree
    // -----------------------------------------------------------------------

    use crate::ir::{AggregateCall, AggregateFunction, SortDir};

    /// The shape every binning lowerer emits: `ORDER BY` over a `GROUP BY`
    /// whose key is a computed bin centre aliased BACK to the channel column,
    /// over a not-null filter over the source.
    fn binned_density_plan() -> QueryPlan {
        QueryPlan::Order {
            input: Box::new(QueryPlan::Aggregation {
                input: Box::new(QueryPlan::Filter {
                    input: Box::new(QueryPlan::Source {
                        table: "traces".to_string(),
                    }),
                    predicate: Predicate::Expr("\"latency\" IS NOT NULL".to_string()),
                }),
                group_by: vec!["floor(\"latency\" / 0.5) * 0.5 + 0.25 AS \"latency\"".to_string()],
                aggregates: vec![AggregateExpr::Call(AggregateCall {
                    func: AggregateFunction::Count,
                    args: vec!["*".to_string()],
                    filter: None,
                    cast: Some("DOUBLE".to_string()),
                    alias: Some("__bf_count".to_string()),
                })],
            }),
            keys: vec![("\"latency\"".to_string(), SortDir::Asc)],
        }
    }

    /// The aggregation node inside a plan, whatever wraps it.
    fn aggregation_of(plan: &QueryPlan) -> &QueryPlan {
        match plan {
            QueryPlan::Order { input, .. }
            | QueryPlan::Limit { input, .. }
            | QueryPlan::Projection { input, .. }
            | QueryPlan::Filter { input, .. } => aggregation_of(input),
            other => other,
        }
    }

    /// A zoom on a grouping column lands UNDER the `GROUP BY`, so the count is
    /// recomputed over the visible range — the same placement the selection
    /// path gives a brush.
    #[test]
    fn a_grouping_column_pushes_beneath_the_group_by() {
        let pass = NavigationFilterPass::from_extents(Some(("latency", 2.0, 4.0)), None);
        let result = pass.apply(binned_density_plan());

        assert_eq!(
            axis_pushdown(&binned_density_plan(), "latency"),
            Pushdown::UnderGroupBy
        );
        // The outermost node is still the ORDER BY — the filter did not wrap
        // the finished aggregate.
        assert!(matches!(result, QueryPlan::Order { .. }), "{result:?}");
        let QueryPlan::Aggregation { input, .. } = aggregation_of(&result) else {
            panic!("expected the aggregation to survive: {result:?}");
        };
        let QueryPlan::Filter { predicate, .. } = input.as_ref() else {
            panic!("expected the navigation filter directly beneath the GROUP BY: {input:?}");
        };
        let rendered = format!("{predicate}");
        assert!(rendered.contains("\"latency\" >= 2"), "got: {rendered}");
        assert!(rendered.contains("\"latency\" <= 4"), "got: {rendered}");
    }

    /// Shapes with grouped rows attached carry no row-level column, so an
    /// extent declines there rather than filtering the shapes above the join.
    #[test]
    fn attached_shapes_decline_a_navigation_extent() {
        let plan = QueryPlan::AttachShapes {
            input: Box::new(QueryPlan::Aggregation {
                input: Box::new(source_plan()),
                group_by: vec!["\"iso_a3\"".to_string()],
                aggregates: vec!["COUNT(*) AS __bf_count".into()],
            }),
            shapes: "countries".to_string(),
            shapes_key: "iso_a3".to_string(),
            key: "iso_a3".to_string(),
            shape_columns: vec!["geom".to_string()],
            shapes_filter: None,
            values: vec!["__bf_count".to_string()],
        };
        assert_eq!(axis_pushdown(&plan, "iso_a3"), Pushdown::Decline);
        let pass = NavigationFilterPass::from_extents(Some(("lon", 0.0, 1.0)), None);
        assert_eq!(pass.apply(plan.clone()), plan);
    }

    /// The bail. An axis naming an aggregate OUTPUT emits nothing at all —
    /// neither a predicate below the `GROUP BY` (there is no such column) nor
    /// one above it (that would drop finished bins by their own height).
    #[test]
    fn an_aggregate_output_column_is_declined_not_filtered() {
        let plan = binned_density_plan();
        assert_eq!(axis_pushdown(&plan, "__bf_count"), Pushdown::Decline);

        let pass = NavigationFilterPass::from_extents(None, Some(("__bf_count", 10.0, 90.0)));
        assert_eq!(pass.declined(&plan), vec!["__bf_count".to_string()]);
        assert_eq!(
            pass.apply(plan.clone()),
            plan,
            "a declined axis must leave the plan untouched"
        );
    }

    /// Both axes at once on a two-key aggregation: each pushes under, and the
    /// aggregation is still the only aggregation.
    #[test]
    fn both_grouping_axes_push_beneath_one_group_by() {
        let plan = QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Source {
                table: "points".to_string(),
            }),
            group_by: vec![
                "CAST(cx AS DOUBLE) AS \"x\"".to_string(),
                "CAST(cy AS DOUBLE) AS \"y\"".to_string(),
            ],
            aggregates: vec![AggregateExpr::Raw("count(*) AS __bf_count".to_string())],
        };
        let pass =
            NavigationFilterPass::from_extents(Some(("x", 1.0, 3.0)), Some(("y", 10.0, 30.0)));
        let result = pass.apply(plan);

        let QueryPlan::Aggregation { input, .. } = &result else {
            panic!("the aggregation must stay outermost: {result:?}");
        };
        // Two nested filters beneath it, one per axis.
        let QueryPlan::Filter { input, predicate } = input.as_ref() else {
            panic!("expected a filter beneath the GROUP BY: {input:?}");
        };
        assert!(format!("{predicate}").contains("\"y\""), "{predicate}");
        let QueryPlan::Filter { input, predicate } = input.as_ref() else {
            panic!("expected the second axis filter beneath the first: {input:?}");
        };
        assert!(format!("{predicate}").contains("\"x\""), "{predicate}");
        assert!(matches!(input.as_ref(), QueryPlan::Source { .. }));
    }

    /// A bare quoted grouping key (the categorical cell path) also resolves as
    /// a grouping column — the alias form is not the only one the lowerers emit.
    #[test]
    fn a_bare_quoted_grouping_key_is_recognised() {
        let plan = QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Source {
                table: "activity".to_string(),
            }),
            group_by: vec!["\"day\"".to_string(), "\"hour\"".to_string()],
            aggregates: vec![AggregateExpr::Raw("sum(value) AS value".to_string())],
        };
        assert_eq!(axis_pushdown(&plan, "day"), Pushdown::UnderGroupBy);
        assert_eq!(axis_pushdown(&plan, "value"), Pushdown::Decline);
    }

    /// A scalar aggregate (regression statistics) has no grouping keys, so
    /// every axis declines rather than filtering a one-row summary.
    #[test]
    fn a_scalar_aggregate_declines_every_axis() {
        let plan = QueryPlan::AggregateScalar {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            aggregates: vec![AggregateExpr::Raw("regr_slope(y, x) AS slope".to_string())],
        };
        assert_eq!(axis_pushdown(&plan, "x"), Pushdown::Decline);
        assert_eq!(pass_over(&plan, "x"), plan);
    }

    fn pass_over(plan: &QueryPlan, column: &str) -> QueryPlan {
        NavigationFilterPass::from_extents(Some((column, 0.0, 1.0)), None).apply(plan.clone())
    }

    // -----------------------------------------------------------------------
    // The cube key derivation — which axes may become active dimensions
    // -----------------------------------------------------------------------

    use crate::render::render_query;

    /// Render one predicate the way the emitter would.
    fn rendered(predicate: Predicate) -> String {
        let mut bindings = Vec::new();
        let sql = render_query(
            &QueryPlan::Filter {
                input: Box::new(source_plan()),
                predicate,
            },
            &mut bindings,
        );
        assert!(bindings.is_empty(), "no placeholders in a navigation bound");
        sql
    }

    /// **The clause a cube is keyed on and the predicate the emitter lands are
    /// the same filter.** If they ever diverge — different quoting, a different
    /// float literal, an exclusive bound against an inclusive one — the cube
    /// would answer a question the direct query did not ask, and the SQL text
    /// would give no sign of it. So they are compared as rendered SQL.
    #[test]
    fn a_cube_clause_renders_exactly_what_the_pass_emits() {
        for (min, max, kind) in [
            (2.0_f64, 4.0_f64, AxisKind::Number),
            (0.1, 0.30000000000000004, AxisKind::Number),
            (-1.5e-7, 12345.678901234567, AxisKind::Number),
            (1.5e15, 1.6e15, AxisKind::Time { zoned: false }),
            (1.5e15, 1.6e15, AxisKind::Time { zoned: true }),
        ] {
            let pass = NavigationFilterPass::new(vec![AxisFilter {
                column: "latency".to_string(),
                min,
                max,
                kind,
            }]);
            let plan = binned_density_plan();

            // What `apply` lands, extracted from the plan it built.
            let applied = pass.apply(plan.clone());
            let QueryPlan::Aggregation { input, .. } = aggregation_of(&applied) else {
                panic!("expected the aggregation to survive: {applied:?}");
            };
            let QueryPlan::Filter { predicate, .. } = input.as_ref() else {
                panic!("expected the navigation filter beneath the GROUP BY: {input:?}");
            };

            // What the cube would be keyed on.
            let clauses = pass.cube_active_clauses(&plan).expect("one pushed axis");
            assert_eq!(clauses.len(), 1);

            assert_eq!(
                rendered(clauses[0].clone()),
                rendered(predicate.clone()),
                "the cube's active clause and the emitted predicate must be the \
                 same filter over [{min}, {max}]"
            );
        }
    }

    /// A declined axis contributes NO active dimension: the emission drops it,
    /// so a cube that filtered on it would return fewer rows than the query it
    /// claims to substitute.
    #[test]
    fn a_declined_axis_never_becomes_an_active_dimension() {
        let plan = binned_density_plan();

        // Declined alone: nothing to key a cube on at all.
        let only_declined =
            NavigationFilterPass::from_extents(None, Some(("__bf_count", 10.0, 90.0)));
        assert_eq!(
            only_declined.declined(&plan),
            vec!["__bf_count".to_string()]
        );
        assert!(
            only_declined.cube_active_clauses(&plan).is_none(),
            "an extent the emission ignores must not key a cube"
        );

        // Mixed: the grouping axis keys the cube, the aggregate-output axis is
        // dropped — exactly as `apply` drops it.
        let mixed = NavigationFilterPass::from_extents(
            Some(("latency", 2.0, 4.0)),
            Some(("__bf_count", 10.0, 90.0)),
        );
        let clauses = mixed.cube_active_clauses(&plan).expect("one axis pushes");
        assert_eq!(clauses.len(), 1, "only the pushed axis: {clauses:?}");
        assert_eq!(
            rendered(clauses[0].clone()),
            rendered(Predicate::And(vec![
                Predicate::Expr("\"latency\" >= 2".to_string()),
                Predicate::Expr("\"latency\" <= 4".to_string()),
            ]))
        );
    }

    /// Both grouping axes key the cube when both push down.
    #[test]
    fn two_pushed_axes_give_two_active_dimensions() {
        let plan = QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Source {
                table: "points".to_string(),
            }),
            group_by: vec![
                "CAST(cx AS DOUBLE) AS \"x\"".to_string(),
                "CAST(cy AS DOUBLE) AS \"y\"".to_string(),
            ],
            aggregates: vec![AggregateExpr::Raw("count(*) AS __bf_count".to_string())],
        };
        let pass =
            NavigationFilterPass::from_extents(Some(("x", 1.0, 3.0)), Some(("y", 10.0, 30.0)));
        let clauses = pass.cube_active_clauses(&plan).expect("both push");
        assert_eq!(clauses.len(), 2);
        assert!(rendered(clauses[0].clone()).contains("\"x\" >= 1"));
        assert!(rendered(clauses[1].clone()).contains("\"y\" >= 10"));
    }

    /// A row-level plan takes the extent at the TOP, which is not what an
    /// active cube dimension filters — so it keys no cube.
    ///
    /// **This does not test the bail, and the name it used to carry claimed it
    /// did.** With a single top-placed axis, dropping that axis and bailing the
    /// whole derivation both yield `None`, so the two are indistinguishable
    /// here — a review confirmed that changing the bail to a per-axis skip
    /// leaves this green. The bail is only observable on a MIXED plan, one axis
    /// top-placed and another under the group-by, and that plan cannot be
    /// constructed: `axis_pushdown` recurses without consulting the column
    /// except in the `Aggregation` arm, so `Top` is a property of where the
    /// walk terminates and is therefore identical for every column of a given
    /// plan. The bail is defensive code against a shape the type system does
    /// not currently forbid, and it is correct to keep — but it is unprovable
    /// by construction, which is worth saying rather than implying a guard.
    #[test]
    fn a_top_placed_axis_keys_no_cube() {
        let plan = QueryPlan::Projection {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            columns: vec!["\"x\"".to_string()],
        };
        assert_eq!(axis_pushdown(&plan, "x"), Pushdown::Top);
        let pass = NavigationFilterPass::from_extents(Some(("x", 1.0, 3.0)), None);
        assert!(pass.cube_active_clauses(&plan).is_none());
    }

    /// A scalar aggregate declines every axis, so it keys no cube — the shape
    /// where a served re-query would move a fit line the emission left alone.
    #[test]
    fn a_scalar_aggregate_keys_no_cube() {
        let plan = QueryPlan::AggregateScalar {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            aggregates: vec![AggregateExpr::Raw("regr_slope(y, x) AS slope".to_string())],
        };
        let pass = NavigationFilterPass::from_extents(Some(("x", 1.0, 3.0)), None);
        assert!(pass.cube_active_clauses(&plan).is_none());
    }

    /// A row-drawing plan still wraps at the top — the aggregate-aware walk
    /// must not change what a scatter's navigation emits.
    #[test]
    fn a_row_level_plan_still_wraps_at_the_top() {
        let plan = QueryPlan::Projection {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            columns: vec!["\"x\"".to_string(), "\"y\"".to_string()],
        };
        assert_eq!(axis_pushdown(&plan, "x"), Pushdown::Top);
        let result = pass_over(&plan, "x");
        let QueryPlan::Filter { input, .. } = &result else {
            panic!("expected a top-level filter: {result:?}");
        };
        assert!(matches!(input.as_ref(), QueryPlan::Projection { .. }));
    }

    /// A binned `{sql:}` expression carries embedded double quotes in its
    /// projected alias (and may also contain `AS` inside a `CAST`). Both
    /// `apply` and `cube_active_clauses` must double internal quotes and emit
    /// identical SQL, and `axis_pushdown` must still resolve `UnderGroupBy`.
    #[test]
    fn embedded_quotes_and_cast_as_in_group_key_push_and_quote_identically() {
        for expr_name in ["\"revenue\" / 1e9", "CAST(\"revenue\" AS DOUBLE) / 1e9"] {
            let quoted = quoted_name(expr_name);
            let plan = QueryPlan::Order {
                input: Box::new(QueryPlan::Aggregation {
                    input: Box::new(QueryPlan::Projection {
                        input: Box::new(QueryPlan::Source {
                            table: "sales".to_string(),
                        }),
                        columns: vec!["*".to_string(), format!("({expr_name}) AS {quoted}")],
                    }),
                    group_by: vec![format!("floor({quoted} / 1.0) * 1.0 AS {quoted}")],
                    aggregates: vec![AggregateExpr::Call(AggregateCall {
                        func: AggregateFunction::Count,
                        args: vec!["*".to_string()],
                        filter: None,
                        cast: Some("DOUBLE".to_string()),
                        alias: Some("__bf_count".to_string()),
                    })],
                }),
                keys: vec![(quoted.clone(), SortDir::Asc)],
            };

            assert_eq!(
                axis_pushdown(&plan, expr_name),
                Pushdown::UnderGroupBy,
                "expression alias {expr_name:?} must push beneath GROUP BY"
            );

            let pass = NavigationFilterPass::from_extents(Some((expr_name, 1.0, 3.0)), None);
            let applied = pass.apply(plan.clone());
            let QueryPlan::Aggregation { input, .. } = aggregation_of(&applied) else {
                panic!("expected aggregation to survive: {applied:?}");
            };
            let QueryPlan::Filter { predicate, .. } = input.as_ref() else {
                panic!("expected filter beneath GROUP BY: {input:?}");
            };

            let clauses = pass.cube_active_clauses(&plan).expect("one pushed axis");
            assert_eq!(clauses.len(), 1);
            let direct_sql = rendered(predicate.clone());
            let cube_sql = rendered(clauses[0].clone());
            assert_eq!(cube_sql, direct_sql);
            assert!(
                direct_sql.contains(&format!("{quoted} >= 1")),
                "embedded quotes must be doubled in emitted SQL: {direct_sql}"
            );
            crate::conform::parse_and_normalise(&direct_sql).unwrap_or_else(|e| {
                panic!("emitted SQL must parse cleanly:\n  SQL: {direct_sql}\n  Error: {e}")
            });
        }
    }
}

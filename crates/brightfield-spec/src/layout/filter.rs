//! A mark's own `filter:` option: a column name or `{ sql: ... }` expression
//! that hides non-matching rows at draw time while scales still cover every
//! row, as Observable Plot's `filter` channel works.

use std::borrow::Cow;

use crate::ast::{Mark, SpecValue, ValueOrParamRef};
use crate::transform::{computed_column, takes_aggregate};
use crate::vocab::MarkKind;

/// The mark option key for per-row draw-time filtering.
pub const MARK_FILTER_KEY: &str = "filter";

/// Reserved output column a mark's `{ sql: ... }` `filter:` expression is
/// projected under. A plain column (`filter: highlight`) reads that column
/// directly without aliasing.
pub const MARK_FILTER_COLUMN: &str = "__bf_filter";

/// A parsed mark-level `filter:` option on a row-level mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkFilter {
    /// A column already present on the mark's rows (`filter: highlight`).
    Column(String),
    /// A SQL expression projected into [`MARK_FILTER_COLUMN`]
    /// (`filter: { sql: year % 5 = 0 }`). Any `$param` references stay intact
    /// for emit-time interpolation.
    Expression(String),
}

impl MarkFilter {
    /// The column name in the mark's query result batch that holds the filter
    /// values: the author's column for [`Self::Column`], or
    /// [`MARK_FILTER_COLUMN`] for [`Self::Expression`].
    #[must_use]
    pub fn column_name(&self) -> &str {
        match self {
            Self::Column(col) => col.as_str(),
            Self::Expression(_) => MARK_FILTER_COLUMN,
        }
    }

    /// The SQL expression to project into [`MARK_FILTER_COLUMN`], or `None`
    /// when reading an existing column directly.
    #[must_use]
    pub fn sql_expression(&self) -> Option<&str> {
        match self {
            Self::Column(_) => None,
            Self::Expression(sql) => Some(sql.as_str()),
        }
    }
}

/// Whether marks of `kind` can honour a mark-level `filter:` option: the
/// row-level implemented kinds whose queries return individual rows.
///
/// Regressions, pictures and dataless hexgrids reduce or replace their rows in
/// SQL before drawing, so no per-row filter column reaches the renderer. An
/// error bar, a hexbin, a density and a contour group their rows by it.
#[must_use]
pub fn mark_kind_filters(kind: MarkKind) -> bool {
    matches!(
        kind,
        MarkKind::Dot
            | MarkKind::DotX
            | MarkKind::DotY
            | MarkKind::Circle
            | MarkKind::Line
            | MarkKind::LineX
            | MarkKind::LineY
            | MarkKind::Area
            | MarkKind::AreaX
            | MarkKind::AreaY
            | MarkKind::BarX
            | MarkKind::BarY
            | MarkKind::Cell
            | MarkKind::CellX
            | MarkKind::CellY
            | MarkKind::Rect
            | MarkKind::RectX
            | MarkKind::RectY
            | MarkKind::RuleX
            | MarkKind::RuleY
            | MarkKind::TickX
            | MarkKind::TickY
            | MarkKind::Link
            | MarkKind::Arrow
            | MarkKind::Text
            | MarkKind::TextX
            | MarkKind::TextY
            | MarkKind::Geo
            | MarkKind::AxisX
            | MarkKind::AxisY
            | MarkKind::AxisFx
            | MarkKind::AxisFy
            | MarkKind::GridX
            | MarkKind::GridY
            | MarkKind::GridFx
            | MarkKind::GridFy
    ) || kind_groups_by_its_filter(kind)
}

/// Whether a mark of `kind` groups its rows by its `filter` too, and then draws
/// the groups that pass.
fn kind_groups_by_its_filter(kind: MarkKind) -> bool {
    matches!(
        kind,
        MarkKind::ErrorbarX | MarkKind::ErrorbarY | MarkKind::Hexbin
    ) || mark_kind_works_out_points(kind)
}

/// Whether a mark of `kind` draws points, curves or lines it works out from
/// groups of rows. Its `filter` hides whole groups, and its `sort`, `reverse` and
/// `select` act on what it worked out and not on the rows of the table.
#[must_use]
pub fn mark_kind_works_out_points(kind: MarkKind) -> bool {
    matches!(
        kind,
        MarkKind::Density | MarkKind::DensityX | MarkKind::DensityY | MarkKind::Contour
    )
}

/// The column that says which groups of `mark` are hidden, for a mark that
/// [`mark_kind_works_out_points`]. A filter written as SQL is worked out for each
/// row like any calculated channel, and is returned under that channel's column.
#[must_use]
pub fn group_filter_column(mark: &Mark) -> Option<Cow<'_, str>> {
    if !mark_kind_works_out_points(mark.kind) {
        return None;
    }
    match (
        resolve_mark_filter(mark)?,
        mark.options.get(MARK_FILTER_KEY),
    ) {
        (MarkFilter::Column(_), Some(ValueOrParamRef::Value(SpecValue::String(name)))) => {
            Some(Cow::Borrowed(name.as_str()))
        }
        _ => Some(Cow::Owned(computed_column(MARK_FILTER_KEY))),
    }
}

/// Whether `mark` lowers to an aggregated/grouped SQL query rather than
/// passing individual rows through.
///
/// Matches the lowering dispatch in `brightfield-sql` so the parser's
/// unconsumed-option warning and the renderer's `ChannelMap` agree on whether
/// a mark's `filter:` option is honoured.
#[must_use]
pub fn mark_is_aggregating(mark: &Mark) -> bool {
    let aggregates = |value: Option<&ValueOrParamRef<SpecValue>>| match value {
        Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. })) => true,
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => computed.expr.aggregates(),
        _ => false,
    };
    let has_agg = |key: &str| aggregates(mark.options.get(key));
    // A computed channel groups the mark's rows when it is an aggregate, or
    // stands beside one, on any mark that does not make its own groups.
    let computed = mark
        .options
        .values()
        .any(|value| matches!(value, ValueOrParamRef::Value(SpecValue::Transform(_))));
    if computed
        && takes_aggregate(mark.kind, "y")
        && mark.options.values().any(|value| aggregates(Some(value)))
    {
        return true;
    }
    let has_plain_col = |key: &str| {
        matches!(
            mark.options.get(key),
            Some(ValueOrParamRef::Value(SpecValue::String(_)))
        )
    };
    match mark.kind {
        MarkKind::Rect | MarkKind::RectX | MarkKind::RectY => ["x", "y"].iter().any(|k| {
            matches!(
                mark.options.get(*k),
                Some(ValueOrParamRef::Value(SpecValue::Bin { .. }))
            )
        }),
        MarkKind::BarX | MarkKind::BarY => mark
            .kind
            .band_aggregate_axes()
            .is_some_and(|(value_key, band_key)| has_agg(value_key) && has_plain_col(band_key)),
        MarkKind::Dot
        | MarkKind::DotX
        | MarkKind::DotY
        | MarkKind::Circle
        | MarkKind::Line
        | MarkKind::LineX
        | MarkKind::LineY
        | MarkKind::Area
        | MarkKind::AreaX
        | MarkKind::AreaY
        | MarkKind::Text
        | MarkKind::TextX
        | MarkKind::TextY => mark
            .kind
            .summary_axes()
            .iter()
            .any(|&(value_key, group_key)| has_agg(value_key) && has_plain_col(group_key)),
        MarkKind::Cell | MarkKind::CellX | MarkKind::CellY => has_agg("fill"),
        MarkKind::Geo => has_agg("fill") || has_agg("r"),
        MarkKind::RuleX
        | MarkKind::RuleY
        | MarkKind::TickX
        | MarkKind::TickY
        | MarkKind::AxisX
        | MarkKind::AxisY
        | MarkKind::AxisFx
        | MarkKind::AxisFy
        | MarkKind::GridX
        | MarkKind::GridY
        | MarkKind::GridFx
        | MarkKind::GridFy
        | MarkKind::Link
        | MarkKind::Arrow => false,
        MarkKind::ErrorbarX | MarkKind::ErrorbarY => true,
        _ => true,
    }
}

/// Resolve `mark`'s own `filter:` option, returning `None` when the mark omits
/// `filter:`, writes an unsupported shape, or lowers to an aggregated query
/// that drops row-level columns.
#[must_use]
pub fn resolve_mark_filter(mark: &Mark) -> Option<MarkFilter> {
    let grouped = mark_is_aggregating(mark) && !kind_groups_by_its_filter(mark.kind);
    if !mark_kind_filters(mark.kind) || grouped {
        return None;
    }
    match mark.options.get(MARK_FILTER_KEY)? {
        ValueOrParamRef::Value(SpecValue::String(col)) if !col.is_empty() => {
            Some(MarkFilter::Column(col.clone()))
        }
        ValueOrParamRef::Value(SpecValue::Object(map)) if map.len() == 1 => match map.get("sql") {
            Some(SpecValue::String(sql)) if !sql.trim().is_empty() => {
                Some(MarkFilter::Expression(sql.clone()))
            }
            Some(SpecValue::Param(param)) => Some(MarkFilter::Expression(param.to_wire())),
            Some(SpecValue::Expression(expr)) => {
                let sql = expr.to_wire();
                (!sql.trim().is_empty()).then_some(MarkFilter::Expression(sql))
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Component;
    use crate::parse::{parse_spec, Format, ParseWarning};

    fn first_mark(yaml: &str) -> (Mark, Vec<ParseWarning>) {
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let mark = match out.spec.root.expect("root") {
            Component::Plot(p) => p
                .items
                .into_iter()
                .find_map(|c| match c {
                    Component::Mark(m) => Some(m),
                    _ => None,
                })
                .expect("a mark"),
            Component::Mark(m) => m,
            other => panic!("unexpected root {other:?}"),
        };
        (mark, out.warnings)
    }

    #[test]
    fn column_and_sql_expression_filters_resolve_without_warning() {
        let (col_mark, col_warnings) = first_mark(
            "plot:\n  - mark: text\n    data: { from: metros }\n    x: POP_2015\n    y: R90_10_2015\n    text: nyt_display\n    filter: highlight\n",
        );
        assert_eq!(
            resolve_mark_filter(&col_mark),
            Some(MarkFilter::Column("highlight".to_string()))
        );
        assert!(col_warnings.is_empty(), "warnings: {col_warnings:?}");

        let (sql_mark, sql_warnings) = first_mark(
            "plot:\n  - mark: text\n    data: { from: driving }\n    x: miles\n    y: gas\n    text: year\n    filter: { sql: year % 5 = 0 }\n",
        );
        assert_eq!(
            resolve_mark_filter(&sql_mark),
            Some(MarkFilter::Expression("year % 5 = 0".to_string()))
        );
        assert!(sql_warnings.is_empty(), "warnings: {sql_warnings:?}");

        let (param_sql_mark, param_sql_warnings) = first_mark(
            "params:\n  min_year: 1980\nplot:\n  - mark: dot\n    data: { from: driving }\n    x: miles\n    y: gas\n    filter: { sql: 'year >= $min_year' }\n",
        );
        assert_eq!(
            resolve_mark_filter(&param_sql_mark),
            Some(MarkFilter::Expression("year >= $min_year".to_string()))
        );
        assert!(
            param_sql_warnings.is_empty(),
            "warnings: {param_sql_warnings:?}"
        );

        let (bare_param_sql, bare_param_warnings) = first_mark(
            "params:\n  active: true\nplot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    filter: { sql: '$active' }\n",
        );
        assert_eq!(
            resolve_mark_filter(&bare_param_sql),
            Some(MarkFilter::Expression("$active".to_string()))
        );
        assert!(
            bare_param_warnings.is_empty(),
            "warnings: {bare_param_warnings:?}"
        );
    }

    #[test]
    fn a_filter_beside_computed_channels_is_read_unless_they_group_the_rows() {
        let dot = |y: &str| {
            first_mark(&format!(
                "plot:\n  - mark: dot\n    data: {{ from: t }}\n    x: a\n    y: {y}\n    filter: {{ sql: a > 1 }}\n"
            ))
        };
        let (by_row, warnings) = dot("{ sql: b * 2 }");
        assert_eq!(
            resolve_mark_filter(&by_row),
            Some(MarkFilter::Expression("a > 1".to_string()))
        );
        assert!(warnings.is_empty(), "warnings: {warnings:?}");

        let (grouped, warnings) = dot("{ sql: sum(b) / 2 }");
        assert_eq!(resolve_mark_filter(&grouped), None);
        assert!(
            warnings.iter().any(|w| matches!(
                w,
                ParseWarning::UnconsumedMarkOption { key, .. } if key == "filter"
            )),
            "a filter the grouped rows do not carry must be said: {warnings:?}"
        );
    }

    #[test]
    fn a_density_is_split_by_its_filter() {
        let (by_column, warnings) = first_mark(
            "plot:\n  - mark: densityY\n    data: { from: t }\n    x: a\n    filter: active\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(group_filter_column(&by_column).as_deref(), Some("active"));
        let (by_sql, warnings) = first_mark(
            "plot:\n  - mark: contour\n    data: { from: t }\n    x: a\n    y: b\n    filter: { sql: a > 1 }\n",
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            group_filter_column(&by_sql).as_deref(),
            Some("__bf_ch_filter")
        );
        let (dot, _) = first_mark(
            "plot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    filter: active\n",
        );
        assert_eq!(group_filter_column(&dot), None);
    }

    #[test]
    fn aggregating_marks_and_unreadable_filter_shapes_still_warn() {
        let (agg_bar, agg_warnings) = first_mark(
            "plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: { count: }\n    filter: active\n",
        );
        assert_eq!(resolve_mark_filter(&agg_bar), None);
        assert!(
            agg_warnings.iter().any(|w| matches!(
                w,
                ParseWarning::UnconsumedMarkOption { mark, key } if mark == "barY" && key == "filter"
            )),
            "aggregating barY with filter must still warn: {agg_warnings:?}"
        );

        let (fit, fit_warnings) = first_mark(
            "plot:\n  - mark: regressionY\n    data: { from: t }\n    x: a\n    y: b\n    filter: active\n",
        );
        assert_eq!(resolve_mark_filter(&fit), None);
        assert!(
            fit_warnings.iter().any(|w| matches!(
                w,
                ParseWarning::SettingLeftOut { setting, .. } if setting == "filter"
            )),
            "regressionY with filter must warn: {fit_warnings:?}"
        );

        for bad in [
            "filter: ''",
            "filter: 42",
            "filter: $p",
            "filter: 'year > $p'",
            "filter: { sql: '' }",
            "filter: { sql: 'year > 0', extra: true }",
            "filter: { other: foo }",
        ] {
            let yaml = format!(
                "params:\n  p: true\nplot:\n  - mark: dot\n    data: {{ from: t }}\n    x: a\n    y: b\n    {bad}\n"
            );
            let (mark, warnings) = first_mark(&yaml);
            assert_eq!(resolve_mark_filter(&mark), None, "should reject {bad}");
            assert!(
                warnings.iter().any(|w| matches!(
                    w,
                    ParseWarning::UnconsumedMarkOption { mark, key } if mark == "dot" && key == "filter"
                )),
                "unreadable filter `{bad}` must warn: {warnings:?}"
            );
        }
    }
}

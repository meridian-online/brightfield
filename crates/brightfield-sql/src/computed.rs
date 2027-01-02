//! Lowering a mark whose channels are computed: `{ sql: }` and the transforms
//! of [`brightfield_spec::transform`].
//!
//! Two shapes, chosen by whether any computed channel aggregates.
//!
//! **Row by row.** Each computed channel becomes a column of the mark's source
//! ([`QueryPlan::Compute`]) and the channel is rewritten to name it, so the
//! mark's own lowerer reads it as it reads any column. A lowerer that measures
//! an extent with a subquery of its own reads the computed relation too.
//!
//! **Grouped.** The query Mosaic's `markQuery` writes: each channel that does
//! not aggregate is a group key and each that does is an aggregate. The keys
//! are computed beneath the grouping, so a cube and a navigation extent can
//! name them, except where a channel holds a window. A window over an
//! aggregate has to repeat a key's own expression
//! (`sum(sum(v)) OVER (ORDER BY month(d))`), and that binds only against a key
//! written in place.

use std::collections::BTreeSet;

use brightfield_spec::analysis::ChannelField;
use brightfield_spec::ast::{
    AggregateFunc, DataSource, DataSourceKind, Mark, MarkData, SpecValue, ValueOrParamRef,
};
use brightfield_spec::layout::{
    mark_kind_works_out_points, resolve_mark_filter, MarkFilter, MarkStackOffset, MarkStyle,
    PlotAxis, ScaleCurve, StackOffset, MARK_FILTER_KEY,
};
use brightfield_spec::transform::{
    bin_high_column, channel_output, computed_column, draws_bin_span, grouped_by_option,
    splitting_channels, takes_aggregate, BinOptions, ChannelExpr, ComputedChannel, TransformCall,
    TransformKind, TransformName, FIELD_CHANNELS,
};

use indexmap::IndexMap;

use crate::bins::{bin, lifted_bin, lifted_date_bin, Bin, Binned};
use crate::error::EmitError;
use crate::ir::{AggregateCall, AggregateExpr, AggregateFunction, Predicate, QueryPlan, SortDir};
use crate::lower::{
    aggregate_output_column, apply_split_sort, data_filter_sql, label_aggregate, opt_aggregate,
    opt_sort, quoted_name, sql_stack_config, stack_exprs, BinAxis, LowerCtx, MarkLower, Stack,
    POSITIONAL_CHANNEL_KEYS,
};
use crate::readout_keys::split_by_readout;

/// The name a rewritten mark reads its source under while it is lowered. Each
/// place it turns up in the plan is then given the computed relation.
const COMPUTED_SOURCE: &str = "__bf_computed_source";

/// Lower `mark` when any of its channels is computed, or `None` when each is a
/// plain column or a value and `lowerer` takes the mark as it stands.
pub(crate) fn lower_computed(
    mark: &Mark,
    ctx: &LowerCtx<'_>,
    lowerer: &dyn MarkLower,
) -> Result<Option<QueryPlan>, EmitError> {
    let hidden = with_worked_out_filter(mark);
    let mark = hidden.as_ref().unwrap_or(mark);
    let dated = |key: &str| lifted_date_bin(mark, key, ctx.dates).is_some();
    let has_date_bin = dated("x") || dated("y");
    let computed: Vec<(&str, &ComputedChannel)> = mark
        .options
        .iter()
        .filter_map(|(key, value)| match value {
            ValueOrParamRef::Value(SpecValue::Transform(t)) => Some((key.as_str(), &**t)),
            _ => None,
        })
        .collect();
    if computed.is_empty() && !has_date_bin {
        return Ok(None);
    }
    let Some(MarkData::From { .. }) = &mark.data else {
        return Err(EmitError::UnsupportedMark {
            kind: format!(
                "{} (a calculated channel requires data: {{ from: ... }})",
                mark.kind.wire_name()
            ),
        });
    };
    // A hexbin, a raster or a map makes its own groups and reads an aggregate on `fill`
    // itself, so only their other channels are computed here.
    let groups_itself = !takes_aggregate(mark.kind, "y");
    let aggregates = computed.iter().any(|(_, c)| c.expr.aggregates());
    if (aggregates || has_date_bin || summarises(mark)) && !groups_itself {
        return grouped(mark, ctx).map(Some);
    }
    row_by_row(mark, ctx, lowerer, &computed).map(Some)
}

/// `mark` with a `filter` written as SQL made a computed channel, where the mark is
/// split into groups by it: a density or a contour. `None` for any other.
fn with_worked_out_filter(mark: &Mark) -> Option<Mark> {
    if !mark_kind_works_out_points(mark.kind) {
        return None;
    }
    let Some(MarkFilter::Expression(sql)) = resolve_mark_filter(mark) else {
        return None;
    };
    let worked_out = ComputedChannel {
        expr: ChannelExpr::Literal(format!("({sql})")),
        written: SpecValue::String(sql),
    };
    let mut mark = mark.clone();
    mark.options.insert(
        MARK_FILTER_KEY.to_string(),
        ValueOrParamRef::Value(SpecValue::Transform(Box::new(worked_out))),
    );
    Some(mark)
}

/// The SQL of a computed channel over the source's rows.
fn sql_of(key: &str, channel: &ComputedChannel) -> Result<String, EmitError> {
    channel
        .expr
        .to_sql()
        .ok_or_else(|| EmitError::UnsupportedMark {
            kind: format!("a bin on `{key}`"),
        })
}

/// What a selection along `channel` names in its clause: the column, or the
/// expression in the parentheses [`ChannelField::clause`] writes round it.
fn swept_as(channel: &ComputedChannel) -> Option<String> {
    let field = match &channel.expr {
        ChannelExpr::Column(name) => ChannelField::Column(name.clone()),
        expr => ChannelField::Expression(expr.to_sql()?),
    };
    Some(field.clause(quoted_name))
}

fn row_by_row(
    mark: &Mark,
    ctx: &LowerCtx<'_>,
    lowerer: &dyn MarkLower,
    computed: &[(&str, &ComputedChannel)],
) -> Result<QueryPlan, EmitError> {
    let mut rewritten = mark.clone();
    let mut columns = Vec::new();
    let mut scheme = Vec::new();
    let mut windowed = false;
    // The computed columns that may be dates or times: the SQL whose type says
    // so, or a bin by a unit of time, which always is.
    let mut timed: Vec<(String, String, bool)> = Vec::new();
    for (key, channel) in computed {
        if channel.expr.aggregates() {
            continue;
        }
        let name = computed_column(key);
        if let Some((operand, options)) = channel.as_bin() {
            let value = operand_sql(mark, ctx, key, operand, options)?;
            let raw = quoted_name(&format!("__bf_bin_value_{key}"));
            let cut = cut(mark, ctx, key, &value, &raw, options);
            let interval = options.interval.as_deref();
            if interval != Some("number") {
                let by_unit = !matches!(interval, None | Some("date"));
                timed.push((quoted_name(&name), value.clone(), by_unit));
            }
            scheme.push(format!("{value} AS {raw}"));
            scheme.extend(cut.scheme);
            columns.push(format!("{} AS {}", cut.low, quoted_name(&name)));
            if draws_bin_span(mark.kind, key) {
                columns.push(format!(
                    "{} AS {}",
                    cut.high,
                    quoted_name(&bin_high_column(key))
                ));
            }
        } else {
            let value = sql_of(key, channel)?;
            columns.push(format!("{value} AS {}", quoted_name(&name)));
            timed.push((quoted_name(&name), value, false));
        }
        windowed |= channel.expr.has_window();
        rewritten.options.insert(
            (*key).to_string(),
            ValueOrParamRef::Value(SpecValue::String(name)),
        );
    }
    if columns.is_empty() {
        return Ok(split_by_readout(
            lowerer.lower(mark, ctx)?,
            mark,
            ctx.params,
        ));
    }
    let (Some(MarkData::From { source: table, .. }), Some(MarkData::From { source, extras, .. })) =
        (&mark.data, &mut rewritten.data)
    else {
        return Ok(split_by_readout(
            lowerer.lower(mark, ctx)?,
            mark,
            ctx.params,
        ));
    };
    let mut rows = QueryPlan::Source {
        table: std::mem::replace(source, COMPUTED_SOURCE.to_string()),
    };
    // A window covers the rows the mark is of, so the mark's own filter is
    // applied before the window is worked out and not to its result.
    if windowed {
        if let Some(filter) = data_filter_sql(extras) {
            extras.shift_remove("filter");
            rows = QueryPlan::Filter {
                input: Box::new(rows),
                predicate: Predicate::Expr(filter),
            };
        }
    }
    if !scheme.is_empty() {
        rows = QueryPlan::Compute {
            input: Box::new(rows),
            columns: scheme,
            windowed: false,
        };
    }
    let relation = QueryPlan::Compute {
        input: Box::new(rows),
        columns,
        windowed,
    };
    // What a lowerer asks about its source by name holds of the computed one.
    let mut sources = IndexMap::new();
    if let Some(known) = ctx.data_sources.get(table) {
        let kind = match &known.kind {
            // Rows are not asked about, and may be many.
            DataSourceKind::InlineRows(_) => DataSourceKind::Opaque,
            kind => kind.clone(),
        };
        let mut extras = known.extras.clone();
        // A map writes the shapes of a spatial source as outlines, and an
        // outline already written is text.
        let kind = if outlined(computed) {
            extras.shift_remove("type");
            DataSourceKind::Opaque
        } else {
            kind
        };
        sources.insert(COMPUTED_SOURCE.to_string(), DataSource { kind, extras });
    }
    let geometry_keys = ctx
        .geometry_keys
        .get(table)
        .map(|key| (COMPUTED_SOURCE.to_string(), key.clone()))
        .into_iter()
        .collect();
    let of_table = |known: &BTreeSet<(String, String)>| -> BTreeSet<(String, String)> {
        let has = |value: &str| known.contains(&(table.clone(), value.to_string()));
        known
            .iter()
            .filter(|(held, _)| held == table)
            .map(|(_, value)| value.clone())
            .chain(
                timed
                    .iter()
                    .filter(|(_, value, _)| has(value))
                    .map(|(column, ..)| column.clone()),
            )
            .map(|value| (COMPUTED_SOURCE.to_string(), value))
            .collect()
    };
    let mut dates = of_table(ctx.dates);
    dates.extend(
        timed
            .iter()
            .filter(|(.., by_unit)| *by_unit)
            .map(|(column, ..)| (COMPUTED_SOURCE.to_string(), column.clone())),
    );
    let zoned = of_table(ctx.zoned);
    let ctx = LowerCtx {
        data_sources: &sources,
        params: ctx.params,
        plot_px: ctx.plot_px,
        scales: ctx.scales,
        domains: ctx.domains.clone(),
        stack_offset: ctx.stack_offset,
        axis_ends: ctx.axis_ends,
        facets: ctx.facets.clone(),
        geometry_keys: &geometry_keys,
        dates: &dates,
        zoned: &zoned,
    };
    let mut plan = split_by_readout(lowerer.lower(&rewritten, &ctx)?, &rewritten, ctx.params);
    if let QueryPlan::PixelGrid { grid, .. } = &mut plan {
        for (key, channel) in computed {
            match *key {
                "x" => grid.x.calculated = swept_as(channel),
                "y" => grid.y.calculated = swept_as(channel),
                _ => {}
            }
        }
    }
    Ok(give_source(plan, &relation))
}

/// Whether the mark's `geometry` is computed as an outline.
fn outlined(computed: &[(&str, &ComputedChannel)]) -> bool {
    computed
        .iter()
        .any(|(key, channel)| *key == "geometry" && channel.expr.is_outline())
}

/// `plan` with `relation` in each place it reads [`COMPUTED_SOURCE`], as a
/// source or as the table a subquery measures.
fn give_source(plan: QueryPlan, relation: &QueryPlan) -> QueryPlan {
    let name = quoted_name(COMPUTED_SOURCE);
    let mut unbound = Vec::new();
    let sql = format!(
        "({}) AS {name}",
        crate::render::render_query(relation, &mut unbound)
    );
    plan.map_leaves_and_text(
        &|table| (table == COMPUTED_SOURCE).then(|| relation.clone()),
        &|text| {
            text.contains(&name)
                .then(|| text.replace(&format!("FROM {name}"), &format!("FROM {sql}")))
        },
    )
}

/// The SQL of what a bin on `key` cuts. A date cut as a number is its time in
/// milliseconds from here on, so what a pan, a brush or a scale reads of the
/// value is in the units the axis is drawn in.
fn operand_sql(
    mark: &Mark,
    ctx: &LowerCtx<'_>,
    key: &str,
    operand: &ChannelExpr,
    options: &BinOptions,
) -> Result<String, EmitError> {
    let value = operand.to_sql().ok_or_else(|| EmitError::UnsupportedMark {
        kind: format!("a bin of a bin on `{key}`"),
    })?;
    let Some(MarkData::From { source, .. }) = &mark.data else {
        return Ok(value);
    };
    let counted = options.counts_time(|| ctx.dates.contains(&(source.clone(), value.clone())));
    Ok(if counted {
        brightfield_spec::transform::time_as_number(&value)
    } else {
        value
    })
}

/// The bin of `value` on `key`, where the rows above the scheme hold it in
/// `column`.
fn cut(
    mark: &Mark,
    ctx: &LowerCtx<'_>,
    key: &str,
    value: &str,
    column: &str,
    options: &BinOptions,
) -> Bin {
    let table = match &mark.data {
        Some(MarkData::From { source, .. }) => source.as_str(),
        _ => "",
    };
    bin(&Binned {
        table,
        channel: key,
        value,
        column,
        options,
        is_date: ctx.dates.contains(&(table.to_string(), value.to_string())),
        is_zoned: ctx.zoned.contains(&(table.to_string(), value.to_string())),
        scale: match key {
            "x" => ctx.scales.axis(PlotAxis::X),
            "y" => ctx.scales.axis(PlotAxis::Y),
            _ => ScaleCurve::default(),
        },
    })
}

/// Whether a channel holds one of the five simple aggregates.
fn summarises(mark: &Mark) -> bool {
    mark.options
        .values()
        .any(|v| matches!(v, ValueOrParamRef::Value(SpecValue::Aggregate { .. })))
}

/// One group key: the SQL that works it out, the column it is returned as, and
/// whether that SQL goes in the `GROUP BY` itself.
struct Key {
    sql: String,
    column: String,
    in_place: bool,
}

fn grouped(mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
    let Some(MarkData::From { source, extras, .. }) = &mark.data else {
        unreachable!("the caller checked the mark reads a source");
    };
    let mut keys: Vec<Key> = Vec::new();
    let mut aggregates: Vec<AggregateExpr> = Vec::new();
    let mut below: Vec<String> = Vec::new();
    let mut binned: Vec<(BinAxis, String)> = Vec::new();
    let mut held: Vec<String> = Vec::new();
    let windowed = mark.options.values().any(|value| {
        matches!(value, ValueOrParamRef::Value(SpecValue::Transform(t)) if t.expr.has_window())
    });
    let channels = FIELD_CHANNELS.iter().copied().chain(
        mark.options
            .keys()
            .map(String::as_str)
            .filter(|key| !FIELD_CHANNELS.contains(key)),
    );
    let facets = ctx.facet_keys(&[]);
    for key in channels {
        // A mark kept out of the split is drawn whole, so what its `fx` or `fy`
        // names does not divide it.
        if matches!(key, "fx" | "fy")
            && !channel_output(mark, key)
                .is_some_and(|output| facets.contains(&quoted_name(&output.column)))
        {
            continue;
        }
        // A bin is worked out over its value's own column, which the rows
        // beneath the grouping hold under the name the low edge is returned
        // in. A navigation extent over that name then narrows by the value.
        let bin = match mark.options.get(key) {
            Some(ValueOrParamRef::Value(SpecValue::Transform(channel))) => match channel.as_bin() {
                Some((operand, options)) => Some((
                    operand_sql(mark, ctx, key, operand, options)?,
                    quoted_name(&computed_column(key)),
                    options.clone(),
                )),
                None => None,
            },
            // A plain histogram leaves out the rows with no place on its axis,
            // and so does this one.
            _ => lifted_bin(mark, key).map(|(operand, options)| {
                let value = operand.sql();
                held.push(format!("{value} IS NOT NULL"));
                let axis = if key == "x" { PlotAxis::X } else { PlotAxis::Y };
                let dated = lifted_date_bin(mark, key, ctx.dates).is_some();
                if !dated && ctx.scales.axis(axis).kind.drops_nonpositive() {
                    held.push(format!("{value} > 0"));
                }
                (value, quoted_name(operand.name()), options)
            }),
        };
        if let Some((value, column, options)) = bin {
            let cut = cut(mark, ctx, key, &value, &column, &options);
            if value != column {
                below.push(format!("{value} AS {column}"));
            }
            below.extend(cut.scheme);
            match key {
                "x" => binned.push((BinAxis::X, cut.low.clone())),
                "y" => binned.push((BinAxis::Y, cut.low.clone())),
                _ => {}
            }
            keys.push(Key {
                sql: cut.low,
                column,
                in_place: true,
            });
            if draws_bin_span(mark.kind, key) {
                keys.push(Key {
                    sql: cut.high,
                    column: quoted_name(&bin_high_column(key)),
                    in_place: true,
                });
            }
            continue;
        }
        match mark.options.get(key) {
            Some(ValueOrParamRef::Value(SpecValue::Transform(channel)))
                if channel.expr.aggregates() =>
            {
                aggregates.push(aggregate_expr(key, channel)?);
            }
            Some(ValueOrParamRef::Value(SpecValue::Transform(channel)))
                if grouped_by_option(mark, key, &ctx.facets) =>
            {
                let sql = sql_of(key, channel)?;
                let column = quoted_name(&computed_column(key));
                if !windowed {
                    below.push(format!("{sql} AS {column}"));
                }
                keys.push(Key {
                    sql,
                    column,
                    in_place: windowed,
                });
            }
            Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. })) if key == "text" => {
                aggregates.extend(label_aggregate(mark));
            }
            Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. })) => {
                aggregates.extend(opt_aggregate(&mark.options, key));
            }
            Some(ValueOrParamRef::Value(SpecValue::String(name)))
                if grouped_by_option(mark, key, &ctx.facets) =>
            {
                keys.push(plain_key(quoted_name(name)));
            }
            // A positional param is one value for the whole mark, carried
            // through the grouping under the name the renderer reads.
            Some(ValueOrParamRef::Param(param)) if POSITIONAL_CHANNEL_KEYS.contains(&key) => {
                aggregates.push(AggregateExpr::Raw(format!(
                    "any_value(CAST(${} AS DOUBLE)) AS {}",
                    param.0,
                    quoted_name(&param.0)
                )));
            }
            _ => {}
        }
    }
    // A dot's extra tooltip channels are read by name, so they are keys too. A
    // binned rect reads none, and one would split its bars.
    if grouped_by_option(mark, "channels", &ctx.facets) {
        if let Some(ValueOrParamRef::Value(SpecValue::Object(extra))) = mark.options.get("channels")
        {
            for value in extra.values() {
                if let SpecValue::String(name) = value {
                    keys.push(plain_key(quoted_name(name)));
                }
            }
        }
    }
    for facet in facets {
        keys.push(plain_key(facet));
    }
    let mut seen = std::collections::HashSet::new();
    keys.retain(|key| seen.insert(key.column.clone()));

    let mut rows = QueryPlan::Source {
        table: source.clone(),
    };
    held.extend(data_filter_sql(extras).map(|filter| format!("({filter})")));
    if !held.is_empty() {
        rows = QueryPlan::Filter {
            input: Box::new(rows),
            predicate: Predicate::Expr(held.join(" AND ")),
        };
    }
    if let [(axis, low)] = binned.as_slice() {
        let stack = stacked(mark, ctx, *axis, low, &keys, &aggregates);
        aggregates.extend(stack);
    }
    if !below.is_empty() {
        rows = QueryPlan::Compute {
            input: Box::new(rows),
            columns: below,
            windowed: false,
        };
    }
    if keys.is_empty() {
        return Ok(QueryPlan::AggregateScalar {
            input: Box::new(rows),
            aggregates,
        });
    }
    let plan = QueryPlan::Aggregation {
        input: Box::new(rows),
        group_by: keys
            .iter()
            .map(|key| {
                if key.in_place {
                    format!("{} AS {}", key.sql, key.column)
                } else {
                    key.column.clone()
                }
            })
            .collect(),
        aggregates,
    };
    if let Some(ranked) = ranked(mark, ctx, &plan) {
        return Ok(ranked);
    }
    // `GROUP BY` returns its groups in no order and a mark draws in row order.
    Ok(QueryPlan::Order {
        input: Box::new(plan),
        keys: keys.into_iter().map(|k| (k.column, SortDir::Asc)).collect(),
    })
}

fn plain_key(column: String) -> Key {
    Key {
        sql: column.clone(),
        column,
        in_place: false,
    }
}

/// The group key returned as `column`, as a window over the groups has to write
/// it: a key worked out in the `GROUP BY` has no column of its own beneath it
/// for a window to name.
fn as_grouped(keys: &[Key], column: String) -> String {
    match keys.iter().find(|key| key.column == column) {
        Some(key) if key.in_place => key.sql.clone(),
        _ => column,
    }
}

/// Where each segment of a binned rect sits in its bin's stack, for a rect that
/// [`splitting_channels`] splits and for any rect on a plot whose stacks are measured
/// against their own totals. Empty for every other mark.
fn stacked(
    mark: &Mark,
    ctx: &LowerCtx<'_>,
    axis: BinAxis,
    low: &str,
    keys: &[Key],
    aggregates: &[AggregateExpr],
) -> Vec<AggregateExpr> {
    let grows_on = match axis {
        BinAxis::X => "y",
        BinAxis::Y => "x",
    };
    // A stack is itself a window, which cannot hold another.
    if matches!(
        mark.options.get(grows_on),
        Some(ValueOrParamRef::Value(SpecValue::Transform(t))) if t.expr.has_window()
    ) {
        return Vec::new();
    }
    let Some(measured) = opt_aggregate(&mark.options, grows_on) else {
        return Vec::new();
    };
    if !mark.kind.bins_positionally() || !aggregates.contains(&measured) {
        return Vec::new();
    }
    // Every column that splits a bin, so no two of its segments tie.
    let grouped_key = |column: &str| {
        keys.iter().find(|key| key.column == column).map(|key| {
            if key.in_place {
                key.sql.clone()
            } else {
                key.column.clone()
            }
        })
    };
    let default_order: Vec<String> = splitting_channels(mark)
        .into_iter()
        .filter_map(|key| channel_output(mark, key))
        .filter_map(|output| grouped_key(&quoted_name(&output.column)))
        .collect();
    let style = MarkStyle::of(mark, ctx.params);
    let mark_normalizes = matches!(style.offset, Some(MarkStackOffset::Normalize))
        || (style.offset.is_none() && ctx.stack_offset == StackOffset::Normalize);
    if default_order.is_empty() {
        if !mark_normalizes {
            return Vec::new();
        }
        let (from, to) = axis.stack_columns();
        return vec![
            AggregateExpr::Raw(format!("CAST(0.0 AS DOUBLE) AS {from}")),
            AggregateExpr::Raw(format!("CAST(1.0 AS DOUBLE) AS {to}")),
        ];
    }
    // The measure without its alias.
    let written = measured.to_string();
    let measure = crate::cube::find_top_level_as(&written).map_or(&*written, |at| &written[..at]);
    let z_col = match &style.series {
        brightfield_spec::layout::Series::Column(col) => grouped_key(&quoted_name(col)),
        brightfield_spec::layout::Series::ByColour => {
            ["fill", "stroke"].into_iter().find_map(|ch| {
                let output = channel_output(mark, ch)?;
                grouped_key(&quoted_name(&output.column))
            })
        }
        brightfield_spec::layout::Series::One => None,
    };
    let (offset, order_sql) = sql_stack_config(
        mark,
        ctx,
        &default_order,
        measure,
        z_col.as_deref(),
        |col| grouped_key(&quoted_name(col)),
    );
    let partition = std::iter::once(low.to_string())
        .chain(
            ctx.facet_keys(&[])
                .into_iter()
                .map(|facet| as_grouped(keys, facet)),
        )
        .collect::<Vec<_>>()
        .join(", ");
    stack_exprs(&Stack {
        partition: &partition,
        order: &order_sql,
        measure,
        signed: !counts(mark, grows_on),
        axis,
        offset,
    })
}

/// Whether `key` counts rows, and so is never below zero.
fn counts(mark: &Mark, key: &str) -> bool {
    match mark.options.get(key) {
        Some(ValueOrParamRef::Value(SpecValue::Aggregate { func, .. })) => {
            *func == AggregateFunc::Count
        }
        Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => {
            matches!(&t.expr, ChannelExpr::Call(call) if call.name == TransformName::Count)
        }
        _ => false,
    }
}

/// The bars of a grouped plan in the order their `sort:` asks for, or `None`
/// for a mark with no order of its own.
fn ranked(mark: &Mark, ctx: &LowerCtx<'_>, plan: &QueryPlan) -> Option<QueryPlan> {
    let sort = opt_sort(&mark.options)?;
    let (value, band) = mark.kind.band_aggregate_axes()?;
    let column = |key: &str| match opt_aggregate(&mark.options, key) {
        Some(aggregate) => Some(aggregate_output_column(&aggregate)),
        None => channel_output(mark, key).map(|output| quoted_name(&output.column)),
    };
    Some(apply_split_sort(
        plan.clone(),
        &column(value)?,
        column(band).as_deref(),
        sort,
        &ctx.facet_keys(&[]),
    ))
}

/// An aggregating channel as an output of the grouping. One a cube can work
/// out from parts is typed; the rest are text the cube declines.
pub(crate) fn aggregate_expr(
    key: &str,
    channel: &ComputedChannel,
) -> Result<AggregateExpr, EmitError> {
    let alias = quoted_name(&computed_column(key));
    if let ChannelExpr::Call(call) = &channel.expr {
        if let Some(func) = decomposable(call) {
            let args = match call.args.first() {
                None => vec!["*".to_string()],
                Some(arg) => vec![arg.to_sql().ok_or_else(|| EmitError::UnsupportedMark {
                    kind: format!("a bin on `{key}`"),
                })?],
            };
            // A smallest or a largest is a value of the column, which may be a
            // date or a word.
            let keeps_type = matches!(func, AggregateFunction::Min | AggregateFunction::Max);
            return Ok(AggregateExpr::Call(AggregateCall {
                func,
                args,
                filter: None,
                cast: (!keeps_type).then(|| "DOUBLE".to_string()),
                alias: Some(alias),
            }));
        }
    }
    Ok(AggregateExpr::Raw(format!(
        "{} AS {alias}",
        sql_of(key, channel)?
    )))
}

/// The typed aggregate of a plain call to one of the five a cube adds up.
fn decomposable(call: &TransformCall) -> Option<AggregateFunction> {
    if call.distinct
        || call.is_window()
        || call.name.kind() != TransformKind::Aggregate
        || call
            .args
            .iter()
            .any(|arg| arg.aggregates() || arg.has_window())
    {
        return None;
    }
    match call.name {
        TransformName::Count => Some(AggregateFunction::Count),
        TransformName::Sum => Some(AggregateFunction::Sum),
        TransformName::Avg => Some(AggregateFunction::Avg),
        TransformName::Min => Some(AggregateFunction::Min),
        TransformName::Max => Some(AggregateFunction::Max),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use brightfield_spec::ast::{Component, Mark};
    use brightfield_spec::parse::{parse_spec, Format};
    use indexmap::IndexMap;
    use std::collections::BTreeSet;

    use crate::lower::{LowerCtx, RectLowerer};
    use crate::render::render_query;

    fn lower_first_mark(yaml: &str) -> String {
        let parsed = parse_spec(yaml, Format::Yaml).expect("spec parses");
        let Some(Component::Plot(plot)) = &parsed.spec.root else {
            panic!("expected plot");
        };
        let Component::Mark(mark): &Component = &plot.items[0] else {
            panic!("expected mark");
        };
        let mark: &Mark = mark;
        let geometry_keys = IndexMap::new();
        let dates = BTreeSet::new();
        let zoned = BTreeSet::new();
        let ctx = LowerCtx {
            data_sources: &parsed.spec.data,
            params: &parsed.spec.params,
            plot_px: None,
            scales: Default::default(),
            domains: Default::default(),
            stack_offset: Default::default(),
            axis_ends: Default::default(),
            facets: Default::default(),
            geometry_keys: &geometry_keys,
            dates: &dates,
            zoned: &zoned,
        };
        let plan = super::lower_computed(mark, &ctx, &RectLowerer)
            .expect("computed lowers")
            .expect("took computed path");
        let mut bindings = Vec::new();
        render_query(&plan, &mut bindings)
    }

    #[test]
    fn computed_stacked_rect_uses_rows_frame_and_drops_ungrouped_order_column() {
        let sql = lower_first_mark(
            "data:\n  t: [{ x: 1, v: 2, g: a, u: 9 }]\nplot:\n  - mark: rectY\n    data: { from: t }\n    x: { bin: x }\n    y: { sum: v }\n    fill: g\n    order: u\n",
        );
        assert!(
            sql.contains("ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW"),
            "missing ROWS frame: {sql}"
        );
        assert!(
            !sql.contains("\"u\""),
            "ungrouped order column must not appear in SQL: {sql}"
        );
        assert!(
            sql.contains("ORDER BY \"g\""),
            "expected fallback to grouped fill column: {sql}"
        );
    }

    #[test]
    fn computed_stacked_rect_with_order_value_breaks_ties_deterministically() {
        let sql = lower_first_mark(
            "data:\n  t: [{ x: 1, v: 2, g: a }]\nplot:\n  - mark: rectY\n    data: { from: t }\n    x: { bin: x }\n    y: { sum: v }\n    fill: g\n    order: value\n    reverse: true\n",
        );
        assert!(
            sql.contains("ORDER BY CAST(sum(\"v\") AS DOUBLE) DESC, \"g\" DESC ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW"),
            "missing deterministic tiebreaker or ROWS frame: {sql}"
        );
    }

    #[test]
    fn computed_stacked_rect_with_z_absent_from_keys_falls_back_safely() {
        // Constant/non-grouped `z` value (e.g. `z: null` or `order: z` with only `fill` grouped)
        // must not reference an ungrouped column in `ORDER BY`.
        let sql = lower_first_mark(
            "data:\n  t: [{ x: 1, v: 2, g: a }]\nplot:\n  - mark: rectY\n    data: { from: t }\n    x: { bin: x }\n    y: { sum: v }\n    fill: g\n    z: null\n    order: z\n",
        );
        assert!(
            sql.contains("ORDER BY \"g\" ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW"),
            "expected safe fallback to grouped fill column: {sql}"
        );
    }
}

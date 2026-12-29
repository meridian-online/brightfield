//! A number on the shelf's x or y drawn as a summary: one figure a group.
//!
//! `y: { avg: wind }` with `x: weather` draws one shape a weather, at that
//! weather's average wind. The words and the choices are here; which marks can
//! draw one is the spec crate's
//! ([`mark_could_summarise`]), so the shelf writes no summary the saved file
//! would not read back as one.
//!
//! **A bar starts on the average.** A bar over raw rows stacks them to a
//! total, which for a figure such as wind says mostly how many rows the group
//! has, so the edit that first gives a bar a column on each axis writes `avg`
//! beside it ([`settle`]). A bar whose summary was taken out keeps its rows
//! when another column is put on it. Any other mark draws its rows until a
//! summary is chosen, and keeps the one it has when its kind changes.

use brightfield_engine::ColumnProfile;
use brightfield_spec::analysis::{mark_could_summarise, ComponentPath};
use brightfield_spec::ast::{AggregateFunc, Mark, PlotNode, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::edit::{self, plot_at_path, ChartEdit, RefuseReason};
use brightfield_spec::layout::PlotAxis;
use brightfield_spec::vocab::{is_colour_literal, MarkKind};

use super::own::{retyped, unlabelled, with_labels_off};
use super::{
    aggregate_value_for, channel_edit, channel_key, channel_value_for, classify_column,
    column_name_of, mark_cell_marks, marks_of, put_range_to_auto, reads_selection,
    take_out_rule_written, ColClass, RuleWritten, ShelfRefusal, PROJECTION_KEY,
};

/// What the summary row reads while the axis draws its column's own values.
pub const NO_SUMMARY: &str = "none";

/// The summaries the row steps through, in order, each with the function the
/// file writes. Count is last because it takes out the format a generated chart
/// wrote for the column, so no other summary is reached through it.
pub const SUMMARY_STEPS: [(&str, Option<AggregateFunc>); 6] = [
    (NO_SUMMARY, None),
    ("average", Some(AggregateFunc::Avg)),
    ("total", Some(AggregateFunc::Sum)),
    ("smallest", Some(AggregateFunc::Min)),
    ("largest", Some(AggregateFunc::Max)),
    ("count", Some(AggregateFunc::Count)),
];

/// The word the shelf says for `func`: `average` for `avg`.
#[must_use]
pub fn summary_word(func: AggregateFunc) -> &'static str {
    SUMMARY_STEPS
        .iter()
        .find(|(_, f)| *f == Some(func))
        .map_or(NO_SUMMARY, |(word, _)| word)
}

/// What one axis of a mark that can draw a summary holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AxisSummary {
    /// The summary drawn, or `None` for the column's own values.
    pub func: Option<AggregateFunc>,
    /// The column summarised. `None` for a count of rows.
    pub column: Option<String>,
    /// Whether the mark is a bar, which starts on the average.
    pub bar: bool,
}

impl AxisSummary {
    /// What the axis draws until a summary is chosen, which the row's auto puts
    /// back: the average on a bar, and the column's own values on another mark.
    #[must_use]
    pub fn starts_on(&self) -> Option<AggregateFunc> {
        self.bar.then_some(AggregateFunc::Avg)
    }
}

/// The aggregate `mark` holds on `channel`, including a summary over a struct
/// leaf field (`{ avg: { sql: '"category"."margin"', ... } }`).
fn aggregate_of(mark: &Mark, channel: &str) -> Option<(AggregateFunc, Option<String>)> {
    match mark.options.get(channel) {
        Some(ValueOrParamRef::Value(SpecValue::Aggregate { func, column })) => {
            Some((*func, column.clone()))
        }
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => {
            computed.as_simple_aggregate()
        }
        _ => None,
    }
}

/// The column or struct field `mark` draws on `channel`, plainly or through a summary.
pub(super) fn column_drawn(mark: &Mark, channel: &str) -> Option<String> {
    column_name_of(mark, channel)
        .or_else(|| aggregate_of(mark, channel).and_then(|(_, column)| column))
}

/// What the summary row of `axis` reads on `layer_index` of `plot`, or `None`
/// where the layer's mark can draw no summary there: a mark or a map that takes
/// no summary, an axis with no column across from it to group by, a mark split by a colour
/// column, or an axis that holds the column the groups are of.
#[must_use]
pub fn axis_summary(plot: &PlotNode, layer_index: usize, axis: PlotAxis) -> Option<AxisSummary> {
    if plot.attributes.contains_key(PROJECTION_KEY) {
        return None;
    }
    let (kind, ordinals) = mark_cell_marks(plot, layer_index)?;
    let marks = marks_of(plot);
    let mark = ordinals
        .iter()
        .map(|&i| marks[i])
        .find(|m| reads_selection(m))
        .or_else(|| ordinals.first().map(|&i| marks[i]))?;
    let mark = &unlabelled(mark);
    let channel = channel_key(axis);
    if !mark_could_summarise(mark, channel) {
        return None;
    }
    let bar = kind.band_aggregate_axes().is_some();
    let facets = brightfield_spec::layout::resolve_mark_facets(mark, plot);
    let other_col = column_name_of(mark, other(channel));
    let grouped_col =
        |col: &str| other_col.as_deref() == Some(col) || facets.columns().contains(&col);
    if let Some((func, column)) = aggregate_of(mark, channel) {
        return (!column.as_deref().is_some_and(grouped_col)).then_some(AxisSummary {
            func: Some(func),
            column,
            bar,
        });
    }
    let column = column_name_of(mark, channel)?;
    (!grouped_col(&column)).then_some(AxisSummary {
        func: None,
        column: Some(column),
        bar,
    })
}

/// The positional channel across from `channel`.
fn other(channel: &str) -> &'static str {
    if channel == "x" {
        "y"
    } else {
        "x"
    }
}

/// **Draw the column on `axis` as `func`**, or as its own values for `None`, on
/// each mark the layer's mark cell stands for, editing `spec` in place, and
/// return the [`ChartEdit`]s applied.
///
/// A range the file set for the old figures goes back to auto in the same list,
/// and so do the tick format and title a generated tile wrote for the column
/// when the axis comes to count: a count of prices is not in pounds. Both are
/// the first layer's, so a summary changed on another layer leaves them. A text
/// mark's label is worked out again beside the figure: another column of numbers
/// in `table` is summarised with it, and a label that is neither numbers nor the
/// group says the figure.
///
/// Where the row does not apply ([`axis_summary`]), and where a count of rows
/// names no column to summarise, there are no edits.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when `plot` names no plot or the layer has no mark.
/// Either way `spec` is left as it was.
pub fn put_summary(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    axis: PlotAxis,
    func: Option<AggregateFunc>,
    old: &RuleWritten,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    with_labels_off(spec, plot, table, |spec| {
        summarise(spec, plot, layer_index, axis, func, old, table)
    })
}

/// [`put_summary`] on a plot whose text marks have no label.
fn summarise(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    axis: PlotAxis,
    func: Option<AggregateFunc>,
    old: &RuleWritten,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let (_, ordinals) =
        mark_cell_marks(target, layer_index).ok_or(ShelfRefusal::Edit(RefuseReason::NoSuchMark))?;
    if axis_summary(target, layer_index, axis).is_none() {
        return Ok(Vec::new());
    }
    let channel = channel_key(axis);
    let marks = marks_of(target);
    let mut edits: Vec<ChartEdit> = ordinals
        .into_iter()
        .filter(|&i| mark_could_summarise(marks[i], channel))
        .filter_map(|i| {
            let column = column_drawn(marks[i], channel)?;
            let facets = brightfield_spec::layout::resolve_mark_facets(marks[i], target);
            let collides = func.is_some_and(|f| f != AggregateFunc::Count)
                && (column_name_of(marks[i], other(channel)).as_deref() == Some(column.as_str())
                    || facets.columns().contains(&column.as_str()));
            (!collides && aggregate_of(marks[i], channel).map(|(f, _)| f) != func)
                .then(|| write_preserving_label(plot, i, marks[i], channel, func, &column, table))
        })
        .collect();
    if edits.is_empty() {
        return Ok(edits);
    }
    let mut edited = spec.clone();
    apply_all(&mut edited, &edits)?;
    if layer_index == 0 {
        edits.extend(put_range_to_auto(&mut edited, plot, axis)?);
        if func == Some(AggregateFunc::Count) {
            edits.extend(take_out_rule_written(&mut edited, plot, axis, old)?);
        }
    }
    *spec = edited;
    Ok(edits)
}

/// Like [`write`], preserving an existing struct channel's `(path, label)` when
/// summarising or unsummarising it so a custom `label:` (such as `'Margin'`)
/// survives the rewrite and a struct path is never degraded to a flat name.
fn write_preserving_label(
    plot: &ComponentPath,
    mark_ordinal: usize,
    mark: &Mark,
    channel: &str,
    func: Option<AggregateFunc>,
    column: &str,
    table: &[ColumnProfile],
) -> ChartEdit {
    let existing_struct = match mark.options.get(channel) {
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => {
            computed.as_struct_field().or_else(|| {
                computed
                    .as_aggregate_struct_field()
                    .map(|(_, path, label)| (path, label))
            })
        }
        _ => None,
    };
    if let Some((path, label)) = existing_struct {
        let value = match func {
            Some(func) => SpecValue::Transform(Box::new(
                brightfield_spec::transform::ComputedChannel::aggregate_struct_field(
                    func, &path, &label,
                ),
            )),
            None => SpecValue::Transform(Box::new(
                brightfield_spec::transform::ComputedChannel::struct_field(&path, &label),
            )),
        };
        return ChartEdit::SetMarkOption {
            plot: plot.clone(),
            mark_ordinal,
            key: channel.to_string(),
            value,
        };
    }
    write(plot, mark_ordinal, channel, func, column, table)
}

/// The edit that puts `column` on `channel` of the plot's mark `mark_ordinal`,
/// as `func` or plainly.
fn write(
    plot: &ComponentPath,
    mark_ordinal: usize,
    channel: &str,
    func: Option<AggregateFunc>,
    column: &str,
    table: &[ColumnProfile],
) -> ChartEdit {
    match func {
        Some(func) => ChartEdit::SetMarkOption {
            plot: plot.clone(),
            mark_ordinal,
            key: channel.to_string(),
            value: aggregate_value_for(func, column, table),
        },
        None => channel_edit(plot, mark_ordinal, channel, column, table),
    }
}

pub(super) fn apply_all(spec: &mut Spec, edits: &[ChartEdit]) -> Result<(), ShelfRefusal> {
    for e in edits {
        edit::apply_for_fresh_load(spec, e).map_err(ShelfRefusal::Edit)?;
    }
    Ok(())
}

/// The edit that puts `column` on `channel` of `mark`, the plot's mark
/// `mark_ordinal`, or `None` where it is there already.
///
/// A summary stays on the axis when its column changes, so `wind, total`
/// becomes `rain, total`. It goes where the new column holds no numbers for it,
/// and a count of rows, which named no column, gives way to the column.
pub(super) fn column_edit(
    plot: &ComponentPath,
    mark_ordinal: usize,
    mark: &Mark,
    channel: &str,
    column: &str,
    table: &[ColumnProfile],
) -> Option<ChartEdit> {
    if column_drawn(mark, channel).as_deref() == Some(column) {
        return None;
    }
    let func = aggregate_of(mark, channel)
        .filter(|(_, held)| held.is_some())
        .map(|(func, _)| func)
        .filter(|_| classify_column(column, table) == ColClass::Numeric);
    Some(write(plot, mark_ordinal, channel, func, column, table))
}

/// Put `mark`, a new mark over `table`, on the x and y `primary` draws, matching
/// each column by its name in any case. A summary goes with its column. `mark`
/// is left as it was where `table` lacks either column, or holds no numbers for
/// a summary of one, or where either axis is neither a column nor a summary
/// `mark` can draw.
pub(super) fn start_on(mark: &mut Mark, primary: &Mark, table: &[ColumnProfile]) {
    let named = |name: &str| {
        table
            .iter()
            .chain(table.iter().flat_map(|c| c.struct_fields.iter()))
            .find(|c| c.name.eq_ignore_ascii_case(name))
            .map(|c| c.name.clone())
    };
    let held = |channel: &str| {
        if let Some((func, column)) = aggregate_of(primary, channel) {
            let column = match column {
                Some(column) => Some(named(&column)?),
                None => None,
            };
            let summarised = func == AggregateFunc::Count
                || column
                    .as_deref()
                    .is_some_and(|c| classify_column(c, table) == ColClass::Numeric);
            return summarised.then(|| match column {
                Some(col) => aggregate_value_for(func, &col, table),
                None => SpecValue::Aggregate { func, column: None },
            });
        }
        column_name_of(primary, channel)
            .and_then(|name| named(&name))
            .map(|name| channel_value_for(&name, table))
    };
    let (Some(x), Some(y)) = (held("x"), held("y")) else {
        return;
    };
    let mut started = mark.clone();
    for (channel, value) in [("x", x), ("y", y)] {
        started
            .options
            .insert(channel.to_string(), ValueOrParamRef::Value(value));
    }
    let drawable = ["x", "y"].into_iter().all(|channel| {
        aggregate_of(&started, channel).is_none() || mark_could_summarise(&started, channel)
    });
    if drawable {
        *mark = started;
    }
}

/// Whether `column` is known from `table` to hold no numbers, so that rows
/// holding it can be counted and nothing else.
pub(crate) fn holds_no_numbers(column: &str, table: &[ColumnProfile]) -> bool {
    !matches!(
        classify_column(column, table),
        ColClass::Numeric | ColClass::Unknown
    )
}

/// **The colour that named the groups follows them to `column`**, the column
/// just put on `channel` of `spec`, and return the edits applied.
///
/// Bars at `x: weather` coloured by `weather` draw one figure a weather. Left as
/// it was, the colour would split each group of the new column, and the chart
/// could draw no summary. A colour by any other column is not touched.
pub(super) fn colour_follows(
    spec: &mut Spec,
    changed: &Changed<'_>,
    channel: &str,
    column: &str,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let &Changed {
        plot,
        ordinals,
        before,
        table,
        ..
    } = changed;
    let named: Vec<(usize, String)> = ordinals
        .iter()
        .filter_map(|&i| {
            let mark = before.get(i)?;
            aggregate_of(mark, other(channel))?;
            let group = column_name_of(mark, channel).filter(|g| g != column)?;
            mark_could_summarise(mark, other(channel)).then_some((i, group))
        })
        .collect();
    let filled: Vec<usize> = named
        .iter()
        .filter(|(i, group)| {
            column_name_of(&before[*i], super::COLOUR_KEY).as_deref() == Some(group.as_str())
        })
        .map(|(i, _)| *i)
        .collect();
    // The plot has one colour scale. While another mark still paints by a column
    // of its own, the scale's domain and kind are that column's and stay, even
    // where that column is the one the groups now are.
    let shared = before.iter().enumerate().any(|(i, mark)| {
        [super::COLOUR_KEY, "stroke"].into_iter().any(|key| {
            column_name_of(mark, key).is_some_and(|held| {
                !is_colour_literal(&held) && !named.iter().any(|(idx, g)| *idx == i && g == &held)
            })
        })
    });
    let mut edits = Vec::new();
    let mut rest = Vec::new();
    if shared {
        rest.extend(
            filled
                .iter()
                .map(|&i| write(plot, i, super::COLOUR_KEY, None, column, table)),
        );
    } else if !filled.is_empty() {
        edits.extend(super::paint_marks(spec, plot, &filled, column, table)?);
    } else if named
        .iter()
        .any(|(i, group)| column_name_of(&before[*i], "stroke").as_deref() == Some(group.as_str()))
    {
        // The plot's colour keys set a stroke's scale as they set a fill's.
        let target =
            plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
        let diverging =
            brightfield_spec::layout::resolve_colour_scale_diverging(target, &spec.params)
                && brightfield_render::scene::colour_diverging_applies(
                    &crate::shelf::coloured_marks_of(target, None),
                );
        rest.extend(super::scale_leaves_column(
            spec, plot, target, column, table, diverging,
        ));
    }
    for (i, group) in named {
        for key in ["stroke", "z"] {
            if column_name_of(&before[i], key).as_deref() == Some(group.as_str()) {
                rest.push(write(plot, i, key, None, column, table));
            }
        }
    }
    apply_all(spec, &rest)?;
    edits.extend(rest);
    Ok(edits)
}

/// The edits, made to `spec`, that put back to auto the range of each axis whose
/// summary an edit has changed, since the range was set for the old figures.
/// None on a layer after the first, whose axes are the first's.
pub(super) fn ranges_to_auto(
    spec: &mut Spec,
    changed: &Changed<'_>,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let &Changed {
        plot,
        ordinals,
        before,
        ..
    } = changed;
    if changed.layer_index != 0 {
        return Ok(Vec::new());
    }
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let marks = marks_of(target);
    let func = |mark: Option<&Mark>, channel: &str| {
        mark.and_then(|m| aggregate_of(m, channel))
            .map(|(func, _)| func)
    };
    let axes: Vec<PlotAxis> = [PlotAxis::X, PlotAxis::Y]
        .into_iter()
        .filter(|axis| {
            let channel = channel_key(*axis);
            ordinals
                .iter()
                .any(|&i| func(before.get(i), channel) != func(marks.get(i).copied(), channel))
        })
        .collect();
    let mut edits = Vec::new();
    for axis in axes {
        edits.extend(put_range_to_auto(spec, plot, axis)?);
    }
    Ok(edits)
}

/// Whether `mark` is a bar drawing the rows of a number over another column:
/// its summary was taken out, or its file wrote none. A bar whose length is a
/// name, a date or the column it is grouped by could draw no summary, so its
/// rows were not chosen.
fn bar_of_rows(mark: &Mark, table: &[ColumnProfile]) -> bool {
    mark.kind
        .band_aggregate_axes()
        .is_some_and(|(value, group)| {
            let (value, group) = (column_name_of(mark, value), column_name_of(mark, group));
            group.is_some()
                && value != group
                && value
                    .as_deref()
                    .is_some_and(|c| !holds_no_numbers(c, table))
        })
}

/// A layer whose marks an edit has just changed, as the edits that follow it
/// read it.
pub(super) struct Changed<'a> {
    pub(super) plot: &'a ComponentPath,
    /// The layer's place in [`shelf_layers`](super::shelf_layers).
    pub(super) layer_index: usize,
    /// The marks the edits may reach, by their place on the plot.
    pub(super) ordinals: &'a [usize],
    /// The plot's marks as they were, by the same ordinals.
    pub(super) before: &'a [Mark],
    /// The profile of the table the layer reads.
    pub(super) table: &'a [ColumnProfile],
}

/// The edits that follow a column or a mark put on the plot, made to `spec`
/// after it: a bar that has just gained a column on each axis starts on the
/// average, and a summary its mark can no longer draw goes back to its column.
pub(super) fn settle(
    spec: &mut Spec,
    changed: &Changed<'_>,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let &Changed {
        plot,
        ordinals,
        before,
        table,
        ..
    } = changed;
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let marks = marks_of(target);
    let projected = target.attributes.contains_key(PROJECTION_KEY);
    // The bars of a layer share a cell, so they start together: a colour that
    // splits the highlighted bars leaves the bars behind them on their rows too.
    let all_could = ordinals.iter().filter_map(|&i| marks.get(i)).all(|mark| {
        mark.kind
            .band_aggregate_axes()
            .is_none_or(|(value, _)| mark_could_summarise(mark, value))
    });
    let mut edits = Vec::new();
    for &i in ordinals {
        let Some(mark) = marks.get(i) else { continue };
        edits.extend(undrawable(plot, i, mark, mark.kind, table));
        let Some((value, group)) = mark.kind.band_aggregate_axes() else {
            continue;
        };
        let starts = !projected
            && all_could
            && !before.get(i).is_some_and(|m| bar_of_rows(m, table))
            && column_name_of(mark, value) != column_name_of(mark, group);
        if let Some(column) = column_name_of(mark, value)
            .filter(|c| starts && classify_column(c, table) == ColClass::Numeric)
        {
            edits.push(write(
                plot,
                i,
                value,
                Some(AggregateFunc::Avg),
                &column,
                table,
            ));
        }
    }
    apply_all(spec, &edits)?;
    Ok(edits)
}

/// The edits that take out of `mark` each summary a mark of `kind` could not
/// draw in its place, leaving the column. A summary of the column its groups
/// are of goes too, since each group is one value.
pub(super) fn undrawable(
    plot: &ComponentPath,
    mark_ordinal: usize,
    mark: &Mark,
    kind: MarkKind,
    table: &[ColumnProfile],
) -> Vec<ChartEdit> {
    let retyped = retyped(mark, kind);
    ["x", "y"]
        .into_iter()
        .filter_map(|channel| {
            let (_, column) = aggregate_of(mark, channel)?;
            let column = column?;
            (!mark_could_summarise(&retyped, channel)
                || column_name_of(mark, other(channel)).as_deref() == Some(column.as_str()))
            .then(|| write(plot, mark_ordinal, channel, None, &column, table))
        })
        .collect()
}

/// Whether `column` on the colour of `mark` would split the groups of a summary
/// it draws, which the chart cannot draw: `None` when it would not, and else
/// whether the summary is a count of rows.
pub(super) fn colour_splits(mark: &Mark, column: &str, table: &[ColumnProfile]) -> Option<bool> {
    ["x", "y"].into_iter().find_map(|channel| {
        let (_, of) = aggregate_of(mark, channel)?;
        if !mark_could_summarise(mark, channel) {
            return None;
        }
        let mut coloured = mark.clone();
        coloured.options.insert(
            super::COLOUR_KEY.to_string(),
            ValueOrParamRef::Value(channel_value_for(column, table)),
        );
        (!mark_could_summarise(&coloured, channel)).then_some(of.is_none())
    })
}

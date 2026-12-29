//! The channel one kind of mark has to itself: what a `text` mark prints, and
//! the column a `dot` is sized by.
//!
//! **A label has a value from the start.** A text mark with no `text:` is
//! blank, so the edit that makes a mark a text writes the figure the mark stood
//! at as its label ([`starting_label`]): over bars of each weather's average
//! wind, each bar's average.
//!
//! **A label keeps saying what the chart draws** ([`with_labels_off`]). A label
//! that repeats an axis follows it when the axis changes column or summary, and
//! one that a summary could not be worked out beside is summarised with it. The
//! file reads a summary beside a label only where a group has one value for the
//! label, so the label comes off before the axis changes and goes back after:
//! each edit in the list leaves a file that reads back as the chart drawn.
//!
//! **A size needs rows.** A dot that stands for a group has no one value of
//! another column to be sized by, so [`put_size_layer`] refuses one.

use brightfield_engine::ColumnProfile;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{AggregateFunc, Mark, PlotNode, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::edit::{plot_at_path, ChartEdit, RefuseReason};
use brightfield_spec::vocab::MarkKind;

use super::summary::{apply_all, column_drawn};
use super::{
    aggregate_value_for, channel_value_for, classify_column, column_name_of, find_column,
    is_backdrop, mark_cell_marks, marks_of,
};
use super::{ColClass, ShelfRefusal};

/// The option a `text` mark's label is written under, as Mosaic spells it.
pub(crate) const LABEL_KEY: &str = "text";

/// The option a `dot`'s size is written under, as Mosaic spells it.
pub(crate) const SIZE_KEY: &str = "r";

/// How far above its place a label is written over another mark, in pixels, so
/// it stands on the end of a bar and not across it.
const LABEL_RISE: i64 = -8;

/// How far to the right of its place a label is written over bars that run
/// across, in pixels.
const LABEL_SHIFT: i64 = 18;

/// The value `mark` holds under `key`, less a `$param`.
fn value_of<'a>(mark: &'a Mark, key: &str) -> Option<&'a SpecValue> {
    match mark.options.get(key) {
        Some(ValueOrParamRef::Value(value)) if *value != SpecValue::Null => Some(value),
        _ => None,
    }
}

/// The summary `mark` draws on an axis, and the column its groups are of.
fn figure(mark: &Mark) -> Option<(AggregateFunc, Option<String>)> {
    [("y", "x"), ("x", "y")]
        .into_iter()
        .find_map(|(value, group)| match value_of(mark, value) {
            Some(SpecValue::Aggregate { func, .. }) => Some((*func, column_name_of(mark, group))),
            Some(SpecValue::Transform(computed)) => computed
                .as_simple_aggregate()
                .map(|(func, _)| (func, column_name_of(mark, group))),
            _ => None,
        })
}

/// Whether the chart can print `column` as a label: numbers, dates and words.
/// A date with a time has no label, and nor has a shape or a list.
fn prints(column: &str, table: &[ColumnProfile]) -> bool {
    matches!(
        classify_column(column, table),
        ColClass::Numeric | ColClass::Date | ColClass::Categorical | ColClass::Unknown
    )
}

/// The label a mark starts on when it becomes a text: the summary it draws, or
/// else the column of numbers it stands at, or else a column it stands on that
/// can be printed. `None` where neither axis has one.
pub(super) fn starting_label(mark: &Mark, table: &[ColumnProfile]) -> Option<SpecValue> {
    let across = matches!(
        mark.kind,
        MarkKind::BarX | MarkKind::RectX | MarkKind::LineX | MarkKind::AreaX
    );
    let axes = if across { ["x", "y"] } else { ["y", "x"] };
    if let Some(summary) = axes
        .iter()
        .filter_map(|axis| value_of(mark, axis))
        .find(|value| {
            matches!(value, SpecValue::Aggregate { .. })
                || matches!(
                    value,
                    SpecValue::Transform(c) if c.as_simple_aggregate().is_some()
                )
        })
    {
        return Some(summary.clone());
    }
    let columns = || axes.iter().filter_map(|axis| column_name_of(mark, axis));
    columns()
        .find(|c| classify_column(c, table) == ColClass::Numeric)
        .or_else(|| columns().find(|c| prints(c, table)))
        .map(|c| channel_value_for(&c, table))
}

/// The function a column of numbers is summarised by on a label: `held`, the
/// one the label or its axis has, or the average in place of a count, which
/// says nothing of the column.
fn label_func(held: Option<AggregateFunc>) -> AggregateFunc {
    held.filter(|f| *f != AggregateFunc::Count)
        .unwrap_or(AggregateFunc::Avg)
}

/// What `column` is written as on the label of `mark`: the column, or, where
/// the mark draws one figure a group, that column's figure for the group.
fn label_of(mark: &Mark, column: &str, table: &[ColumnProfile]) -> Result<SpecValue, ShelfRefusal> {
    let Some((axis_func, group)) = figure(mark) else {
        return Ok(channel_value_for(column, table));
    };
    if group.as_deref() == Some(column) {
        return Ok(channel_value_for(column, table));
    }
    if classify_column(column, table) != ColClass::Numeric {
        return Err(ShelfRefusal::LabelSplitsSummary);
    }
    let held = match value_of(mark, LABEL_KEY) {
        Some(SpecValue::Aggregate { func, .. }) => Some(*func),
        Some(SpecValue::Transform(c)) => c.as_simple_aggregate().map(|(func, _)| func),
        _ => None,
    };
    Ok(aggregate_value_for(
        label_func(
            held.filter(|f| *f != AggregateFunc::Count)
                .or(Some(axis_func)),
        ),
        column,
        table,
    ))
}

/// The edit that writes `value` under `key` of the plot's mark `mark_ordinal`.
fn write(plot: &ComponentPath, mark_ordinal: usize, key: &str, value: SpecValue) -> ChartEdit {
    match value {
        SpecValue::String(column) => ChartEdit::SetChannel {
            plot: plot.clone(),
            mark_ordinal,
            channel: key.to_string(),
            column,
        },
        value => ChartEdit::SetMarkOption {
            plot: plot.clone(),
            mark_ordinal,
            key: key.to_string(),
            value,
        },
    }
}

fn take_out(plot: &ComponentPath, mark_ordinal: usize, key: &str) -> ChartEdit {
    ChartEdit::RemoveMarkOption {
        plot: plot.clone(),
        mark_ordinal,
        key: key.to_string(),
    }
}

/// The plot at `plot`, and the marks of `kind` the mark cell of `layer_index`
/// stands for. The list is empty where the cell names another kind, which has
/// no such channel.
fn marks_of_kind<'a>(
    spec: &'a Spec,
    plot: &ComponentPath,
    layer_index: usize,
    kind: MarkKind,
) -> Result<Vec<(usize, &'a Mark)>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let (_, ordinals) =
        mark_cell_marks(target, layer_index).ok_or(ShelfRefusal::Edit(RefuseReason::NoSuchMark))?;
    let marks = marks_of(target);
    Ok(ordinals
        .into_iter()
        .map(|i| (i, marks[i]))
        .filter(|(_, m)| m.kind == kind)
        .collect())
}

/// **Print `column` on the text marks of `layer_index`**, editing `spec` in
/// place, and return the [`ChartEdit`]s applied.
///
/// Where the marks draw one figure a group, a column of numbers is summarised
/// as the label or its axis is, and the column the groups are of is printed as
/// it stands.
///
/// # Errors
///
/// [`ShelfRefusal::NoSuchColumn`] for a column `table` lacks,
/// [`ShelfRefusal::NotALabel`] for one the chart cannot print,
/// [`ShelfRefusal::LabelSplitsSummary`] for one a group has many values of, and
/// [`ShelfRefusal::Edit`] when `plot` names no plot or the layer has no mark.
/// `spec` is then left as it was.
pub fn put_label_layer(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    column: &str,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    if find_column(table, column).is_none() {
        return Err(ShelfRefusal::NoSuchColumn(column.to_string()));
    }
    if !prints(column, table) {
        return Err(ShelfRefusal::NotALabel(column.to_string()));
    }
    let mut edits = Vec::new();
    for (i, mark) in marks_of_kind(spec, plot, layer_index, MarkKind::Text)? {
        if column_drawn(mark, LABEL_KEY).as_deref() != Some(column) {
            edits.push(write(plot, i, LABEL_KEY, label_of(mark, column, table)?));
        }
    }
    let mut edited = spec.clone();
    apply_all(&mut edited, &edits)?;
    *spec = edited;
    Ok(edits)
}

/// **Size the dots of `layer_index` by `column`**, editing `spec` in place, and
/// return the [`ChartEdit`]s applied. A size the dots had as one number gives
/// way to it.
///
/// # Errors
///
/// [`ShelfRefusal::NoSuchColumn`] for a column `table` lacks,
/// [`ShelfRefusal::SizeNeedsNumbers`] for one that holds no numbers,
/// [`ShelfRefusal::SizeSplitsSummary`] where a dot stands for a group, and
/// [`ShelfRefusal::Edit`] when `plot` names no plot or the layer has no mark.
/// `spec` is then left as it was.
pub fn put_size_layer(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    column: &str,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    if find_column(table, column).is_none() {
        return Err(ShelfRefusal::NoSuchColumn(column.to_string()));
    }
    if classify_column(column, table) != ColClass::Numeric {
        return Err(ShelfRefusal::SizeNeedsNumbers(column.to_string()));
    }
    let mut edits = Vec::new();
    for (i, mark) in marks_of_kind(spec, plot, layer_index, MarkKind::Dot)? {
        if figure(mark).is_some() {
            let counts_rows = ["x", "y"].iter().any(|axis| {
                matches!(
                    value_of(mark, axis),
                    Some(SpecValue::Aggregate { column: None, .. })
                ) || matches!(
                    value_of(mark, axis),
                    Some(SpecValue::Transform(c))
                        if matches!(c.as_simple_aggregate(), Some((_, None)))
                )
            });
            return Err(ShelfRefusal::SizeSplitsSummary { counts_rows });
        }
        if column_name_of(mark, SIZE_KEY).as_deref() != Some(column) {
            edits.push(write(plot, i, SIZE_KEY, channel_value_for(column, table)));
        }
    }
    let mut edited = spec.clone();
    apply_all(&mut edited, &edits)?;
    *spec = edited;
    Ok(edits)
}

/// `mark` with no label, as the shelf asks whether it could draw a summary: the
/// label is worked out again beside whatever the axis comes to draw.
pub(super) fn unlabelled(mark: &Mark) -> Mark {
    let mut bare = mark.clone();
    if bare.kind == MarkKind::Text {
        bare.options.shift_remove(LABEL_KEY);
    }
    bare
}

/// The options of `mark` that go when it becomes a `kind`: a text's label, with
/// the offset the shelf wrote beside it, and the column a dot is sized by. A
/// size of one number stays, and is drawn again if the mark becomes a dot.
fn left_behind(mark: &Mark, kind: MarkKind) -> Vec<&'static str> {
    if kind == mark.kind {
        return Vec::new();
    }
    match mark.kind {
        MarkKind::Text => {
            let wrote = |key: &str, by: i64| value_of(mark, key) == Some(&SpecValue::Integer(by));
            [
                (LABEL_KEY, mark.options.contains_key(LABEL_KEY)),
                ("dy", wrote("dy", LABEL_RISE)),
                ("dx", wrote("dx", LABEL_SHIFT)),
            ]
            .into_iter()
            .filter_map(|(key, goes)| goes.then_some(key))
            .collect()
        }
        MarkKind::Dot if column_name_of(mark, SIZE_KEY).is_some() => vec![SIZE_KEY],
        _ => Vec::new(),
    }
}

/// `mark` as the shelf would make it a `kind`.
pub(super) fn retyped(mark: &Mark, kind: MarkKind) -> Mark {
    let mut out = mark.clone();
    for key in left_behind(mark, kind) {
        out.options.shift_remove(key);
    }
    out.kind = kind;
    out
}

/// The edits that take out of the plot's mark `mark_ordinal` what does not go
/// with it when it becomes a `kind`.
pub(crate) fn leave_behind(
    plot: &ComponentPath,
    mark_ordinal: usize,
    mark: &Mark,
    kind: MarkKind,
) -> Vec<ChartEdit> {
    left_behind(mark, kind)
        .into_iter()
        .map(|key| take_out(plot, mark_ordinal, key))
        .collect()
}

/// The edits, made to `spec`, that give the marks `ordinals`, just made texts,
/// a label to print. `before` is the plot's marks as they were, by the same
/// ordinals. Over another mark the label is moved clear of it.
pub(super) fn start_labels(
    spec: &mut Spec,
    plot: &ComponentPath,
    ordinals: &[usize],
    before: &[Mark],
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let marks = marks_of(target);
    let offset = clear_of(target, ordinals);
    let mut edits = Vec::new();
    for &i in ordinals {
        let (Some(mark), Some(was)) = (marks.get(i), before.get(i)) else {
            continue;
        };
        if mark.kind != MarkKind::Text || mark.options.contains_key(LABEL_KEY) {
            continue;
        }
        let as_it_stood = Mark {
            kind: was.kind,
            ..(*mark).clone()
        };
        let Some(label) = starting_label(&as_it_stood, table) else {
            continue;
        };
        edits.push(write(plot, i, LABEL_KEY, label));
        let placed = ["dx", "dy"].iter().any(|k| mark.options.contains_key(*k));
        if let Some((key, by)) = offset.filter(|_| !placed) {
            edits.push(write(plot, i, key, SpecValue::Integer(by)));
        }
    }
    apply_all(spec, &edits)?;
    Ok(edits)
}

/// The offset that moves a label clear of the marks drawn under it, or `None`
/// where the plot's other marks are at most a map's countries.
fn clear_of(plot: &PlotNode, ordinals: &[usize]) -> Option<(&'static str, i64)> {
    let marks = marks_of(plot);
    let mut under = marks
        .iter()
        .enumerate()
        .filter(|(i, m)| !ordinals.contains(i) && !is_backdrop(m))
        .map(|(_, m)| m.kind)
        .peekable();
    under.peek()?;
    Some(
        if under.any(|k| matches!(k, MarkKind::BarX | MarkKind::RectX)) {
            ("dx", LABEL_SHIFT)
        } else {
            ("dy", LABEL_RISE)
        },
    )
}

/// The label a text mark prints after an edit has made `before` into `after`,
/// which has no label on it yet.
fn label_after(
    before: &Mark,
    after: &Mark,
    table: &[ColumnProfile],
) -> Option<ValueOrParamRef<SpecValue>> {
    let held = before.options.get(LABEL_KEY)?;
    let same = |axis: &str| before.options.get(axis) == after.options.get(axis);
    if same("x") && same("y") {
        return Some(held.clone());
    }
    let start = || starting_label(after, table).map(ValueOrParamRef::Value);
    let printed = |value: &ValueOrParamRef<SpecValue>| match value {
        ValueOrParamRef::Value(SpecValue::String(column)) => prints(column, table),
        ValueOrParamRef::Value(SpecValue::Aggregate { .. }) => true,
        ValueOrParamRef::Value(SpecValue::Transform(c)) => {
            c.as_simple_aggregate().is_some()
                || c.as_struct_field()
                    .is_some_and(|(path, _)| prints(&path.join("."), table))
        }
        _ => false,
    };
    if let Some(axis) = ["y", "x"]
        .into_iter()
        .find(|axis| before.options.get(*axis) == Some(held))
    {
        return after
            .options
            .get(axis)
            .filter(|value| printed(value))
            .cloned()
            .or_else(start);
    }
    let figure = figure(after);
    match (held, figure) {
        (ValueOrParamRef::Value(SpecValue::Aggregate { .. }), Some(_)) => Some(held.clone()),
        (ValueOrParamRef::Value(SpecValue::Transform(c)), Some(_))
            if c.as_simple_aggregate().is_some() =>
        {
            Some(held.clone())
        }
        (ValueOrParamRef::Value(SpecValue::Aggregate { column, .. }), None) => match column {
            Some(column) => Some(ValueOrParamRef::Value(SpecValue::String(column.clone()))),
            None => start(),
        },
        (ValueOrParamRef::Value(SpecValue::Transform(c)), None)
            if c.as_simple_aggregate().is_some() =>
        {
            match c.as_simple_aggregate()? {
                (_, Some(label)) => Some(ValueOrParamRef::Value(channel_value_for(&label, table))),
                (_, None) => start(),
            }
        }
        (ValueOrParamRef::Value(SpecValue::String(column)), Some((func, group))) => {
            if group.as_deref() == Some(column.as_str()) {
                Some(held.clone())
            } else if classify_column(column, table) == ColClass::Numeric {
                Some(ValueOrParamRef::Value(SpecValue::Aggregate {
                    func: label_func(Some(func)),
                    column: Some(column.clone()),
                }))
            } else {
                start()
            }
        }
        (ValueOrParamRef::Value(SpecValue::Transform(c)), Some((func, group)))
            if c.as_struct_field().is_some() =>
        {
            let (path, _) = c.as_struct_field()?;
            let label = path.join(".");
            if group.as_deref() == Some(label.as_str()) {
                Some(held.clone())
            } else if classify_column(&label, table) == ColClass::Numeric {
                Some(ValueOrParamRef::Value(aggregate_value_for(
                    label_func(Some(func)),
                    &label,
                    table,
                )))
            } else {
                start()
            }
        }
        (_, Some(_)) => start(),
        (_, None) => Some(held.clone()),
    }
}

/// **Make `edit` to `spec` with no label on its text marks, and give each the
/// label it then prints**, returning the edits in the order they are written.
///
/// A mark whose label stays as it was has no edit of its own in the list. The
/// text marks keep their order whatever `edit` puts in or takes out around
/// them, which is how each is found again.
pub(super) fn with_labels_off(
    spec: &mut Spec,
    plot: &ComponentPath,
    table: &[ColumnProfile],
    edit: impl FnOnce(&mut Spec) -> Result<Vec<ChartEdit>, ShelfRefusal>,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let texts = |spec: &Spec| -> Vec<(usize, Mark)> {
        plot_at_path(spec, &plot.0).map_or_else(Vec::new, |target| {
            marks_of(target)
                .into_iter()
                .enumerate()
                .filter(|(_, m)| m.kind == MarkKind::Text)
                .map(|(i, m)| (i, m.clone()))
                .collect()
        })
    };
    let before = texts(spec);
    let off: Vec<(usize, ChartEdit)> = before
        .iter()
        .filter(|(_, m)| m.options.contains_key(LABEL_KEY))
        .map(|(i, _)| (*i, take_out(plot, *i, LABEL_KEY)))
        .collect();
    if off.is_empty() {
        return edit(spec);
    }
    let mut bare = spec.clone();
    for (_, e) in &off {
        apply_all(&mut bare, std::slice::from_ref(e))?;
    }
    let core = edit(&mut bare)?;
    if core.is_empty() {
        return Ok(core);
    }
    let mut edits = Vec::new();
    let mut on = Vec::new();
    for ((i, was), (now_at, now)) in before.iter().zip(texts(&bare)) {
        let label = label_after(was, &now, table);
        if label.as_ref() == was.options.get(LABEL_KEY) {
            continue;
        }
        edits.extend(off.iter().filter(|(at, _)| at == i).map(|(_, e)| e.clone()));
        if let Some(ValueOrParamRef::Value(value)) = label {
            on.push(write(plot, now_at, LABEL_KEY, value));
        }
    }
    edits.extend(core);
    edits.extend(on);
    let mut edited = spec.clone();
    apply_all(&mut edited, &edits)?;
    *spec = edited;
    Ok(edits)
}

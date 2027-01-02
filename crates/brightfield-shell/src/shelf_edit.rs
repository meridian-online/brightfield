//! Putting a column on a chart's x, y or colour: the shelf's edit, as the list
//! of [`ChartEdit`]s that make it.
//!
//! **One gesture on the shelf can take more than one line of the spec.** The
//! generated map draws one picture in two dot layers, the whole table in
//! ghost ink and the selected subset over it, and each layer carries its own
//! `x:` and `y:` (see [`crate::chart_kinds::point_map_tile_sized`]). A column
//! put on the map's x has to move both, or the highlighted points leave the
//! grey cloud behind. So [`put_column`] moves the channel on every mark of the
//! plot that binds it, and on the first mark when none does:
//! `a_column_put_on_the_maps_x_moves_both_layers_and_takes_the_projection_out`
//! holds it on the map's two layers.
//!
//! **And the map is drawn as a map while its x and y hold the table's
//! coordinate pair**, the longitude and latitude the generator in
//! [`crate::dashboard`] drew it from, and as a dot plot when they do not. A
//! column's type does not decide it: `median_income` is quantitative,
//! as `longitude` is. A column put on either axis that takes the plot off the
//! pair takes `projectionType` out with it, so the page draws a dot plot with
//! axes to read that column by; putting the pair back puts the projection
//! back. A saved map over two columns that nothing calls coordinates leaves
//! the same way, and does not come back. A plot whose mapping does not cross
//! that line keeps whatever
//! projection it has, because a projection the edit did not cause is the
//! analyst's.
//!
//! **Colour goes on the highlighted layer only.** The map's ghost layer is the
//! whole table in one ink, drawn so the selection has a cloud to cover, and a
//! `fill:` column on it would paint that cloud instead of the points the
//! analyst selected. So [`put_colour`] binds `fill` on the marks that read
//! through a selection (`filterBy:`), and on the first mark when no mark reads
//! through one, which `a_plot_with_no_selected_layer_takes_the_colour_on_its_first_mark`
//! holds. The legend is an item of the plot, `- legend: color`, which Mosaic
//! draws to the right of the plot's picture, and [`put_colour`] appends it
//! after the `fill`, so the legend the page draws is in the file. The dot
//! renderer builds a fill scale a legend can be drawn from for a column of
//! strings and for a column of numbers, so the column put on colour reaches
//! the page as a legend over its range, and the highlighted points are painted
//! by it.
//! `a_column_put_on_the_maps_colour_paints_the_highlighted_layer_and_keeps_the_ghost_ink`
//! holds the spec on the map's two layers, and
//! `a_column_put_on_the_maps_colour_draws_a_legend_beside_the_plot_and_a_replaced_colour_moves_it`
//! and `the_highlighted_points_wear_the_ramp_and_the_ghost_points_keep_their_ink`
//! hold the page.
//!
//! **A number column on colour also names the scheme it is drawn in.** The
//! renderer's default scheme is not Mosaic's, so [`put_colour`] follows the
//! `fill` edit with a `colorScheme` edit when the plot carries no scheme, and the
//! saved chart reads the same in a renderer that has a different default. A
//! column of strings is drawn by category and takes no scheme.
//!
//! **The edit comes back as the edits applied, in order**, because Save writes
//! the edits since the last Save into the chart file's text one at a time.
//! They are applied through [`edit::apply_for_fresh_load`] and not
//! [`edit::apply`]: the caller loads the page again from the edited spec, so
//! the axis titles a projected plot does not draw may appear, which is the
//! reload-from-disk gate's refusal and not this path's.

mod own;
pub(crate) use own::leave_behind;
mod summary;

use std::fmt;

use brightfield_engine::ColumnProfile;
use brightfield_render::scale::SequentialScheme;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{
    declared_table, AggregateFunc, Component, Mark, MarkData, PlotNode, Spec, SpecValue,
    ValueOrParamRef,
};
use brightfield_spec::edit::{self, plot_at_path, ChartEdit, RefuseReason};
use brightfield_spec::layout::{
    literal_attribute, resolve_colour_scale_diverging, resolve_colour_scale_quantile,
    resolve_colour_scale_quantize, DomainReading, PlotAxis,
};
use brightfield_spec::transform::ComputedChannel;
use brightfield_spec::vocab::{ImplStatus, MarkKind};

use crate::chart_kinds::{is_binnable_type, type_base, POINT_MAP_PROJECTION};
use crate::dashboard::coordinate_pair;
use crate::shelf::{as_shown, auto_pivot, colour_shown, own_colour_range, ColourScaleWrite};
pub use own::{put_label_layer, put_size_layer};
pub(crate) use own::{LABEL_KEY, SIZE_KEY};
pub(crate) use summary::holds_no_numbers;
pub use summary::{
    axis_summary, put_summary, summary_word, AxisSummary, NO_SUMMARY, SUMMARY_STEPS,
};

/// The plot attribute a map is drawn through, as Mosaic spells it.
const PROJECTION_KEY: &str = "projectionType";

/// The channel a colour column is bound through, as Mosaic spells it.
const COLOUR_KEY: &str = "fill";

/// The plot attribute a continuous colour is drawn in a scheme through, as
/// Mosaic spells it.
const SCHEME_KEY: &str = "colorScheme";

/// Why a column could not be put on a channel. The spec is left as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShelfRefusal {
    /// The table has no column by this name.
    NoSuchColumn(String),
    /// The edit layer found no target for one of the edits: no plot at the
    /// path, or no mark on it.
    Edit(RefuseReason),
    /// A dashboard holds `chart:` entries beside a standalone `legend: color`
    /// with no `for:`, so moving a colour legend cannot safely know whether a
    /// named chart shares or owns that legend when writing the file back.
    AmbiguousColourLegend,
    /// The mark draws one figure a group, and the column put on its colour
    /// would split each group.
    ColourSplitsSummary {
        /// Whether the figure is a count of rows, which has no column to go
        /// back to and so no none to set.
        counts_rows: bool,
    },
    /// The chart cannot print this column's values as a label.
    NotALabel(String),
    /// The mark draws one figure a group, and the column put on its label has
    /// many values a group.
    LabelSplitsSummary,
    /// This column, put on a dot's size, holds no numbers.
    SizeNeedsNumbers(String),
    /// Each dot stands for a group, and the column put on its size has many
    /// values a group.
    SizeSplitsSummary {
        /// Whether the figure is a count of rows, which has no column to go
        /// back to and so no none to set.
        counts_rows: bool,
    },
}

impl fmt::Display for ShelfRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShelfRefusal::NoSuchColumn(name) => write!(f, "The table has no column named {name}."),
            ShelfRefusal::Edit(reason) => f.write_str(reason.clone().reason()),
            ShelfRefusal::ColourSplitsSummary { counts_rows: true } => f.write_str(
                "This chart counts the rows in each group, so it cannot be split by a colour column.",
            ),
            ShelfRefusal::ColourSplitsSummary { counts_rows: false } => f.write_str(
                "This chart draws one figure for each group, so it cannot be split by a colour column. Set the summary on its x or y to none first.",
            ),
            ShelfRefusal::NotALabel(name) => write!(
                f,
                "The chart cannot print {name} as a label. Choose a column of numbers, words or dates with no time."
            ),
            ShelfRefusal::LabelSplitsSummary => f.write_str(
                "This chart draws one figure for each group, so its label can be a column of numbers or the column it is grouped by.",
            ),
            ShelfRefusal::SizeNeedsNumbers(name) => write!(
                f,
                "A dot is sized by a number, and {name} holds none. Choose a column of numbers."
            ),
            ShelfRefusal::SizeSplitsSummary { counts_rows: true } => f.write_str(
                "This chart counts the rows in each group, so its dots cannot be sized by a column.",
            ),
            ShelfRefusal::SizeSplitsSummary { counts_rows: false } => f.write_str(
                "This chart draws one figure for each group, so its dots cannot be sized by a column. Set the summary on its x or y to none first.",
            ),
            ShelfRefusal::AmbiguousColourLegend => f.write_str(
                "This dashboard shows saved charts beside a colour legend that names no chart, so the chart shelf cannot move the legend. Say which chart the legend belongs to (`for:`) in the dashboard's file.",
            ),
        }
    }
}

impl std::error::Error for ShelfRefusal {}

/// **Put `column` on the `axis` channel of the plot at `plot`**, editing `spec`
/// in place, and return the [`ChartEdit`]s applied, in the order they were
/// applied.
///
/// `table` is the profile of the table the chart reads: `column` must be one
/// of its columns, and its coordinate pair, as the crate-private
/// `dashboard::coordinate_pair` finds it, decides whether the plot is a map
/// afterwards. When the table has no pair, a plot that already carries the
/// generator's projection is a map of the two columns it draws.
///
/// The list holds, in order:
///
/// 1. a [`ChartEdit::SetChannel`] for each mark on the plot that binds the
///    channel to a value other than `column`, in the plot's mark order, or
///    one for the first mark when no mark binds it. A mark that draws the
///    channel as a summary keeps it over the new column, and a bar that comes
///    to hold a column on each axis starts on the average, each written as a
///    [`ChartEdit::SetMarkOption`];
/// 2. a [`ChartEdit::RemovePlotAttribute`] of `projectionType` when the plot
///    held the coordinate pair before and does not after, or a
///    [`ChartEdit::SetPlotAttribute`] of it when the plot comes to hold the
///    pair and carries no projection.
///
/// A column that is already where it is put yields no edits and leaves the
/// spec equal.
///
/// This is [`put_column_over`] with an empty [`RuleWritten`] for the column
/// the axis held, so the axis's format and title stay as they are.
///
/// # Errors
///
/// [`ShelfRefusal::NoSuchColumn`] when the table has no `column`, and
/// [`ShelfRefusal::Edit`] when the plot path names no plot or the plot has no
/// mark. Either way `spec` is left as it was.
pub fn put_column(
    spec: &mut Spec,
    plot: &ComponentPath,
    axis: PlotAxis,
    column: &str,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    put_column_over(spec, plot, axis, column, table, &RuleWritten::default())
}

/// What a generated tile writes on an axis for the column it draws there: the
/// rule's tick format and the titles it names the axis by, from the column's
/// type, and a log x scale, from its long right tail. A column put on the axis
/// in its place takes out a key that still holds one of them, because a format
/// or a unit chosen for the old column describes the new one falsely:
/// `downloads` under `$,~f` would read `$1,200`, and a column holding a zero
/// has no place for it on a log axis.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleWritten {
    /// The rule's tick format for the old column, as the tile writes it.
    pub tick_format: Option<String>,
    /// The titles the tile names the old column's axis by: its name, and its
    /// name with its unit, `revenue (£bn)`.
    pub titles: Vec<String>,
    /// Whether the tile opened the old column on a log x axis for its long
    /// right tail.
    pub log_x: bool,
}

/// One editable layer on a plot's shelf: a single non-backdrop mark, or a
/// ghost of a table's rows with the selected rows highlighted over it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShelfLayer {
    /// Ordinals among the plot's marks for the marks belonging to this layer.
    pub mark_ordinals: Vec<usize>,
    /// The `from:` table name read by this layer's marks, if any.
    pub table: Option<String>,
    /// The mark kind of this layer.
    pub kind: MarkKind,
}

/// The `from:` table name a mark reads, when its data is a named source.
pub(crate) fn mark_source_table(mark: &Mark) -> Option<&str> {
    match &mark.data {
        Some(MarkData::From { source, .. }) => Some(source.as_str()),
        _ => None,
    }
}

/// The editable layers of `plot`, one a mark, in the order they are drawn.
///
/// Two marks are one layer where the second is the selected rows (`filterBy:`)
/// of the table whose every row the first draws: a ghost and the highlight over
/// it, which the shelf edits as one mark. Any other two marks are two layers,
/// though they read one table and hold the same columns, because a line over
/// bars is edited apart from the bars whatever each of them draws.
///
/// A leading automatic countries backdrop (`ordinal == 0` when another mark is
/// present) is skipped so generated point maps do not expose the background
/// outlines as a data layer, while a `countries` layer explicitly appended
/// after existing marks stays visible and editable. Auxiliary marks without a
/// named `from:` table (such as a `ruleY` with inline `data: [0]` or a `frame`)
/// are omitted when at least one mark reads a named table, and grouped into one
/// layer when no mark names a table.
#[must_use]
pub fn shelf_layers(plot: &PlotNode) -> Vec<ShelfLayer> {
    let marks = marks_of(plot);
    let has_other_marks = marks.len() > 1;
    let has_named_table = marks.iter().enumerate().any(|(ordinal, mark)| {
        !(ordinal == 0 && has_other_marks && is_backdrop(mark)) && mark_source_table(mark).is_some()
    });
    let mut layers: Vec<ShelfLayer> = Vec::new();
    for (ordinal, mark) in marks.iter().enumerate() {
        if ordinal == 0 && has_other_marks && is_backdrop(mark) {
            continue;
        }
        let table = mark_source_table(mark).map(str::to_string);
        if table.is_none() && has_named_table {
            continue;
        }
        let existing = match table.as_deref() {
            Some(table_name) => layers
                .iter_mut()
                .rfind(|layer| {
                    layer
                        .table
                        .as_deref()
                        .is_some_and(|t| t.eq_ignore_ascii_case(table_name))
                })
                .filter(|layer| {
                    reads_selection(mark)
                        && !layer
                            .mark_ordinals
                            .iter()
                            .any(|&o| reads_selection(marks[o]))
                }),
            None => layers.first_mut(),
        };
        if let Some(existing) = existing {
            existing.mark_ordinals.push(ordinal);
            continue;
        }
        layers.push(ShelfLayer {
            mark_ordinals: vec![ordinal],
            table,
            kind: mark.kind,
        });
    }
    // A layer is named by the mark a reader sees, so neither a rule listed first
    // nor a ghost drawn behind the selected rows names it.
    for layer in &mut layers {
        let of_layer: Vec<&Mark> = layer.mark_ordinals.iter().map(|&o| marks[o]).collect();
        if let Some(mark) = positioned_mark(&of_layer) {
            layer.kind = mark.kind;
        }
    }
    if layers.is_empty() && !marks.is_empty() {
        for (ordinal, mark) in marks.iter().enumerate() {
            layers.push(ShelfLayer {
                mark_ordinals: vec![ordinal],
                table: mark_source_table(mark).map(str::to_string),
                kind: mark.kind,
            });
        }
    }
    layers
}

/// **[`put_column`], taking out what the rule wrote for the old column.**
///
/// After the edits [`put_column`] lists, and in the same list so one `u` takes
/// them back together
/// (`a_column_put_on_the_scaled_tile_drops_the_unit_and_one_undo_puts_everything_back`),
/// the axis's tick format (`xTickFormat` / `yTickFormat`)
/// comes out when it equals `old.tick_format`, and its title (`xLabel` /
/// `yLabel`) when it equals one of `old.titles`. An `xScale` of `log` comes out
/// of the x axis when `old.log_x` says the tail chose it
/// (`a_column_put_on_a_log_tile_takes_the_log_axis_out_and_one_undo_puts_it_back`).
/// A format, title or scale that differs from those is the analyst's and stays
/// (`a_format_the_analyst_typed_stays_when_the_column_changes`). A column
/// already where it is put yields no edits.
///
/// # Errors
///
/// As [`put_column`]'s.
pub fn put_column_over(
    spec: &mut Spec,
    plot: &ComponentPath,
    axis: PlotAxis,
    column: &str,
    table: &[ColumnProfile],
    old: &RuleWritten,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    if find_column(table, column).is_none() {
        return Err(ShelfRefusal::NoSuchColumn(column.to_string()));
    }
    own::with_labels_off(spec, plot, table, |spec| {
        place_column(spec, plot, axis, column, table, old)
    })
}

/// [`put_column_over`] for a `column` the table has, on a plot whose text marks
/// have no label.
fn place_column(
    spec: &mut Spec,
    plot: &ComponentPath,
    axis: PlotAxis,
    column: &str,
    table: &[ColumnProfile],
    old: &RuleWritten,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let channel = channel_key(axis);
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let marks = marks_of(target);
    let every_mark: Vec<usize> = (0..marks.len()).collect();
    let pair = map_pair(target, &every_mark, table);
    let was_map = pair
        .as_ref()
        .is_some_and(|(lon, lat)| holds_pair(target, lon, lat));

    if marks.is_empty() {
        return Err(ShelfRefusal::Edit(RefuseReason::NoSuchMark));
    }
    let binding: Vec<usize> = (0..marks.len())
        .filter(|&i| marks[i].options.contains_key(channel))
        .collect();
    let moving = if binding.is_empty() { vec![0] } else { binding };

    let mut edits: Vec<ChartEdit> = moving
        .into_iter()
        .filter_map(|i| summary::column_edit(plot, i, marks[i], channel, column, table))
        .collect();

    // The edits go onto a copy first, so a refusal part-way leaves the spec
    // as it was.
    let before: Vec<Mark> = marks.iter().map(|m| (*m).clone()).collect();
    let mut edited = spec.clone();
    summary::apply_all(&mut edited, &edits)?;
    if !edits.is_empty() {
        let all: Vec<usize> = (0..before.len()).collect();
        let changed = summary::Changed {
            plot,
            layer_index: 0,
            ordinals: &all,
            before: &before,
            table,
        };
        edits.extend(summary::colour_follows(
            &mut edited,
            &changed,
            channel,
            column,
        )?);
        edits.extend(summary::settle(&mut edited, &changed)?);
        edits.extend(summary::ranges_to_auto(&mut edited, &changed)?);
    }
    // A new column on the axis puts a range the file set for the old one back to
    // auto, which the same edit list carries so one `u` takes both back.
    let changed = !edits.is_empty();
    if let Some((lon, lat)) = pair {
        let after =
            plot_at_path(&edited, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
        let is_map = holds_pair(after, &lon, &lat);
        let projected = after.attributes.contains_key(PROJECTION_KEY);
        let projection = match (was_map, is_map) {
            (true, false) if projected => Some(ChartEdit::RemovePlotAttribute {
                plot: plot.clone(),
                key: PROJECTION_KEY.to_string(),
            }),
            (false, true) if !projected => Some(ChartEdit::SetPlotAttribute {
                plot: plot.clone(),
                key: PROJECTION_KEY.to_string(),
                value: SpecValue::String(POINT_MAP_PROJECTION.to_string()),
            }),
            _ => None,
        };
        if let Some(e) = projection {
            edit::apply_for_fresh_load(&mut edited, &e).map_err(ShelfRefusal::Edit)?;
            edits.push(e);
        }
        // The countries drawn behind a map go with the map and come back with
        // it, in the same edit list, so one `u` takes both back.
        for e in backdrop_edits(&edited, plot, was_map, is_map, table, &lat) {
            edit::apply_for_fresh_load(&mut edited, &e).map_err(ShelfRefusal::Edit)?;
            edits.push(e);
        }
    }

    if changed {
        edits.extend(put_range_to_auto(&mut edited, plot, axis)?);
        edits.extend(take_out_rule_written(&mut edited, plot, axis, old)?);
    }
    *spec = edited;
    Ok(edits)
}

/// Put `column` on `axis` for the marks belonging to `layer_index` in
/// [`shelf_layers`].
///
/// On a single-layer plot (layer 0 with no sibling editable layers), delegates
/// to [`put_column_over`]. On a multi-layer plot, only the target layer's marks
/// are rebound so sibling layers reading other tables stay untouched.
///
/// # Errors
///
/// As [`put_column`]'s.
pub fn put_column_layer(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    axis: PlotAxis,
    column: &str,
    table: &[ColumnProfile],
    old: &RuleWritten,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let layers = shelf_layers(target);
    if layers.len() <= 1 && layer_index == 0 {
        return put_column_over(spec, plot, axis, column, table, old);
    }
    if find_column(table, column).is_none() {
        return Err(ShelfRefusal::NoSuchColumn(column.to_string()));
    }
    own::with_labels_off(spec, plot, table, |spec| {
        place_column_on_layer(spec, plot, layer_index, axis, column, table, old)
    })
}

/// [`put_column_layer`] for a `column` the table has, on a plot of more than
/// one layer whose text marks have no label.
fn place_column_on_layer(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    axis: PlotAxis,
    column: &str,
    table: &[ColumnProfile],
    old: &RuleWritten,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let layers = shelf_layers(target);
    let channel = channel_key(axis);
    let marks = marks_of(target);
    if marks.is_empty() {
        return Err(ShelfRefusal::Edit(RefuseReason::NoSuchMark));
    }
    let layer = layers
        .get(layer_index)
        .ok_or(ShelfRefusal::Edit(RefuseReason::NoSuchMark))?;
    let pair = (layer_index == 0)
        .then(|| map_pair(target, &layer.mark_ordinals, table))
        .flatten();
    let was_map = pair
        .as_ref()
        .is_some_and(|(lon, lat)| holds_pair_in_layer(target, &layer.mark_ordinals, lon, lat));

    let binding: Vec<usize> = layer
        .mark_ordinals
        .iter()
        .copied()
        .filter(|&i| marks[i].options.contains_key(channel))
        .collect();
    let moving = if binding.is_empty() {
        layer.mark_ordinals.clone()
    } else {
        binding
    };

    let mut edits: Vec<ChartEdit> = moving
        .into_iter()
        .filter_map(|i| summary::column_edit(plot, i, marks[i], channel, column, table))
        .collect();

    let before: Vec<Mark> = marks.iter().map(|m| (*m).clone()).collect();
    let mut edited = spec.clone();
    summary::apply_all(&mut edited, &edits)?;
    if !edits.is_empty() {
        let changed = summary::Changed {
            plot,
            layer_index,
            ordinals: &layer.mark_ordinals,
            before: &before,
            table,
        };
        edits.extend(summary::colour_follows(
            &mut edited,
            &changed,
            channel,
            column,
        )?);
        edits.extend(summary::settle(&mut edited, &changed)?);
        edits.extend(summary::ranges_to_auto(&mut edited, &changed)?);
    }
    let changed = !edits.is_empty();
    if let Some((lon, lat)) = pair {
        let after =
            plot_at_path(&edited, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
        let is_map = holds_pair_in_layer(after, &layer.mark_ordinals, &lon, &lat);
        let projected = after.attributes.contains_key(PROJECTION_KEY);
        let projection = match (was_map, is_map) {
            (true, false) if projected => Some(ChartEdit::RemovePlotAttribute {
                plot: plot.clone(),
                key: PROJECTION_KEY.to_string(),
            }),
            (false, true) if !projected => Some(ChartEdit::SetPlotAttribute {
                plot: plot.clone(),
                key: PROJECTION_KEY.to_string(),
                value: SpecValue::String(POINT_MAP_PROJECTION.to_string()),
            }),
            _ => None,
        };
        if let Some(e) = projection {
            edit::apply_for_fresh_load(&mut edited, &e).map_err(ShelfRefusal::Edit)?;
            edits.push(e);
        }
        for e in leading_backdrop_edits(&edited, plot, was_map, is_map, table, &lat) {
            edit::apply_for_fresh_load(&mut edited, &e).map_err(ShelfRefusal::Edit)?;
            edits.push(e);
        }
    }
    if changed && layer_index == 0 {
        edits.extend(put_range_to_auto(&mut edited, plot, axis)?);
        edits.extend(take_out_rule_written(&mut edited, plot, axis, old)?);
    }
    *spec = edited;
    Ok(edits)
}

/// The plot attribute an axis's tick format is written under, as Mosaic spells
/// it.
fn tick_format_key(axis: PlotAxis) -> &'static str {
    match axis {
        PlotAxis::X => "xTickFormat",
        PlotAxis::Y => "yTickFormat",
    }
}

/// The plot attribute an axis's title is written under, as Mosaic spells it.
fn title_key(axis: PlotAxis) -> &'static str {
    match axis {
        PlotAxis::X => "xLabel",
        PlotAxis::Y => "yLabel",
    }
}

/// Take `axis`'s tick format, title and log scale out of the plot at `plot`
/// where each still holds what `old` says the rule wrote, and return the edits
/// applied.
fn take_out_rule_written(
    spec: &mut Spec,
    plot: &ComponentPath,
    axis: PlotAxis,
    old: &RuleWritten,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let holds = |key: &str, written: &dyn Fn(&str) -> bool| matches!(target.attributes.get(key), Some(SpecValue::String(text)) if written(text));
    let mut keys = Vec::new();
    if holds(tick_format_key(axis), &|text| {
        old.tick_format.as_deref() == Some(text)
    }) {
        keys.push(tick_format_key(axis));
    }
    if holds(title_key(axis), &|text| {
        old.titles.iter().any(|t| t == text)
    }) {
        keys.push(title_key(axis));
    }
    if axis == PlotAxis::X && old.log_x && holds("xScale", &|text| text == "log") {
        keys.push("xScale");
    }
    let mut edits = Vec::new();
    for key in keys {
        let e = ChartEdit::RemovePlotAttribute {
            plot: plot.clone(),
            key: key.to_string(),
        };
        edit::apply_for_fresh_load(spec, &e).map_err(ShelfRefusal::Edit)?;
        edits.push(e);
    }
    Ok(edits)
}

/// The plot attribute an axis's range is written under, as Mosaic spells it.
#[must_use]
pub fn range_key(axis: PlotAxis) -> &'static str {
    match axis {
        PlotAxis::X => "xDomain",
        PlotAxis::Y => "yDomain",
    }
}

/// A number as the file spells it: a whole number as an integer, so `0` is not
/// written `0.0`.
#[must_use]
pub fn number_value(n: f64) -> SpecValue {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        SpecValue::Integer(n as i64)
    } else {
        SpecValue::Float(n)
    }
}

/// **Put the range of `axis` of the plot at `plot` back to auto**, editing `spec`
/// in place, and return the edits applied: none where the file sets neither two
/// ends nor a list of categories for the axis.
///
/// A listed domain is a range as two ends are: a band pins its categories to the
/// list, so a year tile's run of years left on an axis that now holds another
/// column would match none of its values and draw no bar.
///
/// The axis's own key comes out. A domain held under `xyDomain` stands for both
/// axes, so it is handed to the other axis under that axis's own key, unless the
/// other axis holds one, and then taken out.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when the plot path names no plot. `spec` is left as it
/// was.
pub fn put_range_to_auto(
    spec: &mut Spec,
    plot: &ComponentPath,
    axis: PlotAxis,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let readings = brightfield_spec::layout::read_domains_in(target, &spec.params);
    let (key, handed) = match readings.axis(axis) {
        DomainReading::Ends { key, lo, hi } => (
            *key,
            SpecValue::Array(vec![number_value(*lo), number_value(*hi)]),
        ),
        DomainReading::Categories { key, .. } => (
            *key,
            literal_attribute(target, &spec.params, key)
                .cloned()
                .unwrap_or(SpecValue::Null),
        ),
        _ => return Ok(Vec::new()),
    };
    let mut edited = spec.clone();
    let mut edits = Vec::new();
    if key == "xyDomain" {
        let other = match axis {
            PlotAxis::X => PlotAxis::Y,
            PlotAxis::Y => PlotAxis::X,
        };
        let mut shared = Vec::new();
        if !target.attributes.contains_key(range_key(other)) {
            shared.push(ChartEdit::SetPlotAttribute {
                plot: plot.clone(),
                key: range_key(other).to_string(),
                value: handed,
            });
        }
        shared.push(ChartEdit::RemovePlotAttribute {
            plot: plot.clone(),
            key: "xyDomain".to_string(),
        });
        for e in shared {
            edit::apply_for_fresh_load(&mut edited, &e).map_err(ShelfRefusal::Edit)?;
            edits.push(e);
        }
    } else if let Some(e) = put_setting(
        &mut edited,
        plot,
        key,
        &SpecValue::Null,
        &SettingWrite::Auto,
    )? {
        edits.push(e);
    }
    *spec = edited;
    Ok(edits)
}

/// What a settings row is written to: the analyst's value, or back to auto.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingWrite {
    /// This value, typed as the key takes it: a string for a scale, a number for
    /// a count of ticks, a switch for grid, zero and reverse.
    Value(SpecValue),
    /// Take the key out, so the plot draws brightfield's own.
    Auto,
}

/// The key a pair of axis keys share, which stands in for the axis's own where
/// the file names the pair once: `grid` sets `xGrid` and `yGrid` both.
fn shared_key(key: &str) -> Option<&'static str> {
    matches!(key, "xGrid" | "yGrid").then_some("grid")
}

/// **Write one settings row of the plot at `plot`**, editing `spec` in place,
/// and return the [`ChartEdit`] applied, or `None` where the spec already reads
/// as asked.
///
/// `key` is the plot attribute the row is written under and `default` is
/// brightfield's own value for it. A value is the analyst's when it differs from
/// `default`, so a value equal to it is written as the key taken out, and the
/// file names nothing it does not need. Three cases write the default instead,
/// as a value on the plot, because taking the key out would not bring the plot
/// back to it:
///
/// - the file's `plotDefaults:` names the key, so a removal has no line of the
///   plot's own to take out and the plot would read the default's value again;
///   the plot's own value wins;
/// - the value asked for is `default` and a key for both axes (`grid`) names a
///   value that differs, which would stand once the axis's own key is gone.
///
/// [`SettingWrite::Auto`] is the `⌫` and takes the axis's own key out and
/// leaves a key for both axes standing
/// (`a_default_is_the_key_taken_out_and_backspace_leaves_the_both_axes_key_standing`):
/// a plot that then reads that key's value reads it as set. Colour's scheme row
/// never reaches it: the window writes viridis by name in its place
/// (`backspace_names_viridis_only_where_a_scheme_is_named_and_takes_reverse_out`).
///
/// The edit is applied through [`edit::apply_for_fresh_load`], so a title is not
/// refused for being launch-fixed chrome, and the caller loads the page again.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when the plot path names no plot. `spec` is left as it
/// was.
pub fn put_setting(
    spec: &mut Spec,
    plot: &ComponentPath,
    key: &str,
    default: &SpecValue,
    write: &SettingWrite,
) -> Result<Option<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let own = target.attributes.get(key);
    let inherited = spec.plot_defaults.0.contains_key(key);
    let shared_differs = shared_key(key)
        .and_then(|shared| target.attributes.get(shared))
        .is_some_and(|value| value != default);
    let set = |value: SpecValue| ChartEdit::SetPlotAttribute {
        plot: plot.clone(),
        key: key.to_string(),
        value,
    };
    let edit = match write {
        SettingWrite::Value(value) if value != default => {
            (own != Some(value)).then(|| set(value.clone()))
        }
        SettingWrite::Value(_) if inherited || shared_differs => {
            (own != Some(default)).then(|| set(default.clone()))
        }
        SettingWrite::Auto if inherited => (own != Some(default)).then(|| set(default.clone())),
        SettingWrite::Value(_) | SettingWrite::Auto => {
            own.is_some().then(|| ChartEdit::RemovePlotAttribute {
                plot: plot.clone(),
                key: key.to_string(),
            })
        }
    };
    if let Some(edit) = &edit {
        let mut edited = spec.clone();
        edit::apply_for_fresh_load(&mut edited, edit).map_err(ShelfRefusal::Edit)?;
        *spec = edited;
    }
    Ok(edit)
}

/// **Put `column` on the colour of the plot at `plot`**, editing `spec` in
/// place, and return the [`ChartEdit`]s applied, in the order they were
/// applied.
///
/// The list holds, in order:
///
/// 1. a [`ChartEdit::SetChannel`] of `fill` for each mark that reads through a
///    selection (`filterBy:`) and does not already bind `fill` to `column`, in
///    the plot's mark order, or one for the first mark when no mark reads
///    through a selection;
/// 2. a [`ChartEdit::SetPlotAttribute`] of `colorScheme` to the scheme the
///    renderer draws a ramp in, when the first list is not empty, `column` is
///    one the dot paints along a ramp, and the plot carries no `colorScheme`;
/// 3. a [`ChartEdit::AddColourLegend`], when the first list is not empty and no
///    colour legend is drawn for the plot already ([`edit::colour_legend_covers`]).
///
/// A column put on a colour that already holds another replaces it, and one
/// already where it is put yields no edits, the scheme and legend edits
/// included, and leaves the spec equal. No edit touches a mark that does not
/// read through a selection when one does, so the map's ghost layer keeps its
/// ink.
///
/// **Why the scheme is written.** brightfield's default scheme is not
/// Mosaic's, so a saved chart that names none is drawn by Mosaic in a ramp
/// brightfield did not show. The file names it. A `colorScheme` the plot
/// already carries is the analyst's, or a chart saved before this edit wrote
/// one, and is left alone; a column of strings paints by category and no ramp
/// names it.
///
/// **Why the legend is written.** The page draws a legend for the colour, and a
/// chart saved from brightfield and opened in Mosaic shows none unless the file
/// holds one. A plot that has a colour legend drawn for it already, among its
/// items or in a standalone one that names it with `for:`, is given no second.
/// A column already on the colour gives no `fill` edit and so no legend edit:
/// the plot reads as the analyst left it, a chart saved before this edit wrote
/// a legend included.
///
/// **Why a set domain and pivot go.** Both were values of the old column, so a
/// new column takes a set `colorDomain` out, and a diverging scale's
/// `colorPivot` is written again as the new column's auto pivot (taken out where
/// the column has no profile to read one from). A column of names takes out the
/// scale brightfield wrote for a ramp as well, since names paint by category: a
/// literal `colorScale` the scale row writes, the numbers written beside it
/// as `colorPivot` and `colorN`, and its own pair. A `$param`, a scale the shelf
/// does not write, and an analyst's own `colorRange` stay. A diverging scale, or a plot with a written range, is
/// given no scheme, since neither draws one.
///
/// # Errors
///
/// [`ShelfRefusal::NoSuchColumn`] when the table has no `column`, and
/// [`ShelfRefusal::Edit`] when the plot path names no plot or the plot has no
/// mark. Either way `spec` is left as it was.
pub fn put_colour(
    spec: &mut Spec,
    plot: &ComponentPath,
    column: &str,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    put_colour_layer(spec, plot, 0, column, table)
}

/// Put `column` on the colour (`fill`) of the marks belonging to `layer_index`
/// in [`shelf_layers`].
///
/// # Errors
///
/// As [`put_colour`]'s.
pub fn put_colour_layer(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    column: &str,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    if find_column(table, column).is_none() {
        return Err(ShelfRefusal::NoSuchColumn(column.to_string()));
    }
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let painted = colour_painted(target, layer_index)?;
    let marks = marks_of(target);
    if let Some(counts_rows) = painted
        .iter()
        .find_map(|&i| summary::colour_splits(marks[i], column, table))
    {
        return Err(ShelfRefusal::ColourSplitsSummary { counts_rows });
    }
    paint_marks(spec, plot, &painted, column, table)
}

/// The marks a colour put on the layer at `layer_index` of `plot` paints: the
/// ones that read the selection, or the layer's first in a layer without one.
fn colour_painted(plot: &PlotNode, layer_index: usize) -> Result<Vec<usize>, ShelfRefusal> {
    let marks = marks_of(plot);
    if marks.is_empty() {
        return Err(ShelfRefusal::Edit(RefuseReason::NoSuchMark));
    }
    let layers = shelf_layers(plot);
    Ok(if layers.len() <= 1 && layer_index == 0 {
        let highlighted: Vec<usize> = (0..marks.len())
            .filter(|&i| reads_selection(marks[i]))
            .collect();
        if highlighted.is_empty() {
            vec![0]
        } else {
            highlighted
        }
    } else {
        let layer = layers
            .get(layer_index)
            .ok_or(ShelfRefusal::Edit(RefuseReason::NoSuchMark))?;
        let highlighted: Vec<usize> = layer
            .mark_ordinals
            .iter()
            .copied()
            .filter(|&i| reads_selection(marks[i]))
            .collect();
        if highlighted.is_empty() {
            vec![layer.mark_ordinals[0]]
        } else {
            highlighted
        }
    })
}

/// Whether [`put_colour_layer`] takes `column` on the layer at `layer_index` of
/// `plot`, rather than refusing it for splitting the layer's summary.
pub(crate) fn takes_colour(
    plot: &PlotNode,
    layer_index: usize,
    column: &str,
    table: &[ColumnProfile],
) -> bool {
    let marks = marks_of(plot);
    colour_painted(plot, layer_index).is_ok_and(|painted| {
        painted
            .iter()
            .all(|&i| summary::colour_splits(marks[i], column, table).is_none())
    })
}

/// The edit that takes `key` off the plot at `plot`: its line taken out, or,
/// where `plotDefaults:` holds the key, a null written on the plot. A default has
/// no line of the plot's own to take out, and the null, which draws as no key,
/// stands over it.
pub(crate) fn unset_key(spec: &Spec, plot: &ComponentPath, key: &str) -> ChartEdit {
    if spec.plot_defaults.0.contains_key(key) {
        ChartEdit::SetPlotAttribute {
            plot: plot.clone(),
            key: key.to_string(),
            value: SpecValue::Null,
        }
    } else {
        ChartEdit::RemovePlotAttribute {
            plot: plot.clone(),
            key: key.to_string(),
        }
    }
}

/// Whether `plot` gives `key` a value. A null, as [`unset_key`] writes, is not one.
pub(crate) fn names_key(plot: &PlotNode, key: &str) -> bool {
    plot.attributes
        .get(key)
        .is_some_and(|value| *value != SpecValue::Null)
}

/// The edits that take out of the plot's colour scale what was set for the column
/// its colour held, as `column` takes its place.
///
/// A domain and a pivot belong to the column they were set against: a new column
/// takes a set domain out and a diverging scale's pivot is read afresh when the
/// chart's data-coloured marks actually draw diverging (`diverging`).
fn scale_leaves_column(
    spec: &Spec,
    plot: &ComponentPath,
    target: &PlotNode,
    column: &str,
    table: &[ColumnProfile],
    diverging: bool,
) -> Vec<ChartEdit> {
    let ramp = is_ramp_column(column, table);
    let unset = |key: &str| unset_key(spec, plot, key);
    let mut edits = Vec::new();
    // A domain the domain row writes goes, `Fixed` or two ends, as
    // `a_column_change_leaves_a_param_domain` holds: a `$param` or a word the
    // shelf does not offer is the file's own.
    if matches!(
        target.attributes.get("colorDomain"),
        Some(SpecValue::Array(_))
    ) || matches!(
        target.attributes.get("colorDomain"),
        Some(SpecValue::String(word)) if word == "Fixed"
    ) {
        edits.push(unset("colorDomain"));
    }
    if !ramp {
        // A column of names paints by category, so the scale brightfield
        // wrote for a ramp goes with it: its kind where it is the literal
        // word the scale row writes, the pivot and count written as numbers
        // beside it, and its own pair. A `$param`, a scale the shelf does not
        // write, and an analyst's own range stay.
        let shelfs_scale = matches!(
            target.attributes.get("colorScale"),
            Some(SpecValue::String(word)) if matches!(
                word.as_str(),
                "diverging" | "quantize" | "quantile" | "log"
            )
        );
        let written_number = |key: &str| {
            matches!(
                target.attributes.get(key),
                Some(SpecValue::Integer(_) | SpecValue::Float(_))
            )
        };
        let keys = ["colorScale", "colorPivot", "colorN"]
            .into_iter()
            .filter(|&key| shelfs_scale && (key == "colorScale" || written_number(key)));
        for key in keys {
            edits.push(unset(key));
        }
        if holds_own_pair(target.attributes.get("colorRange")) {
            edits.push(unset("colorRange"));
        }
    } else if diverging {
        let moments = find_column(table, column).and_then(|c| c.moments.as_ref());
        edits.push(match moments {
            Some(moments) => ChartEdit::SetPlotAttribute {
                plot: plot.clone(),
                key: "colorPivot".to_string(),
                // In the numbers the file writes, a hundred times the column's
                // on a scale in percent.
                value: number_value(as_shown(
                    auto_pivot(moments),
                    colour_shown(target, &spec.params),
                )),
            },
            None => unset("colorPivot"),
        });
    }
    edits
}

/// Whether `table` holds `column` as one the colour paints along a ramp.
fn is_ramp_column(column: &str, table: &[ColumnProfile]) -> bool {
    find_column(table, column).is_some_and(|c| is_ramp_type(&c.type_name))
}

/// Put `column` on the colour of the plot's marks `painted`, with what follows
/// from it on the plot: its scheme, domain, scale and legend, as [`put_colour`]
/// says.
fn paint_marks(
    spec: &mut Spec,
    plot: &ComponentPath,
    painted: &[usize],
    column: &str,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let marks = marks_of(target);
    let mut edits: Vec<ChartEdit> = painted
        .iter()
        .copied()
        .filter(|&i| column_name_of(marks[i], COLOUR_KEY).as_deref() != Some(column))
        .map(|mark_ordinal| channel_edit(plot, mark_ordinal, COLOUR_KEY, column, table))
        .collect();

    let ramp = is_ramp_column(column, table);
    let coloured_marks: Vec<MarkKind> = marks
        .iter()
        .enumerate()
        .filter(|&(i, mark)| painted.contains(&i) || crate::shelf::mark_reads_colour_data(mark))
        .map(|(_, mark)| mark.kind)
        .collect();
    let diverging = resolve_colour_scale_diverging(target, &spec.params)
        && brightfield_render::scene::colour_diverging_applies(&coloured_marks);
    // A column already on the colour yields no fill edit, so it names no
    // scheme either: the plot reads as the analyst left it. A diverging scale
    // drawn by these marks and a written range are drawn without a scheme, so
    // neither is given one.
    let names_scheme = !edits.is_empty()
        && ramp
        && !diverging
        && !names_key(target, SCHEME_KEY)
        && !names_key(target, "colorRange");
    if names_scheme {
        edits.push(ChartEdit::SetPlotAttribute {
            plot: plot.clone(),
            key: SCHEME_KEY.to_string(),
            value: SpecValue::String(SequentialScheme::default().wire_name().to_string()),
        });
    }

    if !edits.is_empty() {
        edits.extend(scale_leaves_column(
            spec, plot, target, column, table, diverging,
        ));
    }

    // The edits go onto a copy first, so a refusal part-way leaves the spec
    // as it was.
    let mut edited = spec.clone();
    for e in &edits {
        edit::apply_for_fresh_load(&mut edited, e).map_err(ShelfRefusal::Edit)?;
    }

    if !edits.is_empty() && !edit::colour_legend_covers(&edited, &plot.0) {
        let legend = ChartEdit::AddColourLegend { plot: plot.clone() };
        edit::apply_for_fresh_load(&mut edited, &legend).map_err(ShelfRefusal::Edit)?;
        edits.push(legend);
    }
    *spec = edited;
    Ok(edits)
}

/// Write colour's scale on the plot at `plot`: the keys the scale and its
/// parameter take, and the keys the other scales leave behind taken out.
///
/// Diverging names its pivot and brightfield's pair, and takes the scheme out,
/// since the pair is the diverging scale's colours. Steps names its count and
/// puts the scheme back where the plot names none, since a saved file names the
/// scheme it is drawn in; quantile writes the same keys under its own name. Log
/// names itself alone and keeps a scheme as linear does. Linear takes the
/// scale's keys out and leaves the scheme. A `$param` that already holds the
/// scale a count is typed for stays (`a_count_typed_under_a_param_scale_keeps_the_param`).
///
/// **A step of the scale keeps an analyst's own `colorRange`** (one that is not
/// brightfield's pair): diverging writes the pair where the plot writes no range
/// or writes the pair, and the other scales take out the pair alone
/// (`choosing_the_pair_replaces_an_analysts_colours_and_a_scale_step_keeps_them`).
/// An explicit choice on the scheme row replaces the analyst's colours
/// ([`put_diverging_scheme`], [`put_scheme_over_range`]).
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when the plot path names no plot. `spec` is left as it
/// was.
pub fn put_colour_scale(
    spec: &mut Spec,
    plot: &ComponentPath,
    write: &ColourScaleWrite,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let pair = own_pair_value();
    let holds_pair = holds_own_pair(target.attributes.get("colorRange"));
    let own_colours = own_colour_range(spec, target).is_some();
    let names_scheme = names_key(target, SCHEME_KEY);
    let viridis = || SpecValue::String(SequentialScheme::default().wire_name().to_string());
    let set = |key: &str, value: SpecValue| ChartEdit::SetPlotAttribute {
        plot: plot.clone(),
        key: key.to_string(),
        value,
    };
    let remove = |key: &str| ChartEdit::RemovePlotAttribute {
        plot: plot.clone(),
        key: key.to_string(),
    };
    let mut wanted = Vec::new();
    match write {
        ColourScaleWrite::Linear => {
            wanted.extend([remove("colorScale"), remove("colorPivot"), remove("colorN")]);
            if holds_pair {
                wanted.push(remove("colorRange"));
                wanted.push(set(SCHEME_KEY, viridis()));
            }
        }
        ColourScaleWrite::Diverging { pivot } => {
            wanted.push(set(
                "colorScale",
                SpecValue::String("diverging".to_string()),
            ));
            wanted.push(match pivot {
                Some(p) => set("colorPivot", number_value(p.get())),
                None => remove("colorPivot"),
            });
            wanted.extend([remove("colorN"), remove(SCHEME_KEY)]);
            if !own_colours {
                wanted.push(set("colorRange", pair));
            }
        }
        ColourScaleWrite::Log => {
            wanted.push(set("colorScale", SpecValue::String("log".to_string())));
            wanted.extend([remove("colorPivot"), remove("colorN")]);
            if holds_pair {
                wanted.push(remove("colorRange"));
            }
            if !names_scheme || holds_pair {
                wanted.push(set(SCHEME_KEY, viridis()));
            }
        }
        ColourScaleWrite::Steps { count } | ColourScaleWrite::Quantile { count } => {
            let (word, held) = match write {
                ColourScaleWrite::Quantile { .. } => (
                    "quantile",
                    resolve_colour_scale_quantile(target, &spec.params),
                ),
                _ => (
                    "quantize",
                    resolve_colour_scale_quantize(target, &spec.params),
                ),
            };
            if !held {
                wanted.push(set("colorScale", SpecValue::String(word.to_string())));
            }
            wanted.push(set(
                "colorN",
                SpecValue::Integer(i64::try_from(*count).unwrap_or(5)),
            ));
            wanted.push(remove("colorPivot"));
            if holds_pair {
                wanted.push(remove("colorRange"));
            }
            if !names_scheme || holds_pair {
                wanted.push(set(SCHEME_KEY, viridis()));
            }
        }
    }
    apply_present(spec, plot, wanted)
}

/// Write the scheme of a diverging scale on the plot at `plot`: `rdbu` names it
/// and takes `colorRange` out, and the pair (the scale's auto) takes the scheme
/// out and writes the pair as `colorRange`.
///
/// This is an explicit choice on the scheme row, so it replaces an analyst's own
/// `colorRange` too: the renderer draws any range in place of a scheme, and the
/// key written is then the one drawn.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when the plot path names no plot. `spec` is left as it
/// was.
pub fn put_diverging_scheme(
    spec: &mut Spec,
    plot: &ComponentPath,
    rdbu: bool,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let set = |key: &str, value: SpecValue| ChartEdit::SetPlotAttribute {
        plot: plot.clone(),
        key: key.to_string(),
        value,
    };
    let remove = |key: &str| ChartEdit::RemovePlotAttribute {
        plot: plot.clone(),
        key: key.to_string(),
    };
    let wanted = if rdbu {
        vec![
            set(
                SCHEME_KEY,
                SpecValue::String(SequentialScheme::Rdbu.wire_name().to_string()),
            ),
            remove("colorRange"),
        ]
    } else {
        vec![remove(SCHEME_KEY), set("colorRange", own_pair_value())]
    };
    apply_present(spec, plot, wanted)
}

/// Write the scheme of a linear or stepped scale on the plot at `plot` over an
/// analyst's own `colorRange`, which the renderer draws in place of any scheme:
/// `scheme` is named and the range taken out, so the key written is the one
/// drawn. `None` is `⌫`, which takes the range out and names viridis where the
/// plot names a scheme, since a saved file names the scheme it is drawn in.
///
/// An explicit choice on the scheme row, as [`put_diverging_scheme`] is.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when the plot path names no plot. `spec` is left as it
/// was.
pub fn put_scheme_over_range(
    spec: &mut Spec,
    plot: &ComponentPath,
    scheme: Option<SequentialScheme>,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let names_scheme = names_key(target, SCHEME_KEY);
    let mut wanted = Vec::new();
    let named = match scheme {
        Some(scheme) => Some(scheme),
        None => names_scheme.then(SequentialScheme::default),
    };
    if let Some(named) = named {
        wanted.push(ChartEdit::SetPlotAttribute {
            plot: plot.clone(),
            key: SCHEME_KEY.to_string(),
            value: SpecValue::String(named.wire_name().to_string()),
        });
    }
    wanted.push(ChartEdit::RemovePlotAttribute {
        plot: plot.clone(),
        key: "colorRange".to_string(),
    });
    apply_present(spec, plot, wanted)
}

/// Apply each of `wanted` to `spec` through [`edit::apply_for_fresh_load`], and
/// return those that changed it: a removal of a key the plot lacks is dropped,
/// and so is a set to the value already held. A removal of a key `plotDefaults:`
/// holds is made as [`unset_key`] makes it. `spec` is left as it was on a refusal.
fn apply_present(
    spec: &mut Spec,
    plot: &ComponentPath,
    wanted: Vec<ChartEdit>,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let mut edited = spec.clone();
    let mut kept = Vec::new();
    for e in wanted {
        let e = match e {
            ChartEdit::RemovePlotAttribute { plot, key } => unset_key(&edited, &plot, &key),
            e => e,
        };
        let held = plot_at_path(&edited, &plot.0).map(|p| &p.attributes);
        let changes = match &e {
            ChartEdit::SetPlotAttribute { key, value, .. } => {
                held.and_then(|a| a.get(key)) != Some(value)
            }
            ChartEdit::RemovePlotAttribute { key, .. } => held.is_some_and(|a| a.contains_key(key)),
            _ => true,
        };
        if changes {
            edit::apply_for_fresh_load(&mut edited, &e).map_err(ShelfRefusal::Edit)?;
            kept.push(e);
        }
    }
    *spec = edited;
    Ok(kept)
}

/// Whether a `colorRange` is brightfield's own pair, read as the renderer reads
/// it: each string through the colour parser, and the three within the one
/// eight-bit step the file's round trip allows, so upper-case hex still is.
fn holds_own_pair(range: Option<&SpecValue>) -> bool {
    let Some(SpecValue::Array(items)) = range else {
        return false;
    };
    let colours: Option<Vec<[f32; 4]>> = items
        .iter()
        .map(|v| match v {
            SpecValue::String(s) => {
                brightfield_render::mark::parse_colour_literal(s).map(|c| c.components)
            }
            _ => None,
        })
        .collect();
    colours.is_some_and(|c| brightfield_render::scale::is_own_diverging_range(&c))
}

/// brightfield's diverging pair as the file holds it: three hex strings.
fn own_pair_value() -> SpecValue {
    SpecValue::Array(
        brightfield_render::scale::own_diverging_range()
            .iter()
            .map(|c| SpecValue::String(hex(*c)))
            .collect(),
    )
}

/// `#rrggbb` for a colour, alpha dropped.
fn hex(c: [f32; 4]) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c[0]), byte(c[1]), byte(c[2]))
}

/// Whether the dot paints a column of this DuckDB type along a ramp: the
/// integers, the floats, `DECIMAL`, and the microsecond `TIMESTAMP`.
///
/// **Not [`crate::chart_kinds`]'s `is_binnable_type`**, which asks what the
/// bin arithmetic can subtract and so leaves the timestamps out. `HUGEINT` and
/// `UHUGEINT` are here because both reach the renderer as `Decimal128`. A `DATE`
/// builds a `Time` scale rather than a colour ramp, and a `TIME` reaches the
/// renderer as `Time64`, which `column_as_f64` does not read, and the second-,
/// millisecond- and nanosecond-precision timestamps arrive in units it does not
/// read either, so those are not here.
///
/// **A timestamp is here because that reader reads it, and the dot does not
/// yet draw a ramp for one**: `augment_fill_ramp` leaves the `Time` scale the
/// column was typed with, so a page loaded from the edit draws no ramp for a
/// timestamp fill. `a_column_names_the_scheme_when_the_page_loaded_from_the_edit_draws_it_as_a_ramp`
/// holds the other columns to the page and leaves this one out for that reason.
fn is_ramp_type(duckdb_type: &str) -> bool {
    matches!(
        type_base(duckdb_type).as_str(),
        "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "BIGINT"
            | "HUGEINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
            | "UHUGEINT"
            | "FLOAT"
            | "REAL"
            | "DOUBLE"
            | "DECIMAL"
            | "NUMERIC"
            | "TIMESTAMP"
            | "DATETIME"
            | "TIMESTAMPTZ"
    )
}

/// The channel key an axis is bound through.
fn channel_key(axis: PlotAxis) -> &'static str {
    match axis {
        PlotAxis::X => "x",
        PlotAxis::Y => "y",
    }
}

/// The plot's marks, in order.
pub(crate) fn marks_of(plot: &PlotNode) -> Vec<&Mark> {
    plot.items
        .iter()
        .filter_map(|c| match c {
            Component::Mark(m) => Some(m),
            _ => None,
        })
        .collect()
}

/// The one of `marks` a reader sees as the picture: the first that binds `x` or
/// `y` and reads through a selection, or else the first that binds either.
///
/// A plot may draw its whole table behind the rows selected in a different mark,
/// as the earthquake start does with grey dots under a hexbin. The layer drawn
/// over the ghost carries the encoding, so it names the mark, as it already
/// names the colour.
pub(crate) fn positioned_mark<'a>(marks: &[&'a Mark]) -> Option<&'a Mark> {
    let positioned = || {
        marks
            .iter()
            .copied()
            .filter(|m| m.options.contains_key("x") || m.options.contains_key("y"))
    };
    positioned()
        .find(|m| reads_selection(m))
        .or_else(|| positioned().next())
}

/// The plot's primary mark: the mark `positioned_mark` finds, or else the
/// first non-backdrop mark, or the first mark when every mark is a backdrop.
///
/// Shared by [`crate::shelf::ShelfChannels::of_plot`], [`put_mark`] and
/// [`offer_marks`] so the mark cell, its list and the edit agree on which mark
/// is being edited.
pub(crate) fn primary_mark(plot: &PlotNode) -> Option<&Mark> {
    let marks = marks_of(plot);
    let first = *marks.first()?;
    positioned_mark(&marks)
        .or_else(|| marks.iter().copied().find(|m| !is_backdrop(m)))
        .or(Some(first))
}

/// One Mosaic mark, as the mark cell's list offers it for a plot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListMark {
    /// The mark kind.
    pub kind: MarkKind,
    /// Why the shelf's current columns, types or projection cannot draw this
    /// mark, or `None` when the chart can switch to it now.
    pub reason: Option<String>,
}

impl ListMark {
    /// Whether the chart can switch to this mark as the shelf stands.
    #[must_use]
    pub fn available(&self) -> bool {
        self.reason.is_none()
    }
}

/// Implemented Mosaic marks in the order the mark list presents them, most
/// commonly chosen first.
const IMPLEMENTED_MARK_ORDER: [MarkKind; 26] = [
    MarkKind::Dot,
    MarkKind::Line,
    MarkKind::LineY,
    MarkKind::LineX,
    MarkKind::AreaY,
    MarkKind::AreaX,
    MarkKind::BarY,
    MarkKind::BarX,
    MarkKind::Hexbin,
    MarkKind::Density,
    MarkKind::DensityX,
    MarkKind::DensityY,
    MarkKind::Heatmap,
    MarkKind::Contour,
    MarkKind::Raster,
    MarkKind::Cell,
    MarkKind::RectY,
    MarkKind::RectX,
    MarkKind::Rect,
    MarkKind::RegressionY,
    MarkKind::RegressionX,
    MarkKind::RuleX,
    MarkKind::RuleY,
    MarkKind::Text,
    MarkKind::Geo,
    MarkKind::Hexgrid,
];

/// Marks Brightfield draws from a chart's file and the shelf greys out: it has
/// no way to set what each needs, such as a waffle's `unit`, a vector's
/// `length`, an arrow's two ends or a frame's edges.
const DRAWN_FROM_A_FILE_ALONE: [MarkKind; 40] = [
    MarkKind::DotX,
    MarkKind::DotY,
    MarkKind::Circle,
    MarkKind::TextX,
    MarkKind::TextY,
    MarkKind::Area,
    MarkKind::CellX,
    MarkKind::CellY,
    MarkKind::TickX,
    MarkKind::TickY,
    MarkKind::ErrorbarX,
    MarkKind::ErrorbarY,
    MarkKind::Link,
    MarkKind::Arrow,
    MarkKind::Frame,
    MarkKind::AxisX,
    MarkKind::AxisY,
    MarkKind::AxisFx,
    MarkKind::AxisFy,
    MarkKind::GridX,
    MarkKind::GridY,
    MarkKind::GridFx,
    MarkKind::GridFy,
    MarkKind::WaffleX,
    MarkKind::WaffleY,
    MarkKind::Vector,
    MarkKind::VectorX,
    MarkKind::VectorY,
    MarkKind::Spike,
    MarkKind::Hexagon,
    MarkKind::Voronoi,
    MarkKind::VoronoiMesh,
    MarkKind::DelaunayMesh,
    MarkKind::DelaunayLink,
    MarkKind::Hull,
    MarkKind::DenseLine,
    MarkKind::RasterTile,
    MarkKind::Sphere,
    MarkKind::Graticule,
    MarkKind::Image,
];

/// Reason shown on marks the chart's file can hold and the shelf cannot set up.
pub const DRAWN_FROM_A_FILE_REASON: &str = "written in the chart's file";

/// Reason shown on Mosaic marks Brightfield does not render yet.
pub const UNIMPLEMENTED_MARK_REASON: &str = "not yet drawn by Brightfield";

/// Fallback list of every Mosaic mark when a list is built without a plot to
/// judge channels against: implemented marks live, unimplemented marks greyed.
#[must_use]
pub fn default_marks() -> Vec<ListMark> {
    let mut out = Vec::with_capacity(MarkKind::all().len());
    for kind in IMPLEMENTED_MARK_ORDER {
        out.push(ListMark { kind, reason: None });
    }
    for kind in DRAWN_FROM_A_FILE_ALONE {
        out.push(ListMark {
            kind,
            reason: Some(DRAWN_FROM_A_FILE_REASON.to_string()),
        });
    }
    for &kind in MarkKind::all() {
        if kind.status() != ImplStatus::Implemented {
            out.push(ListMark {
                kind,
                reason: Some(UNIMPLEMENTED_MARK_REASON.to_string()),
            });
        }
    }
    out
}

/// Every Mosaic mark, judged against `plot`'s current channels, column types
/// (`table`) and projection.
///
/// Marks the chart can switch to right now lead the list; marks the shelf's
/// current columns, types or projection cannot draw follow greyed out with
/// their reasons, ahead of Mosaic marks Brightfield does not draw yet.
#[must_use]
pub fn offer_marks(plot: &PlotNode, table: &[ColumnProfile]) -> Vec<ListMark> {
    offer_marks_for_layer(plot, 0, table)
}

/// Mosaic marks judged against the marks of `layer_index` in [`shelf_layers`]
/// and that layer's table profiles (`table`).
#[must_use]
pub fn offer_marks_for_layer(
    plot: &PlotNode,
    layer_index: usize,
    table: &[ColumnProfile],
) -> Vec<ListMark> {
    let mut available = Vec::new();
    let mut unavailable_implemented = Vec::new();
    let mut unimplemented = Vec::new();

    for kind in IMPLEMENTED_MARK_ORDER {
        match mark_reason_for_layer(kind, plot, layer_index, table) {
            None => available.push(ListMark { kind, reason: None }),
            Some(reason) => unavailable_implemented.push(ListMark {
                kind,
                reason: Some(reason),
            }),
        }
    }
    for &kind in MarkKind::all() {
        if kind.status() != ImplStatus::Implemented {
            unimplemented.push(ListMark {
                kind,
                reason: Some(UNIMPLEMENTED_MARK_REASON.to_string()),
            });
        } else if !IMPLEMENTED_MARK_ORDER.contains(&kind) {
            match mark_reason_for_layer(kind, plot, layer_index, table) {
                None => available.push(ListMark { kind, reason: None }),
                Some(reason) => unavailable_implemented.push(ListMark {
                    kind,
                    reason: Some(reason),
                }),
            }
        }
    }

    available.extend(unavailable_implemented);
    available.extend(unimplemented);
    available
}

/// **Change the mark kind of the plot at `plot` to `new_kind`**, editing `spec`
/// in place, and return the [`ChartEdit`]s applied, in order.
///
/// Each non-backdrop mark on the plot that carries the plot's primary mark
/// kind (`primary_mark`) is retyped together, so a two-layer plot such as a
/// ghost-and-highlighted scatter moves both layers in one edit batch. A change
/// to `hexbin` is the exception: it moves the highlighted layer alone, because a
/// hexbin draws no literal ink, so a ghost retyped with it would stand as solid
/// hexagons around the counted ones. A mark that becomes a bar over a number in
/// `table` starts on the average, a summary or a bar order the new kind cannot
/// draw comes out, and a summary it can draw stays. A mark that becomes a text
/// prints the figure it stood at, and one that stops being a text or a dot
/// leaves its label or the column it was sized by. Asking for the kind the plot
/// already carries yields no edits and leaves `spec` equal.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when `plot` names no plot or the plot has no mark.
/// Either way `spec` is left as it was.
pub fn put_mark(
    spec: &mut Spec,
    plot: &ComponentPath,
    new_kind: MarkKind,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    put_mark_layer(spec, plot, 0, new_kind, table)
}

/// Change the mark kind of the marks in `layer_index` of [`shelf_layers`] to
/// `new_kind`, editing `spec` in place.
///
/// # Errors
///
/// As [`put_mark`]'s.
pub fn put_mark_layer(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    new_kind: MarkKind,
    table: &[ColumnProfile],
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let (current, mut ordinals) =
        mark_cell_marks(target, layer_index).ok_or(ShelfRefusal::Edit(RefuseReason::NoSuchMark))?;
    if current == new_kind {
        return Ok(Vec::new());
    }
    let marks = marks_of(target);
    let ghost_stays =
        new_kind == MarkKind::Hexbin && ordinals.iter().any(|&i| reads_selection(marks[i]));
    if ghost_stays {
        ordinals.retain(|&i| reads_selection(marks[i]));
    }
    let before: Vec<Mark> = marks.iter().map(|m| (*m).clone()).collect();
    // What the new kind cannot draw comes out before the mark is retyped, so
    // each edit in turn leaves a file that reads back as the chart drawn.
    let mut edits: Vec<ChartEdit> = Vec::new();
    for &mark_ordinal in &ordinals {
        let mark = marks[mark_ordinal];
        edits.extend(own::leave_behind(plot, mark_ordinal, mark, new_kind));
        edits.extend(summary::undrawable(
            plot,
            mark_ordinal,
            mark,
            new_kind,
            table,
        ));
        if let Some(ValueOrParamRef::Value(SpecValue::Sort { channel, .. })) =
            mark.options.get("sort")
        {
            let band = new_kind.band_aggregate_axes().map(|(_, band)| band);
            if band != Some(channel.as_str()) {
                edits.push(ChartEdit::RemoveMarkOption {
                    plot: plot.clone(),
                    mark_ordinal,
                    key: "sort".to_string(),
                });
            }
        }
        edits.push(ChartEdit::ChangeMarkType {
            plot: plot.clone(),
            mark_ordinal,
            new_kind,
        });
    }
    let mut edited = spec.clone();
    summary::apply_all(&mut edited, &edits)?;
    let changed = summary::Changed {
        plot,
        layer_index,
        ordinals: &ordinals,
        before: &before,
        table,
    };
    edits.extend(summary::settle(&mut edited, &changed)?);
    edits.extend(summary::ranges_to_auto(&mut edited, &changed)?);
    if new_kind == MarkKind::Text {
        edits.extend(own::start_labels(
            &mut edited,
            plot,
            &ordinals,
            &before,
            table,
        )?);
    }
    *spec = edited;
    Ok(edits)
}

/// The kind the mark cell names for `layer_index` of [`shelf_layers`] on `plot`,
/// and the ordinals of the marks it stands for: each non-backdrop mark of the
/// layer that is of that kind, so a ghost-and-highlighted pair is one mark to
/// the shelf. `None` where the plot has no mark or no such layer.
pub(crate) fn mark_cell_marks(
    plot: &PlotNode,
    layer_index: usize,
) -> Option<(MarkKind, Vec<usize>)> {
    let marks = marks_of(plot);
    let layers = shelf_layers(plot);
    let (kind, mut ordinals, first) = if layers.len() <= 1 && layer_index == 0 {
        let kind = primary_mark(plot)?.kind;
        let ordinals: Vec<usize> = (0..marks.len())
            .filter(|&i| !is_backdrop(marks[i]) && marks[i].kind == kind)
            .collect();
        (kind, ordinals, 0)
    } else {
        let layer = layers.get(layer_index)?;
        let ordinals: Vec<usize> = layer
            .mark_ordinals
            .iter()
            .copied()
            .filter(|&i| marks.get(i).is_some_and(|m| m.kind == layer.kind))
            .collect();
        (layer.kind, ordinals, *layer.mark_ordinals.first()?)
    };
    if ordinals.is_empty() {
        ordinals.push(first);
    }
    Some((kind, ordinals))
}

/// **Write one settings row of the mark cell** for `layer_index` of the plot at
/// `plot`, editing `spec` in place, and return the [`ChartEdit`]s applied.
///
/// The marks the cell stands for (`mark_cell_marks`) take the value together
/// (`a_layers_ghost_and_highlight_take_the_value_and_another_layer_does_not`), so the
/// ghost behind a highlighted layer keeps the size and opacity of the dots over
/// it. A value equal to `default`, and [`SettingWrite::Auto`], take the option
/// out of each mark that carries it. A mark that binds the option to a column,
/// an expression or a `$param` is passed over, whichever mark the row reads.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when `plot` names no plot or the layer has no mark.
/// Either way `spec` is left as it was.
pub fn put_mark_setting(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
    key: &str,
    default: &SpecValue,
    write: &SettingWrite,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let (_, ordinals) =
        mark_cell_marks(target, layer_index).ok_or(ShelfRefusal::Edit(RefuseReason::NoSuchMark))?;
    let marks = marks_of(target);
    let edits: Vec<ChartEdit> = ordinals
        .into_iter()
        .filter(|&i| !crate::shelf::mark_option_is_the_files(marks[i], key))
        .filter_map(|mark_ordinal| {
            let own = marks[mark_ordinal].options.get(key);
            match write {
                SettingWrite::Value(value) if value != default => {
                    let held = matches!(own, Some(ValueOrParamRef::Value(held)) if held == value);
                    (!held).then(|| ChartEdit::SetMarkOption {
                        plot: plot.clone(),
                        mark_ordinal,
                        key: key.to_string(),
                        value: value.clone(),
                    })
                }
                SettingWrite::Value(_) | SettingWrite::Auto => {
                    own.is_some().then(|| ChartEdit::RemoveMarkOption {
                        plot: plot.clone(),
                        mark_ordinal,
                        key: key.to_string(),
                    })
                }
            }
        })
        .collect();
    let mut edited = spec.clone();
    for e in &edits {
        edit::apply_for_fresh_load(&mut edited, e).map_err(ShelfRefusal::Edit)?;
    }
    *spec = edited;
    Ok(edits)
}

/// **Append a new mark layer reading `table_name` onto the plot at `plot`**,
/// editing `spec` in place, and returning the [`ChartEdit`]s applied alongside
/// the new layer's index in [`shelf_layers`].
///
/// The initial mark is chosen from `table_profiles` and the plot:
/// - a `geo` mark when `table_profiles` carries a `GEOMETRY` column (setting
///   `geometry:` when that column is not named `geom`);
/// - a `dot` mark bound to `table_profiles`'s coordinate pair when the plot
///   carries a `projectionType` and `table_profiles` has one;
/// - a `dot` mark at the primary layer's `x` and `y` when `table_profiles` has
///   the columns both are drawn from (ignoring case), a summary of a number
///   included: over bars of each weather's average wind it starts on the same
///   averages;
/// - otherwise an unbound `dot` mark ready for the shelf's column pickers.
///
/// Over a table the plot draws already, the mark reads through the selection the
/// last mark on that table does (`filterBy:`), keeps the rows its `filter:`
/// keeps, and is split into the same small charts (`fx`, `fy`), so both draw the
/// same rows.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when `plot` names no plot. `spec` is left as it was.
pub fn add_layer(
    spec: &mut Spec,
    plot: &ComponentPath,
    table_name: &str,
    table_profiles: &[ColumnProfile],
) -> Result<(Vec<ChartEdit>, usize), ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let mark_ordinal = marks_of(target).len();
    let resolved = declared_table(table_name, &spec.params);
    let beside = marks_of(target).into_iter().rev().find(|m| {
        !is_backdrop(m)
            && mark_source_table(m)
                .is_some_and(|t| declared_table(t, &spec.params).eq_ignore_ascii_case(resolved))
    });
    let (filter_by, filter) = match beside.and_then(|m| m.data.as_ref()) {
        Some(MarkData::From {
            filter_by, extras, ..
        }) => (filter_by.clone(), extras.get("filter").cloned()),
        _ => (None, None),
    };
    let mut mark = Mark {
        kind: MarkKind::Dot,
        status: MarkKind::Dot.status(),
        data: Some(MarkData::From {
            source: table_name.to_string(),
            filter_by,
            extras: filter
                .map(|f| ("filter".to_string(), f))
                .into_iter()
                .collect(),
        }),
        options: Default::default(),
    };
    let geom_col = table_profiles
        .iter()
        .find(|c| type_base(&c.type_name) == "GEOMETRY")
        .map(|c| c.name.as_str());

    if let Some(geom) = geom_col {
        if geom != brightfield_spec::layout::DEFAULT_GEOMETRY_COLUMN {
            mark.options.insert(
                "geometry".to_string(),
                ValueOrParamRef::Value(SpecValue::String(geom.to_string())),
            );
        }
        mark.kind = MarkKind::Geo;
        mark.status = MarkKind::Geo.status();
    } else {
        let projected = target.attributes.contains_key(PROJECTION_KEY);
        if projected {
            let expanded = ColumnProfile::expand_struct_fields(table_profiles);
            if let Some((lon_i, lat_i, _)) = coordinate_pair(&expanded) {
                mark.options.insert(
                    "x".to_string(),
                    ValueOrParamRef::Value(channel_value_for(&expanded[lon_i].name, &expanded)),
                );
                mark.options.insert(
                    "y".to_string(),
                    ValueOrParamRef::Value(channel_value_for(&expanded[lat_i].name, &expanded)),
                );
            }
        } else if let Some(primary) = primary_mark(target) {
            summary::start_on(&mut mark, primary, table_profiles);
        }
    }
    for key in ["fx", "fy"] {
        if let Some(split) = beside.and_then(|m| m.options.get(key)) {
            mark.options.insert(key.to_string(), split.clone());
        }
    }
    let edit = ChartEdit::InsertMark {
        plot: plot.clone(),
        mark_ordinal,
        mark: Box::new(mark),
    };
    let mut edited = spec.clone();
    edit::apply_for_fresh_load(&mut edited, &edit).map_err(ShelfRefusal::Edit)?;
    let new_index = plot_at_path(&edited, &plot.0)
        .and_then(|p| {
            shelf_layers(p)
                .iter()
                .position(|layer| layer.mark_ordinals.contains(&mark_ordinal))
        })
        .ok_or(ShelfRefusal::Edit(RefuseReason::NoSuchMark))?;
    *spec = edited;
    Ok((vec![edit], new_index))
}

/// **Remove the editable layer at `layer_index` from the plot at `plot`**,
/// editing `spec` in place, and returning the [`ChartEdit::RemoveMark`] edits
/// applied in reverse ordinal order.
///
/// Refuses with [`RefuseReason::WouldEmptyPlot`] when removing the layer would
/// leave the plot with no editable layer.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when `plot` names no plot, `layer_index` is out of
/// bounds, or removing the layer would empty the plot. `spec` is left as it was.
pub fn remove_layer(
    spec: &mut Spec,
    plot: &ComponentPath,
    layer_index: usize,
) -> Result<Vec<ChartEdit>, ShelfRefusal> {
    let target =
        plot_at_path(spec, &plot.0).ok_or(ShelfRefusal::Edit(RefuseReason::PlotNotFound))?;
    let layers = shelf_layers(target);
    if layers.len() <= 1 {
        return Err(ShelfRefusal::Edit(RefuseReason::WouldEmptyPlot));
    }
    let layer = layers
        .get(layer_index)
        .ok_or(ShelfRefusal::Edit(RefuseReason::NoSuchMark))?;
    let mut ordinals = layer.mark_ordinals.clone();
    ordinals.sort_unstable();
    let edits: Vec<ChartEdit> = ordinals
        .into_iter()
        .rev()
        .map(|mark_ordinal| ChartEdit::RemoveMark {
            plot: plot.clone(),
            mark_ordinal,
        })
        .collect();
    let mut edited = spec.clone();
    for e in &edits {
        edit::apply_for_fresh_load(&mut edited, e).map_err(ShelfRefusal::Edit)?;
    }
    *spec = edited;
    Ok(edits)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColClass {
    Numeric,
    Timestamp,
    Date,
    Categorical,
    Geometry,
    Unsupported,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChannelState {
    Unset,
    Column(ColClass),
    Literal,
    Bin,
    Aggregate,
    Param,
    Other,
}

impl ChannelState {
    fn is_positionable(self) -> bool {
        matches!(
            self,
            Self::Column(
                ColClass::Numeric
                    | ColClass::Timestamp
                    | ColClass::Date
                    | ColClass::Categorical
                    | ColClass::Unknown
            ) | Self::Param
        )
    }

    fn is_bandable(self) -> bool {
        matches!(
            self,
            Self::Column(
                ColClass::Numeric | ColClass::Date | ColClass::Categorical | ColClass::Unknown
            )
        )
    }

    fn is_f64(self) -> bool {
        matches!(
            self,
            Self::Column(
                ColClass::Numeric | ColClass::Date | ColClass::Timestamp | ColClass::Unknown
            )
        )
    }

    fn is_f64_or_literal(self) -> bool {
        self.is_f64() || matches!(self, Self::Literal)
    }

    fn is_sql_numeric(self) -> bool {
        matches!(self, Self::Column(ColClass::Numeric | ColClass::Unknown))
    }
}

fn classify_column(name: &str, table: &[ColumnProfile]) -> ColClass {
    let Some(profile) = find_column(table, name) else {
        return ColClass::Unknown;
    };
    if is_binnable_type(&profile.type_name) {
        return ColClass::Numeric;
    }
    match type_base(&profile.type_name).as_str() {
        "DATE" => ColClass::Date,
        "DATETIME" | "TIMESTAMP" | "TIMESTAMPTZ" | "TIMESTAMP_S" | "TIMESTAMP_MS"
        | "TIMESTAMP_NS" => ColClass::Timestamp,
        "GEOMETRY" => ColClass::Geometry,
        "VARCHAR" | "CHAR" | "BPCHAR" | "TEXT" | "STRING" | "BOOLEAN" | "BOOL" | "ENUM"
        | "UUID" => ColClass::Categorical,
        _ => ColClass::Unsupported,
    }
}

fn channel_state(mark: &Mark, key: &str, table: &[ColumnProfile]) -> ChannelState {
    match mark.options.get(key) {
        None | Some(ValueOrParamRef::Value(SpecValue::Null)) => ChannelState::Unset,
        Some(ValueOrParamRef::Value(SpecValue::String(name))) => {
            ChannelState::Column(classify_column(name, table))
        }
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => {
            if let Some((path, _)) = computed.as_struct_field() {
                let name = path.join(".");
                if find_column(table, &name).is_some() {
                    ChannelState::Column(classify_column(&name, table))
                } else {
                    ChannelState::Other
                }
            } else if let Some((_, col)) = computed.as_simple_aggregate() {
                let is_unknown_struct = computed.as_aggregate_struct_field().is_some()
                    && col
                        .as_deref()
                        .is_some_and(|c| find_column(table, c).is_none());
                if is_unknown_struct {
                    ChannelState::Other
                } else {
                    ChannelState::Aggregate
                }
            } else {
                ChannelState::Other
            }
        }
        Some(ValueOrParamRef::Value(SpecValue::Integer(_) | SpecValue::Float(_))) => {
            ChannelState::Literal
        }
        Some(ValueOrParamRef::Value(SpecValue::Bin { .. })) => ChannelState::Bin,
        Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. })) => ChannelState::Aggregate,
        Some(ValueOrParamRef::Param(_)) => ChannelState::Param,
        Some(_) => ChannelState::Other,
    }
}

fn is_explicit_continuous_scale(plot: &PlotNode, key: &str) -> bool {
    matches!(
        plot.attributes.get(key),
        Some(SpecValue::String(s))
            if matches!(
                s.as_str(),
                "linear" | "log" | "symlog" | "sqrt" | "pow" | "time" | "utc"
            )
    )
}

/// Why `kind` cannot draw on `plot`'s `layer_index` layer as its channels,
/// column types and projection stand, or `None` when switching to `kind` draws
/// cleanly.
fn mark_reason_for_layer(
    kind: MarkKind,
    plot: &PlotNode,
    layer_index: usize,
    table: &[ColumnProfile],
) -> Option<String> {
    if kind.status() != ImplStatus::Implemented {
        return Some(UNIMPLEMENTED_MARK_REASON.to_string());
    }
    let marks = marks_of(plot);
    let layers = shelf_layers(plot);
    let Some(primary) = (if layers.len() <= 1 && layer_index == 0 {
        primary_mark(plot)
    } else {
        layers.get(layer_index).and_then(|layer| {
            let layer_marks: Vec<&Mark> = layer
                .mark_ordinals
                .iter()
                .filter_map(|&ord| marks.get(ord).copied())
                .collect();
            positioned_mark(&layer_marks).or_else(|| layer_marks.first().copied())
        })
    }) else {
        return Some("chart has no mark".to_string());
    };
    if kind == primary.kind {
        return None;
    }
    if DRAWN_FROM_A_FILE_ALONE.contains(&kind) {
        return Some(DRAWN_FROM_A_FILE_REASON.to_string());
    }
    if plot.attributes.contains_key(PROJECTION_KEY) && !kind.draws_through_a_projection() {
        return Some("cannot draw on a map projection".to_string());
    }
    let x = channel_state(primary, "x", table);
    let y = channel_state(primary, "y", table);

    if x == ChannelState::Bin {
        return (kind != MarkKind::RectY).then(|| "cannot draw a binned x axis".to_string());
    }
    if y == ChannelState::Bin {
        return (kind != MarkKind::RectX).then(|| "cannot draw a binned y axis".to_string());
    }
    for (axis, held, across) in [("y", y, x), ("x", x, y)] {
        if held == ChannelState::Aggregate {
            return summarised_reason(kind, plot, primary, axis, across);
        }
    }

    let has_data_from = matches!(primary.data, Some(MarkData::From { .. }));
    if !has_data_from && kind != MarkKind::Hexgrid {
        return Some("needs a table data source".to_string());
    }

    let non_backdrop = marks.iter().filter(|m| !is_backdrop(m)).count();
    let retyped = if layers.len() <= 1 && layer_index == 0 {
        marks
            .iter()
            .filter(|m| !is_backdrop(m) && m.kind == primary.kind)
            .count()
    } else {
        layers.get(layer_index).map_or(1, |l| {
            let matching = l
                .mark_ordinals
                .iter()
                .filter(|&&i| marks.get(i).is_some_and(|m| m.kind == l.kind))
                .count();
            matching.max(usize::from(!l.mark_ordinals.is_empty()))
        })
    };
    let has_sibling_data_mark = non_backdrop > retyped;
    let has_opt = |k: &str| {
        matches!(
            primary.options.get(k),
            Some(v) if !matches!(v, ValueOrParamRef::Value(SpecValue::Null))
        )
    };
    let x_cont = is_explicit_continuous_scale(plot, "xScale");
    let y_cont = is_explicit_continuous_scale(plot, "yScale");

    match kind {
        MarkKind::Dot | MarkKind::Line | MarkKind::LineX | MarkKind::LineY => {
            if !x.is_positionable() || !y.is_positionable() {
                return Some("needs x and y columns".to_string());
            }
            None
        }
        MarkKind::AreaY | MarkKind::AreaX => {
            if !x.is_positionable() || !y.is_positionable() {
                return Some("needs numeric x and y columns".to_string());
            }
            if !x.is_f64() || !y.is_f64() {
                return Some("needs numeric, date or timestamp x and y".to_string());
            }
            None
        }
        MarkKind::BarY => {
            if x_cont {
                return Some("x uses a continuous scale; barY needs a band x".to_string());
            }
            if !x.is_bandable() {
                return Some("needs a categorical, date or numeric x column".to_string());
            }
            if !y.is_f64() {
                return Some("needs a numeric y column".to_string());
            }
            None
        }
        MarkKind::BarX => {
            if y_cont {
                return Some("y uses a continuous scale; barX needs a band y".to_string());
            }
            if !y.is_bandable() {
                return Some("needs a categorical, date or numeric y column".to_string());
            }
            if !x.is_f64() {
                return Some("needs a numeric x column".to_string());
            }
            None
        }
        MarkKind::Cell => {
            if x_cont || y_cont {
                return Some("needs band scales on x and y".to_string());
            }
            if !x.is_bandable() || !y.is_bandable() {
                return Some("needs categorical, date or numeric x and y columns".to_string());
            }
            None
        }
        MarkKind::Rect => {
            if has_opt("x1") && has_opt("x2") && has_opt("y1") && has_opt("y2") {
                None
            } else {
                Some("needs x1, x2, y1 and y2 channels".to_string())
            }
        }
        MarkKind::RectY => {
            if has_opt("x1") && has_opt("x2") && (y.is_f64() || (has_opt("y1") && has_opt("y2"))) {
                None
            } else {
                Some("needs binned x or x1/x2 intervals".to_string())
            }
        }
        MarkKind::RectX => {
            if has_opt("y1") && has_opt("y2") && (x.is_f64() || (has_opt("x1") && has_opt("x2"))) {
                None
            } else {
                Some("needs binned y or y1/y2 intervals".to_string())
            }
        }
        MarkKind::RuleX => {
            if !x.is_f64_or_literal() {
                return Some("needs a numeric x column".to_string());
            }
            if !y.is_positionable() && !has_sibling_data_mark {
                return Some("needs a y axis to span".to_string());
            }
            None
        }
        MarkKind::RuleY => {
            if !y.is_f64_or_literal() {
                return Some("needs a numeric y column".to_string());
            }
            if !x.is_positionable() && !has_sibling_data_mark {
                return Some("needs an x axis to span".to_string());
            }
            None
        }
        MarkKind::Text => {
            if !x.is_positionable() || !y.is_positionable() {
                return Some("needs x and y columns".to_string());
            }
            if !has_opt(LABEL_KEY) && own::starting_label(primary, table).is_none() {
                return Some("needs a column it can print on x or y".to_string());
            }
            None
        }
        MarkKind::DensityY => {
            if !x.is_sql_numeric() {
                return Some("needs a numeric x column".to_string());
            }
            None
        }
        MarkKind::DensityX => {
            if !y.is_sql_numeric() {
                return Some("needs a numeric y column".to_string());
            }
            None
        }
        MarkKind::Density
        | MarkKind::Heatmap
        | MarkKind::Contour
        | MarkKind::Raster
        | MarkKind::Hexbin
        | MarkKind::RegressionY
        | MarkKind::RegressionX => {
            if !x.is_sql_numeric() || !y.is_sql_numeric() {
                return Some("needs numeric x and y columns".to_string());
            }
            None
        }
        MarkKind::Hexgrid => {
            if has_sibling_data_mark {
                None
            } else {
                Some("needs a data mark for x and y scales".to_string())
            }
        }
        MarkKind::Geo => {
            let geom_col = brightfield_spec::layout::resolve_geometry_column(primary);
            let has_geom = table
                .iter()
                .any(|c| c.name == geom_col && type_base(&c.type_name) == "GEOMETRY")
                || (table.is_empty() && has_opt("geometry"));
            if has_geom {
                None
            } else {
                Some(format!(
                    "needs a geometry column named {geom_col} or a geometry channel"
                ))
            }
        }
        _ => Some(UNIMPLEMENTED_MARK_REASON.to_string()),
    }
}

/// Why `kind` cannot draw `primary`'s summary on `axis`, with `across` the state
/// of the other axis, or `None` when it can.
fn summarised_reason(
    kind: MarkKind,
    plot: &PlotNode,
    primary: &Mark,
    axis: &str,
    across: ChannelState,
) -> Option<String> {
    let retyped = own::retyped(primary, kind);
    if !brightfield_spec::analysis::mark_could_summarise(&retyped, axis) {
        let names_a_column = summary::column_drawn(primary, axis).is_some();
        return Some(if names_a_column {
            format!("cannot draw a summary on {axis}; set it to none first")
        } else {
            format!("cannot draw a count on {axis}")
        });
    }
    let (across_key, across_scale) = if axis == "y" {
        ("x", "xScale")
    } else {
        ("y", "yScale")
    };
    let wire = kind.wire_name();
    match kind {
        MarkKind::BarX | MarkKind::BarY => {
            if is_explicit_continuous_scale(plot, across_scale) {
                return Some(format!(
                    "{across_key} uses a continuous scale; {wire} needs a band {across_key}"
                ));
            }
            (!across.is_bandable())
                .then(|| format!("needs a categorical, date or numeric {across_key} column"))
        }
        MarkKind::AreaX | MarkKind::AreaY => (!across.is_f64())
            .then(|| format!("needs a numeric, date or timestamp {across_key} column")),
        _ => (!across.is_positionable()).then(|| format!("needs an {across_key} column")),
    }
}

/// Whether the mark's data reads through a selection: the highlighted layer of
/// a ghost-and-subset plot, whose `data:` carries a `filterBy:`.
pub(crate) fn reads_selection(mark: &Mark) -> bool {
    matches!(
        mark.data,
        Some(MarkData::From {
            filter_by: Some(_),
            ..
        })
    )
}

/// Look up `name` in `table`, checking both top-level columns and profiled
/// `STRUCT` leaf fields.
pub(crate) fn find_column<'a>(table: &'a [ColumnProfile], name: &str) -> Option<&'a ColumnProfile> {
    table.iter().find(|c| c.name == name).or_else(|| {
        table
            .iter()
            .flat_map(|c| c.struct_fields.iter())
            .find(|c| c.name == name)
    })
}

/// The Mosaic [`SpecValue`] that binds `column` onto a channel: a plain string
/// for a top-level column, or `{ sql: '"struct"."field"', label: "struct.field" }`
/// for a profiled struct leaf field.
pub(crate) fn channel_value_for(column: &str, table: &[ColumnProfile]) -> SpecValue {
    match find_column(table, column) {
        Some(profile) if !profile.struct_path.is_empty() => SpecValue::Transform(Box::new(
            ComputedChannel::struct_field(&profile.struct_path, &profile.name),
        )),
        _ => SpecValue::String(column.to_string()),
    }
}

/// The Mosaic [`SpecValue`] that summarises `column` with `func`: a lifted
/// `SpecValue::Aggregate` for a top-level column, or a nested
/// `{ avg: { sql: '"struct"."field"', label: "struct.field" } }` transform for
/// a struct leaf field.
pub(crate) fn aggregate_value_for(
    func: AggregateFunc,
    column: &str,
    table: &[ColumnProfile],
) -> SpecValue {
    match find_column(table, column) {
        Some(profile) if !profile.struct_path.is_empty() => SpecValue::Transform(Box::new(
            ComputedChannel::aggregate_struct_field(func, &profile.struct_path, &profile.name),
        )),
        _ => SpecValue::Aggregate {
            func,
            column: Some(column.to_string()),
        },
    }
}

/// The [`ChartEdit`] that binds `column` onto `channel` of `mark_ordinal`.
pub(crate) fn channel_edit(
    plot: &ComponentPath,
    mark_ordinal: usize,
    channel: &str,
    column: &str,
    table: &[ColumnProfile],
) -> ChartEdit {
    match channel_value_for(column, table) {
        SpecValue::String(column) => ChartEdit::SetChannel {
            plot: plot.clone(),
            mark_ordinal,
            channel: channel.to_string(),
            column,
        },
        value => ChartEdit::SetMarkOption {
            plot: plot.clone(),
            mark_ordinal,
            key: channel.to_string(),
            value,
        },
    }
}

/// The column a mark binds `channel` to, when it binds it to a plain column
/// name rather than to an aggregate, a transform or a param.
#[cfg(test)]
fn column_of<'a>(mark: &'a Mark, channel: &str) -> Option<&'a str> {
    match mark.options.get(channel) {
        Some(ValueOrParamRef::Value(SpecValue::String(name))) => Some(name.as_str()),
        _ => None,
    }
}

/// The column or struct field identity (`path.join(".")`) a mark binds
/// `channel` to: a plain `SpecValue::String` or a `{ sql: '"struct"."field"', ... }`
/// struct access. Uses the parsed path rather than the display `label:`.
pub(crate) fn column_name_of(mark: &Mark, channel: &str) -> Option<String> {
    match mark.options.get(channel) {
        Some(ValueOrParamRef::Value(SpecValue::String(name))) => Some(name.clone()),
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => {
            computed.as_struct_field().map(|(path, _)| path.join("."))
        }
        _ => None,
    }
}

/// Whether `mark` is the countries a map draws behind its points
/// ([`crate::chart_kinds::backdrop_layer`]): a `geo` layer over
/// [`crate::boundaries::COUNTRIES`] filled in a literal colour, or not filled.
/// One whose fill reads a column, an aggregate or a `$param` is a map of its
/// own and stays.
fn is_backdrop(mark: &Mark) -> bool {
    crate::pipeline::is_countries_backdrop(mark)
}

/// The edits that take the countries out from behind a plot that stops being a
/// map, or put them back, first, on one that becomes a map again, in the
/// `spec` the edits before them have made.
///
/// They come back where the spec declares the countries as a source (which
/// generated point-map dashboards do from the Protocol's copy or the bundled
/// offline fallback), and with Antarctica as the generator chose it, from the
/// latitude column's minimum.
fn backdrop_edits(
    spec: &Spec,
    plot: &ComponentPath,
    was_map: bool,
    is_map: bool,
    table: &[ColumnProfile],
    lat: &str,
) -> Vec<ChartEdit> {
    let Some(target) = plot_at_path(spec, &plot.0) else {
        return Vec::new();
    };
    let backdrops: Vec<usize> = marks_of(target)
        .iter()
        .enumerate()
        .filter(|(_, m)| is_backdrop(m))
        .map(|(i, _)| i)
        .collect();
    match (was_map, is_map) {
        // Last first, so each ordinal still names its mark when its turn comes.
        (true, false) => backdrops
            .into_iter()
            .rev()
            .map(|mark_ordinal| ChartEdit::RemoveMark {
                plot: plot.clone(),
                mark_ordinal,
            })
            .collect(),
        (false, true)
            if backdrops.is_empty() && spec.data.contains_key(crate::boundaries::COUNTRIES) =>
        {
            let below_60s =
                find_column(table, lat).is_some_and(crate::dashboard::reaches_below_60s);
            backdrop_mark(below_60s)
                .map(|mark| ChartEdit::InsertMark {
                    plot: plot.clone(),
                    mark_ordinal: 0,
                    mark: Box::new(mark),
                })
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The countries layer [`crate::chart_kinds::backdrop_layer`] writes, as the
/// parser reads it.
fn backdrop_mark(below_60s: bool) -> Option<Mark> {
    let text = format!(
        "plot:\n{}",
        crate::chart_kinds::backdrop_layer(2, below_60s)
    );
    let parsed = brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml).ok()?;
    match parsed.spec.root? {
        Component::Plot(p) => p.items.into_iter().find_map(|c| match c {
            Component::Mark(m) => Some(m),
            _ => None,
        }),
        _ => None,
    }
}

/// Like [`backdrop_edits`], scoped to the leading automatic countries backdrop
/// at ordinal 0 so an explicitly appended `countries` layer on a multi-layer
/// plot stays intact.
fn leading_backdrop_edits(
    spec: &Spec,
    plot: &ComponentPath,
    was_map: bool,
    is_map: bool,
    table: &[ColumnProfile],
    lat: &str,
) -> Vec<ChartEdit> {
    let Some(target) = plot_at_path(spec, &plot.0) else {
        return Vec::new();
    };
    let marks = marks_of(target);
    let has_leading_backdrop = marks.len() > 1 && marks.first().is_some_and(|m| is_backdrop(m));
    match (was_map, is_map) {
        (true, false) if has_leading_backdrop => vec![ChartEdit::RemoveMark {
            plot: plot.clone(),
            mark_ordinal: 0,
        }],
        (false, true)
            if !has_leading_backdrop && spec.data.contains_key(crate::boundaries::COUNTRIES) =>
        {
            let below_60s =
                find_column(table, lat).is_some_and(crate::dashboard::reaches_below_60s);
            backdrop_mark(below_60s)
                .map(|mark| ChartEdit::InsertMark {
                    plot: plot.clone(),
                    mark_ordinal: 0,
                    mark: Box::new(mark),
                })
                .into_iter()
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The two columns, longitude first, that make the plot a map while the marks
/// in `mark_ordinals` hold them: the table's coordinate pair, or, in a table
/// without one, the two columns a plot that carries the generator's projection
/// already draws. The second is a map saved over columns no label or name calls
/// coordinates, and a column put on either of its axes takes it off the map:
/// `a_saved_map_over_ordinary_measures_becomes_a_dot_plot_when_an_axis_moves`.
fn map_pair(
    plot: &PlotNode,
    mark_ordinals: &[usize],
    table: &[ColumnProfile],
) -> Option<(String, String)> {
    let expanded = ColumnProfile::expand_struct_fields(table);
    if let Some((lon, lat, _)) = coordinate_pair(&expanded) {
        return Some((expanded[lon].name.clone(), expanded[lat].name.clone()));
    }
    let projected = matches!(
        plot.attributes.get(PROJECTION_KEY),
        Some(SpecValue::String(text)) if text == POINT_MAP_PROJECTION
    );
    if !projected {
        return None;
    }
    let marks = marks_of(plot);
    let (x, y) = mark_ordinals.iter().find_map(|&i| {
        let mark = marks.get(i)?;
        Some((column_name_of(mark, "x")?, column_name_of(mark, "y")?))
    })?;
    let held = |name: &str| find_column(table, name).is_some();
    (held(&x) && held(&y)).then_some((x, y))
}

/// Whether the marks in `mark_ordinals` draw the coordinate pair (`lon`, `lat`).
fn holds_pair_in_layer(plot: &PlotNode, mark_ordinals: &[usize], lon: &str, lat: &str) -> bool {
    let marks = marks_of(plot);
    let positional: Vec<&Mark> = mark_ordinals
        .iter()
        .filter_map(|&ord| marks.get(ord).copied())
        .filter(|m| m.options.contains_key("x") || m.options.contains_key("y"))
        .collect();
    !positional.is_empty()
        && positional.iter().all(|m| {
            column_name_of(m, "x").as_deref() == Some(lon)
                && column_name_of(m, "y").as_deref() == Some(lat)
        })
}

/// Whether the plot draws the coordinate pair: at least one of its marks binds
/// x or y, and each mark that binds either binds x to `lon` and y to `lat`.
/// `putting_longitude_back_on_x_gives_the_spec_the_generator_wrote` reads it
/// turning true, and the two tests that take the projection out read it
/// turning false.
fn holds_pair(plot: &PlotNode, lon: &str, lat: &str) -> bool {
    let positional: Vec<&Mark> = plot
        .items
        .iter()
        .filter_map(|c| match c {
            Component::Mark(m) if m.options.contains_key("x") || m.options.contains_key("y") => {
                Some(m)
            }
            _ => None,
        })
        .collect();
    !positional.is_empty()
        && positional.iter().all(|m| {
            column_name_of(m, "x").as_deref() == Some(lon)
                && column_name_of(m, "y").as_deref() == Some(lat)
        })
}

#[cfg(test)]
mod layer_tests {
    use super::*;
    use brightfield_spec::{parse_spec, Format};

    fn col(name: &str, type_name: &str) -> ColumnProfile {
        ColumnProfile {
            name: name.to_string(),
            type_name: type_name.to_string(),
            non_null: 10,
            nulls: 0,
            distinct: 10,
            distinct_approximate: false,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            top_values: Vec::new(),
            example: None,
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    #[test]
    fn add_layer_picks_geo_for_geometry_tables_and_dot_otherwise() {
        let mut spec = parse_spec(
            "plot:\n  - mark: dot\n    data: { from: stores }\n    x: month\n    y: revenue\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let plot = ComponentPath("root".to_string());

        let geo_cols = [col("state", "VARCHAR"), col("outline", "GEOMETRY")];
        let (edits, idx) = add_layer(&mut spec, &plot, "states", &geo_cols).expect("add geo layer");
        assert_eq!(edits.len(), 1);
        assert_eq!(idx, 1);

        let p = plot_at_path(&spec, "root").expect("plot");
        let layers = shelf_layers(p);
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[1].table.as_deref(), Some("states"));
        assert_eq!(layers[1].kind, MarkKind::Geo);
        let geo_mark = marks_of(p)[1];
        assert_eq!(column_of(geo_mark, "geometry"), Some("outline"));

        let target_cols = [col("period", "INTEGER"), col("goal", "DOUBLE")];
        let (_, idx2) =
            add_layer(&mut spec, &plot, "targets", &target_cols).expect("add dot layer");
        assert_eq!(idx2, 2);
        let p = plot_at_path(&spec, "root").expect("plot");
        let layers = shelf_layers(p);
        assert_eq!(layers.len(), 3);
        assert_eq!(layers[2].table.as_deref(), Some("targets"));
        assert_eq!(layers[2].kind, MarkKind::Dot);
        assert_eq!(column_of(marks_of(p)[2], "x"), None);
    }

    /// Choosing a column replaces the calculation in its own cell and leaves the
    /// one on the other axis as it was written.
    #[test]
    fn a_column_put_on_one_axis_leaves_the_others_calculation() {
        let mut spec = parse_spec(
            "plot:\n  - mark: dot\n    data: { from: stores }\n    x: { sql: revenue / 2 }\n    \
             y: { sql: revenue * $k, label: Scaled }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let before = plot_at_path(&spec, "root").expect("plot").clone();
        let plot = ComponentPath("root".to_string());
        let table = [col("revenue", "DOUBLE"), col("cost", "DOUBLE")];
        put_column(&mut spec, &plot, PlotAxis::X, "cost", &table).expect("the column goes on x");
        let after = plot_at_path(&spec, "root").expect("plot");
        assert_eq!(column_of(marks_of(after)[0], "x"), Some("cost"));
        assert!(marks_of(&before)[0].options.contains_key("y"));
        assert_eq!(
            marks_of(after)[0].options.get("y"),
            marks_of(&before)[0].options.get("y")
        );
    }

    #[test]
    fn per_layer_edits_leave_sibling_table_layers_untouched() {
        let mut spec = parse_spec(
            "plot:\n  - mark: dot\n    data: { from: stores }\n    x: month\n    y: revenue\n  - mark: dot\n    data: { from: targets }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let plot = ComponentPath("root".to_string());
        let targets = [
            col("period", "INTEGER"),
            col("goal", "DOUBLE"),
            col("tier", "VARCHAR"),
        ];

        put_column_layer(
            &mut spec,
            &plot,
            1,
            PlotAxis::X,
            "period",
            &targets,
            &RuleWritten::default(),
        )
        .expect("set x on layer 1");
        put_column_layer(
            &mut spec,
            &plot,
            1,
            PlotAxis::Y,
            "goal",
            &targets,
            &RuleWritten::default(),
        )
        .expect("set y on layer 1");
        put_colour_layer(&mut spec, &plot, 1, "tier", &targets).expect("set fill on layer 1");
        put_mark_layer(&mut spec, &plot, 1, MarkKind::LineY, &targets).expect("retype layer 1");

        let p = plot_at_path(&spec, "root").expect("plot");
        let marks = marks_of(p);
        assert_eq!(marks[0].kind, MarkKind::Dot);
        assert_eq!(column_of(marks[0], "x"), Some("month"));
        assert_eq!(column_of(marks[0], "y"), Some("revenue"));
        assert_eq!(column_of(marks[0], "fill"), None);

        assert_eq!(marks[1].kind, MarkKind::LineY);
        assert_eq!(column_of(marks[1], "x"), Some("period"));
        assert_eq!(column_of(marks[1], "y"), Some("goal"));
        assert_eq!(column_of(marks[1], "fill"), Some("tier"));

        remove_layer(&mut spec, &plot, 1).expect("remove layer 1");
        let p = plot_at_path(&spec, "root").expect("plot");
        assert_eq!(shelf_layers(p).len(), 1);
        assert_eq!(
            remove_layer(&mut spec, &plot, 0).expect_err("cannot remove last layer"),
            ShelfRefusal::Edit(RefuseReason::WouldEmptyPlot)
        );
    }

    #[test]
    fn shelf_layers_collapses_ghost_and_highlighted_pair_and_skips_backdrop() {
        let spec = parse_spec(
            "plot:\n  - mark: geo\n    data: { from: countries }\n    fill: '#7f7a7530'\n  - mark: dot\n    data: { from: stores }\n    x: lon\n    y: lat\n  - mark: dot\n    data: { from: stores, filterBy: $sel }\n    x: lon\n    y: lat\n  - mark: dot\n    data: { from: warehouses }\n    x: wlon\n    y: wlat\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let p = plot_at_path(&spec, "root").expect("plot");
        let layers = shelf_layers(p);
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].mark_ordinals, vec![1, 2]);
        assert_eq!(layers[0].table.as_deref(), Some("stores"));
        assert_eq!(layers[1].mark_ordinals, vec![3]);
        assert_eq!(layers[1].table.as_deref(), Some("warehouses"));
    }

    #[test]
    fn two_marks_over_one_table_are_two_layers_edited_apart() {
        let mut spec = parse_spec(
            "plot:\n  - mark: lineY\n    data: { from: sales }\n    x: month\n    y: revenue\n  - mark: dot\n    data: { from: sales }\n    x: month\n    y: revenue\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let plot = ComponentPath("root".to_string());
        let p = plot_at_path(&spec, "root").expect("plot");
        let layers = shelf_layers(p);
        assert_eq!(layers.len(), 2, "though both draw the same columns");
        assert_eq!(layers[0].mark_ordinals, vec![0]);
        assert_eq!(layers[1].mark_ordinals, vec![1]);

        let sales_cols = [
            col("month", "INTEGER"),
            col("week", "INTEGER"),
            col("revenue", "DOUBLE"),
        ];
        put_column_layer(
            &mut spec,
            &plot,
            1,
            PlotAxis::X,
            "week",
            &sales_cols,
            &RuleWritten::default(),
        )
        .expect("rebind x on the dots");
        let p = plot_at_path(&spec, "root").expect("plot");
        let marks = marks_of(p);
        assert_eq!(column_of(marks[0], "x"), Some("month"));
        assert_eq!(column_of(marks[1], "x"), Some("week"));
    }

    /// The layer a plot's own table gives, as the mark's options and data are
    /// written, and the layers the plot has then.
    fn own_table_layer(plot_text: &str) -> (Mark, Vec<Vec<usize>>) {
        let mut spec = parse_spec(plot_text, Format::Yaml).expect("parses").spec;
        let plot = ComponentPath("root".to_string());
        let days = [
            col("weather", "VARCHAR"),
            col("month", "VARCHAR"),
            col("wind", "DOUBLE"),
        ];
        let (edits, _) = add_layer(&mut spec, &plot, "days", &days).expect("add");
        let ChartEdit::InsertMark { mark, .. } = &edits[0] else {
            panic!("{edits:?}");
        };
        let target = plot_at_path(&spec, "root").expect("plot");
        let layers = shelf_layers(target)
            .into_iter()
            .map(|l| l.mark_ordinals)
            .collect();
        ((**mark).clone(), layers)
    }

    #[test]
    fn a_layer_starts_on_the_summary_the_first_layer_draws() {
        for (x, y) in [
            ("weather", "{ avg: wind }"),
            ("weather", "{ count: }"),
            ("{ sum: wind }", "weather"),
        ] {
            let bars = format!("barY\n    data: {{ from: days }}\n    x: {x}\n    y: {y}\n");
            let bars = if x.starts_with('{') {
                bars.replacen("barY", "barX", 1)
            } else {
                bars
            };
            let text = format!("plot:\n  - mark: {bars}");
            let first = parse_spec(&text, Format::Yaml).expect("parses").spec;
            let first = marks_of(plot_at_path(&first, "root").expect("plot"))[0].clone();
            let (mark, layers) = own_table_layer(&text);
            assert_eq!(mark.options, first.options, "{x} by {y}");
            assert_eq!(layers, [vec![0], vec![1]]);
        }
        // A histogram's bins are neither a column nor a summary to start on.
        let (mark, _) = own_table_layer(
            "plot:\n  - mark: rectY\n    data: { from: days }\n    x: { bin: wind }\n    y: { count: }\n",
        );
        assert!(mark.options.is_empty(), "{:?}", mark.options);
    }

    #[test]
    fn a_summary_does_not_start_a_layer_over_a_table_whose_column_holds_names() {
        let mut spec = parse_spec(
            "plot:\n  - mark: barY\n    data: { from: days }\n    x: weather\n    y: { avg: wind }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let plot = ComponentPath("root".to_string());
        let words = [col("weather", "VARCHAR"), col("wind", "VARCHAR")];
        add_layer(&mut spec, &plot, "words", &words).expect("add");
        let marks = marks_of(plot_at_path(&spec, "root").expect("plot"));
        assert!(marks[1].options.is_empty(), "{:?}", marks[1].options);
    }

    #[test]
    fn a_layer_over_highlighted_bars_follows_their_selection_and_stays_its_own() {
        let (mark, layers) = own_table_layer(
            "params:\n  sel: { select: crossfilter }\nplot:\n  - mark: barY\n    data: { from: days }\n    x: weather\n    y: { avg: wind }\n    fx: month\n    fill: '#b7b3ae'\n  - mark: barY\n    data: { from: days, filterBy: $sel }\n    x: weather\n    y: { avg: wind }\n    fx: month\n",
        );
        assert!(reads_selection(&mark), "a brush narrows the bars alone");
        assert_eq!(column_of(&mark, "fx"), Some("month"));
        assert_eq!(layers, [vec![0, 1], vec![2]]);
    }

    /// A `filter:` is part of which rows a mark draws, so a layer over the same
    /// table takes it, with its param, and Save writes it. That holds when the
    /// existing mark reads the table through a parameter (`from: $data`) as
    /// well as by name, keeping `filterBy:`, `fx` and `fy` alongside `filter:`.
    /// A table new to the plot has other columns, and starts unfiltered.
    #[test]
    fn a_layer_over_a_filtered_table_keeps_the_filter_and_another_table_does_not() {
        let data_of = |spec: &Spec, at: usize| {
            marks_of(plot_at_path(spec, "root").expect("plot"))[at]
                .data
                .clone()
        };
        let plot = ComponentPath("root".to_string());
        let columns = [
            col("weather", "VARCHAR"),
            col("month", "VARCHAR"),
            col("season", "VARCHAR"),
            col("wind", "DOUBLE"),
        ];
        for filter in ["wind > $threshold", "wind > 3"] {
            let text = format!(
                "params:\n  threshold: 3\nplot:\n  - mark: barY\n    data: {{ from: days, filter: \"{filter}\" }}\n    x: weather\n    y: {{ avg: wind }}\n"
            );
            let first = parse_spec(&text, Format::Yaml).expect("parses").spec;

            let mut same = first.clone();
            let (edits, _) = add_layer(&mut same, &plot, "days", &columns).expect("add");
            assert_eq!(data_of(&same, 1), data_of(&first, 0), "{filter}");

            let saved =
                brightfield_protocol::chart_text::write_chart_edit(&text, &edits[0]).expect("save");
            let reopened = parse_spec(&saved, Format::Yaml).expect("reads back").spec;
            assert_eq!(data_of(&reopened, 1), data_of(&first, 0), "{saved}");

            let mut other = first.clone();
            add_layer(&mut other, &plot, "targets", &columns).expect("add");
            let Some(MarkData::From { extras, .. }) = data_of(&other, 1) else {
                panic!("the layer reads a table");
            };
            assert!(extras.is_empty(), "{extras:?}");
        }

        // A mark whose `from:` names a parameter (`from: $data` with `$data: days`)
        // still matches `days`, keeping `filter`, `filterBy`, `fx` and `fy`.
        for filter in ["wind > $threshold", "wind > 3"] {
            let param_text = format!(
                "params:\n  data: days\n  threshold: 3\n  brush: {{ select: crossfilter }}\nplot:\n  - mark: barY\n    data: {{ from: $data, filter: \"{filter}\", filterBy: $brush }}\n    x: weather\n    y: {{ avg: wind }}\n    fx: month\n    fy: season\n"
            );
            let first = parse_spec(&param_text, Format::Yaml).expect("parses").spec;
            let Some(MarkData::From {
                filter_by: expected_filter_by,
                extras: expected_extras,
                ..
            }) = data_of(&first, 0)
            else {
                panic!("first mark reads a table");
            };
            assert!(expected_filter_by.is_some());
            assert!(expected_extras.contains_key("filter"));

            let mut same = first.clone();
            let (edits, _) = add_layer(&mut same, &plot, "days", &columns).expect("add");
            let same_mark = marks_of(plot_at_path(&same, "root").expect("plot"))[1].clone();
            let Some(MarkData::From {
                source,
                filter_by,
                extras,
            }) = same_mark.data.clone()
            else {
                panic!("the layer reads a table");
            };
            assert_eq!(source, "days", "{filter}");
            assert_eq!(filter_by, expected_filter_by, "{filter}");
            assert_eq!(extras, expected_extras, "{filter}");
            assert_eq!(column_of(&same_mark, "fx"), Some("month"), "{filter}");
            assert_eq!(column_of(&same_mark, "fy"), Some("season"), "{filter}");

            let saved = brightfield_protocol::chart_text::write_chart_edit(&param_text, &edits[0])
                .expect("save");
            let reopened = parse_spec(&saved, Format::Yaml).expect("reads back").spec;
            let reopened_mark = marks_of(plot_at_path(&reopened, "root").expect("plot"))[1];
            assert_eq!(reopened_mark.data, same_mark.data, "{saved}");
            assert_eq!(column_of(reopened_mark, "fx"), Some("month"));
            assert_eq!(column_of(reopened_mark, "fy"), Some("season"));

            let mut other = first.clone();
            add_layer(&mut other, &plot, "targets", &columns).expect("add");
            let other_mark = marks_of(plot_at_path(&other, "root").expect("plot"))[1];
            let Some(MarkData::From {
                filter_by, extras, ..
            }) = &other_mark.data
            else {
                panic!("the layer reads a table");
            };
            assert!(filter_by.is_none(), "{filter_by:?}");
            assert!(extras.is_empty(), "{extras:?}");
            assert_eq!(column_of(other_mark, "fx"), None);
            assert_eq!(column_of(other_mark, "fy"), None);
        }
    }

    #[test]
    fn adding_a_countries_layer_is_visible_and_removable() {
        let mut spec = parse_spec(
            "plot:\n  - mark: dot\n    data: { from: stores }\n    x: lon\n    y: lat\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let plot = ComponentPath("root".to_string());
        let countries_cols = [col("name", "VARCHAR"), col("geom", "GEOMETRY")];
        let (_, idx) =
            add_layer(&mut spec, &plot, "countries", &countries_cols).expect("add countries layer");
        assert_eq!(idx, 1);
        let p = plot_at_path(&spec, "root").expect("plot");
        let layers = shelf_layers(p);
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[1].table.as_deref(), Some("countries"));
        assert_eq!(layers[1].kind, MarkKind::Geo);

        remove_layer(&mut spec, &plot, 1).expect("remove countries layer");
        let p = plot_at_path(&spec, "root").expect("plot");
        assert_eq!(shelf_layers(p).len(), 1);
    }

    #[test]
    fn empty_plot_offers_no_available_marks() {
        let spec = parse_spec("plot: []\n", Format::Yaml).expect("parses").spec;
        let p = plot_at_path(&spec, "root").expect("plot");
        let marks = offer_marks_for_layer(p, 0, &[]);
        assert!(
            marks.iter().all(|m| !m.available()),
            "an empty plot must offer no available mark"
        );
        assert!(
            marks
                .iter()
                .any(|m| m.reason.as_deref() == Some("chart has no mark")),
            "expected 'chart has no mark' reason"
        );
    }

    #[test]
    fn moving_layer_zero_off_coordinates_removes_projection_and_backdrop_on_multilayer_map() {
        let mut spec = parse_spec(
            "data:\n  countries: { file: countries.parquet }\nplot:\n  - mark: geo\n    data: { from: countries }\n    stroke: '#ccc'\n  - mark: dot\n    data: { from: stores }\n    x: lon\n    y: lat\n  - mark: dot\n    data: { from: stores, filterBy: $brush }\n    x: lon\n    y: lat\n  - mark: dot\n    data: { from: warehouses }\n    x: w_lon\n    y: w_lat\nprojectionType: equirectangular\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let plot = ComponentPath("root".to_string());
        let stores_cols = [
            col("lon", "DOUBLE"),
            col("lat", "DOUBLE"),
            col("revenue", "DOUBLE"),
        ];

        put_column_layer(
            &mut spec,
            &plot,
            0,
            PlotAxis::X,
            "revenue",
            &stores_cols,
            &RuleWritten::default(),
        )
        .expect("move layer 0 off lon");
        let p = plot_at_path(&spec, "root").expect("plot");
        assert!(
            !p.attributes.contains_key(PROJECTION_KEY),
            "projectionType must be removed when layer 0 leaves coordinates"
        );
        let marks = marks_of(p);
        assert_eq!(marks.len(), 3, "leading countries backdrop removed");
        assert_eq!(column_of(marks[0], "x"), Some("revenue"));
        assert_eq!(column_of(marks[1], "x"), Some("revenue"));
        assert_eq!(column_of(marks[2], "x"), Some("w_lon"));

        // Putting `lon` back restores the projection and leading backdrop while
        // keeping the sibling `warehouses` layer untouched.
        put_column_layer(
            &mut spec,
            &plot,
            0,
            PlotAxis::X,
            "lon",
            &stores_cols,
            &RuleWritten::default(),
        )
        .expect("restore lon on layer 0");
        let p = plot_at_path(&spec, "root").expect("plot");
        assert!(
            p.attributes.contains_key(PROJECTION_KEY),
            "projectionType must return when layer 0 returns to coordinates"
        );
        let marks = marks_of(p);
        assert_eq!(marks.len(), 4, "leading countries backdrop restored");
        assert!(is_backdrop(marks[0]));
        assert_eq!(column_of(marks[3], "x"), Some("w_lon"));
    }

    /// A map saved over two columns that no label or name calls coordinates, as
    /// releases that paired columns by their range drew it. A column put on its
    /// x turns it into a dot plot, with and without a second table's layer on
    /// the plot, and putting the first column back does not make it a map again.
    #[test]
    fn a_saved_map_over_ordinary_measures_becomes_a_dot_plot_when_an_axis_moves() {
        let table = [
            col("duration_minutes", "DOUBLE"),
            col("viewer_rating", "DOUBLE"),
            col("attendance", "DOUBLE"),
        ];
        let sibling = "  - mark: dot\n    data: { from: venues }\n    x: v_lon\n    y: v_lat\n";
        for (others, sibling) in [(0, ""), (1, sibling)] {
            let mut spec = parse_spec(
                &format!(
                    "data:\n  countries: {{ file: countries.parquet }}\nplot:\n  - mark: geo\n    data: {{ from: countries }}\n    stroke: '#ccc'\n  - mark: dot\n    data: {{ from: events }}\n    x: duration_minutes\n    y: viewer_rating\n  - mark: dot\n    data: {{ from: events, filterBy: $brush }}\n    x: duration_minutes\n    y: viewer_rating\n{sibling}projectionType: equirectangular\n"
                ),
                Format::Yaml,
            )
            .expect("parses")
            .spec;
            let plot = ComponentPath("root".to_string());
            let mut put = |column: &str| {
                let edits = put_column_layer(
                    &mut spec,
                    &plot,
                    0,
                    PlotAxis::X,
                    column,
                    &table,
                    &RuleWritten::default(),
                )
                .expect("the column goes on x");
                let p = plot_at_path(&spec, "root").expect("plot");
                let marks = marks_of(p);
                (
                    edits.len(),
                    p.attributes.contains_key(PROJECTION_KEY),
                    marks.iter().filter(|m| is_backdrop(m)).count(),
                    marks.len(),
                )
            };

            let (edits, projected, backdrops, marks) = put("duration_minutes");
            assert_eq!(edits, 0, "the column already on x makes no edit");
            assert!(projected);
            assert_eq!((backdrops, marks), (1, 3 + others));

            for column in ["attendance", "duration_minutes"] {
                let (_, projected, backdrops, marks) = put(column);
                assert!(!projected, "{column} on x left the plot projected");
                assert_eq!(
                    (backdrops, marks),
                    (0, 2 + others),
                    "{column} on x left the countries behind the points"
                );
            }
        }
    }

    #[test]
    fn put_mark_layer_on_mixed_kind_layer_retypes_only_primary_kind() {
        let mut spec = parse_spec(
            "plot:\n  - mark: lineY\n    data: { from: sales }\n    x: month\n    y: revenue\n  - mark: dot\n    data: { from: sales, filterBy: $sel }\n    x: month\n    y: revenue\n  - mark: dot\n    data: { from: targets }\n    x: month\n    y: goal\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let plot = ComponentPath("root".to_string());

        put_mark_layer(&mut spec, &plot, 0, MarkKind::BarY, &[]).expect("retype layer 0 to barY");
        let p = plot_at_path(&spec, "root").expect("plot");
        let marks = marks_of(p);
        let kinds: Vec<MarkKind> = marks.iter().map(|m| m.kind).collect();
        assert_eq!(
            kinds,
            [MarkKind::LineY, MarkKind::BarY, MarkKind::Dot],
            "only the highlighted dots, which name the layer, are retyped"
        );
    }

    #[test]
    fn inline_helper_mark_beside_single_table_stays_one_layer() {
        let spec = parse_spec(
            "plot:\n  - mark: barY\n    data: { from: sales }\n    x: month\n    y: revenue\n  - mark: ruleY\n    data: [0]\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let p = plot_at_path(&spec, "root").expect("plot");
        let layers = shelf_layers(p);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].table.as_deref(), Some("sales"));
        assert_eq!(layers[0].mark_ordinals, vec![0]);
    }

    /// A ghost of the whole table in one mark with the selected rows over it in
    /// another is one layer, named by the mark on top, and a new mark retypes
    /// that one alone. Both the lone layer and one beside a second table hold it.
    #[test]
    fn a_ghost_in_another_mark_neither_names_the_layer_nor_is_retyped() {
        let plot = ComponentPath("root".to_string());
        let map = "params:\n  sel: { select: crossfilter }\nplot:\n  - mark: dot\n    data: { from: quakes }\n    x: lon\n    y: lat\n    fill: \"#b7b3ae\"\n  - mark: hexbin\n    data: { from: quakes, filterBy: $sel }\n    x: lon\n    y: lat\n    fill: { count: }\n";
        let second = "  - mark: line\n    data: { from: faults }\n    x: lon\n    y: lat\n";
        for source in [map.to_string(), format!("{map}{second}")] {
            let mut spec = parse_spec(&source, Format::Yaml).expect("parses").spec;
            let target = plot_at_path(&spec, "root").expect("plot");
            assert_eq!(shelf_layers(target)[0].kind, MarkKind::Hexbin);
            let channels =
                crate::shelf::ShelfChannels::of_plot_layer(target, 0).expect("the channels");
            assert_eq!(channels.mark, "hexbin");
            let offered = offer_marks_for_layer(target, 0, &[]);
            assert!(offered
                .iter()
                .any(|m| m.kind == MarkKind::Dot && m.available()));

            let edits = put_mark_layer(&mut spec, &plot, 0, MarkKind::Dot, &[]).expect("retype");
            assert_eq!(edits.len(), 1, "{edits:?}");
            assert_eq!(edits[0].mark_ordinal(), 1, "the ghost was retyped");

            put_mark_layer(&mut spec, &plot, 0, MarkKind::Hexbin, &[]).expect("retype back");
            let kinds: Vec<MarkKind> = marks_of(plot_at_path(&spec, "root").expect("plot"))
                .iter()
                .map(|m| m.kind)
                .collect();
            assert_eq!(
                kinds[..2],
                [MarkKind::Dot, MarkKind::Hexbin],
                "choosing the hexbin again puts the map back as it was"
            );
        }
    }
}

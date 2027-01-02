//! The curve a `densityX` or a `densityY` draws once its file says how it is
//! smoothed, measured, stacked or split: Mosaic's own, smoothed by a Gaussian
//! measured in pixels and as high as the rows it stands for.
//!
//! The curve is worked out as rows of its own and handed to the renderer of an
//! area, a line or a dot, so it stacks, colours and dashes as those do.

use std::sync::{Arc, Mutex};

use arrow::array::{ArrayRef, Float64Array, StringArray, UInt32Array, UInt64Array};
use arrow::compute::take_record_batch;
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use brightfield_spec::ast::SpecValue;
use brightfield_spec::layout::{
    Series, SortSpec, StackOrder, Symbol, SymbolOrColumn, CURVE_OPTION_KEYS, DENSITY_WORD,
};
use brightfield_spec::vocab::MarkKind;

use crate::channel::{Channel, ChannelMap};
use crate::scale::{merge_cell_extent, Scale, ScaleSet};

use super::area::{stacked_spans_extent, AreaAxis, AreaRenderer};
use super::density::{plain_curve_rows, DensityAxis};
use super::dot::{DotAxis, DotRenderer};
use super::grid_groups::{group_labels, most_curves, note_work, Division, Groups};
use super::grid_order::shown_groups;
use super::line::{LineAxis, LineRenderer};
use super::pixel_grid::number_colour;
use super::stack::RowSortKeys;
use super::{array_as_f64, column_as_f64, select_row_indices, MarkRenderer, DENSITY_COUNT_COL};

/// The column a curve's height is returned in.
pub(super) const HEIGHT: &str = "__bf_density";
/// The column that tells one curve from another, by its place among them.
const SERIES: &str = "__bf_curve";
/// The numbers of the group column a stack's `order` names, which the curves'
/// own copy of it holds as names.
const ORDER: &str = "__bf_curve_order";
/// The numbers of the group a `sort` names, whose own column holds its names.
const SORTED: &str = "__bf_curve_sort";

/// Mosaic's smoothing where the file writes none, in pixels.
const BANDWIDTH: f64 = 20.0;

/// How far a row is spread, in widths of the Gaussian.
const REACH: f64 = 4.0;

/// What a curve is measured against.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Measure {
    /// Rows for each unit of the axis.
    Rows,
    /// The share of the curve's own rows at each place.
    Share,
    /// The curve's own highest place.
    Peak,
}

/// Curves as rows, with the channels and the renderer that draw them.
pub(super) struct Curves {
    pub(super) rows: RecordBatch,
    pub(super) channels: ChannelMap,
    pub(super) renderer: Box<dyn MarkRenderer>,
    /// The scales with the colours of curves split by a number, which are drawn
    /// by name. `None` where the plot's own scales hold their colours.
    pub(super) scales: Option<ScaleSet>,
    /// The kind of mark the curves are drawn as.
    kind: MarkKind,
    /// Whether the curves stand on one another: an area does, and lines and dots
    /// are each drawn at their own height.
    stacks: bool,
    /// The height of the highest curve, hidden or not: the axis is made over them
    /// all where they do not stack, as Observable Plot makes it. It filters and
    /// picks before it stacks, so a stack's axis is that of what is left
    /// (`a_hidden_curve_sets_the_axis_unless_the_curves_stack`).
    top: f64,
}

/// The columns of `batch` that split it into curves: what the `fill`, the `stroke`
/// and the `z` name, and the `filter` that hides some of them.
fn groups<'a>(batch: &RecordBatch, channel_map: &'a ChannelMap, along: &str) -> Vec<&'a str> {
    let mut groups = Vec::new();
    for channel in [Channel::Fill, Channel::Stroke] {
        let named = channel_map.get(channel).filter(|column| {
            channel_map.colour(channel).is_none()
                && ![along, DENSITY_WORD, DENSITY_COUNT_COL].contains(column)
                && !groups.contains(column)
                && batch.schema().index_of(column).is_ok()
        });
        groups.extend(named);
    }
    if let Series::Column(name) = &channel_map.style().series {
        let known = groups.contains(&name.as_str()) || name == along;
        if !known && batch.schema().index_of(name).is_ok() {
            groups.push(name);
        }
    }
    if let Some(name) = channel_map.group_filter() {
        let known = groups.contains(&name) || name == along;
        if !known && batch.schema().index_of(name).is_ok() {
            groups.push(name);
        }
    }
    groups
}

/// The two channels of a density over `axis`: the one its values are on, and
/// the one its curve rises along.
fn channels(axis: DensityAxis) -> (Channel, Channel) {
    match axis {
        DensityAxis::X => (Channel::X, Channel::Y),
        DensityAxis::Y => (Channel::Y, Channel::X),
    }
}

/// Whether the mark is drawn as Mosaic's curve: it writes one of the options
/// that shape one, or it is split by a column.
pub(super) fn in_pixels(axis: DensityAxis, batch: &RecordBatch, channel_map: &ChannelMap) -> bool {
    let options = channel_map.specialist();
    let along = channel_map.get(channels(axis).0).unwrap_or_default();
    CURVE_OPTION_KEYS.iter().any(|key| options.wrote(key))
        || !groups(batch, channel_map, along).is_empty()
}

/// The value `scale` puts at pixel `at`, between `lo` and `hi`.
fn value_at(scale: &Scale, at: f64, mut lo: f64, mut hi: f64) -> f64 {
    let (from, to) = (scale.map_f64(lo), scale.map_f64(hi));
    if matches!(scale, Scale::Linear { .. } | Scale::Time { .. }) {
        return lo + (at - from) / (to - from) * (hi - lo);
    }
    let rises = to > from;
    for _ in 0..60 {
        let middle = f64::midpoint(lo, hi);
        if (scale.map_f64(middle) < at) == rises {
            lo = middle;
        } else {
            hi = middle;
        }
    }
    f64::midpoint(lo, hi)
}

/// The height of a curve at `at`: the weight of `points` near it, each spread by
/// a Gaussian of `sigma` pixels. `points` run from low pixels to high.
fn height(points: &[(f64, f64)], at: f64, sigma: f64) -> f64 {
    let reach = REACH * sigma;
    let from = points.partition_point(|(p, _)| *p < at - reach);
    let whole = sigma * std::f64::consts::TAU.sqrt();
    points[from..]
        .iter()
        .take_while(|(p, _)| *p <= at + reach)
        .map(|(p, weight)| weight * (-0.5 * ((p - at) / sigma).powi(2)).exp() / whole)
        .sum()
}

/// `order` by the column `by` instead, in the direction it had.
fn ordered_by(order: &StackOrder, by: &str) -> StackOrder {
    let by = StackOrder::Column(by.to_string());
    if order.unwrap_direction().1 {
        StackOrder::Descending(Box::new(by))
    } else {
        by
    }
}

/// How the curves over one axis are smoothed.
struct Smoothing<'a> {
    scale: &'a Scale,
    /// The ends of the axis, and the pixels they are at.
    ends: (f64, f64),
    at: (f64, f64),
    /// How many places a curve is worked out at, and the pixels between them.
    places: usize,
    step: f64,
    /// The spread of the Gaussian, in pixels.
    sigma: f64,
}

impl<'a> Smoothing<'a> {
    /// `None` where there is no axis to work a curve out on.
    #[allow(clippy::cast_precision_loss)]
    fn of(axis: DensityAxis, channel_map: &ChannelMap, scales: &'a ScaleSet) -> Option<Self> {
        let scale = scales.get(channels(axis).0)?;
        let (lo, hi) = (scale.domain_min()?, scale.domain_max()?);
        let (start, end) = (scale.map_f64(lo), scale.map_f64(hi));
        let run = (end - start).abs();
        if !(run.is_finite() && run > 0.0 && hi > lo) {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let places = channel_map.grid_bins()?.max(2) as usize;
        let step = run / (places - 1) as f64;
        // Rows come counted into cells as wide as a step, so a curve no wider than
        // one is those counts.
        let sigma = channel_map
            .specialist()
            .number("bandwidth")
            .unwrap_or(BANDWIDTH)
            .max(step / 2.0);
        Some(Self {
            scale,
            ends: (lo, hi),
            at: (start, end),
            places,
            step,
            sigma,
        })
    }

    /// How many curves are worked out from `points`, for the time they take. A
    /// place weighs each pixel near it that holds rows once, whatever the groups
    /// of those rows.
    fn most(&self, points: &[(usize, f64, f64)]) -> usize {
        let mut at: Vec<f64> = points.iter().map(|(_, at, _)| *at).collect();
        at.sort_by(f64::total_cmp);
        at.dedup();
        most_curves(self.places, densest(&at, 2.0 * REACH * self.sigma))
    }
}

/// The most of the places `at`, which run from low to high, that are within
/// `reach` of one another.
fn densest(at: &[f64], reach: f64) -> usize {
    let mut from = 0;
    (0..at.len())
        .map(|to| {
            while at[to] - at[from] > reach {
                from += 1;
            }
            to - from + 1
        })
        .max()
        .unwrap_or(0)
}

/// One curve before it is measured.
struct Worked {
    /// Its first row, whose group it is.
    row: usize,
    /// How many rows it stands for.
    held: f64,
    /// Its height at each place.
    heights: Vec<f64>,
}

/// The curves worked out as a plot's scales were fitted, kept for the drawing
/// and the readout. What they are measured against is not in them.
#[derive(Clone, Default)]
pub(super) struct HeldCurves(Arc<Mutex<Option<Held>>>);

struct Held {
    /// A column of the rows the curves are of, which tells them from any others.
    of: ArrayRef,
    /// All else that shapes them, as text.
    by: String,
    curves: Arc<Vec<Worked>>,
}

impl std::fmt::Debug for HeldCurves {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeldCurves")
    }
}

/// Each curve's first row, and the pixels that hold rows of it with how many
/// each holds, from low to high. Rows of several groups at one pixel are one
/// point of the curve those groups share.
fn gathered(
    points: Vec<(usize, f64, f64)>,
    labels: &[Vec<Option<String>>],
    most: usize,
) -> Vec<(usize, Vec<(f64, f64)>)> {
    let mut found: Vec<(usize, Vec<(f64, f64)>)> = Vec::new();
    let mut groups = Groups::new(labels, most);
    for (row, place, count) in points {
        let at = groups.place(row);
        if at == found.len() {
            found.push((row, Vec::new()));
        }
        found[at].1.push((place, count));
    }
    for (_, points) in &mut found {
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        points.dedup_by(|next, kept| {
            let same = next.0 == kept.0;
            if same {
                kept.1 += next.1;
            }
            same
        });
    }
    found
}

/// The curves of `batch`, one for each group of `split`, or those kept from the
/// last time they were asked for. `None` where no row is on the axis.
fn worked_out(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    column: &str,
    split: &[&str],
    labels: &[Vec<Option<String>>],
    over: &Smoothing<'_>,
) -> Option<Arc<Vec<Worked>>> {
    let of = batch.column_by_name(DENSITY_COUNT_COL)?;
    let (start, end) = over.at;
    // Two axes with the same ends are told apart by where their middle is.
    let middle = over.scale.map_f64(f64::midpoint(over.ends.0, over.ends.1));
    let shape = (over.ends, over.at, middle, over.places, over.sigma);
    let by = format!("{column:?} {split:?} {shape:?}");
    let mut held = channel_map.specialist().held_curves().0.lock().ok()?;
    if let Some(held) = &*held {
        if Arc::ptr_eq(&held.of, of) && held.by == by {
            return Some(Arc::clone(&held.curves));
        }
    }
    note_work();
    let points = points(batch, column, over)?;
    let most = over.most(&points);
    let curves = gathered(points, labels, most)
        .into_iter()
        .map(|(row, points)| Worked {
            row,
            held: points.iter().map(|(_, count)| count).sum(),
            heights: (0..over.places)
                .map(|i| {
                    #[allow(clippy::cast_precision_loss)]
                    let at = start + (end - start) * i as f64 / (over.places - 1) as f64;
                    height(&points, at, over.sigma)
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    if curves.is_empty() {
        return None;
    }
    let curves = Arc::new(curves);
    *held = Some(Held {
        of: Arc::clone(of),
        by,
        curves: Arc::clone(&curves),
    });
    Some(curves)
}

/// The rows of `batch` that hold anything on the axis of `over`, each with the
/// pixel it is at and how many it stands for.
fn points(
    batch: &RecordBatch,
    column: &str,
    over: &Smoothing<'_>,
) -> Option<Vec<(usize, f64, f64)>> {
    let values = column_as_f64(batch, column)?;
    let counts = column_as_f64(batch, DENSITY_COUNT_COL)?;
    let held = values.into_iter().zip(counts).enumerate();
    Some(
        held.filter_map(|(row, (value, count))| {
            let (at, count) = (over.scale.map_f64(value?), count?);
            (at.is_finite() && count > 0.0).then_some((row, at, count))
        })
        .collect(),
    )
}

/// The rows that are split between the curves of `batch`, what each row is
/// called, and how many have a curve. `None` for a mark that is not
/// smoothed in pixels.
pub(super) fn split(
    axis: DensityAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Division> {
    if !in_pixels(axis, batch, channel_map) {
        return None;
    }
    let column = channel_map.get(channels(axis).0)?;
    let over = Smoothing::of(axis, channel_map, scales)?;
    let rows = points(batch, column, &over)?;
    let most = over.most(&rows);
    let labels = groups(batch, channel_map, column)
        .iter()
        .filter_map(|name| group_labels(batch, name))
        .collect();
    Some(Division {
        rows: rows.into_iter().map(|(row, ..)| row).collect(),
        labels,
        most,
    })
}

/// The curves of `batch` over the axis `scales` has. `None` where there is no
/// axis, or no row to draw on it.
///
/// A mark has no more curves than [`most_curves`] says, and the values past the
/// last share it. They are kept for the next that asks for the same ones.
#[allow(clippy::cast_precision_loss)]
pub(super) fn curves(
    axis: DensityAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Curves> {
    let (along, rises) = channels(axis);
    let column = channel_map.get(along)?;
    let over = Smoothing::of(axis, channel_map, scales)?;
    let (scale, places) = (over.scale, over.places);
    let ((lo, hi), (start, end)) = (over.ends, over.at);
    let run = (end - start).abs();
    let options = channel_map.specialist();
    let measure = match options.value("normalize") {
        Some(SpecValue::Bool(true)) => Measure::Share,
        Some(SpecValue::String(word)) if word == "sum" => Measure::Share,
        Some(SpecValue::String(word)) if word == "max" => Measure::Peak,
        _ => Measure::Rows,
    };

    let split = groups(batch, channel_map, column);
    let labels: Vec<_> = split
        .iter()
        .filter_map(|name| group_labels(batch, name))
        .collect();
    let found = worked_out(batch, channel_map, column, &split, &labels, &over)?;

    let (mut on, mut high, mut from, mut series) = (vec![], vec![], vec![], vec![]);
    for (curve, worked) in found.iter().enumerate() {
        let (held, heights) = (worked.held, &worked.heights);
        let unit = match measure {
            // A time is counted in milliseconds, as Mosaic counts it.
            Measure::Rows if matches!(scale, Scale::Time { .. }) => 1000.0 * run / (hi - lo),
            Measure::Rows => run / (hi - lo),
            Measure::Share => over.step / held,
            Measure::Peak => 1.0 / heights.iter().copied().fold(f64::MIN_POSITIVE, f64::max),
        };
        for (i, height) in heights.iter().enumerate() {
            let at = start + (end - start) * i as f64 / (places - 1) as f64;
            on.push(value_at(scale, at, lo, hi));
            high.push(height * unit);
            from.push(worked.row as u64);
            series.push(curve as f64);
        }
    }

    let top = high.iter().copied().fold(0.0, f64::max);
    let mut columns: Vec<(String, ArrayRef)> = vec![
        (column.to_string(), Arc::new(Float64Array::from(on))),
        (HEIGHT.to_string(), Arc::new(Float64Array::from(high))),
        (SERIES.to_string(), Arc::new(Float64Array::from(series))),
    ];
    let from = UInt64Array::from(from);
    let mut named = None;
    let mut style = channel_map.style().clone();
    // The series is the curve from here on, so an order by the `z` written is one
    // by its column.
    if let (Some(order), Series::Column(z)) = (&style.order, &style.series) {
        if *order.unwrap_direction().0 == StackOrder::Z && split.contains(&z.as_str()) {
            style.order = Some(ordered_by(order, z));
        }
    }
    for (name, labels) in split.iter().zip(&labels) {
        let mut held = arrow::compute::take(batch.column_by_name(name)?, &from, None).ok()?;
        if let Some(numbers) = array_as_f64(held.as_ref()) {
            let sorts = match &style.sort {
                Some(SortSpec::Column {
                    name: by,
                    descending,
                }) => (by == name).then_some(*descending),
                Some(SortSpec::Channel {
                    channel,
                    descending,
                }) => Channel::from_wire(channel)
                    .and_then(|channel| channel_map.get(channel))
                    .filter(|by| by == name)
                    .map(|_| *descending),
                _ => None,
            };
            if let Some(descending) = sorts {
                style.sort = Some(SortSpec::Column {
                    name: SORTED.to_string(),
                    descending,
                });
                let numbers = Float64Array::from(numbers.clone());
                columns.push((SORTED.to_string(), Arc::new(numbers)));
            }
            if let Some(order) = &style.order {
                if order.column() == Some(*name) {
                    style.order = Some(ordered_by(order, ORDER));
                    columns.push((ORDER.to_string(), Arc::new(Float64Array::from(numbers))));
                }
            }
            // The marks a curve is drawn with colour a series by its name.
            let text = from.iter().map(|row| labels[row? as usize].as_deref());
            held = Arc::new(text.collect::<StringArray>());
            let scales = named.get_or_insert_with(|| scales.clone());
            for channel in [Channel::Fill, Channel::Stroke] {
                if channel_map.get(channel) != Some(*name) {
                    continue;
                }
                let Some(ramp) = scales.get(channel).cloned() else {
                    continue;
                };
                let (categories, palette) = found
                    .iter()
                    .filter_map(|Worked { row, .. }| {
                        let colour = number_colour(batch.column_by_name(name)?, &ramp, *row)?;
                        Some((labels[*row].clone()?, colour.components))
                    })
                    .unzip();
                scales.insert(
                    channel,
                    Scale::Colour {
                        categories,
                        palette,
                    },
                );
            }
        }
        columns.push(((*name).to_string(), held));
    }
    let schema = Schema::new(
        columns
            .iter()
            .map(|(name, values)| Field::new(name, values.data_type().clone(), true))
            .collect::<Vec<_>>(),
    );
    debug_assert_eq!(schema.field(0).data_type(), &DataType::Float64);
    let rows = RecordBatch::try_new(
        Arc::new(schema),
        columns.into_iter().map(|(_, values)| values).collect(),
    )
    .ok()?;

    let mut drawn = channel_map.clone();
    if !split.is_empty() {
        style.series = Series::Column(SERIES.to_string());
    }
    let kind = options.text("type").unwrap_or("area");
    let (x_marks, y_marks) = (
        (MarkKind::LineX, MarkKind::AreaX),
        (MarkKind::LineY, MarkKind::AreaY),
    );
    let (as_line, as_area) = match axis {
        DensityAxis::X => y_marks,
        DensityAxis::Y => x_marks,
    };
    let drawn_as = if kind.starts_with("line") {
        as_line
    } else if kind.starts_with("dot") || matches!(kind, "circle" | "hexagon") {
        MarkKind::Dot
    } else {
        as_area
    };
    let renderer: Box<dyn MarkRenderer> = if kind.starts_with("line") {
        drawn.insert(rises, HEIGHT.to_string());
        Box::new(LineRenderer {
            axis: match axis {
                DensityAxis::X => LineAxis::Y,
                DensityAxis::Y => LineAxis::X,
            },
            scheme: crate::scale::SequentialScheme::default(),
        })
    } else if kind.starts_with("dot") || matches!(kind, "circle" | "hexagon") {
        drawn.insert(rises, HEIGHT.to_string());
        let shape = match kind {
            "hexagon" => Some(Symbol::Hexagon),
            "circle" => Some(Symbol::Circle),
            _ => None,
        };
        if let Some(shape) = shape {
            style.symbol = Some(SymbolOrColumn::Constant(shape));
        }
        Box::new(DotRenderer {
            scheme: crate::scale::SequentialScheme::default(),
            colour_scale: crate::scale::ColourScale::default(),
            axis: DotAxis::Xy,
            circle_only: false,
        })
    } else {
        if options.is_on("stack") {
            drawn.insert(rises, HEIGHT.to_string());
        } else {
            // Each curve stands on the axis, in front of the ones before it.
            let (foot, top) = match rises {
                Channel::Y => (Channel::Y1, Channel::Y2),
                _ => (Channel::X1, Channel::X2),
            };
            drawn.insert_literal(foot, 0.0);
            drawn.insert(top, HEIGHT.to_string());
        }
        Box::new(AreaRenderer {
            axis: area_axis(axis),
        })
    };
    drawn.set_style(style);
    let stacks = drawn_as == as_area && options.is_on("stack");
    let mut by_height = drawn.clone();
    by_height.insert(rises, HEIGHT.to_string());
    if let Some(SortSpec::Column { name, descending }) = &drawn.style().sort {
        // A curve's height goes by the name a grid's does.
        if name == DENSITY_WORD && batch.column_by_name(name).is_none() {
            let mut style = drawn.style().clone();
            style.sort = Some(SortSpec::Column {
                name: HEIGHT.to_string(),
                descending: *descending,
            });
            by_height.set_style(style);
        }
    }
    let hidden = shown_groups(batch, channel_map).map(|shown| {
        #[allow(clippy::cast_possible_truncation)]
        let shows = |row: &Option<u64>| row.is_some_and(|row| shown[row as usize]);
        from.iter().map(|row| shows(&row)).collect::<Vec<bool>>()
    });
    let rows = chosen(rows, hidden, &by_height, stacks)?;
    let mut style = drawn.style().clone();
    if style.sort.is_some() || style.reverse || style.select.is_some() {
        // The points are in their order already, and are joined in it.
        style.sort = Some(SortSpec::None);
        style.reverse &= stacks;
        style.select = None;
        drawn.set_style(style);
    }
    Some(Curves {
        rows,
        channels: drawn,
        renderer,
        scales: named,
        kind: drawn_as,
        stacks,
        top,
    })
}

/// The points of `rows` that are drawn, in the order they are: those of the groups
/// `shown` holds for, sorted, reversed and picked from as `channels` asks. A
/// stacking area turns its stack round by `reverse`, and not its points.
fn chosen(
    rows: RecordBatch,
    shown: Option<Vec<bool>>,
    channels: &ChannelMap,
    stacks: bool,
) -> Option<RecordBatch> {
    let style = channels.style();
    let mut kept: Vec<usize> = (0..rows.num_rows())
        .filter(|row| shown.as_ref().is_none_or(|shown| shown[*row]))
        .collect();
    if let Some(keys) = RowSortKeys::of(&rows, channels) {
        kept.sort_by(|&a, &b| keys.cmp_rows(a, b));
    }
    if style.reverse && !stacks {
        kept.reverse();
    }
    if let Some(select) = style.select {
        kept = select_row_indices(&rows, channels, &kept, select);
    }
    if kept.iter().copied().eq(0..rows.num_rows()) {
        return Some(rows);
    }
    let kept =
        UInt32Array::from_iter_values(kept.into_iter().filter_map(|i| u32::try_from(i).ok()));
    take_record_batch(&rows, &kept).ok()
}

/// A curve as a readout reads it: the kind of mark it is drawn as, its rows, the
/// channels they are on, and the scales with its groups' colours where those are
/// not the plot's own.
pub(super) fn curve_rows(
    axis: DensityAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<(MarkKind, RecordBatch, ChannelMap, Option<ScaleSet>)> {
    if in_pixels(axis, batch, channel_map) {
        let made = curves(axis, batch, channel_map, scales)?;
        return Some((made.kind, made.rows, made.channels, made.scales));
    }
    let (along, rises) = channels(axis);
    let column = channel_map.get(along)?;
    let (on, high) = plain_curve_rows(axis, batch, channel_map)?;
    let rows = RecordBatch::try_from_iter([
        (column, Arc::new(Float64Array::from(on)) as ArrayRef),
        (HEIGHT, Arc::new(Float64Array::from(high)) as ArrayRef),
    ])
    .ok()?;
    let mut drawn = ChannelMap::new();
    drawn.insert(along, column.to_string());
    drawn.insert(rises, HEIGHT.to_string());
    let kind = match axis {
        DensityAxis::X => MarkKind::AreaY,
        DensityAxis::Y => MarkKind::AreaX,
    };
    Some((kind, rows, drawn, None))
}

fn area_axis(axis: DensityAxis) -> AreaAxis {
    match axis {
        DensityAxis::X => AreaAxis::Y,
        DensityAxis::Y => AreaAxis::X,
    }
}

/// Run the axis the curves rise along from nothing to the highest of them, or
/// over the stack they make.
pub(super) fn fit_height(
    axis: DensityAxis,
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    range: (f64, f64),
) {
    let rises = channels(axis).1;
    if scales.navigated() && scales.get(rises).is_some() {
        return;
    }
    let Some(made) = curves(axis, batch, channel_map, scales) else {
        return;
    };
    let ends = if made.stacks {
        stacked_spans_extent(area_axis(axis), &made.rows, &made.channels)
    } else {
        Some((0.0, made.top))
    };
    if let Some((lo, hi)) = ends.filter(|(lo, hi)| lo.is_finite() && hi > lo) {
        merge_cell_extent(scales, rises, lo.min(0.0), hi, range);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::ChartLayout;
    use crate::scale::infer_scales;
    use brightfield_spec::ast::Component;
    use brightfield_spec::{parse_spec, Format};

    /// The channels of a `densityY` over `v` with `options`.
    fn channels_of(options: &str) -> ChannelMap {
        let text = format!(
            "data:\n  t: [{{ v: 1 }}]\nplot:\n- {{ mark: densityY, data: {{ from: t }}, x: v, {options} }}\n"
        );
        let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
        let Some(Component::Plot(plot)) = &spec.root else {
            panic!("a plot");
        };
        match &plot.items[0] {
            Component::Mark(mark) => ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params),
            other => panic!("a mark, not {other:?}"),
        }
    }

    /// Thirty rows of `p` around 30 and ten of `q` around 70, on an axis from 0
    /// to 100.
    fn cells() -> RecordBatch {
        let schema = Schema::new(vec![
            Field::new("v", DataType::Float64, false),
            Field::new("c", DataType::Utf8, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]);
        let columns: Vec<ArrayRef> = vec![
            Arc::new(Float64Array::from(vec![0.0, 30.0, 70.0, 100.0])),
            Arc::new(StringArray::from(vec!["p", "p", "q", "q"])),
            Arc::new(Float64Array::from(vec![0.0, 30.0, 10.0, 0.0])),
        ];
        RecordBatch::try_new(Arc::new(schema), columns).expect("the cells")
    }

    fn heights(options: &str) -> Vec<f64> {
        let (batch, map) = (cells(), channels_of(options));
        let layout = ChartLayout::new(560.0, 250.0);
        let scales = infer_scales(&batch, &map, layout.x_range(), layout.y_range());
        let made = curves(DensityAxis::X, &batch, &map, &scales).expect("a curve");
        column_as_f64(&made.rows, HEIGHT)
            .expect("heights")
            .into_iter()
            .flatten()
            .collect()
    }

    /// A curve adds up to its rows over the axis, to 1 over its places with
    /// `normalize: sum`, and peaks at 1 with `normalize: max`.
    #[test]
    fn a_curve_is_measured_as_its_file_says() {
        let close = |a: f64, b: f64| assert!((a - b).abs() < 0.01 * b, "{a} is not {b}");
        let rows = heights("bandwidth: 10");
        assert_eq!(rows.len(), 1024);
        close(rows.iter().sum::<f64>() * 100.0 / 1023.0, 40.0);
        for word in ["sum", "true"] {
            let shares = heights(&format!("bandwidth: 10, normalize: {word}"));
            close(shares.iter().sum(), 1.0);
        }
        let peaked = heights("bandwidth: 10, normalize: max");
        close(peaked.into_iter().fold(0.0, f64::max), 1.0);
    }

    /// The smoothing is a width in pixels: the curve of one place falls to
    /// `exp(-1/2)` of its peak that many pixels away.
    #[test]
    fn a_bandwidth_is_a_width_in_pixels() {
        let one = heights("bandwidth: 25, normalize: max");
        // The axis is 500 pixels and 1,024 places long, and the rows are at 30.
        let at = |pixels: f64| one[((150.0 + pixels) / 500.0 * 1023.0).round() as usize];
        assert!((at(0.0) - 1.0).abs() < 0.01);
        assert!((at(-25.0) - (-0.5_f64).exp()).abs() < 0.02, "{}", at(-25.0));
    }

    /// A column on `fill` draws a curve for each of its values, each of its own
    /// rows.
    #[test]
    fn a_column_splits_the_curve() {
        let split = heights("fill: c, bandwidth: 10");
        assert_eq!(split.len(), 2048);
        let held = |rows: &[f64]| rows.iter().sum::<f64>() * 100.0 / 1023.0;
        assert!((held(&split[..1024]) - 30.0).abs() < 0.3);
        assert!((held(&split[1024..]) - 10.0).abs() < 0.3);
    }

    /// A stack's axis reaches the stack an area draws. Lines and dots are drawn
    /// at their own heights, so theirs reaches the highest of them.
    #[test]
    fn only_areas_reach_the_height_of_a_stack() {
        let top = |options: &str| {
            let (batch, map) = (cells(), channels_of(options));
            let layout = ChartLayout::new(560.0, 250.0);
            let mut scales = infer_scales(&batch, &map, layout.x_range(), layout.y_range());
            fit_height(DensityAxis::X, &mut scales, &batch, &map, layout.y_range());
            scales
                .get(Channel::Y)
                .and_then(Scale::domain_max)
                .expect("a height")
        };
        let base = "fill: c, bandwidth: 200";
        let apart = top(base);
        assert!(top(&format!("{base}, stack: true")) > 1.2 * apart);
        for kind in ["lineY", "dotY"] {
            let drawn = top(&format!("{base}, stack: true, type: {kind}"));
            assert!((drawn - apart).abs() < 1e-9, "{kind}: {drawn}, not {apart}");
        }
    }

    /// A hidden group still sets the axis of curves that stand apart, and is out of
    /// a stack before it is made. Observable Plot 0.6.17 gives the same two domains
    /// to an `areaY` with a `filter`: over each row written as `y2`, and over the
    /// rows left where `y` stacks.
    #[test]
    fn a_hidden_curve_sets_the_axis_unless_the_curves_stack() {
        let top = |options: &str| {
            let mut columns = vec![(
                "low",
                Arc::new(Float64Array::from(vec![0.0, 0.0, 1.0, 1.0])) as ArrayRef,
            )];
            let cells = cells();
            let schema = cells.schema();
            let names = schema.fields().iter().map(|field| field.name().as_str());
            columns.extend(names.zip(cells.columns().iter().cloned()));
            let batch = RecordBatch::try_from_iter(columns).expect("the cells");
            let map = channels_of(&format!("fill: c, bandwidth: 10, {options}"));
            let layout = ChartLayout::new(560.0, 250.0);
            let mut scales = infer_scales(&batch, &map, layout.x_range(), layout.y_range());
            fit_height(DensityAxis::X, &mut scales, &batch, &map, layout.y_range());
            let axis = scales.get(Channel::Y).and_then(Scale::domain_max);
            axis.expect("a height")
        };
        // The curve of `q` is a third as high as the hidden one of `p`.
        let (both, apart) = (top("stack: false"), top("filter: low"));
        assert!((both - apart).abs() < 1e-9, "{apart} is not {both}");
        let stacked = top("stack: true, filter: low");
        assert!(
            (stacked - both / 3.0).abs() < 1e-3 * both,
            "{stacked}, {both}"
        );
    }

    /// Curves split by a number take their colours from the ramp over it.
    #[test]
    fn a_number_gives_each_curve_a_colour_along_the_ramp() {
        let cells = cells();
        let mut columns = cells.columns().to_vec();
        columns[1] = Arc::new(Float64Array::from(vec![1.0, 1.0, 5.0, 5.0]));
        let names = ["v", "c", DENSITY_COUNT_COL];
        let batch = RecordBatch::try_from_iter(names.into_iter().zip(columns)).expect("the cells");
        let map = channels_of("fill: c, bandwidth: 10");
        let layout = ChartLayout::new(560.0, 250.0);
        let mut scales = infer_scales(&batch, &map, layout.x_range(), layout.y_range());
        super::super::pixel_grid::fit_group_ramp(
            &mut scales,
            &batch,
            &map,
            &[Channel::Fill],
            crate::scale::SequentialScheme::default(),
        );
        let ramp = scales.get(Channel::Fill).expect("a ramp").clone();
        let made = curves(DensityAxis::X, &batch, &map, &scales).expect("two curves");
        let named = made.scales.expect("colours by name");
        let fill = named.get(Channel::Fill).expect("a fill");
        for (name, value) in [("1", 1.0), ("5", 5.0)] {
            assert_eq!(fill.map_colour(name), Some(ramp.map_continuous(value)));
        }
        assert_ne!(fill.map_colour("1"), fill.map_colour("5"));
    }

    /// Values past the limit on curves share one, which weighs a pixel once
    /// however many of them have rows there, so the limit on the work holds.
    #[test]
    fn the_curve_many_values_share_is_no_more_work_than_another() {
        let (groups, bins) = (100_usize, 4096_usize);
        let rows = groups * bins;
        #[allow(clippy::cast_precision_loss)]
        let number = |value: fn(usize, usize) -> usize| -> ArrayRef {
            let values = (0..rows).map(|row| value(row / 4096, row % 4096) as f64);
            Arc::new(Float64Array::from_iter_values(values))
        };
        let names = (0..rows).map(|row| format!("n{}", row / bins));
        let batch = RecordBatch::try_from_iter([
            ("v", number(|_, bin| bin)),
            (
                "c",
                Arc::new(StringArray::from_iter_values(names)) as ArrayRef,
            ),
            (DENSITY_COUNT_COL, number(|group, _| group + 1)),
        ])
        .expect("the cells");
        let map = channels_of("fill: c, bins: 4096, bandwidth: 4000");
        let layout = ChartLayout::new(560.0, 250.0);
        let scales = infer_scales(&batch, &map, layout.x_range(), layout.y_range());
        let over = Smoothing::of(DensityAxis::X, &map, &scales).expect("an axis");
        let points = points(&batch, "v", &over).expect("points");
        let most = over.most(&points);
        assert!((2..groups).contains(&most), "{most}");
        let labels = [group_labels(&batch, "c").expect("names")];
        let found = gathered(points, &labels, most);
        assert_eq!(found.len(), most);
        // Each place weighs all the points of a curve, so wide is the bandwidth.
        let steps: usize = found.iter().map(|(_, p)| p.len() * over.places).sum();
        assert!(steps <= super::super::grid_groups::MOST_STEPS, "{steps}");
        // No row is lost: the last curve has those of each value from `most` on.
        let shared: usize = (most..=groups).sum();
        #[allow(clippy::cast_precision_loss)]
        let shared = shared as f64;
        let last = &found[most - 1].1;
        assert_eq!(last.len(), bins);
        assert!(last.iter().all(|(_, count)| *count == shared));
    }

    #[test]
    fn the_places_near_one_another_are_counted() {
        assert_eq!(densest(&[], 1.0), 0);
        assert_eq!(densest(&[0.0, 1.0, 2.0, 10.0, 10.5, 11.0, 11.5], 1.5), 4);
        assert_eq!(densest(&[0.0, 1.0, 2.0], 100.0), 3);
    }

    /// Curves kept from one axis are not drawn on another.
    #[test]
    fn kept_curves_are_those_of_the_same_axis() {
        let (batch, map) = (cells(), channels_of("bandwidth: 10"));
        let high = |width: f64| {
            let layout = ChartLayout::new(width, 250.0);
            let scales = infer_scales(&batch, &map, layout.x_range(), layout.y_range());
            let made = curves(DensityAxis::X, &batch, &map, &scales).expect("a curve");
            (made.top, super::super::grid_groups::work_done())
        };
        let (top, work) = high(560.0);
        assert_eq!(high(560.0), (top, work), "kept");
        let (wider, more) = high(1060.0);
        assert!(wider > 1.5 * top && more == work + 1, "{wider}, {top}");
    }
}

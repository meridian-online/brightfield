//! Area mark renderer (`area`, `areaY`, and `areaX`).

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{MarkStackOffset, SortSpec};
use kurbo::{BezPath, Point};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::curve::area_path;
use crate::paint::Paint;
use crate::scale::{merge_cell_extent, Scale, ScaleSet};

use super::outline::{is_filled, Outline};
use super::series::{curve_of, series_column, split_into_series};
use super::stack::{
    compute_stacks, offset_is_active, plot_series_rank, OrderKeys, RowSortKeys, StackBucketKey,
    StackItem,
};
use super::{
    column_as_f64, column_as_labels, scale_alpha, value_key, FillColour, HighlightState,
    MarkRenderer,
};

/// Fill alpha for area marks, so an overlaid line or dots stay legible.
const AREA_FILL_ALPHA: f32 = 0.75;

/// Which axis an area mark is oriented along.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AreaAxis {
    /// `area`: arbitrary ribbon between `(x1, y1)` and `(x2, y2)`, falling back
    /// to `x` for `x1`/`x2` and `y` for `y1`/`y2`.
    Both,
    /// `areaY`: fill vertically between `y1` and `y2` (or zero-baselined /
    /// stacked `y`); points ordered along x.
    Y,
    /// `areaX`: fill horizontally between `x1` and `x2` (or zero-baselined /
    /// stacked `x`); points ordered along y.
    X,
}

/// Renders an area mark: the band between two edges (or a zero baseline and a
/// stacked/single value line), filled.
pub struct AreaRenderer {
    /// Orientation — `Both` for `area`, `Y` for `areaY`, `X` for `areaX`.
    pub axis: AreaAxis,
}

/// The channel whose column splits an area into series: `fill`, or `stroke`
/// for an area drawn as an outline.
fn colour_channel(channel_map: &ChannelMap) -> Channel {
    if channel_map.has(Channel::Fill) {
        Channel::Fill
    } else {
        Channel::Stroke
    }
}

/// Whether `channel` is bound to either a column or a numeric literal.
fn has_channel(channel_map: &ChannelMap, channel: Channel) -> bool {
    channel_map.get(channel).is_some() || channel_map.literal(channel).is_some()
}

/// Read a positional channel from `batch` as column values or a repeated literal.
fn channel_values(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    channel: Channel,
) -> Option<Vec<Option<f64>>> {
    if let Some(col) = channel_map.get(channel) {
        column_as_f64(batch, col)
    } else {
        channel_map
            .literal(channel)
            .map(|lit| vec![Some(lit); batch.num_rows()])
    }
}

/// The two values each row's band runs between along the value axis, given
/// `along` positions and `values` magnitudes (for stacked or zero-baselined
/// `areaY`/`areaX`).
fn area_spans(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    along: &[Option<f64>],
    values: &[Option<f64>],
) -> Vec<Option<(f64, f64)>> {
    let colour = colour_channel(channel_map);
    let series_col = series_column(channel_map, colour);
    let style = channel_map.style();
    let stacks = series_col.is_some() || offset_is_active(style);
    if !stacks {
        return along
            .iter()
            .zip(values)
            .map(|(a, v)| {
                let (Some(_), Some(value)) =
                    (a.filter(|v| v.is_finite()), v.filter(|v| v.is_finite()))
                else {
                    return None;
                };
                Some((0.0, value))
            })
            .collect();
    }
    let series_labels = series_col.and_then(|col| column_as_labels(batch, col));
    let order_keys = OrderKeys::of(batch, style, series_col);
    let panels = (!channel_map.facets().is_empty())
        .then(|| crate::facet::row_panels(batch, channel_map.facets()));

    let items: Vec<StackItem<'_>> = (0..values.len())
        .filter_map(|row| {
            let pos = along[row].filter(|v| v.is_finite())?;
            let value = values[row].filter(|v| v.is_finite())?;
            let panel = panels.as_ref().map_or(0, |p| p[row]);
            Some(StackItem {
                row,
                panel,
                bucket: StackBucketKey::Pos(value_key(pos)),
                pos,
                series: series_labels
                    .as_ref()
                    .and_then(|labels| labels[row].as_deref()),
                order_key: order_keys.as_ref().and_then(|k| k.get(row)),
                value,
            })
        })
        .collect();

    compute_stacks(
        values.len(),
        items,
        style.order.as_ref(),
        style.reverse,
        style.offset.unwrap_or(MarkStackOffset::None),
        channel_map.stack_series_rank(),
    )
    .into_iter()
    .map(|span| span.map(|sp| (sp.from, sp.to)))
    .collect()
}

/// Resolve explicit `(lo, hi)` bounds on an oriented area when either `y1`/`y2`
/// (for `areaY`) or `x1`/`x2` (for `areaX`) is bound. Returns `None` when
/// neither end channel is set.
fn explicit_oriented_spans(
    axis: AreaAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<Vec<Option<(f64, f64)>>> {
    let (lo_ch, hi_ch, val_ch) = match axis {
        AreaAxis::Y => (Channel::Y1, Channel::Y2, Channel::Y),
        AreaAxis::X => (Channel::X1, Channel::X2, Channel::X),
        AreaAxis::Both => return None,
    };
    let has_lo = has_channel(channel_map, lo_ch);
    let has_hi = has_channel(channel_map, hi_ch);
    if !has_lo && !has_hi {
        return None;
    }
    let zeros = || vec![Some(0.0); batch.num_rows()];
    let (lo_vals, hi_vals) = match (has_lo, has_hi) {
        (true, true) => (
            channel_values(batch, channel_map, lo_ch)?,
            channel_values(batch, channel_map, hi_ch)?,
        ),
        (true, false) => {
            let lo = channel_values(batch, channel_map, lo_ch)?;
            let hi = channel_values(batch, channel_map, val_ch).unwrap_or_else(zeros);
            (lo, hi)
        }
        (false, true) => {
            let lo = channel_values(batch, channel_map, val_ch).unwrap_or_else(zeros);
            let hi = channel_values(batch, channel_map, hi_ch)?;
            (lo, hi)
        }
        (false, false) => unreachable!(),
    };
    Some(
        lo_vals
            .into_iter()
            .zip(hi_vals)
            .map(|(a, b)| {
                let (a, b) = (a.filter(|v| v.is_finite())?, b.filter(|v| v.is_finite())?);
                Some((a, b))
            })
            .collect(),
    )
}

/// The lowest and highest values an area oriented along `axis` reaches in `batch`
/// once its series stand on one another.
pub(super) fn stacked_spans_extent(
    axis: AreaAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<(f64, f64)> {
    let (along, value) = match axis {
        AreaAxis::X => (Channel::Y, Channel::X),
        _ => (Channel::X, Channel::Y),
    };
    let along = channel_values(batch, channel_map, along)?;
    let values = channel_values(batch, channel_map, value)?;
    area_spans(batch, channel_map, &along, &values)
        .into_iter()
        .flatten()
        .map(|(from, to)| (from.min(to), from.max(to)))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// The lowest and highest values `channel_map`'s area reaches in `batch`, or
/// `None` for a mark that does not stack.
pub(crate) fn stacked_area_extent(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<(f64, f64)> {
    let stack = channel_map.area_stack()?;
    let style = channel_map.style();
    if series_column(channel_map, colour_channel(channel_map)).is_none() && !offset_is_active(style)
    {
        return None;
    }
    let along = channel_values(batch, channel_map, stack.band)?;
    let values = channel_values(batch, channel_map, stack.value)?;
    area_spans(batch, channel_map, &along, &values)
        .into_iter()
        .flatten()
        .map(|(from, to)| (from.min(to), from.max(to)))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// One band of an area mark.
pub(super) struct AreaShape {
    /// The row at the start of the band, whose colour it is drawn in.
    pub(super) row: usize,
    /// The first of the band's rows in the batch.
    pub(super) first: usize,
    pub(super) path: BezPath,
}

/// Sort rows within one series according to `style.sort`, or along `along`
/// when no explicit `sort:` is set.
fn sort_series_rows<T>(
    rows: &mut [(usize, T)],
    sorter: Option<&RowSortKeys>,
    preserve_order: bool,
    along_px: impl Fn(&T) -> f64,
) {
    if preserve_order {
        return;
    }
    if let Some(sorter) = sorter {
        rows.sort_by(|(ra, _), (rb, _)| sorter.cmp_rows(*ra, *rb));
        return;
    }
    rows.sort_by(|(_, a), (_, b)| {
        along_px(a)
            .partial_cmp(&along_px(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// Build the bands for bare `area` between `(x1, y1)` and `(x2, y2)`, falling
/// back to `x` for `x1`/`x2` and `y` for `y1`/`y2`.
fn ribbon_shapes(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<AreaShape>> {
    let (x_scale, y_scale) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
    if matches!(x_scale, Scale::Band { .. }) || matches!(y_scale, Scale::Band { .. }) {
        return None;
    }
    let fallback = |primary: Channel, fb: Channel| {
        channel_values(batch, channel_map, primary)
            .or_else(|| channel_values(batch, channel_map, fb))
    };
    let (x1, x2) = (
        fallback(Channel::X1, Channel::X)?,
        fallback(Channel::X2, Channel::X)?,
    );
    let (y1, y2) = (
        fallback(Channel::Y1, Channel::Y)?,
        fallback(Channel::Y2, Channel::Y)?,
    );
    let placed = (0..batch.num_rows()).filter_map(|i| {
        let (ax, bx, ay, by) = (
            x1[i].filter(|v| v.is_finite())?,
            x2[i].filter(|v| v.is_finite())?,
            y1[i].filter(|v| v.is_finite())?,
            y2[i].filter(|v| v.is_finite())?,
        );
        Some((
            i,
            (
                Point::new(x_scale.map_f64(ax), y_scale.map_f64(ay)),
                Point::new(x_scale.map_f64(bx), y_scale.map_f64(by)),
            ),
        ))
    });
    let colour = colour_channel(channel_map);
    let sorter = RowSortKeys::of(batch, channel_map);
    let mut shapes = Vec::new();
    for mut rows in split_into_series(batch, channel_map, colour, placed) {
        if let Some(sorter) = &sorter {
            rows.sort_by(|(ra, _), (rb, _)| sorter.cmp_rows(*ra, *rb));
        }
        if rows.len() < 2 {
            continue;
        }
        let base: Vec<Point> = rows.iter().map(|(_, (p1, _))| *p1).collect();
        let top: Vec<Point> = rows.iter().map(|(_, (_, p2))| *p2).collect();
        let path = area_path(&top, &base, curve_of(channel_map));
        shapes.push(AreaShape {
            row: rows[0].0,
            first: rows.iter().map(|(row, _)| *row).min().unwrap_or(rows[0].0),
            path,
        });
    }
    Some(shapes)
}

/// The bands an area mark fills, in drawing order. `None` for a mark with no
/// place on an axis, or with a band scale on one.
pub(super) fn area_shapes(
    axis: AreaAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<AreaShape>> {
    let any_end = [Channel::X1, Channel::X2, Channel::Y1, Channel::Y2]
        .iter()
        .any(|ch| has_channel(channel_map, *ch));
    let axis = if axis == AreaAxis::Both {
        if any_end {
            return ribbon_shapes(batch, channel_map, scales);
        }
        AreaAxis::Y
    } else {
        axis
    };
    let (x_scale, y_scale) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
    if matches!(x_scale, Scale::Band { .. }) || matches!(y_scale, Scale::Band { .. }) {
        return None;
    }

    let (along_ch, value_ch, along_scale, value_scale) = match axis {
        AreaAxis::Y => (Channel::X, Channel::Y, x_scale, y_scale),
        AreaAxis::X => (Channel::Y, Channel::X, y_scale, x_scale),
        AreaAxis::Both => unreachable!(),
    };
    let along = channel_values(batch, channel_map, along_ch)?;
    let spans = if let Some(explicit) = explicit_oriented_spans(axis, batch, channel_map) {
        explicit
    } else {
        let values = channel_values(batch, channel_map, value_ch)?;
        area_spans(batch, channel_map, &along, &values)
    };
    let colour = colour_channel(channel_map);
    let placed = (0..batch.num_rows()).filter_map(|i| {
        let (from, to) = spans[i]?;
        let a = along[i].filter(|v| v.is_finite())?;
        Some((
            i,
            (
                along_scale.map_f64(a),
                value_scale.map_f64(from),
                value_scale.map_f64(to),
            ),
        ))
    });
    let point = |a: f64, value: f64| match axis {
        AreaAxis::Y => Point::new(a, value),
        AreaAxis::X => Point::new(value, a),
        AreaAxis::Both => unreachable!(),
    };
    let sorter = RowSortKeys::of(batch, channel_map);
    let preserve_order = matches!(channel_map.style().sort, Some(SortSpec::None));
    let mut shapes = Vec::new();
    for mut rows in split_into_series(batch, channel_map, colour, placed) {
        sort_series_rows(&mut rows, sorter.as_ref(), preserve_order, |v| v.0);
        if rows.len() < 2 {
            continue;
        }
        let top: Vec<Point> = rows.iter().map(|(_, (a, _, to))| point(*a, *to)).collect();
        let base: Vec<Point> = rows
            .iter()
            .map(|(_, (a, from, _))| point(*a, *from))
            .collect();
        let path = area_path(&top, &base, curve_of(channel_map));
        shapes.push(AreaShape {
            row: rows[0].0,
            first: rows.iter().map(|(row, _)| *row).min().unwrap_or(rows[0].0),
            path,
        });
    }
    Some(shapes)
}

/// The middle of each row's band, in pixels: where a tip over the area measures
/// to. `None` for a row with no band.
pub(super) fn area_points(
    axis: AreaAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Option<Point>>> {
    let (xs, ys) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
    let values = |channel, other| {
        channel_values(batch, channel_map, channel)
            .or_else(|| channel_values(batch, channel_map, other))
    };
    let ends = [Channel::X1, Channel::X2, Channel::Y1, Channel::Y2];
    if axis == AreaAxis::Both && ends.iter().any(|ch| has_channel(channel_map, *ch)) {
        let middle = |low, high, whole, scale: &Scale| -> Option<Vec<Option<f64>>> {
            let (low, high) = (values(low, whole)?, values(high, whole)?);
            let pairs = low.into_iter().zip(high);
            Some(
                pairs
                    .map(|(a, b)| Some(f64::midpoint(scale.map_f64(a?), scale.map_f64(b?))))
                    .collect(),
            )
        };
        let across = middle(Channel::X1, Channel::X2, Channel::X, xs)?;
        let up = middle(Channel::Y1, Channel::Y2, Channel::Y, ys)?;
        let placed = across.into_iter().zip(up);
        return Some(placed.map(|(x, y)| Some(Point::new(x?, y?))).collect());
    }
    let (along_ch, value_ch, along_scale, value_scale) = match axis {
        AreaAxis::X => (Channel::Y, Channel::X, ys, xs),
        _ => (Channel::X, Channel::Y, xs, ys),
    };
    let along = channel_values(batch, channel_map, along_ch)?;
    let oriented = if axis == AreaAxis::X {
        axis
    } else {
        AreaAxis::Y
    };
    let spans = match explicit_oriented_spans(oriented, batch, channel_map) {
        Some(explicit) => explicit,
        None => {
            let heights = channel_values(batch, channel_map, value_ch)?;
            area_spans(batch, channel_map, &along, &heights)
        }
    };
    let place = |(at, span): (Option<f64>, Option<(f64, f64)>)| {
        let (at, (from, to)) = (along_scale.map_f64(at?), span?);
        let value = f64::midpoint(value_scale.map_f64(from), value_scale.map_f64(to));
        let point = if axis == AreaAxis::X {
            Point::new(value, at)
        } else {
            Point::new(at, value)
        };
        point.is_finite().then_some(point)
    };
    Some(along.into_iter().zip(spans).map(place).collect())
}

/// Merge a pair of optional bound channels (column or literal) into `axis`.
fn merge_bound_channels(
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    axis: Channel,
    lo_ch: Channel,
    hi_ch: Channel,
    range: (f64, f64),
) {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for ch in [lo_ch, hi_ch] {
        if let Some(vals) = channel_values(batch, channel_map, ch) {
            for v in vals.into_iter().flatten().filter(|v| v.is_finite()) {
                min = min.min(v);
                max = max.max(v);
            }
        }
    }
    if min.is_finite() && max.is_finite() {
        merge_cell_extent(scales, axis, min, max, range);
    }
}

impl MarkRenderer for AreaRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let Some(shapes) = area_shapes(self.axis, batch, channel_map, scales) else {
            return;
        };

        let paint = Paint::of(
            channel_map,
            batch,
            kurbo::Stroke::new(1.0).with_miter_limit(1.0),
        );
        // An area that names how solid its fill is keeps to it.
        let softened = if channel_map.style().fill_opacity.is_some() {
            1.0
        } else {
            AREA_FILL_ALPHA
        };
        let filled = is_filled(channel_map, scales);
        let fill_colour = FillColour::of(scales, channel_map, batch);
        let outline = Outline::of(scales, channel_map, batch);
        for AreaShape { row, path, .. } in shapes {
            paint.draw(
                scene,
                row,
                &path,
                filled.then(|| scale_alpha(fill_colour.resolve(row), softened)),
                outline.as_ref().map(|stroke| stroke.colour(row)),
            );
        }
    }

    fn zero_baseline_channel(&self) -> Option<Channel> {
        match self.axis {
            AreaAxis::Both => None,
            AreaAxis::Y => Some(Channel::Y),
            AreaAxis::X => Some(Channel::X),
        }
    }

    fn plot_stack_series_rank(
        &self,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
    ) -> Option<std::collections::HashMap<Option<String>, usize>> {
        let stack = channel_map.area_stack()?;
        let colour = colour_channel(channel_map);
        let series_col = series_column(channel_map, colour);
        let style = channel_map.style();
        if series_col.is_none() && !offset_is_active(style) {
            return None;
        }
        let along = channel_values(batch, channel_map, stack.band)?;
        let values = channel_values(batch, channel_map, stack.value)?;
        let series_labels = series_col.and_then(|col| column_as_labels(batch, col));
        let items: Vec<StackItem<'_>> = (0..values.len())
            .filter_map(|row| {
                let pos = along[row].filter(|v| v.is_finite())?;
                let value = values[row].filter(|v| v.is_finite())?;
                Some(StackItem {
                    row,
                    panel: 0,
                    bucket: StackBucketKey::Pos(value_key(pos)),
                    pos,
                    series: series_labels
                        .as_ref()
                        .and_then(|labels| labels[row].as_deref()),
                    order_key: None,
                    value,
                })
            })
            .collect();
        plot_series_rank(&items, style)
    }

    fn zero_baseline_channel_for_map(&self, channel_map: &ChannelMap) -> Option<Channel> {
        let any_end = [Channel::X1, Channel::X2, Channel::Y1, Channel::Y2]
            .iter()
            .any(|ch| has_channel(channel_map, *ch));
        match self.axis {
            AreaAxis::Both if any_end => None,
            AreaAxis::Both => Some(Channel::Y),
            AreaAxis::Y
                if has_channel(channel_map, Channel::Y1)
                    || has_channel(channel_map, Channel::Y2) =>
            {
                None
            }
            AreaAxis::X
                if has_channel(channel_map, Channel::X1)
                    || has_channel(channel_map, Channel::X2) =>
            {
                None
            }
            AreaAxis::Y => Some(Channel::Y),
            AreaAxis::X => Some(Channel::X),
        }
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        if scales.navigated() {
            return;
        }
        merge_bound_channels(
            scales,
            batch,
            channel_map,
            Channel::X,
            Channel::X1,
            Channel::X2,
            x_range,
        );
        merge_bound_channels(
            scales,
            batch,
            channel_map,
            Channel::Y,
            Channel::Y1,
            Channel::Y2,
            y_range,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::Float64Array;
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::infer_scales;

    use super::super::count_scene_paths;
    use super::{AreaAxis, AreaRenderer, MarkRenderer};

    // --- mark breadth: areaY ---

    #[test]
    fn area_renderer_fills_one_band_to_baseline() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 25.0, 15.0, 30.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        let area_y = AreaRenderer { axis: AreaAxis::Y };
        area_y.render(&mut scene, &batch, &cm, &scales, None);

        // The area is a single filled path (baseline → value line → baseline).
        assert_eq!(count_scene_paths(&scene), 1, "areaY emits one filled path");
        // The value axis must include zero so the baseline sits on-plot.
        assert_eq!(area_y.zero_baseline_channel(), Some(Channel::Y));

        // areaX is the mirror: it fills to the x=0 baseline and anchors x.
        let mut scene_x = Scene::new();
        let area_x = AreaRenderer { axis: AreaAxis::X };
        area_x.render(&mut scene_x, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene_x),
            1,
            "areaX emits one filled path"
        );
        assert_eq!(area_x.zero_baseline_channel(), Some(Channel::X));
    }

    #[test]
    fn area_renderer_needs_two_points() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0])),
                Arc::new(Float64Array::from(vec![10.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        AreaRenderer { axis: AreaAxis::Y }.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene),
            0,
            "a single point can't form an area"
        );
    }

    /// A NaN in the lowest series leaves the series above it where they stand.
    #[test]
    fn a_nan_takes_no_part_in_an_areas_stack() {
        use arrow::array::{ArrayRef, StringArray};
        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![0.0, 1.0, 0.0, 1.0])) as ArrayRef,
            ),
            (
                "y",
                Arc::new(Float64Array::from(vec![f64::NAN, 2.0, 3.0, 4.0])),
            ),
            ("c", Arc::new(StringArray::from(vec!["a", "a", "b", "b"]))),
        ])
        .expect("a batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "c".to_string());
        let along = [Some(0.0), Some(1.0), Some(0.0), Some(1.0)];
        let values = [Some(f64::NAN), Some(2.0), Some(3.0), Some(4.0)];
        let spans = super::area_spans(&batch, &cm, &along, &values);
        let expected = [None, Some((0.0, 2.0)), Some((0.0, 3.0)), Some((2.0, 6.0))];
        assert_eq!(spans, expected);

        // A row whose place is a NaN has no band, and holds up no other.
        let along = [Some(0.0), Some(f64::NAN), Some(0.0), Some(1.0)];
        let values = [Some(1.0), Some(2.0), Some(3.0), Some(4.0)];
        let spans = super::area_spans(&batch, &cm, &along, &values);
        let expected = [Some((0.0, 1.0)), None, Some((1.0, 4.0)), Some((0.0, 4.0))];
        assert_eq!(spans, expected);
    }

    #[test]
    fn bare_area_draws_ribbon_and_area_y_explicit_bounds_skip_zero_baseline() {
        use arrow::array::ArrayRef;
        use brightfield_spec::layout::{MarkStackOffset, MarkStyle, SortSpec, StackOrder};
        use brightfield_spec::vocab::MarkKind;

        let batch = RecordBatch::try_from_iter([
            (
                "x1",
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])) as ArrayRef,
            ),
            ("x2", Arc::new(Float64Array::from(vec![1.5, 2.5, 3.5]))),
            ("y1", Arc::new(Float64Array::from(vec![10.0, 12.0, 14.0]))),
            ("y2", Arc::new(Float64Array::from(vec![20.0, 22.0, 24.0]))),
        ])
        .expect("batch");

        // Bare `area` with all four explicit channels has no zero baseline.
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "x1".into());
        cm.insert(Channel::X2, "x2".into());
        cm.insert(Channel::Y1, "y1".into());
        cm.insert(Channel::Y2, "y2".into());
        let mut scales = infer_scales(&batch, &cm, (40.0, 400.0), (300.0, 20.0));
        let bare = AreaRenderer {
            axis: AreaAxis::Both,
        };
        assert_eq!(bare.zero_baseline_channel_for_map(&cm), None);
        bare.augment_scales(&mut scales, &batch, &cm, (40.0, 400.0), (300.0, 20.0));
        assert!(scales.get(Channel::X).is_some());
        assert!(scales.get(Channel::Y).is_some());
        let mut scene = Scene::new();
        bare.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 1);
        assert_eq!(
            super::super::drawn::elements(MarkKind::Area, &batch, &cm, &scales).len(),
            1
        );

        // `areaY` with explicit `y1`/`y2` skips forced zero baseline and spans `[10, 24]`.
        let mut cm_y = ChannelMap::new();
        cm_y.insert(Channel::X, "x1".into());
        cm_y.insert(Channel::Y1, "y1".into());
        cm_y.insert(Channel::Y2, "y2".into());
        let area_y = AreaRenderer { axis: AreaAxis::Y };
        assert_eq!(area_y.zero_baseline_channel_for_map(&cm_y), None);
        let mut scales_y = infer_scales(&batch, &cm_y, (40.0, 400.0), (300.0, 20.0));
        area_y.augment_scales(&mut scales_y, &batch, &cm_y, (40.0, 400.0), (300.0, 20.0));
        let y_scale = scales_y.get(Channel::Y).expect("y scale");
        assert_eq!(y_scale.domain_min(), Some(10.0));
        assert_eq!(y_scale.domain_max(), Some(24.0));
        let mut scene_y = Scene::new();
        area_y.render(&mut scene_y, &batch, &cm_y, &scales_y, None);
        assert_eq!(count_scene_paths(&scene_y), 1);

        // Stacked `areaY` honours `offset`, `order`, `reverse`, and `sort`.
        use arrow::array::StringArray;
        let stacked = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.0, 1.0, 2.0, 2.0])) as ArrayRef,
            ),
            ("y", Arc::new(Float64Array::from(vec![2.0, 6.0, 4.0, 4.0]))),
            ("s", Arc::new(StringArray::from(vec!["a", "b", "a", "b"]))),
        ])
        .expect("stacked");
        let mut scm = ChannelMap::new();
        scm.insert(Channel::X, "x".into());
        scm.insert(Channel::Y, "y".into());
        scm.insert(Channel::Fill, "s".into());
        let along = [Some(1.0), Some(1.0), Some(2.0), Some(2.0)];
        let vals = [Some(2.0), Some(6.0), Some(4.0), Some(4.0)];

        scm.set_style(MarkStyle {
            offset: Some(MarkStackOffset::Normalize),
            ..MarkStyle::default()
        });
        let norm = super::area_spans(&stacked, &scm, &along, &vals);
        assert_eq!(
            norm,
            [
                Some((0.0, 0.25)),
                Some((0.25, 1.0)),
                Some((0.0, 0.5)),
                Some((0.5, 1.0)),
            ]
        );

        scm.set_style(MarkStyle {
            offset: Some(MarkStackOffset::Center),
            ..MarkStyle::default()
        });
        let centered = super::area_spans(&stacked, &scm, &along, &vals);
        // Both stacks have total 8, so centred spans match `[0, 8]` with lowest edge at 0.
        assert_eq!(centered[0], Some((0.0, 2.0)));
        assert_eq!(centered[1], Some((2.0, 8.0)));

        scm.set_style(MarkStyle {
            offset: Some(MarkStackOffset::Wiggle),
            ..MarkStyle::default()
        });
        let wiggle = super::area_spans(&stacked, &scm, &along, &vals);
        let min_edge = wiggle
            .iter()
            .flatten()
            .map(|(a, b)| a.min(*b))
            .fold(f64::INFINITY, f64::min);
        assert!(min_edge.abs() < 1e-9, "wiggle shifts min to 0: {wiggle:?}");

        scm.set_style(MarkStyle {
            order: Some(StackOrder::Value),
            reverse: true,
            ..MarkStyle::default()
        });
        let rev = super::area_spans(&stacked, &scm, &along, &vals);
        assert_eq!(
            rev[1],
            Some((0.0, 6.0)),
            "larger value stacks first under reverse"
        );
        assert_eq!(rev[0], Some((6.0, 8.0)));

        scm.set_style(MarkStyle {
            sort: Some(SortSpec::Channel {
                channel: "x".into(),
                descending: true,
            }),
            ..MarkStyle::default()
        });
        let s_scales = infer_scales(&stacked, &scm, (40.0, 400.0), (300.0, 20.0));
        let shapes = super::area_shapes(AreaAxis::Y, &stacked, &scm, &s_scales).expect("shapes");
        assert_eq!(shapes.len(), 2);
    }

    #[test]
    fn default_area_stack_preserves_first_appearance_order_when_rows_interleave() {
        use arrow::array::{ArrayRef, StringArray};
        use brightfield_spec::layout::{MarkStyle, StackOrder};

        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![0.0, 0.0, 1.0, 1.0])) as ArrayRef,
            ),
            ("y", Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0]))),
            ("s", Arc::new(StringArray::from(vec!["A", "B", "B", "A"]))),
        ])
        .expect("batch");
        let along = [Some(0.0), Some(0.0), Some(1.0), Some(1.0)];
        let vals = [Some(1.0), Some(2.0), Some(3.0), Some(4.0)];
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".into());
        cm.insert(Channel::Y, "y".into());
        cm.insert(Channel::Fill, "s".into());

        // Default `order: None` keeps first-appearance series order (A below B at x=1).
        let spans = super::area_spans(&batch, &cm, &along, &vals);
        assert_eq!(
            spans,
            [
                Some((0.0, 1.0)),
                Some((1.0, 3.0)),
                Some((4.0, 7.0)),
                Some((0.0, 4.0)),
            ]
        );

        // Explicit `order: none` keeps raw batch order (B below A at x=1).
        cm.set_style(MarkStyle {
            order: Some(StackOrder::None),
            ..MarkStyle::default()
        });
        let raw_spans = super::area_spans(&batch, &cm, &along, &vals);
        assert_eq!(
            raw_spans,
            [
                Some((0.0, 1.0)),
                Some((1.0, 3.0)),
                Some((0.0, 3.0)),
                Some((3.0, 7.0)),
            ]
        );
    }

    #[test]
    fn bare_area_without_end_channels_wires_stack_extent_and_zero_baseline() {
        use arrow::array::{ArrayRef, StringArray};
        use brightfield_spec::ast::Component;
        use brightfield_spec::parse::{parse_spec, Format};
        use brightfield_spec::vocab::MarkKind;

        assert_eq!(MarkKind::Area.summary_axes(), &[("y", "x")]);

        let spec = parse_spec(
            "data:\n  t: [{ x: 1, y: 2, s: a }]\nplot:\n  - { mark: area, data: { from: t }, x: x, y: y, fill: s }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let Some(Component::Plot(plot)) = &spec.root else {
            panic!("plot");
        };
        let Component::Mark(mark) = &plot.items[0] else {
            panic!("mark");
        };
        let cm = ChannelMap::from_mark_in(mark, Some(plot));
        assert!(cm.area_stack().is_some());
        assert_eq!(
            AreaRenderer {
                axis: AreaAxis::Both
            }
            .zero_baseline_channel_for_map(&cm),
            Some(Channel::Y)
        );

        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.0, 1.0, 2.0, 2.0])) as ArrayRef,
            ),
            ("y", Arc::new(Float64Array::from(vec![2.0, 6.0, 4.0, 4.0]))),
            ("s", Arc::new(StringArray::from(vec!["a", "b", "a", "b"]))),
        ])
        .expect("batch");
        assert_eq!(super::stacked_area_extent(&batch, &cm), Some((0.0, 8.0)));
        let scales = infer_scales(&batch, &cm, (40.0, 400.0), (300.0, 20.0));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_max(), Some(8.0));

        // Under `offset: normalize`, raw `[2, 6]` must contract to `[0, 1]`.
        let norm_spec = parse_spec(
            "data:\n  t: [{ x: 1, y: 2, s: a }]\nplot:\n  - { mark: area, data: { from: t }, x: x, y: y, fill: s, offset: normalize }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let Some(Component::Plot(norm_plot)) = &norm_spec.root else {
            panic!("plot");
        };
        let Component::Mark(norm_mark) = &norm_plot.items[0] else {
            panic!("mark");
        };
        let norm_cm = ChannelMap::from_mark_in(norm_mark, Some(norm_plot));
        assert_eq!(
            super::stacked_area_extent(&batch, &norm_cm),
            Some((0.0, 1.0))
        );
        let norm_scales = infer_scales(&batch, &norm_cm, (40.0, 400.0), (300.0, 20.0));
        assert_eq!(norm_scales.get(Channel::Y).unwrap().domain_min(), Some(0.0));
        assert_eq!(norm_scales.get(Channel::Y).unwrap().domain_max(), Some(1.0));

        // Single bound (`y1` alone on `areaY`, `x2` alone on `areaX`) disables
        // both stacking and forced zero baseline.
        for (yaml, axis, ch) in [
            (
                "plot:\n  - { mark: areaY, data: { from: t }, x: x, y1: a, y: b, fill: s }\n",
                AreaAxis::Y,
                Channel::Y,
            ),
            (
                "plot:\n  - { mark: areaX, data: { from: t }, y: x, x2: b, fill: s }\n",
                AreaAxis::X,
                Channel::X,
            ),
        ] {
            let parsed = parse_spec(yaml, Format::Yaml).expect("parses").spec;
            let Some(Component::Plot(plot)) = &parsed.root else {
                panic!("plot");
            };
            let Component::Mark(mark) = &plot.items[0] else {
                panic!("mark");
            };
            let cm = ChannelMap::from_mark_in(mark, Some(plot));
            assert!(cm.area_stack().is_none(), "{yaml}");
            assert!(
                brightfield_spec::analysis::stacked_area(mark, None).is_none(),
                "{yaml}"
            );
            assert_eq!(
                AreaRenderer { axis }.zero_baseline_channel_for_map(&cm),
                None,
                "{ch:?}: {yaml}"
            );
        }
    }
}

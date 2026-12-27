//! Area mark renderer (`areaY` and `areaX`).

use std::collections::HashMap;

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Point};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::curve::area_path;
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet};

use super::outline::{is_filled, Outline};
use super::series::{curve_of, series_column, split_into_series};
use super::{column_as_f64, scale_alpha, value_key, FillColour, HighlightState, MarkRenderer};

/// Fill alpha for area marks, so an overlaid line or dots stay legible.
const AREA_FILL_ALPHA: f32 = 0.75;

/// Which axis an area mark is oriented along.
#[derive(Clone, Copy)]
pub enum AreaAxis {
    /// `areaY`: fill vertically between the `y = 0` baseline and the value line
    /// `y(x)`; points ordered along x.
    Y,
    /// `areaX`: fill horizontally between the `x = 0` baseline and the value
    /// line `x(y)`; points ordered along y.
    X,
}

/// Renders an area mark: the band between a zero baseline and the value line,
/// filled. Points are taken in order along the position axis (like
/// [`super::LineRenderer`]); the fill is the resolved colour softened by the private
/// `AREA_FILL_ALPHA`.
pub struct AreaRenderer {
    /// Orientation — `Y` for areaY, `X` for areaX.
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

/// The two values each row's band runs between: from zero to the row's value,
/// or, where the rows are split into series, from the top of the series under
/// it. Rows above zero and rows below it stack apart, as Observable Plot
/// stacks them.
fn area_spans(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    along: &[Option<f64>],
    values: &[Option<f64>],
) -> Vec<Option<(f64, f64)>> {
    let stacks = series_column(channel_map, colour_channel(channel_map)).is_some();
    let mut spans = vec![None; values.len()];
    let mut reached: HashMap<(usize, u64, bool), f64> = HashMap::new();
    let panels = (!channel_map.facets().is_empty())
        .then(|| crate::facet::row_panels(batch, channel_map.facets()));
    let rows = (0..values.len()).map(|row| (row, ()));
    for (row, ()) in split_into_series(batch, channel_map, colour_channel(channel_map), rows)
        .into_iter()
        .flatten()
    {
        // A value that is not a number has no height, and one in a stack would
        // take away the place of the series above it. A place that is not a
        // number is nowhere on the axis.
        let finite = |v: &f64| v.is_finite();
        let (Some(place), Some(value)) = (along[row].filter(finite), values[row].filter(finite))
        else {
            continue;
        };
        if !stacks {
            spans[row] = Some((0.0, value));
            continue;
        }
        let panel = panels.as_ref().map_or(0, |panels| panels[row]);
        let top = reached
            .entry((panel, value_key(place), value < 0.0))
            .or_insert(0.0);
        spans[row] = Some((*top, *top + value));
        *top += value;
    }
    spans
}

/// The lowest and highest values `channel_map`'s area reaches in `batch`, or
/// `None` for a mark that does not stack.
pub(crate) fn stacked_area_extent(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<(f64, f64)> {
    let stack = channel_map.area_stack()?;
    series_column(channel_map, colour_channel(channel_map))?;
    let along = column_as_f64(batch, channel_map.get(stack.band)?)?;
    let values = column_as_f64(batch, channel_map.get(stack.value)?)?;
    area_spans(batch, channel_map, &along, &values)
        .into_iter()
        .flatten()
        .map(|(_, to)| (to, to))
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

/// The bands an area mark fills, in drawing order. `None` for a mark with no
/// place on an axis, or with a band scale on one.
pub(super) fn area_shapes(
    axis: AreaAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<AreaShape>> {
    let (x_col, y_col) = (channel_map.get(Channel::X)?, channel_map.get(Channel::Y)?);
    let (x_scale, y_scale) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
    if matches!(x_scale, Scale::Band { .. }) || matches!(y_scale, Scale::Band { .. }) {
        return None;
    }
    let (x_vals, y_vals) = (column_as_f64(batch, x_col)?, column_as_f64(batch, y_col)?);

    // Each row's place along the area, and the values its band runs
    // between. A mark that splits its rows stacks one series on another.
    let (along, values, along_scale, value_scale) = match axis {
        AreaAxis::Y => (x_vals, y_vals, x_scale, y_scale),
        AreaAxis::X => (y_vals, x_vals, y_scale, x_scale),
    };
    let colour = colour_channel(channel_map);
    let spans = area_spans(batch, channel_map, &along, &values);
    let placed = (0..batch.num_rows()).filter_map(|i| {
        let (from, to) = spans[i]?;
        Some((
            i,
            (
                along_scale.map_f64(along[i]?),
                value_scale.map_f64(from),
                value_scale.map_f64(to),
            ),
        ))
    });
    let point = |along: f64, value: f64| match axis {
        AreaAxis::Y => Point::new(along, value),
        AreaAxis::X => Point::new(value, along),
    };
    let mut shapes = Vec::new();
    for mut rows in split_into_series(batch, channel_map, colour, placed) {
        // Order along the position axis (the scale is monotonic, so pixel
        // order matches data order): x for areaY, y for areaX.
        rows.sort_by(|(_, a), (_, b)| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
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
        // The filled band reaches the zero baseline on the value axis, so that
        // axis's domain must include 0.
        match self.axis {
            AreaAxis::Y => Some(Channel::Y),
            AreaAxis::X => Some(Channel::X),
        }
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
}

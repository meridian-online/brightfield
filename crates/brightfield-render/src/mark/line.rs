//! Line mark renderer (`line`, `lineY`, and `lineX`).

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::SortSpec;
use kurbo::Point;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::scale::{Scale, ScaleSet, SequentialScheme};

use super::outline::{augment_line_ramps, line_ramp_channels};
use super::series::{line_colour, split_into_series, LinePainter};
use super::stack::RowSortKeys;
use super::{
    column_as_f64, position_keys, resolve_position, HighlightState, MarkRenderer, LINE_STROKE_WIDTH,
};

/// Which axis a line mark is ordered along.
#[derive(Clone, Copy)]
pub enum LineAxis {
    /// `line` and `lineY`: points joined in increasing x.
    Y,
    /// `lineX`: points joined in increasing y.
    X,
}

/// Renders line marks as a connected path, ordered along the position axis.
///
/// A `stroke` bound to a column draws one path per distinct value of it, in the
/// colour the stroke scale gives that value, unless `z` says which rows belong
/// together; any other line is a single path. A `fill` beside a `fillOpacity`
/// fills the shape each path makes.
pub struct LineRenderer {
    /// Orientation — `Y` for line and lineY, `X` for lineX.
    pub axis: LineAxis,
    /// The continuous colour scheme a number-column stroke is painted along
    /// (default viridis): the plot's `colorScheme`, carried by
    /// [`super::configured_renderer`] as a dot's is.
    pub scheme: SequentialScheme,
}

/// The points of each line a mark draws, with the row each came from, in the
/// order they are joined. `None` for a mark with no place on an axis.
pub(super) fn line_series(
    axis: LineAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Vec<(usize, Point)>>> {
    let (x_col, y_col) = (channel_map.get(Channel::X)?, channel_map.get(Channel::Y)?);
    let (x_scale, y_scale) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
    // A position is a number (or microsecond instant) on a continuous or
    // time scale, and a category on a band one (for example when a line
    // shares a `DATE` or category band with a bar).
    let (x_f64, x_str) = (
        column_as_f64(batch, x_col),
        position_keys(batch, x_col, x_scale),
    );
    let (y_f64, y_str) = (
        column_as_f64(batch, y_col),
        position_keys(batch, y_col, y_scale),
    );
    let position = |scale: &Scale,
                    nums: &Option<Vec<Option<f64>>>,
                    strs: &Option<Vec<Option<String>>>,
                    i: usize| {
        resolve_position(
            scale,
            nums.as_ref().and_then(|v| v[i]),
            strs.as_ref().and_then(|v| v[i].as_deref()),
        )
        .filter(|place| place.is_finite())
    };

    // A row with no place on an axis is left out of its line.
    let placed = (0..batch.num_rows()).filter_map(|i| {
        let x = position(x_scale, &x_f64, &x_str, i)?;
        let y = position(y_scale, &y_f64, &y_str, i)?;
        Some((i, Point::new(x, y)))
    });
    let mut series =
        split_into_series(batch, channel_map, line_colour(channel_map, scales), placed);
    let style = channel_map.style();
    let sorter = RowSortKeys::of(batch, channel_map);
    let preserve_order = matches!(style.sort, Some(SortSpec::None));
    for points in &mut series {
        if !preserve_order {
            if let Some(sorter) = &sorter {
                points.sort_by(|(ra, _), (rb, _)| sorter.cmp_rows(*ra, *rb));
            } else {
                // Sort along the position axis (pixel order matches data order
                // since the scale is monotonic): x for line and lineY, y for lineX.
                points.sort_by(|(_, a), (_, b)| {
                    match axis {
                        LineAxis::Y => a.x.partial_cmp(&b.x),
                        LineAxis::X => a.y.partial_cmp(&b.y),
                    }
                    .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
        }
        if style.reverse {
            points.reverse();
        }
    }
    Some(series)
}

impl MarkRenderer for LineRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        &[Channel::Stroke]
    }

    fn ramp_channels_for_map(&self, channel_map: &ChannelMap) -> &'static [Channel] {
        line_ramp_channels(channel_map)
    }

    /// Put a number `stroke` column on a sequential ramp, so each series of a
    /// line split by a number has its own colour
    /// (`line_y_splits_on_an_integer_stroke_in_one_colour_per_value`).
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        _x_range: (f64, f64),
        _y_range: (f64, f64),
    ) {
        augment_line_ramps(self.scheme, scales, batch, channel_map);
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let Some(series) = line_series(self.axis, batch, channel_map, scales) else {
            return;
        };
        let painter = LinePainter::of(batch, channel_map, scales, LINE_STROKE_WIDTH);
        for points in &series {
            painter.draw(scene, points);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, StringArray, TimestampMicrosecondArray};
    use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
    use arrow::record_batch::RecordBatch;
    use brightfield_spec::vocab::MarkKind;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{infer_scales, Scale};

    use super::super::{count_scene_paths, default_renderers, find_renderer, StrokeColour};
    use super::{LineAxis, LineRenderer, MarkRenderer};

    #[test]
    fn line_renderer_connected_path() {
        let schema = Arc::new(Schema::new(vec![
            Field::new(
                "ts",
                DataType::Timestamp(TimeUnit::Microsecond, None),
                false,
            ),
            Field::new("value", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(TimestampMicrosecondArray::from(vec![
                    1_000_000, 2_000_000, 3_000_000, 4_000_000,
                ])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 15.0, 25.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "ts".to_string());
        cm.insert(Channel::Y, "value".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        let renderer = LineRenderer {
            axis: LineAxis::Y,
            scheme: Default::default(),
        };
        renderer.render(&mut scene, &batch, &cm, &scales, None);

        // Line renderer should produce stroke operations for 3 line segments (4 points).
        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "scene should have path tags after rendering 4-point line"
        );
    }

    // --- mark breadth: lineY / lineX ---

    /// A batch of `(g, x, y)` rows for the oriented-line tests.
    fn grouped_batch(rows: &[(&str, f64, f64)]) -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("g", DataType::Utf8, false),
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(
                    rows.iter().map(|r| r.0).collect::<Vec<_>>(),
                )),
                Arc::new(Float64Array::from(
                    rows.iter().map(|r| r.1).collect::<Vec<_>>(),
                )),
                Arc::new(Float64Array::from(
                    rows.iter().map(|r| r.2).collect::<Vec<_>>(),
                )),
            ],
        )
        .unwrap()
    }

    /// Render `batch` through a `LineRenderer` with `stroke` bound to `g`,
    /// over scales fixed by `domain_rows` so two batches share a mapping.
    fn render_lines(
        batch: &RecordBatch,
        domain_rows: &RecordBatch,
        axis: LineAxis,
        grouped: bool,
    ) -> Scene {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        if grouped {
            cm.insert(Channel::Stroke, "g".to_string());
        }
        let scales = infer_scales(domain_rows, &cm, (40.0, 600.0), (450.0, 20.0));
        let mut scene = Scene::new();
        LineRenderer {
            axis,
            scheme: Default::default(),
        }
        .render(&mut scene, batch, &cm, &scales, None);
        scene
    }

    #[test]
    fn line_y_draws_one_polyline_per_stroke_value_in_x_order() {
        // Three countries over five years, each series' rows shuffled.
        let ordered: Vec<(&str, f64, f64)> = [("a", 1), ("b", 2), ("c", 3)]
            .iter()
            .flat_map(|&(g, k)| (0..5).map(move |t| (g, t as f64, (t * k + k) as f64)))
            .collect();
        let mut shuffled = ordered.clone();
        shuffled.reverse();
        shuffled.swap(1, 7);

        let ordered_batch = grouped_batch(&ordered);
        let shuffled_batch = grouped_batch(&shuffled);
        let sorted = render_lines(&ordered_batch, &ordered_batch, LineAxis::Y, true);
        let unsorted = render_lines(&shuffled_batch, &ordered_batch, LineAxis::Y, true);

        // One path per series, not one path across all rows.
        assert_eq!(count_scene_paths(&sorted), 3);
        assert_eq!(count_scene_paths(&unsorted), 3);

        // The same geometry per series regardless of row order: joining in
        // increasing x is the renderer's job, not the data's.
        let lines = |scene: &Scene| {
            let mut segs = scene.encoding().path_data.clone();
            segs.sort_unstable();
            segs
        };
        assert_eq!(lines(&sorted), lines(&unsorted));

        // Without a stroke column the same rows are one series.
        let single = render_lines(&ordered_batch, &ordered_batch, LineAxis::Y, false);
        assert_eq!(count_scene_paths(&single), 1);
    }

    #[test]
    fn line_x_joins_points_in_increasing_y() {
        // x zig-zags while y rises, so only y order gives a clean polyline.
        let ordered = [
            ("a", 5.0, 0.0),
            ("a", 1.0, 1.0),
            ("a", 4.0, 2.0),
            ("a", 2.0, 3.0),
        ];
        let shuffled = [
            ("a", 4.0, 2.0),
            ("a", 5.0, 0.0),
            ("a", 2.0, 3.0),
            ("a", 1.0, 1.0),
        ];
        let ordered_batch = grouped_batch(&ordered);
        let shuffled_batch = grouped_batch(&shuffled);

        let by_y = render_lines(&ordered_batch, &ordered_batch, LineAxis::X, true);
        let by_y_shuffled = render_lines(&shuffled_batch, &ordered_batch, LineAxis::X, true);
        assert_eq!(count_scene_paths(&by_y), 1);
        assert_eq!(
            by_y.encoding().path_data,
            by_y_shuffled.encoding().path_data,
            "lineX order must not depend on row order"
        );

        // lineY over the same rows joins in x order, which is a different path.
        let by_x = render_lines(&ordered_batch, &ordered_batch, LineAxis::Y, true);
        assert_ne!(by_x.encoding().path_data, by_y.encoding().path_data);
    }

    #[test]
    fn line_y_splits_on_a_boolean_stroke_and_reads_a_date_x() {
        use arrow::array::{BooleanArray, Date32Array};
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Date32, false),
            Field::new("y", DataType::Float64, false),
            Field::new("g", DataType::Boolean, false),
        ]));
        // Two series of three points, interleaved and out of date order.
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Date32Array::from(vec![
                    19060, 19000, 19031, 19000, 19060, 19031,
                ])),
                Arc::new(Float64Array::from(vec![1.0, 5.0, 2.0, 9.0, 4.0, 6.5])),
                Arc::new(BooleanArray::from(vec![
                    true, true, true, false, false, false,
                ])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Stroke, "g".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        assert!(
            matches!(scales.get(Channel::Stroke), Some(Scale::Colour { categories, .. }) if categories.len() == 2),
            "a boolean stroke gets a two-category colour scale"
        );

        let mut scene = Scene::new();
        LineRenderer {
            axis: LineAxis::Y,
            scheme: Default::default(),
        }
        .render(&mut scene, &batch, &cm, &scales, None);
        // Two series; one tangled series would be a single path.
        assert_eq!(count_scene_paths(&scene), 2);
    }

    #[test]
    fn line_y_splits_on_an_integer_stroke_in_one_colour_per_value() {
        use arrow::array::Int32Array;
        // One line per year over three months, the rows interleaved.
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("g", DataType::Int32, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 1.0, 2.0, 2.0, 3.0, 3.0])),
                Arc::new(Float64Array::from(vec![5.0, 1.0, 6.0, 2.0, 4.0, 3.0])),
                Arc::new(Int32Array::from(vec![2023, 2024, 2023, 2024, 2023, 2024])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Stroke, "g".to_string());
        let (x_range, y_range) = ((40.0, 600.0), (450.0, 20.0));
        let renderer = LineRenderer {
            axis: LineAxis::Y,
            scheme: Default::default(),
        };
        let mut scales = infer_scales(&batch, &cm, x_range, y_range);
        renderer.augment_scales(&mut scales, &batch, &cm, x_range, y_range);

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        // Two series; one zigzag through all six rows would be a single path.
        assert_eq!(count_scene_paths(&scene), 2);
        let colours: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(colours.len(), 2, "one colour per year: {colours:?}");

        // A NaN first row falls back as a NULL does, rather than painting NaN.
        let nan = RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("x", DataType::Float64, false),
                Field::new("y", DataType::Float64, false),
                Field::new("g", DataType::Float64, false),
            ])),
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 1.0, 2.0])),
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0, 4.0])),
                Arc::new(Float64Array::from(vec![f64::NAN, f64::NAN, 1.0, 1.0])),
            ],
        )
        .unwrap();
        let mut scales = infer_scales(&nan, &cm, x_range, y_range);
        renderer.augment_scales(&mut scales, &nan, &cm, x_range, y_range);
        let mut scene = Scene::new();
        renderer.render(&mut scene, &nan, &cm, &scales, None);
        let fallback = StrokeColour::of(&scales, &cm, &nan).resolve(0);
        assert!(
            fallback.components.iter().all(|c| c.is_finite()),
            "{fallback:?}"
        );
        let words: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        let rgba = fallback.premultiply().to_rgba8();
        assert!(
            words.contains(&u32::from_le_bytes([rgba.r, rgba.g, rgba.b, rgba.a])),
            "the NaN series wears the fallback colour: {words:?}"
        );
    }

    #[test]
    fn line_and_line_y_lay_out_out_of_order_dates_in_time_order() {
        use arrow::array::Date32Array;
        let make = |days: Vec<i32>, ys: Vec<f64>| {
            let schema = Arc::new(Schema::new(vec![
                Field::new("x", DataType::Date32, false),
                Field::new("y", DataType::Float64, false),
            ]));
            RecordBatch::try_new(
                schema,
                vec![
                    Arc::new(Date32Array::from(days)),
                    Arc::new(Float64Array::from(ys)),
                ],
            )
            .unwrap()
        };
        let ordered = make(vec![19000, 19031, 19060], vec![1.0, 5.0, 2.0]);
        let shuffled = make(vec![19060, 19000, 19031], vec![2.0, 1.0, 5.0]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());

        // A non-banding mark over `DATE` infers a time scale spanning min..max.
        let scales = infer_scales(&shuffled, &cm, (40.0, 600.0), (450.0, 20.0));
        let Some(Scale::Time {
            domain_min_us,
            domain_max_us,
            ..
        }) = scales.get(Channel::X)
        else {
            panic!(
                "a line over DATE takes a time scale, got {:?}",
                scales.get(Channel::X)
            );
        };
        assert_eq!(
            (*domain_min_us, *domain_max_us),
            (
                crate::scale::date32_to_micros(19000).unwrap(),
                crate::scale::date32_to_micros(19060).unwrap(),
            )
        );

        // And both line kinds draw the shuffled rows exactly as the ordered ones.
        let registry = default_renderers();
        for kind in [MarkKind::Line, MarkKind::LineY] {
            let renderer = find_renderer(&registry, kind).expect("registered");
            let draw = |batch: &RecordBatch| {
                let mut scene = Scene::new();
                renderer.render(&mut scene, batch, &cm, &scales, None);
                scene.encoding().path_data.clone()
            };
            let (a, b) = (draw(&ordered), draw(&shuffled));
            assert!(!a.is_empty(), "{kind:?} draws on a date axis");
            assert_eq!(a, b, "{kind:?} must not depend on row order");
        }
    }

    #[test]
    fn line_honours_sort_and_reverse() {
        use brightfield_spec::layout::{MarkStyle, SortSpec};

        let batch = grouped_batch(&[("a", 1.0, 30.0), ("a", 2.0, 10.0), ("a", 3.0, 20.0)]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".into());
        cm.insert(Channel::Y, "y".into());
        let scales = infer_scales(&batch, &cm, (40.0, 400.0), (300.0, 20.0));

        cm.set_style(MarkStyle {
            reverse: true,
            ..MarkStyle::default()
        });
        let rev = super::line_series(LineAxis::Y, &batch, &cm, &scales).expect("series");
        let rev_rows: Vec<usize> = rev[0].iter().map(|(r, _)| *r).collect();
        assert_eq!(rev_rows, [2, 1, 0]);

        cm.set_style(MarkStyle {
            sort: Some(SortSpec::Channel {
                channel: "y".into(),
                descending: false,
            }),
            ..MarkStyle::default()
        });
        let by_y = super::line_series(LineAxis::Y, &batch, &cm, &scales).expect("series");
        let by_y_rows: Vec<usize> = by_y[0].iter().map(|(r, _)| *r).collect();
        assert_eq!(by_y_rows, [1, 2, 0]);

        cm.set_style(MarkStyle {
            sort: Some(SortSpec::None),
            reverse: false,
            ..MarkStyle::default()
        });
        let raw = super::line_series(LineAxis::Y, &batch, &cm, &scales).expect("series");
        let raw_rows: Vec<usize> = raw[0].iter().map(|(r, _)| *r).collect();
        assert_eq!(raw_rows, [0, 1, 2]);
    }
}

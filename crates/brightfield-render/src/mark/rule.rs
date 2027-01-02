//! Rule mark renderer (`ruleX` and `ruleY`).

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Line};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::marker::{MarkerInk, Markers};
use crate::paint::Paint;
use crate::scale::{merge_cell_extent, ScaleSet};

use super::outline::Outline;
use super::stack::{column_is_temporal, snap_interval};
use super::{
    column_as_f64, constant_ink, mark_side_insets, HighlightState, MarkRenderer, LINE_STROKE_WIDTH,
};

/// Which axis a rule is positioned on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RuleAxis {
    /// `ruleX`: vertical lines at each x position, spanning `y1`..`y2` or the
    /// full y-extent.
    X,
    /// `ruleY`: horizontal lines at each y position, spanning `x1`..`x2` or the
    /// full x-extent.
    Y,
}

/// Renders rule marks: thin straight lines positioned by one channel (a column
/// or literal, including inline scalar `data: [0]`), optionally bounded along
/// the perpendicular axis by `y1`/`y2` (`ruleX`) or `x1`/`x2` (`ruleY`), and
/// optionally decorated with markers.
pub struct RuleRenderer {
    /// Orientation — `X` for ruleX (verticals), `Y` for ruleY (horizontals).
    pub axis: RuleAxis,
}

/// One placed rule segment and its source row index.
pub(super) struct RuleSegment {
    pub(super) row: usize,
    pub(super) line: Line,
}

/// Optional bound channel along a rule's perpendicular span axis.
enum RuleBound {
    Unbound,
    Literal(f64),
    Column(Vec<Option<f64>>),
}

impl RuleBound {
    fn of(batch: &RecordBatch, channel_map: &ChannelMap, ch: Channel) -> Self {
        if let Some(col) = channel_map.get(ch) {
            Self::Column(column_as_f64(batch, col).unwrap_or_default())
        } else if let Some(lit) = channel_map.literal(ch) {
            Self::Literal(lit)
        } else {
            Self::Unbound
        }
    }

    fn is_bound(&self) -> bool {
        !matches!(self, Self::Unbound)
    }

    /// Resolve the bound for `row`: `Some(Some(v))` for a finite literal or
    /// non-null row value, `Some(None)` when a bound column holds `NULL`/missing
    /// or non-finite value (skip row), and `None` when the channel is unbound.
    fn at(&self, row: usize) -> Option<Option<f64>> {
        match self {
            Self::Unbound => None,
            Self::Literal(v) => Some(v.is_finite().then_some(*v)),
            Self::Column(vals) => Some(vals.get(row).copied().flatten().filter(|v| v.is_finite())),
        }
    }
}

/// Apply `(inset_lo, inset_hi)` to pixel span `(a, b)` while preserving the
/// segment's original direction (`a -> b`). Returns `None` when insets collapse
/// the segment.
#[allow(clippy::float_equality_without_abs)]
fn inset_span(a: f64, b: f64, inset_lo: f64, inset_hi: f64) -> Option<(f64, f64)> {
    if inset_lo == 0.0 && inset_hi == 0.0 {
        return Some((a, b));
    }
    let (lo, hi) = (a.min(b) + inset_lo, a.max(b) - inset_hi);
    if (hi - lo) < f64::EPSILON {
        return None;
    }
    Some(if a <= b { (lo, hi) } else { (hi, lo) })
}

/// Resolve each row's rule segment in plot-local pixels, shared between
/// [`RuleRenderer::render`] and `mark::drawn` so picking matches drawing.
pub(super) fn rule_segments(
    axis: RuleAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<RuleSegment>> {
    let (pos_channel, span_channel, lo_ch, hi_ch) = match axis {
        RuleAxis::X => (Channel::X, Channel::Y, Channel::Y1, Channel::Y2),
        RuleAxis::Y => (Channel::Y, Channel::X, Channel::X1, Channel::X2),
    };
    let pos_scale = scales.get(pos_channel)?;
    let span_scale = scales.get(span_channel)?;
    let (raw0, raw1) = scales.axis_run(span_channel)?;
    let (il, it, ir, ib) = mark_side_insets(channel_map);
    let (inset_lo, inset_hi) = match axis {
        RuleAxis::X => (it, ib),
        RuleAxis::Y => (il, ir),
    };
    let interval = channel_map.style().interval.as_ref();

    let lo_bound = RuleBound::of(batch, channel_map, lo_ch);
    let hi_bound = RuleBound::of(batch, channel_map, hi_ch);
    let has_explicit_bounds = lo_bound.is_bound() || hi_bound.is_bound();
    let span_interval = (!has_explicit_bounds)
        .then_some(interval)
        .flatten()
        .and_then(|iv| {
            if let Some(col) = channel_map.get(span_channel) {
                let is_time = column_is_temporal(batch, col);
                let vals = column_as_f64(batch, col)?;
                Some((iv, is_time, RuleBound::Column(vals)))
            } else {
                channel_map
                    .literal(span_channel)
                    .map(|lit| (iv, false, RuleBound::Literal(lit)))
            }
        });
    let has_column_bound = matches!(lo_bound, RuleBound::Column(_))
        || matches!(hi_bound, RuleBound::Column(_))
        || matches!(span_interval, Some((_, _, RuleBound::Column(_))));

    // Positions stay unsnapped: on `ruleX`/`ruleY`, `interval` expands the
    // perpendicular span channel into `(lo, hi)` bounds. When a literal
    // position pairs with any column bound or column interval span, emit one
    // entry per row so every row's segment is drawn.
    let positions: Vec<(usize, f64)> = if let Some(literal) = channel_map.literal(pos_channel) {
        let px = pos_scale.map_f64(literal);
        if !px.is_finite() {
            return None;
        }
        if has_column_bound {
            (0..batch.num_rows()).map(|row| (row, px)).collect()
        } else {
            vec![(0, px)]
        }
    } else if let Some(col) = channel_map.get(pos_channel) {
        let vals = column_as_f64(batch, col)?;
        vals.iter()
            .enumerate()
            .filter_map(|(row, v)| {
                let px = pos_scale.map_f64((*v)?);
                px.is_finite().then_some((row, px))
            })
            .collect()
    } else {
        return None;
    };

    let mut out = Vec::with_capacity(positions.len());
    for (row, p) in positions {
        let (a, b) = if has_explicit_bounds {
            let lo_px = match lo_bound.at(row) {
                Some(Some(v)) => span_scale.map_f64(v),
                Some(None) => continue,
                None => raw0,
            };
            let hi_px = match hi_bound.at(row) {
                Some(Some(v)) => span_scale.map_f64(v),
                Some(None) => continue,
                None => raw1,
            };
            if !lo_px.is_finite() || !hi_px.is_finite() {
                continue;
            }
            (lo_px, hi_px)
        } else if let Some((iv, is_time, span_bound)) = &span_interval {
            let Some(Some(v)) = span_bound.at(row) else {
                continue;
            };
            let Some((lo, hi)) = snap_interval(v, *is_time, iv) else {
                continue;
            };
            let (lo_px, hi_px) = (span_scale.map_f64(lo), span_scale.map_f64(hi));
            if !lo_px.is_finite() || !hi_px.is_finite() {
                continue;
            }
            (lo_px, hi_px)
        } else {
            (raw0, raw1)
        };
        let Some((s0, s1)) = inset_span(a, b, inset_lo, inset_hi) else {
            if has_explicit_bounds || span_interval.is_some() {
                continue;
            }
            return Some(Vec::new());
        };
        let line = match axis {
            RuleAxis::X => Line::new((p, s0), (p, s1)),
            RuleAxis::Y => Line::new((s0, p), (s1, p)),
        };
        out.push(RuleSegment { row, line });
    }
    Some(out)
}

/// Draw `markers` on the straight `line` of `row`, in the line's colour and the
/// page's.
pub(super) fn draw_line_markers(
    scene: &mut Scene,
    paint: &Paint,
    markers: &Markers,
    line: &Line,
    row: usize,
    (colour, page): (Color, Color),
) {
    if markers.is_empty() {
        return;
    }
    let mut path = BezPath::new();
    path.move_to(line.p0);
    path.line_to(line.p1);
    let line_ink = paint.marker_colour(colour, row);
    let page_ink = paint.marker_colour(page, row);
    let of = |ink| match ink {
        MarkerInk::Line => line_ink,
        MarkerInk::Page => page_ink,
    };
    for marker in markers.shapes(&path, paint.width(row)) {
        paint.draw_marker(
            scene,
            &marker,
            marker.fill.map(of),
            marker.stroke.map(|(ink, _)| of(ink)),
        );
    }
}

impl MarkRenderer for RuleRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let Some(segments) = rule_segments(self.axis, batch, channel_map, scales) else {
            return;
        };

        let paint = Paint::of(channel_map, batch, kurbo::Stroke::new(LINE_STROKE_WIDTH));
        let by_row = channel_map
            .has(Channel::Stroke)
            .then(|| Outline::or_fill(scales, channel_map, batch));
        let style = channel_map.style();
        let markers = Markers {
            start: style.marker_start,
            mid: style.marker_mid,
            end: style.marker_end,
        };
        let page = scales.ink().background;

        for RuleSegment { row, line } in segments {
            let colour = by_row.as_ref().map_or_else(
                || constant_ink(channel_map, scales.ink()),
                |stroke| stroke.colour(row),
            );
            paint.stroke(scene, row, &line, colour);
            draw_line_markers(scene, &paint, &markers, &line, row, (colour, page));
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
        let (span_ch, lo_ch, hi_ch, range) = match self.axis {
            RuleAxis::X => (Channel::Y, Channel::Y1, Channel::Y2, y_range),
            RuleAxis::Y => (Channel::X, Channel::X1, Channel::X2, x_range),
        };
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut has_explicit = false;
        for ch in [lo_ch, hi_ch] {
            if let Some(col) = channel_map.get(ch) {
                has_explicit = true;
                if let Some(vals) = column_as_f64(batch, col) {
                    for v in vals.into_iter().flatten().filter(|v| v.is_finite()) {
                        min = min.min(v);
                        max = max.max(v);
                    }
                }
            } else if let Some(lit) = channel_map.literal(ch) {
                has_explicit = true;
                if lit.is_finite() {
                    min = min.min(lit);
                    max = max.max(lit);
                }
            }
        }
        if !has_explicit {
            if let Some(iv) = channel_map.style().interval.as_ref() {
                if let Some(col) = channel_map.get(span_ch) {
                    let is_time = column_is_temporal(batch, col);
                    if let Some(vals) = column_as_f64(batch, col) {
                        for v in vals.into_iter().flatten() {
                            if let Some((lo, hi)) = snap_interval(v, is_time, iv) {
                                min = min.min(lo);
                                max = max.max(hi);
                            }
                        }
                    }
                } else if let Some(lit) = channel_map.literal(span_ch) {
                    if let Some((lo, hi)) = snap_interval(lit, false, iv) {
                        min = min.min(lo);
                        max = max.max(hi);
                    }
                }
            }
        }
        if min.is_finite() && max.is_finite() {
            merge_cell_extent(scales, span_ch, min, max, range);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::Float64Array;
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use brightfield_spec::layout::{Interval, MarkStyle, Marker};
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::infer_scales;

    use super::super::count_scene_paths;
    use super::{MarkRenderer, RuleAxis, RuleRenderer};

    #[test]
    fn rule_renderer_literal_y_draws_one_line() {
        let schema = Arc::new(Schema::new(vec![Field::new("x", DataType::Float64, false)]));
        let batch = RecordBatch::try_new(
            schema,
            vec![Arc::new(Float64Array::from(vec![0.0, 1.0, 2.0, 3.0]))],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert_literal(Channel::Y, 5.0);

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        assert!(scales.get(Channel::Y).is_some());

        let mut scene = Scene::new();
        RuleRenderer { axis: RuleAxis::Y }.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 1);
    }

    #[test]
    fn rule_renderer_column_x_draws_one_per_row() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("t", DataType::Float64, false),
            Field::new("v", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "t".to_string());
        cm.insert(Channel::Y, "v".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let mut scene = Scene::new();
        RuleRenderer { axis: RuleAxis::X }.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 3);
    }

    #[test]
    fn rule_renderer_needs_perpendicular_scale() {
        let schema = Arc::new(Schema::new(vec![Field::new("z", DataType::Float64, false)]));
        let batch =
            RecordBatch::try_new(schema, vec![Arc::new(Float64Array::from(vec![1.0]))]).unwrap();
        let mut cm = ChannelMap::new();
        cm.insert_literal(Channel::Y, 5.0);
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let mut scene = Scene::new();
        RuleRenderer { axis: RuleAxis::Y }.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 0);
    }

    #[test]
    fn rule_supports_spans_markers_and_interval() {
        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.5, 4.2])) as arrow::array::ArrayRef,
            ),
            ("y1", Arc::new(Float64Array::from(vec![10.0, 15.0]))),
            ("y2", Arc::new(Float64Array::from(vec![30.0, 40.0]))),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".into());
        cm.insert(Channel::Y1, "y1".into());
        cm.insert(Channel::Y2, "y2".into());
        cm.set_style(MarkStyle {
            marker_start: Some(Marker::Dot),
            marker_end: Some(Marker::Arrow),
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        let mut scales = infer_scales(&batch, &cm, (40.0, 400.0), (300.0, 20.0));
        let rule_x = RuleRenderer { axis: RuleAxis::X };
        rule_x.augment_scales(&mut scales, &batch, &cm, (40.0, 400.0), (300.0, 20.0));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_min(), Some(10.0));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_max(), Some(40.0));

        let segs = super::rule_segments(RuleAxis::X, &batch, &cm, &scales).expect("segs");
        assert_eq!(segs.len(), 2);
        let x_scale = scales.get(Channel::X).unwrap();
        // `pos_channel` stays unsnapped when explicit `y1`/`y2` bounds are set.
        assert!((segs[0].line.p0.x - x_scale.map_f64(1.5)).abs() < 1e-6);
        assert!((segs[1].line.p0.x - x_scale.map_f64(4.2)).abs() < 1e-6);

        let mut scene = Scene::new();
        rule_x.render(&mut scene, &batch, &cm, &scales, None);
        // Two stroked segments plus two markers on each segment.
        assert_eq!(count_scene_paths(&scene), 6);
    }

    #[test]
    fn rule_x_interval_expands_perpendicular_y_span_and_leaves_x_unsnapped() {
        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.5, 4.2])) as arrow::array::ArrayRef,
            ),
            ("y", Arc::new(Float64Array::from(vec![10.5, 15.2]))),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".into());
        cm.insert(Channel::Y, "y".into());
        cm.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        let mut scales = infer_scales(&batch, &cm, (40.0, 400.0), (300.0, 20.0));
        let rule_x = RuleRenderer { axis: RuleAxis::X };
        rule_x.augment_scales(&mut scales, &batch, &cm, (40.0, 400.0), (300.0, 20.0));
        let x_scale = scales.get(Channel::X).unwrap();
        let y_scale = scales.get(Channel::Y).unwrap();
        assert_eq!(y_scale.domain_min(), Some(10.0));
        assert_eq!(y_scale.domain_max(), Some(16.0));

        let segs = super::rule_segments(RuleAxis::X, &batch, &cm, &scales).expect("segs");
        assert_eq!(segs.len(), 2);
        assert!((segs[0].line.p0.x - x_scale.map_f64(1.5)).abs() < 1e-6);
        assert!((segs[0].line.p0.y - y_scale.map_f64(10.0)).abs() < 1e-6);
        assert!((segs[0].line.p1.y - y_scale.map_f64(12.0)).abs() < 1e-6);
        assert!((segs[1].line.p0.x - x_scale.map_f64(4.2)).abs() < 1e-6);
        assert!((segs[1].line.p0.y - y_scale.map_f64(14.0)).abs() < 1e-6);
        assert!((segs[1].line.p1.y - y_scale.map_f64(16.0)).abs() < 1e-6);
    }

    #[test]
    fn rule_segments_skip_null_bound_allow_empty_literal_bounds_and_preserve_direction() {
        // 1. Null `y1` in a bound column skips that row instead of falling back to raw0.
        let null_batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.0, 2.0])) as arrow::array::ArrayRef,
            ),
            ("y1", Arc::new(Float64Array::from(vec![None, Some(10.0)]))),
            (
                "y2",
                Arc::new(Float64Array::from(vec![Some(20.0), Some(30.0)])),
            ),
        ])
        .expect("null_batch");
        let mut null_cm = ChannelMap::new();
        null_cm.insert(Channel::X, "x".into());
        null_cm.insert(Channel::Y1, "y1".into());
        null_cm.insert(Channel::Y2, "y2".into());
        let mut null_scales = infer_scales(&null_batch, &null_cm, (40.0, 400.0), (300.0, 20.0));
        RuleRenderer { axis: RuleAxis::X }.augment_scales(
            &mut null_scales,
            &null_batch,
            &null_cm,
            (40.0, 400.0),
            (300.0, 20.0),
        );
        let segs =
            super::rule_segments(RuleAxis::X, &null_batch, &null_cm, &null_scales).expect("segs");
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].row, 1);

        // 2. Empty batch with literal `x`, `y1`, `y2` still draws the literal segment.
        let empty = RecordBatch::new_empty(Arc::new(Schema::new(vec![Field::new(
            "unused",
            DataType::Float64,
            true,
        )])));
        let mut lit_cm = ChannelMap::new();
        lit_cm.insert_literal(Channel::X, 5.0);
        lit_cm.insert_literal(Channel::Y1, 2.0);
        lit_cm.insert_literal(Channel::Y2, 7.0);
        let mut lit_scales = infer_scales(&empty, &lit_cm, (40.0, 400.0), (300.0, 20.0));
        RuleRenderer { axis: RuleAxis::X }.augment_scales(
            &mut lit_scales,
            &empty,
            &lit_cm,
            (40.0, 400.0),
            (300.0, 20.0),
        );
        let lit_segs =
            super::rule_segments(RuleAxis::X, &empty, &lit_cm, &lit_scales).expect("lit segs");
        assert_eq!(lit_segs.len(), 1);
        let y_s = lit_scales.get(Channel::Y).unwrap();
        assert!((lit_segs[0].line.p0.y - y_s.map_f64(2.0)).abs() < 1e-6);
        assert!((lit_segs[0].line.p1.y - y_s.map_f64(7.0)).abs() < 1e-6);

        // 3. `y1 < y2` (upward on screen because y-range is 300 -> 20) keeps `p0 -> p1`
        // direction after `insetTop > 0` so `markerEnd: arrow` points upward.
        let dir_batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![5.0])) as arrow::array::ArrayRef,
            ),
            ("y1", Arc::new(Float64Array::from(vec![2.0]))),
            ("y2", Arc::new(Float64Array::from(vec![8.0]))),
        ])
        .expect("dir_batch");
        let mut dir_cm = ChannelMap::new();
        dir_cm.insert(Channel::X, "x".into());
        dir_cm.insert(Channel::Y1, "y1".into());
        dir_cm.insert(Channel::Y2, "y2".into());
        dir_cm.set_style(MarkStyle {
            inset_top: Some(5.0),
            marker_end: Some(Marker::Arrow),
            ..MarkStyle::default()
        });
        let mut dir_scales = infer_scales(&dir_batch, &dir_cm, (40.0, 400.0), (300.0, 20.0));
        RuleRenderer { axis: RuleAxis::X }.augment_scales(
            &mut dir_scales,
            &dir_batch,
            &dir_cm,
            (40.0, 400.0),
            (300.0, 20.0),
        );
        let dir_segs =
            super::rule_segments(RuleAxis::X, &dir_batch, &dir_cm, &dir_scales).expect("dir segs");
        assert_eq!(dir_segs.len(), 1);
        assert!(
            dir_segs[0].line.p0.y > dir_segs[0].line.p1.y,
            "y1=2 sits lower on screen than y2=8 after insetTop: {:?}",
            dir_segs[0].line
        );
        let mut scene = Scene::new();
        RuleRenderer { axis: RuleAxis::X }.render(
            &mut scene,
            &dir_batch,
            &dir_cm,
            &dir_scales,
            None,
        );
        assert_eq!(count_scene_paths(&scene), 2);
    }

    #[test]
    fn inline_rule_y_zero_and_dataless_rule_x_param_run_end_to_end() {
        use brightfield_engine::{concat_batches, Engine};
        use brightfield_spec::analysis::analyse_spec;
        use brightfield_spec::{parse_spec, Format};
        use brightfield_sql::{collect_marks, plot_of_each_mark};

        use crate::scale::infer_scales_multi;

        // `ruleY` with inline `data: [0]` pulls y-scale down to 0.
        let yaml_y = "data:\n  pts: [{ x: 1, y: 10 }, { x: 2, y: 20 }]\n\
plot:\n  - mark: dot\n    data: { from: pts }\n    x: x\n    y: y\n  - mark: ruleY\n    data: [0]\n";
        let spec_y = parse_spec(yaml_y, Format::Yaml).expect("parses").spec;
        let analysis_y = analyse_spec(&spec_y).expect("analyses");
        let mut session_y = Engine::new()
            .load_spec(spec_y.clone(), analysis_y, None)
            .expect("loads")
            .session;
        let batches_y: Vec<RecordBatch> = session_y
            .execute_all()
            .into_iter()
            .map(|r| concat_batches(r.expect("exec")).expect("batch"))
            .collect();
        let marks_y = collect_marks(&spec_y);
        let plots_y = plot_of_each_mark(&spec_y);
        let maps_y: Vec<ChannelMap> = marks_y
            .iter()
            .zip(&plots_y)
            .map(|(m, p)| ChannelMap::from_mark_in_spec(m, *p, &spec_y.params))
            .collect();
        let entries_y: Vec<_> = batches_y.iter().zip(&maps_y).collect();
        let scales_y = infer_scales_multi(&entries_y, (40.0, 400.0), (300.0, 20.0));
        assert_eq!(scales_y.get(Channel::Y).unwrap().domain_min(), Some(0.0));
        assert_eq!(scales_y.get(Channel::Y).unwrap().domain_max(), Some(20.0));
        let mut scene_y = Scene::new();
        RuleRenderer { axis: RuleAxis::Y }.render(
            &mut scene_y,
            &batches_y[1],
            &maps_y[1],
            &scales_y,
            None,
        );
        assert_eq!(count_scene_paths(&scene_y), 1);

        // Dataless `ruleX` with a date `$point` param lowers and draws cleanly.
        let yaml_x = "params:\n  point: { date: '2013-05-13' }\n\
data:\n  pts: [{ d: '2013-05-01', v: 1.0 }, { d: '2013-05-20', v: 2.0 }]\n\
plot:\n  - mark: lineY\n    data: { from: pts }\n    x: { sql: CAST(d AS DATE) }\n    y: v\n  - mark: ruleX\n    x: $point\n";
        let spec_x = parse_spec(yaml_x, Format::Yaml).expect("parses").spec;
        let analysis_x = analyse_spec(&spec_x).expect("analyses");
        let mut session_x = Engine::new()
            .load_spec(spec_x.clone(), analysis_x, None)
            .expect("loads")
            .session;
        let batches_x: Vec<RecordBatch> = session_x
            .execute_all()
            .into_iter()
            .map(|r| concat_batches(r.expect("exec")).expect("batch"))
            .collect();
        let marks_x = collect_marks(&spec_x);
        let plots_x = plot_of_each_mark(&spec_x);
        let maps_x: Vec<ChannelMap> = marks_x
            .iter()
            .zip(&plots_x)
            .map(|(m, p)| ChannelMap::from_mark_in_spec(m, *p, &spec_x.params))
            .collect();
        let entries_x: Vec<_> = batches_x.iter().zip(&maps_x).collect();
        let scales_x = infer_scales_multi(&entries_x, (40.0, 400.0), (300.0, 20.0));
        let mut scene_x = Scene::new();
        RuleRenderer { axis: RuleAxis::X }.render(
            &mut scene_x,
            &batches_x[1],
            &maps_x[1],
            &scales_x,
            None,
        );
        assert_eq!(count_scene_paths(&scene_x), 1);

        // Dataless `ruleX` with a numeric `$point` param also draws cleanly.
        let yaml_num = "params:\n  point: 5\n\
data:\n  pts: [{ x: 1, y: 1 }, { x: 10, y: 2 }]\n\
plot:\n  - mark: dot\n    data: { from: pts }\n    x: x\n    y: y\n  - mark: ruleX\n    x: $point\n";
        let spec_num = parse_spec(yaml_num, Format::Yaml).expect("parses").spec;
        let analysis_num = analyse_spec(&spec_num).expect("analyses");
        let mut session_num = Engine::new()
            .load_spec(spec_num.clone(), analysis_num, None)
            .expect("loads")
            .session;
        let batches_num: Vec<RecordBatch> = session_num
            .execute_all()
            .into_iter()
            .map(|r| concat_batches(r.expect("exec")).expect("batch"))
            .collect();
        let marks_num = collect_marks(&spec_num);
        let plots_num = plot_of_each_mark(&spec_num);
        let maps_num: Vec<ChannelMap> = marks_num
            .iter()
            .zip(&plots_num)
            .map(|(m, p)| ChannelMap::from_mark_in_spec(m, *p, &spec_num.params))
            .collect();
        let entries_num: Vec<_> = batches_num.iter().zip(&maps_num).collect();
        let scales_num = infer_scales_multi(&entries_num, (40.0, 400.0), (300.0, 20.0));
        let mut scene_num = Scene::new();
        RuleRenderer { axis: RuleAxis::X }.render(
            &mut scene_num,
            &batches_num[1],
            &maps_num[1],
            &scales_num,
            None,
        );
        assert_eq!(count_scene_paths(&scene_num), 1);
    }

    #[test]
    fn rule_y_literal_position_with_column_bounds_draws_every_non_null_row() {
        let batch = RecordBatch::try_from_iter([
            (
                "start",
                Arc::new(Float64Array::from(vec![None, Some(1.0), Some(4.0)]))
                    as arrow::array::ArrayRef,
            ),
            (
                "end",
                Arc::new(Float64Array::from(vec![Some(2.0), Some(3.0), Some(6.0)])),
            ),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert_literal(Channel::Y, 0.0);
        cm.insert(Channel::X1, "start".into());
        cm.insert(Channel::X2, "end".into());

        let mut scales = infer_scales(&batch, &cm, (40.0, 400.0), (300.0, 20.0));
        let rule_y = RuleRenderer { axis: RuleAxis::Y };
        rule_y.augment_scales(&mut scales, &batch, &cm, (40.0, 400.0), (300.0, 20.0));

        let segs = super::rule_segments(RuleAxis::Y, &batch, &cm, &scales).expect("segs");
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].row, 1);
        assert_eq!(segs[1].row, 2);

        let mut scene = Scene::new();
        rule_y.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 2);

        let elements = crate::mark::drawn::elements(
            brightfield_spec::vocab::MarkKind::RuleY,
            &batch,
            &cm,
            &scales,
        );
        let rows: Vec<usize> = elements.into_iter().map(|el| el.row).collect();
        assert_eq!(rows, vec![1, 2]);
    }
}

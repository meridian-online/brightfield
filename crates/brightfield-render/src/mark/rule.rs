//! Rule mark renderer (`ruleX` and `ruleY`).

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Line};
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

/// Resolve each row's rule segment in plot-local pixels, shared between
/// [`RuleRenderer::render`] and `mark::drawn` so picking matches drawing.
#[allow(clippy::float_equality_without_abs)]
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
    let (raw0, raw1) = (span_scale.range_start(), span_scale.range_end());
    let (il, it, ir, ib) = mark_side_insets(channel_map);
    let (inset_lo, inset_hi) = match axis {
        RuleAxis::X => (it, ib),
        RuleAxis::Y => (il, ir),
    };
    let style = channel_map.style();
    let interval = style.interval.as_ref();

    // Positions in pixels: a literal constant (one rule) or a column value per row.
    let positions: Vec<(usize, f64)> = if let Some(literal) = channel_map.literal(pos_channel) {
        let v = interval.map_or(Some(literal), |iv| {
            snap_interval(literal, false, iv).map(|(lo, _)| lo)
        })?;
        vec![(0, pos_scale.map_f64(v))]
    } else if let Some(col) = channel_map.get(pos_channel) {
        let is_time = column_is_temporal(batch, col);
        let vals = column_as_f64(batch, col)?;
        vals.iter()
            .enumerate()
            .filter_map(|(row, v)| {
                let raw = (*v)?;
                let snapped = interval.map_or(Some(raw), |iv| {
                    snap_interval(raw, is_time, iv).map(|(lo, _)| lo)
                })?;
                let px = pos_scale.map_f64(snapped);
                px.is_finite().then_some((row, px))
            })
            .collect()
    } else {
        return None;
    };

    let bound = |ch: Channel| -> Option<Vec<Option<f64>>> {
        if let Some(col) = channel_map.get(ch) {
            column_as_f64(batch, col)
        } else {
            channel_map
                .literal(ch)
                .map(|lit| vec![Some(lit); batch.num_rows()])
        }
    };
    let lo_vals = bound(lo_ch);
    let hi_vals = bound(hi_ch);
    let has_span_bounds = lo_vals.is_some() || hi_vals.is_some();

    let mut out = Vec::with_capacity(positions.len());
    for (row, p) in positions {
        let (s0, s1) = if has_span_bounds {
            let lo_px = lo_vals
                .as_ref()
                .and_then(|vals| vals.get(row).copied().flatten())
                .map_or(raw0, |v| span_scale.map_f64(v));
            let hi_px = hi_vals
                .as_ref()
                .and_then(|vals| vals.get(row).copied().flatten())
                .map_or(raw1, |v| span_scale.map_f64(v));
            if !lo_px.is_finite() || !hi_px.is_finite() {
                continue;
            }
            if inset_lo == 0.0 && inset_hi == 0.0 {
                (lo_px, hi_px)
            } else {
                let (lo, hi) = (lo_px.min(hi_px) + inset_lo, lo_px.max(hi_px) - inset_hi);
                if (hi - lo) < f64::EPSILON {
                    continue;
                }
                (lo, hi)
            }
        } else if inset_lo == 0.0 && inset_hi == 0.0 {
            (raw0, raw1)
        } else {
            let (lo, hi) = (raw0.min(raw1) + inset_lo, raw0.max(raw1) - inset_hi);
            if (hi - lo) < f64::EPSILON {
                return Some(Vec::new());
            }
            (lo, hi)
        };
        let line = match axis {
            RuleAxis::X => Line::new((p, s0), (p, s1)),
            RuleAxis::Y => Line::new((s0, p), (s1, p)),
        };
        out.push(RuleSegment { row, line });
    }
    Some(out)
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
            if !markers.is_empty() {
                let mut path = BezPath::new();
                path.move_to(line.p0);
                path.line_to(line.p1);
                let width = paint.width(row);
                let line_ink = paint.marker_colour(colour, row);
                let page_ink = paint.marker_colour(page, row);
                let of = |ink| match ink {
                    MarkerInk::Line => line_ink,
                    MarkerInk::Page => page_ink,
                };
                for marker in markers.shapes(&path, width) {
                    paint.draw_marker(
                        scene,
                        &marker,
                        marker.fill.map(of),
                        marker.stroke.map(|(ink, _)| of(ink)),
                    );
                }
            }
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
        for ch in [lo_ch, hi_ch] {
            if let Some(col) = channel_map.get(ch) {
                if let Some(vals) = column_as_f64(batch, col) {
                    for v in vals.into_iter().flatten().filter(|v| v.is_finite()) {
                        min = min.min(v);
                        max = max.max(v);
                    }
                }
            } else if let Some(lit) = channel_map.literal(ch) {
                if lit.is_finite() {
                    min = min.min(lit);
                    max = max.max(lit);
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
        assert!((segs[0].line.p0.x - x_scale.map_f64(0.0)).abs() < 1e-6);
        assert!((segs[1].line.p0.x - x_scale.map_f64(4.0)).abs() < 1e-6);

        let mut scene = Scene::new();
        rule_x.render(&mut scene, &batch, &cm, &scales, None);
        // Two stroked segments plus two markers on each segment.
        assert_eq!(count_scene_paths(&scene), 6);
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
}

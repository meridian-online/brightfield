//! Error bar mark renderer (`errorbarX` and `errorbarY`).

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Line, Stroke};
use vello::Scene;

use crate::channel::{Channel, ChannelMap, ERRORBAR_AVG_COL, ERRORBAR_SE_COL};
use crate::marker::{MarkerInk, Markers};
use crate::paint::Paint;
use crate::scale::{merge_linear_scale, ScaleSet};

use super::outline::Outline;
use super::{
    column_as_f64, constant_ink, position_keys, resolve_position, HighlightState, MarkRenderer,
    LINE_STROKE_WIDTH,
};

/// Orientation of an error bar mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorbarAxis {
    /// `errorbarX`: horizontal intervals along `x` at each `y` position.
    X,
    /// `errorbarY`: vertical intervals along `y` at each `x` position.
    Y,
}

/// Renders error bars from `ErrorbarLowerer` batches containing `__avg__`,
/// `__se__`, and group columns. The confidence level `ci` is resolved at draw
/// time so changing a `$ci` slider updates interval widths without re-querying.
#[derive(Debug, Clone, Copy)]
pub struct ErrorbarRenderer {
    /// Orientation: `X` for `errorbarX` (horizontal), `Y` for `errorbarY` (vertical).
    pub axis: ErrorbarAxis,
}

/// One placed error-bar segment and its source row index.
pub(super) struct ErrorbarSegment {
    pub(super) row: usize,
    pub(super) line: Line,
}

/// Inverse standard normal CDF (Acklam's rational approximation).
///
/// Relative error is below `1.15e-9` across `(0, 1)`. Returns `0.0` at `p = 0.5`
/// and `1.959963984540054` at `p = 0.975`.
pub(crate) fn normal_quantile(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
    ];
    const P_LOW: f64 = 0.02425;
    const P_HIGH: f64 = 1.0 - P_LOW;

    if !p.is_finite() {
        return f64::NAN;
    }
    if p <= 0.0 {
        return f64::NEG_INFINITY;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= P_HIGH {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// Effective confidence level in `[0, 1)`, defaulting to `0.95`.
///
/// `ci: 0` yields `normal_quantile(0.5) == 0.0`, producing a zero-width
/// interval `[avg, avg]`.
fn errorbar_ci(channel_map: &ChannelMap) -> f64 {
    channel_map
        .style()
        .ci
        .filter(|c| c.is_finite() && (0.0..1.0).contains(c))
        .unwrap_or(0.95)
}

/// Compute `(row, lo, hi)` intervals in data space for each valid row.
///
/// Rows with missing or non-finite `__avg__`, or non-finite `__se__`, are
/// skipped. A null `__se__` (which DuckDB emits for `COUNT == 1`) is treated
/// as `0.0` so single-sample groups draw cleanly without NaN.
fn errorbar_intervals(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<Vec<(usize, f64, f64)>> {
    let avgs = column_as_f64(batch, ERRORBAR_AVG_COL)?;
    let ses = column_as_f64(batch, ERRORBAR_SE_COL)?;
    let z = normal_quantile((1.0 + errorbar_ci(channel_map)) / 2.0);
    if !z.is_finite() {
        return None;
    }
    let mut out = Vec::with_capacity(batch.num_rows());
    for row in 0..batch.num_rows() {
        let Some(avg) = avgs[row].filter(|v| v.is_finite()) else {
            continue;
        };
        let se = match ses[row] {
            Some(v) if v.is_finite() => v.max(0.0),
            Some(_) => continue,
            None => 0.0,
        };
        let half = z * se;
        let (lo, hi) = (avg - half, avg + half);
        if lo.is_finite() && hi.is_finite() {
            out.push((row, lo, hi));
        }
    }
    Some(out)
}

/// Resolve each row's error-bar segment in plot-local pixels, shared between
/// [`ErrorbarRenderer::render`] and `mark::drawn` so picking matches drawing.
pub(super) fn errorbar_segments(
    axis: ErrorbarAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<ErrorbarSegment>> {
    let (value_ch, cross_ch) = match axis {
        ErrorbarAxis::X => (Channel::X, Channel::Y),
        ErrorbarAxis::Y => (Channel::Y, Channel::X),
    };
    let value_scale = scales.get(value_ch)?;
    let cross_scale = scales.get(cross_ch);
    let cross_col = channel_map.get(cross_ch);
    let cross_nums = cross_col
        .zip(cross_scale)
        .and_then(|(col, _)| column_as_f64(batch, col));
    let cross_keys = cross_col
        .zip(cross_scale)
        .and_then(|(col, scale)| position_keys(batch, col, scale));
    let cross_mid = cross_scale
        .and_then(|_| scales.axis_run(cross_ch))
        .map(|(a, b)| f64::midpoint(a, b))
        .or_else(|| {
            scales.plot_frame().map(|(x0, x1, y0, y1)| match axis {
                ErrorbarAxis::X => f64::midpoint(y0, y1),
                ErrorbarAxis::Y => f64::midpoint(x0, x1),
            })
        })?;

    let intervals = errorbar_intervals(batch, channel_map)?;
    let mut out = Vec::with_capacity(intervals.len());
    for (row, lo, hi) in intervals {
        let cross_px = match (cross_col, cross_scale) {
            (Some(_), Some(scale)) => {
                let Some(pos) = resolve_position(
                    scale,
                    cross_nums.as_ref().and_then(|v| v[row]),
                    cross_keys.as_ref().and_then(|v| v[row].as_deref()),
                ) else {
                    continue;
                };
                pos
            }
            (Some(_), None) => continue,
            (None, _) => cross_mid,
        };
        let (lo_px, hi_px) = (value_scale.map_f64(lo), value_scale.map_f64(hi));
        if !cross_px.is_finite() || !lo_px.is_finite() || !hi_px.is_finite() {
            continue;
        }
        let line = match axis {
            ErrorbarAxis::X => Line::new((lo_px, cross_px), (hi_px, cross_px)),
            ErrorbarAxis::Y => Line::new((cross_px, lo_px), (cross_px, hi_px)),
        };
        out.push(ErrorbarSegment { row, line });
    }
    Some(out)
}

impl MarkRenderer for ErrorbarRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let Some(segments) = errorbar_segments(self.axis, batch, channel_map, scales) else {
            return;
        };
        let paint = Paint::of(channel_map, batch, Stroke::new(LINE_STROKE_WIDTH));
        let by_row = (channel_map.has(Channel::Stroke) || channel_map.has(Channel::Fill))
            .then(|| Outline::or_fill(scales, channel_map, batch));
        let constant = constant_ink(channel_map, scales.ink());
        let style = channel_map.style();
        let markers = Markers {
            start: style.marker_start,
            mid: style.marker_mid,
            end: style.marker_end,
        };
        let page = scales.ink().background;

        for ErrorbarSegment { row, line } in segments {
            let colour = by_row
                .as_ref()
                .map_or(constant, |stroke| stroke.colour(row));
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
        let Some(intervals) = errorbar_intervals(batch, channel_map) else {
            return;
        };
        let (value_ch, range) = match self.axis {
            ErrorbarAxis::X => (Channel::X, x_range),
            ErrorbarAxis::Y => (Channel::Y, y_range),
        };
        let is_log = matches!(scales.get(value_ch), Some(crate::scale::Scale::Log { .. }));
        let (min, max) = intervals.into_iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(lo_acc, hi_acc), (_, lo, hi)| {
                let mut acc = (lo_acc, hi_acc);
                for v in [lo, hi] {
                    if v.is_finite() && (!is_log || v > 0.0) {
                        acc = (acc.0.min(v), acc.1.max(v));
                    }
                }
                acc
            },
        );
        if min.is_finite() && max.is_finite() {
            merge_linear_scale(scales, value_ch, min, max, range);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Float64Array, StringArray};
    use arrow::record_batch::RecordBatch;
    use brightfield_spec::layout::{MarkStyle, Marker};
    use vello::Scene;

    use super::super::count_scene_paths;
    use super::*;
    use crate::scale::infer_scales;

    #[test]
    fn normal_quantile_matches_standard_values() {
        let cases = [
            (0.5, 0.0),
            (0.75, 0.674_489_750_196_081_7),
            (0.95, 1.644_853_626_951_472_2),
            (0.975, 1.959_963_984_540_054),
            (0.995, 2.575_829_303_548_900_4),
            (0.025, -1.959_963_984_540_054),
            (0.005, -2.575_829_303_548_900_4),
        ];
        for (p, want) in cases {
            let got = normal_quantile(p);
            assert!(
                (got - want).abs() < 1e-8,
                "normal_quantile({p}) = {got}, want {want}"
            );
        }
    }

    #[test]
    fn errorbar_handles_single_sample_skips_invalid_and_draws_markers() {
        let batch = RecordBatch::try_from_iter([
            (
                "cat",
                Arc::new(StringArray::from(vec!["a", "b", "c", "d"])) as ArrayRef,
            ),
            (
                ERRORBAR_AVG_COL,
                Arc::new(Float64Array::from(vec![
                    Some(10.0),
                    Some(20.0),
                    None,
                    Some(f64::NAN),
                ])),
            ),
            (
                ERRORBAR_SE_COL,
                Arc::new(Float64Array::from(vec![
                    Some(1.0),
                    None, // count == 1
                    Some(1.0),
                    Some(1.0),
                ])),
            ),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, ERRORBAR_AVG_COL.to_string());
        cm.insert(Channel::Y, "cat".to_string());
        cm.set_style(MarkStyle {
            ci: Some(0.95),
            marker_start: Some(Marker::Tick),
            marker_end: Some(Marker::Tick),
            ..MarkStyle::default()
        });
        let mut scales = infer_scales(&batch, &cm, (40.0, 440.0), (300.0, 20.0));
        let renderer = ErrorbarRenderer {
            axis: ErrorbarAxis::X,
        };
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 440.0), (300.0, 20.0));
        let x_scale = scales.get(Channel::X).expect("x scale");
        let z = normal_quantile(0.975);
        assert!((x_scale.domain_min().unwrap() - (10.0 - z)).abs() < 1e-8);
        assert!((x_scale.domain_max().unwrap() - 20.0).abs() < 1e-8);

        let segs = errorbar_segments(ErrorbarAxis::X, &batch, &cm, &scales).expect("segs");
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].row, 0);
        assert_eq!(segs[1].row, 1);

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        // Row 0 emits its shaft plus two end ticks (3 paths); row 1 has
        // zero SE so vello drops its zero-length shaft and keeps both end ticks (2 paths).
        assert_eq!(count_scene_paths(&scene), 5);
    }

    #[test]
    fn errorbar_ci_zero_produces_zero_width_interval_not_95_percent() {
        let batch = RecordBatch::try_from_iter([
            ("cat", Arc::new(StringArray::from(vec!["a"])) as ArrayRef),
            (
                ERRORBAR_AVG_COL,
                Arc::new(Float64Array::from(vec![Some(10.0)])),
            ),
            (
                ERRORBAR_SE_COL,
                Arc::new(Float64Array::from(vec![Some(2.0)])),
            ),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, ERRORBAR_AVG_COL.to_string());
        cm.insert(Channel::Y, "cat".to_string());
        cm.set_style(MarkStyle {
            ci: Some(0.0),
            ..MarkStyle::default()
        });
        let mut scales = infer_scales(&batch, &cm, (40.0, 440.0), (300.0, 20.0));
        let renderer = ErrorbarRenderer {
            axis: ErrorbarAxis::X,
        };
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 440.0), (300.0, 20.0));
        let x_scale = scales.get(Channel::X).expect("x scale");
        assert!((x_scale.domain_min().unwrap() - 10.0).abs() < 1e-12);
        assert!((x_scale.domain_max().unwrap() - 10.0).abs() < 1e-12);
        let segs = errorbar_segments(ErrorbarAxis::X, &batch, &cm, &scales).expect("segs");
        assert_eq!(segs.len(), 1);
        assert!((segs[0].line.p0.x - segs[0].line.p1.x).abs() < 1e-12);
    }

    #[test]
    fn errorbar_augment_scales_on_log_keeps_domain_min_positive() {
        let batch = RecordBatch::try_from_iter([
            ("cat", Arc::new(StringArray::from(vec!["a"])) as ArrayRef),
            (
                ERRORBAR_AVG_COL,
                Arc::new(Float64Array::from(vec![Some(1.0)])),
            ),
            (
                ERRORBAR_SE_COL,
                Arc::new(Float64Array::from(vec![Some(1.0)])),
            ),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, ERRORBAR_AVG_COL.to_string());
        cm.insert(Channel::Y, "cat".to_string());
        cm.set_style(MarkStyle {
            ci: Some(0.95),
            ..MarkStyle::default()
        });
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            crate::scale::Scale::Log {
                domain_min: 0.5,
                domain_max: 1.5,
                range_start: 40.0,
                range_end: 440.0,
                tuning: Default::default(),
            },
        );
        ErrorbarRenderer {
            axis: ErrorbarAxis::X,
        }
        .augment_scales(&mut scales, &batch, &cm, (40.0, 440.0), (300.0, 20.0));
        let x_scale = scales.get(Channel::X).expect("x scale");
        assert_eq!(x_scale.domain_min(), Some(0.5));
        let want_hi = 1.0 + normal_quantile(0.975);
        assert!((x_scale.domain_max().unwrap() - want_hi).abs() < 1e-8);
    }
}

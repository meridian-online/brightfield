//! Link mark renderer (`link`) and shared paired-endpoint scale and position
//! resolution for `link` and `arrow`.

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Cap, Point, Stroke};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::curve::line_path;
use crate::marker::{MarkerInk, Markers};
use crate::paint::Paint;
use crate::scale::{as_scale_type, union_scales, Scale, ScaleSet};

use super::outline::Outline;
use super::series::curve_of;
use super::{
    apply_highlight, column_as_f64, constant_ink, position_keys, resolve_position, HighlightState,
    MarkRenderer,
};

/// Default stroke width for links, matching Observable Plot's SVG default.
pub(super) const LINK_STROKE_WIDTH: f64 = 1.0;

/// Renders link marks: one line or curve per row joining `(x1, y1)` to
/// `(x2, y2)`, with optional curve interpolation and start/mid/end markers.
#[derive(Debug, Clone, Copy, Default)]
pub struct LinkRenderer;

/// Put `x1`, `x2` and `x` on one shared `Channel::X` scale, and `y1`, `y2` and
/// `y` on one shared `Channel::Y` scale, preserving `Linear`/`Log`/`Symlog`/
/// `Time`/`Band` scale types and folding any literal endpoints.
pub(super) fn augment_paired_scales(
    scales: &mut ScaleSet,
    channel_map: &ChannelMap,
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    if scales.navigated() {
        return;
    }
    for (bare, c1, c2, range) in [
        (Channel::X, Channel::X1, Channel::X2, x_range),
        (Channel::Y, Channel::Y1, Channel::Y2, y_range),
    ] {
        let mut collected: Vec<Scale> = Vec::with_capacity(3);
        if let Some(s) = scales.get(bare) {
            collected.push(s.clone());
        }
        for end in [c1, c2] {
            if channel_map.has(end) {
                if let Some(s) = scales.get(end) {
                    collected.push(s.clone());
                }
            }
        }
        if let Some(merged) = union_scales(&collected, range.0, range.1) {
            scales.insert(bare, merged);
        }
        let literals: Vec<f64> = [bare, c1, c2]
            .into_iter()
            .filter_map(|c| channel_map.literal(c))
            .filter(|v| v.is_finite())
            .collect();
        if literals.is_empty() {
            continue;
        }
        let (lit_lo, lit_hi) = literals
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
                (lo.min(v), hi.max(v))
            });
        let updated = match scales.get(bare) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
            }) => Some(Scale::Linear {
                domain_min: domain_min.min(lit_lo),
                domain_max: domain_max.max(lit_hi),
                range_start: *range_start,
                range_end: *range_end,
            }),
            Some(Scale::Log {
                domain_min,
                domain_max,
                range_start,
                range_end,
            }) => {
                let pos_lo = literals
                    .iter()
                    .copied()
                    .filter(|&v| v > 0.0)
                    .fold(*domain_min, f64::min);
                let pos_hi = literals
                    .iter()
                    .copied()
                    .filter(|&v| v > 0.0)
                    .fold(*domain_max, f64::max);
                Some(Scale::Log {
                    domain_min: pos_lo,
                    domain_max: pos_hi,
                    range_start: *range_start,
                    range_end: *range_end,
                })
            }
            Some(Scale::Symlog {
                domain_min,
                domain_max,
                range_start,
                range_end,
            }) => Some(Scale::Symlog {
                domain_min: domain_min.min(lit_lo),
                domain_max: domain_max.max(lit_hi),
                range_start: *range_start,
                range_end: *range_end,
            }),
            Some(_) => None,
            None => {
                let (lo, hi) = if (lit_hi - lit_lo).abs() < f64::EPSILON {
                    (lit_lo - 1.0, lit_hi + 1.0)
                } else {
                    (lit_lo, lit_hi)
                };
                Some(as_scale_type(
                    Scale::Linear {
                        domain_min: lo,
                        domain_max: hi,
                        range_start: range.0,
                        range_end: range.1,
                    },
                    channel_map.scale_type_for(bare),
                ))
            }
        };
        if let Some(scale) = updated {
            scales.insert(bare, scale);
        }
    }
}

/// One endpoint coordinate source on a single axis: a constant pixel position
/// or per-row column values.
enum EndpointSource {
    Literal(f64),
    Column {
        numbers: Option<Vec<Option<f64>>>,
        keys: Option<Vec<Option<String>>>,
    },
}

impl EndpointSource {
    fn of(
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scale: &Scale,
        primary: Channel,
        fallback: Channel,
    ) -> Option<Self> {
        let channel = if channel_map.has(primary) || channel_map.literal(primary).is_some() {
            primary
        } else if channel_map.has(fallback) || channel_map.literal(fallback).is_some() {
            fallback
        } else {
            return None;
        };
        if let Some(lit) = channel_map.literal(channel) {
            return Some(Self::Literal(scale.map_f64(lit)));
        }
        let col = channel_map.get(channel)?;
        Some(Self::Column {
            numbers: column_as_f64(batch, col),
            keys: position_keys(batch, col, scale),
        })
    }

    fn at(&self, scale: &Scale, row: usize) -> Option<f64> {
        let p = match self {
            Self::Literal(v) => *v,
            Self::Column { numbers, keys } => resolve_position(
                scale,
                numbers.as_ref().and_then(|v| v[row]),
                keys.as_ref().and_then(|v| v[row].as_deref()),
            )?,
        };
        p.is_finite().then_some(p)
    }
}

/// Resolve each row's `(start, end)` pixel points for a `link` or `arrow` mark.
/// Follows Observable Plot's `maybeDual` rule: `x1 ?? x` to `x2 ?? x` (and
/// symmetrically for `y`).
pub(super) fn paired_endpoints(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<(usize, Point, Point)>> {
    let x_scale = scales.get(Channel::X)?;
    let y_scale = scales.get(Channel::Y)?;
    let x1 = EndpointSource::of(batch, channel_map, x_scale, Channel::X1, Channel::X)?;
    let x2 = EndpointSource::of(batch, channel_map, x_scale, Channel::X2, Channel::X)?;
    let y1 = EndpointSource::of(batch, channel_map, y_scale, Channel::Y1, Channel::Y)?;
    let y2 = EndpointSource::of(batch, channel_map, y_scale, Channel::Y2, Channel::Y)?;

    let mut out = Vec::with_capacity(batch.num_rows());
    for row in 0..batch.num_rows() {
        let (Some(px1), Some(px2), Some(py1), Some(py2)) = (
            x1.at(x_scale, row),
            x2.at(x_scale, row),
            y1.at(y_scale, row),
            y2.at(y_scale, row),
        ) else {
            continue;
        };
        out.push((row, Point::new(px1, py1), Point::new(px2, py2)));
    }
    Some(out)
}

/// The path for each row of a `link` mark, shared by [`LinkRenderer`] and
/// `mark::drawn`.
pub(super) fn link_paths(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<(usize, BezPath)>> {
    let curve = curve_of(channel_map);
    Some(
        paired_endpoints(batch, channel_map, scales)?
            .into_iter()
            .map(|(row, start, end)| (row, line_path(&[start, end], curve)))
            .collect(),
    )
}

impl MarkRenderer for LinkRenderer {
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        _batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        augment_paired_scales(scales, channel_map, x_range, y_range);
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let Some(paths) = link_paths(batch, channel_map, scales) else {
            return;
        };
        let paint = Paint::of(
            channel_map,
            batch,
            Stroke::new(LINK_STROKE_WIDTH)
                .with_caps(Cap::Butt)
                .with_miter_limit(1.0),
        );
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

        for (row, path) in paths {
            let base = by_row
                .as_ref()
                .map_or(constant, |stroke| stroke.colour(row));
            let colour = apply_highlight(base, row, highlight);
            paint.stroke(scene, row, &path, colour);
            if !markers.is_empty() {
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
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Float64Array};
    use arrow::record_batch::RecordBatch;
    use brightfield_spec::layout::{PlotScales, ScaleType};

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{infer_scales, Scale};

    use super::{augment_paired_scales, paired_endpoints};

    #[test]
    fn paired_endpoints_unifies_log_scales_and_resolves_x_fallbacks() {
        let batch = RecordBatch::try_from_iter([
            (
                "a1",
                Arc::new(Float64Array::from(vec![10.0, 100.0])) as ArrayRef,
            ),
            (
                "a2",
                Arc::new(Float64Array::from(vec![1000.0, 50.0])) as ArrayRef,
            ),
            (
                "y",
                Arc::new(Float64Array::from(vec![2.0, 8.0])) as ArrayRef,
            ),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "a1".into());
        cm.insert(Channel::X2, "a2".into());
        cm.insert(Channel::Y, "y".into());
        cm.set_scale_types(PlotScales {
            x: ScaleType::Log,
            y: ScaleType::Linear,
        });
        let (xr, yr) = ((40.0, 280.0), (170.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        augment_paired_scales(&mut scales, &cm, xr, yr);
        match scales.get(Channel::X) {
            Some(Scale::Log {
                domain_min,
                domain_max,
                ..
            }) => {
                assert_eq!((*domain_min, *domain_max), (10.0, 1000.0));
            }
            other => panic!("expected shared Log X scale, got {other:?}"),
        }
        // Horizontal links (`y` alone sets both y1 and y2 to `y`).
        let pts = paired_endpoints(&batch, &cm, &scales).expect("endpoints");
        assert_eq!(pts.len(), 2);
        assert!((pts[0].1.y - pts[0].2.y).abs() < 1e-9);
        assert!(pts[0].1.x < pts[0].2.x);

        // `x` with `x1` alone runs from `x1` to `x`.
        let mut fallback_cm = ChannelMap::new();
        fallback_cm.insert(Channel::X1, "a1".into());
        fallback_cm.insert(Channel::X, "a2".into());
        fallback_cm.insert(Channel::Y, "y".into());
        let mut scales2 = infer_scales(&batch, &fallback_cm, xr, yr);
        augment_paired_scales(&mut scales2, &fallback_cm, xr, yr);
        let pts2 = paired_endpoints(&batch, &fallback_cm, &scales2).expect("fallback");
        assert_eq!(pts2.len(), 2);
        assert!((pts2[0].1.x - scales2.get(Channel::X).unwrap().map_f64(10.0)).abs() < 1e-9);
        assert!((pts2[0].2.x - scales2.get(Channel::X).unwrap().map_f64(1000.0)).abs() < 1e-9);
    }
}

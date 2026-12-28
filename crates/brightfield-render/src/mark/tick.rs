//! Tick mark renderer (`tickX` and `tickY`).

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Stroke};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::marker::{MarkerInk, Markers};
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet};

use super::outline::Outline;
use super::{
    apply_highlight, column_as_f64, constant_ink, mark_side_insets, position_keys,
    resolve_position, HighlightState, MarkRenderer,
};

/// Default stroke width for ticks, matching Observable Plot's SVG default.
pub(super) const TICK_STROKE_WIDTH: f64 = 1.0;

/// Which axis a tick mark is positioned along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickAxis {
    /// `tickX`: vertical ticks placed by `x`, spanning `y`'s band or the plot's
    /// height when `y` is absent.
    X,
    /// `tickY`: horizontal ticks placed by `y`, spanning `x`'s band or the
    /// plot's width when `x` is absent.
    Y,
}

/// Renders tick marks: short straight lines across a band on the perpendicular
/// axis, or across the plot frame when the perpendicular channel is absent.
#[derive(Debug, Clone, Copy)]
pub struct TickRenderer {
    /// Orientation — `X` for `tickX` (vertical), `Y` for `tickY` (horizontal).
    pub axis: TickAxis,
}

/// One placed tick segment, with its source row index.
pub(super) struct TickSegment {
    pub(super) row: usize,
    pub(super) path: BezPath,
}

/// Resolve each row's tick segment in plot-local pixels. Shared between
/// [`TickRenderer::render`] and `mark::drawn` so hit-testing matches what is
/// drawn.
#[allow(clippy::float_equality_without_abs)]
pub(super) fn tick_segments(
    axis: TickAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<TickSegment>> {
    let (pos_channel, band_channel) = match axis {
        TickAxis::X => (Channel::X, Channel::Y),
        TickAxis::Y => (Channel::Y, Channel::X),
    };
    let pos_scale = scales.get(pos_channel)?;
    let positions: Vec<(usize, f64)> = if let Some(lit) = channel_map.literal(pos_channel) {
        let p = pos_scale.map_f64(lit);
        if p.is_finite() {
            vec![(0, p)]
        } else {
            return Some(Vec::new());
        }
    } else if let Some(col) = channel_map.get(pos_channel) {
        let nums = column_as_f64(batch, col);
        let keys = position_keys(batch, col, pos_scale);
        (0..batch.num_rows())
            .filter_map(|row| {
                let p = resolve_position(
                    pos_scale,
                    nums.as_ref().and_then(|v| v[row]),
                    keys.as_ref().and_then(|v| v[row].as_deref()),
                )?;
                p.is_finite().then_some((row, p))
            })
            .collect()
    } else {
        return None;
    };

    let (il, it, ir, ib) = mark_side_insets(channel_map);
    let (inset_lo, inset_hi) = match axis {
        TickAxis::X => (it, ib),
        TickAxis::Y => (il, ir),
    };

    let band: Option<(&Scale, f64, Vec<Option<String>>)> =
        if let Some(band_col) = channel_map.get(band_channel) {
            let band_scale = scales.get(band_channel)?;
            let width = band_scale.band_width()?.abs();
            let keys = position_keys(batch, band_col, band_scale)?;
            Some((band_scale, width, keys))
        } else {
            None
        };

    let frame_span: Option<(f64, f64)> = if band.is_none() {
        let (lo, hi) = match (scales.plot_frame(), axis) {
            (Some((_, _, fy0, fy1)), TickAxis::X) => (fy0.min(fy1), fy0.max(fy1)),
            (Some((fx0, fx1, _, _)), TickAxis::Y) => (fx0.min(fx1), fx0.max(fx1)),
            (None, _) => {
                let s = scales.get(band_channel)?;
                (
                    s.range_start().min(s.range_end()),
                    s.range_start().max(s.range_end()),
                )
            }
        };
        Some((lo, hi))
    } else {
        None
    };

    let mut out = Vec::with_capacity(positions.len());
    for (row, p) in positions {
        let (raw_lo, raw_hi) = match (&band, frame_span) {
            (Some((band_scale, width, keys)), _) => {
                let Some(cat) = keys.get(row).and_then(|k| k.as_deref()) else {
                    continue;
                };
                let Some(centre) = band_scale.map_category(cat) else {
                    continue;
                };
                (centre - width / 2.0, centre + width / 2.0)
            }
            (None, Some(span)) => span,
            (None, None) => return None,
        };
        let lo = raw_lo + inset_lo;
        let hi = raw_hi - inset_hi;
        if !lo.is_finite() || !hi.is_finite() || (hi - lo) < f64::EPSILON {
            continue;
        }
        let mut path = BezPath::new();
        match axis {
            TickAxis::X => {
                path.move_to((p, lo));
                path.line_to((p, hi));
            }
            TickAxis::Y => {
                path.move_to((lo, p));
                path.line_to((hi, p));
            }
        }
        out.push(TickSegment { row, path });
    }
    Some(out)
}

impl MarkRenderer for TickRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let Some(segments) = tick_segments(self.axis, batch, channel_map, scales) else {
            return;
        };
        let paint = Paint::of(channel_map, batch, Stroke::new(TICK_STROKE_WIDTH));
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

        for TickSegment { row, path } in segments {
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

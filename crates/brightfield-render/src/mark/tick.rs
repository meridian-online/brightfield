//! Tick mark renderer (`tickX` and `tickY`).

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Cap, Stroke};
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
    let has_band = channel_map.get(band_channel).is_some();
    let positions: Vec<(usize, f64)> = if let Some(lit) = channel_map.literal(pos_channel) {
        let p = pos_scale.map_f64(lit);
        if !p.is_finite() {
            return Some(Vec::new());
        }
        // With a band channel bound, repeat the constant position for every
        // row so each category band gets a tick; without a band, emit the
        // frame-spanning line once (so a translucent line is not overdrawn).
        if has_band {
            (0..batch.num_rows()).map(|row| (row, p)).collect()
        } else {
            vec![(0, p)]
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
        let paint = Paint::of(
            channel_map,
            batch,
            Stroke::new(TICK_STROKE_WIDTH).with_caps(Cap::Butt),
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
        let (pos_channel, band_channel) = match self.axis {
            TickAxis::X => (Channel::X, Channel::Y),
            TickAxis::Y => (Channel::Y, Channel::X),
        };
        let collapsed_constant =
            channel_map.literal(pos_channel).is_some() && channel_map.get(band_channel).is_none();
        // When a constant tick without a band channel is collapsed to one
        // segment, keep it undimmed whenever any row in the batch is selected
        // rather than letting row 0 alone decide its highlight state.
        let collapsed_row = collapsed_constant.then(|| {
            highlight
                .and_then(|hl| (0..batch.num_rows()).find(|&r| (hl.predicate)(r)))
                .unwrap_or(0)
        });

        for TickSegment { row, path } in segments {
            let hl_row = collapsed_row.unwrap_or(row);
            let base = by_row
                .as_ref()
                .map_or(constant, |stroke| stroke.colour(hl_row));
            let colour = apply_highlight(base, hl_row, highlight);
            paint.stroke(scene, hl_row, &path, colour);
            if !markers.is_empty() {
                let width = paint.width(hl_row);
                let line_ink = paint.marker_colour(colour, hl_row);
                let page_ink = paint.marker_colour(page, hl_row);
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

    use arrow::array::{ArrayRef, Float64Array, StringArray};
    use arrow::record_batch::RecordBatch;
    use kurbo::Shape;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::mark::{HighlightState, HighlightStyle, MarkRenderer};
    use crate::scale::infer_scales;

    use super::{tick_segments, TickAxis, TickRenderer};

    #[test]
    fn literal_tick_with_band_channel_draws_one_tick_per_row_band() {
        let batch = RecordBatch::try_from_iter([(
            "cat",
            Arc::new(StringArray::from(vec!["a", "b", "c"])) as ArrayRef,
        )])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "cat".into());
        cm.insert_literal(Channel::Y, 5.0);
        let scales = infer_scales(&batch, &cm, (40.0, 280.0), (170.0, 20.0));
        let segments = tick_segments(TickAxis::Y, &batch, &cm, &scales).expect("segments");
        assert_eq!(segments.len(), 3, "one tick per category band");
        let x_scale = scales.get(Channel::X).expect("band x");
        for (i, cat) in ["a", "b", "c"].into_iter().enumerate() {
            let bb = segments[i].path.bounding_box();
            let centre = x_scale.map_category(cat).expect("centre");
            assert!(
                (bb.center().x - centre).abs() < 1e-6,
                "tick {i} centred on {cat}"
            );
        }
    }

    #[test]
    fn constant_tick_highlight_stays_lit_when_later_row_is_selected() {
        let batch = RecordBatch::try_from_iter([(
            "v",
            Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])) as ArrayRef,
        )])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert_literal(Channel::X, 5.0);
        let mut scales = infer_scales(&batch, &cm, (40.0, 280.0), (170.0, 20.0));
        scales.set_plot_frame((40.0, 280.0, 20.0, 170.0));
        let renderer = TickRenderer { axis: TickAxis::X };

        let mut plain = Scene::new();
        renderer.render(&mut plain, &batch, &cm, &scales, None);

        let hl_last = HighlightState {
            predicate: Box::new(|row| row == 2),
            otherwise: HighlightStyle::default(),
        };
        let mut lit = Scene::new();
        renderer.render(&mut lit, &batch, &cm, &scales, Some(&hl_last));

        let hl_none = HighlightState {
            predicate: Box::new(|_| false),
            otherwise: HighlightStyle::default(),
        };
        let mut dimmed = Scene::new();
        renderer.render(&mut dimmed, &batch, &cm, &scales, Some(&hl_none));

        assert_eq!(
            lit.encoding().draw_data,
            plain.encoding().draw_data,
            "selecting row 2 should leave the collapsed constant tick undimmed"
        );
        assert_ne!(
            dimmed.encoding().draw_data,
            plain.encoding().draw_data,
            "selecting no rows should dim the collapsed constant tick"
        );
    }
}

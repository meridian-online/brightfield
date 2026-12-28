//! Arrow mark renderer (`arrow`).

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Cap, Stroke};
use vello::Scene;

use crate::arrow_path::{arrow_path, ArrowStyle, Sweep};
use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::ScaleSet;

use super::link::{augment_paired_scales, paired_endpoints};
use super::outline::Outline;
use super::{apply_highlight, constant_ink, HighlightState, MarkRenderer};

/// Default stroke width for arrows, matching Observable Plot's `arrow` default.
pub(super) const ARROW_STROKE_WIDTH: f64 = 1.5;

/// Renders arrow marks: straight or circular-arc shafts with open chevron heads
/// from `(x1, y1)` to `(x2, y2)`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ArrowRenderer;

/// Resolve [`ArrowStyle`] from `channel_map`'s style and inset options.
pub(super) fn arrow_style_of(channel_map: &ChannelMap) -> ArrowStyle {
    let style = channel_map.style();
    let defaults = ArrowStyle::default();
    let inset = channel_map.inset().unwrap_or(0.0);
    ArrowStyle {
        bend: style.bend.unwrap_or(defaults.bend),
        head_angle: style.head_angle.unwrap_or(defaults.head_angle),
        head_length: style.head_length.unwrap_or(defaults.head_length),
        inset_start: style.inset_start.unwrap_or(inset),
        inset_end: style.inset_end.unwrap_or(inset),
        sweep: style.sweep.map_or(Sweep::Bend, Sweep::from),
    }
}

/// Default stroke for an arrow mark: 1.5 px with round caps and miter limit 1,
/// matching Observable Plot.
pub(super) fn arrow_default_stroke() -> Stroke {
    Stroke::new(ARROW_STROKE_WIDTH)
        .with_caps(Cap::Round)
        .with_miter_limit(1.0)
}

/// Each row's arrow path and stroke width, shared by [`ArrowRenderer`] and
/// `mark::drawn`.
pub(super) fn arrow_shapes(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<(usize, BezPath, f64)>> {
    let endpoints = paired_endpoints(batch, channel_map, scales)?;
    let style = arrow_style_of(channel_map);
    let paint = Paint::of(channel_map, batch, arrow_default_stroke());
    Some(
        endpoints
            .into_iter()
            .filter_map(|(row, from, to)| {
                let width = paint.width(row);
                let arrow = arrow_path(from, to, &style, width)?;
                Some((row, arrow.path, width))
            })
            .collect(),
    )
}

impl MarkRenderer for ArrowRenderer {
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
        let Some(shapes) = arrow_shapes(batch, channel_map, scales) else {
            return;
        };
        let paint = Paint::of(channel_map, batch, arrow_default_stroke());
        let by_row = (channel_map.has(Channel::Stroke) || channel_map.has(Channel::Fill))
            .then(|| Outline::or_fill(scales, channel_map, batch));
        let constant = constant_ink(channel_map, scales.ink());

        for (row, path, _width) in shapes {
            let base = by_row
                .as_ref()
                .map_or(constant, |stroke| stroke.colour(row));
            let colour = apply_highlight(base, row, highlight);
            paint.stroke(scene, row, &path, colour);
        }
    }
}

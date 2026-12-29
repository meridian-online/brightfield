//! Frame mark renderer (`frame` decorative plot border or single-edge line).

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::FrameEdge;
use kurbo::{Cap, Line, Stroke};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::ScaleSet;

use super::outline::outline_stroke;
use super::{draw_rect_shape, inset_rect_sides, mark_side_insets, HighlightState, MarkRenderer};

/// Renders a decorative border around the plot frame (or one edge of it when
/// `anchor` is `top`, `right`, `bottom` or `left`). Drawn outside the mark
/// clip so its stroke on the plot edges is not cut in half.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameRenderer;

impl MarkRenderer for FrameRenderer {
    fn clips_to_plot(&self) -> bool {
        false
    }

    #[allow(clippy::float_equality_without_abs)]
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let Some((fx0, fx1, fy0, fy1)) = scales.plot_frame().or_else(|| {
            let (xs, ys) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
            Some((
                xs.range_start(),
                xs.range_end(),
                ys.range_start(),
                ys.range_end(),
            ))
        }) else {
            return;
        };
        let (il, it, ir, ib) = mark_side_insets(channel_map);
        let style = channel_map.style();
        let ink = scales.ink();

        let fill = channel_map
            .colour_in(Channel::Fill, ink)
            .filter(|c| c.components[3] > 0.0);
        let explicit_stroke = channel_map.colour_in(Channel::Stroke, ink);

        if let Some(edge) = style.anchor {
            let stroke = match explicit_stroke {
                Some(c) if c.components[3] > 0.0 => Some(c),
                Some(_) => None,
                None => Some(ink.axis),
            };
            let Some(stroke) = stroke else {
                return;
            };
            let left = fx0.min(fx1) + il;
            let right = fx0.max(fx1) - ir;
            let top = fy0.min(fy1) + it;
            let bottom = fy0.max(fy1) - ib;
            let line = match edge {
                FrameEdge::Top if right >= left => Line::new((left, top), (right, top)),
                FrameEdge::Bottom if right >= left => Line::new((left, bottom), (right, bottom)),
                FrameEdge::Left if bottom >= top => Line::new((left, top), (left, bottom)),
                FrameEdge::Right if bottom >= top => Line::new((right, top), (right, bottom)),
                _ => return,
            };
            let paint = Paint::of(channel_map, batch, Stroke::new(1.0).with_caps(Cap::Square));
            paint.stroke(scene, 0, &line, stroke);
            return;
        }

        // Full frame rectangle: defaults to no fill and axis-line stroke when
        // neither is named; naming a fill alone leaves the stroke off, matching
        // Observable Plot's `frame`.
        let stroke = match explicit_stroke {
            Some(c) if c.components[3] > 0.0 => Some(c),
            Some(_) => None,
            None if fill.is_some() => None,
            None => Some(ink.axis),
        };
        let Some(rect) = inset_rect_sides(fx0, fy0, fx1, fy1, (il, it, ir, ib)) else {
            return;
        };
        let paint = Paint::of(channel_map, batch, outline_stroke());
        draw_rect_shape(&paint, scene, 0, rect, (style.rx, style.ry), (fill, stroke));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Float64Array};
    use arrow::record_batch::RecordBatch;
    use peniko::Color;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::ink::ChartInk;
    use crate::scale::ScaleSet;

    use super::{FrameRenderer, MarkRenderer};

    fn singleton() -> RecordBatch {
        RecordBatch::try_from_iter([(
            "__bf_frame",
            Arc::new(Float64Array::from(vec![1.0])) as ArrayRef,
        )])
        .expect("singleton")
    }

    #[test]
    fn frame_defaults_to_axis_stroke_and_no_fill_and_draws_unclipped() {
        assert!(!FrameRenderer.clips_to_plot());
        let mut scales = ScaleSet::in_ink(ChartInk::LIGHT);
        scales.set_plot_frame((40.0, 280.0, 20.0, 170.0));
        let cm = ChannelMap::new();
        let mut scene = Scene::new();
        FrameRenderer.render(&mut scene, &singleton(), &cm, &scales, None);
        assert_eq!(
            scene.encoding().draw_tags.len(),
            1,
            "default frame emits one stroke draw and no fill"
        );
        // Naming fill alone draws only the fill (no stroke).
        let mut fill_only = ChannelMap::new();
        fill_only.insert_colour(Channel::Fill, Color::BLACK);
        let mut filled = Scene::new();
        FrameRenderer.render(&mut filled, &singleton(), &fill_only, &scales, None);
        assert_eq!(filled.encoding().draw_tags.len(), 1);
        assert_ne!(filled.encoding().draw_data, scene.encoding().draw_data);
        // Naming both fill and stroke draws both.
        fill_only.insert_colour(Channel::Stroke, Color::WHITE);
        let mut both = Scene::new();
        FrameRenderer.render(&mut both, &singleton(), &fill_only, &scales, None);
        assert_eq!(both.encoding().draw_tags.len(), 2);
    }
}

//! Rule mark renderer (`ruleX` and `ruleY`).

use arrow::record_batch::RecordBatch;
use kurbo::Line;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::ScaleSet;

use super::outline::Outline;
use super::{
    column_as_f64, constant_ink, mark_side_insets, HighlightState, MarkRenderer, LINE_STROKE_WIDTH,
};

/// Which axis a rule is positioned on.
#[derive(Clone, Copy)]
pub enum RuleAxis {
    /// `ruleX`: vertical lines at each x position, spanning the full y-extent.
    X,
    /// `ruleY`: horizontal lines at each y position, spanning the full x-extent.
    Y,
}

/// Renders rule marks: thin straight lines spanning the plot, positioned by one
/// channel — reference lines, thresholds, baselines. The position channel may be
/// a column (one rule per row) OR a constant literal (one rule, e.g. `y: 0`).
///
/// A rule spans the PERPENDICULAR axis, so that axis's scale must exist. It does
/// whenever a sibling mark (or the rule's own data) gives that axis a scale; a
/// standalone single-channel rule with no perpendicular data does not render.
pub struct RuleRenderer {
    /// Orientation — `X` for ruleX (verticals), `Y` for ruleY (horizontals).
    pub axis: RuleAxis,
}

impl MarkRenderer for RuleRenderer {
    #[allow(clippy::float_equality_without_abs)]
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let (pos_channel, span_channel) = match self.axis {
            RuleAxis::X => (Channel::X, Channel::Y),
            RuleAxis::Y => (Channel::Y, Channel::X),
        };
        let pos_scale = match scales.get(pos_channel) {
            Some(s) => s,
            None => return,
        };
        // The line spans the perpendicular axis's pixel range.
        let span_scale = match scales.get(span_channel) {
            Some(s) => s,
            None => return,
        };
        let (raw0, raw1) = (span_scale.range_start(), span_scale.range_end());
        let (il, it, ir, ib) = mark_side_insets(channel_map);
        let (span0, span1) = match self.axis {
            RuleAxis::X if it == 0.0 && ib == 0.0 => (raw0, raw1),
            RuleAxis::Y if il == 0.0 && ir == 0.0 => (raw0, raw1),
            RuleAxis::X => {
                let (lo, hi) = (raw0.min(raw1) + it, raw0.max(raw1) - ib);
                if (hi - lo) < f64::EPSILON {
                    return;
                }
                (lo, hi)
            }
            RuleAxis::Y => {
                let (lo, hi) = (raw0.min(raw1) + il, raw0.max(raw1) - ir);
                if (hi - lo) < f64::EPSILON {
                    return;
                }
                (lo, hi)
            }
        };

        // Positions in pixels: a literal constant (one rule) or a column value
        // per row (one rule each).
        let positions: Vec<(usize, f64)> = if let Some(literal) = channel_map.literal(pos_channel) {
            vec![(0, pos_scale.map_f64(literal))]
        } else if let Some(col) = channel_map.get(pos_channel) {
            match column_as_f64(batch, col) {
                Some(vals) => vals
                    .iter()
                    .enumerate()
                    .filter_map(|(row, v)| v.map(|x| (row, pos_scale.map_f64(x))))
                    .collect(),
                None => return,
            }
        } else {
            return;
        };

        let paint = Paint::of(channel_map, batch, kurbo::Stroke::new(LINE_STROKE_WIDTH));
        let by_row = channel_map
            .has(Channel::Stroke)
            .then(|| Outline::or_fill(scales, channel_map, batch));
        for (row, p) in positions {
            let colour = by_row.as_ref().map_or_else(
                || constant_ink(channel_map, scales.ink()),
                |stroke| stroke.colour(row),
            );
            let line = match self.axis {
                RuleAxis::X => Line::new((p, span0), (p, span1)),
                RuleAxis::Y => Line::new((span0, p), (span1, p)),
            };
            paint.stroke(scene, row, &line, colour);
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
    use super::{MarkRenderer, RuleAxis, RuleRenderer};

    // --- mark breadth: rule (with literal channel values) ---

    #[test]
    fn rule_renderer_literal_y_draws_one_line() {
        // x column gives the span scale; y is a constant literal (the position).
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
        assert!(
            scales.get(Channel::Y).is_some(),
            "a literal y synthesises a y-scale so the rule can position"
        );

        let mut scene = Scene::new();
        RuleRenderer { axis: RuleAxis::Y }.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene),
            1,
            "a literal ruleY draws exactly one horizontal line"
        );
    }

    #[test]
    fn rule_renderer_column_x_draws_one_per_row() {
        // ruleX positioned by a column → one vertical line per row; y column
        // provides the perpendicular span.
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
        assert_eq!(
            count_scene_paths(&scene),
            3,
            "a column-positioned ruleX draws one vertical line per row"
        );
    }

    #[test]
    fn rule_renderer_needs_perpendicular_scale() {
        // ruleY with only a y literal and no x scale: can't span, draws nothing.
        let schema = Arc::new(Schema::new(vec![Field::new("z", DataType::Float64, false)]));
        let batch =
            RecordBatch::try_new(schema, vec![Arc::new(Float64Array::from(vec![1.0]))]).unwrap();
        let mut cm = ChannelMap::new();
        cm.insert_literal(Channel::Y, 5.0); // y position, but no x channel anywhere
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let mut scene = Scene::new();
        RuleRenderer { axis: RuleAxis::Y }.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene),
            0,
            "no perpendicular (x) scale → the rule can't span, so nothing draws"
        );
    }
}

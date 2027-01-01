//! The outline of a mark that is usually filled, and which of the two it wears.

use arrow::record_batch::RecordBatch;
use kurbo::{Cap, Join, Stroke};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::ink::ChartInk;
use crate::layout::Insets;
use crate::scale::{Scale, ScaleSet, SequentialScheme};

use super::{
    column_as_f64, column_as_string, HighlightState, Interpolation, MarkRenderer, StrokeColour,
};

/// Whether the mark names an ink for `channel`: a column, or a colour other
/// than `none`.
fn names_ink(channel_map: &ChannelMap, channel: Channel, ink: ChartInk) -> bool {
    channel_map.has(channel)
        || channel_map
            .colour_in(channel, ink)
            .is_some_and(|colour| colour.components[3] > 0.0)
}

/// Whether a mark that fills its shape by default fills it here. As in
/// Observable Plot, one that names a stroke and no fill is an outline.
pub(super) fn is_filled(channel_map: &ChannelMap, scales: &ScaleSet) -> bool {
    mark_is_filled(channel_map, scales.ink())
}

/// `is_filled` for a mark not yet drawn, in the theme of `ink`: what a
/// legend that draws the mark's shapes asks, so its shapes are filled where
/// the mark's are.
#[must_use]
pub fn mark_is_filled(channel_map: &ChannelMap, ink: ChartInk) -> bool {
    names_ink(channel_map, Channel::Fill, ink) || !names_ink(channel_map, Channel::Stroke, ink)
}

/// The line a filled shape is outlined with where the mark sets none: one
/// pixel, with sharp corners, as Observable Plot's is.
pub(super) fn outline_stroke() -> Stroke {
    Stroke::new(1.0).with_join(Join::Miter).with_caps(Cap::Butt)
}

/// The line a dot is outlined with where the mark sets none.
pub(super) fn ring_stroke() -> Stroke {
    Stroke {
        width: 1.5,
        ..outline_stroke()
    }
}

/// The colours of a mark's stroke, for a mark whose `stroke` names one.
pub(super) struct Outline<'a> {
    /// A number column's ramp and its values.
    ramp: Option<(&'a Scale, Vec<Option<f64>>)>,
    colour: StrokeColour<'a>,
}

impl<'a> Outline<'a> {
    /// The stroke `channel_map` names, or `None` without one.
    pub(super) fn of(
        scales: &'a ScaleSet,
        channel_map: &ChannelMap,
        batch: &'a RecordBatch,
    ) -> Option<Self> {
        names_ink(channel_map, Channel::Stroke, scales.ink())
            .then(|| Self::or_fill(scales, channel_map, batch))
    }

    /// The stroke `channel_map` names, or its fill without one.
    pub(super) fn or_fill(
        scales: &'a ScaleSet,
        channel_map: &ChannelMap,
        batch: &'a RecordBatch,
    ) -> Self {
        let ramp = channel_map
            .get(Channel::Stroke)
            .zip(scales.get(Channel::Stroke).filter(|scale| is_ramp(scale)))
            .and_then(|(column, ramp)| Some((ramp, column_as_f64(batch, column)?)));
        Self {
            ramp,
            colour: StrokeColour::of(scales, channel_map, batch),
        }
    }

    /// The colour of `row`'s stroke. A NaN or an infinite value has no place on
    /// a ramp, and takes the colour a NULL does.
    pub(super) fn colour(&self, row: usize) -> Color {
        self.ramp
            .as_ref()
            .and_then(|(ramp, values)| {
                let value = values.get(row).copied().flatten()?;
                value
                    .is_finite()
                    .then(|| Color::new(ramp.map_continuous(value)))
            })
            .unwrap_or_else(|| self.colour.resolve(row))
    }
}

fn is_ramp(scale: &Scale) -> bool {
    matches!(
        scale,
        Scale::Sequential { .. }
            | Scale::Diverging { .. }
            | Scale::Quantized { .. }
            | Scale::LogSequential { .. }
            | Scale::Ramp(_)
            | Scale::Quantile { .. }
    )
}

/// Put a number `stroke` column on a sequential ramp in `scheme`.
///
/// Column inference types a number column `Linear`, which no colour is read
/// from, so its strokes would be drawn in one ink. The `Linear` is replaced
/// with a `Sequential` over the rows' extent, and a `Sequential` already in the
/// set has its domain widened. Any other stroke scale, such as a categorical
/// `Colour`, is left as it is.
pub(super) fn augment_stroke_ramp(
    scheme: SequentialScheme,
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) {
    if channel_map.colour(Channel::Stroke).is_some() {
        return;
    }
    let Some(column) = channel_map.get(Channel::Stroke) else {
        return;
    };
    if column_as_string(batch, column).is_some() {
        return;
    }
    let Some(values) = column_as_f64(batch, column) else {
        return;
    };
    let (lo, hi) = values
        .iter()
        .flatten()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    if !(lo.is_finite() && hi.is_finite()) {
        return;
    }
    let ramp = match scales.get(Channel::Stroke) {
        Some(Scale::Sequential {
            domain_min,
            domain_max,
            stops,
        }) => Scale::Sequential {
            domain_min: domain_min.min(lo),
            domain_max: domain_max.max(hi),
            stops: stops.clone(),
        },
        Some(Scale::Linear { .. }) | None => Scale::Sequential {
            domain_min: lo,
            domain_max: hi,
            stops: scheme.stops(),
        },
        Some(_) => return,
    };
    scales.insert(Channel::Stroke, ramp);
}

/// A mark whose number `stroke` column is coloured on a ramp in the plot's
/// scheme, and which draws as `mark` does otherwise.
pub(super) struct RampedStroke<R> {
    mark: R,
    scheme: SequentialScheme,
}

impl<R: MarkRenderer + Send + Sync + 'static> RampedStroke<R> {
    pub(super) fn boxed(mark: R, scheme: SequentialScheme) -> Box<dyn MarkRenderer + Send + Sync> {
        Box::new(Self { mark, scheme })
    }
}

impl<R: MarkRenderer> MarkRenderer for RampedStroke<R> {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        self.mark
            .render(scene, batch, channel_map, scales, highlight);
    }

    fn render_beyond_frame(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        self.mark
            .render_beyond_frame(scene, batch, channel_map, scales, highlight);
    }

    fn render_interpolated(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        interpolation: Interpolation<'_>,
        highlight: Option<&HighlightState>,
    ) {
        self.mark
            .render_interpolated(scene, batch, channel_map, scales, interpolation, highlight);
    }

    /// The outline's ramp. The marks wrapped here fill along none
    /// (`a_renderer_names_the_channels_it_builds_a_ramp_under`).
    fn ramp_channels(&self) -> &'static [Channel] {
        &[Channel::Stroke]
    }

    fn zero_baseline_channel(&self) -> Option<Channel> {
        self.mark.zero_baseline_channel()
    }

    fn zero_baseline_channel_for_map(&self, channel_map: &ChannelMap) -> Option<Channel> {
        self.mark.zero_baseline_channel_for_map(channel_map)
    }

    fn reach(&self, batch: &RecordBatch, channel_map: &ChannelMap) -> Insets {
        self.mark.reach(batch, channel_map)
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        augment_stroke_ramp(self.scheme, scales, batch, channel_map);
        self.mark
            .augment_scales(scales, batch, channel_map, x_range, y_range);
    }

    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        self.mark.suppresses_frame(channel_map)
    }

    fn clips_to_plot(&self) -> bool {
        self.mark.clips_to_plot()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Float64Array};
    use brightfield_spec::vocab::MarkKind;

    use super::super::configured_renderer;
    use super::*;
    use crate::scale::infer_scales;

    /// A number on `stroke` gives each row a colour of the plot's scheme on the
    /// marks that are outlined, as it does on a line and a dot.
    #[test]
    fn a_number_stroke_is_on_the_plots_ramp_for_each_outlined_mark() {
        let numbers = |values: [f64; 2]| Arc::new(Float64Array::from(values.to_vec())) as ArrayRef;
        let batch = RecordBatch::try_from_iter([
            ("x", numbers([1.0, 2.0])),
            ("y", numbers([3.0, 4.0])),
            ("n", numbers([10.0, 90.0])),
        ])
        .expect("a batch");
        let mut map = ChannelMap::new();
        map.insert(Channel::X, "x".to_string());
        map.insert(Channel::Y, "y".to_string());
        map.insert(Channel::Stroke, "n".to_string());
        let (across, down) = ((40.0, 600.0), (450.0, 20.0));
        for kind in [
            MarkKind::Area,
            MarkKind::AreaY,
            MarkKind::BarY,
            MarkKind::RectY,
            MarkKind::RuleX,
            MarkKind::TickX,
            MarkKind::TickY,
            MarkKind::ErrorbarX,
            MarkKind::ErrorbarY,
            MarkKind::Link,
            MarkKind::Arrow,
            MarkKind::Cell,
            MarkKind::CellX,
            MarkKind::CellY,
            MarkKind::Hexbin,
            MarkKind::Geo,
        ] {
            let mut scales = infer_scales(&batch, &map, across, down);
            configured_renderer(kind, SequentialScheme::Blues, None, None, None)
                .expect("a renderer")
                .augment_scales(&mut scales, &batch, &map, across, down);
            let Some(Scale::Sequential { stops, .. }) = scales.get(Channel::Stroke) else {
                panic!("{kind:?}: {:?}", scales.get(Channel::Stroke));
            };
            assert_eq!(*stops, SequentialScheme::Blues.stops(), "{kind:?}");
            let outline = Outline::of(&scales, &map, &batch).expect("a stroke");
            assert_ne!(outline.colour(0), outline.colour(1), "{kind:?}");
        }
    }
}

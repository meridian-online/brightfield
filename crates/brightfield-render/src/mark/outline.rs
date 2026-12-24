//! The outline of a mark that is usually filled, and which of the two it wears.

use arrow::record_batch::RecordBatch;
use kurbo::{Cap, Join, Stroke};
use peniko::Color;

use crate::channel::{Channel, ChannelMap};
use crate::scale::{Scale, ScaleSet, SequentialScheme};

use super::{column_as_f64, column_as_string, StrokeColour};

/// Whether the mark names an ink for `channel`: a column, or a colour other
/// than `none`.
fn names_ink(channel_map: &ChannelMap, channel: Channel, scales: &ScaleSet) -> bool {
    channel_map.has(channel)
        || channel_map
            .colour_in(channel, scales.ink())
            .is_some_and(|colour| colour.components[3] > 0.0)
}

/// Whether a mark that fills its shape by default fills it here. As in
/// Observable Plot, one that names a stroke and no fill is an outline.
pub(super) fn is_filled(channel_map: &ChannelMap, scales: &ScaleSet) -> bool {
    names_ink(channel_map, Channel::Fill, scales)
        || !names_ink(channel_map, Channel::Stroke, scales)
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
    /// The stroke `channel_map` names, or `None` when it names none.
    pub(super) fn of(
        scales: &'a ScaleSet,
        channel_map: &ChannelMap,
        batch: &'a RecordBatch,
    ) -> Option<Self> {
        names_ink(channel_map, Channel::Stroke, scales)
            .then(|| Self::or_fill(scales, channel_map, batch))
    }

    /// The stroke `channel_map` names, or its fill when it names none.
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
            | Scale::Quantile { .. }
    )
}

/// Put a number `stroke` column on a sequential ramp in `scheme`.
///
/// Column inference types a number column `Linear`, which no colour is read
/// from, so its strokes would all be drawn in one ink. The `Linear` is replaced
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

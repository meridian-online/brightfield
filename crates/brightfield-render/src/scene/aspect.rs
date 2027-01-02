//! The shape `aspectRatio` gives a plot: a unit of its x scale so many times as
//! long as a unit of its y scale.

use brightfield_spec::layout::{AxisEnds, TickCounts};

use super::{apply_axis_ends, ends_left_to_written_pins, pins_yielding_to_navigation, ChartData};
use crate::channel::Channel;
use crate::layout::ChartLayout;
use crate::scale::{PinnedDomains, Scale, ScaleSet};

/// The tallest and the widest a plot is made, as a height over a width.
const SHAPES: (f64, f64) = (0.1, 10.0);

/// How long `scale`'s domain is in the units an aspect ratio compares, as
/// Observable Plot reads it: milliseconds on a time axis, the transformed values
/// on a power or log one, and the number of categories on a category axis.
/// `None` for a scale Plot refuses an aspect ratio over.
fn domain_length(scale: &Scale) -> Option<f64> {
    let length = match scale {
        Scale::Linear {
            domain_min,
            domain_max,
            ..
        } => domain_max - domain_min,
        Scale::Time {
            domain_min_us,
            domain_max_us,
            ..
        } => (*domain_max_us as f64 - *domain_min_us as f64) / 1000.0,
        Scale::Log {
            domain_min,
            domain_max,
            ..
        } => (domain_max / domain_min).ln(),
        Scale::Pow {
            domain_min,
            domain_max,
            tuning,
            ..
        } => {
            let power = |value: f64| value.signum() * value.abs().powf(tuning.exponent);
            power(*domain_max) - power(*domain_min)
        }
        Scale::Band { categories, .. } => categories.len() as f64,
        _ => return None,
    };
    let length = length.abs();
    (length.is_finite() && length > 0.0).then_some(length)
}

/// A plot's height over its width, between its insets, that `ratio` asks for:
/// `None` for a plot whose scales cannot be compared, a map among them.
#[must_use]
pub fn height_over_width(scales: &ScaleSet, ratio: f64) -> Option<f64> {
    if scales.projection().is_some() {
        return None;
    }
    let x = domain_length(scales.get(Channel::X)?)?;
    let y = domain_length(scales.get(Channel::Y)?)?;
    let shape = y / (x * ratio);
    shape.is_finite().then(|| shape.clamp(SHAPES.0, SHAPES.1))
}

/// `layout` made shorter, or narrower where its height is already too little, so
/// that `panel`, the whole plot or the first of its small charts, has the shape
/// `ratio` asks for. The tile's left and top edges stay where they are, and a
/// heading keeps the tile's width and so the lines its room was kept for.
#[must_use]
pub fn shaped_to_aspect(
    layout: &ChartLayout,
    panel: &ChartLayout,
    scales: &ScaleSet,
    ratio: f64,
) -> Option<ChartLayout> {
    let shape = height_over_width(scales, ratio)?;
    let span = |(from, to): (f64, f64)| (to - from).abs();
    let (width, height) = (span(panel.x_range()), span(panel.y_range()));
    let (across, down) = (panel.plot_width(), panel.plot_height());
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let mut shaped = *layout;
    // The panels keep their share of the plot, and the insets their pixels.
    if shape * width <= height {
        let share = layout.plot_height() / down;
        shaped.height = layout.height - (height - shape * width) * share;
    } else {
        let share = layout.plot_width() / across;
        shaped.width = layout.width - (width - height / shape) * share;
    }
    Some(shaped)
}

/// `scales` carried to the ends `ends` asks for, as the draw carries them: an
/// axis `pins` holds at written ends keeps them, and so does one the reader has
/// moved. `tick_counts` are those the round ends are read against.
#[must_use]
pub fn at_axis_ends(
    mut scales: ScaleSet,
    ends: AxisEnds,
    pins: &PinnedDomains,
    tick_counts: TickCounts,
    entry: &ChartData<'_>,
) -> ScaleSet {
    let active = pins_yielding_to_navigation(pins, entry);
    let ends = ends_left_to_written_pins(ends, &active, &scales);
    apply_axis_ends(&mut scales, ends, tick_counts, entry);
    scales
}

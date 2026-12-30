//! What a plot writes for its x and y scales, put on the scales its marks
//! inferred.

use super::{axis_keys_apply, ChartData};
use crate::channel::Channel;
use crate::scale::{AxisTuning, ScaleSet};

/// Put what the plot writes for its x and y scales on them: the numbers of the
/// curve, the clamp, the rounding, the percent, the spacing of bands and the
/// range. Applying it twice is applying it once.
///
/// A plot with a map projection is left as it is, as [`axis_keys_apply`] says.
pub(super) fn apply_axis_tuning(scales: &mut ScaleSet, entries: &[&ChartData<'_>]) {
    let Some(first) = entries.first().filter(|_| axis_keys_apply(scales)) else {
        return;
    };
    let (x, y) = first.channel_map.axis_tuning();
    if x.range.is_some() || y.range.is_some() {
        let runs = (first.layout.x_range(), first.layout.y_range());
        scales.set_plot_runs(runs.0, runs.1);
    }
    for (channel, tuning, extent) in [
        (Channel::X, x, first.layout.width),
        (Channel::Y, y, first.layout.height),
    ] {
        if tuning == AxisTuning::default() {
            continue;
        }
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        let point = !entries.iter().any(|e| e.channel_map.wants_band(channel));
        let tuned = tuning.applied_to(scale, point, extent);
        scales.insert(channel, tuned);
    }
}

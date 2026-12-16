//! Spec geometry helpers: a plot's declared width, written the way the layout
//! reads it.

use brightfield_spec::ast::{PlotNode, SpecValue};

/// Write `points` as a plot's declared `key` (`"width"` or `"height"`), and
/// say whether the value moved — the numeric comparison
/// [`LiveDashboard::set_page_widths`](super::LiveDashboard::set_page_widths) needs.
///
/// The two arms are the layout's own: `brightfield_spec::layout` reads a
/// declared dimension as an integer or as a float and defaults where it is
/// neither, so a comparison that tested the `SpecValue` for equality would
/// call an unchanged 620 news on the frame after the first write.
fn set_declared_dimension(plot: &mut PlotNode, key: &str, points: f64) -> bool {
    let current = match plot.attributes.get(key) {
        #[allow(clippy::cast_precision_loss)]
        Some(SpecValue::Integer(n)) => Some(*n as f64),
        Some(SpecValue::Float(f)) => Some(*f),
        _ => None,
    };
    if current == Some(points) {
        return false;
    }
    plot.attributes
        .insert(key.to_string(), SpecValue::Float(points));
    true
}

pub(super) fn set_declared_width(plot: &mut PlotNode, points: f64) -> bool {
    set_declared_dimension(plot, "width", points)
}

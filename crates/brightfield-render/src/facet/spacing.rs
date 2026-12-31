//! Where a line of panels stands along one side of the split: from the settings
//! a plot writes for its small charts, or evenly over the plot area where it
//! writes none.

use brightfield_spec::layout::FacetSideSettings;

use super::{GAP_BOUNDS, GAP_SHARE};
use crate::scale::BandSpacing;

/// A line of equal panels, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Line {
    /// How many are drawn.
    pub drawn: usize,
    /// Where the first starts.
    pub start: f64,
    /// The length of one.
    pub size: f64,
    /// The gap between two; less than 0 where they overlap.
    pub gap: f64,
}

/// `count` panels over the plot area from `area.0` to `area.1`, on a chart
/// `extent` pixels long, none shorter than `least`: when they do not all fit,
/// as many as do.
///
/// A plot that writes a padding, an `Align` or a `Round` has its panels spaced
/// as Observable Plot spaces them; one that writes none keeps the gaps
/// Brightfield draws.
pub(super) fn line(
    settings: &FacetSideSettings,
    count: usize,
    area: (f64, f64),
    extent: f64,
    least: f64,
) -> Line {
    let (from, to) = match settings.range {
        // The chart ends where its tile does, so panels do too.
        Some((a, b)) => {
            let at = |share: f64| (share * extent).clamp(0.0, extent.max(0.0));
            (at(a.min(b)), at(a.max(b)))
        }
        None => (area.0 + settings.inset.0, area.1 - settings.inset.1),
    };
    let length = (to - from).max(0.0);
    let evenly = || {
        let (drawn, size, gap) = divide(length, count, least);
        Line {
            drawn,
            start: from,
            size,
            gap,
        }
    };
    let scale = &settings.scale;
    if !scale.spaces_bands() {
        return evenly();
    }
    let padding = scale.padding.unwrap_or(0.1);
    let spacing = BandSpacing {
        inner: scale.padding_inner.unwrap_or(padding).min(1.0),
        outer: scale.padding_outer.unwrap_or(0.0),
        align: scale.align.unwrap_or(0.5).clamp(0.0, 1.0),
        round: scale.round,
    };
    // A panel is `length * (1 - inner) / (n - inner + 2 * outer)` long.
    let fit = length * (1.0 - spacing.inner) / least + spacing.inner - 2.0 * spacing.outer;
    let drawn = count.min((fit.floor() as usize).max(1));
    let (start, step, size) = spacing.placed(drawn, from, to);
    let usable = [start, step, size].iter().all(|n| n.is_finite()) && size >= 1.0;
    if !usable {
        return evenly();
    }
    Line {
        drawn,
        start,
        size,
        gap: if drawn == 1 { 0.0 } else { step - size },
    }
}

/// `length` divided among `count` panels: how many fit at `least` pixels or
/// more, the length of one, and the gap between two.
fn divide(length: f64, count: usize, least: f64) -> (usize, f64, f64) {
    let length = length.max(0.0);
    let fit = ((length + GAP_BOUNDS.0) / (least + GAP_BOUNDS.0)).floor() as usize;
    let drawn = count.min(fit.max(1));
    if drawn == 1 {
        return (1, length, 0.0);
    }
    let n = drawn as f64;
    let gap = (length / n * GAP_SHARE).clamp(GAP_BOUNDS.0, GAP_BOUNDS.1);
    (drawn, (length - gap * (n - 1.0)) / n, gap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::layout::ScaleSettings;

    fn spaced(scale: ScaleSettings) -> FacetSideSettings {
        FacetSideSettings {
            scale,
            ..FacetSideSettings::default()
        }
    }

    /// No spacing a file can write draws a panel of no size, or asks for one
    /// that is not a number of pixels.
    #[test]
    fn a_spacing_that_leaves_no_panel_is_not_used() {
        let plain = line(&FacetSideSettings::default(), 3, (0.0, 600.0), 600.0, 40.0);
        for scale in [
            ScaleSettings {
                padding_inner: Some(1.0),
                ..ScaleSettings::default()
            },
            ScaleSettings {
                padding_inner: Some(-1e308),
                padding_outer: Some(-1e308),
                ..ScaleSettings::default()
            },
        ] {
            assert_eq!(line(&spaced(scale), 3, (0.0, 600.0), 600.0, 40.0), plain);
        }
    }

    /// Panels are never drawn smaller than one that can be read: the ones past
    /// the ones that fit are left out, however the plot spaces them.
    #[test]
    fn spaced_panels_that_do_not_fit_are_left_out() {
        for outer in [0.0, 2.0] {
            let scale = ScaleSettings {
                padding: Some(0.2),
                padding_outer: Some(outer),
                ..ScaleSettings::default()
            };
            let held = line(&spaced(scale), 500, (0.0, 600.0), 600.0, 40.0);
            assert!(held.drawn < 500 && held.size >= 40.0, "{held:?}");
            let one_more = held.drawn as f64 + 1.0;
            assert!(600.0 * 0.8 / (one_more - 0.2 + 2.0 * outer) < 40.0);
        }
    }

    #[test]
    fn a_range_stays_on_the_chart() {
        let settings = FacetSideSettings {
            range: Some((1.5, -0.5)),
            ..FacetSideSettings::default()
        };
        let held = line(&settings, 2, (40.0, 580.0), 600.0, 40.0);
        assert!(held.start.abs() < 1e-9);
        assert!((held.start + 2.0 * held.size + held.gap - 600.0).abs() < 1e-9);
    }
}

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
    /// Which settings it was placed without.
    pub refused: Refused,
}

/// The settings of a line of panels that would leave a panel off the chart, or
/// too little room for one, and so are not used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Refused {
    /// Where the line runs: its range, or its insets.
    pub ends: bool,
    /// How its panels are spaced: its paddings.
    pub spacing: bool,
}

/// `count` panels over the plot area from `area.0` to `area.1`, on a chart
/// `extent` pixels long, none shorter than `least`: when they do not all fit,
/// as many as do.
///
/// A plot that writes a padding, an `Align` or a `Round` has its panels spaced
/// as Observable Plot spaces them; one that writes none keeps the gaps
/// Brightfield draws. A range or an inset is held on the chart, and one that
/// leaves no room for a panel is not used, nor is such a spacing.
pub(super) fn line(
    settings: &FacetSideSettings,
    count: usize,
    area: (f64, f64),
    extent: f64,
    least: f64,
) -> Line {
    let on_chart = |at: f64| at.clamp(0.0, extent.max(0.0));
    let asked = match settings.range {
        Some((a, b)) => (on_chart(a.min(b) * extent), on_chart(a.max(b) * extent)),
        None => {
            let moved = |at: f64, by: f64| if by == 0.0 { at } else { on_chart(at + by) };
            let (before, after) = settings.inset;
            (moved(area.0, before), moved(area.1, -after))
        }
    };
    let has_room = |(from, to): (f64, f64)| to - from >= least;
    let ends = has_room(area) && !has_room(asked);
    let (from, to) = if ends { area } else { asked };
    let length = (to - from).max(0.0);
    let evenly = |spacing| {
        let (drawn, size, gap) = divide(length, count, least);
        Line {
            drawn,
            start: from,
            size,
            gap,
            refused: Refused { ends, spacing },
        }
    };
    let scale = &settings.scale;
    if !scale.spaces_bands() {
        return evenly(false);
    }
    let padding = scale.padding.unwrap_or(0.1);
    let spacing = BandSpacing {
        inner: scale.padding_inner.unwrap_or(padding).min(1.0),
        outer: scale.padding_outer.unwrap_or(0.0),
        align: scale.align.unwrap_or(0.5).clamp(0.0, 1.0),
        round: scale.round,
    };
    // A panel is `length * (1 - inner) / (n - inner + 2 * outer)` long, which says
    // how many of the least length fit.
    let fit = length * (1.0 - spacing.inner) / least + spacing.inner - 2.0 * spacing.outer;
    let drawn = count.min(fit.floor() as usize);
    let (start, step, size) = spacing.placed(drawn.max(1), from, to);
    let end = start + step * (drawn.max(1) - 1) as f64 + size;
    // Whole pixels may stand past the end, or fall short of the least, by part of
    // one.
    let held = size + 1.0 >= least && start >= -1.0 && end <= extent + 1.0;
    if drawn == 0 || !held {
        // A chart with no room for one panel is not the spacing's doing.
        return evenly(length >= least);
    }
    Line {
        drawn,
        start,
        size,
        gap: if drawn == 1 { 0.0 } else { step - size },
        refused: Refused {
            ends,
            spacing: false,
        },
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
            let held = line(&spaced(scale), 3, (0.0, 600.0), 600.0, 40.0);
            let refused = Refused {
                ends: false,
                spacing: true,
            };
            assert_eq!(held, Line { refused, ..plain });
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

    /// A chart too small for one panel has it whole, and no setting is blamed.
    #[test]
    fn a_chart_with_no_room_for_a_panel_blames_no_setting() {
        let settings = FacetSideSettings {
            inset: (5.0, 5.0),
            ..spaced(ScaleSettings {
                padding: Some(0.5),
                ..ScaleSettings::default()
            })
        };
        let held = line(&settings, 3, (0.0, 30.0), 30.0, 40.0);
        assert_eq!(
            (held.drawn, held.size, held.refused),
            (1, 20.0, Refused::default())
        );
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

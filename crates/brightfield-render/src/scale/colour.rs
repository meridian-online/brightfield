//! Continuous colour schemes, diverging palettes, and categorical overflow folding.

use brightfield_spec::ast::{ParamNode, PlotNode};
use brightfield_spec::layout::{
    read_ramp_settings, resolve_colour_pivot, resolve_colour_scale_diverging,
    resolve_colour_scale_log, resolve_colour_scale_quantile, resolve_colour_scheme_name,
    resolve_colour_steps, RampSettings, ScaleType, DEFAULT_QUANTILE_STEPS,
};
use indexmap::IndexMap;

use crate::ink::ChartInk;

use super::{anchor_scale, Scale};

/// A built-in continuous colour scheme. Wire names are lowercase and
/// Mosaic-aligned, so a `colorScheme:` value stays portable across renderers.
///
/// The default is [`SequentialScheme::Viridis`] — a deliberate divergence from
/// Mosaic/Plot's `turbo` quantitative default. Viridis is perceptually uniform
/// and colourblind-safe; `turbo` stays available by name (see `deviations.yaml`
/// DEV-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SequentialScheme {
    /// Perceptually-uniform, colourblind-safe (matplotlib/ggplot default).
    #[default]
    Viridis,
    /// Single-hue light → dark sequential (ColorBrewer Blues) — the classic
    /// count map, light-anchored.
    Blues,
    /// Mosaic/Plot's declared quantitative default — a rainbow map, included for
    /// spec fidelity.
    Turbo,
    /// The Meridian design system's blue-240 ramp (steps 100..=700) — an
    /// OPT-IN Brightfield-local name; the default stays [`Self::Viridis`].
    /// Non-portable: `serialise_spec` expands it to explicit `colorRange`
    /// stops on export (see deviations.yaml DEV-0004).
    Meridian,
    /// ColorBrewer RdBu, eleven classes: dark red at the low end, white in the
    /// middle, dark blue at the high end. Mosaic's `rdbu`. It is the one scheme
    /// here with a midpoint of its own, so on a linear scale it reads as a red
    /// to blue ramp and about a pivot as the colours Mosaic would draw.
    Rdbu,
}

impl SequentialScheme {
    /// Every scheme the renderer draws, in the order the transient colour-cycle
    /// visits them, default first. [`Self::next`] and [`Self::from_wire`] read
    /// this list, so a scheme on it is cycled and nameable by construction, and
    /// one left off it is neither; `a_scheme_is_drawn_exactly_when_the_parser_does_not_warn_of_it`
    /// holds it equal to [`brightfield_spec::layout::DRAWN_COLOUR_SCHEMES`].
    pub const ALL: [Self; 5] = [
        Self::Viridis,
        Self::Blues,
        Self::Turbo,
        Self::Meridian,
        Self::Rdbu,
    ];

    /// The lowercase, Mosaic-aligned wire name.
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Viridis => "viridis",
            Self::Blues => "blues",
            Self::Turbo => "turbo",
            Self::Meridian => "meridian",
            Self::Rdbu => "rdbu",
        }
    }

    /// The next scheme in the transient colour-cycle, the one after the last
    /// being the first: the order of [`Self::ALL`], which is the single source
    /// of truth for the cycle order.
    #[must_use]
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    /// Parse a wire name (case-exact). `None` for an unrecognised scheme, which
    /// the plot draws as the default: the parser has already named it
    /// (`ParseWarning::UnreadColourKey`), judging against
    /// [`brightfield_spec::layout::DRAWN_COLOUR_SCHEMES`], the list this
    /// reads — `a_scheme_is_drawn_exactly_when_the_parser_does_not_warn_of_it`
    /// holds the two equal.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.wire_name() == name)
    }

    /// Evenly-spaced RGBA control points (low → high), interpolated by
    /// [`Scale::map_continuous`]. Nine hand-transcribed points per classic
    /// scheme (a full 256-entry LUT is a later refinement); meridian carries
    /// the design crate's thirteen published steps verbatim, and rdbu
    /// ColorBrewer's eleven.
    #[must_use]
    pub fn stops(self) -> Vec<[f32; 4]> {
        match self {
            Self::Viridis => VIRIDIS_STOPS.to_vec(),
            Self::Blues => BLUES_STOPS.to_vec(),
            Self::Turbo => TURBO_STOPS.to_vec(),
            Self::Meridian => MERIDIAN_STOPS.to_vec(),
            Self::Rdbu => RDBU_STOPS.to_vec(),
        }
    }
}

/// RdBu control points (ColorBrewer diverging, 11-class), dark red → white →
/// dark blue. Odd, so the middle colour sits at `t = 0.5`.
const RDBU_STOPS: &[[f32; 4]] = &[
    [0.4039, 0.0000, 0.1216, 1.0], // #67001f
    [0.6980, 0.0941, 0.1686, 1.0], // #b2182b
    [0.8392, 0.3765, 0.3020, 1.0], // #d6604d
    [0.9569, 0.6471, 0.5098, 1.0], // #f4a582
    [0.9922, 0.8588, 0.7804, 1.0], // #fddbc7
    [0.9686, 0.9686, 0.9686, 1.0], // #f7f7f7
    [0.8196, 0.8980, 0.9412, 1.0], // #d1e5f0
    [0.5725, 0.7725, 0.8706, 1.0], // #92c5de
    [0.2627, 0.5765, 0.7647, 1.0], // #4393c3
    [0.1294, 0.4000, 0.6745, 1.0], // #2166ac
    [0.0196, 0.1882, 0.3804, 1.0], // #053061
];

/// Viridis control points (matplotlib, 9-class), dark purple → bright yellow.
const VIRIDIS_STOPS: &[[f32; 4]] = &[
    [0.267, 0.004, 0.329, 1.0], // #440154
    [0.278, 0.176, 0.482, 1.0], // #472d7b
    [0.231, 0.322, 0.545, 1.0], // #3b528b
    [0.173, 0.447, 0.557, 1.0], // #2c728e
    [0.129, 0.569, 0.549, 1.0], // #21918c
    [0.157, 0.682, 0.502, 1.0], // #28ae80
    [0.369, 0.788, 0.384, 1.0], // #5ec962
    [0.678, 0.863, 0.188, 1.0], // #addc30
    [0.992, 0.906, 0.145, 1.0], // #fde725
];

/// Blues control points (ColorBrewer sequential, 9-class), near-white → navy.
const BLUES_STOPS: &[[f32; 4]] = &[
    [0.969, 0.984, 1.000, 1.0],  // #f7fbff
    [0.871, 0.922, 0.969, 1.0],  // #deebf7
    [0.776, 0.859, 0.937, 1.0],  // #c6dbef
    [0.620, 0.792, 0.882, 1.0],  // #9ecae1
    [0.420, 0.682, 0.839, 1.0],  // #6baed6
    [0.259, 0.573, 0.776, 1.0],  // #4292c6
    [0.129, 0.443, 0.710, 1.0],  // #2171b5
    [0.031, 0.3176, 0.612, 1.0], // #08519c
    [0.031, 0.188, 0.420, 1.0],  // #08306b
];

/// Turbo control points (Google turbo, 9-sample), purple → blue → green →
/// yellow → dark red.
const TURBO_STOPS: &[[f32; 4]] = &[
    [0.190, 0.072, 0.232, 1.0], // #30123b
    [0.246, 0.395, 0.832, 1.0], // #3f65d4
    [0.239, 0.657, 0.985, 1.0], // #3ea8fb
    [0.180, 0.902, 0.769, 1.0], // #2ee6c4
    [0.427, 0.988, 0.475, 1.0], // #6dfc79
    [0.760, 0.965, 0.235, 1.0], // #c2f63c
    [0.973, 0.798, 0.155, 1.0], // #f8cc28
    [0.960, 0.446, 0.104, 1.0], // #f5721a
    [0.480, 0.016, 0.011, 1.0], // #7a0403
];

/// The Meridian sequential ramp (blue-240, steps 100..=700) — the design
/// crate's thirteen published control points, converted once at compile time.
const MERIDIAN_STOPS: &[[f32; 4]] =
    &crate::ink::components(meridian_design::viz::SEQUENTIAL_MERIDIAN);

/// The design system's diverging blue arm, pole → lightest, as components.
const DIVERGING_BLUE_ARM: [[f32; 4]; 5] =
    crate::ink::components(meridian_design::viz::DIVERGING_BLUE_ARM);

/// The design system's diverging red arm, lightest → pole, as components.
const DIVERGING_RED_ARM: [[f32; 4]; 5] =
    crate::ink::components(meridian_design::viz::DIVERGING_RED_ARM);

/// How a plot's fill colour is scaled along its ramp: the plot's `colorScale`,
/// carried to the mark that paints a number column by the same route its
/// `colorScheme` takes.
///
/// `Linear` is what a plot drew before the key was read, and is the
/// [`Default`]. A key that names no scale brightfield draws is `Linear` too, as
/// the parser's warning says.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum ColourScale {
    /// The ramp runs from the domain's low end to its high end.
    #[default]
    Linear,
    /// The ramp runs from a pole through a midpoint to the other pole, about a
    /// pivot.
    Diverging {
        /// The pivot the plot wrote as `colorPivot`, or `None` to have it chosen
        /// from the rows drawn by [`diverging_scale`].
        pivot: Option<f64>,
        /// The plot's own `colorScheme`, or `None` when it wrote no scheme, which is
        /// the design system's blue-red pair rather than the sequential default.
        scheme: Option<SequentialScheme>,
        /// Where the scale's ends are taken from.
        ends: DivergingEnds,
    },
    /// The ramp runs along the logarithm of the value, so a column that spans
    /// orders of magnitude uses all of it. A value at or below zero takes the
    /// ramp's low end.
    Log,
    /// The ramp is cut into `steps` steps, each holding about the same number of
    /// the rows drawn.
    Quantile {
        /// How many steps: the plot's `colorN`, or nine when the plot omits it.
        steps: usize,
    },
}

impl ColourScale {
    /// The scale `plot` writes, a `$param` read as it stands now. A name no mark
    /// draws a ramp of its own for is [`ColourScale::Linear`]; a power or a
    /// symmetric logarithm is too, since the plot's settings bend that ramp once
    /// the marks have built it ([`crate::scale::apply_ramp_settings`]).
    #[must_use]
    pub fn of_plot(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> Self {
        if resolve_colour_scale_diverging(plot, params) {
            let settings = read_ramp_settings(plot, params, "color");
            Self::Diverging {
                pivot: resolve_colour_pivot(plot, params).map(|pivot| pivot / settings.shown()),
                scheme: resolve_colour_scheme_name(plot, params)
                    .and_then(SequentialScheme::from_wire),
                ends: DivergingEnds::of(&settings),
            }
        } else if resolve_colour_scale_log(plot, params) {
            Self::Log
        } else if resolve_colour_scale_quantile(plot, params) {
            Self::Quantile {
                steps: resolve_colour_steps(plot, params).unwrap_or(DEFAULT_QUANTILE_STEPS),
            }
        } else {
            Self::Linear
        }
    }
}

/// Where a diverging scale's ends are taken from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DivergingEnds {
    /// Even about the pivot, as far from it as the rows reach.
    #[default]
    Even,
    /// The rows' own, for the plot's settings to even along a transform or to
    /// leave as they are.
    Own,
    /// The ends of the rows above zero, the only ones a logarithm has a place
    /// for.
    Positive,
}

impl DivergingEnds {
    /// The ends the plot's colour settings ask for.
    #[must_use]
    pub fn of(settings: &RampSettings) -> Self {
        match settings.curve().kind {
            ScaleType::Log => Self::Positive,
            ScaleType::Linear if settings.symmetric != Some(false) => Self::Even,
            _ => Self::Own,
        }
    }

    /// A diverging fill scale over `values`, the rows drawn, with these ends:
    /// [`diverging_scale`]'s where they are even. A pivot with no logarithm is
    /// passed over on a scale that runs along one.
    #[must_use]
    pub fn scale(self, values: &[f64], pivot: Option<f64>, stops: Vec<[f32; 4]>) -> Option<Scale> {
        if self == Self::Even {
            return diverging_scale(values, pivot, stops);
        }
        let drawn = |v: &f64| v.is_finite() && (self == Self::Own || *v > 0.0);
        let kept: Vec<f64> = values.iter().copied().filter(drawn).collect();
        let pivot = diverging_pivot(&kept, pivot.filter(drawn))?;
        Some(Scale::Diverging {
            domain_min: kept.iter().copied().fold(pivot, f64::min),
            domain_max: kept.iter().copied().fold(pivot, f64::max),
            pivot,
            stops,
        })
    }

    /// `held`, another layer's scale, widened over `fresh`.
    pub(crate) fn widened(self, held: &Scale, fresh: &Scale) -> Scale {
        match (self, held, fresh) {
            (
                Self::Own | Self::Positive,
                Scale::Diverging {
                    domain_min,
                    domain_max,
                    pivot,
                    stops,
                },
                Scale::Diverging {
                    domain_min: low,
                    domain_max: high,
                    ..
                },
            ) => Scale::Diverging {
                domain_min: domain_min.min(*low),
                domain_max: domain_max.max(*high),
                pivot: *pivot,
                stops: stops.clone(),
            },
            _ => anchor_scale(held, fresh),
        }
    }
}

/// The ramp a diverging scale maps through, low pole → midpoint → high pole.
///
/// With no scheme written it is the design system's blue arm, the midpoint for
/// the mode `ink` is resolved for, and its red arm. A scheme written is that
/// scheme's own ramp, its middle colour at the pivot: viridis and blues are
/// drawn about the pivot as they stand, and rdbu is ColorBrewer's, red low and
/// blue high.
#[must_use]
pub fn diverging_stops(scheme: Option<SequentialScheme>, ink: &ChartInk) -> Vec<[f32; 4]> {
    match scheme {
        Some(scheme) => scheme.stops(),
        None => DIVERGING_BLUE_ARM
            .iter()
            .copied()
            .chain(std::iter::once(ink.diverging_mid.components))
            .chain(DIVERGING_RED_ARM.iter().copied())
            .collect(),
    }
}

/// brightfield's diverging pair as a file writes it: the blue pole, the light
/// theme's middle and the red pole. Mosaic has no scheme of that name, so the
/// file carries the colours, and Mosaic on a white page draws what brightfield
/// draws in light mode.
#[must_use]
pub fn own_diverging_range() -> [[f32; 4]; 3] {
    [
        DIVERGING_BLUE_ARM[0],
        ChartInk::for_mode(false).diverging_mid.components,
        DIVERGING_RED_ARM[DIVERGING_RED_ARM.len() - 1],
    ]
}

/// Whether `range` is brightfield's own pair, which is drawn as the design
/// system's ramp in the theme the chart is drawn in rather than as the three
/// colours written.
#[must_use]
pub fn is_own_diverging_range(range: &[[f32; 4]]) -> bool {
    // The tolerance absorbs the round trip through an eight-bit hex, which is
    // off by up to half a step, and is far below a visible change.
    const CLOSE: f32 = 1.0 / 255.0;
    let own = own_diverging_range();
    range.len() == own.len()
        && range
            .iter()
            .zip(own.iter())
            .all(|(a, b)| a.iter().zip(b).all(|(x, y)| (x - y).abs() <= CLOSE))
}

/// The pivot of a diverging scale over `values`, the rows drawn.
///
/// The one the plot wrote, if it wrote one. Otherwise zero when the rows hold a
/// negative value and a positive one, because the column then crosses the
/// origin and zero is the value above and below which it is read, and the
/// median of the rows when it does not. `None` for no rows.
#[must_use]
pub fn diverging_pivot(values: &[f64], written: Option<f64>) -> Option<f64> {
    if let Some(pivot) = written {
        return Some(pivot);
    }
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    let (lo, hi) = (sorted[0], sorted[sorted.len() - 1]);
    if lo < 0.0 && hi > 0.0 {
        return Some(0.0);
    }
    let mid = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    })
}

/// A diverging fill scale over `values`, the rows drawn, or `None` when there are no rows.
///
/// The pivot is [`diverging_pivot`]'s. The domain is even about it: both ends
/// the same distance from the pivot, the greater of the two distances the rows
/// reach, so each arm of the ramp is drawn at the same rate and the legend's
/// ends are as far from the pivot on one side as on the other. The arm on the
/// side the rows reach less far uses part of its colours.
#[must_use]
pub fn diverging_scale(
    values: &[f64],
    written_pivot: Option<f64>,
    stops: Vec<[f32; 4]>,
) -> Option<Scale> {
    let pivot = diverging_pivot(values, written_pivot)?;
    let finite = || values.iter().copied().filter(|v| v.is_finite());
    let lo = finite().fold(f64::INFINITY, f64::min);
    let hi = finite().fold(f64::NEG_INFINITY, f64::max);
    let reach = (pivot - lo).max(hi - pivot).max(0.0);
    Some(Scale::Diverging {
        domain_min: pivot - reach,
        domain_max: pivot + reach,
        pivot,
        stops,
    })
}

// The default colour palette — the Meridian "Harbour" categorical order (blue,
// gold, teal, red, violet, orange, plum, green), replacing Observable Plot's
// categorical10 — is [`ChartInk::categorical`], one table per mode. The ORDER is
// the colourblind-safety mechanism (chosen for maximum adjacent CVD distance
// jointly across BOTH modes) and is therefore data, never cosmetic — eight
// slots either side; beyond them `map_colour` folds the rest into the eighth,
// as "Other" (see deviations.yaml DEV-0004).

/// The legend label of the categories a Harbour colour scale has no hue left
/// for ([`Scale::colour_entries`]).
pub const OTHER_CATEGORY: &str = "Other";

/// Whether `range` matches Brightfield's built-in Harbour categorical palette
/// in light or dark mode (within 8-bit hex round-trip tolerance).
#[must_use]
pub fn is_harbour_palette(range: &[[f32; 4]]) -> bool {
    const CLOSE: f32 = 1.0 / 255.0;
    let matches = |target: &[[f32; 4]]| {
        range.len() == target.len()
            && range
                .iter()
                .zip(target.iter())
                .all(|(a, b)| a.iter().zip(b).all(|(x, y)| (x - y).abs() <= CLOSE))
    };
    matches(ChartInk::LIGHT.categorical) || matches(ChartInk::DARK.categorical)
}

/// Whether a categorical scale over `categories` folds its overflow into
/// "Other" rather than starting `palette` again: it does when the palette is
/// Harbour, in either mode, and there are more categories than it has hues.
pub(super) fn folds_into_other(categories: &[String], palette: &[[f32; 4]]) -> bool {
    categories.len() > palette.len()
        && (palette == ChartInk::LIGHT.categorical || palette == ChartInk::DARK.categorical)
}

#[cfg(test)]
mod tests {
    use crate::ink::ChartInk;

    use super::super::tests::{A, B, M};
    use super::super::Scale;
    use super::{
        diverging_pivot, diverging_scale, diverging_stops, SequentialScheme, OTHER_CATEGORY,
    };

    #[test]
    fn scheme_stops_and_wire_roundtrip() {
        for scheme in SequentialScheme::ALL {
            let stops = scheme.stops();
            assert!(stops.len() >= 5, "{scheme:?} has >= 5 stops");
            for s in &stops {
                for &c in s {
                    assert!(
                        (0.0..=1.0).contains(&c),
                        "{scheme:?} component {c} in range"
                    );
                }
            }
            assert_eq!(
                SequentialScheme::from_wire(scheme.wire_name()),
                Some(scheme),
                "{scheme:?} round-trips through its wire name"
            );
        }
        // Unknown / wrong-case names yield None; the parser warns of them
        // (`ParseWarning::UnreadColourKey`) and the plot draws the default.
        assert_eq!(SequentialScheme::from_wire("magma"), None);
        assert_eq!(SequentialScheme::from_wire("Viridis"), None);
        // The default scheme is viridis.
        assert_eq!(SequentialScheme::default(), SequentialScheme::Viridis);
    }

    /// The schemes this renderer draws — `SequentialScheme::ALL`, which `next`
    /// and `from_wire` both read — are the names the parser's warning accepts,
    /// in the same order, each is read back by `from_wire`, and the colour-cycle
    /// visits each once. A name on the parser's list and not on `ALL`, or on
    /// `ALL` and not on the parser's list, fails here. (A variant left off both
    /// is named by no file and cycled by no key, so nothing draws it and nothing
    /// warns of it: the two lists still agree.)
    #[test]
    fn a_scheme_is_drawn_exactly_when_the_parser_does_not_warn_of_it() {
        let drawn: Vec<&str> = SequentialScheme::ALL
            .iter()
            .map(|s| s.wire_name())
            .collect();
        assert_eq!(
            drawn,
            brightfield_spec::layout::DRAWN_COLOUR_SCHEMES,
            "the renderer's schemes and the parser's list are one list"
        );
        for name in brightfield_spec::layout::DRAWN_COLOUR_SCHEMES {
            assert!(
                SequentialScheme::from_wire(name).is_some(),
                "`{name}` is in the parser's list and the renderer must draw it"
            );
        }
        let mut walked = vec![SequentialScheme::default()];
        for _ in 1..SequentialScheme::ALL.len() {
            walked.push(walked.last().copied().unwrap().next());
        }
        assert_eq!(
            walked,
            SequentialScheme::ALL,
            "the cycle visits each scheme in order"
        );
        assert_eq!(
            walked.last().copied().unwrap().next(),
            SequentialScheme::default(),
            "and returns to its start"
        );
    }

    #[test]
    fn next_cycles_viridis_blues_turbo_meridian_rdbu() {
        // The transient colour-cycle order (meridian added by design phase 4
        // PR B, rdbu after it), wrapping back to the start after five presses.
        assert_eq!(SequentialScheme::Viridis.next(), SequentialScheme::Blues);
        assert_eq!(SequentialScheme::Blues.next(), SequentialScheme::Turbo);
        assert_eq!(SequentialScheme::Turbo.next(), SequentialScheme::Meridian);
        assert_eq!(SequentialScheme::Meridian.next(), SequentialScheme::Rdbu);
        assert_eq!(SequentialScheme::Rdbu.next(), SequentialScheme::Viridis);
        // Five cycles from any start return to it.
        for start in SequentialScheme::ALL {
            assert_eq!(
                start.next().next().next().next().next(),
                start,
                "{start:?} cycles in 5"
            );
        }
    }

    // --- design phase 4 PR B: the meridian scheme + Harbour palette carry the
    //     design crate's published values verbatim ---

    #[test]
    fn dsb_meridian_stops_match_design_crate() {
        let stops = SequentialScheme::Meridian.stops();
        let src = meridian_design::viz::SEQUENTIAL_MERIDIAN;
        assert_eq!(stops.len(), src.len(), "all 13 published steps carried");
        for (i, (stop, token)) in stops.iter().zip(src.iter()).enumerate() {
            assert_eq!(
                *stop,
                [token.r, token.g, token.b, token.a],
                "meridian stop {i} equals the design token"
            );
        }
        // The DEFAULT stays viridis — meridian is opt-in by name only.
        assert_eq!(SequentialScheme::default(), SequentialScheme::Viridis);
    }

    #[test]
    fn dsb_categorical_palette_is_harbour() {
        let src = meridian_design::viz::CATEGORICAL_LIGHT;
        assert_eq!(
            ChartInk::LIGHT.categorical.len(),
            src.len(),
            "8 Harbour slots"
        );
        for (i, (slot, token)) in ChartInk::LIGHT
            .categorical
            .iter()
            .zip(src.iter())
            .enumerate()
        {
            assert_eq!(
                *slot,
                [token.r, token.g, token.b, token.a],
                "Harbour slot {i} equals the design token (order is load-bearing)"
            );
        }
        // A 9th category never wraps to slot 1: the 8th and 9th fold into
        // "Other", in slot 8.
        let scale = Scale::Colour {
            categories: (0..9).map(|i| format!("c{i}")).collect(),
            palette: ChartInk::LIGHT.categorical.to_vec(),
        };
        for c in ["c7", "c8"] {
            assert_eq!(
                scale.map_colour(c),
                Some(ChartInk::LIGHT.categorical[7]),
                "{c} folds into Other in slot 8"
            );
        }
    }

    /// A column that has its own "Other" keeps it apart from the folded row:
    /// named among the first seven, it keeps its slot and the folded row says
    /// how many it holds; in the tail, it is one of those the row holds.
    #[test]
    fn a_real_other_category_reads_apart_from_the_folded_row() {
        let harbour = ChartInk::LIGHT.categorical;
        let labels = |categories: &[&str]| -> Vec<(String, [f32; 4])> {
            Scale::Colour {
                categories: categories.iter().map(|c| (*c).to_string()).collect(),
                palette: harbour.to_vec(),
            }
            .colour_entries()
            .into_iter()
            .map(|(label, colour)| (label.into_owned(), colour))
            .collect()
        };

        let named = labels(&["a", "b", "Other", "d", "e", "f", "g", "h", "i"]);
        assert_eq!(named.len(), 8);
        assert_eq!(named[2], ("Other".to_string(), harbour[2]));
        assert_eq!(named[7], ("Other (2)".to_string(), harbour[7]));

        let folded = labels(&["a", "b", "c", "d", "e", "f", "g", "Other", "i"]);
        assert_eq!(folded.len(), 8);
        assert_eq!(folded[7], (OTHER_CATEGORY.to_string(), harbour[7]));
    }

    #[test]
    fn dsb_spec_export_hex_agrees_with_design_crate() {
        // brightfield-spec carries the meridian ramp as CSS hex strings (the
        // serialise-time colorRange expansion) WITHOUT depending on the design
        // crate; this render-side test pins the two byte-equal so they can't
        // drift.
        let hex = brightfield_spec::parse::MERIDIAN_COLOR_RANGE_HEX;
        let src = meridian_design::viz::SEQUENTIAL_MERIDIAN;
        assert_eq!(hex.len(), src.len());
        for (i, (h, token)) in hex.iter().zip(src.iter()).enumerate() {
            assert_eq!(
                *h,
                token.hex(),
                "export hex stop {i} equals the design token"
            );
        }
    }
    /// The pivot is the one written; else 0 where the rows hold a negative and a
    /// positive value; else the median.
    #[test]
    fn the_pivot_is_written_or_zero_across_the_origin_or_the_median() {
        assert_eq!(diverging_pivot(&[1.0, 2.0, 3.0], Some(7.5)), Some(7.5));
        assert_eq!(diverging_pivot(&[-3.0, 1.0, 1.0, 10.0], None), Some(0.0));
        assert_eq!(diverging_pivot(&[1.0, 2.0, 9.0], None), Some(2.0));
        assert_eq!(diverging_pivot(&[5.0, 6.0, 7.0, 8.0], None), Some(6.5));
        assert_eq!(diverging_pivot(&[0.0, 4.0, 8.0], None), Some(4.0));
        assert_eq!(diverging_pivot(&[-5.0, -3.0, -1.0], None), Some(-3.0));
        assert_eq!(diverging_pivot(&[f64::NAN, 3.0], None), Some(3.0));
        assert_eq!(diverging_pivot(&[], None), None);
    }

    /// The domain is even about the pivot, the greater of the two reaches.
    #[test]
    fn a_diverging_domain_is_even_about_its_pivot() {
        let stops = vec![A, M, B];
        for (values, written, ends) in [
            (vec![0.0, 1.0, 2.0, 3.0, 9.0], Some(2.0), (-5.0, 9.0)),
            (vec![-5.0, -1.0, 0.0, 1.0], Some(0.0), (-5.0, 5.0)),
            (vec![-2.0, 7.0], None, (-7.0, 7.0)),
        ] {
            let Some(Scale::Diverging {
                domain_min,
                domain_max,
                pivot,
                ..
            }) = diverging_scale(&values, written, stops.clone())
            else {
                panic!("{values:?}: no diverging scale");
            };
            assert_eq!((domain_min, domain_max), ends, "{values:?}");
            assert_eq!(pivot - domain_min, domain_max - pivot, "{values:?}");
        }
        assert!(diverging_scale(&[], None, stops).is_none());
    }

    /// With no scheme the ramp is the design system's blue arm, the midpoint for
    /// the mode, and its red arm; the arms are the same in both modes and the
    /// midpoint is the one colour that moves. A scheme written is its own ramp.
    #[test]
    fn the_default_ramp_is_the_designs_arms_about_the_midpoint_for_the_mode() {
        use meridian_design::viz::{
            DIVERGING_BLUE_ARM, DIVERGING_MID_DARK, DIVERGING_MID_LIGHT, DIVERGING_RED_ARM,
        };
        let comps = |c: meridian_design::colour::Rgba| [c.r, c.g, c.b, c.a];
        let light = diverging_stops(None, &ChartInk::LIGHT);
        let dark = diverging_stops(None, &ChartInk::DARK);
        assert_eq!(light.len(), 11);
        assert_eq!(
            light[0],
            comps(DIVERGING_BLUE_ARM[0]),
            "the blue pole is first"
        );
        assert_eq!(
            light[4],
            comps(DIVERGING_BLUE_ARM[4]),
            "the blue arm ends lightest"
        );
        assert_eq!(light[5], comps(DIVERGING_MID_LIGHT), "the light midpoint");
        assert_eq!(dark[5], comps(DIVERGING_MID_DARK), "the dark midpoint");
        assert_eq!(
            light[6],
            comps(DIVERGING_RED_ARM[0]),
            "the red arm starts lightest"
        );
        assert_eq!(
            light[10],
            comps(DIVERGING_RED_ARM[4]),
            "the red pole is last"
        );
        assert_eq!(
            light[..5],
            dark[..5],
            "the blue arm does not move with the mode"
        );
        assert_eq!(
            light[6..],
            dark[6..],
            "the red arm does not move with the mode"
        );
        assert_ne!(light[5], dark[5]);
        for scheme in SequentialScheme::ALL {
            assert_eq!(
                diverging_stops(Some(scheme), &ChartInk::DARK),
                scheme.stops(),
                "{scheme:?}: a written scheme is its own ramp, whatever the mode"
            );
        }
    }

    /// `rdbu` is ColorBrewer's: red at the low end, white in the middle, blue at
    /// the high end — the reverse of the design pair.
    #[test]
    fn rdbu_runs_red_to_blue_through_white() {
        let stops = SequentialScheme::Rdbu.stops();
        let [lr, _, lb, _] = stops[0];
        let [hr, _, hb, _] = stops[stops.len() - 1];
        assert!(lr > lb, "the low end is red");
        assert!(hb > hr, "the high end is blue");
        assert_eq!(
            stops.len() % 2,
            1,
            "odd, so the middle stop sits at the pivot"
        );
        assert_eq!(stops[stops.len() / 2][..3], [0.9686, 0.9686, 0.9686]);
    }
}

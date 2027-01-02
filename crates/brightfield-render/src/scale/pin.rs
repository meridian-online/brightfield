//! Fixed positional domains, colour pins, and explicit colour overrides.

use brightfield_spec::ast::{ParamNode, PlotNode};
use brightfield_spec::layout::{
    read_ramp_settings, resolve_colour_domain, resolve_colour_range, resolve_colour_scale_quantize,
    resolve_colour_steps, ColourDomain, DomainReading, DomainReadings, FixedDomains, RampSettings,
    ScaleType, DEFAULT_COLOUR_STEPS,
};
use indexmap::IndexMap;

use crate::channel::Channel;
use crate::facet::HeldPanels;

use super::colour::{diverging_stops, is_own_diverging_range};
use super::{ramp_at, Ramp, Scale, ScaleSet};

/// One positional axis's pinned domain — the frame of reference a
/// `xDomain: Fixed` / `yDomain: Fixed` plot keeps while filters move the rows
/// underneath it.
///
/// A domain and nothing else. The pixel RANGE is deliberately not carried: a
/// range belongs to the layout the scale was inferred against, and a window
/// resize gives the same plot a new one. Applying a pin re-domains the scale
/// the current layout produced, so a pinned plot resizes like any other.
#[derive(Debug, Clone, PartialEq)]
pub enum PinnedDomain {
    /// A continuous numeric extent, from a [`Scale::Linear`].
    Linear(f64, f64),
    /// A microsecond-timestamp extent, from a [`Scale::Time`].
    Time(i64, i64),
    /// A categorical ORDER, from a [`Scale::Band`] — the list whose index
    /// assigns each category its slot along the axis. Pinning it is what keeps
    /// a filtered-away category's slot open instead of closing the gap and
    /// sliding every later category one place.
    Band(Vec<String>),
}

impl PinnedDomain {
    /// The pin `scale` hands back, or `None` for a scale carrying no positional
    /// domain to pin.
    ///
    /// [`Scale::Colour`], [`Scale::Sequential`] and [`Scale::Diverging`] answer
    /// `None` here because they are the COLOUR channels' scales; a positional axis does not resolve
    /// to one, and the explicit `colorDomain` instruction is a separate
    /// mechanism ([`ColourOverride`]).
    #[must_use]
    pub fn of(scale: &Scale) -> Option<Self> {
        if let Some((lo, hi)) = scale.number_domain() {
            return Some(Self::Linear(lo, hi));
        }
        match scale {
            Scale::Time {
                domain_min_us,
                domain_max_us,
                ..
            } => Some(Self::Time(*domain_min_us, *domain_max_us)),
            Scale::Band { categories, .. } => Some(Self::Band(categories.clone())),
            Scale::Linear { .. }
            | Scale::Log { .. }
            | Scale::Symlog { .. }
            | Scale::Pow { .. }
            | Scale::Colour { .. }
            | Scale::Sequential { .. }
            | Scale::Diverging { .. }
            | Scale::Quantized { .. }
            | Scale::LogSequential { .. }
            | Scale::Ramp(_)
            | Scale::Quantile { .. }
            | Scale::Sqrt { .. }
            | Scale::Symbol { .. } => None,
        }
    }

    /// `scale` re-domained onto this pin, keeping its own pixel range (and, for
    /// a band, its own padding).
    ///
    /// `None` when the pin and the scale are different kinds — a column that
    /// came back numeric at launch and categorical after a gesture has changed
    /// what the axis IS, and re-domaining across that would place rows by a
    /// rule neither render used. The freshly-inferred scale stands instead.
    #[must_use]
    pub(crate) fn applied_to(&self, scale: &Scale) -> Option<Scale> {
        match (self, scale) {
            // A log axis has no place for ends that reach zero.
            (Self::Linear(lo, _), Scale::Log { .. }) if log_ends_refused(*lo) => None,
            // Any scale over numbers takes the same pair and keeps its own
            // transform: the pin says what the domain IS, not how it maps onto
            // pixels.
            (Self::Linear(lo, hi), scale) if scale.number_type().is_some() => {
                Some(scale.with_number_domain(*lo, *hi))
            }
            (
                Self::Time(lo, hi),
                Scale::Time {
                    range_start,
                    range_end,
                    tuning,
                    ..
                },
            ) => Some(Scale::Time {
                domain_min_us: *lo,
                domain_max_us: *hi,
                range_start: *range_start,
                range_end: *range_end,
                tuning: *tuning,
            }),
            (
                Self::Band(categories),
                Scale::Band {
                    range_start,
                    range_end,
                    padding,
                    spacing,
                    ..
                },
            ) => Some(Scale::Band {
                categories: categories.clone(),
                range_start: *range_start,
                range_end: *range_end,
                padding: *padding,
                spacing: *spacing,
            }),
            _ => None,
        }
    }
}

/// One plot's pinned positional domains, captured from the scales its FIRST
/// composition drew against and re-applied to every later one.
///
/// **The capture moment is Mosaic's, trap included.** Mosaic's `Fixed` fixes a
/// domain after the first render, on whatever data the marks then hold, so a
/// plot whose first render is already filtered pins the filtered domain.
/// brightfield does the same rather than resolving an unfiltered extent the
/// author never asked for: `Fixed` is a portability instruction, and a spec
/// that renders differently here than in Mosaic has failed at the thing the
/// instruction exists for. `deviations.yaml` DEV-0005 records the scope that
/// is NOT read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PinnedDomains {
    /// The x axis's pin, once captured, or the ends the file wrote.
    pub x: Option<PinnedDomain>,
    /// The y axis's pin, once captured, or the ends the file wrote.
    pub y: Option<PinnedDomain>,
    /// The two numbers the file wrote for the x axis, as it wrote them
    /// ([`PinnedDomains::with_written_ends`]). `None` where the x pin is a domain
    /// held from the first composition.
    pub x_written: Option<(f64, f64)>,
    /// The two numbers the file wrote for the y axis, as it wrote them.
    pub y_written: Option<(f64, f64)>,
    /// The fill's colour scale's pin, once captured.
    pub colour: Option<ColourPin>,
    /// The stroke's colour scale's pin, once captured.
    pub stroke: Option<ColourPin>,
    /// The names a categorical colour scale listed when it was captured, in
    /// its own order, with the channel that carried it: the fill, or the
    /// stroke of a plot with no colour of names on its fill. See
    /// [`apply_colour_pin`].
    pub colour_names: Option<(Channel, Vec<String>)>,
    /// The small charts the plot had when it was first drawn, where its
    /// `fxDomain` or `fyDomain` is `Fixed`.
    pub panels: HeldPanels,
}

/// A colour scale's pinned domain: the two ends of a ramp, a diverging scale's
/// or a stepped one's, and a diverging scale's pivot, held from the plot's first
/// draw under `colorDomain: Fixed`, so a value keeps its colour while a filter
/// on another tile moves the rows. A categorical colour has no ends: its names
/// are held beside this pin ([`PinnedDomains::colour_names`]), from the fill or
/// the stroke. The fill and the stroke each have a scale of their own, and so a
/// pin of their own.
#[derive(Debug, Clone, PartialEq)]
pub struct ColourPin {
    /// The low end.
    pub lo: f64,
    /// The high end.
    pub hi: f64,
    /// A diverging scale's pivot. `None` for a ramp or steps.
    pub pivot: Option<f64>,
    /// A quantile scale's step edges, held so the cuts keep their values. `None`
    /// for the other scales.
    pub cuts: Option<Vec<f64>>,
}

impl ColourPin {
    /// The pin `scale` hands back, or `None` for a scale with no ends.
    #[must_use]
    pub fn of(scale: &Scale) -> Option<Self> {
        match scale {
            Scale::Sequential {
                domain_min,
                domain_max,
                ..
            }
            | Scale::Quantized {
                domain_min,
                domain_max,
                ..
            }
            | Scale::LogSequential {
                domain_min,
                domain_max,
                ..
            } if *domain_min > 0.0 || !matches!(scale, Scale::LogSequential { .. }) => Some(Self {
                lo: *domain_min,
                hi: *domain_max,
                pivot: None,
                cuts: None,
            }),
            Scale::Quantile { thresholds, .. } => Some(Self {
                lo: *thresholds.first()?,
                hi: *thresholds.last()?,
                pivot: None,
                cuts: Some(thresholds.clone()),
            }),
            Scale::Diverging {
                domain_min,
                domain_max,
                pivot,
                ..
            } => Some(Self {
                lo: *domain_min,
                hi: *domain_max,
                pivot: Some(*pivot),
                cuts: None,
            }),
            // The settings move a held domain's ends as they moved these.
            Scale::Ramp(Ramp {
                curve, unsettled, ..
            }) => Some(Self {
                lo: unsettled.0,
                hi: unsettled.1,
                pivot: curve.pivot,
                cuts: None,
            }),
            _ => None,
        }
    }

    /// `scale` re-domained onto this pin, keeping its own colours. `None` where
    /// the scale is not of the pin's kind.
    fn applied_to(&self, scale: &Scale) -> Option<Scale> {
        match (scale, self.pivot) {
            (Scale::Sequential { stops, .. }, None) => Some(Scale::Sequential {
                domain_min: self.lo,
                domain_max: self.hi,
                stops: stops.clone(),
            }),
            (Scale::Quantized { colours, .. }, None) => Some(Scale::Quantized {
                domain_min: self.lo,
                domain_max: self.hi,
                colours: colours.clone(),
            }),
            (Scale::LogSequential { stops, .. }, None) => Some(Scale::LogSequential {
                domain_min: self.lo,
                domain_max: self.hi,
                stops: stops.clone(),
            }),
            (
                Scale::Quantile {
                    colours, values, ..
                },
                None,
            ) => self
                .cuts
                .as_ref()
                // A step count that has changed (`colorN` through a param) keeps
                // the fresh scale, whose cuts are for the count asked for now.
                .filter(|cuts| cuts.len() == colours.len() + 1)
                .map(|cuts| Scale::Quantile {
                    thresholds: cuts.clone(),
                    colours: colours.clone(),
                    values: values.clone(),
                }),
            (Scale::Diverging { stops, .. }, Some(pivot)) => Some(Scale::Diverging {
                domain_min: self.lo,
                domain_max: self.hi,
                pivot,
                stops: stops.clone(),
            }),
            _ => None,
        }
    }
}

/// Re-domain `scales`' fill and stroke onto their colour pins, in place. A scale
/// of another kind from its pin, or with no pin, is left as inference made it.
///
/// Pinned names go onto a categorical scale of the channel they were pinned
/// from, the fill or the stroke: the scale lists the pinned names first, in
/// their pinned order, so each keeps its colour and its row in a legend while
/// a filter takes its rows away, and a name the rows hold now that was not
/// pinned follows them
/// (`pinned_names_keep_their_order_and_colours_on_the_fill_and_on_the_stroke`).
pub fn apply_colour_pin(scales: &mut ScaleSet, pins: &PinnedDomains) {
    if let Some((channel, names)) = &pins.colour_names {
        if let Some(Scale::Colour {
            categories,
            palette,
        }) = scales.get(*channel)
        {
            let later = categories.iter().filter(|c| !names.contains(c));
            let categories = names.iter().chain(later).cloned().collect();
            let palette = palette.clone();
            scales.insert(
                *channel,
                Scale::Colour {
                    categories,
                    palette,
                },
            );
        }
    }
    for (channel, pin) in [
        (Channel::Fill, &pins.colour),
        (Channel::Stroke, &pins.stroke),
    ] {
        let pinned = pin
            .as_ref()
            .zip(scales.get(channel))
            .and_then(|(pin, scale)| pin.applied_to(scale));
        if let Some(pinned) = pinned {
            scales.insert(channel, pinned);
        }
    }
}

impl PinnedDomains {
    /// Whether nothing is pinned — the state of every plot whose spec asks for
    /// no pin. A set holding a colour pin alone is not empty, though
    /// [`apply_pinned_domains`], which reads the positional pins, is a no-op on it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.x.is_none()
            && self.y.is_none()
            && self.colour.is_none()
            && self.stroke.is_none()
            && self.colour_names.is_none()
    }

    /// These pins with each axis the file wrote two numbers for pinned to those
    /// ends, and each axis it listed categories for pinned to that order, over
    /// any domain held for it. A listed order is not marked as written ends: it
    /// fixes a band, which has no ends for a row to fall past.
    ///
    /// Taken afresh each composition from [`brightfield_spec::layout::read_domains_in`]
    /// and not stored with the pins a plot holds between compositions, so a
    /// `$param` that holds the ends is read as it stands now. An axis the file
    /// wrote no ends for is left as it was.
    ///
    /// `readings` holds the numbers as the file wrote them, and `data` the same
    /// ends in the data's own numbers
    /// ([`brightfield_spec::layout::data_domains_in`]), which are what a scale
    /// over numbers is pinned to.
    #[must_use]
    pub fn with_written_ends(mut self, readings: &DomainReadings, data: &DomainReadings) -> Self {
        for (reading, data, pin, written) in [
            (&readings.x, &data.x, &mut self.x, &mut self.x_written),
            (&readings.y, &data.y, &mut self.y, &mut self.y_written),
        ] {
            if let (Some(ends), Some((lo, hi))) = (reading.ends(), data.ends()) {
                *pin = Some(PinnedDomain::Linear(lo, hi));
                *written = Some(ends);
            } else if let DomainReading::Categories { values, .. } = reading {
                *pin = Some(PinnedDomain::Band(values.clone()));
            }
        }
        self
    }

    /// Capture, from `scales`, each axis `request` asks to pin and this does not
    /// hold yet.
    ///
    /// Idempotent after the first capture: an axis already pinned is left
    /// alone, which is what makes this safe to call on every composition and is
    /// where "the FIRST render" is enforced. An axis whose scale is absent (a
    /// mark whose batch was empty) captures nothing and is offered the same
    /// chance on the next composition.
    pub fn capture(&mut self, scales: &ScaleSet, request: FixedDomains) {
        for (wanted, slot, channel) in [
            (request.x, &mut self.x, Channel::X),
            (request.y, &mut self.y, Channel::Y),
        ] {
            if !wanted || slot.is_some() {
                continue;
            }
            *slot = scales.get(channel).and_then(PinnedDomain::of);
        }
        for (slot, channel) in [
            (&mut self.colour, Channel::Fill),
            (&mut self.stroke, Channel::Stroke),
        ] {
            if request.colour && slot.is_none() {
                *slot = scales.get(channel).and_then(ColourPin::of);
            }
        }
        // A colour of names has no ends. It is on the fill, or on the stroke
        // of a plot whose fill has no names, as a line's is.
        if request.colour && self.colour_names.is_none() {
            self.colour_names = [Channel::Fill, Channel::Stroke]
                .into_iter()
                .find_map(|channel| match scales.get(channel) {
                    Some(Scale::Colour { categories, .. }) if !categories.is_empty() => {
                        Some((channel, categories.clone()))
                    }
                    _ => None,
                });
        }
    }
}

/// Whether a log axis refuses ends whose low end is `lo`: a log axis does not
/// reach zero or go below it, and ends through zero draw an axis of unlabeled
/// ticks with every mark against one edge. It is the judge [`apply_pinned_domains`]
/// leaves such ends through, so the axis runs over its rows, and the warning and
/// the shelf's range row ask it too.
#[must_use]
pub fn log_ends_refused(lo: f64) -> bool {
    lo <= 0.0
}

/// Whether two numbers written as an axis's ends fix the ends of the axis
/// `scale` draws: a linear, log, symlog or power axis, whose domain is a numeric pair.
/// A date axis's ends are instants and a band axis's are names, so two numbers
/// change nothing on either.
///
/// It is the judge [`apply_pinned_domains`] draws through, since it asks the
/// pin itself whether it lands, and the composition warns through it, so the
/// ends the draw leaves unfixed are the ends that were named.
#[must_use]
pub fn written_ends_apply(scale: &Scale) -> bool {
    // A pair above zero, since a log axis leaves ends that reach zero and this
    // asks the kind of axis, not the ends.
    PinnedDomain::Linear(1.0, 2.0).applied_to(scale).is_some()
}

/// Whether every category of the band `scale` draws is a number: the band a
/// bar over a number column stands on.
fn is_number_band(scale: &Scale) -> bool {
    matches!(scale, Scale::Band { categories, .. }
        if !categories.is_empty() && categories.iter().all(|c| c.parse::<f64>().is_ok()))
}

/// Whether what a file wrote as an axis's domain changes the axis `scale`
/// draws. Two numbers fix the ends of a linear, log, symlog or power axis
/// ([`written_ends_apply`]), and are the two categories of a band of numbers;
/// a listed order fixes a band's order; nothing else applies.
///
/// It is the judge [`apply_pinned_domains`] draws through and the composition
/// warns through, so a domain the draw leaves unread is a domain that was named.
#[must_use]
pub fn written_domain_applies(reading: &DomainReading, scale: &Scale) -> bool {
    match reading {
        DomainReading::Ends { .. } => written_ends_apply(scale) || is_number_band(scale),
        DomainReading::Categories { .. } => matches!(scale, Scale::Band { .. }),
        DomainReading::Absent | DomainReading::Refused { .. } => false,
    }
}

/// `scale` re-domained onto `pin`, which the file wrote as the two numbers
/// `written` when it is set. Two numbers written on a band of numbers are its two
/// categories, low first, named as the band names a number; any other pin
/// lands through [`PinnedDomain::applied_to`].
fn pinned_onto(pin: &PinnedDomain, written: Option<(f64, f64)>, scale: &Scale) -> Option<Scale> {
    match (written, scale) {
        (
            Some((lo, hi)),
            Scale::Band {
                range_start,
                range_end,
                padding,
                spacing,
                ..
            },
        ) if is_number_band(scale) => Some(Scale::Band {
            categories: vec![lo.to_string(), hi.to_string()],
            range_start: *range_start,
            range_end: *range_end,
            padding: *padding,
            spacing: *spacing,
        }),
        _ => pin.applied_to(scale),
    }
}

/// Re-domain `scales`' positional channels onto `pins`, in place.
///
/// A channel with no pin, or whose freshly-inferred scale is a different kind
/// from its pin, is left exactly as inference produced it — so an empty
/// [`PinnedDomains`] leaves the whole set untouched.
pub fn apply_pinned_domains(scales: &mut ScaleSet, pins: &PinnedDomains) {
    for (pin, written, channel) in [
        (&pins.x, pins.x_written, Channel::X),
        (&pins.y, pins.y_written, Channel::Y),
    ] {
        let Some(pin) = pin else { continue };
        let Some(scale) = scales.get(channel) else {
            continue;
        };
        if let Some(pinned) = pinned_onto(pin, written, scale) {
            scales.insert(channel, pinned);
        }
    }
}

/// A plot's explicit colour-scale override — Mosaic's `colorDomain` /
/// `colorRange` attributes, read from the plot by [`ColourOverride::of_plot`]
/// (literal arrays, or `$param` references into literal-value params — the
/// weather.yaml shape) and applied by [`apply_colour_override`] AFTER scale
/// inference, the marks' `augment_scales` and a sampled plot's restoration, so
/// the author's explicit domain/range wins over column inference, the
/// density-family ramp builders and the categories a sample put back.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColourOverride {
    /// Explicit categorical domain (the category ORDER, which fixes each
    /// category's palette slot) from a string-array `colorDomain`.
    pub categories: Option<Vec<String>>,
    /// Explicit continuous domain endpoints from a 2-numeric `colorDomain`.
    pub domain: Option<(f64, f64)>,
    /// Explicit colours from `colorRange` — the categorical palette, or the
    /// evenly-spaced sequential ramp stops (2 endpoints interpolate as a
    /// two-stop ramp; k stops as a k-stop ramp).
    pub range: Option<Vec<[f32; 4]>>,
    /// The count of steps a plot's `colorScale: quantize` cuts a number column
    /// into: `colorN` when the plot gives a count, the default five when it does
    /// not. `None` for a plot that does not step, which keeps its continuous
    /// ramp. A `colorRange` of two or more colours gives the steps their colours
    /// and their count, whatever this says.
    pub steps: Option<usize>,
    /// Apply to a categorical colour scale and a stroke ramp only, leaving a
    /// fill ramp as it is: how a plot with no dot reads the keys. A stroke ramp
    /// is a line's split by a number column, which the keys set.
    pub categorical_only: bool,
    /// The plot's other settings for its colour scale, which bend a ramp once
    /// its ends and colours are set. `domain` above is already in the data's
    /// numbers where these say the file writes percent.
    pub ramp: RampSettings,
    /// `ramp` bends a fill ramp even under `categorical_only`: a choropleth's.
    pub bends_fill: bool,
}

impl ColourOverride {
    /// The override `plot` writes, as its params hold their values now.
    ///
    /// `colorDomain` is two numbers, low then high, or a list of categories;
    /// `colorRange` is a list of colours. A value that is neither, `Fixed`
    /// among them, and a `colorRange` with an entry that is no colour, are read
    /// as no override, so a plot that wrote only those draws as a file without
    /// the keys (`fixed_and_values_that_are_no_domain_draw_as_a_file_without_the_key`).
    #[must_use]
    pub fn of_plot(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> Self {
        let ramp = read_ramp_settings(plot, params, "color");
        let (categories, domain) = match resolve_colour_domain(plot, params) {
            Some(ColourDomain::Categories(names)) => (Some(names), None),
            Some(ColourDomain::Ends(lo, hi)) => (None, Some(ramp.in_data((lo, hi)))),
            None => (None, None),
        };
        let range = resolve_colour_range(plot, params).and_then(|names| {
            names
                .into_iter()
                .map(|name| crate::mark::parse_colour_literal(name).map(|c| c.components))
                .collect::<Option<Vec<[f32; 4]>>>()
        });
        let steps = resolve_colour_scale_quantize(plot, params)
            .then(|| resolve_colour_steps(plot, params).unwrap_or(DEFAULT_COLOUR_STEPS));
        Self {
            categories,
            domain,
            range,
            steps,
            categorical_only: false,
            ramp,
            bends_fill: false,
        }
    }

    /// Only the settings that bend a ramp, for a plot whose fill keeps the ends
    /// and colours its marks give it: a choropleth.
    #[must_use]
    pub fn bending_only(self) -> Self {
        Self {
            ramp: self.ramp,
            categorical_only: true,
            bends_fill: true,
            ..Self::default()
        }
    }

    /// This override as a plot with no dot reads it: its categories and colours
    /// for a categorical scale, and nothing for a ramp.
    #[must_use]
    pub fn categorical_only(self) -> Self {
        Self {
            categorical_only: true,
            ..self
        }
    }

    /// The ends the file writes for a ramp, where its scale has a place for
    /// them: a logarithm has none for an end at or below zero.
    #[must_use]
    pub(super) fn ramp_ends(&self) -> Option<(f64, f64)> {
        let log = self.ramp.curve().kind == ScaleType::Log;
        self.domain.filter(|(lo, _)| !log || *lo > 0.0)
    }

    /// Whether the override carries nothing to apply.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.categories.is_none()
            && self.domain.is_none()
            && self.range.is_none()
            && self.steps.is_none()
            && self.ramp == RampSettings::default()
    }
}

/// Apply an explicit `colorDomain`/`colorRange` override to the colour-bearing
/// channels (Fill / Stroke) of `set`, in place.
///
/// - A categorical [`Scale::Colour`] takes the override's category order and/or
///   palette (so `colorDomain: [a, b]` + `colorRange: [c1, c2]` pins `a → c1`,
///   `b → c2` regardless of data order).
/// - A continuous [`Scale::Sequential`] takes the override's `[lo, hi]` domain
///   and/or its colours as the evenly-spaced ramp stops.
/// - A [`Scale::Diverging`] takes the same two, and keeps its pivot: the domain
///   is drawn as written, so a fixed domain uneven about the pivot gives each
///   arm its own span and not an even one (deviations.yaml DEV-0010). With an odd
///   count of colours the middle one is at the pivot.
/// - Positional scales and absent channels are untouched; an override facet
///   that does not fit the scale kind (e.g. `categories` against a Sequential)
///   is ignored.
pub fn apply_colour_override(set: &mut ScaleSet, ov: &ColourOverride) {
    for ch in [Channel::Fill, Channel::Stroke] {
        let Some(scale) = set.get(ch) else { continue };
        let new = match scale {
            Scale::Colour {
                categories,
                palette,
            } => {
                let categories = ov.categories.clone().unwrap_or_else(|| categories.clone());
                let palette = ov.range.clone().unwrap_or_else(|| palette.clone());
                if categories.is_empty() || palette.is_empty() {
                    continue;
                }
                Scale::Colour {
                    categories,
                    palette,
                }
            }
            // A categorical-only override leaves a fill ramp alone. A stroke
            // ramp is a line's split by a number column, and the plot's
            // colour keys set it as they set a dot's fill ramp.
            Scale::Sequential { .. }
            | Scale::Diverging { .. }
            | Scale::LogSequential { .. }
            | Scale::Ramp(_)
            | Scale::Quantile { .. }
                if ov.categorical_only && ch == Channel::Fill =>
            {
                continue
            }
            Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            } => {
                let (domain_min, domain_max) = ov.domain.unwrap_or((*domain_min, *domain_max));
                let given = ov.range.as_ref().filter(|r| r.len() >= 2);
                match ov.steps {
                    // Cut after the domain is fixed, so the steps divide the
                    // domain the plot draws. A `colorRange` gives the steps their
                    // colours, one each, and so their count.
                    Some(steps) => match given {
                        Some(colours) => Scale::Quantized {
                            domain_min,
                            domain_max,
                            colours: colours.clone(),
                        },
                        None => Scale::quantized(domain_min, domain_max, stops, steps),
                    },
                    None => Scale::Sequential {
                        domain_min,
                        domain_max,
                        // A ramp needs at least two stops to interpolate.
                        stops: given.cloned().unwrap_or_else(|| stops.clone()),
                    },
                }
            }
            Scale::Diverging {
                domain_min,
                domain_max,
                pivot,
                stops,
            } => {
                let (domain_min, domain_max) = ov.ramp_ends().unwrap_or((*domain_min, *domain_max));
                // brightfield's own pair draws the design system's ramp in the
                // theme the set is drawn in: the file's three colours are the
                // light theme's, and a scheme written beside the pair is not
                // what the pair draws.
                let stops = match &ov.range {
                    Some(r) if is_own_diverging_range(r) => diverging_stops(None, &set.ink()),
                    Some(r) if r.len() >= 2 => r.clone(),
                    _ => stops.clone(),
                };
                Scale::Diverging {
                    domain_min,
                    domain_max,
                    pivot: *pivot,
                    stops,
                }
            }
            // The ends a log ramp runs between are the data's own, and a written
            // domain only holds where it is on the logarithm (both ends positive).
            Scale::LogSequential {
                domain_min,
                domain_max,
                stops,
            } => {
                let (domain_min, domain_max) = ov
                    .domain
                    .filter(|(lo, hi)| *lo > 0.0 && hi > lo)
                    .unwrap_or((*domain_min, *domain_max));
                Scale::LogSequential {
                    domain_min,
                    domain_max,
                    stops: ov
                        .range
                        .as_ref()
                        .filter(|r| r.len() >= 2)
                        .cloned()
                        .unwrap_or_else(|| stops.clone()),
                }
            }
            // The cuts are the data's own; a written colour range gives the
            // steps their colours, sampled at as many as there are steps.
            Scale::Quantile {
                thresholds,
                colours,
                values,
            } => {
                let colours = match ov.range.as_ref().filter(|r| r.len() >= 2) {
                    Some(range) => (0..colours.len())
                        .map(|i| {
                            let t = if colours.len() == 1 {
                                0.0
                            } else {
                                i as f64 / (colours.len() - 1) as f64
                            };
                            ramp_at(range, t)
                        })
                        .collect(),
                    None => colours.clone(),
                };
                Scale::Quantile {
                    thresholds: thresholds.clone(),
                    colours,
                    values: values.clone(),
                }
            }
            _ => continue,
        };
        set.insert(ch, new);
    }
}

#[cfg(test)]
mod tests {
    use brightfield_spec::layout::{DomainReadings, FixedDomains};

    use crate::channel::Channel;
    use crate::ink::ChartInk;

    use super::super::colour::{
        diverging_stops, is_own_diverging_range, own_diverging_range, SequentialScheme,
    };
    use super::super::{Scale, ScaleSet};
    use super::{
        apply_colour_override, apply_colour_pin, apply_pinned_domains, written_ends_apply,
        ColourOverride, ColourPin, PinnedDomain, PinnedDomains,
    };

    #[test]
    fn dsb_colour_override_pins_categorical_domain_and_range() {
        // Data-order inference gave b-then-a; the explicit override pins the
        // author's domain order and palette, so a → #111111, b → #222222
        // regardless of data arrival order.
        let mut set = ScaleSet::new();
        set.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["b".into(), "a".into()],
                palette: ChartInk::LIGHT.categorical.to_vec(),
            },
        );
        let c1 = [0x11 as f32 / 255.0; 3];
        let c2 = [0x22 as f32 / 255.0; 3];
        let ov = ColourOverride {
            categories: Some(vec!["a".into(), "b".into()]),
            domain: None,
            range: Some(vec![[c1[0], c1[1], c1[2], 1.0], [c2[0], c2[1], c2[2], 1.0]]),
            steps: None,
            categorical_only: false,
            ..Default::default()
        };
        apply_colour_override(&mut set, &ov);
        let scale = set.get(Channel::Fill).expect("fill scale kept");
        assert_eq!(scale.map_colour("a"), Some([c1[0], c1[1], c1[2], 1.0]));
        assert_eq!(scale.map_colour("b"), Some([c2[0], c2[1], c2[2], 1.0]));
    }

    #[test]
    fn dsb_colour_override_two_stop_ramp_and_domain() {
        // A 2-endpoint colorRange becomes a two-stop ramp; a 2-numeric
        // colorDomain replaces the inferred endpoints.
        let mut set = ScaleSet::new();
        set.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 40.0,
                stops: SequentialScheme::Viridis.stops(),
            },
        );
        let lo = [0.0, 0.0, 0.0, 1.0];
        let hi = [1.0, 1.0, 1.0, 1.0];
        let ov = ColourOverride {
            categories: None,
            domain: Some((0.0, 100.0)),
            range: Some(vec![lo, hi]),
            steps: None,
            categorical_only: false,
            ..Default::default()
        };
        apply_colour_override(&mut set, &ov);
        let scale = set.get(Channel::Fill).expect("fill scale kept");
        match scale {
            Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            } => {
                assert_eq!(
                    (*domain_min, *domain_max),
                    (0.0, 100.0),
                    "explicit domain wins"
                );
                assert_eq!(stops.len(), 2, "two-stop ramp");
            }
            other => panic!("expected Sequential, got {other:?}"),
        }
        // The midpoint interpolates halfway between the endpoints.
        let mid = scale.map_continuous(50.0);
        for c in &mid[..3] {
            assert!((c - 0.5).abs() < 1e-6, "midpoint interpolates, got {mid:?}");
        }
        // A partial override leaves the untouched facets alone: a positional
        // scale is never touched.
        let mut pos = ScaleSet::new();
        pos.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 0.0,
                range_end: 10.0,
                tuning: Default::default(),
            },
        );
        apply_colour_override(&mut pos, &ov);
        assert!(
            matches!(
                pos.get(Channel::X),
                Some(Scale::Linear { domain_min, domain_max, range_start, range_end, .. })
                    if *domain_min == 0.0 && *domain_max == 1.0
                        && *range_start == 0.0 && *range_end == 10.0
            ),
            "positional scales untouched"
        );
    }
    /// The pin carries a DOMAIN and nothing else, so applying it onto a scale
    /// built for a different layout keeps that layout's pixel range. A window
    /// resize gives a plot a new range; a pinned plot has to resize with it.
    #[test]
    fn a_pin_re_domains_a_scale_without_touching_its_range() {
        let pin = PinnedDomain::of(&Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        })
        .expect("a linear scale offers a pin");

        let mut set = ScaleSet::new();
        set.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 10.0,
                domain_max: 20.0,
                range_start: 40.0,
                range_end: 900.0,
                tuning: Default::default(),
            },
        );
        apply_pinned_domains(
            &mut set,
            &PinnedDomains {
                x: Some(pin),
                ..PinnedDomains::default()
            },
        );
        match set.get(Channel::X).expect("x scale kept") {
            Scale::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
                ..
            } => {
                assert_eq!((*domain_min, *domain_max), (0.0, 100.0), "domain pinned");
                assert_eq!(
                    (*range_start, *range_end),
                    (40.0, 900.0),
                    "the range is the current layout's, not the pin's"
                );
            }
            other => panic!("expected a linear scale, got {other:?}"),
        }
    }

    /// A band pin carries the category ORDER, which is what assigns each
    /// category its slot. Pinning it is how a filtered-away category keeps its
    /// place instead of every later one sliding along.
    #[test]
    fn a_band_pin_restores_the_categories_a_filter_removed() {
        let pin = PinnedDomain::of(&Scale::Band {
            categories: vec!["a".into(), "b".into(), "c".into()],
            range_start: 0.0,
            range_end: 300.0,
            padding: 0.1,
            spacing: None,
        })
        .expect("a band scale offers a pin");

        let mut set = ScaleSet::new();
        set.insert(
            Channel::X,
            Scale::Band {
                categories: vec!["a".into()],
                range_start: 0.0,
                range_end: 300.0,
                padding: 0.2,
                spacing: None,
            },
        );
        apply_pinned_domains(
            &mut set,
            &PinnedDomains {
                x: Some(pin),
                ..PinnedDomains::default()
            },
        );
        match set.get(Channel::X).expect("x scale kept") {
            Scale::Band {
                categories,
                padding,
                ..
            } => {
                assert_eq!(categories, &["a", "b", "c"], "every slot is back, in order");
                assert!(
                    (*padding - 0.2).abs() < f64::EPSILON,
                    "padding belongs to the current scale, not the pin"
                );
            }
            other => panic!("expected a band scale, got {other:?}"),
        }
    }

    /// A colour channel offers no positional pin: `colorDomain` is a separate
    /// instruction with its own mechanism ([`ColourOverride`]).
    #[test]
    fn colour_scales_offer_no_positional_pin() {
        assert!(PinnedDomain::of(&Scale::Colour {
            categories: vec!["a".into()],
            palette: ChartInk::LIGHT.categorical.to_vec(),
        })
        .is_none());
        assert!(PinnedDomain::of(&Scale::Sequential {
            domain_min: 0.0,
            domain_max: 1.0,
            stops: vec![[0.0; 4], [1.0; 4]],
        })
        .is_none());
    }

    /// A column that came back numeric at launch and categorical after a
    /// gesture has changed what the axis IS. Re-domaining across that would
    /// place rows by a rule neither render used, so the fresh scale stands.
    #[test]
    fn a_pin_of_the_wrong_kind_leaves_the_fresh_scale_alone() {
        let mut set = ScaleSet::new();
        set.insert(
            Channel::X,
            Scale::Band {
                categories: vec!["a".into(), "b".into()],
                range_start: 0.0,
                range_end: 300.0,
                padding: 0.1,
                spacing: None,
            },
        );
        apply_pinned_domains(
            &mut set,
            &PinnedDomains {
                x: Some(PinnedDomain::Linear(0.0, 100.0)),
                ..PinnedDomains::default()
            },
        );
        match set.get(Channel::X).expect("x scale kept") {
            Scale::Band { categories, .. } => {
                assert_eq!(categories, &["a", "b"], "the fresh band scale is untouched");
            }
            other => panic!("expected the band scale to survive, got {other:?}"),
        }
    }

    /// **Two numbers fix a linear, log or symlog axis and no other.** A date
    /// axis's ends are instants and a band axis's are names, so the judge the
    /// draw and the warning both ask says no for them, and a colour ramp is not a
    /// positional axis at all.
    #[test]
    fn written_ends_apply_to_a_numeric_axis_and_to_no_other() {
        let linear = |kind: &str| match kind {
            "linear" => Scale::Linear {
                domain_min: 1.0,
                domain_max: 9.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
            "log" => Scale::Log {
                domain_min: 1.0,
                domain_max: 9.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
            _ => Scale::Symlog {
                domain_min: 1.0,
                domain_max: 9.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        };
        for kind in ["linear", "log", "symlog"] {
            assert!(written_ends_apply(&linear(kind)), "{kind}");
        }
        let time = Scale::Time {
            domain_min_us: 0,
            domain_max_us: 1_000_000,
            range_start: 0.0,
            range_end: 100.0,
            tuning: Default::default(),
        };
        let band = Scale::Band {
            categories: vec!["a".into(), "b".into()],
            range_start: 0.0,
            range_end: 100.0,
            padding: 0.1,
            spacing: None,
        };
        assert!(!written_ends_apply(&time), "a date axis takes no numbers");
        assert!(!written_ends_apply(&band), "a band axis takes no numbers");
    }

    /// **The ends a file wrote are laid over the pins a plot holds, axis by
    /// axis.** An axis the file wrote two numbers for is pinned to them and
    /// marked as written, over whatever domain was held for it; an axis it wrote
    /// nothing, or a refused value, for keeps the pin it held and is not marked.
    #[test]
    fn written_ends_are_laid_over_the_held_pins_per_axis() {
        use brightfield_spec::layout::DomainReading;
        let laid = |pins: PinnedDomains, ends: DomainReadings| pins.with_written_ends(&ends, &ends);
        let held = PinnedDomains {
            x: Some(PinnedDomain::Linear(10.0, 20.0)),
            y: Some(PinnedDomain::Linear(30.0, 40.0)),
            ..PinnedDomains::default()
        };

        let x_written = laid(
            held.clone(),
            DomainReadings {
                x: DomainReading::Ends {
                    key: "xDomain",
                    lo: 0.0,
                    hi: 100.0,
                },
                y: DomainReading::Absent,
            },
        );
        assert_eq!(x_written.x, Some(PinnedDomain::Linear(0.0, 100.0)));
        assert_eq!(x_written.x_written, Some((0.0, 100.0)));
        assert_eq!(
            x_written.y,
            Some(PinnedDomain::Linear(30.0, 40.0)),
            "y keeps the pin it held"
        );
        assert_eq!(x_written.y_written, None);

        let refused = laid(
            held.clone(),
            DomainReadings {
                x: DomainReading::Refused {
                    key: "xDomain",
                    value: "[100, 0]".to_string(),
                },
                y: DomainReading::Absent,
            },
        );
        assert_eq!(refused, held, "a refused value changes no pin");

        let from_nothing = laid(
            PinnedDomains::default(),
            DomainReadings {
                x: DomainReading::Absent,
                y: DomainReading::Ends {
                    key: "yDomain",
                    lo: -1.0,
                    hi: 1.0,
                },
            },
        );
        assert_eq!(from_nothing.x, None);
        assert_eq!(from_nothing.y, Some(PinnedDomain::Linear(-1.0, 1.0)));
        assert_eq!(from_nothing.y_written, Some((-1.0, 1.0)));
        assert_eq!(from_nothing.x_written, None);
    }

    /// **Nothing pinned, nothing written.** The default path through
    /// `build_multi_mark_scene_with_domains` passes an empty set, so this is
    /// what makes a spec asking for no pin take the behaviour it always had.
    #[test]
    fn an_empty_pin_set_writes_nothing() {
        let mut set = ScaleSet::new();
        set.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 3.0,
                domain_max: 7.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        );
        let empty = PinnedDomains::default();
        assert!(empty.is_empty());
        apply_pinned_domains(&mut set, &empty);
        match set.get(Channel::X).expect("x scale kept") {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => assert_eq!((*domain_min, *domain_max), (3.0, 7.0)),
            other => panic!("expected the scale untouched, got {other:?}"),
        }
    }

    /// **The first composition is the one that pins.** `capture` is called on
    /// every composition, so it is here that "first render" is enforced: an
    /// axis already holding a pin keeps it, whatever a later set of scales
    /// says.
    #[test]
    fn capture_takes_the_first_answer_and_keeps_it() {
        let both = FixedDomains {
            x: true,
            y: true,
            colour: false,
            ..FixedDomains::default()
        };
        let scales_at = |lo: f64, hi: f64| {
            let mut s = ScaleSet::new();
            s.insert(
                Channel::X,
                Scale::Linear {
                    domain_min: lo,
                    domain_max: hi,
                    range_start: 0.0,
                    range_end: 100.0,
                    tuning: Default::default(),
                },
            );
            s
        };

        let mut pins = PinnedDomains::default();
        pins.capture(&scales_at(0.0, 50.0), both);
        assert_eq!(pins.x, Some(PinnedDomain::Linear(0.0, 50.0)));
        pins.capture(&scales_at(2.0, 9.0), both);
        assert_eq!(
            pins.x,
            Some(PinnedDomain::Linear(0.0, 50.0)),
            "a later composition does not re-pin"
        );
        assert_eq!(pins.y, None, "no y scale existed to pin");
    }

    /// A colour pin holds the ends of the first draw when a later draw has fewer
    /// rows: the same value keeps the same colour across a sweep.
    #[test]
    fn a_colour_pin_holds_the_first_draws_ends() {
        let ask = FixedDomains {
            x: false,
            y: false,
            colour: true,
            ..FixedDomains::default()
        };
        let mut first = ScaleSet::new();
        first.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.5,
                domain_max: 15.0,
                stops: vec![[0.0; 4], [1.0; 4]],
            },
        );
        let mut pins = PinnedDomains::default();
        pins.capture(&first, ask);
        assert_eq!(
            pins.colour,
            Some(ColourPin {
                lo: 0.5,
                hi: 15.0,
                pivot: None,
                cuts: None
            })
        );

        let mut later = ScaleSet::new();
        later.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.5,
                domain_max: 12.5,
                stops: vec![[0.0; 4], [1.0; 4]],
            },
        );
        apply_colour_pin(&mut later, &pins);
        assert!(
            matches!(
                later.get(Channel::Fill),
                Some(Scale::Sequential { domain_min, domain_max, stops })
                    if (*domain_min, *domain_max) == (0.5, 15.0)
                        && *stops == vec![[0.0; 4], [1.0; 4]]
            ),
            "the pinned ends land and the scale keeps its own stops"
        );
    }

    #[test]
    fn a_diverging_colour_pin_holds_the_pivot_too() {
        let ask = FixedDomains {
            x: false,
            y: false,
            colour: true,
            ..FixedDomains::default()
        };
        let mut first = ScaleSet::new();
        first.insert(
            Channel::Fill,
            Scale::Diverging {
                domain_min: -8.0,
                domain_max: 15.0,
                pivot: 3.47,
                stops: vec![[0.0; 4]; 3],
            },
        );
        let mut pins = PinnedDomains::default();
        pins.capture(&first, ask);
        let mut later = ScaleSet::new();
        later.insert(
            Channel::Fill,
            Scale::Diverging {
                domain_min: -6.0,
                domain_max: 12.5,
                pivot: 3.2,
                stops: vec![[0.0; 4]; 3],
            },
        );
        apply_colour_pin(&mut later, &pins);
        assert!(matches!(
            later.get(Channel::Fill),
            Some(Scale::Diverging { domain_min, domain_max, pivot, .. })
                if (*domain_min, *domain_max, *pivot) == (-8.0, 15.0, 3.47)
        ));
    }

    /// A pin of steps lands on the ramp the next draw infers, which the override
    /// then cuts into steps again.
    #[test]
    fn a_pin_taken_from_steps_lands_on_a_ramp() {
        let steps = Scale::Quantized {
            domain_min: 1.0,
            domain_max: 9.0,
            colours: vec![[0.0; 4]; 4],
        };
        let pin = ColourPin::of(&steps).expect("steps have ends");
        let mut later = ScaleSet::new();
        later.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 2.0,
                domain_max: 5.0,
                stops: vec![[0.0; 4], [1.0; 4]],
            },
        );
        let pins = PinnedDomains {
            colour: Some(pin),
            ..PinnedDomains::default()
        };
        apply_colour_pin(&mut later, &pins);
        assert!(matches!(
            later.get(Channel::Fill),
            Some(Scale::Sequential { domain_min, domain_max, .. })
                if (*domain_min, *domain_max) == (1.0, 9.0)
        ));
    }

    /// A diverging pin does not land on a fresh ramp, and a ramp's pin does not
    /// land on a diverging scale: the fresh scale stands as inferred.
    #[test]
    fn a_diverging_pin_leaves_a_fresh_ramp_standing() {
        let pins = PinnedDomains {
            colour: Some(ColourPin {
                lo: -8.0,
                hi: 15.0,
                pivot: Some(3.47),
                cuts: None,
            }),
            ..PinnedDomains::default()
        };
        let mut later = ScaleSet::new();
        later.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 2.0,
                domain_max: 5.0,
                stops: vec![[0.0; 4], [1.0; 4]],
            },
        );
        apply_colour_pin(&mut later, &pins);
        assert!(matches!(
            later.get(Channel::Fill),
            Some(Scale::Sequential { domain_min, domain_max, .. })
                if (*domain_min, *domain_max) == (2.0, 5.0)
        ));
    }

    /// The fill and the stroke are each held to their own first ends.
    #[test]
    fn the_fill_and_the_stroke_are_pinned_apart() {
        let ramps = |fill: f64, stroke: f64| {
            let mut set = ScaleSet::new();
            for (channel, domain_max) in [(Channel::Fill, fill), (Channel::Stroke, stroke)] {
                set.insert(
                    channel,
                    Scale::Sequential {
                        domain_min: 0.0,
                        domain_max,
                        stops: vec![[0.0; 4], [1.0; 4]],
                    },
                );
            }
            set
        };
        let mut pins = PinnedDomains::default();
        pins.capture(
            &ramps(10.0, 20.0),
            FixedDomains {
                x: false,
                y: false,
                colour: true,
                ..FixedDomains::default()
            },
        );
        let mut later = ramps(4.0, 5.0);
        apply_colour_pin(&mut later, &pins);
        let end = |channel| later.get(channel).and_then(Scale::domain_max);
        assert_eq!(
            (end(Channel::Fill), end(Channel::Stroke)),
            (Some(10.0), Some(20.0))
        );
    }

    #[test]
    fn a_colour_pin_leaves_a_scale_of_another_kind_and_a_categorical_colour_pins_nothing() {
        let mut names = ScaleSet::new();
        names.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".into()],
                palette: vec![[0.0; 4]],
            },
        );
        let mut pins = PinnedDomains::default();
        pins.capture(
            &names,
            FixedDomains {
                x: false,
                y: false,
                colour: true,
                ..FixedDomains::default()
            },
        );
        assert_eq!(pins.colour, None);

        let pins = PinnedDomains {
            colour: Some(ColourPin {
                lo: 0.0,
                hi: 1.0,
                pivot: None,
                cuts: None,
            }),
            ..PinnedDomains::default()
        };
        apply_colour_pin(&mut names, &pins);
        assert!(matches!(
            names.get(Channel::Fill),
            Some(Scale::Colour { categories, .. }) if categories == &["a".to_string()]
        ));
    }

    /// An axis the spec did not ask to pin is never captured, so it can never
    /// be applied.
    #[test]
    fn capture_ignores_an_axis_the_spec_did_not_pin() {
        let mut set = ScaleSet::new();
        set.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 0.0,
                range_end: 10.0,
                tuning: Default::default(),
            },
        );
        set.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 0.0,
                range_end: 10.0,
                tuning: Default::default(),
            },
        );
        let mut pins = PinnedDomains::default();
        pins.capture(
            &set,
            FixedDomains {
                x: false,
                y: true,
                colour: false,
                ..FixedDomains::default()
            },
        );
        assert_eq!(pins.x, None, "x was not requested");
        assert_eq!(pins.y, Some(PinnedDomain::Linear(0.0, 1.0)));
    }
    /// A file that names brightfield's own diverging pair draws the design
    /// system's ramp in the theme it is drawn in: the dark middle in dark mode,
    /// though the file holds the light one.
    #[test]
    fn the_own_diverging_pair_draws_the_themes_middle() {
        let dark = ChartInk::for_mode(true);
        let mut set = ScaleSet::in_ink(dark);
        set.insert(
            Channel::Fill,
            Scale::Diverging {
                domain_min: -1.0,
                domain_max: 1.0,
                pivot: 0.0,
                stops: diverging_stops(None, &dark),
            },
        );
        let ov = ColourOverride {
            range: Some(own_diverging_range().to_vec()),
            ..ColourOverride::default()
        };
        apply_colour_override(&mut set, &ov);
        let Some(Scale::Diverging { stops, .. }) = set.get(Channel::Fill) else {
            panic!("the fill stays diverging");
        };
        assert_eq!(stops, &diverging_stops(None, &dark));
        assert_eq!(stops[stops.len() / 2], dark.diverging_mid.components);
    }

    /// The pair as a file holds it: each stop written as `#rrggbb` and read back
    /// the way a `colorRange` entry is, so the eight-bit rounding is in play.
    fn own_pair_through_hex() -> Vec<[f32; 4]> {
        own_diverging_range()
            .iter()
            .map(|[r, g, b, _]| {
                let byte = |v: f32| (v * 255.0).round() as u8;
                let hex = format!("#{:02x}{:02x}{:02x}", byte(*r), byte(*g), byte(*b));
                crate::mark::parse_colour_literal(&hex)
                    .expect("a hex colour parses")
                    .components
            })
            .collect()
    }

    fn diverging_fill_after(range: Vec<[f32; 4]>, ink: ChartInk) -> Vec<[f32; 4]> {
        let mut set = ScaleSet::in_ink(ink);
        set.insert(
            Channel::Fill,
            Scale::Diverging {
                domain_min: -1.0,
                domain_max: 1.0,
                pivot: 0.0,
                stops: diverging_stops(None, &ink),
            },
        );
        let ov = ColourOverride {
            range: Some(range),
            ..ColourOverride::default()
        };
        apply_colour_override(&mut set, &ov);
        let Some(Scale::Diverging { stops, .. }) = set.get(Channel::Fill) else {
            panic!("the fill stays diverging");
        };
        stops.clone()
    }

    /// The pair is still recognised after the file's hex round trip, so a saved
    /// file draws the theme's ramp and not its own three colours.
    #[test]
    fn the_own_pair_is_recognised_after_the_hex_round_trip() {
        let read_back = own_pair_through_hex();
        assert!(is_own_diverging_range(&read_back));
        let dark = ChartInk::for_mode(true);
        assert_eq!(
            diverging_fill_after(read_back, dark),
            diverging_stops(None, &dark)
        );
    }

    /// A range that is not the pair draws as written: one stop off by a visible
    /// amount, or a two-stop range.
    #[test]
    fn a_range_that_is_not_the_own_pair_draws_as_written() {
        let dark = ChartInk::for_mode(true);
        let mut off = own_diverging_range().to_vec();
        off[1][0] += 0.1;
        assert!(!is_own_diverging_range(&off));
        assert_eq!(diverging_fill_after(off.clone(), dark), off);

        let own = own_diverging_range();
        let two = vec![own[0], own[2]];
        assert!(!is_own_diverging_range(&two));
        assert_eq!(diverging_fill_after(two.clone(), dark), two);
    }

    /// The names of a categorical colour are pinned from the fill, and from
    /// the stroke where nothing is filled, and a later scale over fewer rows
    /// lists them all again in the pinned order, so each keeps its colour. A
    /// name that was not pinned follows the pinned ones.
    #[test]
    fn pinned_names_keep_their_order_and_colours_on_the_fill_and_on_the_stroke() {
        let palette = vec![
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
        ];
        let names = |list: &[&str]| Scale::Colour {
            categories: list.iter().map(|n| (*n).to_string()).collect(),
            palette: palette.clone(),
        };
        let fixed = FixedDomains {
            x: false,
            y: false,
            colour: true,
            ..FixedDomains::default()
        };
        for channel in [Channel::Fill, Channel::Stroke] {
            let mut first = ScaleSet::new();
            first.insert(channel, names(&["a", "b", "c"]));
            let mut pins = PinnedDomains::default();
            pins.capture(&first, fixed);
            assert_eq!(
                pins.colour_names,
                Some((channel, vec!["a".into(), "b".into(), "c".into()])),
                "{channel:?}"
            );
            assert!(!pins.is_empty());

            // A filter leaves `c` and brings a new `z`.
            let mut later = ScaleSet::new();
            later.insert(channel, names(&["c", "z"]));
            // A second capture changes nothing: the first composition's stand.
            pins.capture(&later, fixed);
            apply_colour_pin(&mut later, &pins);
            let scale = later.get(channel).expect("the scale");
            let listed: Vec<String> = scale
                .colour_entries()
                .into_iter()
                .map(|(name, _)| name.into_owned())
                .collect();
            assert_eq!(listed, ["a", "b", "c", "z"], "{channel:?}");
            assert_eq!(scale.map_colour("c"), Some(palette[2]), "{channel:?}");
            assert_eq!(scale.map_colour("a"), Some(palette[0]), "{channel:?}");
        }
    }

    /// Names pinned from the fill leave a categorical stroke over another
    /// column as its rows give it.
    #[test]
    fn a_names_pin_holds_one_channel() {
        let names = |list: &[&str]| Scale::Colour {
            categories: list.iter().map(|n| (*n).to_string()).collect(),
            palette: vec![[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]],
        };
        let fixed = FixedDomains {
            x: false,
            y: false,
            colour: true,
            ..FixedDomains::default()
        };
        let mut first = ScaleSet::new();
        first.insert(Channel::Fill, names(&["a", "b"]));
        first.insert(Channel::Stroke, names(&["p", "q"]));
        let mut pins = PinnedDomains::default();
        pins.capture(&first, fixed);
        let mut later = ScaleSet::new();
        later.insert(Channel::Fill, names(&["b"]));
        later.insert(Channel::Stroke, names(&["q"]));
        apply_colour_pin(&mut later, &pins);
        assert!(matches!(
            later.get(Channel::Fill),
            Some(Scale::Colour { categories, .. }) if categories == &["a".to_string(), "b".to_string()]
        ));
        assert!(matches!(
            later.get(Channel::Stroke),
            Some(Scale::Colour { categories, .. }) if categories == &["q".to_string()]
        ));
    }
}

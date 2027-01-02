//! Scale types, `ScaleSet`, math helpers, and child modules for anchoring,
//! colour schemes, scale inference, and domain pinning.
//!
//! Supports linear, log, symlog, power, sqrt, band, time, categorical colour,
//! sequential, diverging, quantized, and quantile scales.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::channel::Channel;
use crate::ink::ChartInk;

mod anchor;
mod colour;
mod infer;
mod mix;
mod pin;
mod ramp;
mod tuning;

pub(crate) use anchor::anchor_scale;
pub use anchor::anchor_scales;
use colour::folds_into_other;
pub use colour::{
    diverging_pivot, diverging_scale, diverging_stops, is_harbour_palette, is_own_diverging_range,
    own_diverging_range, ColourScale, DivergingEnds, SequentialScheme, OTHER_CATEGORY,
};
#[cfg(test)]
pub(crate) use infer::decimal_twin_batch;
pub use infer::{
    as_scale_type, infer_scales, infer_scales_in, infer_scales_multi, infer_scales_multi_in,
    merge_linear_scale, positional_axis_class, AxisClass,
};
pub(crate) use infer::{
    decimal128_as_f64, decimal_column_as_f64, fit_density_radii, merge_cell_extent, union_scales,
};
pub use pin::{
    apply_colour_override, apply_colour_pin, apply_pinned_domains, log_ends_refused,
    written_domain_applies, written_ends_apply, ColourOverride, ColourPin, PinnedDomain,
    PinnedDomains,
};
pub(crate) use ramp::tunes;
pub use ramp::{apply_ramp_settings, Ramp, RampCurve};
pub use tuning::{AxisTuning, BandSpacing, BandWords, Tuning};

/// Put a colour scale's category list into the order that fixes each category's
/// palette slot: ascending by the category's own text.
///
/// A palette slot is a category's INDEX in this list, so whatever produces the
/// list decides the colours. Left to first appearance, that producer is the row
/// order of a scan — which DuckDB does not promise to repeat, and which a
/// sample changes outright. Ordering by the value instead makes the slot a
/// function of the category set alone, so two renders of the same spec agree,
/// and a render over a subset of the rows agrees with the render over all of
/// them as long as the subset's set is the same.
///
/// **Colour only, and text band scales deliberately not.** A band scale's
/// order is where the bars are, and the query that produced the rows may have
/// ordered them on purpose — re-ordering it alphabetically would answer a
/// determinism problem by discarding an author's `ORDER BY`. A `DATE` band is
/// the exception, and not through this function: its days are laid out in time
/// order by day number, because a date has a natural order and the text
/// spelling of one is not a faithful key for it. A colour scale
/// carries no such instruction: what a reader needs from it is that the same
/// category takes the same slot every time, not that a particular one leads.
///
/// A band scale under sampling answers the same determinism problem the other
/// way: `brightfield-render`'s `restored_band_categories` installs the order
/// measured on the unsampled rows, so the list stops depending on which rows
/// the sample kept without any comparator being imposed on it.
///
/// Ordering here rather than in SQL keeps one comparator for both producers.
/// The categories a render infers come out of an Arrow batch and the ones a
/// restoration supplies come out of a query, and a DuckDB collation ordering
/// the second could disagree with a Rust comparator ordering the first on
/// exactly the inputs where it matters.
pub fn order_categories(categories: &mut [String]) {
    categories.sort_unstable();
}

/// The microsecond UTC instant a `Date32` day count begins at, or `None` if
/// multiplying by [`brightfield_spec::date_format::DAY_US`] overflows `i64`.
pub(crate) fn date32_to_micros(days: i32) -> Option<i64> {
    i64::from(days).checked_mul(brightfield_spec::date_format::DAY_US)
}

/// The ISO spellings of `days` in first-seen order, one per distinct day.
/// A day with no calendar date behind it is skipped.
fn distinct_day_categories(days: Vec<i32>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let unique: Vec<i32> = days.into_iter().filter(|d| seen.insert(*d)).collect();
    let days = arrow::array::Date32Array::from(unique);
    (0..days.len())
        .filter_map(|i| days.value_as_date(i).map(|d| d.to_string()))
        .collect()
}

/// The ISO spellings of a set of day numbers, in time order.
///
/// The order a `DATE` band lays its days out in when no lifted `sort:` orders
/// it: by day number, so it holds for negative years too
/// (`a_date_band_sorts_by_day_not_by_spelling`), whatever order the rows arrive
/// in. A day with no calendar date behind it is skipped.
pub(crate) fn sorted_day_categories(days: std::collections::BTreeSet<i32>) -> Vec<String> {
    distinct_day_categories(days.into_iter().collect())
}

/// A single scale mapping a data domain to a pixel range.
#[derive(Debug, Clone)]
pub enum Scale {
    /// Numeric linear scale: maps [min, max] -> [range_start, range_end].
    Linear {
        domain_min: f64,
        domain_max: f64,
        range_start: f64,
        range_end: f64,
        tuning: Tuning,
    },
    /// Logarithmic scale: maps `[min, max]` onto the pixel range through
    /// `log`, the way d3's `scaleLog` and therefore Mosaic's `log` do.
    ///
    /// The domain is in **data** units, not log units — it is the same pair a
    /// `Linear` would hold, and the transform is applied per value. A domain
    /// endpoint at or below zero has no logarithm; the binning layer drops
    /// those rows before they reach a scale, and [`Scale::map_f64`] clamps
    /// rather than emitting a NaN pixel if one arrives anyway.
    Log {
        domain_min: f64,
        domain_max: f64,
        range_start: f64,
        range_end: f64,
        tuning: Tuning,
    },
    /// Symmetric-log scale: `sign(v) * ln(1 + |v| / C)` with `C` =
    /// [`SYMLOG_CONSTANT`] unless the plot writes one, which is d3's `scaleSymlog` and Mosaic's `symlog`.
    ///
    /// Logarithmic away from the origin and linear through it, so zero and
    /// negative values keep a position — the difference from [`Scale::Log`],
    /// and the whole reason a spec is offered both.
    Symlog {
        domain_min: f64,
        domain_max: f64,
        range_start: f64,
        range_end: f64,
        tuning: Tuning,
    },
    /// Power scale: `sign(v) * |v|^e`, which is d3's `scalePow` and, with an
    /// exponent of one half, its `scaleSqrt`. The domain is in data units.
    Pow {
        domain_min: f64,
        domain_max: f64,
        range_start: f64,
        range_end: f64,
        tuning: Tuning,
    },
    /// Categorical band scale: maps discrete categories to equal-width bands.
    Band {
        categories: Vec<String>,
        range_start: f64,
        range_end: f64,
        /// The gap between two bands as a share of the step, half of it before
        /// the first band and after the last.
        padding: f64,
        /// The spacing the plot writes, in place of `padding`.
        spacing: Option<BandSpacing>,
    },
    /// Time scale: maps [min_us, max_us] microsecond timestamps to pixel range.
    Time {
        domain_min_us: i64,
        domain_max_us: i64,
        range_start: f64,
        range_end: f64,
        tuning: Tuning,
    },
    /// Colour scale: maps categories to colours from a palette.
    Colour {
        categories: Vec<String>,
        palette: Vec<[f32; 4]>,
    },
    /// Sequential colour scale: maps a numeric magnitude to an interpolated
    /// colour ramp. `stops` are evenly-spaced RGBA control points (low → high);
    /// [`Scale::map_continuous`] normalises a value into `[0, 1]` and
    /// piecewise-lerps between the bracketing pair.
    Sequential {
        domain_min: f64,
        domain_max: f64,
        stops: Vec<[f32; 4]>,
    },
    /// Diverging colour scale: a ramp with a midpoint, mapped about a `pivot`.
    ///
    /// `stops` run from the low pole through the midpoint colour to the high pole,
    /// evenly spaced, so the middle of the ramp is `t = 0.5`. A value at `pivot`
    /// takes that middle colour whatever the domain's ends are; the arm below
    /// maps `[domain_min, pivot]` onto the lower half of the ramp and the arm
    /// above maps `[pivot, domain_max]` onto the upper half, each over its own
    /// span. That is what distinguishes it from a [`Scale::Sequential`] given the
    /// same stops, which puts the middle colour at the middle of the domain and
    /// so cannot hold the pivot there once a fixed domain is uneven about it.
    ///
    /// Built by [`diverging_scale`], whose domain is even about the pivot.
    Diverging {
        domain_min: f64,
        domain_max: f64,
        pivot: f64,
        stops: Vec<[f32; 4]>,
    },
    /// Stepped colour scale (`colorScale: quantize`): the domain cut into as many
    /// steps of equal width as there are `colours`, each step one flat colour.
    ///
    /// `colours` run from the step that holds the domain's low end to the one that
    /// holds its high end, one colour for each step, so their count is the count
    /// of steps. A value takes the colour of the step it falls in
    /// ([`Scale::step_of`]); a step holds its low edge and not its high one, and
    /// the last holds its high edge too. A value past either end of the domain
    /// takes the end step. Built by [`Scale::quantized`] from a ramp.
    Quantized {
        domain_min: f64,
        domain_max: f64,
        colours: Vec<[f32; 4]>,
    },
    /// Logarithmic colour scale (`colorScale: log`): `ln(v)` maps linearly onto
    /// the ramp, so the ramp's middle stands at the geometric mean of the ends.
    ///
    /// `domain_min` is positive: the smallest positive value in the data, whether
    /// or not the data's own minimum is. A value at or below zero has no
    /// logarithm and takes the ramp's low end ([`Scale::map_continuous`]), and
    /// not a NaN (`log_colour_takes_the_low_end_for_zero_and_negatives`). Built by [`Scale::log_sequential`].
    LogSequential {
        domain_min: f64,
        domain_max: f64,
        stops: Vec<[f32; 4]>,
    },
    /// Quantile colour scale (`colorScale: quantile`): the data cut into as many
    /// steps as there are `colours`, each holding about the same number of
    /// values, each step one flat colour.
    ///
    /// `thresholds` are the step edges, low first, one more than there are steps:
    /// the lowest value, the cut between each pair of steps, and the highest
    /// value. A value takes the colour of the step it falls in
    /// ([`Scale::step_of`]); a step holds its low edge and not its high one, and
    /// a value past either end takes the end step. Built by
    /// [`Scale::quantile`] from the values drawn.
    Quantile {
        thresholds: Vec<f64>,
        colours: Vec<[f32; 4]>,
        /// The values the cuts were taken from, sorted, each with the number of
        /// rows it stands for, thinned to at most [`QUANTILE_KEPT`] entries so a
        /// second layer on the same fill is cut over both layers' rows. A layer
        /// of that many rows or fewer keeps each at weight one.
        values: Vec<(f64, f64)>,
    },
    /// A ramp a plot's own settings bend: along a power or a symmetric logarithm,
    /// with its ends carried to zero or to round numbers, or with its colours
    /// mixed or run past its ends as the plot asks.
    Ramp(Ramp),
    /// Square-root scale for radial encodings (`r` on `dot`), so a circle's
    /// visual area is proportional to its data value (Observable Plot default).
    ///
    /// Maps values through `sign(v) * sqrt(|v|)` linearly from
    /// `[domain_min, domain_max]` onto `[range_start, range_end]`, unclamped so
    /// the default `[0, q25] -> [0, 3]` scale extends above 3 px cleanly.
    Sqrt {
        domain_min: f64,
        domain_max: f64,
        range_start: f64,
        range_end: f64,
        /// Whether the domain or output range was inferred from the drawn rows
        /// (true unless both `rDomain` and `rRange` were written explicitly).
        anchored_to_data: bool,
        /// The curve over the same domain that the plot's own radius settings
        /// ask for, in place of the square root.
        bent: Option<RampCurve>,
    },
    /// Categorical symbol scale mapping discrete values to dot shapes.
    Symbol {
        categories: Vec<String>,
        range: Vec<brightfield_spec::layout::Symbol>,
        filled: bool,
        /// `true` when `categories` were inferred from drawn data rather than
        /// an explicit `symbolDomain`, mirroring [`Self::Sqrt`].
        anchored_to_data: bool,
    },
}

/// How many sorted values a [`Scale::Quantile`] keeps to be cut again over
/// another layer's.
pub const QUANTILE_KEPT: usize = 65_536;

/// d3's `scaleSymlog().constant()` default, which a plot that writes no
/// `xConstant` or `yConstant` keeps.
pub const SYMLOG_CONSTANT: f64 = 1.0;

/// `ln(value)`, with `floor` standing in for anything at or below zero.
///
/// A logarithm is undefined there. The binning layer drops those rows before
/// a scale ever sees them (Mosaic's own treatment), so this is the answer to
/// "what if one arrives anyway", and the answer is the domain's low end: a
/// pixel at the axis's start rather than a NaN that silently removes a bar. A
/// value above zero and below the low end has a place of its own, past the start.
fn log_of(value: f64, floor: f64) -> f64 {
    if value > 0.0 {
        value.ln()
    } else if floor > 0.0 {
        floor.ln()
    } else {
        f64::MIN_POSITIVE.ln()
    }
}

/// Signed square root: `sign(v) * sqrt(|v|)`, matching `d3.scaleSqrt`.
fn signed_sqrt(v: f64) -> f64 {
    if v < 0.0 {
        -(-v).sqrt()
    } else {
        v.sqrt()
    }
}

/// Linearly interpolated quantile `p ∈ [0, 1]` of a non-empty ascending slice,
/// matching `d3.quantileSorted`.
fn quantile_sorted(sorted: &[f64], p: f64) -> Option<f64> {
    let n = sorted.len();
    if n == 0 {
        return None;
    }
    if n == 1 {
        return Some(sorted[0]);
    }
    let idx = p.clamp(0.0, 1.0) * (n - 1) as f64;
    let lo = idx.floor() as usize;
    let hi = idx.ceil() as usize;
    let frac = idx - lo as f64;
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * frac)
}

/// Place `t` in `[lo, hi]` onto `[range_start, range_end]`, answering the
/// range's midpoint for a domain with no width — the degenerate branch
/// [`Scale::map_f64`]'s linear arm already takes, kept identical so a log
/// scale over a single-valued column does not draw somewhere else.
fn interpolate(t: f64, lo: f64, hi: f64, range_start: f64, range_end: f64) -> f64 {
    if (hi - lo).abs() < f64::EPSILON {
        return (range_start + range_end) / 2.0;
    }
    range_start + (t - lo) / (hi - lo) * (range_end - range_start)
}

/// The colour at `t ∈ [0, 1]` along `stops`, evenly spaced and lerped
/// per-channel between the two bracketing the position `t·(n-1)`. `t = 0` is the
/// first stop and `t = 1` the last, exactly. Opaque black for no stops.
#[must_use]
pub fn ramp_at(stops: &[[f32; 4]], t: f64) -> [f32; 4] {
    let n = stops.len();
    match n {
        0 => return [0.0, 0.0, 0.0, 1.0],
        1 => return stops[0],
        _ => {}
    }
    let scaled = t.clamp(0.0, 1.0) * (n - 1) as f64;
    let i = (scaled.floor() as usize).min(n - 2);
    let frac = (scaled - i as f64) as f32;
    let a = stops[i];
    let b = stops[i + 1];
    // `a + (b - a) * 1.0` is not always `b` in floating point, so the last stop
    // is returned as it is rather than reached by arithmetic.
    if frac >= 1.0 {
        return b;
    }
    [
        a[0] + (b[0] - a[0]) * frac,
        a[1] + (b[1] - a[1]) * frac,
        a[2] + (b[2] - a[2]) * frac,
        a[3] + (b[3] - a[3]) * frac,
    ]
}

/// The value at edge `k` of `n` equal steps over `[min, max]`: edge zero is `min`
/// and edge `n` is `max` exactly, and the others are `min + span·k/n`, taken as
/// the span times `k` over `n` so a whole span cuts into whole edges without a
/// rounding step between.
fn step_edge(min: f64, max: f64, k: usize, n: usize) -> f64 {
    if k >= n {
        max
    } else {
        min + (max - min) * k as f64 / n as f64
    }
}

impl Scale {
    /// Map a numeric value to a pixel position (continuous scales). A value past
    /// an end is held at that end under [`Tuning::clamp`], and the position is
    /// a whole pixel under [`Tuning::round`].
    pub fn map_f64(&self, value: f64) -> f64 {
        let Some(tuning) = self.tuning() else {
            return self.place(value);
        };
        let ends = self.domain_min().zip(self.domain_max());
        let value = ends.map_or(value, |(lo, hi)| tuning.hold(value, lo, hi));
        tuning.place(self.place(value))
    }

    /// [`Scale::map_f64`] before the clamp and the rounding.
    fn place(&self, value: f64) -> f64 {
        match self {
            Self::Log {
                domain_min,
                domain_max,
                range_start,
                range_end,
                ..
            } => interpolate(
                log_of(value, *domain_min),
                log_of(*domain_min, *domain_min),
                log_of(*domain_max, *domain_min),
                *range_start,
                *range_end,
            ),
            Self::Symlog {
                domain_min,
                domain_max,
                range_start,
                range_end,
                tuning,
            } => interpolate(
                tuning.symlog(value),
                tuning.symlog(*domain_min),
                tuning.symlog(*domain_max),
                *range_start,
                *range_end,
            ),
            Self::Pow {
                domain_min,
                domain_max,
                range_start,
                range_end,
                tuning,
            } => interpolate(
                tuning.pow(value),
                tuning.pow(*domain_min),
                tuning.pow(*domain_max),
                *range_start,
                *range_end,
            ),
            Self::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
                ..
            } => {
                if (domain_max - domain_min).abs() < f64::EPSILON {
                    return (*range_start + *range_end) / 2.0;
                }
                let t = (value - domain_min) / (domain_max - domain_min);
                range_start + t * (range_end - range_start)
            }
            Self::Time {
                domain_min_us,
                domain_max_us,
                range_start,
                range_end,
                ..
            } => {
                let span = (*domain_max_us - *domain_min_us) as f64;
                if span.abs() < f64::EPSILON {
                    return (*range_start + *range_end) / 2.0;
                }
                let t = (value - *domain_min_us as f64) / span;
                range_start + t * (range_end - range_start)
            }
            Self::Sqrt {
                range_start,
                range_end,
                bent: Some(curve),
                ..
            } => range_start + curve.fraction(value) * (range_end - range_start),
            Self::Sqrt {
                domain_min,
                domain_max,
                range_start,
                range_end,
                ..
            } => {
                let lo = signed_sqrt(*domain_min);
                let hi = signed_sqrt(*domain_max);
                if (hi - lo).abs() < f64::EPSILON {
                    if *domain_max <= 0.0 && *range_start == 0.0 {
                        0.0
                    } else {
                        *range_end
                    }
                } else {
                    range_start + (signed_sqrt(value) - lo) / (hi - lo) * (range_end - range_start)
                }
            }
            _ => value, // Band/Colour scales don't use f64 mapping.
        }
    }

    /// Map a numeric value to an interpolated ramp colour (Sequential and
    /// Diverging scales).
    ///
    /// A Sequential clamps `value` into the domain, normalises to `t ∈ [0, 1]`,
    /// and lerps per-channel between the two `stops` bracketing `t·(n-1)`.
    /// Endpoints return the first/last stop exactly; a degenerate
    /// (`domain_min == domain_max`) domain returns the top stop (mirroring how
    /// `map_f64` collapses a zero-span linear domain).
    ///
    /// A Diverging puts `pivot` at `t = 0.5` and each arm over its own span, so a
    /// value at the pivot is the ramp's middle colour; an arm with no span (the
    /// domain stops at the pivot on that side) maps to the middle colour too.
    ///
    /// Returns opaque black for any other scale — callers only invoke this on
    /// the Fill ramp.
    pub fn map_continuous(&self, value: f64) -> [f32; 4] {
        match self {
            Self::Sequential {
                domain_min,
                domain_max,
                stops,
            } => {
                let Some(&top) = stops.last() else {
                    return [0.0, 0.0, 0.0, 1.0];
                };
                let span = domain_max - domain_min;
                if span.abs() < f64::EPSILON {
                    return top;
                }
                ramp_at(stops, ((value - domain_min) / span).clamp(0.0, 1.0))
            }
            Self::Diverging {
                domain_min,
                domain_max,
                pivot,
                stops,
            } => {
                let t = if value <= *pivot {
                    let reach = pivot - domain_min;
                    if reach < f64::EPSILON {
                        0.5
                    } else {
                        0.5 * ((value - domain_min) / reach).clamp(0.0, 1.0)
                    }
                } else {
                    let reach = domain_max - pivot;
                    if reach < f64::EPSILON {
                        0.5
                    } else {
                        0.5 + 0.5 * ((value - pivot) / reach).clamp(0.0, 1.0)
                    }
                };
                ramp_at(stops, t)
            }
            Self::LogSequential {
                domain_min,
                domain_max,
                stops,
            } => {
                let Some(&low) = stops.first() else {
                    return [0.0, 0.0, 0.0, 1.0];
                };
                // No logarithm at or below zero (or for a NaN): the low end,
                // never a NaN that paints nothing.
                if value.is_nan() || value <= 0.0 || *domain_min <= 0.0 || domain_min.is_nan() {
                    return low;
                }
                let span = domain_max.ln() - domain_min.ln();
                // One value on the logarithm has no ramp to run along: the low
                // end, which is what the marks and the legend both wear.
                if span.abs() < f64::EPSILON {
                    return low;
                }
                ramp_at(
                    stops,
                    ((value.ln() - domain_min.ln()) / span).clamp(0.0, 1.0),
                )
            }
            Self::Ramp(ramp) => ramp.colour(value),
            Self::Quantized { colours, .. } | Self::Quantile { colours, .. } => {
                match self.step_of(value) {
                    Some(step) => colours[step],
                    None => [0.0, 0.0, 0.0, 1.0],
                }
            }
            _ => [0.0, 0.0, 0.0, 1.0],
        }
    }

    /// A logarithmic ramp over `values`: its low end the smallest positive value
    /// and its high end the largest, `stops` as the ramp. A value at or below
    /// zero is not on the logarithm, so it does not set the low end; with no
    /// positive value the domain is the absent one, `(0, 0)`, which no real
    /// domain is, and every value takes the ramp's low end. Gives no scale when `values` holds no finite value.
    #[must_use]
    pub fn log_sequential(values: &[f64], stops: Vec<[f32; 4]>) -> Option<Self> {
        let finite = values.iter().copied().filter(|v| v.is_finite());
        let (mut lo, mut hi, mut any) = (f64::INFINITY, f64::NEG_INFINITY, false);
        for v in finite {
            any = true;
            if v > 0.0 {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        if !any {
            return None;
        }
        let (domain_min, domain_max) = if lo.is_finite() { (lo, hi) } else { (0.0, 0.0) };
        Some(Self::LogSequential {
            domain_min,
            domain_max,
            stops,
        })
    }

    /// A quantile scale of `steps` steps over `values`, wearing `ramp` sampled at
    /// even spacing as [`Scale::quantized`] does. The cut that begins step `k`
    /// is the value `k / steps` of the way through the sorted values, so each
    /// step holds the same number of them when none are tied; values that tie
    /// across a cut all fall on one side of it, and a step may be uneven. Gives
    /// no scale when `values` holds no finite value.
    #[must_use]
    pub fn quantile(values: &[f64], ramp: &[[f32; 4]], steps: usize) -> Option<Self> {
        Self::quantile_over(values, None, ramp, steps)
    }

    /// [`Scale::quantile`] over `values` together with the rows `earlier` was cut
    /// from, when `earlier` is a quantile scale: how a second layer on the same
    /// fill is cut over both layers' rows (`two_dot_layers_under_quantile_are_cut_over_both`).
    /// A thinned layer counts for the rows it stood for, not the entries it kept
    /// (`a_thinned_quantile_layer_keeps_its_weight_when_another_layer_joins`).
    #[must_use]
    pub fn quantile_over(
        values: &[f64],
        earlier: Option<&Self>,
        ramp: &[[f32; 4]],
        steps: usize,
    ) -> Option<Self> {
        let mut all: Vec<(f64, f64)> = values
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .map(|v| (v, 1.0))
            .collect();
        let mut ends: Option<(f64, f64)> = None;
        if let Some(Self::Quantile {
            values: kept,
            thresholds,
            ..
        }) = earlier
        {
            all.extend_from_slice(kept);
            ends = thresholds
                .first()
                .zip(thresholds.last())
                .map(|(a, b)| (*a, *b));
        }
        if all.is_empty() {
            return None;
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut lo, mut hi) = (all[0].0, all[all.len() - 1].0);
        if let Some((a, b)) = ends {
            lo = lo.min(a);
            hi = hi.max(b);
        }
        let steps = steps.max(1);
        let total: f64 = all.iter().map(|(_, w)| w).sum();
        // The cut that begins step `k` is the first value whose running weight
        // passes `k / steps` of the total; with every weight one that is the
        // value `k / steps` of the way through the sorted values.
        let mut thresholds = vec![lo];
        let mut at = 0;
        let mut running = 0.0;
        for k in 1..steps {
            while at + 1 < all.len() && (running + all[at].1) * steps as f64 <= k as f64 * total {
                running += all[at].1;
                at += 1;
            }
            thresholds.push(all[at].0);
        }
        thresholds.push(hi);
        let Self::Quantized { colours, .. } = Self::quantized(0.0, 1.0, ramp, steps) else {
            return None;
        };
        if all.len() > QUANTILE_KEPT {
            // Thin to evenly spaced weights: each kept value stands for the same
            // share of the total, the value the running weight reaches its middle at.
            let share = total / QUANTILE_KEPT as f64;
            let mut thinned = Vec::with_capacity(QUANTILE_KEPT);
            let (mut at, mut running) = (0, 0.0);
            for j in 0..QUANTILE_KEPT {
                let target = (j as f64 + 0.5) * share;
                while at + 1 < all.len() && running + all[at].1 <= target {
                    running += all[at].1;
                    at += 1;
                }
                thinned.push((all[at].0, share));
            }
            all = thinned;
        }
        Some(Self::Quantile {
            thresholds,
            colours,
            values: all,
        })
    }

    /// This log ramp widened over the one an earlier layer drew: the lowest
    /// positive low end and the highest high end. A ramp with no positive value
    /// (the absent `(0, 0)` domain) has no domain to give, so it leaves the other's
    /// alone. Any other `earlier` is ignored.
    #[must_use]
    pub fn log_widened_over(self, earlier: Option<&Self>) -> Self {
        let (
            Self::LogSequential {
                domain_min,
                domain_max,
                stops,
            },
            Some(Self::LogSequential {
                domain_min: lo,
                domain_max: hi,
                ..
            }),
        ) = (&self, earlier)
        else {
            return self;
        };
        let has_domain = |lo: f64, _hi: f64| lo > 0.0;
        match (has_domain(*domain_min, *domain_max), has_domain(*lo, *hi)) {
            (true, true) => Self::LogSequential {
                domain_min: domain_min.min(*lo),
                domain_max: domain_max.max(*hi),
                stops: stops.clone(),
            },
            (false, true) => Self::LogSequential {
                domain_min: *lo,
                domain_max: *hi,
                stops: stops.clone(),
            },
            _ => self,
        }
    }

    /// The powers of ten strictly inside a [`Scale::LogSequential`]'s domain,
    /// low first: where a legend can put a tick that reads as a round number.
    /// Empty for any other scale and for a domain that holds none.
    #[must_use]
    pub fn log_decades(&self) -> Vec<f64> {
        let Self::LogSequential {
            domain_min,
            domain_max,
            ..
        } = self
        else {
            return Vec::new();
        };
        if domain_min.is_nan()
            || *domain_min <= 0.0
            || domain_max.is_nan()
            || domain_max <= domain_min
        {
            return Vec::new();
        }
        let first = domain_min.log10().floor() as i32;
        let last = domain_max.log10().ceil() as i32;
        (first..=last)
            .map(|e| 10f64.powi(e))
            .filter(|p| p > domain_min && p < domain_max)
            .collect()
    }

    /// Where `value` stands along a [`Scale::LogSequential`]'s ramp, `0.0` at its
    /// low end and `1.0` at its high end, for a legend placing a tick. `None` for
    /// any other scale or a domain with no span.
    #[must_use]
    pub fn log_fraction(&self, value: f64) -> Option<f64> {
        let Self::LogSequential {
            domain_min,
            domain_max,
            ..
        } = self
        else {
            return None;
        };
        let span = domain_max.ln() - domain_min.ln();
        (*domain_min > 0.0 && value > 0.0 && span > f64::EPSILON)
            .then(|| ((value.ln() - domain_min.ln()) / span).clamp(0.0, 1.0))
    }

    /// A stepped scale of `steps` steps over `[domain_min, domain_max]`, wearing
    /// `ramp` sampled at even spacing: the first step the ramp's low end, the last
    /// its high end, and the steps between at equal distances along it. `steps` is
    /// at least one; one step wears the ramp's low end.
    #[must_use]
    pub fn quantized(domain_min: f64, domain_max: f64, ramp: &[[f32; 4]], steps: usize) -> Self {
        let steps = steps.max(1);
        let colours = (0..steps)
            .map(|i| {
                let t = if steps == 1 {
                    0.0
                } else {
                    i as f64 / (steps - 1) as f64
                };
                ramp_at(ramp, t)
            })
            .collect();
        Self::Quantized {
            domain_min,
            domain_max,
            colours,
        }
    }

    /// The values that bound the steps of a [`Scale::Quantized`], low first: one
    /// more than there are steps, the first the domain's low end and the last its
    /// high end. `None` for any other scale.
    ///
    /// The marks are coloured and the legend is labelled from these, so a point
    /// that wears the colour of a block is a point the block's labels bound.
    #[must_use]
    pub fn step_edges(&self) -> Option<Vec<f64>> {
        let (domain_min, domain_max, colours) = match self {
            Self::Quantized {
                domain_min,
                domain_max,
                colours,
            } => (domain_min, domain_max, colours),
            Self::Quantile { thresholds, .. } => return Some(thresholds.clone()),
            _ => return None,
        };
        let n = colours.len();
        Some(
            (0..=n)
                .map(|k| step_edge(*domain_min, *domain_max, k, n))
                .collect(),
        )
    }

    /// The step of a [`Scale::Quantized`] that `value` falls in, counted from the
    /// low end: a step holds its low edge and not its high one, the last holds its
    /// high edge as well, and a value outside the domain is in the nearest end
    /// step. `None` for any other scale, and for a scale with no colours.
    #[must_use]
    pub fn step_of(&self, value: f64) -> Option<usize> {
        let (domain_min, domain_max, colours) = match self {
            Self::Quantized {
                domain_min,
                domain_max,
                colours,
            } => (domain_min, domain_max, colours),
            Self::Quantile {
                thresholds,
                colours,
                ..
            } => {
                if colours.is_empty() {
                    return None;
                }
                // The cuts are the edges between the two ends; a value past the
                // last cut is in the last step, and a NaN reaches none.
                let cuts = thresholds.get(1..thresholds.len().saturating_sub(1))?;
                let reached = cuts.partition_point(|cut| *cut <= value);
                return Some(reached.min(colours.len() - 1));
            }
            _ => return None,
        };
        let n = colours.len();
        if n == 0 {
            return None;
        }
        // The highest step whose low edge `value` has reached; edges only rise
        // with the step, so the search halves its range. A NaN reaches no edge
        // and is in the first step.
        let (mut lo, mut hi) = (0, n - 1);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if value >= step_edge(*domain_min, *domain_max, mid, n) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        Some(lo)
    }

    /// Map a pixel position back to a data value (inverse of `map_f64`).
    ///
    /// A pixel past an end of the range reads as that end under
    /// [`Tuning::clamp`].
    ///
    /// Returns `Some` for continuous scales, `None` for discrete
    /// scales (Band, Colour) where continuous inversion is undefined.
    /// For Time scales, the returned f64 represents microsecond timestamp.
    pub fn inverse_f64(&self, pixel: f64) -> Option<f64> {
        let pixel = self.tuning().map_or(pixel, |tuning| {
            tuning.hold(pixel, self.range_start(), self.range_end())
        });
        match self {
            Self::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
                ..
            } => {
                let range_span = range_end - range_start;
                if range_span.abs() < f64::EPSILON {
                    return Some((*domain_min + *domain_max) / 2.0);
                }
                let t = (pixel - range_start) / range_span;
                Some(domain_min + t * (domain_max - domain_min))
            }
            Self::Time {
                domain_min_us,
                domain_max_us,
                range_start,
                range_end,
                ..
            } => {
                let range_span = range_end - range_start;
                if range_span.abs() < f64::EPSILON {
                    return Some((*domain_min_us + *domain_max_us) as f64 / 2.0);
                }
                let t = (pixel - range_start) / range_span;
                let domain_span = (*domain_max_us - *domain_min_us) as f64;
                Some(*domain_min_us as f64 + t * domain_span)
            }
            Self::Log {
                domain_min,
                domain_max,
                range_start,
                range_end,
                ..
            } => {
                let lo = log_of(*domain_min, *domain_min);
                let hi = log_of(*domain_max, *domain_min);
                Some(interpolate(pixel, *range_start, *range_end, lo, hi).exp())
            }
            Self::Symlog {
                domain_min,
                domain_max,
                range_start,
                range_end,
                tuning,
            } => {
                let lo = tuning.symlog(*domain_min);
                let hi = tuning.symlog(*domain_max);
                Some(tuning.symlog_inverse(interpolate(pixel, *range_start, *range_end, lo, hi)))
            }
            Self::Pow {
                domain_min,
                domain_max,
                range_start,
                range_end,
                tuning,
            } => {
                let lo = tuning.pow(*domain_min);
                let hi = tuning.pow(*domain_max);
                Some(tuning.pow_inverse(interpolate(pixel, *range_start, *range_end, lo, hi)))
            }
            Self::Band { .. }
            | Self::Colour { .. }
            | Self::Sequential { .. }
            | Self::Diverging { .. }
            | Self::Quantized { .. }
            | Self::LogSequential { .. }
            | Self::Ramp(_)
            | Self::Quantile { .. }
            | Self::Sqrt { .. }
            | Self::Symbol { .. } => None,
        }
    }

    /// Map a category to a band centre position.
    pub fn map_category(&self, category: &str) -> Option<f64> {
        match self {
            Self::Band { categories, .. } => {
                self.band_centre(categories.iter().position(|c| c == category)?)
            }
            _ => None,
        }
    }

    /// Map a category name to its shape on a [`Scale::Symbol`], cycling
    /// through `range` when categories outnumber shapes.
    #[must_use]
    pub fn map_symbol(&self, category: &str) -> Option<brightfield_spec::layout::Symbol> {
        match self {
            Self::Symbol {
                categories, range, ..
            } if !range.is_empty() => {
                let idx = categories.iter().position(|c| c == category)?;
                Some(range[idx % range.len()])
            }
            _ => None,
        }
    }

    /// Look up the colour for a category.
    ///
    /// On the Harbour palette a category past its seventh slot wears the
    /// eighth, the colour of the "Other" the legend folds them into
    /// ([`Self::colour_entries`]). A palette the plot writes itself starts again
    /// from its first colour, as Mosaic does.
    pub fn map_colour(&self, category: &str) -> Option<[f32; 4]> {
        match self {
            Self::Colour {
                categories,
                palette,
            } => {
                if palette.is_empty() {
                    return None;
                }
                let idx = categories.iter().position(|c| c == category)?;
                let slot = if folds_into_other(categories, palette) {
                    idx.min(palette.len() - 1)
                } else {
                    idx % palette.len()
                };
                Some(palette[slot])
            }
            _ => None,
        }
    }

    /// Build a category-to-colour lookup table for a categorical colour scale,
    /// preserving the first-occurrence semantics of [`Self::map_colour`].
    /// Returns `None` for non-colour scales or an empty palette.
    pub(crate) fn colour_lookup(&self) -> Option<std::collections::HashMap<&str, [f32; 4]>> {
        let Self::Colour {
            categories,
            palette,
        } = self
        else {
            return None;
        };
        if palette.is_empty() {
            return None;
        }
        let fold = folds_into_other(categories, palette);
        let mut map = std::collections::HashMap::with_capacity(categories.len());
        for (idx, cat) in categories.iter().enumerate() {
            let slot = if fold {
                idx.min(palette.len() - 1)
            } else {
                idx % palette.len()
            };
            map.entry(cat.as_str()).or_insert(palette[slot]);
        }
        Some(map)
    }

    /// A categorical colour scale's legend rows: each label and the colour
    /// its marks wear, in the scale's order. Empty for any other scale.
    ///
    /// The design system's colour guideline assigns the Harbour hues in fixed
    /// order and never cycles them, because the order is what keeps adjacent
    /// hues apart for colour-blind readers. So when a column has more
    /// categories than Harbour has hues, the first seven keep their own and
    /// the rest share the eighth under one [`OTHER_CATEGORY`] row. When one of
    /// the seven is itself called "Other", the folded row is named with how
    /// many it holds, "Other (2)", so the two rows read apart; the real one
    /// keeps its slot, since moving it would repaint every category after it.
    /// A palette the plot writes itself cycles and lists every category.
    #[must_use]
    pub fn colour_entries(&self) -> Vec<(Cow<'_, str>, [f32; 4])> {
        let Self::Colour {
            categories,
            palette,
        } = self
        else {
            return Vec::new();
        };
        if palette.is_empty() {
            return Vec::new();
        }
        if folds_into_other(categories, palette) {
            let named = palette.len() - 1;
            let other = if categories[..named].iter().any(|c| c == OTHER_CATEGORY) {
                Cow::Owned(format!("{OTHER_CATEGORY} ({})", categories.len() - named))
            } else {
                Cow::Borrowed(OTHER_CATEGORY)
            };
            categories[..named]
                .iter()
                .map(|c| Cow::Borrowed(c.as_str()))
                .zip(palette.iter().copied())
                .chain(std::iter::once((other, palette[named])))
                .collect()
        } else {
            categories
                .iter()
                .map(|c| Cow::Borrowed(c.as_str()))
                .zip(palette.iter().copied().cycle())
                .collect()
        }
    }

    /// Domain min for linear/time/sequential scales. A Sequential's extent feeds
    /// the gradient-legend min tick label.
    pub fn domain_min(&self) -> Option<f64> {
        match self {
            Self::Linear { domain_min, .. }
            | Self::Log { domain_min, .. }
            | Self::Symlog { domain_min, .. }
            | Self::Pow { domain_min, .. }
            | Self::Sqrt { domain_min, .. } => Some(*domain_min),
            Self::Time { domain_min_us, .. } => Some(*domain_min_us as f64),
            Self::Sequential { domain_min, .. }
            | Self::Diverging { domain_min, .. }
            | Self::LogSequential { domain_min, .. }
            | Self::Quantized { domain_min, .. } => Some(*domain_min),
            Self::Ramp(ramp) => Some(ramp.curve.min),
            Self::Quantile { thresholds, .. } => thresholds.first().copied(),
            _ => None,
        }
    }

    /// Domain max for linear/time/sequential scales. A Sequential's extent feeds
    /// the gradient-legend max tick label.
    pub fn domain_max(&self) -> Option<f64> {
        match self {
            Self::Linear { domain_max, .. }
            | Self::Log { domain_max, .. }
            | Self::Symlog { domain_max, .. }
            | Self::Pow { domain_max, .. }
            | Self::Sqrt { domain_max, .. } => Some(*domain_max),
            Self::Time { domain_max_us, .. } => Some(*domain_max_us as f64),
            Self::Sequential { domain_max, .. }
            | Self::Diverging { domain_max, .. }
            | Self::LogSequential { domain_max, .. }
            | Self::Quantized { domain_max, .. } => Some(*domain_max),
            Self::Ramp(ramp) => Some(ramp.curve.max),
            Self::Quantile { thresholds, .. } => thresholds.last().copied(),
            _ => None,
        }
    }

    /// Range start.
    pub fn range_start(&self) -> f64 {
        match self {
            Self::Linear { range_start, .. }
            | Self::Log { range_start, .. }
            | Self::Symlog { range_start, .. }
            | Self::Pow { range_start, .. }
            | Self::Sqrt { range_start, .. }
            | Self::Band { range_start, .. }
            | Self::Time { range_start, .. } => *range_start,
            // Colour ramps carry no positional pixel range.
            Self::Colour { .. }
            | Self::Sequential { .. }
            | Self::Diverging { .. }
            | Self::Quantized { .. }
            | Self::LogSequential { .. }
            | Self::Ramp(_)
            | Self::Quantile { .. }
            | Self::Symbol { .. } => 0.0,
        }
    }

    /// Range end.
    pub fn range_end(&self) -> f64 {
        match self {
            Self::Linear { range_end, .. }
            | Self::Log { range_end, .. }
            | Self::Symlog { range_end, .. }
            | Self::Pow { range_end, .. }
            | Self::Sqrt { range_end, .. }
            | Self::Band { range_end, .. }
            | Self::Time { range_end, .. } => *range_end,
            // Colour ramps carry no positional pixel range.
            Self::Colour { .. }
            | Self::Sequential { .. }
            | Self::Diverging { .. }
            | Self::Quantized { .. }
            | Self::LogSequential { .. }
            | Self::Ramp(_)
            | Self::Quantile { .. }
            | Self::Symbol { .. } => 0.0,
        }
    }

    /// This scale with its pixel range run the other way: the domain's low end
    /// lands where its high end did, and the other way about. The domain is
    /// untouched, so what the axis covers is what it covered.
    ///
    /// A band scale's categories keep their order and take the slots from the
    /// far end, which is what swapping the range does to a band: the first
    /// category sits where the last did. The marks, ticks, gridlines and brush
    /// that read a scale's range take it as a signed pair, because the y range
    /// already runs from the bottom edge to the top (see
    /// `ChartLayout::y_range`), so a reversed scale needs no case of its own in
    /// them. The shell's `tests/axis_vocabulary_reverse.rs` holds that for dots,
    /// bars, tick marks and the brush.
    ///
    /// A colour, sequential or diverging scale has no pixel range and is returned
    /// as it is.
    #[must_use]
    pub fn reversed(&self) -> Self {
        self.with_range(self.range_end(), self.range_start())
    }

    /// This colour scale run the other way, as a plot's `colorReverse: true`
    /// asks. A scale that maps no colour is returned as it is.
    ///
    /// A sequential or a diverging scale keeps its domain and its pivot and has
    /// its stops reversed, so the value that wore the low pole wears the high
    /// one and the legend's two ends read the values they read before. A
    /// diverging ramp's stops run pole to pole through the midpoint, evenly
    /// spaced, so reversing them puts the two arms on each other's sides and
    /// leaves the midpoint colour at the pivot.
    ///
    /// A colour scale keeps its palette and has its categories reversed: the
    /// category in the first slot takes the slot the last one had, and a legend
    /// that lists categories in scale order lists them from the other end.
    #[must_use]
    pub fn colour_reversed(&self) -> Self {
        match self.clone() {
            Self::Colour {
                mut categories,
                palette,
            } => {
                categories.reverse();
                Self::Colour {
                    categories,
                    palette,
                }
            }
            Self::Sequential {
                domain_min,
                domain_max,
                mut stops,
            } => {
                stops.reverse();
                Self::Sequential {
                    domain_min,
                    domain_max,
                    stops,
                }
            }
            Self::Diverging {
                domain_min,
                domain_max,
                pivot,
                mut stops,
            } => {
                stops.reverse();
                Self::Diverging {
                    domain_min,
                    domain_max,
                    pivot,
                    stops,
                }
            }
            Self::Quantized {
                domain_min,
                domain_max,
                mut colours,
            } => {
                colours.reverse();
                Self::Quantized {
                    domain_min,
                    domain_max,
                    colours,
                }
            }
            Self::Ramp(mut ramp) => {
                ramp.stops.reverse();
                Self::Ramp(ramp)
            }
            Self::LogSequential {
                domain_min,
                domain_max,
                mut stops,
            } => {
                stops.reverse();
                Self::LogSequential {
                    domain_min,
                    domain_max,
                    stops,
                }
            }
            Self::Quantile {
                thresholds,
                mut colours,
                values,
            } => {
                colours.reverse();
                Self::Quantile {
                    thresholds,
                    colours,
                    values,
                }
            }
            other @ (Self::Linear { .. }
            | Self::Log { .. }
            | Self::Symlog { .. }
            | Self::Pow { .. }
            | Self::Band { .. }
            | Self::Time { .. }
            | Self::Sqrt { .. }
            | Self::Symbol { .. }) => other,
        }
    }
}

/// Optional override of data-inferred scale domains per axis.
///
/// When `Some`, the chart renders only the specified data range on that axis.
/// When `None`, the full data-inferred domain is used.
/// Used by pan/zoom navigation — the interaction layer mutates this struct,
/// the render and engine layers consume it read-only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ViewExtent {
    /// Overridden x-axis domain: `Some((min, max))` or `None` for full extent.
    pub x: Option<(f64, f64)>,
    /// Overridden y-axis domain: `Some((min, max))` or `None` for full extent.
    pub y: Option<(f64, f64)>,
}

/// Collection of inferred scales for a chart, keyed by channel, plus the canvas
/// palette they were resolved against.
///
/// The palette rides here rather than beside here because a scale is precisely
/// the thing that maps data to ink: a categorical [`Scale::Colour`] stores the
/// mode's eight Harbour slots, and [`crate::mark::MarkRenderer::render`] already
/// takes a `&ScaleSet` — so the marks reach [`ChartInk::mark_default`] and
/// [`ChartInk::null`] through an argument they were already given, and no mark
/// signature moved to make it possible.
///
/// [`ScaleSet::new`] is light, which is the mode this renderer drew before it
/// could be told one; `no_light_paint_reaches_the_dark_canvas` in
/// `tests/dark_canvas.rs` holds the other direction, that a set built
/// [`ScaleSet::in_ink`] on the dark canvas lays down no light paint.
#[derive(Debug, Clone, Default)]
pub struct ScaleSet {
    scales: HashMap<Channel, Scale>,
    ink: ChartInk,
    projection: Option<crate::mark::Projection>,
    geo_extent: Option<crate::mark::GeoExtent>,
    shape_frame: Option<(f64, f64, f64, f64)>,
    plot_frame: Option<(f64, f64, f64, f64)>,
    plot_runs: Option<((f64, f64), (f64, f64))>,
    tile: Option<(f64, f64)>,
    navigated: bool,
    navigated_axes: (bool, bool),
    view_extent_axes: (bool, bool),
    split: bool,
    hex_lattice: Option<HexLattice>,
    /// What the layers' `r` columns hold, and the densities their dots are sized
    /// by, which the one radius scale is over.
    column_radii: Vec<f64>,
    density_radii: Vec<f64>,
}

/// The hexagon lattice a hexbin layer binned its rows on, in DATA units: the
/// extent the lowerer binned over and the constant hex half-extents it emitted.
///
/// Recorded by the hexbin over a navigated frame, where the plot's domains are
/// the frame the reader chose rather than the hexbin's widened extent, so a
/// sibling hexgrid cannot recover the lattice from the domains and reads it
/// from here instead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HexLattice {
    /// The binned x extent's low end.
    pub x_min: f64,
    /// The binned x extent's high end.
    pub x_max: f64,
    /// The binned y extent's low end.
    pub y_min: f64,
    /// The binned y extent's high end.
    pub y_max: f64,
    /// A hex's half-width in x units.
    pub half_width: f64,
    /// A hex's half-height in y units.
    pub half_height: f64,
}

impl ScaleSet {
    /// Whether the plot these scales belong to is split into small multiples.
    /// The positional scales then place its FIRST panel, so a pixel anywhere
    /// else on the plot does not invert through them, and whatever reads a
    /// pointer back asks this first.
    #[must_use]
    pub fn is_split(&self) -> bool {
        self.split
    }

    /// Record that the plot is split ([`Self::is_split`]).
    pub fn set_split(&mut self) {
        self.split = true;
    }

    /// Whether a pan or zoom has installed the plot's positional domains: the
    /// frame the reader chose, which a mark re-fitting its aspect fits on its
    /// own rather than widening back to its data. Set by the scene builder
    /// before its second `augment_scales` pass over a navigated plot.
    #[must_use]
    pub fn navigated(&self) -> bool {
        self.navigated
    }

    /// Record that a pan or zoom installed the positional domains
    /// ([`Self::navigated`]) on both positional axes.
    pub fn set_navigated(&mut self) {
        self.navigated = true;
        self.navigated_axes = (true, true);
    }

    /// Forget the densities dots are sized by, before the marks are fitted again.
    pub(crate) fn forget_density_radii(&mut self) {
        self.density_radii.clear();
    }

    /// Record which positional axes `(x, y)` carry an installed pan/zoom extent.
    pub fn set_navigated_axes(&mut self, x: bool, y: bool) {
        self.navigated = true;
        self.navigated_axes = (x, y);
    }

    /// Record which positional axes `(x, y)` carry a pending [`ViewExtent`]
    /// before pass 1 of `augment_scales`, so grid marks do not apply
    /// un-navigated declared bin pitches to a navigated axis while leaving an
    /// un-navigated sibling axis on its declared pitch
    /// (`navigated_written_domain_heatmap_keeps_bounded_grid_and_accurate_ramp`).
    pub fn set_view_extent_axes(&mut self, x: bool, y: bool) {
        self.view_extent_axes = (x, y);
    }

    /// Whether `channel` (`X` or `Y`) is navigated or has a pending [`ViewExtent`].
    #[must_use]
    pub fn axis_navigated(&self, channel: Channel) -> bool {
        match channel {
            Channel::X => self.navigated_axes.0 || self.view_extent_axes.0,
            Channel::Y => self.navigated_axes.1 || self.view_extent_axes.1,
            _ => false,
        }
    }

    /// The lattice a hexbin layer on this plot binned on, when it recorded one
    /// ([`HexLattice`]).
    #[must_use]
    pub fn hex_lattice(&self) -> Option<HexLattice> {
        self.hex_lattice
    }

    /// Record the lattice a hexbin layer binned on ([`Self::hex_lattice`]).
    pub fn set_hex_lattice(&mut self, lattice: HexLattice) {
        self.hex_lattice = Some(lattice);
    }

    /// Create an empty scale set on the light canvas.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an empty scale set on `ink`'s canvas.
    #[must_use]
    pub fn in_ink(ink: ChartInk) -> Self {
        Self {
            scales: HashMap::new(),
            ink,
            projection: None,
            geo_extent: None,
            shape_frame: None,
            plot_frame: None,
            plot_runs: None,
            tile: None,
            navigated: false,
            navigated_axes: (false, false),
            view_extent_axes: (false, false),
            split: false,
            hex_lattice: None,
            column_radii: Vec::new(),
            density_radii: Vec::new(),
        }
    }

    /// The map projection the PLOT these scales belong to names, if any.
    ///
    /// **The x and y domains are in this projection's planar units**, not in
    /// degrees — that is what a projection means for a plot in Observable Plot
    /// and therefore in Mosaic, and it is why this rides on the scale set rather
    /// than on each mark. Two readers today: [`crate::mark::PlotGraticule::of`]
    /// inverts the fitted domains through it to lay the plot's one graticule
    /// across the plot area, and `brightfield-shell`'s `axis_interval` inverts a
    /// brush pixel back to a longitude or a latitude through it.
    #[must_use]
    pub fn projection(&self) -> Option<crate::mark::Projection> {
        self.projection
    }

    /// The geographic rectangle every projected mark on the plot covers between
    /// them, in DEGREES — what the graticule's step is picked from.
    ///
    /// Accumulated where the projected domains are (`project_positional_domains`,
    /// private to this module),
    /// from the same pass over the same coordinates, so a plot's ghost layer and
    /// its brushed subset get the same answer. Deriving it per mark from that
    /// mark's own batch is what made a brushed point map draw a second, finer
    /// graticule over the selection.
    #[must_use]
    pub fn geo_extent(&self) -> Option<crate::mark::GeoExtent> {
        self.geo_extent
    }

    /// The box, in projected units `(u_min, u_max, v_min, v_max)`, that the
    /// `geo` layers framing the plot cover between them: the shapes its
    /// x and y domains were fitted round, keeping their aspect. `None` for a
    /// plot no `geo` layer framed.
    ///
    /// [`Self::geo_extent`] is the same thing for a plot of projected
    /// longitudes and latitudes; this is it for a plot of shapes, such as a
    /// choropleth, whose map sits centred in a box taller or wider than it.
    #[must_use]
    pub fn shape_frame(&self) -> Option<(f64, f64, f64, f64)> {
        self.shape_frame
    }

    /// Widen [`Self::shape_frame`] by the box of one more `geo` layer, in
    /// projected units. Called by the geo renderer as it fits the plot.
    pub fn widen_shape_frame(&mut self, (u0, u1, v0, v1): (f64, f64, f64, f64)) {
        self.shape_frame = Some(match self.shape_frame {
            None => (u0, u1, v0, v1),
            Some((a0, a1, b0, b1)) => (a0.min(u0), a1.max(u1), b0.min(v0), b1.max(v1)),
        });
    }

    /// The pixels `channel`'s axis runs over, low end first: its scale's range,
    /// or the plot's own where the plot writes a range for the scale. A mark
    /// drawn across the whole plot spans these, since a written range moves
    /// values and not the frame.
    #[must_use]
    pub fn axis_run(&self, channel: Channel) -> Option<(f64, f64)> {
        let own = match channel {
            Channel::X => self.plot_runs.map(|(x, _)| x),
            Channel::Y => self.plot_runs.map(|(_, y)| y),
            _ => None,
        };
        let scale = self.get(channel)?;
        Some(own.unwrap_or((scale.range_start(), scale.range_end())))
    }

    /// Record the plot's own x and y runs, for a plot that writes a range
    /// ([`Self::axis_run`]).
    pub fn set_plot_runs(&mut self, x: (f64, f64), y: (f64, f64)) {
        self.plot_runs = Some((x, y));
    }

    /// The plot's inner frame `(left, right, top, bottom)` in plot-local logical
    /// pixels, set when scales are inferred from a layout. Used by marks anchored
    /// to the frame itself (`text` with `frameAnchor`) when an axis has no scale,
    /// and by a mark with one axis to place itself on the other.
    #[must_use]
    pub fn plot_frame(&self) -> Option<(f64, f64, f64, f64)> {
        self.plot_frame
    }

    /// Record the plot's inner frame `(left, right, top, bottom)` in plot-local
    /// logical pixels ([`Self::plot_frame`]).
    pub fn set_plot_frame(&mut self, frame: (f64, f64, f64, f64)) {
        self.plot_frame = Some(frame);
    }

    /// The full logical tile width in the same coordinate space as
    /// [`Self::plot_frame`], set from `ChartLayout::width` when scales are
    /// inferred from a layout. Used by explicit `axisX` marks so horizontal
    /// tick-label containment matches `render_x_axis_line` even when the left
    /// margin is wide.
    #[must_use]
    pub fn tile_width(&self) -> Option<f64> {
        self.tile.map(|(width, _)| width)
    }

    /// The whole tile's width and height, in the pixels of
    /// [`Self::plot_frame`]: what an axis title stands inside.
    #[must_use]
    pub fn tile(&self) -> Option<(f64, f64)> {
        self.tile
    }

    /// Record the tile's width and height ([`Self::tile`]).
    pub fn set_tile(&mut self, width: f64, height: f64) {
        self.tile = Some((width, height));
    }

    /// Record the plot's projection and the geographic extent its projected
    /// marks cover. Called by the private `project_positional_domains`; also by tests
    /// that assemble a scale set by hand.
    pub fn set_projection(
        &mut self,
        projection: crate::mark::Projection,
        extent: Option<crate::mark::GeoExtent>,
    ) {
        self.projection = Some(projection);
        self.geo_extent = extent;
    }

    /// The canvas palette this set's scales were resolved against.
    #[must_use]
    pub fn ink(&self) -> ChartInk {
        self.ink
    }

    /// Insert a scale for a channel.
    pub fn insert(&mut self, channel: Channel, scale: Scale) {
        self.scales.insert(channel, scale);
    }

    /// Get the scale for a channel.
    pub fn get(&self, channel: Channel) -> Option<&Scale> {
        self.scales.get(&channel)
    }
}

#[cfg(test)]
mod tests {
    use brightfield_spec::layout::FixedDomains;

    use super::infer::union_scales;
    use super::*;

    #[test]
    fn linear_scale_maps_correctly() {
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: 0.0,
            range_end: 500.0,
            tuning: Default::default(),
        };
        assert!((scale.map_f64(0.0) - 0.0).abs() < f64::EPSILON);
        assert!((scale.map_f64(50.0) - 250.0).abs() < f64::EPSILON);
        assert!((scale.map_f64(100.0) - 500.0).abs() < f64::EPSILON);
    }

    // --- ViewExtent ---

    #[test]
    fn view_extent_with_both_axes() {
        let ve = ViewExtent {
            x: Some((10.0, 50.0)),
            y: Some((100.0, 200.0)),
        };
        assert_eq!(ve.x, Some((10.0, 50.0)));
        assert_eq!(ve.y, Some((100.0, 200.0)));
    }

    #[test]
    fn view_extent_with_none_axes() {
        let ve = ViewExtent::default();
        assert_eq!(ve.x, None);
        assert_eq!(ve.y, None);
    }

    #[test]
    fn view_extent_partial() {
        let ve = ViewExtent {
            x: Some((1.0, 2.0)),
            y: None,
        };
        assert!(ve.x.is_some());
        assert!(ve.y.is_none());
    }

    // --- Scale::inverse_f64 ---

    #[test]
    fn linear_inverse_at_endpoints() {
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: 0.0,
            range_end: 500.0,
            tuning: Default::default(),
        };
        let inv_min = scale.inverse_f64(0.0).expect("linear should return Some");
        let inv_max = scale.inverse_f64(500.0).expect("linear should return Some");
        assert!((inv_min - 0.0).abs() < f64::EPSILON);
        assert!((inv_max - 100.0).abs() < f64::EPSILON);
    }

    #[test]
    fn linear_inverse_at_midpoint() {
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: 0.0,
            range_end: 500.0,
            tuning: Default::default(),
        };
        let inv_mid = scale.inverse_f64(250.0).expect("linear should return Some");
        assert!((inv_mid - 50.0).abs() < f64::EPSILON);
    }

    #[test]
    fn linear_inverse_roundtrip() {
        let scale = Scale::Linear {
            domain_min: 10.0,
            domain_max: 90.0,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        let value = 55.0;
        let pixel = scale.map_f64(value);
        let roundtrip = scale.inverse_f64(pixel).unwrap();
        assert!((roundtrip - value).abs() < 1e-10);
    }

    #[test]
    fn time_inverse() {
        let scale = Scale::Time {
            domain_min_us: 1_000_000,
            domain_max_us: 4_000_000,
            range_start: 0.0,
            range_end: 300.0,
            tuning: Default::default(),
        };
        let inv = scale.inverse_f64(100.0).expect("time should return Some");
        // At 1/3 of the range => 1/3 of domain span
        let expected = 1_000_000.0 + (3_000_000.0 / 3.0);
        assert!((inv - expected).abs() < 1.0);
    }

    #[test]
    fn band_inverse_returns_none() {
        let scale = Scale::Band {
            categories: vec!["a".to_string(), "b".to_string()],
            range_start: 0.0,
            range_end: 200.0,
            padding: 0.1,
            spacing: None,
        };
        assert!(scale.inverse_f64(100.0).is_none());
    }

    #[test]
    fn colour_inverse_returns_none() {
        let scale = Scale::Colour {
            categories: vec!["a".to_string()],
            palette: vec![[1.0, 0.0, 0.0, 1.0]],
        };
        assert!(scale.inverse_f64(50.0).is_none());
    }

    #[test]
    fn band_scale_maps_categories() {
        let scale = Scale::Band {
            categories: vec!["a".to_string(), "b".to_string(), "c".to_string()],
            range_start: 0.0,
            range_end: 300.0,
            padding: 0.1,
            spacing: None,
        };
        let a_pos = scale.map_category("a").expect("a should map");
        let b_pos = scale.map_category("b").expect("b should map");
        let c_pos = scale.map_category("c").expect("c should map");
        assert!(a_pos < b_pos);
        assert!(b_pos < c_pos);
        assert!(scale.map_category("d").is_none());

        let bw = scale.band_width().expect("should have band width");
        assert!(bw > 0.0);
        assert!(bw < 100.0); // each band is 100px wide, with 10% padding -> 90px
    }

    // --- Scale::Sequential + map_continuous ---

    #[test]
    fn map_continuous_interpolates_and_clamps() {
        let black = [0.0, 0.0, 0.0, 1.0];
        let white = [1.0, 1.0, 1.0, 1.0];
        let scale = Scale::Sequential {
            domain_min: 0.0,
            domain_max: 10.0,
            stops: vec![black, white],
        };

        // Endpoints return the first/last stop exactly.
        assert_eq!(scale.map_continuous(0.0), black);
        assert_eq!(scale.map_continuous(10.0), white);

        // Midpoint of a 2-stop ramp is the channel-wise average.
        let mid = scale.map_continuous(5.0);
        for (c, v) in mid.iter().take(3).enumerate() {
            assert!((v - 0.5).abs() < 1e-6, "channel {c} mid = {v}");
        }

        // Out-of-domain values clamp to the endpoints.
        assert_eq!(scale.map_continuous(-5.0), black);
        assert_eq!(scale.map_continuous(42.0), white);

        // A degenerate (min == max) domain returns the top stop.
        let degenerate = Scale::Sequential {
            domain_min: 3.0,
            domain_max: 3.0,
            stops: vec![black, white],
        };
        assert_eq!(degenerate.map_continuous(3.0), white);
    }

    #[test]
    fn map_continuous_locates_correct_bracket() {
        // Three stops over [0, 2]: red, green, blue. A value at t=0.75 sits in the
        // second segment (green → blue) three-quarters along.
        let scale = Scale::Sequential {
            domain_min: 0.0,
            domain_max: 2.0,
            stops: vec![
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 1.0, 0.0, 1.0],
                [0.0, 0.0, 1.0, 1.0],
            ],
        };
        let c = scale.map_continuous(1.5); // t = 0.75 → seg 1, frac 0.5
        assert!((c[0] - 0.0).abs() < 1e-6);
        assert!((c[1] - 0.5).abs() < 1e-6, "green = {}", c[1]);
        assert!((c[2] - 0.5).abs() < 1e-6, "blue = {}", c[2]);
    }

    // --- adding Sequential leaves every exhaustive match decided ---

    #[test]
    fn sequential_match_arms_decided() {
        let stops = SequentialScheme::Viridis.stops();
        let a = Scale::Sequential {
            domain_min: 0.0,
            domain_max: 10.0,
            stops: stops.clone(),
        };
        let b = Scale::Sequential {
            domain_min: 0.0,
            domain_max: 25.0,
            stops: stops.clone(),
        };

        // union_scales unions by min-of-mins / max-of-maxes.
        let unioned = union_scales(&[a.clone(), b], 0.0, 0.0).expect("union yields a scale");
        match unioned {
            Scale::Sequential {
                domain_min,
                domain_max,
                ..
            } => {
                assert!((domain_min - 0.0).abs() < f64::EPSILON);
                assert!((domain_max - 25.0).abs() < f64::EPSILON);
            }
            other => panic!("expected Sequential, got {other:?}"),
        }

        // compute_ticks returns no positional ticks; domain_max reads the extent.
        assert!(crate::axis::compute_ticks(&a, 5).is_empty());
        assert_eq!(a.domain_min(), Some(0.0));
        assert_eq!(a.domain_max(), Some(10.0));
        // A colour ramp has no positional pixel range and cannot invert.
        assert_eq!(a.range_start(), 0.0);
        assert_eq!(a.range_end(), 0.0);
        assert!(a.inverse_f64(5.0).is_none());
    }

    // ---- diverging ----

    pub(super) const A: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    pub(super) const M: [f32; 4] = [0.5, 0.5, 0.5, 1.0];
    pub(super) const B: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

    fn diverging(domain_min: f64, domain_max: f64, pivot: f64) -> Scale {
        Scale::Diverging {
            domain_min,
            domain_max,
            pivot,
            stops: vec![A, M, B],
        }
    }

    /// Each arm is mapped over its OWN span, so the pivot is the middle colour
    /// and the poles sit at the domain's ends, even when the domain is uneven
    /// about the pivot. A sequential scale over the same stops would put the
    /// middle colour at the domain's middle, 5, not at the pivot, 2.
    #[test]
    fn a_diverging_scale_maps_each_arm_over_its_own_span() {
        let scale = diverging(0.0, 10.0, 2.0);
        assert_eq!(scale.map_continuous(0.0), A, "the low end is the low pole");
        assert_eq!(
            scale.map_continuous(2.0),
            M,
            "the pivot is the middle colour"
        );
        assert_eq!(
            scale.map_continuous(10.0),
            B,
            "the high end is the high pole"
        );
        assert_eq!(
            scale.map_continuous(1.0),
            [0.25, 0.25, 0.25, 1.0],
            "halfway down the lower arm is halfway from the pole to the middle"
        );
        assert_eq!(
            scale.map_continuous(6.0),
            [0.75, 0.75, 0.75, 1.0],
            "halfway up the upper arm is halfway from the middle to the pole"
        );
        assert_eq!(
            scale.map_continuous(-5.0),
            A,
            "below the domain clamps to the pole"
        );
        assert_eq!(
            scale.map_continuous(99.0),
            B,
            "above the domain clamps to the pole"
        );
    }

    /// A domain that stops at the pivot on one side has no span there; a value
    /// at the pivot is still the middle colour and does not divide by zero.
    #[test]
    fn a_diverging_arm_with_no_span_maps_to_the_middle_colour() {
        let scale = diverging(2.0, 10.0, 2.0);
        assert_eq!(scale.map_continuous(2.0), M);
        assert_eq!(scale.map_continuous(1.0), M);
        assert_eq!(scale.map_continuous(10.0), B);
        let scale = diverging(0.0, 2.0, 2.0);
        assert_eq!(scale.map_continuous(2.0), M);
        assert_eq!(scale.map_continuous(5.0), M);
        assert_eq!(scale.map_continuous(0.0), A);
    }

    /// A diverging scale rebuilt after a gesture keeps the launch pivot and
    /// widens about it, so the ends stay as far from the pivot on one side as
    /// on the other.
    #[test]
    fn anchoring_a_diverging_scale_widens_it_about_the_launch_pivot() {
        // A rebuilt scale is not even about the pivot when its rows reach 22
        // below it and only 8 above; the anchored one is, at the greater reach.
        let launch = diverging(-3.0, 7.0, 2.0);
        let fresh = diverging(-20.0, 10.0, 2.0);
        let Scale::Diverging {
            domain_min,
            domain_max,
            pivot,
            ..
        } = anchor_scale(&launch, &fresh)
        else {
            panic!("a diverging scale anchors to a diverging scale");
        };
        assert_eq!((domain_min, domain_max, pivot), (-20.0, 24.0, 2.0));
        // A subset of the launch domain leaves it as it was.
        let Scale::Diverging {
            domain_min,
            domain_max,
            ..
        } = anchor_scale(&launch, &diverging(0.0, 4.0, 2.0))
        else {
            panic!("diverging");
        };
        assert_eq!((domain_min, domain_max), (-3.0, 7.0));
    }

    /// A ramp's two ends are its first and last stops exactly, and the position
    /// between them is a lerp.
    #[test]
    fn a_ramp_returns_its_end_stops_exactly() {
        // The design pair's own ramp: a lerp up to its last stop is one ulp short
        // of it, so exactness is a property of the code and not of the numbers.
        let stops = diverging_stops(None, &ChartInk::LIGHT);
        assert_eq!(ramp_at(&stops, 0.0), stops[0]);
        assert_eq!(ramp_at(&stops, 1.0), *stops.last().unwrap());
        assert_eq!(ramp_at(&stops, 0.5), stops[5]);
        assert_eq!(ramp_at(&stops, 1.5), *stops.last().unwrap(), "clamped");
        assert_eq!(ramp_at(&[], 0.5), [0.0, 0.0, 0.0, 1.0]);
    }

    /// **A reversed scale puts every value where the mirror of its pixel range
    /// puts it, and leaves the domain alone.** Linear, log, symlog and time
    /// carry a signed range pair; a band's slots fall from the far end; a colour
    /// ramp has no pixel range and is returned as it was. The mirror is taken
    /// from the unreversed scale, so the check is not the swap read back.
    #[test]
    fn a_reversed_scale_mirrors_every_positional_value_and_keeps_its_domain() {
        let (start, end) = (40.0, 540.0);
        let positional = [
            Scale::Linear {
                domain_min: 2.0,
                domain_max: 12.0,
                range_start: start,
                range_end: end,
                tuning: Default::default(),
            },
            Scale::Log {
                domain_min: 1.0,
                domain_max: 1000.0,
                range_start: start,
                range_end: end,
                tuning: Default::default(),
            },
            Scale::Symlog {
                domain_min: -5.0,
                domain_max: 50.0,
                range_start: start,
                range_end: end,
                tuning: Default::default(),
            },
            Scale::Time {
                domain_min_us: 1_000_000,
                domain_max_us: 9_000_000,
                range_start: start,
                range_end: end,
                tuning: Default::default(),
            },
        ];
        for scale in positional {
            let flipped = scale.reversed();
            assert_eq!(
                (flipped.domain_min(), flipped.domain_max()),
                (scale.domain_min(), scale.domain_max()),
                "the domain is the same: {scale:?}"
            );
            let (lo, hi) = (scale.domain_min().unwrap(), scale.domain_max().unwrap());
            for t in [0.0, 0.1, 0.5, 0.75, 1.0] {
                let value = lo + t * (hi - lo);
                let mirror = start + end - scale.map_f64(value);
                assert!(
                    (flipped.map_f64(value) - mirror).abs() < 1e-6,
                    "{value} lands at {} on {flipped:?}; the mirror of {} is {mirror}",
                    flipped.map_f64(value),
                    scale.map_f64(value)
                );
            }
            assert!(
                (flipped.map_f64(lo) - end).abs() < 1e-6
                    && (flipped.map_f64(hi) - start).abs() < 1e-6,
                "the lowest value is at the range's far end: {flipped:?}"
            );
            // Reversing twice is the scale it started as.
            assert_eq!(
                (
                    flipped.reversed().range_start(),
                    flipped.reversed().range_end()
                ),
                (scale.range_start(), scale.range_end())
            );
        }

        let band = Scale::Band {
            categories: vec!["a".into(), "b".into(), "c".into()],
            range_start: start,
            range_end: end,
            padding: 0.2,
            spacing: None,
        };
        let flipped = band.reversed();
        for name in ["a", "b", "c"] {
            let mirror = start + end - band.map_category(name).unwrap();
            assert!(
                (flipped.map_category(name).unwrap() - mirror).abs() < 1e-6,
                "{name} takes the mirrored slot"
            );
        }
        assert!(
            flipped.map_category("a").unwrap() > flipped.map_category("c").unwrap(),
            "the first category is at the far end"
        );
        let Scale::Band { categories, .. } = &flipped else {
            panic!("a band stays a band")
        };
        assert_eq!(
            categories,
            &["a", "b", "c"],
            "the categories keep their order"
        );

        let ramp = Scale::Sequential {
            domain_min: 0.0,
            domain_max: 1.0,
            stops: vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]],
        };
        assert_eq!(
            format!("{:?}", ramp.reversed()),
            format!("{ramp:?}"),
            "a colour ramp has no pixel range to run the other way"
        );
    }

    // --- log and quantile colour scales ---

    fn black_to_white() -> Vec<[f32; 4]> {
        vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]]
    }

    /// The red channel of a black-to-white ramp is `t`, so it reads the position
    /// a value took along the ramp.
    fn position(scale: &Scale, value: f64) -> f64 {
        f64::from(scale.map_continuous(value)[0])
    }

    #[test]
    fn quantile_colour_puts_equal_counts_in_each_step() {
        let values: Vec<f64> = (1..=90).map(f64::from).collect();
        let scale = Scale::quantile(&values, &black_to_white(), 9).expect("a scale");
        let mut counts = [0usize; 9];
        for v in &values {
            counts[scale.step_of(*v).expect("a step")] += 1;
        }
        assert_eq!(counts, [10; 9]);
        assert_eq!(scale.step_edges().map(|e| e.len()), Some(10));
    }

    #[test]
    fn quantile_colour_steps_wear_the_ramp_at_even_spacing() {
        let values: Vec<f64> = (1..=8).map(f64::from).collect();
        let scale = Scale::quantile(&values, &black_to_white(), 4).expect("a scale");
        assert_eq!(position(&scale, 1.0), 0.0);
        assert_eq!(position(&scale, 8.0), 1.0);
    }

    #[test]
    fn log_colour_is_linear_in_the_logarithm() {
        let scale = Scale::log_sequential(&[1.0, 10.0, 100.0], black_to_white()).expect("a scale");
        assert!((position(&scale, 1.0) - 0.0).abs() < 1e-6);
        assert!((position(&scale, 10.0) - 0.5).abs() < 1e-6);
        assert!((position(&scale, 100.0) - 1.0).abs() < 1e-6);
        assert_eq!(scale.log_decades(), vec![10.0]);
    }

    #[test]
    fn log_colour_takes_the_low_end_for_zero_and_negatives() {
        let scale =
            Scale::log_sequential(&[0.0, -5.0, 2.0, 200.0], black_to_white()).expect("a scale");
        // The low end of the domain is the smallest positive value, not zero.
        assert_eq!(scale.domain_min(), Some(2.0));
        for v in [0.0, -5.0, -1e9, f64::NAN] {
            let colour = scale.map_continuous(v);
            assert_eq!(colour, [0.0, 0.0, 0.0, 1.0], "{v}");
            assert!(colour.iter().all(|c| c.is_finite()));
        }
        let none_positive = Scale::log_sequential(&[0.0, -3.0], black_to_white()).expect("a scale");
        for v in [0.0, -3.0] {
            assert_eq!(none_positive.map_continuous(v), [0.0, 0.0, 0.0, 1.0]);
        }
    }

    #[test]
    fn a_quantile_with_ties_keeps_every_value_on_one_side_of_a_cut() {
        let values = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.0, 3.0];
        let scale = Scale::quantile(&values, &black_to_white(), 4).expect("a scale");
        let steps: Vec<usize> = values.iter().map(|v| scale.step_of(*v).unwrap()).collect();
        assert!(steps[..6].iter().all(|s| *s == steps[0]), "{steps:?}");
    }

    #[test]
    fn a_log_domain_with_no_span_maps_every_value_to_the_low_end() {
        let scale = Scale::log_sequential(&[7.0, 7.0], black_to_white()).expect("a scale");
        for v in [7.0, 70.0, 0.5] {
            assert_eq!(scale.map_continuous(v), [0.0, 0.0, 0.0, 1.0], "{v}");
        }
    }

    #[test]
    fn a_fixed_colour_domain_holds_a_log_scale_and_a_quantile_scale() {
        let ramp = black_to_white();
        let first = |s: Scale| {
            let mut set = ScaleSet::new();
            set.insert(Channel::Fill, s);
            let mut pins = PinnedDomains::default();
            pins.capture(
                &set,
                FixedDomains {
                    x: false,
                    y: false,
                    colour: true,
                    ..FixedDomains::default()
                },
            );
            pins
        };
        // Log: the rows move, the ends stay.
        let pins = first(Scale::log_sequential(&[1.0, 100.0], ramp.clone()).unwrap());
        let mut later = ScaleSet::new();
        later.insert(
            Channel::Fill,
            Scale::log_sequential(&[10.0, 20.0], ramp.clone()).unwrap(),
        );
        apply_colour_pin(&mut later, &pins);
        assert_eq!(
            later.get(Channel::Fill).and_then(Scale::domain_min),
            Some(1.0)
        );
        assert_eq!(
            later.get(Channel::Fill).and_then(Scale::domain_max),
            Some(100.0)
        );
        // Quantile: the cuts stay.
        let values: Vec<f64> = (1..=40).map(f64::from).collect();
        let pins = first(Scale::quantile(&values, &ramp, 4).unwrap());
        let mut later = ScaleSet::new();
        later.insert(
            Channel::Fill,
            Scale::quantile(&[100.0, 200.0, 300.0, 400.0], &ramp, 4).unwrap(),
        );
        apply_colour_pin(&mut later, &pins);
        assert_eq!(
            later.get(Channel::Fill).and_then(Scale::step_edges),
            Scale::quantile(&values, &ramp, 4).unwrap().step_edges()
        );
    }

    #[test]
    fn a_thinned_quantile_layer_keeps_its_weight_when_another_layer_joins() {
        let ramp = black_to_white();
        // A holds twice the rows of B, and so the median.
        let a: Vec<f64> = (0..200_000).map(|i| f64::from(i) / 200_000.0).collect();
        let b: Vec<f64> = (0..100_000)
            .map(|i| 1.0 + f64::from(i) / 100_000.0)
            .collect();
        let first = Scale::quantile(&a, &ramp, 2).expect("a scale");
        let both = Scale::quantile_over(&b, Some(&first), &ramp, 2).expect("a scale");
        let edges = both.step_edges().expect("edges");
        assert!(
            edges[1] < 1.0,
            "the middle cut {} falls in A's range",
            edges[1]
        );
        assert_eq!((edges[0], edges[2]), (0.0, 1.0 + 99_999.0 / 100_000.0));
    }

    #[test]
    fn a_pinned_quantile_does_not_override_a_scale_of_another_step_count() {
        let ramp = black_to_white();
        let values: Vec<f64> = (1..=60).map(f64::from).collect();
        let mut first = ScaleSet::new();
        first.insert(Channel::Fill, Scale::quantile(&values, &ramp, 4).unwrap());
        let mut pins = PinnedDomains::default();
        pins.capture(
            &first,
            FixedDomains {
                x: false,
                y: false,
                colour: true,
                ..FixedDomains::default()
            },
        );
        let mut later = ScaleSet::new();
        later.insert(Channel::Fill, Scale::quantile(&values, &ramp, 6).unwrap());
        apply_colour_pin(&mut later, &pins);
        assert_eq!(
            later
                .get(Channel::Fill)
                .and_then(Scale::step_edges)
                .map(|e| e.len()),
            Some(7)
        );
    }

    #[test]
    fn a_layer_of_ones_is_a_real_log_domain_and_no_positive_value_is_none() {
        let ramp = black_to_white();
        let ones = Scale::log_sequential(&[1.0, 1.0], ramp.clone()).unwrap();
        let wide = Scale::log_sequential(&[5.0, 500.0], ramp.clone())
            .unwrap()
            .log_widened_over(Some(&ones));
        assert_eq!(
            (wide.domain_min(), wide.domain_max()),
            (Some(1.0), Some(500.0))
        );
        // A layer with no positive value leaves the other's domain alone.
        let none = Scale::log_sequential(&[0.0, -1.0], ramp.clone()).unwrap();
        let kept = Scale::log_sequential(&[5.0, 500.0], ramp.clone())
            .unwrap()
            .log_widened_over(Some(&none));
        assert_eq!(
            (kept.domain_min(), kept.domain_max()),
            (Some(5.0), Some(500.0))
        );
        // And a pin does not hold the placeholder as a domain.
        assert_eq!(ColourPin::of(&none), None);
        assert!(ColourPin::of(&ones).is_some());
    }
}

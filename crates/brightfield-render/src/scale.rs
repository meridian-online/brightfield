//! Scale types and inference — mapping data domains to pixel ranges.
//!
//! Supports linear (numeric), band (categorical), and time (timestamp) scales.
//! Scale inference examines Arrow column types to determine the appropriate
//! scale type for each encoding channel.

use std::borrow::Cow;
use std::collections::HashMap;

use arrow::array::{Array, Decimal128Array, Float64Array, StringArray, TimestampMicrosecondArray};
use arrow::datatypes::{DataType, TimeUnit};
use arrow::record_batch::RecordBatch;
use brightfield_spec::ast::{ParamNode, PlotNode};
use brightfield_spec::layout::{
    resolve_colour_domain, resolve_colour_range, resolve_colour_scale_quantize,
    resolve_colour_steps, ColourDomain, DomainReading, DomainReadings, FixedDomains, ScaleType,
    DEFAULT_COLOUR_STEPS,
};
use indexmap::IndexMap;

use crate::channel::{Channel, ChannelMap};
use crate::ink::ChartInk;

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
fn sorted_day_categories(days: std::collections::BTreeSet<i32>) -> Vec<String> {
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
    },
    /// Symmetric-log scale: `sign(v) * ln(1 + |v| / C)` with `C` =
    /// [`SYMLOG_CONSTANT`], which is d3's `scaleSymlog` and Mosaic's `symlog`.
    ///
    /// Logarithmic away from the origin and linear through it, so zero and
    /// negative values keep a position — the difference from [`Scale::Log`],
    /// and the whole reason a spec is offered both.
    Symlog {
        domain_min: f64,
        domain_max: f64,
        range_start: f64,
        range_end: f64,
    },
    /// Categorical band scale: maps discrete categories to equal-width bands.
    Band {
        categories: Vec<String>,
        range_start: f64,
        range_end: f64,
        padding: f64,
    },
    /// Time scale: maps [min_us, max_us] microsecond timestamps to pixel range.
    Time {
        domain_min_us: i64,
        domain_max_us: i64,
        range_start: f64,
        range_end: f64,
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
    },
}

/// How many sorted values a [`Scale::Quantile`] keeps to be cut again over
/// another layer's.
pub const QUANTILE_KEPT: usize = 65_536;

/// d3's `scaleSymlog().constant()` default, and the one Mosaic inherits by
/// never setting it. A spec has no key for it, so it is a constant here rather
/// than a field on [`Scale::Symlog`] — which is also what lets a symlog scale
/// share its match arms with a log one.
pub const SYMLOG_CONSTANT: f64 = 1.0;

/// `ln(value)`, with `floor` standing in for anything at or below zero.
///
/// A logarithm is undefined there. The binning layer drops those rows before
/// a scale ever sees them (Mosaic's own treatment), so this is the answer to
/// "what if one arrives anyway", and the answer is the domain's low end — a
/// pixel at the axis's start rather than a NaN that silently removes a bar.
fn log_of(value: f64, floor: f64) -> f64 {
    let floor = if floor > 0.0 {
        floor
    } else {
        f64::MIN_POSITIVE
    };
    value.max(floor).ln()
}

/// d3's symlog forward transform: `sign(v) * ln(1 + |v| / C)`.
fn symlog_of(value: f64) -> f64 {
    let sign = if value < 0.0 { -1.0 } else { 1.0 };
    sign * (1.0 + value.abs() / SYMLOG_CONSTANT).ln()
}

/// d3's symlog inverse: `sign(t) * C * (e^|t| - 1)`.
fn symlog_inverse(t: f64) -> f64 {
    let sign = if t < 0.0 { -1.0 } else { 1.0 };
    sign * SYMLOG_CONSTANT * (t.abs().exp() - 1.0)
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
    /// Map a numeric value to a pixel position (linear and time scales).
    pub fn map_f64(&self, value: f64) -> f64 {
        match self {
            Self::Log {
                domain_min,
                domain_max,
                range_start,
                range_end,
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
            } => interpolate(
                symlog_of(value),
                symlog_of(*domain_min),
                symlog_of(*domain_max),
                *range_start,
                *range_end,
            ),
            Self::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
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
            } => {
                let span = (*domain_max_us - *domain_min_us) as f64;
                if span.abs() < f64::EPSILON {
                    return (*range_start + *range_end) / 2.0;
                }
                let t = (value - *domain_min_us as f64) / span;
                range_start + t * (range_end - range_start)
            }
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
    /// Returns `Some` for continuous scales (Linear, Time), `None` for discrete
    /// scales (Band, Colour) where continuous inversion is undefined.
    /// For Time scales, the returned f64 represents microsecond timestamp.
    pub fn inverse_f64(&self, pixel: f64) -> Option<f64> {
        match self {
            Self::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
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
            } => {
                let lo = symlog_of(*domain_min);
                let hi = symlog_of(*domain_max);
                Some(symlog_inverse(interpolate(
                    pixel,
                    *range_start,
                    *range_end,
                    lo,
                    hi,
                )))
            }
            Self::Band { .. }
            | Self::Colour { .. }
            | Self::Sequential { .. }
            | Self::Diverging { .. }
            | Self::Quantized { .. }
            | Self::LogSequential { .. }
            | Self::Quantile { .. }
            | Self::Sqrt { .. } => None,
        }
    }

    /// Map a category to a band centre position.
    pub fn map_category(&self, category: &str) -> Option<f64> {
        match self {
            Self::Band {
                categories,
                range_start,
                range_end,
                padding,
            } => {
                let idx = categories.iter().position(|c| c == category)?;
                let n = categories.len() as f64;
                let total_range = range_end - range_start;
                let band_width = total_range / n;
                let padded_start = range_start + band_width * *padding / 2.0;
                Some(padded_start + band_width * idx as f64 + band_width * (1.0 - *padding) / 2.0)
            }
            _ => None,
        }
    }

    /// Get the band width for bar rendering.
    pub fn band_width(&self) -> Option<f64> {
        match self {
            Self::Band {
                categories,
                range_start,
                range_end,
                padding,
            } => {
                let n = categories.len() as f64;
                if n == 0.0 {
                    return None;
                }
                let total_range = range_end - range_start;
                let band_width = total_range / n;
                Some(band_width * (1.0 - padding))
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
            | Self::Sqrt { domain_min, .. } => Some(*domain_min),
            Self::Time { domain_min_us, .. } => Some(*domain_min_us as f64),
            Self::Sequential { domain_min, .. }
            | Self::Diverging { domain_min, .. }
            | Self::LogSequential { domain_min, .. }
            | Self::Quantized { domain_min, .. } => Some(*domain_min),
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
            | Self::Sqrt { domain_max, .. } => Some(*domain_max),
            Self::Time { domain_max_us, .. } => Some(*domain_max_us as f64),
            Self::Sequential { domain_max, .. }
            | Self::Diverging { domain_max, .. }
            | Self::LogSequential { domain_max, .. }
            | Self::Quantized { domain_max, .. } => Some(*domain_max),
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
            | Self::Sqrt { range_start, .. }
            | Self::Band { range_start, .. }
            | Self::Time { range_start, .. } => *range_start,
            // Colour ramps carry no positional pixel range.
            Self::Colour { .. }
            | Self::Sequential { .. }
            | Self::Diverging { .. }
            | Self::Quantized { .. }
            | Self::LogSequential { .. }
            | Self::Quantile { .. } => 0.0,
        }
    }

    /// Range end.
    pub fn range_end(&self) -> f64 {
        match self {
            Self::Linear { range_end, .. }
            | Self::Log { range_end, .. }
            | Self::Symlog { range_end, .. }
            | Self::Sqrt { range_end, .. }
            | Self::Band { range_end, .. }
            | Self::Time { range_end, .. } => *range_end,
            // Colour ramps carry no positional pixel range.
            Self::Colour { .. }
            | Self::Sequential { .. }
            | Self::Diverging { .. }
            | Self::Quantized { .. }
            | Self::LogSequential { .. }
            | Self::Quantile { .. } => 0.0,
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
        match self.clone() {
            Self::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
            } => Self::Linear {
                domain_min,
                domain_max,
                range_start: range_end,
                range_end: range_start,
            },
            Self::Log {
                domain_min,
                domain_max,
                range_start,
                range_end,
            } => Self::Log {
                domain_min,
                domain_max,
                range_start: range_end,
                range_end: range_start,
            },
            Self::Symlog {
                domain_min,
                domain_max,
                range_start,
                range_end,
            } => Self::Symlog {
                domain_min,
                domain_max,
                range_start: range_end,
                range_end: range_start,
            },
            Self::Band {
                categories,
                range_start,
                range_end,
                padding,
            } => Self::Band {
                categories,
                range_start: range_end,
                range_end: range_start,
                padding,
            },
            Self::Time {
                domain_min_us,
                domain_max_us,
                range_start,
                range_end,
            } => Self::Time {
                domain_min_us,
                domain_max_us,
                range_start: range_end,
                range_end: range_start,
            },
            other @ (Self::Colour { .. }
            | Self::Sequential { .. }
            | Self::Diverging { .. }
            | Self::Quantized { .. }
            | Self::LogSequential { .. }
            | Self::Quantile { .. }
            | Self::Sqrt { .. }) => other,
        }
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
            | Self::Band { .. }
            | Self::Time { .. }
            | Self::Sqrt { .. }) => other,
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
    navigated: bool,
    hex_lattice: Option<HexLattice>,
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
    /// Whether a pan or zoom has installed the plot's positional domains: the
    /// frame the reader chose, which a mark re-fitting its aspect fits on its
    /// own rather than widening back to its data. Set by the scene builder
    /// before its second `augment_scales` pass over a navigated plot.
    #[must_use]
    pub fn navigated(&self) -> bool {
        self.navigated
    }

    /// Record that a pan or zoom installed the positional domains
    /// ([`Self::navigated`]).
    pub fn set_navigated(&mut self) {
        self.navigated = true;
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
            navigated: false,
            hex_lattice: None,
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

/// Anchor a freshly-inferred scale set to a launch reference, widen-only
/// (launch-anchored scales). Each rebuild infers `fresh` from the current
/// batches and folds it against the immutable `launch` set so the frame of
/// reference holds still while only the data moves — but a gesture that
/// REWRITES the query (a slider changing a `$param`, not a subset filter) can
/// surface rows outside the launch domain, which a hard pin would clip into
/// invisibility, so the anchor widens rather than pins.
///
/// Per channel:
/// - present in BOTH, continuous (Linear / Time / Sequential / Diverging): the launch
///   domain UNIONed with the fresh domain (`min` of mins, `max` of maxes), on
///   the launch range/stops. A subset batch (`fresh ⊆ launch`) yields exactly
///   `launch`, so an ordinary filter gesture stays pixel-identical to a hard
///   pin; a query-rewrite gesture widens to keep the new rows on-plot.
/// - present in BOTH, categorical (Band / Colour) or a scale-kind mismatch:
///   `launch` wins (category positions and colours never churn under a gesture;
///   a param-introduced new category renders as the existing missing-category
///   behaviour — v1 scope).
/// - only in `launch`: `launch`. Only in `fresh`: `fresh` — the case of a mark
///   whose batch was empty at launch (so it contributed no scales) and arrived
///   later, e.g. a raster whose `colorScheme` Fill ramp would otherwise never
///   appear.
#[must_use]
pub fn anchor_scales(launch: &ScaleSet, fresh: ScaleSet) -> ScaleSet {
    // The launch set's canvas, not the fresh one's: the anchor exists so the
    // frame of reference holds still, and the mode is part of that frame.
    let mut anchored = ScaleSet::in_ink(launch.ink());
    // The projection and its extent belong to the launch frame for the same
    // reason the canvas does: they ARE the frame of reference, and a rebuild
    // that dropped them would leave a map's axes in planar units with nothing
    // saying which projection produced them. `fresh` wins only where launch has
    // nothing, which is the mark-arrived-late case the domains take too.
    if let Some(projection) = launch.projection().or_else(|| fresh.projection()) {
        anchored.set_projection(
            projection,
            launch.geo_extent().or_else(|| fresh.geo_extent()),
        );
    }
    // The lattice is the current batch's, so the fresh set's: a hexgrid over a
    // navigated hexbin draws on the lattice the hexbin is drawn on now.
    if let Some(lattice) = fresh.hex_lattice() {
        anchored.set_hex_lattice(lattice);
    }
    for &ch in Channel::all() {
        let scale = match (launch.get(ch), fresh.get(ch)) {
            (Some(l), Some(f)) => anchor_scale(l, f),
            (Some(l), None) => l.clone(),
            (None, Some(f)) => f.clone(),
            (None, None) => continue,
        };
        anchored.insert(ch, scale);
    }
    anchored
}

/// Fold one channel's `fresh` scale into its `launch` scale per the widen-only
/// rule (see [`anchor_scales`]). Continuous scales widen the launch domain to
/// include fresh; categorical scales and any kind mismatch keep launch.
pub(crate) fn anchor_scale(launch: &Scale, fresh: &Scale) -> Scale {
    match (launch, fresh) {
        (
            Scale::Linear {
                domain_min: lmin,
                domain_max: lmax,
                range_start,
                range_end,
            },
            Scale::Linear {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => Scale::Linear {
            domain_min: lmin.min(*fmin),
            domain_max: lmax.max(*fmax),
            range_start: *range_start,
            range_end: *range_end,
        },
        // A log or symlog axis widens on the same rule and in the same DATA
        // units. Without these two arms the pair falls to the kind-mismatch
        // catch-all, which keeps launch — so a log tile whose rows grew past
        // its launch extent would clip them instead of widening.
        (
            Scale::Log {
                domain_min: lmin,
                domain_max: lmax,
                range_start,
                range_end,
            },
            Scale::Log {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => Scale::Log {
            domain_min: lmin.min(*fmin),
            domain_max: lmax.max(*fmax),
            range_start: *range_start,
            range_end: *range_end,
        },
        (
            Scale::Symlog {
                domain_min: lmin,
                domain_max: lmax,
                range_start,
                range_end,
            },
            Scale::Symlog {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => Scale::Symlog {
            domain_min: lmin.min(*fmin),
            domain_max: lmax.max(*fmax),
            range_start: *range_start,
            range_end: *range_end,
        },
        (
            Scale::Time {
                domain_min_us: lmin,
                domain_max_us: lmax,
                range_start,
                range_end,
            },
            Scale::Time {
                domain_min_us: fmin,
                domain_max_us: fmax,
                ..
            },
        ) => Scale::Time {
            domain_min_us: (*lmin).min(*fmin),
            domain_max_us: (*lmax).max(*fmax),
            range_start: *range_start,
            range_end: *range_end,
        },
        (
            Scale::Sequential {
                domain_min: lmin,
                domain_max: lmax,
                stops,
            },
            Scale::Sequential {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => Scale::Sequential {
            domain_min: lmin.min(*fmin),
            domain_max: lmax.max(*fmax),
            stops: stops.clone(),
        },
        // A diverging ramp keeps the launch pivot and stops and widens about
        // that pivot, so the two ends stay the same distance from it.
        (
            Scale::Diverging {
                domain_min: lmin,
                domain_max: lmax,
                pivot,
                stops,
            },
            Scale::Diverging {
                domain_min: fmin,
                domain_max: fmax,
                ..
            },
        ) => {
            let reach = (pivot - lmin.min(*fmin)).max(lmax.max(*fmax) - pivot);
            Scale::Diverging {
                domain_min: pivot - reach,
                domain_max: pivot + reach,
                pivot: *pivot,
                stops: stops.clone(),
            }
        }
        // Categorical (Band / Colour) or a scale-kind mismatch: launch wins.
        (l, _) => l.clone(),
    }
}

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
        match scale {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            }
            | Scale::Log {
                domain_min,
                domain_max,
                ..
            }
            | Scale::Symlog {
                domain_min,
                domain_max,
                ..
            } => Some(Self::Linear(*domain_min, *domain_max)),
            Scale::Time {
                domain_min_us,
                domain_max_us,
                ..
            } => Some(Self::Time(*domain_min_us, *domain_max_us)),
            Scale::Band { categories, .. } => Some(Self::Band(categories.clone())),
            Scale::Colour { .. }
            | Scale::Sequential { .. }
            | Scale::Diverging { .. }
            | Scale::Quantized { .. }
            | Scale::LogSequential { .. }
            | Scale::Quantile { .. }
            | Scale::Sqrt { .. } => None,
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
            (
                Self::Linear(lo, hi),
                Scale::Linear {
                    range_start,
                    range_end,
                    ..
                },
            ) => Some(Scale::Linear {
                domain_min: *lo,
                domain_max: *hi,
                range_start: *range_start,
                range_end: *range_end,
            }),
            // A log or symlog axis pins the same NUMERIC pair and keeps its
            // own transform: the pin says what the domain IS, not how it maps
            // onto pixels, and re-applying it as a linear scale would move
            // every bar on a pinned log tile.
            (
                Self::Linear(lo, hi),
                Scale::Log {
                    range_start,
                    range_end,
                    ..
                },
            ) if !log_ends_refused(*lo) => Some(Scale::Log {
                domain_min: *lo,
                domain_max: *hi,
                range_start: *range_start,
                range_end: *range_end,
            }),
            (
                Self::Linear(lo, hi),
                Scale::Symlog {
                    range_start,
                    range_end,
                    ..
                },
            ) => Some(Scale::Symlog {
                domain_min: *lo,
                domain_max: *hi,
                range_start: *range_start,
                range_end: *range_end,
            }),
            (
                Self::Time(lo, hi),
                Scale::Time {
                    range_start,
                    range_end,
                    ..
                },
            ) => Some(Scale::Time {
                domain_min_us: *lo,
                domain_max_us: *hi,
                range_start: *range_start,
                range_end: *range_end,
            }),
            (
                Self::Band(categories),
                Scale::Band {
                    range_start,
                    range_end,
                    padding,
                    ..
                },
            ) => Some(Scale::Band {
                categories: categories.clone(),
                range_start: *range_start,
                range_end: *range_end,
                padding: *padding,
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
    /// The x pin is the two numbers the file wrote for it
    /// ([`PinnedDomains::with_written_ends`]), and not a domain held from the
    /// first composition.
    pub x_written: bool,
    /// The y pin is the two numbers the file wrote for it.
    pub y_written: bool,
    /// The colour scale's pin, once captured.
    pub colour: Option<ColourPin>,
}

/// A colour scale's pinned domain: the two ends of a ramp, a diverging scale's
/// or a stepped one's, and a diverging scale's pivot, held from the plot's first
/// draw under `colorDomain: Fixed`, so a value keeps its colour while a filter
/// on another tile moves the rows. A categorical colour has no ends, and is not
/// pinned here. Only the fill is pinned: a number column bound to `stroke`
/// builds no ramp under the stroke channel (every ramp is built under the fill),
/// so there is no stroke scale with ends to hold.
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

/// Re-domain `scales`' fill onto the colour pin, in place. A fill of another
/// kind from the pin, or no pin, is left as inference made it.
pub fn apply_colour_pin(scales: &mut ScaleSet, pins: &PinnedDomains) {
    let Some(pin) = &pins.colour else { return };
    let Some(scale) = scales.get(Channel::Fill) else {
        return;
    };
    if let Some(pinned) = pin.applied_to(scale) {
        scales.insert(Channel::Fill, pinned);
    }
}

impl PinnedDomains {
    /// Whether nothing is pinned — the state of every plot whose spec asks for
    /// no pin. A set holding a colour pin alone is not empty, though
    /// [`apply_pinned_domains`], which reads the positional pins, is a no-op on it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.x.is_none() && self.y.is_none() && self.colour.is_none()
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
    #[must_use]
    pub fn with_written_ends(mut self, readings: &DomainReadings) -> Self {
        for (reading, pin, written) in [
            (&readings.x, &mut self.x, &mut self.x_written),
            (&readings.y, &mut self.y, &mut self.y_written),
        ] {
            if let Some((lo, hi)) = reading.ends() {
                *pin = Some(PinnedDomain::Linear(lo, hi));
                *written = true;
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
        if request.colour && self.colour.is_none() {
            self.colour = scales.get(Channel::Fill).and_then(ColourPin::of);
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
/// `scale` draws: a linear, log or symlog axis, whose domain is a numeric pair.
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
/// draws. Two numbers fix the ends of a linear, log or symlog axis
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

/// `scale` re-domained onto `pin`, which the file `written` as two numbers
/// when it is set. Two numbers written on a band of numbers are its two
/// categories, low first, named as the band names a number; any other pin
/// lands through [`PinnedDomain::applied_to`].
fn pinned_onto(pin: &PinnedDomain, written: bool, scale: &Scale) -> Option<Scale> {
    match (pin, scale) {
        (
            PinnedDomain::Linear(lo, hi),
            Scale::Band {
                range_start,
                range_end,
                padding,
                ..
            },
        ) if written && is_number_band(scale) => Some(Scale::Band {
            categories: vec![lo.to_string(), hi.to_string()],
            range_start: *range_start,
            range_end: *range_end,
            padding: *padding,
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
        let (categories, domain) = match resolve_colour_domain(plot, params) {
            Some(ColourDomain::Categories(names)) => (Some(names), None),
            Some(ColourDomain::Ends(lo, hi)) => (None, Some((lo, hi))),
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

    /// Whether the override carries nothing to apply.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.categories.is_none()
            && self.domain.is_none()
            && self.range.is_none()
            && self.steps.is_none()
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
                let (domain_min, domain_max) = ov.domain.unwrap_or((*domain_min, *domain_max));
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

/// Whether a categorical scale over `categories` folds its overflow into
/// "Other" rather than starting `palette` again: it does when the palette is
/// Harbour, in either mode, and there are more categories than it has hues.
fn folds_into_other(categories: &[String], palette: &[[f32; 4]]) -> bool {
    categories.len() > palette.len()
        && (palette == ChartInk::LIGHT.categorical || palette == ChartInk::DARK.categorical)
}

/// Infer scales from a RecordBatch and ChannelMap.
///
/// For each channel in the map, examines the corresponding Arrow column type:
/// - Float64 / Int64 / Int32 / Int16 / numeric -> LinearScale, or a band of
///   its values in ascending order on a channel the mark draws as bands
///   ([`ChannelMap::wants_band`])
/// - Utf8 / string -> BandScale
/// - Timestamp -> TimeScale
///
/// `x_range` and `y_range` are the pixel ranges for x and y axes respectively.
/// Fold any literal channel values (e.g. `y: 0`) into the scale set so a
/// constant-positioned mark (like a baseline rule) is placed correctly. A
/// literal on a positional axis extends an existing Linear scale's domain to
/// include the value (so an off-range literal stays on-plot), or — when no
/// column gave that axis a scale — synthesises a Linear scale around the value.
/// Non-linear (Band/Time/Colour) scales are left unchanged.
fn extend_scales_with_literals<I: Iterator<Item = (Channel, f64)>>(
    set: &mut ScaleSet,
    literals: I,
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    for (channel, value) in literals {
        let (range_start, range_end) = match channel {
            Channel::X | Channel::X1 | Channel::X2 => x_range,
            Channel::Y | Channel::Y1 | Channel::Y2 => y_range,
            _ => continue, // literals only position on x/y axes
        };
        let new_scale = match set.get(channel) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                ..
            }) => Some(Scale::Linear {
                domain_min: domain_min.min(value),
                domain_max: domain_max.max(value),
                range_start,
                range_end,
            }),
            Some(_) => None, // non-linear axis: can't merge a numeric literal
            None => {
                // No column scale on this axis — synthesise one spanning 0..value
                // (baseline-friendly), guarding against a zero span.
                let (lo, hi) = (value.min(0.0), value.max(0.0));
                let (lo, hi) = if (hi - lo).abs() < f64::EPSILON {
                    (value - 1.0, value + 1.0)
                } else {
                    (lo, hi)
                };
                Some(Scale::Linear {
                    domain_min: lo,
                    domain_max: hi,
                    range_start,
                    range_end,
                })
            }
        };
        if let Some(s) = new_scale {
            set.insert(channel, s);
        }
    }
}

/// Insert or widen a Linear scale on `channel` so its domain spans `[min, max]`
/// over the given pixel `range`.
///
/// Statistical marks build positional scales from emitted data extents rather
/// than an inferable column (e.g. regression's x/y come from `x_min`/`x_max`
/// aggregates — the executed batch has no raw x/y column). When a sibling mark
/// already established a Linear scale on the channel, the domain is unioned so
/// co-rendered marks share one axis; an existing non-Linear (Band/Time/Colour)
/// scale is left untouched.
///
/// **A log or symlog axis widens like a linear one and keeps its transform.**
/// Its domain is in the column's own units — the transform is applied per
/// value at map time — so a data extent means the same thing on it, and the
/// `Some(_) => return` branch below would otherwise silently drop the widening
/// on exactly the axes this is most often called for: a binned rect merges its
/// HIGH bin edges onto the bin channel through here, so a log tile's last bar
/// would have run past the end of its own axis.
pub fn merge_linear_scale(
    set: &mut ScaleSet,
    channel: Channel,
    min: f64,
    max: f64,
    range: (f64, f64),
) {
    let (kind, domain_min, domain_max) = match set.get(channel) {
        Some(Scale::Linear {
            domain_min,
            domain_max,
            ..
        }) => (ScaleType::Linear, domain_min.min(min), domain_max.max(max)),
        Some(Scale::Log {
            domain_min,
            domain_max,
            ..
        }) => (ScaleType::Log, domain_min.min(min), domain_max.max(max)),
        Some(Scale::Symlog {
            domain_min,
            domain_max,
            ..
        }) => (ScaleType::Symlog, domain_min.min(min), domain_max.max(max)),
        // Band / Time / Colour / Sequential: a different KIND of axis, and a
        // numeric extent is not a widening of one.
        Some(_) => return,
        None => (ScaleType::Linear, min, max),
    };
    set.insert(
        channel,
        as_scale_type(
            Scale::Linear {
                domain_min,
                domain_max,
                range_start: range.0,
                range_end: range.1,
            },
            kind,
        ),
    );
}

/// Re-cast a freshly inferred scale into the transform its plot asked for.
///
/// A [`Scale::Linear`] converts; a band, time or colour scale is left exactly
/// as inferred. `xScale: log` on a categorical axis is a name the reference
/// itself ignores there — Embedding Atlas's picker hides on a band scale — and
/// a time axis's ticks are calendar ticks, which a decade tick generator has
/// nothing to say about.
#[must_use]
pub fn as_scale_type(scale: Scale, kind: ScaleType) -> Scale {
    let Scale::Linear {
        domain_min,
        domain_max,
        range_start,
        range_end,
    } = scale
    else {
        return scale;
    };
    match kind {
        ScaleType::Linear => Scale::Linear {
            domain_min,
            domain_max,
            range_start,
            range_end,
        },
        ScaleType::Log => Scale::Log {
            domain_min,
            domain_max,
            range_start,
            range_end,
        },
        ScaleType::Symlog => Scale::Symlog {
            domain_min,
            domain_max,
            range_start,
            range_end,
        },
    }
}

/// [`infer_scales_in`] on the light canvas.
pub fn infer_scales(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    x_range: (f64, f64),
    y_range: (f64, f64),
) -> ScaleSet {
    infer_scales_in(batch, channel_map, x_range, y_range, ChartInk::LIGHT)
}

/// Infer scales from a `RecordBatch` and `ChannelMap`, resolving a colour scale
/// against `ink`'s canvas rather than against a compile-time palette.
pub fn infer_scales_in(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    x_range: (f64, f64),
    y_range: (f64, f64),
    ink: ChartInk,
) -> ScaleSet {
    let mut set = ScaleSet::in_ink(ink);

    for (channel, col_name) in channel_map.iter() {
        if *channel == Channel::R {
            continue;
        }
        let col_idx = match batch.schema().index_of(col_name) {
            Ok(idx) => idx,
            Err(_) => continue,
        };
        let col = batch.column(col_idx);
        let (range_start, range_end) = match channel {
            Channel::X | Channel::X1 | Channel::X2 => x_range,
            Channel::Y | Channel::Y1 | Channel::Y2 => y_range,
            _ => (0.0, 0.0),
        };

        let scale = infer_channel_scale(
            col.as_ref(),
            range_start,
            range_end,
            *channel,
            ink,
            channel_map.wants_band(*channel),
            channel_map.keeps_band_order(*channel),
        );
        if let Some(s) = scale {
            set.insert(
                *channel,
                as_scale_type(s, channel_map.scale_type_for(*channel)),
            );
        }
    }

    if let Some(r_scale) = infer_radius_scale(&[(batch, channel_map)]) {
        set.insert(Channel::R, r_scale);
    }

    extend_scales_with_literals(&mut set, channel_map.literals_iter(), x_range, y_range);
    project_positional_domains(&mut set, &[(batch, channel_map)], x_range, y_range);
    set
}

/// Default radius in pixels assigned to the positive first quartile (`h25`) on
/// an unspecified `r` scale, matching Observable Plot.
const DEFAULT_RADIUS_Q25: f64 = 3.0;

/// Maximum default radius in pixels when neither `rRange` nor a radius limit is
/// written, matching Observable Plot's `inferRadialRange` cap.
const DEFAULT_RADIUS_MAX: f64 = 30.0;

/// Derive Observable Plot's default radial output range for `(d0, d1)` given
/// the positive-only first quartile `h25`: map each domain endpoint through
/// `3 * signed_sqrt(d / h25)` and, if the largest magnitude exceeds 30 px,
/// scale both endpoints down by `30 / max`. Falls back to `(0.0, 3.0)` when no
/// positive sample exists.
fn infer_radial_range(domain: (f64, f64), h25: Option<f64>) -> (f64, f64) {
    let Some(h25) = h25.filter(|v| *v > 0.0) else {
        return (0.0, DEFAULT_RADIUS_Q25);
    };
    let mut r0 = DEFAULT_RADIUS_Q25 * signed_sqrt(domain.0 / h25);
    let mut r1 = DEFAULT_RADIUS_Q25 * signed_sqrt(domain.1 / h25);
    let peak = r0.abs().max(r1.abs());
    if peak > DEFAULT_RADIUS_MAX {
        let scale = DEFAULT_RADIUS_MAX / peak;
        r0 *= scale;
        r1 *= scale;
    }
    (r0, r1)
}

/// Infer the square-root radius scale for `Channel::R` across the layers on a
/// plot, matching Observable Plot's `r` scale:
/// - Domain defaults to `[0, max]` (zero-anchored) unless `rDomain` is set.
/// - Range defaults via `infer_radial_range` (`3 * sqrt(d / h25)` using the
///   0.25 quantile of positive values, scaled down so the peak is at most
///   30 px) unless `rRange` is set.
fn infer_radius_scale(entries: &[(&RecordBatch, &ChannelMap)]) -> Option<Scale> {
    let mut values: Vec<f64> = Vec::new();
    let mut r_domain: Option<(f64, f64)> = None;
    let mut r_range: Option<(f64, f64)> = None;
    let mut has_r_channel = false;

    for (batch, cm) in entries {
        if r_domain.is_none() {
            r_domain = cm.r_domain();
        }
        if r_range.is_none() {
            r_range = cm.r_range();
        }
        let Some(col_name) = cm.get(Channel::R) else {
            continue;
        };
        has_r_channel = true;
        if let Some(col_vals) = crate::mark::column_as_f64(batch, col_name) {
            values.extend(col_vals.into_iter().flatten().filter(|v| v.is_finite()));
        }
    }

    if !has_r_channel {
        return None;
    }

    let mut positives: Vec<f64> = values.iter().copied().filter(|&v| v > 0.0).collect();
    positives.sort_by(f64::total_cmp);
    let h25 = quantile_sorted(&positives, 0.25);

    let (d0, d1) = if let Some(explicit) = r_domain {
        explicit
    } else {
        if values.is_empty() {
            return None;
        }
        values.sort_by(f64::total_cmp);
        let max_val = *values.last().expect("non-empty values");
        if max_val > 0.0 {
            (0.0, max_val)
        } else {
            (values[0], 0.0)
        }
    };

    let anchored_to_data = !(r_domain.is_some() && r_range.is_some());
    let (r0, r1) = r_range.unwrap_or_else(|| infer_radial_range((d0, d1), h25));
    Some(Scale::Sqrt {
        domain_min: d0,
        domain_max: d1,
        range_start: r0,
        range_end: r1,
        anchored_to_data,
    })
}

/// Infer scales from multiple (RecordBatch, ChannelMap) pairs with unioned domains.
///
/// For each channel that appears in any channel map, collects domain values from
/// all batches and produces a single scale spanning the combined range:
/// - Linear: min(all_mins), max(all_maxes)
/// - Band: set union of categories, preserving insertion order, then days in
///   time order and numbers in ascending order ahead of the rest, unless a
///   layer carries a lifted `sort:` on that channel
///   ([`ChannelMap::keeps_band_order`]), in which case its row order comes
///   first ahead of any unsorted layers' values. A number column takes a band
///   when any mark on the plot draws that channel as bands
///   ([`ChannelMap::wants_band`]), and the line beside a bar shares it
///   (`layers_on_one_number_band_merge_in_ascending_order_and_a_line_joins_the_band`).
/// - Colour: set union of categories, then [`order_categories`]
/// - Time: min(all_mins), max(all_maxes)
///
/// The existing `infer_scales()` is unchanged.
pub fn infer_scales_multi(
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
) -> ScaleSet {
    infer_scales_multi_in(entries, x_range, y_range, ChartInk::LIGHT)
}

/// [`infer_scales_multi`] on `ink`'s canvas — a colour scale takes that mode's
/// Harbour slots.
pub fn infer_scales_multi_in(
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
    ink: ChartInk,
) -> ScaleSet {
    // Collect all channels across all entries.
    let mut all_channels: Vec<Channel> = Vec::new();
    for (_, cm) in entries {
        for (ch, _) in cm.iter() {
            if !all_channels.contains(ch) {
                all_channels.push(*ch);
            }
        }
    }

    let mut set = ScaleSet::in_ink(ink);

    for channel in &all_channels {
        if *channel == Channel::R {
            continue;
        }
        let (range_start, range_end) = match channel {
            Channel::X | Channel::X1 | Channel::X2 => x_range,
            Channel::Y | Channel::Y1 | Channel::Y2 => y_range,
            _ => (0.0, 0.0),
        };
        // One mark that draws this channel as bands makes it a band for every
        // layer on the plot, as a bar's band scale is the line's beside it in
        // Plot; the line is then drawn through the band's centres.
        let band = entries.iter().any(|(_, cm)| cm.wants_band(*channel));

        // Collect per-batch scales for this channel and union them.
        let mut scales_for_channel: Vec<Scale> = Vec::new();
        for (batch, cm) in entries {
            if let Some(col_name) = cm.get(*channel) {
                let col_idx = match batch.schema().index_of(col_name) {
                    Ok(idx) => idx,
                    Err(_) => continue,
                };
                let col = batch.column(col_idx);
                if let Some(s) = infer_channel_scale(
                    col.as_ref(),
                    range_start,
                    range_end,
                    *channel,
                    ink,
                    band,
                    cm.keeps_band_order(*channel),
                ) {
                    scales_for_channel.push(s);
                }
            }
        }

        if let Some(mut merged) = union_scales(&scales_for_channel, range_start, range_end) {
            // Layers on one `DATE` axis each bring their own days, and the
            // union appends the unseen ones; layers carrying a lifted `sort:`
            // keep their query row order ahead of any unsorted layers' days
            // (which stay in time order), and any other column's categories
            // follow in the order the union found them.
            if let Scale::Band { categories, .. } = &mut merged {
                let mut ordered_days: Vec<i32> = Vec::new();
                let mut unsorted_days = std::collections::BTreeSet::new();
                for (batch, cm) in entries {
                    let Some(name) = cm.get(*channel) else {
                        continue;
                    };
                    let Ok(idx) = batch.schema().index_of(name) else {
                        continue;
                    };
                    if let Some(arr) = batch
                        .column(idx)
                        .as_any()
                        .downcast_ref::<arrow::array::Date32Array>()
                    {
                        if cm.keeps_band_order(*channel) {
                            ordered_days.extend(arr.iter().flatten());
                        } else {
                            unsorted_days.extend(arr.iter().flatten());
                        }
                    }
                }
                if !ordered_days.is_empty() || !unsorted_days.is_empty() {
                    ordered_days.extend(unsorted_days);
                    let dated = distinct_day_categories(ordered_days);
                    let rest: Vec<String> = categories
                        .iter()
                        .filter(|c| !dated.contains(c))
                        .cloned()
                        .collect();
                    *categories = dated.into_iter().chain(rest).collect();
                }
                // Layers on one band over numbers follow the same rule: layers
                // carrying a lifted `sort:` keep their query row order first,
                // and unsorted layers' numbers follow in ascending value order.
                let mut ordered_numbers: Vec<(f64, String)> = Vec::new();
                let mut unsorted_numbers: Vec<(f64, String)> = Vec::new();
                for (batch, cm) in entries.iter().filter(|_| band) {
                    let Some(name) = cm.get(*channel) else {
                        continue;
                    };
                    let Ok(idx) = batch.schema().index_of(name) else {
                        continue;
                    };
                    let nums = number_categories(batch.column(idx).as_ref());
                    if cm.keeps_band_order(*channel) {
                        ordered_numbers.extend(nums);
                    } else {
                        unsorted_numbers.extend(nums);
                    }
                }
                if !ordered_numbers.is_empty() || !unsorted_numbers.is_empty() {
                    unsorted_numbers.sort_by(|a, b| a.0.total_cmp(&b.0));
                    ordered_numbers.extend(unsorted_numbers);
                    // Every label a number was written with, the ones a
                    // second spelling of an earlier value lost included: none
                    // of them is a category of another kind.
                    let numbered: std::collections::HashSet<String> =
                        ordered_numbers.iter().map(|(_, l)| l.clone()).collect();
                    let ordered = row_order_number_categories(ordered_numbers);
                    let seen: std::collections::HashSet<&String> = numbered.iter().collect();
                    let rest: Vec<String> = categories
                        .iter()
                        .filter(|c| !seen.contains(c))
                        .cloned()
                        .collect();
                    *categories = ordered.into_iter().chain(rest).collect();
                }
            }
            // Every entry is a layer of ONE plot, so they share that plot's
            // attributes; the first channel map that binds this channel is
            // asked, which is the same map the domain came from.
            let kind = entries
                .iter()
                .find(|(_, cm)| cm.get(*channel).is_some())
                .map_or(ScaleType::Linear, |(_, cm)| cm.scale_type_for(*channel));
            set.insert(*channel, as_scale_type(merged, kind));
        }
    }

    if let Some(r_scale) = infer_radius_scale(entries) {
        set.insert(Channel::R, r_scale);
    }

    for (_, cm) in entries {
        extend_scales_with_literals(&mut set, cm.literals_iter(), x_range, y_range);
    }
    widen_by_mapped_geometry(&mut set, entries, x_range, y_range);
    project_positional_domains(&mut set, entries, x_range, y_range);
    set
}

/// Widen a cartesian plot's x and y by the extent, in degrees, of each `geo`
/// layer drawn in its scales ([`ChannelMap::draws_in_plot_scales`]) whose fill
/// reads data ([`ChannelMap::fill_reads_data`]), as the column pass above widens them by each
/// layer's rows. Such a layer is the map's subject; one with a constant fill or
/// none is the land behind the data and widens nothing.
///
/// Here rather than in the layer's `augment_scales` because this is where a
/// layer's rows reach the domain: before a pan or zoom is installed, and before
/// a `Domain: Fixed` pin is captured. An axis the plot writes `Fixed` for is
/// left to the other layers.
fn widen_by_mapped_geometry(
    set: &mut ScaleSet,
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    for (batch, cm) in entries {
        if !cm.draws_in_plot_scales() || !cm.fill_reads_data() {
            continue;
        }
        let Some((lon0, lon1, lat0, lat1)) =
            crate::mark::geo_projected_bbox(batch, crate::mark::Projection::Equirectangular)
        else {
            continue;
        };
        let fixed = cm.fixed_domains();
        if !fixed.x {
            merge_linear_scale(set, Channel::X, lon0, lon1, x_range);
        }
        if !fixed.y {
            merge_linear_scale(set, Channel::Y, lat0, lat1, y_range);
        }
    }
}

/// Replace the X/Y linear domains with the PROJECTED extent of the coordinates,
/// when the marks carry a map projection.
///
/// The column pass above reads `x`/`y` as plain numbers and leaves domains in
/// degrees of longitude and latitude. A projected mark does not draw at those
/// numbers — it draws at `Projection::project` of them — so its axes have to be
/// in the projection's planar units or the points land off the scale entirely.
/// Under Mercator a latitude of 64° is a `v` of 1.47, and a domain that spans
/// both is a plot with its marks crowded into one corner.
///
/// The domains are **replaced** rather than unioned with the degree-unit ones
/// for exactly that reason, and the union across `entries` happens here instead:
/// a point map's ghost and subset layers are two entries, and the extent that
/// has to reach the axes is the wider of the two, or the ghost is drawn outside
/// its own frame.
///
/// A mark the plot's projection leaves undrawable contributes no coordinates
/// here and is not drawn either (`crate::scene::render_entry`, held by
/// `a_mark_that_cannot_project_contributes_no_geometry`), so its degrees do not
/// widen an axis in planar units.
///
/// The plot's projection and the geographic extent of everything projected are
/// recorded on the set as they are computed — the graticule and the brush both
/// need them, and re-deriving either from one mark's batch is what made a
/// brushed point map draw a second graticule over its selection.
fn project_positional_domains(
    set: &mut ScaleSet,
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    // From a mark that DRAWS through it, not from the plot naming one — held by
    // `the_scales_carry_a_projection_only_when_something_drew_through_it`. The
    // two differ for a plot whose positional marks cannot project: the plot
    // names a projection, no mark applied it, so the domains below stay in the
    // degrees column inference produced, and a scale set describing those as
    // planar units would have `axis_interval` unproject a raw degree.
    //
    // A `geo` layer drawn in a cartesian plot's scales is not such a mark: its
    // plate carrée is the identity in degrees, and the plot it sits on names no
    // projection, so its axes stay axes.
    let Some(projection) = entries
        .iter()
        .filter(|(_, cm)| !cm.draws_in_plot_scales())
        .find_map(|(_, cm)| cm.projection())
    else {
        return;
    };
    let (mut umin, mut umax) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut vmin, mut vmax) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut lon0, mut lon1) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut lat0, mut lat1) = (f64::INFINITY, f64::NEG_INFINITY);
    for (batch, cm) in entries {
        let Some(projection) = cm.projection() else {
            continue;
        };
        let (Some(lon_col), Some(lat_col)) = (cm.get(Channel::X), cm.get(Channel::Y)) else {
            continue;
        };
        let (Some(lons), Some(lats)) = (
            crate::mark::column_as_f64(batch, lon_col),
            crate::mark::column_as_f64(batch, lat_col),
        ) else {
            continue;
        };
        for (lon, lat) in lons.iter().zip(lats.iter()) {
            let (Some(lon), Some(lat)) = (lon, lat) else {
                continue;
            };
            let Some((u, v)) = projection.project(*lon, *lat) else {
                continue;
            };
            umin = umin.min(u);
            umax = umax.max(u);
            vmin = vmin.min(v);
            vmax = vmax.max(v);
            lon0 = lon0.min(*lon);
            lon1 = lon1.max(*lon);
            lat0 = lat0.min(*lat);
            lat1 = lat1.max(*lat);
        }
    }
    let extent = (lon0.is_finite() && lat0.is_finite())
        .then(|| crate::mark::GeoExtent::new(lon0, lon1, lat0, lat1));
    set.set_projection(projection, extent);
    if !(umin.is_finite() && umax.is_finite() && vmin.is_finite() && vmax.is_finite()) {
        return;
    }
    set.insert(
        Channel::X,
        Scale::Linear {
            domain_min: umin,
            domain_max: umax,
            range_start: x_range.0,
            range_end: x_range.1,
        },
    );
    set.insert(
        Channel::Y,
        Scale::Linear {
            domain_min: vmin,
            domain_max: vmax,
            range_start: y_range.0,
            range_end: y_range.1,
        },
    );
}

/// Union a list of scales of the same type into a single scale.
fn union_scales(scales: &[Scale], range_start: f64, range_end: f64) -> Option<Scale> {
    if scales.is_empty() {
        return None;
    }

    match &scales[0] {
        Scale::Linear { .. } => {
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for s in scales {
                if let Scale::Linear {
                    domain_min,
                    domain_max,
                    ..
                } = s
                {
                    if *domain_min < min {
                        min = *domain_min;
                    }
                    if *domain_max > max {
                        max = *domain_max;
                    }
                }
            }
            if min.is_infinite() {
                None
            } else {
                Some(Scale::Linear {
                    domain_min: min,
                    domain_max: max,
                    range_start,
                    range_end,
                })
            }
        }
        // A non-linear positional scale unions its DATA domain exactly as a
        // linear one does — the transform is applied per value at map time,
        // so the widest pair is still the widest pair — and keeps its own
        // kind, which a fall-through to the linear arm would lose.
        first @ (Scale::Log { .. } | Scale::Symlog { .. }) => {
            let log = matches!(first, Scale::Log { .. });
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for s in scales {
                let (Scale::Log {
                    domain_min,
                    domain_max,
                    ..
                }
                | Scale::Symlog {
                    domain_min,
                    domain_max,
                    ..
                }) = s
                else {
                    continue;
                };
                if *domain_min < min {
                    min = *domain_min;
                }
                if *domain_max > max {
                    max = *domain_max;
                }
            }
            if min.is_infinite() {
                None
            } else if log {
                Some(Scale::Log {
                    domain_min: min,
                    domain_max: max,
                    range_start,
                    range_end,
                })
            } else {
                Some(Scale::Symlog {
                    domain_min: min,
                    domain_max: max,
                    range_start,
                    range_end,
                })
            }
        }
        Scale::Band { padding, .. } => {
            let padding = *padding;
            let mut categories: Vec<String> = Vec::new();
            for s in scales {
                if let Scale::Band {
                    categories: cats, ..
                } = s
                {
                    for cat in cats {
                        if !categories.contains(cat) {
                            categories.push(cat.clone());
                        }
                    }
                }
            }
            Some(Scale::Band {
                categories,
                range_start,
                range_end,
                padding,
            })
        }
        Scale::Colour { palette, .. } => {
            let palette = palette.clone();
            let mut categories: Vec<String> = Vec::new();
            for s in scales {
                if let Scale::Colour {
                    categories: cats, ..
                } = s
                {
                    for cat in cats {
                        if !categories.contains(cat) {
                            categories.push(cat.clone());
                        }
                    }
                }
            }
            // The union of two ordered lists is not ordered, so the rule is
            // re-applied to the merged set rather than inherited from the parts.
            order_categories(&mut categories);
            Some(Scale::Colour {
                categories,
                palette,
            })
        }
        Scale::Time { .. } => {
            let mut min = i64::MAX;
            let mut max = i64::MIN;
            for s in scales {
                if let Scale::Time {
                    domain_min_us,
                    domain_max_us,
                    ..
                } = s
                {
                    if *domain_min_us < min {
                        min = *domain_min_us;
                    }
                    if *domain_max_us > max {
                        max = *domain_max_us;
                    }
                }
            }
            if min == i64::MAX {
                None
            } else {
                Some(Scale::Time {
                    domain_min_us: min,
                    domain_max_us: max,
                    range_start,
                    range_end,
                })
            }
        }
        Scale::Sequential { stops, .. } => {
            // Union the ramp extents by min-of-mins / max-of-maxes, keeping the
            // first scale's stops (co-rendered rasters share one scheme).
            let stops = stops.clone();
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for s in scales {
                if let Scale::Sequential {
                    domain_min,
                    domain_max,
                    ..
                } = s
                {
                    if *domain_min < min {
                        min = *domain_min;
                    }
                    if *domain_max > max {
                        max = *domain_max;
                    }
                }
            }
            if min.is_infinite() {
                None
            } else {
                Some(Scale::Sequential {
                    domain_min: min,
                    domain_max: max,
                    stops,
                })
            }
        }
        // The first ramp's pivot and stops, widened about that pivot by the rest.
        Scale::Diverging { .. } => Some(
            scales[1..]
                .iter()
                .fold(scales[0].clone(), |acc, s| anchor_scale(&acc, s)),
        ),
        // A stepped scale is cut from the ramp the marks built, after their scales
        // are united ([`apply_colour_override`]), so the list does not hold one;
        // were one there, the first stands. A log or quantile ramp is built by
        // the marks themselves ([`Scale::log_widened_over`],
        // [`Scale::quantile_over`]), so the list does not hold one either.
        Scale::Quantized { .. }
        | Scale::Quantile { .. }
        | Scale::LogSequential { .. }
        | Scale::Sqrt { .. } => Some(scales[0].clone()),
    }
}

/// The kind of a positional axis, classified from its bound columns' Arrow
/// types WITHOUT building scales — a datatype peek mirroring the private
/// `infer_column_scale`'s arms. Used to decide the default axis inset
/// (axis-inset round) before ranges are fed to scale inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisClass {
    /// A linear or time scale (numeric / timestamp column). Gets the default
    /// inset on non-zero-baseline ends.
    Continuous,
    /// A band scale (`Utf8` column). Gets no default inset (band `padding`
    /// already owns categorical edge spacing); explicit insets still apply.
    Band,
}

/// Classify a positional axis (the `X`/`X1`/`X2` or `Y`/`Y1`/`Y2` family) as
/// continuous or band by peeking the bound columns' Arrow `DataType` across all
/// mark entries — no value scan, no scale built. `Continuous` wins over `Band`
/// if any mark binds a numeric/time column to the axis (a mixed axis is
/// continuous). Returns `None` when no mark binds a column to the axis: an
/// augment-only axis (regression/1-D density perpendicular) or an absent one —
/// no default inset is applied there (conservative: never floats a baseline we
/// can't see).
pub fn positional_axis_class(
    entries: &[(&RecordBatch, &ChannelMap)],
    axis: Channel,
) -> Option<AxisClass> {
    let family: &[Channel] = match axis {
        Channel::X => &[Channel::X, Channel::X1, Channel::X2],
        Channel::Y => &[Channel::Y, Channel::Y1, Channel::Y2],
        _ => return None,
    };
    let mut saw_continuous = false;
    let mut saw_band = false;
    // A date or number column on an axis a bar or a cell bands is a band, as
    // `infer_scales_multi_in` draws it; otherwise a date runs continuous on a
    // time scale, as a timestamp does.
    let wants_band = entries.iter().any(|(_, cm)| cm.wants_band(axis));
    for (batch, cm) in entries {
        for ch in family {
            let Some(col_name) = cm.get(*ch) else {
                continue;
            };
            let Ok(idx) = batch.schema().index_of(col_name) else {
                continue;
            };
            match batch.column(idx).data_type() {
                DataType::Utf8 | DataType::Boolean => saw_band = true,
                DataType::Date32 if wants_band && *ch == axis => saw_band = true,
                DataType::Float64
                | DataType::Float32
                | DataType::Decimal128(..)
                | DataType::Int64
                | DataType::Int32
                | DataType::Int16
                | DataType::Int8
                | DataType::UInt64
                | DataType::UInt32
                | DataType::UInt16
                | DataType::UInt8
                    if wants_band && *ch == axis =>
                {
                    saw_band = true;
                }
                DataType::Float64
                | DataType::Decimal128(..)
                | DataType::Int64
                | DataType::Int32
                | DataType::Int16
                | DataType::Date32
                | DataType::Timestamp(TimeUnit::Microsecond, _) => saw_continuous = true,
                _ => {}
            }
        }
    }
    if saw_continuous {
        Some(AxisClass::Continuous)
    } else if saw_band {
        Some(AxisClass::Band)
    } else {
        None
    }
}

/// `10^n` for the scales 0 to 38 a `DECIMAL` can carry, each written as a
/// literal so it is the correctly rounded double rather than a product of
/// roundings.
const POW10: [f64; 39] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22, 1e23, 1e24, 1e25, 1e26, 1e27, 1e28, 1e29, 1e30, 1e31, 1e32,
    1e33, 1e34, 1e35, 1e36, 1e37, 1e38,
];

/// One `DECIMAL` cell — its unscaled integer and its scale — as the `DOUBLE`
/// DuckDB casts it to.
///
/// DuckDB's own cast, which is what the engine's facts query measures a
/// column through: an unscaled value a double holds exactly is divided by
/// `10^scale` once; a wider one converts its integer and fractional parts
/// apart, so the quotient is not rounded twice.
pub(crate) fn decimal128_as_f64(unscaled: i128, scale: i8) -> f64 {
    let pow = POW10[usize::from(scale.unsigned_abs()).min(POW10.len() - 1)];
    if scale <= 0 {
        return unscaled as f64 * pow;
    }
    const EXACT: i128 = 1 << 53;
    if (-EXACT..=EXACT).contains(&unscaled) {
        return unscaled as f64 / pow;
    }
    let whole = 10i128.pow(u32::from(scale.unsigned_abs()).min(38));
    (unscaled / whole) as f64 + (unscaled % whole) as f64 / pow
}

/// A `Decimal128` column's values as `f64`, null for null — the arm
/// `infer_column_scale` and both `column_as_f64` readers share.
///
/// DuckDB hands a `DECIMAL(p, s)` column over as Arrow `Decimal128`, and a SQL
/// step makes one whenever it multiplies by a literal (`x * 10.0`). A reader
/// without this arm skips the column, and the plot draws nothing for a column
/// the engine has already measured.
pub(crate) fn decimal_column_as_f64(col: &dyn Array) -> Option<Vec<Option<f64>>> {
    let arr = col.as_any().downcast_ref::<Decimal128Array>()?;
    let scale = arr.scale();
    Some(
        (0..arr.len())
            .map(|i| (!arr.is_null(i)).then(|| decimal128_as_f64(arr.value(i), scale)))
            .collect(),
    )
}

/// A `DECIMAL(18, 2)` column `d` beside its `DOUBLE` twin `f`, row for row:
/// a fraction, a negative, a null, a three-digit whole and a half. Each f64
/// reader's `Decimal128` arm is pinned by reading `d` and `f` and requiring
/// the same answer from both.
#[cfg(test)]
pub(crate) fn decimal_twin_batch() -> RecordBatch {
    use arrow::datatypes::{Field, Schema};
    use std::sync::Arc;
    let unscaled = [Some(1234_i128), Some(-50), None, Some(99_999), Some(250)];
    let double = [Some(12.34), Some(-0.5), None, Some(999.99), Some(2.5)];
    let schema = Arc::new(Schema::new(vec![
        Field::new("d", DataType::Decimal128(18, 2), true),
        Field::new("f", DataType::Float64, true),
    ]));
    RecordBatch::try_new(
        schema,
        vec![
            Arc::new(
                Decimal128Array::from(unscaled.to_vec())
                    .with_precision_and_scale(18, 2)
                    .unwrap(),
            ),
            Arc::new(Float64Array::from(double.to_vec())),
        ],
    )
    .unwrap()
}

/// [`infer_column_scale`], or, when `band` is set and the column holds dates
/// or numbers, a band over its distinct values: in ascending order unless
/// `keep_band_order` is set (a lifted `sort:`), which keeps the column's
/// first-seen row order.
///
/// `band` is [`ChannelMap::wants_band`]: a bar's band axis or a cell's axes,
/// where Observable Plot takes a date or number column's values as ordinal
/// categories rather than as positions on a continuous axis. An unsorted date
/// band is sorted by day number and named by its ISO spelling; each number
/// category is named as `crate::mark::column_as_labels` writes the number, so
/// `3` and not `3.0`, and the marks look their rows up by the same spelling. A
/// timestamp keeps its time scale.
fn infer_channel_scale(
    col: &dyn Array,
    range_start: f64,
    range_end: f64,
    channel: Channel,
    ink: ChartInk,
    band: bool,
    keep_band_order: bool,
) -> Option<Scale> {
    if band && !matches!(col.data_type(), DataType::Timestamp(..)) {
        if let DataType::Date32 = col.data_type() {
            let arr = col.as_any().downcast_ref::<arrow::array::Date32Array>()?;
            // Unsorted date bands sort by day number rather than by spelling:
            // an ISO string sorts in time order only for years 0000 to 9999.
            let categories = if keep_band_order {
                distinct_day_categories(arr.iter().flatten().collect())
            } else {
                sorted_day_categories(arr.iter().flatten().collect())
            };
            return Some(Scale::Band {
                categories,
                range_start,
                range_end,
                padding: 0.1,
            });
        }
        let numbers = number_categories(col);
        if !numbers.is_empty() {
            let categories = if keep_band_order {
                row_order_number_categories(numbers)
            } else {
                sorted_number_categories(numbers)
            };
            return Some(Scale::Band {
                categories,
                range_start,
                range_end,
                padding: 0.1,
            });
        }
    }
    infer_column_scale(col, range_start, range_end, channel, ink)
}

/// Each finite number in `col` with its label, or nothing for a column that
/// holds no numbers (strings, days, timestamps).
fn number_categories(col: &dyn Array) -> Vec<(f64, String)> {
    if matches!(col.data_type(), DataType::Timestamp(..) | DataType::Date32) {
        return Vec::new();
    }
    let (Some(values), Some(labels)) = (
        crate::mark::array_as_f64(col),
        crate::mark::number_labels(col),
    ) else {
        return Vec::new();
    };
    values
        .into_iter()
        .zip(labels)
        .filter_map(|(v, l)| Some((v.filter(|v| v.is_finite())?, l?)))
        .collect()
}

/// The labels of `numbers` in first-seen row order, one per distinct numeric
/// value: where two labels name one value (an `INTEGER` 3 and a `DECIMAL` 3.0,
/// `-0.0` and `0.0`), the first met names its band, and the marks find that
/// band by value (`crate::mark` reads a number band through
/// `band_categories_by_value`), so two layers land in the one slot.
fn row_order_number_categories(numbers: Vec<(f64, String)>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out: Vec<String> = Vec::new();
    for (value, label) in numbers {
        let key = if value == 0.0 {
            0.0_f64.to_bits()
        } else {
            value.to_bits()
        };
        if seen.insert(key) {
            out.push(label);
        }
    }
    out
}

/// The labels of `numbers` in ascending order of value, one per value: where
/// two labels name one value (an `INTEGER` 3 and a `DECIMAL` 3.0, a `3.50` and
/// a `3.5`), the first met names its band, and the marks find that band by the
/// value (`crate::mark` reads a number band through
/// `band_categories_by_value`), so two layers land in the one slot
/// (`layers_at_two_number_types_share_one_band_per_value`).
fn sorted_number_categories(mut numbers: Vec<(f64, String)>) -> Vec<String> {
    numbers.sort_by(|a, b| a.0.total_cmp(&b.0));
    row_order_number_categories(numbers)
}

fn infer_column_scale(
    col: &dyn Array,
    range_start: f64,
    range_end: f64,
    channel: Channel,
    ink: ChartInk,
) -> Option<Scale> {
    match col.data_type() {
        DataType::Float64 => {
            let arr = col.as_any().downcast_ref::<Float64Array>()?;
            let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min.is_infinite() {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min,
                domain_max: max,
                range_start,
                range_end,
            })
        }
        // Read as the `DOUBLE` it casts to, so the domain is the one the
        // engine's facts query measured the column at.
        DataType::Decimal128(..) => {
            let vals = decimal_column_as_f64(col)?;
            let (min, max) = vals
                .iter()
                .flatten()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
                    (lo.min(v), hi.max(v))
                });
            if min.is_infinite() {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min,
                domain_max: max,
                range_start,
                range_end,
            })
        }
        DataType::Int64 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Int64Array>()?;
            let (mut min, mut max) = (i64::MAX, i64::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i64::MAX {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min as f64,
                domain_max: max as f64,
                range_start,
                range_end,
            })
        }
        DataType::Int32 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Int32Array>()?;
            let (mut min, mut max) = (i32::MAX, i32::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i32::MAX {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min as f64,
                domain_max: max as f64,
                range_start,
                range_end,
            })
        }
        DataType::Int16 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Int16Array>()?;
            let (mut min, mut max) = (i16::MAX, i16::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i16::MAX {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min as f64,
                domain_max: max as f64,
                range_start,
                range_end,
            })
        }
        // A `DATE` column draws on a continuous time scale under dot, line,
        // area and other non-banding marks, as a `TIMESTAMP` does and as Mosaic
        // and Plot draw it: each day sits at its UTC midnight in microseconds
        // so irregular dates keep their real intervals. Bars and cells keep a
        // band of days through [`infer_channel_scale`].
        DataType::Date32 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Date32Array>()?;
            let (mut min, mut max) = (i64::MAX, i64::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let Some(v) = date32_to_micros(arr.value(i)) else {
                        continue;
                    };
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i64::MAX {
                return None;
            }
            Some(Scale::Time {
                domain_min_us: min,
                domain_max_us: max,
                range_start,
                range_end,
            })
        }
        DataType::Utf8 => {
            let arr = col.as_any().downcast_ref::<StringArray>().unwrap();
            let mut categories = Vec::new();
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i).to_string();
                    if !categories.contains(&v) {
                        categories.push(v);
                    }
                }
            }
            if matches!(channel, Channel::Fill | Channel::Stroke) {
                order_categories(&mut categories);
                Some(Scale::Colour {
                    palette: ink.categorical.to_vec(),
                    categories,
                })
            } else {
                Some(Scale::Band {
                    categories,
                    range_start,
                    range_end,
                    padding: 0.1,
                })
            }
        }
        // A boolean is two categories, `true` and `false`. On a colour channel
        // a line or a mark split by it wears one ink per value. On a
        // positional channel it is a band of the two, in the order the rows
        // give them, as a text column's is, so a bar over a true/false column
        // has a band to stand on.
        DataType::Boolean => {
            let arr = col.as_any().downcast_ref::<arrow::array::BooleanArray>()?;
            let mut categories: Vec<String> = Vec::new();
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i).to_string();
                    if !categories.contains(&v) {
                        categories.push(v);
                    }
                }
            }
            if matches!(channel, Channel::Fill | Channel::Stroke) {
                order_categories(&mut categories);
                Some(Scale::Colour {
                    palette: ink.categorical.to_vec(),
                    categories,
                })
            } else {
                Some(Scale::Band {
                    categories,
                    range_start,
                    range_end,
                    padding: 0.1,
                })
            }
        }
        DataType::Timestamp(TimeUnit::Microsecond, _) => {
            let arr = col.as_any().downcast_ref::<TimestampMicrosecondArray>()?;
            let (mut min, mut max) = (i64::MAX, i64::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i64::MAX {
                return None;
            }
            Some(Scale::Time {
                domain_min_us: min,
                domain_max_us: max,
                range_start,
                range_end,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{Float64Array, StringArray, TimestampMicrosecondArray};
    use arrow::datatypes::{Field, Schema};
    use arrow::record_batch::RecordBatch;
    use std::sync::Arc;

    fn make_numeric_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap()
    }

    fn make_categorical_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b", "c"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap()
    }

    fn make_time_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new(
                "ts",
                DataType::Timestamp(TimeUnit::Microsecond, None),
                false,
            ),
            Field::new("value", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(TimestampMicrosecondArray::from(vec![
                    1_000_000, 2_000_000, 3_000_000, 4_000_000,
                ])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 15.0, 25.0])),
            ],
        )
        .unwrap()
    }

    /// A true/false column on a positional channel is a band of its two
    /// values, in the order the rows give them, and its axis is classed a band.
    #[test]
    fn a_boolean_column_bands_on_a_positional_channel() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("survived", DataType::Boolean, true),
            Field::new("count", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow::array::BooleanArray::from(vec![
                    Some(false),
                    Some(true),
                    None,
                ])),
                Arc::new(Float64Array::from(vec![549.0, 342.0, 1.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "count".to_string());
        cm.insert(Channel::Y, "survived".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));
        match scales.get(Channel::Y) {
            Some(Scale::Band { categories, .. }) => {
                assert_eq!(categories, &["false".to_string(), "true".to_string()]);
            }
            other => panic!("a boolean y should band, and got {other:?}"),
        }
        assert_eq!(
            positional_axis_class(&[(&batch, &cm)], Channel::Y),
            Some(AxisClass::Band)
        );
    }

    #[test]
    fn infer_linear_scales() {
        let batch = make_numeric_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));

        let x = scales.get(Channel::X).expect("x scale should exist");
        match x {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => {
                assert!((domain_min - 1.0).abs() < f64::EPSILON);
                assert!((domain_max - 3.0).abs() < f64::EPSILON);
            }
            other => panic!("expected Linear scale for x, got: {other:?}"),
        }

        let y = scales.get(Channel::Y).expect("y scale should exist");
        match y {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => {
                assert!((domain_min - 10.0).abs() < f64::EPSILON);
                assert!((domain_max - 30.0).abs() < f64::EPSILON);
            }
            other => panic!("expected Linear scale for y, got: {other:?}"),
        }
    }

    #[test]
    fn infer_band_scale() {
        let batch = make_categorical_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "category".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));

        let x = scales.get(Channel::X).expect("x scale should exist");
        match x {
            Scale::Band { categories, .. } => {
                assert_eq!(categories, &["a", "b", "c"]);
            }
            other => panic!("expected Band scale for x, got: {other:?}"),
        }
    }

    #[test]
    fn infer_time_scale() {
        let batch = make_time_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "ts".to_string());
        cm.insert(Channel::Y, "value".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));

        let x = scales.get(Channel::X).expect("x scale should exist");
        match x {
            Scale::Time {
                domain_min_us,
                domain_max_us,
                ..
            } => {
                assert_eq!(*domain_min_us, 1_000_000);
                assert_eq!(*domain_max_us, 4_000_000);
            }
            other => panic!("expected Time scale for x, got: {other:?}"),
        }
    }

    fn date_batch(days: Vec<i32>) -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("d", DataType::Date32, false),
            Field::new("v", DataType::Float64, false),
        ]));
        let n = days.len();
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow::array::Date32Array::from(days)),
                Arc::new(Float64Array::from(vec![1.0; n])),
            ],
        )
        .unwrap()
    }

    #[test]
    fn two_layers_on_one_date_axis_merge_in_time_order() {
        // Overlapping, offset ranges on a banded date axis (bar/cell):
        // appending the unseen days would give 19031, 19060, 19000, 19090.
        let a = date_batch(vec![19060, 19031]);
        let b = date_batch(vec![19090, 19000, 19031]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "d".to_string());
        cm.insert(Channel::Y, "v".to_string());
        cm.set_wants_band(Channel::X);
        let scales = infer_scales_multi(&[(&a, &cm), (&b, &cm)], (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("a banded DATE axis is a band");
        };
        assert_eq!(
            categories,
            &["2022-01-08", "2022-02-08", "2022-03-09", "2022-04-08"]
        );
    }

    #[test]
    fn a_date_column_without_wants_band_infers_a_time_scale_and_unions_across_layers() {
        let a = date_batch(vec![19060, 19031]);
        let b = date_batch(vec![19090, 19000]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "d".to_string());
        cm.insert(Channel::Y, "v".to_string());

        let single = infer_scales(&a, &cm, (0.0, 100.0), (0.0, 100.0));
        assert!(
            matches!(
                single.get(Channel::X),
                Some(Scale::Time {
                    domain_min_us,
                    domain_max_us,
                    ..
                }) if *domain_min_us == date32_to_micros(19031).unwrap()
                    && *domain_max_us == date32_to_micros(19060).unwrap()
            ),
            "got {:?}",
            single.get(Channel::X)
        );
        assert_eq!(
            positional_axis_class(&[(&a, &cm)], Channel::X),
            Some(AxisClass::Continuous)
        );

        let multi = infer_scales_multi(&[(&a, &cm), (&b, &cm)], (0.0, 100.0), (0.0, 100.0));
        assert!(
            matches!(
                multi.get(Channel::X),
                Some(Scale::Time {
                    domain_min_us,
                    domain_max_us,
                    ..
                }) if *domain_min_us == date32_to_micros(19000).unwrap()
                    && *domain_max_us == date32_to_micros(19090).unwrap()
            ),
            "got {:?}",
            multi.get(Channel::X)
        );

        // Beside a banding mark (bar/cell), the shared axis stays a band in time order.
        let mut bar_cm = cm.clone();
        bar_cm.set_wants_band(Channel::X);
        assert_eq!(
            positional_axis_class(&[(&a, &bar_cm), (&b, &cm)], Channel::X),
            Some(AxisClass::Band)
        );
        let shared = infer_scales_multi(&[(&a, &bar_cm), (&b, &cm)], (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = shared.get(Channel::X) else {
            panic!("a bar beside a line keeps x a band");
        };
        assert_eq!(
            categories,
            &["2022-01-08", "2022-02-08", "2022-03-09", "2022-04-08"]
        );
    }

    fn month_batch(months: Vec<i32>) -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("m", DataType::Int32, false),
            Field::new("v", DataType::Float64, false),
        ]));
        let n = months.len();
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow::array::Int32Array::from(months)),
                Arc::new(Float64Array::from(vec![1.0; n])),
            ],
        )
        .unwrap()
    }

    fn banded_x() -> ChannelMap {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "m".to_string());
        cm.insert(Channel::Y, "v".to_string());
        cm.set_wants_band(Channel::X);
        cm
    }

    #[test]
    fn a_number_column_a_bar_bands_is_a_band_in_ascending_order() {
        let batch = month_batch(vec![7, 1, 12, 3, 10, 5, 2, 11, 4, 9, 6, 8, 3]);
        let scales = infer_scales(&batch, &banded_x(), (0.0, 120.0), (100.0, 0.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!(
                "a bar's x over months is a band: {:?}",
                scales.get(Channel::X)
            );
        };
        let wanted: Vec<String> = (1..=12).map(|m| m.to_string()).collect();
        assert_eq!(categories, &wanted);
        assert!(
            matches!(scales.get(Channel::Y), Some(Scale::Linear { .. })),
            "the value axis stays continuous"
        );
    }

    #[test]
    fn a_number_column_no_mark_bands_stays_linear() {
        let batch = month_batch(vec![3, 1, 2]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "m".to_string());
        cm.insert(Channel::Y, "v".to_string());
        let scales = infer_scales(&batch, &cm, (0.0, 120.0), (100.0, 0.0));
        assert!(matches!(scales.get(Channel::X), Some(Scale::Linear { .. })));
    }

    #[test]
    fn a_band_over_fractions_names_each_as_it_reads_and_orders_by_value() {
        let schema = Arc::new(Schema::new(vec![Field::new("m", DataType::Float64, false)]));
        let batch = RecordBatch::try_new(
            schema,
            vec![Arc::new(Float64Array::from(vec![10.0, 2.5, -1.0, 2.0]))],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "m".to_string());
        cm.set_wants_band(Channel::X);
        let scales = infer_scales(&batch, &cm, (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("a band");
        };
        assert_eq!(categories, &["-1", "2", "2.5", "10"]);
    }

    #[test]
    fn layers_on_one_number_band_merge_in_ascending_order_and_a_line_joins_the_band() {
        // The bar brings 5, 1 and 9; the line beside it 3 and 7. Appending the
        // line's unseen values would give 1, 5, 9, 3, 7.
        let bars = month_batch(vec![5, 1, 9]);
        let line = month_batch(vec![7, 3]);
        let mut line_cm = ChannelMap::new();
        line_cm.insert(Channel::X, "m".to_string());
        line_cm.insert(Channel::Y, "v".to_string());
        let scales = infer_scales_multi(
            &[(&bars, &banded_x()), (&line, &line_cm)],
            (0.0, 100.0),
            (100.0, 0.0),
        );
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("one mark bands x, so x is a band for both");
        };
        assert_eq!(categories, &["1", "3", "5", "7", "9"]);
        // Whichever layer comes first.
        let scales = infer_scales_multi(
            &[(&line, &line_cm), (&bars, &banded_x())],
            (0.0, 100.0),
            (100.0, 0.0),
        );
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("the band does not depend on layer order");
        };
        assert_eq!(categories, &["1", "3", "5", "7", "9"]);
    }

    #[test]
    fn a_date_band_sorts_by_day_not_by_spelling() {
        // Two orders text gets wrong. Year 10000 spells "+10000-01-01", and
        // `+` sorts before every digit and `-`, so by text it would come
        // first. Of two years before year 0, the earlier has the larger
        // number after its `-` ("-0069" against "-0056"), so by text it would
        // come second.
        let a = date_batch(vec![2_932_897, -740_000, 19_000, -745_000, -719_000]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "d".to_string());
        cm.set_wants_band(Channel::X);
        let scales = infer_scales(&a, &cm, (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("a banded DATE axis is a band");
        };
        assert_eq!(categories.len(), 5);
        assert!(
            categories[0].starts_with('-') && categories[1].starts_with('-'),
            "{categories:?}"
        );
        assert!(
            categories[0] > categories[1],
            "the earlier year first: {categories:?}"
        );
        assert_eq!(categories[3], "2022-01-08");
        assert_eq!(categories[4], "+10000-01-01", "{categories:?}");
    }

    #[test]
    fn ranked_bars_over_bigint_category_keep_query_row_order() {
        use brightfield_spec::ast::{AggregateFunc, Mark, SpecValue, ValueOrParamRef};
        use brightfield_spec::vocab::{ImplStatus, MarkKind};

        // Rows in descending count order: 1000 (count 4), 500 (count 3),
        // 999 (count 2), 2024 (count 1). Value order would be 500, 999, 1000, 2024.
        let schema = Arc::new(Schema::new(vec![
            Field::new("code", DataType::Int64, false),
            Field::new("__bf_count", DataType::Int64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow::array::Int64Array::from(vec![
                    1000_i64, 500, 999, 2024,
                ])),
                Arc::new(arrow::array::Int64Array::from(vec![4_i64, 3, 2, 1])),
            ],
        )
        .unwrap();

        let mut options = indexmap::IndexMap::new();
        options.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }),
        );
        options.insert(
            "y".to_string(),
            ValueOrParamRef::Value(SpecValue::String("code".to_string())),
        );
        let unsorted_mark = Mark {
            kind: MarkKind::BarX,
            status: ImplStatus::Implemented,
            data: None,
            options: options.clone(),
        };
        let unsorted_cm = ChannelMap::from_mark(&unsorted_mark);

        options.insert(
            "sort".to_string(),
            ValueOrParamRef::Value(SpecValue::Sort {
                channel: "y".to_string(),
                by: "x".to_string(),
                descending: true,
                limit: None,
            }),
        );
        let sorted_mark = Mark {
            kind: MarkKind::BarX,
            status: ImplStatus::Implemented,
            data: None,
            options,
        };
        let sorted_cm = ChannelMap::from_mark(&sorted_mark);

        // Unsorted control draws in ascending numeric value order.
        let unsorted_single = infer_scales(&batch, &unsorted_cm, (0.0, 200.0), (200.0, 0.0));
        let Some(Scale::Band { categories, .. }) = unsorted_single.get(Channel::Y) else {
            panic!("unsorted barX y is a band");
        };
        assert_eq!(categories, &["500", "999", "1000", "2024"]);

        let unsorted_multi =
            infer_scales_multi(&[(&batch, &unsorted_cm)], (0.0, 200.0), (200.0, 0.0));
        let Some(Scale::Band { categories, .. }) = unsorted_multi.get(Channel::Y) else {
            panic!("unsorted multi barX y is a band");
        };
        assert_eq!(categories, &["500", "999", "1000", "2024"]);

        // With lifted `sort: { y: -x }`, both single and multi inference keep row order.
        let sorted_single = infer_scales(&batch, &sorted_cm, (0.0, 200.0), (200.0, 0.0));
        let Some(Scale::Band { categories, .. }) = sorted_single.get(Channel::Y) else {
            panic!("sorted barX y is a band");
        };
        assert_eq!(categories, &["1000", "500", "999", "2024"]);

        let sorted_multi = infer_scales_multi(&[(&batch, &sorted_cm)], (0.0, 200.0), (200.0, 0.0));
        let Some(Scale::Band { categories, .. }) = sorted_multi.get(Channel::Y) else {
            panic!("sorted multi barX y is a band");
        };
        assert_eq!(categories, &["1000", "500", "999", "2024"]);
    }

    #[test]
    fn sorted_number_and_date_bands_keep_row_order_and_deduplicate_across_layers() {
        // Double band with duplicate values (including -0.0 and 0.0) keeps first-seen row order.
        let floats = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("m", DataType::Float64, false)])),
            vec![Arc::new(Float64Array::from(vec![
                10.0, -0.0, 2.5, 0.0, 10.0, -1.0,
            ]))],
        )
        .unwrap();
        let mut sorted_cm = ChannelMap::new();
        sorted_cm.insert(Channel::X, "m".to_string());
        sorted_cm.set_keeps_band_order(Channel::X);
        let scales = infer_scales(&floats, &sorted_cm, (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("sorted double band");
        };
        assert_eq!(categories, &["10", "0", "2.5", "-1"]);

        // Multi-layer merge: sorted bar over Int64 + unsorted layer over Decimal128.
        // Regardless of layer order, the sorted bar's row order comes first, equal
        // values (`3` and `3.0`) share one slot, and unseen values follow ascending.
        let bars = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("m", DataType::Int64, false)])),
            vec![Arc::new(arrow::array::Int64Array::from(vec![30_i64, 3]))],
        )
        .unwrap();
        let overlay = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new(
                "m",
                DataType::Decimal128(4, 1),
                false,
            )])),
            vec![Arc::new(
                arrow::array::Decimal128Array::from(vec![200_i128, 30, 50])
                    .with_precision_and_scale(4, 1)
                    .unwrap(),
            )],
        )
        .unwrap();
        let mut bar_cm = ChannelMap::new();
        bar_cm.insert(Channel::X, "m".to_string());
        bar_cm.set_keeps_band_order(Channel::X);
        let mut overlay_cm = ChannelMap::new();
        overlay_cm.insert(Channel::X, "m".to_string());

        for entries in [
            [(&bars, &bar_cm), (&overlay, &overlay_cm)],
            [(&overlay, &overlay_cm), (&bars, &bar_cm)],
        ] {
            let merged = infer_scales_multi(&entries, (0.0, 100.0), (0.0, 100.0));
            let Some(Scale::Band { categories, .. }) = merged.get(Channel::X) else {
                panic!("merged sorted band");
            };
            assert_eq!(categories, &["30", "3", "5.0", "20.0"]);
        }

        // Date band with lifted sort keeps row order instead of re-sorting by day.
        let days = date_batch(vec![19060, 19000, 19031, 19000]);
        let mut date_cm = ChannelMap::new();
        date_cm.insert(Channel::X, "d".to_string());
        date_cm.insert(Channel::Y, "v".to_string());
        date_cm.set_keeps_band_order(Channel::X);
        let single_dates = infer_scales(&days, &date_cm, (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = single_dates.get(Channel::X) else {
            panic!("sorted date band");
        };
        assert_eq!(categories, &["2022-03-09", "2022-01-08", "2022-02-08"]);

        let multi_dates = infer_scales_multi(&[(&days, &date_cm)], (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = multi_dates.get(Channel::X) else {
            panic!("sorted multi date band");
        };
        assert_eq!(categories, &["2022-03-09", "2022-01-08", "2022-02-08"]);
    }

    #[test]
    fn infer_colour_scale_for_fill_channel() {
        let batch = make_categorical_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "category".to_string());

        let scales = infer_scales(&batch, &cm, (0.0, 0.0), (0.0, 0.0));

        let fill = scales.get(Channel::Fill).expect("fill scale should exist");
        match fill {
            Scale::Colour {
                categories,
                palette,
            } => {
                assert_eq!(categories, &["a", "b", "c"]);
                assert!(!palette.is_empty());
            }
            other => panic!("expected Colour scale for fill, got: {other:?}"),
        }
    }

    #[test]
    fn linear_scale_maps_correctly() {
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: 0.0,
            range_end: 500.0,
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

    // --- infer_scales_multi ---

    #[test]
    fn multi_unions_linear_domains() {
        // Batch 1: x in [1, 5], y in [10, 50]
        let schema1 = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch1 = RecordBatch::try_new(
            schema1,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 5.0])),
                Arc::new(Float64Array::from(vec![10.0, 50.0])),
            ],
        )
        .unwrap();

        // Batch 2: x in [3, 8], y in [5, 30]
        let schema2 = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch2 = RecordBatch::try_new(
            schema2,
            vec![
                Arc::new(Float64Array::from(vec![3.0, 8.0])),
                Arc::new(Float64Array::from(vec![5.0, 30.0])),
            ],
        )
        .unwrap();

        let mut cm1 = ChannelMap::new();
        cm1.insert(Channel::X, "x".to_string());
        cm1.insert(Channel::Y, "y".to_string());
        let mut cm2 = ChannelMap::new();
        cm2.insert(Channel::X, "x".to_string());
        cm2.insert(Channel::Y, "y".to_string());

        let entries: Vec<(&RecordBatch, &ChannelMap)> = vec![(&batch1, &cm1), (&batch2, &cm2)];
        let scales = infer_scales_multi(&entries, (40.0, 600.0), (450.0, 20.0));

        let x = scales.get(Channel::X).expect("x scale should exist");
        match x {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => {
                assert!(
                    (domain_min - 1.0).abs() < f64::EPSILON,
                    "x min should be 1.0"
                );
                assert!(
                    (domain_max - 8.0).abs() < f64::EPSILON,
                    "x max should be 8.0"
                );
            }
            other => panic!("expected Linear scale for x, got: {other:?}"),
        }

        let y = scales.get(Channel::Y).expect("y scale should exist");
        match y {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => {
                assert!(
                    (domain_min - 5.0).abs() < f64::EPSILON,
                    "y min should be 5.0"
                );
                assert!(
                    (domain_max - 50.0).abs() < f64::EPSILON,
                    "y max should be 50.0"
                );
            }
            other => panic!("expected Linear scale for y, got: {other:?}"),
        }
    }

    #[test]
    fn multi_unions_categorical_fill() {
        let schema1 = Arc::new(Schema::new(vec![Field::new(
            "category",
            DataType::Utf8,
            false,
        )]));
        let batch1 = RecordBatch::try_new(
            schema1,
            vec![Arc::new(StringArray::from(vec!["red", "blue"]))],
        )
        .unwrap();

        let schema2 = Arc::new(Schema::new(vec![Field::new(
            "category",
            DataType::Utf8,
            false,
        )]));
        let batch2 = RecordBatch::try_new(
            schema2,
            vec![Arc::new(StringArray::from(vec!["blue", "green"]))],
        )
        .unwrap();

        let mut cm1 = ChannelMap::new();
        cm1.insert(Channel::Fill, "category".to_string());
        let mut cm2 = ChannelMap::new();
        cm2.insert(Channel::Fill, "category".to_string());

        let entries: Vec<(&RecordBatch, &ChannelMap)> = vec![(&batch1, &cm1), (&batch2, &cm2)];
        let scales = infer_scales_multi(&entries, (0.0, 0.0), (0.0, 0.0));

        let fill = scales.get(Channel::Fill).expect("fill scale should exist");
        match fill {
            Scale::Colour { categories, .. } => {
                // Union of {red, blue} and {blue, green} = {red, blue, green}
                assert_eq!(categories.len(), 3);
                assert!(categories.contains(&"red".to_string()));
                assert!(categories.contains(&"blue".to_string()));
                assert!(categories.contains(&"green".to_string()));
            }
            other => panic!("expected Colour scale for fill, got: {other:?}"),
        }
    }

    #[test]
    fn multi_single_entry_matches_infer_scales() {
        let batch = make_numeric_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let single = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));
        let multi = infer_scales_multi(&[(&batch, &cm)], (40.0, 600.0), (400.0, 20.0));

        // Both should produce identical domains
        let sx = single.get(Channel::X).unwrap();
        let mx = multi.get(Channel::X).unwrap();
        assert!((sx.domain_min().unwrap() - mx.domain_min().unwrap()).abs() < f64::EPSILON);
        assert!((sx.domain_max().unwrap() - mx.domain_max().unwrap()).abs() < f64::EPSILON);
    }

    #[test]
    fn merge_linear_scale_inserts_unions_and_skips_nonlinear() {
        let range = (0.0, 100.0);

        // Absent → insert.
        let mut set = ScaleSet::new();
        merge_linear_scale(&mut set, Channel::X, 2.0, 8.0, range);
        match set.get(Channel::X).expect("x scale inserted") {
            Scale::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
            } => {
                assert_eq!((*domain_min, *domain_max), (2.0, 8.0));
                assert_eq!((*range_start, *range_end), (0.0, 100.0));
            }
            other => panic!("expected Linear, got {other:?}"),
        }

        // Present Linear → union (widen) on both ends.
        merge_linear_scale(&mut set, Channel::X, 1.0, 5.0, range);
        merge_linear_scale(&mut set, Channel::X, 4.0, 12.0, range);
        match set.get(Channel::X).unwrap() {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => assert_eq!((*domain_min, *domain_max), (1.0, 12.0)),
            other => panic!("expected Linear, got {other:?}"),
        }

        // Present non-Linear → left untouched (don't clobber a Band axis).
        let mut set2 = ScaleSet::new();
        set2.insert(
            Channel::X,
            Scale::Band {
                categories: vec!["a".to_string(), "b".to_string()],
                range_start: 0.0,
                range_end: 10.0,
                padding: 0.1,
            },
        );
        merge_linear_scale(&mut set2, Channel::X, 1.0, 9.0, range);
        assert!(
            matches!(set2.get(Channel::X).unwrap(), Scale::Band { .. }),
            "non-linear scale must not be overwritten by merge_linear_scale"
        );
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

    // --- SequentialScheme ---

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

    // --- design phase 4 PR B: explicit colorDomain/colorRange overrides ---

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
            },
        );
        apply_colour_override(&mut pos, &ov);
        assert!(
            matches!(
                pos.get(Channel::X),
                Some(Scale::Linear { domain_min, domain_max, range_start, range_end })
                    if *domain_min == 0.0 && *domain_max == 1.0
                        && *range_start == 0.0 && *range_end == 10.0
            ),
            "positional scales untouched"
        );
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

    const A: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    const M: [f32; 4] = [0.5, 0.5, 0.5, 1.0];
    const B: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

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

    // --- F1: anchor_scales widen-only matrix ---

    fn linear(min: f64, max: f64) -> Scale {
        Scale::Linear {
            domain_min: min,
            domain_max: max,
            range_start: 0.0,
            range_end: 400.0,
        }
    }

    /// Launch-anchored, widen-only: the pure anchor fold. A SUBSET
    /// fresh domain yields exactly launch (an ordinary filter gesture is
    /// pixel-identical to a hard pin); a SUPERSET fresh domain widens the launch
    /// domain to include it (a query-rewrite gesture keeps new rows on-plot);
    /// a categorical channel keeps launch (no colour/position churn); a channel
    /// present only in fresh (a late-arriving mark) is adopted; only-in-launch
    /// is kept.
    #[test]
    fn anchor_scales_is_widen_only() {
        // Subset fresh → launch exactly (byte-for-byte the launch domain).
        let mut launch = ScaleSet::new();
        launch.insert(Channel::X, linear(0.0, 100.0));
        let mut subset = ScaleSet::new();
        subset.insert(Channel::X, linear(25.0, 75.0));
        let a = anchor_scales(&launch, subset);
        assert_eq!(a.get(Channel::X).unwrap().domain_min(), Some(0.0));
        assert_eq!(a.get(Channel::X).unwrap().domain_max(), Some(100.0));

        // Superset fresh (query rewrite surfaced rows below/above launch) →
        // widened union, so the new rows aren't clipped.
        let mut superset = ScaleSet::new();
        superset.insert(Channel::X, linear(-10.0, 130.0));
        let a = anchor_scales(&launch, superset);
        assert_eq!(a.get(Channel::X).unwrap().domain_min(), Some(-10.0));
        assert_eq!(a.get(Channel::X).unwrap().domain_max(), Some(130.0));

        // One-sided widening keeps the untouched bound at launch.
        let mut below = ScaleSet::new();
        below.insert(Channel::X, linear(-5.0, 40.0));
        let a = anchor_scales(&launch, below);
        assert_eq!(a.get(Channel::X).unwrap().domain_min(), Some(-5.0));
        assert_eq!(
            a.get(Channel::X).unwrap().domain_max(),
            Some(100.0),
            "upper bound stays launch"
        );

        // Sequential widens domain but keeps the LAUNCH ramp stops (colours
        // never re-anchor — the F3 regression class).
        let mut lseq = ScaleSet::new();
        lseq.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 100.0,
                stops: SequentialScheme::Blues.stops(),
            },
        );
        let mut fseq = ScaleSet::new();
        fseq.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 40.0,
                stops: SequentialScheme::Viridis.stops(),
            },
        );
        match anchor_scales(&lseq, fseq).get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            }) => {
                assert_eq!(
                    (*domain_min, *domain_max),
                    (0.0, 100.0),
                    "subset density → launch domain"
                );
                assert_eq!(
                    *stops,
                    SequentialScheme::Blues.stops(),
                    "launch stops, not fresh's"
                );
            }
            other => panic!("expected Sequential, got {other:?}"),
        }

        // Categorical: launch wins (category order/colours pinned) even when
        // fresh drops a category.
        let mut lcat = ScaleSet::new();
        lcat.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".into(), "b".into(), "c".into()],
                palette: ChartInk::LIGHT.categorical.to_vec(),
            },
        );
        let mut fcat = ScaleSet::new();
        fcat.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["c".into()],
                palette: ChartInk::LIGHT.categorical.to_vec(),
            },
        );
        match anchor_scales(&lcat, fcat).get(Channel::Fill) {
            Some(Scale::Colour { categories, .. }) => {
                assert_eq!(categories.len(), 3, "launch categories pinned");
                assert_eq!(categories[2], "c");
            }
            other => panic!("expected Colour, got {other:?}"),
        }

        // Channel only in fresh (a mark whose batch was empty at launch) is
        // adopted; channel only in launch is kept.
        let mut launch_y = ScaleSet::new();
        launch_y.insert(Channel::Y, linear(0.0, 10.0));
        let mut fresh_fill = ScaleSet::new();
        fresh_fill.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 0.0,
                domain_max: 9.0,
                stops: SequentialScheme::Blues.stops(),
            },
        );
        let a = anchor_scales(&launch_y, fresh_fill);
        assert!(a.get(Channel::Y).is_some(), "only-in-launch kept");
        assert!(
            a.get(Channel::Fill).is_some(),
            "only-in-fresh adopted (F2: late raster ramp)"
        );
    }

    /// **A log axis whose rows grew past its launch extent widens to hold
    /// them**, in data units, and keeps its launch pixel range.
    ///
    /// The pair falls to `anchor_scale`'s kind-mismatch catch-all without its
    /// log arm, and that catch-all keeps launch: the anchored domain would
    /// read `[10, 1000]` and a row at 5000 would be clipped off the tile it
    /// belongs on. The two ends are read off the anchored scale, not
    /// recomputed, and `fresh` reaches past launch on BOTH sides so a
    /// one-sided widen cannot pass for the whole rule.
    #[test]
    fn anchor_scales_widens_a_log_axis_past_its_launch_extent() {
        let log = |min, max, range_end| Scale::Log {
            domain_min: min,
            domain_max: max,
            range_start: 0.0,
            range_end,
        };
        let mut launch = ScaleSet::new();
        launch.insert(Channel::X, log(10.0, 1000.0, 400.0));
        let mut fresh = ScaleSet::new();
        fresh.insert(Channel::X, log(2.0, 5000.0, 640.0));

        match anchor_scales(&launch, fresh).get(Channel::X) {
            Some(Scale::Log {
                domain_min,
                domain_max,
                range_start,
                range_end,
            }) => {
                assert_eq!(
                    (*domain_min, *domain_max),
                    (2.0, 5000.0),
                    "the anchored log domain covers launch [10, 1000] and fresh \
                     [2, 5000]; [10, 1000] is the launch extent clipping the \
                     rows that grew past it"
                );
                assert_eq!(
                    (*range_start, *range_end),
                    (0.0, 400.0),
                    "the launch pixel range rides through the widen"
                );
            }
            other => panic!("a log pair anchors to a log scale, got {other:?}"),
        }
    }

    /// The symlog half of the same rule, over a fresh domain that crosses
    /// zero: the anchored domain reaches below it because a fresh row does.
    #[test]
    fn anchor_scales_widens_a_symlog_axis_across_zero() {
        let symlog = |min, max| Scale::Symlog {
            domain_min: min,
            domain_max: max,
            range_start: 0.0,
            range_end: 400.0,
        };
        let mut launch = ScaleSet::new();
        launch.insert(Channel::X, symlog(1.0, 100.0));
        let mut fresh = ScaleSet::new();
        fresh.insert(Channel::X, symlog(-50.0, 300.0));

        match anchor_scales(&launch, fresh).get(Channel::X) {
            Some(Scale::Symlog {
                domain_min,
                domain_max,
                ..
            }) => assert_eq!(
                (*domain_min, *domain_max),
                (-50.0, 300.0),
                "the anchored symlog domain covers launch [1, 100] and fresh \
                 [-50, 300]"
            ),
            other => panic!("a symlog pair anchors to a symlog scale, got {other:?}"),
        }
    }

    // --- a launch-baked inset survives every anchored rebuild ---

    #[test]
    fn inset_survives_anchored_rebuild() {
        // Launch range carries a nonzero inset (45..615, not the un-inset
        // 40..620). anchor_scale copies the launch range verbatim, so the inset
        // rides through every widen-only fold.
        let inset_launch = |min, max| Scale::Linear {
            domain_min: min,
            domain_max: max,
            range_start: 45.0,
            range_end: 615.0,
        };
        let mut launch = ScaleSet::new();
        launch.insert(Channel::X, inset_launch(0.0, 100.0));

        // A widening gesture (superset domain) folds in; range stays launch.
        let mut fresh = ScaleSet::new();
        fresh.insert(Channel::X, linear(-10.0, 130.0)); // linear() ranges 0..400
        match anchor_scales(&launch, fresh).get(Channel::X) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
            }) => {
                assert_eq!((*domain_min, *domain_max), (-10.0, 130.0), "domain widened");
                assert_eq!(
                    (*range_start, *range_end),
                    (45.0, 615.0),
                    "launch range (inset baked in) preserved verbatim"
                );
            }
            other => panic!("expected Linear, got {other:?}"),
        }

        // A subset (filter) gesture is byte-identical to launch, inset included.
        let mut subset = ScaleSet::new();
        subset.insert(Channel::X, linear(25.0, 75.0));
        if let Some(Scale::Linear {
            range_start,
            range_end,
            ..
        }) = anchor_scales(&launch, subset).get(Channel::X)
        {
            assert_eq!(
                (*range_start, *range_end),
                (45.0, 615.0),
                "subset rebuild is inset-identical"
            );
        } else {
            panic!("expected Linear");
        }
    }

    // --- positional_axis_class datatype peek ---

    #[test]
    fn axi_positional_axis_class_peeks_datatypes() {
        let num = make_numeric_batch();
        let mut ncm = ChannelMap::new();
        ncm.insert(Channel::X, "x".into());
        ncm.insert(Channel::Y, "y".into());
        let np = [(&num, &ncm)];
        assert_eq!(
            positional_axis_class(&np, Channel::X),
            Some(AxisClass::Continuous)
        );
        assert_eq!(
            positional_axis_class(&np, Channel::Y),
            Some(AxisClass::Continuous)
        );

        let cat = make_categorical_batch();
        let mut ccm = ChannelMap::new();
        ccm.insert(Channel::X, "category".into());
        ccm.insert(Channel::Y, "value".into());
        let cp = [(&cat, &ccm)];
        assert_eq!(
            positional_axis_class(&cp, Channel::X),
            Some(AxisClass::Band)
        );
        assert_eq!(
            positional_axis_class(&cp, Channel::Y),
            Some(AxisClass::Continuous)
        );

        // No binding on an axis → None (augment-only / absent — no default).
        let mut only_x = ChannelMap::new();
        only_x.insert(Channel::X, "x".into());
        let op = [(&num, &only_x)];
        assert_eq!(positional_axis_class(&op, Channel::Y), None);

        // Mixed: one mark bands x, another binds x numeric → Continuous wins.
        let mixed = [(&cat, &ccm), (&num, &ncm)];
        assert_eq!(
            positional_axis_class(&mixed, Channel::X),
            Some(AxisClass::Continuous)
        );

        // Time (Timestamp) axis classifies Continuous — the AC's "linear/time".
        let tim = make_time_batch();
        let mut tcm = ChannelMap::new();
        tcm.insert(Channel::X, "ts".into());
        let tp = [(&tim, &tcm)];
        assert_eq!(
            positional_axis_class(&tp, Channel::X),
            Some(AxisClass::Continuous)
        );
    }

    // --- positional domain pinning (`Domain: Fixed`) ---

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
            },
            "log" => Scale::Log {
                domain_min: 1.0,
                domain_max: 9.0,
                range_start: 0.0,
                range_end: 100.0,
            },
            _ => Scale::Symlog {
                domain_min: 1.0,
                domain_max: 9.0,
                range_start: 0.0,
                range_end: 100.0,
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
        };
        let band = Scale::Band {
            categories: vec!["a".into(), "b".into()],
            range_start: 0.0,
            range_end: 100.0,
            padding: 0.1,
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
        let held = PinnedDomains {
            x: Some(PinnedDomain::Linear(10.0, 20.0)),
            y: Some(PinnedDomain::Linear(30.0, 40.0)),
            ..PinnedDomains::default()
        };

        let x_written = held.clone().with_written_ends(&DomainReadings {
            x: DomainReading::Ends {
                key: "xDomain",
                lo: 0.0,
                hi: 100.0,
            },
            y: DomainReading::Absent,
        });
        assert_eq!(x_written.x, Some(PinnedDomain::Linear(0.0, 100.0)));
        assert!(x_written.x_written);
        assert_eq!(
            x_written.y,
            Some(PinnedDomain::Linear(30.0, 40.0)),
            "y keeps the pin it held"
        );
        assert!(!x_written.y_written);

        let refused = held.clone().with_written_ends(&DomainReadings {
            x: DomainReading::Refused {
                key: "xDomain",
                value: "[100, 0]".to_string(),
            },
            y: DomainReading::Absent,
        });
        assert_eq!(refused, held, "a refused value changes no pin");

        let from_nothing = PinnedDomains::default().with_written_ends(&DomainReadings {
            x: DomainReading::Absent,
            y: DomainReading::Ends {
                key: "yDomain",
                lo: -1.0,
                hi: 1.0,
            },
        });
        assert_eq!(from_nothing.x, None);
        assert_eq!(from_nothing.y, Some(PinnedDomain::Linear(-1.0, 1.0)));
        assert!(from_nothing.y_written && !from_nothing.x_written);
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

    /// Only the fill carries a ramp: a stroke scale is not captured or re-domained.
    #[test]
    fn a_colour_pin_reads_and_lands_on_the_fill_only() {
        let ramp = || Scale::Sequential {
            domain_min: 0.0,
            domain_max: 1.0,
            stops: vec![[0.0; 4], [1.0; 4]],
        };
        let mut stroke_only = ScaleSet::new();
        stroke_only.insert(Channel::Stroke, ramp());
        let mut pins = PinnedDomains::default();
        pins.capture(
            &stroke_only,
            FixedDomains {
                x: false,
                y: false,
                colour: true,
            },
        );
        assert_eq!(pins.colour, None);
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
            },
        );
        set.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 0.0,
                range_end: 10.0,
            },
        );
        let mut pins = PinnedDomains::default();
        pins.capture(
            &set,
            FixedDomains {
                x: false,
                y: true,
                colour: false,
            },
        );
        assert_eq!(pins.x, None, "x was not requested");
        assert_eq!(pins.y, Some(PinnedDomain::Linear(0.0, 1.0)));
    }

    /// **A colour domain's order is the ordering rule's; a band domain's is the
    /// rows'.** One column, two channels, and the two answers differ — which is
    /// the whole of why `order_categories` is scoped to colour.
    ///
    /// A band scale's category order is where the marks ARE, and the query that
    /// produced these rows may have ordered them on purpose. Sorting it would
    /// answer a determinism problem by discarding an author's `ORDER BY`.
    #[test]
    fn colour_inference_orders_categories_and_band_inference_does_not() {
        let col = StringArray::from(vec!["zulu", "alpha", "zulu", "mike"]);

        let fill = infer_column_scale(&col, 0.0, 0.0, Channel::Fill, ChartInk::LIGHT)
            .expect("a string column gives the fill channel a colour scale");
        match &fill {
            Scale::Colour { categories, .. } => assert_eq!(
                categories,
                &["alpha".to_string(), "mike".to_string(), "zulu".to_string()],
                "a palette slot must be a function of the category set, not of arrival order"
            ),
            other => panic!("expected a colour scale, got {other:?}"),
        }

        let x = infer_column_scale(&col, 0.0, 100.0, Channel::X, ChartInk::LIGHT)
            .expect("a string column gives a positional channel a band scale");
        match &x {
            Scale::Band { categories, .. } => assert_eq!(
                categories,
                &["zulu".to_string(), "alpha".to_string(), "mike".to_string()],
                "the bands must stay in the order the rows arrived in"
            ),
            other => panic!("expected a band scale, got {other:?}"),
        }
    }

    /// The union of two ordered lists is not ordered, so the merge re-applies
    /// the rule rather than inheriting it from the parts.
    #[test]
    fn unioning_two_colour_scales_re_orders_the_merged_set() {
        let left = infer_column_scale(
            &StringArray::from(vec!["alpha", "zulu"]),
            0.0,
            0.0,
            Channel::Fill,
            ChartInk::LIGHT,
        )
        .expect("colour scale");
        let right = infer_column_scale(
            &StringArray::from(vec!["mike"]),
            0.0,
            0.0,
            Channel::Fill,
            ChartInk::LIGHT,
        )
        .expect("colour scale");

        match union_scales(&[left, right], 0.0, 0.0).expect("a union of colour scales") {
            Scale::Colour { categories, .. } => assert_eq!(
                categories,
                vec!["alpha".to_string(), "mike".to_string(), "zulu".to_string()],
                "appending the second list to the first would leave `mike` after `zulu`"
            ),
            other => panic!("expected a colour scale, got {other:?}"),
        }
    }

    /// **A `DECIMAL` column infers the scale its `DOUBLE` twin does.** Without
    /// the `Decimal128` arm `infer_column_scale` returns no scale for it, and
    /// the plot draws an empty axis over a column the engine has measured.
    #[test]
    fn a_decimal_column_infers_the_scale_its_double_twin_does() {
        let batch = decimal_twin_batch();
        let x_scale = |col: &str| {
            let mut cm = ChannelMap::new();
            cm.insert(Channel::X, col.to_string());
            match infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0)).get(Channel::X) {
                Some(Scale::Linear {
                    domain_min,
                    domain_max,
                    range_start,
                    range_end,
                }) => (*domain_min, *domain_max, *range_start, *range_end),
                other => panic!("{col}: expected a linear x scale, got {other:?}"),
            }
        };
        assert_eq!(x_scale("f"), (-0.5, 999.99, 40.0, 600.0), "fixture check");
        assert_eq!(x_scale("d"), x_scale("f"));
    }

    /// **A `DECIMAL` axis is continuous, as its `DOUBLE` twin's is.** A
    /// classifier that does not count it returns `None`, the axis takes no
    /// default inset, and the marks on it land a few pixels away from where the
    /// same column cast to `DOUBLE` puts them.
    #[test]
    fn a_decimal_axis_is_continuous_like_its_double_twin() {
        let batch = decimal_twin_batch();
        for col in ["d", "f"] {
            let mut cm = ChannelMap::new();
            cm.insert(Channel::X, col.to_string());
            assert_eq!(
                positional_axis_class(&[(&batch, &cm)], Channel::X),
                Some(AxisClass::Continuous),
                "{col}"
            );
        }
    }

    /// **A `DECIMAL` wider than a double holds exactly converts its whole and
    /// its fraction apart, as DuckDB's cast does.** `692721592851106.19` is
    /// `69272159285110619` at scale 2, past `2^53`: one division rounds the
    /// unscaled integer first and lands on `…106.1`, a neighbour of the
    /// correctly rounded `…106.2` the cast returns.
    #[test]
    fn a_wide_decimal_converts_its_whole_and_its_fraction_apart() {
        for (unscaled, text) in [
            (69_272_159_285_110_619_i128, "692721592851106.19"),
            (-69_272_159_285_110_619_i128, "-692721592851106.19"),
        ] {
            assert_eq!(
                decimal128_as_f64(unscaled, 2),
                text.parse::<f64>().unwrap(),
                "{text}"
            );
        }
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
            },
            Scale::Log {
                domain_min: 1.0,
                domain_max: 1000.0,
                range_start: start,
                range_end: end,
            },
            Scale::Symlog {
                domain_min: -5.0,
                domain_max: 50.0,
                range_start: start,
                range_end: end,
            },
            Scale::Time {
                domain_min_us: 1_000_000,
                domain_max_us: 9_000_000,
                range_start: start,
                range_end: end,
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

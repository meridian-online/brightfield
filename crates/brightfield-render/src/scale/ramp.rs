//! The ramps a plot's own colour, opacity and radius settings bend: along a
//! power, a symmetric logarithm or a logarithm, straight or about a pivot, with
//! ends carried to zero or to round numbers.
//!
//! A plot without those settings keeps the plain ramps of [`Scale`], so this is
//! reached where a file asks for it.

use brightfield_spec::layout::{ColourMix, RampSettings, ScaleCurve, ScaleType};

use crate::axis::{linear_tick_values_by, nice_step};
use crate::channel::Channel;

use super::mix::mixed;
use super::{ColourOverride, Scale, ScaleSet, Tuning};

/// The colours each pair of stops is cut into for a legend's strip, where they
/// are not mixed by red, green and blue.
const STRIP_CUTS: usize = 24;

/// The most powers of a logarithm's base a ramp names before it steps over some.
const MOST_POWERS: usize = 10;

/// How a value is carried onto a ramp: its ends, its pivot and its transform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RampCurve {
    /// The value at the ramp's start, in the data's own numbers.
    pub min: f64,
    /// The value at the ramp's end.
    pub max: f64,
    /// The value at the ramp's middle, on a diverging ramp.
    pub pivot: Option<f64>,
    /// The transform: a logarithm, a symmetric logarithm, a power, or none.
    pub kind: ScaleType,
    /// The transform's numbers, and whether a value past an end is held there.
    pub tuning: Tuning,
}

impl RampCurve {
    /// The curve from `min` to `max` that `settings` ask for along `kind`, held
    /// at its ends under `clamp`, before its ends are moved.
    #[must_use]
    pub fn of(settings: &RampSettings, kind: ScaleType, ends: (f64, f64), clamp: bool) -> Self {
        let ScaleCurve {
            base,
            constant,
            exponent,
            ..
        } = settings.curve();
        Self {
            min: ends.0,
            max: ends.1,
            pivot: None,
            kind,
            tuning: Tuning {
                base,
                constant,
                exponent,
                clamp,
                round: false,
                percent: settings.scale.percent,
            },
        }
    }

    /// `value` along the transform; `None` for a number with no logarithm.
    fn bend(&self, value: f64) -> Option<f64> {
        match self.kind {
            ScaleType::Log => (value > 0.0).then(|| value.ln()),
            ScaleType::Symlog => Some(self.tuning.symlog(value)),
            ScaleType::Pow | ScaleType::Sqrt => Some(self.tuning.pow(value)),
            _ => Some(value),
        }
    }

    /// The value whose transform is `bent`.
    fn unbend(&self, bent: f64) -> f64 {
        match self.kind {
            ScaleType::Log => bent.exp(),
            ScaleType::Symlog => self.tuning.symlog_inverse(bent),
            ScaleType::Pow | ScaleType::Sqrt => self.tuning.pow_inverse(bent),
            _ => bent,
        }
    }

    /// Where `value` stands along the ramp, 0 at its start and 1 at its end. A
    /// value past an end is held there when the curve is clamped and runs past
    /// it when it is not. A value with no logarithm is at the start, and so is a
    /// curve along a logarithm with one value; any other curve with one value is
    /// at its end, as [`Scale::Sequential`]'s is.
    #[must_use]
    pub fn fraction(&self, value: f64) -> f64 {
        let (Some(at), Some(lo), Some(hi)) =
            (self.bend(value), self.bend(self.min), self.bend(self.max))
        else {
            return 0.0;
        };
        let along = |from: f64, to: f64| (at - from) / (to - from);
        let t = match self.pivot.and_then(|pivot| self.bend(pivot)) {
            Some(mid) if at <= mid => {
                if (mid - lo).abs() < f64::EPSILON {
                    0.5
                } else {
                    0.5 * along(lo, mid)
                }
            }
            Some(mid) => {
                if (hi - mid).abs() < f64::EPSILON {
                    0.5
                } else {
                    0.5 + 0.5 * along(mid, hi)
                }
            }
            None if (hi - lo).abs() < f64::EPSILON => {
                f64::from(u8::from(self.kind != ScaleType::Log))
            }
            None => along(lo, hi),
        };
        if self.tuning.clamp {
            t.clamp(0.0, 1.0)
        } else {
            t
        }
    }

    /// The value that stands at `t` along the ramp: the inverse of
    /// [`RampCurve::fraction`] between the ends.
    #[must_use]
    pub fn value_at(&self, t: f64) -> f64 {
        let (Some(lo), Some(hi)) = (self.bend(self.min), self.bend(self.max)) else {
            return self.min;
        };
        let bent = match self.pivot.and_then(|pivot| self.bend(pivot)) {
            Some(mid) if t <= 0.5 => lo + (mid - lo) * t * 2.0,
            Some(mid) => mid + (hi - mid) * (t - 0.5) * 2.0,
            None => lo + (hi - lo) * t,
        };
        self.unbend(bent)
    }

    /// The powers of the logarithm's base strictly between the ends, low first;
    /// none off a logarithm. Where there are more than [`MOST_POWERS`] they are
    /// stepped over as an axis's are, so a base close to one names a few.
    #[must_use]
    pub fn powers(&self) -> Vec<f64> {
        if self.kind != ScaleType::Log || self.min <= 0.0 || self.max <= self.min {
            return Vec::new();
        }
        let base = self.tuning.base;
        let shown = self.shown();
        let (lo, hi) = (self.min * shown, self.max * shown);
        let power = |v: f64| v.ln() / base.ln();
        let (first, last) = (power(lo).floor(), power(hi).ceil());
        let step = if last - first > MOST_POWERS as f64 {
            nice_step(last - first, MOST_POWERS).round().max(1.0)
        } else {
            1.0
        };
        linear_tick_values_by(first, last, step)
            .into_iter()
            .map(|e| base.powf(e))
            .filter(|p| *p > lo * (1.0 + 1e-9) && *p < hi * (1.0 - 1e-9))
            .map(|p| p / shown)
            .collect()
    }

    /// The values a legend names, each by its place along the ramp, low first:
    /// the two ends, and between them a diverging ramp's pivot or a logarithm's
    /// [`RampCurve::powers`].
    #[must_use]
    pub fn named(&self) -> Vec<(f64, f64)> {
        let mut values = vec![(0.0, self.min)];
        values.extend(self.named_between());
        values.push((1.0, self.max));
        values
    }

    /// [`RampCurve::named`] without its two ends.
    #[must_use]
    pub fn named_between(&self) -> Vec<(f64, f64)> {
        let between = match self.pivot {
            Some(pivot) => vec![pivot],
            None => self.powers(),
        };
        between.into_iter().map(|v| (self.fraction(v), v)).collect()
    }

    /// How many times the data's numbers a reader sees.
    fn shown(&self) -> f64 {
        if self.tuning.percent {
            100.0
        } else {
            1.0
        }
    }

    /// This curve with the ends `settings` ask for: carried to zero, or evened
    /// about the pivot when `even`, and then rounded.
    #[must_use]
    pub fn settled(mut self, settings: &RampSettings, even: bool) -> Self {
        match self.pivot {
            None if settings.zero && self.kind != ScaleType::Log => {
                if self.min > 0.0 {
                    self.min = 0.0;
                } else if self.max < 0.0 {
                    self.max = 0.0;
                }
            }
            None => {}
            Some(pivot) => {
                self.min = self.min.min(pivot);
                self.max = self.max.max(pivot);
                let bent = (self.bend(self.min), self.bend(pivot), self.bend(self.max));
                if let (true, (Some(lo), Some(mid), Some(hi))) = (even, bent) {
                    let (below, above) = (mid - lo, hi - mid);
                    if below < above {
                        self.min = self.unbend(mid - above);
                    } else if above < below {
                        self.max = self.unbend(mid + below);
                    }
                }
            }
        }
        if let Some(steps) = settings.nice {
            let shown = self.shown();
            let (lo, hi) = (self.min * shown, self.max * shown);
            let (lo, hi) = if self.kind == ScaleType::Log {
                round_powers(lo, hi, self.tuning.base)
            } else {
                round_ends(lo, hi, steps)
            };
            (self.min, self.max) = (lo / shown, hi / shown);
        }
        self
    }
}

/// `lo` and `hi` carried out to round numbers about `count` steps apart, as
/// d3's `nice` carries them: wider ends can ask for a wider step, so it goes
/// again until the step settles. Ends whose step never settles, as a count of
/// one can leave them, stay as they are.
fn round_ends(low: f64, high: f64, count: usize) -> (f64, f64) {
    let (mut lo, mut hi) = (low, high);
    let mut before = 0.0;
    for _ in 0..10 {
        #[allow(clippy::cast_precision_loss)]
        let wanted = (hi - lo) / count.max(1) as f64;
        if !(wanted.is_finite() && wanted > 0.0) {
            break;
        }
        let power = wanted.log10().floor();
        let factor = match wanted / 10f64.powf(power) {
            part if part >= 50f64.sqrt() => 10.0,
            part if part >= 10f64.sqrt() => 5.0,
            part if part >= 2f64.sqrt() => 2.0,
            _ => 1.0,
        };
        // A step below one is held as its inverse, a whole number.
        let (step, inverse) = if power < 0.0 {
            (10f64.powf(-power) / factor, true)
        } else {
            (10f64.powf(power) * factor, false)
        };
        let signed = if inverse { -step } else { step };
        if signed == before {
            return (lo, hi);
        }
        (lo, hi) = if inverse {
            ((lo * step).floor() / step, (hi * step).ceil() / step)
        } else {
            ((lo / step).floor() * step, (hi / step).ceil() * step)
        };
        before = signed;
    }
    (low, high)
}

/// The powers of `base` at or outside `lo` and `hi`; the two as they are where
/// one has no logarithm.
fn round_powers(lo: f64, hi: f64, base: f64) -> (f64, f64) {
    if lo <= 0.0 || !hi.is_finite() {
        return (lo, hi);
    }
    // A power of the base is its own round number, whatever its logarithm lost.
    const CLOSE: f64 = 1e-9;
    let power = |v: f64| v.ln() / base.ln();
    (
        base.powf((power(lo) + CLOSE).floor()),
        base.powf((power(hi) - CLOSE).ceil()),
    )
}

/// A ramp of colours along a [`RampCurve`].
#[derive(Debug, Clone, PartialEq)]
pub struct Ramp {
    /// How a value is carried onto the ramp.
    pub curve: RampCurve,
    /// The ends before the plot's settings moved them: what a held colour domain
    /// keeps, for the settings to move the same way again.
    pub unsettled: (f64, f64),
    /// The colours, evenly spaced from the ramp's start to its end.
    pub stops: Vec<[f32; 4]>,
    /// How two of them are mixed.
    pub mix: ColourMix,
}

impl Ramp {
    /// The colour of `value`.
    #[must_use]
    pub fn colour(&self, value: f64) -> [f32; 4] {
        mixed(&self.stops, self.mix, self.curve.fraction(value))
    }

    /// The ramp's colours as stops to be mixed by red, green and blue: what a
    /// legend draws its strip from.
    #[must_use]
    pub fn strip(&self) -> Vec<[f32; 4]> {
        if self.mix == ColourMix::Rgb || self.stops.len() < 2 {
            return self.stops.clone();
        }
        let cuts = (self.stops.len() - 1) * STRIP_CUTS;
        (0..=cuts)
            .map(|i| mixed(&self.stops, self.mix, i as f64 / cuts as f64))
            .collect()
    }
}

/// Whether `settings` carry a scale along a power or a symmetric logarithm.
fn bends(settings: &RampSettings) -> bool {
    matches!(
        settings.curve().kind,
        ScaleType::Pow | ScaleType::Sqrt | ScaleType::Symlog
    )
}

/// Whether `settings` ask an opacity or a radius scale for more than its ends,
/// its range and a plain form.
#[must_use]
pub(crate) fn tunes(settings: &RampSettings) -> bool {
    bends(settings)
        || settings.zero
        || settings.nice.is_some()
        || settings.clamp.is_some()
        || settings.scale.base.is_some()
}

/// `scale` as the plot's colour settings bend it; `None` where the scale
/// stays the plain one it is.
fn tuned(scale: &Scale, channel: Channel, written: &ColourOverride) -> Option<Scale> {
    let settings = &written.ramp;
    // A fill that keeps the colours its marks give it has none the file lists.
    let coloured = written.range.as_ref().is_some_and(|r| r.len() >= 2)
        && !(channel == Channel::Fill && written.categorical_only);
    let (ends, pivot, stops, log) = match scale {
        Scale::Sequential {
            domain_min,
            domain_max,
            stops,
        } => ((*domain_min, *domain_max), None, stops, false),
        Scale::LogSequential {
            domain_min,
            domain_max,
            stops,
        } => ((*domain_min, *domain_max), None, stops, true),
        Scale::Diverging {
            domain_min,
            domain_max,
            pivot,
            stops,
        } => ((*domain_min, *domain_max), Some(*pivot), stops, false),
        _ => return None,
    };
    // A scheme's colours end where the scheme does, so only colours the file
    // lists run past the ends or are mixed another way.
    let clamp = settings.clamp != Some(false) || !coloured;
    let mix = settings.mix.filter(|_| coloured).unwrap_or_default();
    // A mark that builds a straight ramp under `log` or a diverging name keeps
    // it straight.
    let kind = if log {
        ScaleType::Log
    } else if settings.diverging != pivot.is_some()
        || (pivot.is_none() && settings.curve().kind == ScaleType::Log)
    {
        ScaleType::Linear
    } else {
        settings.curve().kind
    };
    let asked = (kind != ScaleType::Linear && !log)
        || (log && settings.scale.base.is_some())
        || (settings.zero && pivot.is_none() && !log)
        || settings.nice.is_some()
        || (pivot.is_some() && settings.symmetric.is_some())
        || !clamp
        || mix != ColourMix::Rgb;
    if !asked {
        return None;
    }
    // Ends the file writes are drawn as written unless it asks for them evened.
    let even = match settings.symmetric {
        Some(even) => even,
        None => written.ramp_ends().is_none(),
    };
    let mut curve = RampCurve::of(settings, kind, ends, clamp);
    curve.pivot = pivot;
    Some(Scale::Ramp(Ramp {
        curve: curve.settled(settings, even),
        unsettled: ends,
        stops: stops.clone(),
        mix,
    }))
}

/// Bend each colour scale of `set` as the plot's settings ask, in place. It runs
/// once the scale's ends and colours are final, and before `colorReverse` turns
/// them. A plot whose fill keeps the ramp its marks build is bent on its stroke
/// alone.
pub fn apply_ramp_settings(set: &mut ScaleSet, written: &ColourOverride) {
    for channel in [Channel::Fill, Channel::Stroke] {
        if channel == Channel::Fill && written.categorical_only && !written.bends_fill {
            continue;
        }
        if let Some(scale) = set.get(channel).and_then(|s| tuned(s, channel, written)) {
            set.insert(channel, scale);
        }
    }
}

/// The radius scale `settings` ask for over `ends` and from `range`: a square
/// root unless the plot names another transform.
pub(super) fn radius_scale(
    settings: &RampSettings,
    ends: (f64, f64),
    range: (f64, f64),
    anchored_to_data: bool,
) -> Scale {
    let named = settings.linear || settings.scale.scale.is_set();
    let mut curve = RampCurve::of(
        settings,
        if named {
            settings.curve().kind
        } else {
            ScaleType::Sqrt
        },
        ends,
        settings.clamp == Some(true),
    );
    if !named {
        curve.tuning.exponent = 0.5;
    }
    let curve = curve.settled(settings, false);
    Scale::Sqrt {
        domain_min: curve.min,
        domain_max: curve.max,
        range_start: range.0,
        range_end: range.1,
        anchored_to_data,
        bent: Some(curve),
    }
}

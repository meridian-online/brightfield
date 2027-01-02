//! What a plot's own settings change about a scale: how its curve bends, what
//! it does past its ends, and how its bands are spaced.

use brightfield_spec::layout::{ScaleCurve, ScaleSettings, ScaleType};

use super::Scale;

/// The settings a continuous scale carries beside its domain and range.
///
/// [`Tuning::PLAIN`] is a scale nobody tuned, which maps as it did before any
/// of these could be written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    /// The base a log scale's ticks step by. It moves no value: a log scale
    /// divides by its own domain, so every base places alike.
    pub base: f64,
    /// The constant of a symlog scale, over the data's numbers:
    /// `sign(v) * ln(1 + |v| / constant)`.
    pub constant: f64,
    /// The exponent of a power scale: `sign(v) * |v|^exponent`.
    pub exponent: f64,
    /// A value past an end of the domain is placed at that end, and a pixel past
    /// an end of the range reads as that end.
    pub clamp: bool,
    /// Positions are whole pixels, halves rounded up. Reading a pixel back is
    /// not rounded.
    pub round: bool,
    /// The axis is labelled in percent: a value of 0.5 reads 50. The domain
    /// stays in the data's own numbers.
    pub percent: bool,
}

impl Tuning {
    /// A scale with no setting of its own.
    pub const PLAIN: Self = Self {
        base: 10.0,
        constant: super::SYMLOG_CONSTANT,
        exponent: 1.0,
        clamp: false,
        round: false,
        percent: false,
    };

    /// d3's symlog transform.
    pub(super) fn symlog(self, value: f64) -> f64 {
        let sign = if value < 0.0 { -1.0 } else { 1.0 };
        sign * (1.0 + value.abs() / self.constant).ln()
    }

    /// The inverse of [`Tuning::symlog`].
    pub(super) fn symlog_inverse(self, t: f64) -> f64 {
        let sign = if t < 0.0 { -1.0 } else { 1.0 };
        sign * self.constant * (t.abs().exp() - 1.0)
    }

    /// d3's power transform, which keeps the sign.
    pub(super) fn pow(self, value: f64) -> f64 {
        signed_pow(value, self.exponent)
    }

    /// The inverse of [`Tuning::pow`].
    pub(super) fn pow_inverse(self, t: f64) -> f64 {
        signed_pow(t, 1.0 / self.exponent)
    }

    /// `pixel` as this scale returns it: a whole one under `round`.
    pub(super) fn place(self, pixel: f64) -> f64 {
        if self.round {
            (pixel + 0.5).floor()
        } else {
            pixel
        }
    }

    /// `value` held between `a` and `b` under `clamp`, and as it is without.
    pub(super) fn hold(self, value: f64, a: f64, b: f64) -> f64 {
        if self.clamp {
            value.max(a.min(b)).min(a.max(b))
        } else {
            value
        }
    }
}

impl Default for Tuning {
    fn default() -> Self {
        Self::PLAIN
    }
}

fn signed_pow(value: f64, exponent: f64) -> f64 {
    if value < 0.0 {
        -(-value).powf(exponent)
    } else {
        value.powf(exponent)
    }
}

/// How a band or point scale's categories are spaced along its range, as
/// d3-scale spaces them. A band scale that carries none is spaced by its
/// `padding` alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandSpacing {
    /// The gap between two bands as a share of the step; 1 is a point scale,
    /// whose bands have no width.
    pub inner: f64,
    /// The gap before the first band and after the last, in steps.
    pub outer: f64,
    /// Where the bands stand in the room left over: 0 at the left or top end,
    /// 1 at the other, one half in the middle.
    pub align: f64,
    /// The step, the first band and the width are whole pixels.
    pub round: bool,
}

/// Where the bands of one scale stand, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bands {
    start: f64,
    step: f64,
    width: f64,
}

impl BandSpacing {
    /// The bands of `n` categories over the pixels from `lo` to `hi`.
    fn bands(self, n: usize, lo: f64, hi: f64) -> Bands {
        let n = n as f64;
        let mut step = (hi - lo) / (n - self.inner + self.outer * 2.0).max(1.0);
        if self.round {
            step = step.floor();
        }
        let mut start = lo + (hi - lo - step * (n - self.inner)) * self.align;
        let mut width = step * (1.0 - self.inner);
        if self.round {
            start = (start + 0.5).floor();
            width = (width + 0.5).floor();
        }
        Bands { start, step, width }
    }

    /// Where the first of `n` bands over the pixels from `lo` to `hi` starts, the
    /// step from one to the next, and the width of each.
    pub(crate) fn placed(self, n: usize, lo: f64, hi: f64) -> (f64, f64, f64) {
        let Bands { start, step, width } = self.bands(n, lo, hi);
        (start, step, width)
    }
}

/// What a plot writes for one positional scale, as its scales take it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AxisTuning {
    /// The settings of a continuous scale.
    pub tuning: Tuning,
    /// The settings of a scale of categories, when the plot writes any.
    pub bands: Option<BandWords>,
    /// Where the scale runs, from its domain's low end to its high one, when the
    /// plot writes it: shares of the plot's declared width or height, so a plot
    /// drawn larger or smaller than it declares keeps the picture the pixels
    /// describe.
    pub range: Option<(f64, f64)>,
}

/// The spacing a plot writes, before it is known whether the scale is one of
/// bands or of points, which have defaults of their own.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BandWords {
    padding: Option<f64>,
    inner: Option<f64>,
    outer: Option<f64>,
    align: Option<f64>,
    round: bool,
}

impl BandWords {
    /// The spacing of a scale of bands, or of points when `point` is set.
    ///
    /// Observable Plot's defaults: bands stand a tenth of a step apart and
    /// points half a step from the ends.
    #[must_use]
    pub fn spacing(self, point: bool) -> BandSpacing {
        let padding = self.padding.unwrap_or(if point { 0.5 } else { 0.1 });
        BandSpacing {
            inner: if point {
                1.0
            } else {
                self.inner.unwrap_or(padding).min(1.0)
            },
            outer: if point {
                padding
            } else {
                self.outer.unwrap_or(padding)
            },
            align: self.align.unwrap_or(0.5).clamp(0.0, 1.0),
            round: self.round,
        }
    }
}

impl AxisTuning {
    /// The tuning `settings` ask for on a plot that declares `extent` pixels
    /// along the axis.
    #[must_use]
    pub fn of(settings: &ScaleSettings, extent: f64) -> Self {
        let ScaleCurve {
            base,
            constant,
            exponent,
            ..
        } = settings.curve();
        Self {
            tuning: Tuning {
                base,
                constant,
                exponent,
                clamp: settings.clamp,
                round: settings.round,
                percent: settings.percent,
            },
            bands: settings.spaces_bands().then_some(BandWords {
                padding: settings.padding,
                inner: settings.padding_inner,
                outer: settings.padding_outer,
                align: settings.align,
                round: settings.round,
            }),
            range: settings
                .range
                .map(|(start, end)| (start / extent, end / extent)),
        }
    }

    /// `scale` with these settings on it, on a plot drawn `extent` pixels long.
    /// `point` says the scale is one of points, which a scale of categories is
    /// when no mark draws bands on it.
    #[must_use]
    pub fn applied_to(&self, scale: &Scale, point: bool, extent: f64) -> Scale {
        let mut scale = scale.tuned(self.tuning);
        if let (Some(words), Scale::Band { spacing, .. }) = (self.bands, &mut scale) {
            *spacing = Some(words.spacing(point));
        }
        match self.range {
            Some((start, end)) => scale.with_range(start * extent, end * extent),
            None => scale,
        }
    }
}

impl Scale {
    /// The settings a continuous scale carries; `None` for any other.
    #[must_use]
    pub fn tuning(&self) -> Option<Tuning> {
        match self {
            Self::Linear { tuning, .. }
            | Self::Log { tuning, .. }
            | Self::Symlog { tuning, .. }
            | Self::Pow { tuning, .. }
            | Self::Time { tuning, .. } => Some(*tuning),
            _ => None,
        }
    }

    /// This scale carrying `new`; a scale that is not continuous as it is.
    #[must_use]
    pub fn tuned(&self, new: Tuning) -> Self {
        let mut scale = self.clone();
        if let Self::Linear { tuning, .. }
        | Self::Log { tuning, .. }
        | Self::Symlog { tuning, .. }
        | Self::Pow { tuning, .. }
        | Self::Time { tuning, .. } = &mut scale
        {
            *tuning = new;
        }
        scale
    }

    /// This scale without its clamp, so a pixel past an end reads as the value
    /// that would stand there. A pan and a zoom read their new ends through it.
    #[must_use]
    pub fn unclamped(&self) -> Self {
        match self.tuning() {
            Some(tuning) => self.tuned(Tuning {
                clamp: false,
                ..tuning
            }),
            None => self.clone(),
        }
    }

    /// The transform of a scale over numbers, `None` for a scale over
    /// dates, names or colours.
    #[must_use]
    pub fn number_type(&self) -> Option<ScaleType> {
        match self {
            Self::Linear { .. } => Some(ScaleType::Linear),
            Self::Log { .. } => Some(ScaleType::Log),
            Self::Symlog { .. } => Some(ScaleType::Symlog),
            Self::Pow { .. } => Some(ScaleType::Pow),
            _ => None,
        }
    }

    /// The domain of a scale over numbers, in the data's units.
    #[must_use]
    pub fn number_domain(&self) -> Option<(f64, f64)> {
        self.number_type()?;
        Some((self.domain_min()?, self.domain_max()?))
    }

    /// This scale over numbers with its domain run from `lo` to `hi`, its
    /// transform, range and settings kept. Any other scale as it is.
    #[must_use]
    pub fn with_number_domain(&self, lo: f64, hi: f64) -> Self {
        let mut scale = self.clone();
        if let Self::Linear {
            domain_min,
            domain_max,
            ..
        }
        | Self::Log {
            domain_min,
            domain_max,
            ..
        }
        | Self::Symlog {
            domain_min,
            domain_max,
            ..
        }
        | Self::Pow {
            domain_min,
            domain_max,
            ..
        } = &mut scale
        {
            (*domain_min, *domain_max) = (lo, hi);
        }
        scale
    }

    /// This positional scale over the pixels from `start` to `end`. A colour
    /// scale has no pixels and is returned as it is.
    #[must_use]
    pub fn with_range(&self, start: f64, end: f64) -> Self {
        let mut scale = self.clone();
        if let Self::Linear {
            range_start,
            range_end,
            ..
        }
        | Self::Log {
            range_start,
            range_end,
            ..
        }
        | Self::Symlog {
            range_start,
            range_end,
            ..
        }
        | Self::Pow {
            range_start,
            range_end,
            ..
        }
        | Self::Time {
            range_start,
            range_end,
            ..
        }
        | Self::Band {
            range_start,
            range_end,
            ..
        } = &mut scale
        {
            (*range_start, *range_end) = (start, end);
        }
        scale
    }

    /// The centre, signed width and distance to the next of the band at `index`,
    /// `None` for a scale that is not a band or holds no category.
    fn band_at(&self, index: usize) -> Option<(f64, f64, f64)> {
        let Self::Band {
            categories,
            range_start,
            range_end,
            padding,
            spacing,
        } = self
        else {
            return None;
        };
        let n = categories.len();
        if n == 0 {
            return None;
        }
        let Some(spacing) = spacing else {
            let step = (range_end - range_start) / n as f64;
            let padded_start = range_start + step * *padding / 2.0;
            return Some((
                padded_start + step * index as f64 + step * (1.0 - *padding) / 2.0,
                step * (1.0 - *padding),
                step.abs(),
            ));
        };
        let flipped = range_end < range_start;
        let bands = spacing.bands(n, range_start.min(*range_end), range_start.max(*range_end));
        let place = if flipped {
            n as f64 - 1.0 - index as f64
        } else {
            index as f64
        };
        let centre = bands.start + bands.step * place + bands.width / 2.0;
        let width = if flipped { -bands.width } else { bands.width };
        Some((centre, width, bands.step))
    }

    /// The centre of the band at `index`.
    #[must_use]
    pub fn band_centre(&self, index: usize) -> Option<f64> {
        self.band_at(index).map(|(centre, _, _)| centre)
    }

    /// Get the band width for bar rendering.
    #[must_use]
    pub fn band_width(&self) -> Option<f64> {
        self.band_at(0).map(|(_, width, _)| width)
    }

    /// Non-negative pixel distance between adjacent band centres on a
    /// categorical band scale, or `None` for non-band or empty scales.
    #[must_use]
    pub fn band_step(&self) -> Option<f64> {
        self.band_at(0).map(|(_, _, step)| step)
    }
}

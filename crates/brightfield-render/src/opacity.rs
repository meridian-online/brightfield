//! A plot's opacity scale: what its `opacityDomain`, `opacityRange` and
//! `opacityScale` make of a number on a mark's `opacity:`, `fillOpacity:` or
//! `strokeOpacity:` column, which share the one scale.
//!
//! The marks and the opacity legend read the one scale built here, a ramp of
//! one ink whose alpha is the opacity, so a value on the legend's ramp is as
//! clear as a mark drawn at that value.

use brightfield_spec::ast::{ParamNode, PlotNode, SpecValue};
use brightfield_spec::layout::{
    literal_attribute, read_ramp_settings, ColourMix, RampSettings, ScaleType,
};
use indexmap::IndexMap;

use crate::scale::{tunes, Ramp, RampCurve, Scale};

/// How many steps an opacity scale that steps is cut into when its
/// `opacityRange` lists no opacity for each.
pub const OPACITY_STEPS: usize = 5;

/// How an opacity scale runs between its ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpacityForm {
    /// Straight between the ends, or along the power or the symmetric
    /// logarithm `opacityScale` names.
    #[default]
    Linear,
    /// Along the logarithm (`opacityScale: log`).
    Log,
    /// In steps (`opacityScale: quantize`).
    Quantize,
}

/// What a plot writes of its opacity scale.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpacityScale {
    domain: Option<(f64, f64)>,
    alphas: Vec<f64>,
    form: OpacityForm,
    settings: RampSettings,
}

/// The numbers a plot's attribute `key` lists, as it stands now.
fn listed_numbers(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    key: &str,
) -> Option<Vec<f64>> {
    let SpecValue::Array(items) = literal_attribute(plot, params, key)? else {
        return None;
    };
    items
        .iter()
        .map(|item| match item {
            SpecValue::Integer(n) => Some(*n as f64),
            SpecValue::Float(f) if f.is_finite() => Some(*f),
            _ => None,
        })
        .collect()
}

impl OpacityScale {
    /// The opacity scale `plot` writes, a `$param` read as it stands now.
    ///
    /// The domain is `opacityDomain` when it is two numbers with the low one
    /// first. The opacities are `opacityRange` when it lists two numbers or
    /// more, turned round by `opacityReverse`. The form is `log` or `quantize`
    /// when `opacityScale` names one. The other settings are
    /// [`read_ramp_settings`]'s, and a domain on a scale in percent is written in
    /// percent.
    #[must_use]
    pub fn of_plot(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> Self {
        let settings = read_ramp_settings(plot, params, "opacity");
        let domain = listed_numbers(plot, params, "opacityDomain")
            .filter(|ends| ends.len() == 2 && ends[0] < ends[1])
            .map(|ends| settings.in_data((ends[0], ends[1])));
        let mut alphas = listed_numbers(plot, params, "opacityRange")
            .filter(|range| range.len() >= 2)
            .unwrap_or_default();
        if settings.reverse {
            if alphas.is_empty() {
                alphas = vec![0.0, 1.0];
            }
            alphas.reverse();
        }
        let form = match literal_attribute(plot, params, "opacityScale") {
            Some(SpecValue::String(name)) if name == "log" => OpacityForm::Log,
            Some(SpecValue::String(name)) if name == "quantize" => OpacityForm::Quantize,
            _ => OpacityForm::Linear,
        };
        Self {
            domain,
            alphas,
            form,
            settings,
        }
    }

    /// The two values the plot writes as clear and solid, when it writes them.
    #[must_use]
    pub fn domain(&self) -> Option<(f64, f64)> {
        self.domain
    }

    /// Whether the scale runs along the logarithm (`opacityScale: log`). The
    /// ends such a scale reads from a plot's rows are the smallest value above
    /// zero and the largest, since zero has no logarithm to start from.
    #[must_use]
    pub fn is_log(&self) -> bool {
        self.form == OpacityForm::Log
    }

    /// Whether the plot writes no opacities, no form and no setting of its own: a
    /// value is then as solid as it is far along the domain.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.alphas.is_empty() && self.form == OpacityForm::Linear && !tunes(&self.settings)
    }

    /// The scale over `ends`, as a ramp of `ink`: the colour a value maps to
    /// ([`Scale::map_continuous`]) is `ink` with its alpha multiplied by the
    /// value's opacity.
    ///
    /// The opacities run from the first of the plot's `opacityRange` to its
    /// last, and from 0 to 1 without one. A `log` scale whose low end is not
    /// above zero, or whose ends are one value, has no logarithm to run along
    /// and is drawn straight. A
    /// `quantize` scale whose range lists more than its two ends has a step
    /// for each opacity listed, and [`OPACITY_STEPS`] steps spread between the
    /// two ends otherwise.
    ///
    /// The plot's other settings then move the ends, name a power or a symmetric
    /// logarithm, and say whether a value past an end keeps the end's opacity,
    /// which it does unless `opacityClamp` is `false`. Steps take none of them.
    #[must_use]
    pub fn over(&self, ends: (f64, f64), ink: [f32; 4]) -> Scale {
        let (min, max) = ends;
        let at = |opacity: f64| {
            [
                ink[0],
                ink[1],
                ink[2],
                ink[3] * opacity.clamp(0.0, 1.0) as f32,
            ]
        };
        let stops: Vec<[f32; 4]> = if self.alphas.is_empty() {
            vec![at(0.0), at(1.0)]
        } else {
            self.alphas.iter().copied().map(at).collect()
        };
        if self.form != OpacityForm::Quantize && tunes(&self.settings) {
            let kind = match self.form {
                OpacityForm::Log if min > 0.0 && max > min => ScaleType::Log,
                OpacityForm::Log => ScaleType::Linear,
                _ => self.settings.curve().kind,
            };
            let clamp = self.settings.clamp != Some(false);
            let curve = RampCurve::of(&self.settings, kind, ends, clamp);
            return Scale::Ramp(Ramp {
                curve: curve.settled(&self.settings, false),
                unsettled: ends,
                stops,
                mix: ColourMix::Rgb,
            });
        }
        match self.form {
            OpacityForm::Log if min > 0.0 && max > min => Scale::LogSequential {
                domain_min: min,
                domain_max: max,
                stops,
            },
            OpacityForm::Quantize if stops.len() > 2 => Scale::Quantized {
                domain_min: min,
                domain_max: max,
                colours: stops,
            },
            OpacityForm::Quantize => Scale::quantized(min, max, &stops, OPACITY_STEPS),
            _ => Scale::Sequential {
                domain_min: min,
                domain_max: max,
                stops,
            },
        }
    }
}

//! Notes for the colour, opacity, radius and symbol scale settings a plot
//! writes and nothing in it acts on.

use brightfield_render::channel::Channel;
use brightfield_render::scale::{ColourOverride, Scale, ScaleSet};
use brightfield_spec::analysis::plot_legend_column;
use brightfield_spec::ast::{Component, PlotNode, SpecValue};
use brightfield_spec::layout::{
    density_in_pixels, literal_attribute, read_ramp_settings, refused_setting_warning, AxisFormat,
    RampSettings, ScaleType,
};
use brightfield_spec::vocab::LegendChannel;
use brightfield_spec::{ParseWarning, Spec};

/// The settings of a ramp that move it or its colours, by their endings.
const BENDS: [&str; 9] = [
    "Base",
    "Clamp",
    "Constant",
    "Exponent",
    "Interpolate",
    "Nice",
    "Reverse",
    "Symmetric",
    "Zero",
];

/// The warnings for a plot's colour, opacity, radius and symbol scale settings
/// that do nothing to what it draws: one on a chart with no such scale, one of
/// another kind of scale, and one that only a legend would show where there is
/// none. `legends` says whether a colour legend, and an opacity legend, could
/// be this plot's.
pub(super) fn inert_ramp_settings(
    plot: Option<&str>,
    node: &PlotNode,
    spec: &Spec,
    scales: &ScaleSet,
    colour: &ColourOverride,
    legends: [bool; 2],
) -> Vec<ParseWarning> {
    let mut out = Vec::new();
    for prefix in ["color", "opacity", "r"] {
        let settings = read_ramp_settings(node, &spec.params, prefix);
        let why = Why {
            node,
            spec,
            prefix,
            settings: &settings,
            legend: match prefix {
                "color" => legends[0],
                "opacity" => legends[1],
                _ => false,
            },
        };
        for ending in BENDS.into_iter().chain(["Percent", "TickFormat", "Label"]) {
            // The reversal and the title of a colour scale have rules of their
            // own. `rLabel` names the radius in a tip, and the tip's notes name it
            // where none shows it.
            if matches!((prefix, ending), ("color" | "r", "Label" | "Reverse")) {
                continue;
            }
            if !why.asks(ending) {
                continue;
            }
            let because = match prefix {
                "color" => why.colour(ending, scales, colour),
                "opacity" => why.opacity(ending),
                _ => why.radius(ending, scales.get(Channel::R).is_some()),
            };
            if let Some(because) = because {
                out.push(unused(&format!("{prefix}{ending}"), plot, because));
            }
        }
        if prefix == "color" && colour.categorical_only && fill_keeps_its_ramp(node, scales) {
            for ending in ["Domain", "Range"] {
                if why.asks(ending) {
                    let because = "on a density coloured by number";
                    out.push(unused(&format!("{prefix}{ending}"), plot, because));
                }
            }
        }
        if settings.curve().kind == ScaleType::Log {
            for (ending, because) in why.off_the_logarithm(scales, colour) {
                out.push(unused(&format!("{prefix}{ending}"), plot, because));
            }
        }
    }
    if read_ramp_settings(node, &spec.params, "symbol").identity {
        if scales.get(Channel::Symbol).is_none() {
            let because = "on a chart with no `symbol` column";
            out.push(unused("symbolScale", plot, because));
        } else {
            for key in ["symbolDomain", "symbolRange"] {
                if literal_attribute(node, &spec.params, key)
                    .is_some_and(|value| !matches!(value, SpecValue::Null))
                {
                    let because = "on a chart whose column names its shapes";
                    out.push(unused(key, plot, because));
                }
            }
        }
    }
    out
}

/// Whether the one colour scale drawn is the ramp along the `fill` of a density
/// that sizes or splits its cells, which takes no ends and no colours from the
/// plot.
fn fill_keeps_its_ramp(node: &PlotNode, scales: &ScaleSet) -> bool {
    let ramp = scales
        .get(Channel::Fill)
        .is_some_and(|scale| !matches!(scale, Scale::Colour { .. }));
    let density = node
        .items
        .iter()
        .any(|item| matches!(item, Component::Mark(mark) if density_in_pixels(mark)));
    ramp && density && scales.get(Channel::Stroke).is_none()
}

/// `value` as a number, where it is one.
fn number(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

fn unused(attribute: &str, plot: Option<&str>, because: &str) -> ParseWarning {
    ParseWarning::FrameSettingUnused {
        attribute: attribute.to_string(),
        plot: plot.map(str::to_string),
        because: because.to_string(),
    }
}

/// One scale's settings, and what a reason for passing one over is read from.
struct Why<'a> {
    node: &'a PlotNode,
    spec: &'a Spec,
    prefix: &'a str,
    settings: &'a RampSettings,
    /// Whether a legend could be drawn for the scale.
    legend: bool,
}

impl Why<'_> {
    fn written(&self, ending: &str) -> Option<&SpecValue> {
        let key = format!("{}{ending}", self.prefix);
        literal_attribute(self.node, &self.spec.params, &key)
            .filter(|value| !matches!(value, SpecValue::Null))
            .filter(|value| refused_setting_warning(&key, value).is_none())
            .filter(|value| ending != "Label" || matches!(value, SpecValue::String(_)))
    }

    /// Whether the plot asks for something under `ending`. A `false` asks for
    /// what the scale does without it, except for a clamp or an evening, which
    /// it turns off.
    fn asks(&self, ending: &str) -> bool {
        self.written(ending).is_some_and(|value| {
            matches!(ending, "Clamp" | "Symmetric") || !matches!(value, SpecValue::Bool(false))
        })
    }

    /// Whether the plot lists two colours or opacities or more.
    fn ranged(&self) -> bool {
        matches!(self.written("Range"), Some(SpecValue::Array(items)) if items.len() >= 2)
    }

    /// Why a setting of the scale's transform is passed over on a scale that
    /// runs along `kind`, about a pivot or not.
    fn off_kind(&self, ending: &str, kind: ScaleType, pivot: bool) -> Option<&'static str> {
        match ending {
            "Base" if kind != ScaleType::Log => Some("on a scale that is not `log`"),
            "Base" if self.settings.nice.is_none() && pivot => Some("without a rounding setting"),
            "Base" if self.settings.nice.is_none() && !self.legend => {
                Some("without a rounding setting or a legend to show it")
            }
            "Constant" if kind != ScaleType::Symlog => Some("on a scale that is not `symlog`"),
            "Exponent" if kind != ScaleType::Pow => Some("on a scale that is not `pow`"),
            "Zero" if kind == ScaleType::Log => Some("on a `log` scale"),
            "Zero" if pivot => Some("on a diverging scale"),
            "Symmetric" if !pivot => Some("on a scale that is not diverging"),
            _ => None,
        }
    }

    /// The two numbers the plot writes as the scale's domain, low then high: a
    /// list of names, or a word, is no such pair.
    fn ends(&self) -> Option<(f64, f64)> {
        let Some(SpecValue::Array(items)) = self.written("Domain") else {
            return None;
        };
        let [lo, hi] = items.as_slice() else {
            return None;
        };
        let (lo, hi) = (number(lo)?, number(hi)?);
        (lo < hi).then_some((lo, hi))
    }

    /// Whether the plot writes a number that a percent rescales.
    fn moved(&self) -> bool {
        self.ends().is_some()
            || ["Pivot", "Constant", "Nice"]
                .iter()
                .any(|ending| self.asks(ending))
    }

    /// What the plot writes that a scale along a logarithm has no place for, by
    /// the setting's ending: the scale itself where the column has no value
    /// above zero, and otherwise a pivot or a domain that reaches zero.
    fn off_the_logarithm(
        &self,
        scales: &ScaleSet,
        written: &ColourOverride,
    ) -> Vec<(&'static str, &'static str)> {
        let reaches_zero = self.ends().is_some_and(|(lo, _)| lo <= 0.0);
        let domain = ("Domain", "reaching zero or below on a `log` scale");
        match self.prefix {
            "color" => {
                let drawn = [Channel::Fill, Channel::Stroke].map(|channel| scales.get(channel));
                let reaches = |scale: &Scale| scale.domain_max().is_some_and(|high| high > 0.0);
                let along = |scale: &Scale| match scale {
                    Scale::LogSequential { .. } => reaches(scale),
                    Scale::Ramp(ramp) => ramp.curve.kind == ScaleType::Log && reaches(scale),
                    _ => false,
                };
                if drawn.into_iter().flatten().any(along) {
                    let pivot = self.written("Pivot").and_then(number);
                    let off = pivot.is_some_and(|pivot| pivot <= 0.0) && self.settings.diverging;
                    let pivot = ("Pivot", "at or below zero on a `log` scale");
                    // A straight or stepped scale beside it takes the written
                    // ends, where the marks leave them to the chart.
                    let taken = written.domain.is_some()
                        && [Channel::Fill, Channel::Stroke]
                            .into_iter()
                            .filter(|channel| {
                                !(written.categorical_only && *channel == Channel::Fill)
                            })
                            .filter_map(|channel| scales.get(channel))
                            .any(|scale| match scale {
                                Scale::Sequential { .. } | Scale::Quantized { .. } => true,
                                Scale::Ramp(ramp) => {
                                    ramp.curve.kind != ScaleType::Log && ramp.curve.pivot.is_none()
                                }
                                _ => false,
                            });
                    return [(off, pivot), (reaches_zero && !taken, domain)]
                        .into_iter()
                        .filter_map(|(off, note)| off.then_some(note))
                        .collect();
                }
                // A diverging scale is not drawn without a value above zero, which
                // leaves the values' own, and a plain one is drawn in one colour,
                // over no domain.
                let absent = |scale: &Scale| match scale {
                    Scale::Linear { .. } => scale.domain_max().is_some_and(|high| high <= 0.0),
                    Scale::LogSequential { .. } | Scale::Ramp(_) => !reaches(scale),
                    _ => false,
                };
                if drawn.into_iter().flatten().any(absent) {
                    let because = "as a logarithm of a column with no value above zero";
                    return vec![("Scale", because)];
                }
                Vec::new()
            }
            "opacity" if plot_legend_column(self.node, LegendChannel::Opacity).is_some() => {
                let because = "as `log` over a domain reaching zero or below";
                reaches_zero
                    .then_some(("Scale", because))
                    .into_iter()
                    .collect()
            }
            "r" if scales.get(Channel::R).is_some() => {
                reaches_zero.then_some(domain).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    /// Why a percent is passed over where no legend writes the values and no
    /// number is written in percent.
    fn percent(&self) -> Option<&'static str> {
        (!self.legend && !self.moved()).then_some("without a domain or a legend to show it")
    }

    /// Why a legend's own setting is passed over.
    fn on_legend(&self, ending: &str) -> Option<&'static str> {
        if !self.legend {
            return Some("on a chart with no legend for it");
        }
        let dated = matches!(self.settings.tick_format, Some(AxisFormat::Date(_)));
        (ending == "TickFormat" && dated).then_some("as a date format on a legend of numbers")
    }

    fn colour(
        &self,
        ending: &str,
        scales: &ScaleSet,
        written: &ColourOverride,
    ) -> Option<&'static str> {
        let drawn = [Channel::Fill, Channel::Stroke]
            .into_iter()
            .filter_map(|channel| Some((channel, scales.get(channel)?)));
        let mut why = None;
        for (channel, scale) in drawn {
            let because = self.on_scale(ending, channel, scale, written);
            // The legend that writes the values is the first scale's, so a second
            // one acts on a percent by the numbers the plot writes in it.
            let because = match ending {
                "Percent" if why.is_some() && !self.moved() => why,
                _ => because,
            };
            if because.is_none() || ending == "TickFormat" {
                return because;
            }
            why = why.or(because);
        }
        why.or(Some("on a chart with no colour scale"))
    }

    /// Why a colour setting is passed over by the scale drawn on `channel`.
    fn on_scale(
        &self,
        ending: &str,
        channel: Channel,
        scale: &Scale,
        written: &ColourOverride,
    ) -> Option<&'static str> {
        let (kind, pivot) = match scale {
            Scale::Colour { .. } => return Some("on a colour scale of names"),
            Scale::Quantized { .. } | Scale::Quantile { .. } if BENDS.contains(&ending) => {
                return Some("on a colour scale in steps");
            }
            Scale::Quantized { .. } | Scale::Quantile { .. } | Scale::Sequential { .. } => {
                (ScaleType::Linear, false)
            }
            Scale::Diverging { .. } => (ScaleType::Linear, true),
            Scale::LogSequential { .. } => (ScaleType::Log, false),
            Scale::Ramp(ramp) => (ramp.curve.kind, ramp.curve.pivot.is_some()),
            _ => return Some("on a chart with no colour scale"),
        };
        match ending {
            "Percent" => return self.percent(),
            "TickFormat" => return self.on_legend(ending),
            _ => {}
        }
        // A fill that keeps the colours its marks give it, whatever the plot
        // lists: a choropleth's, which is bent, and a cell's, which is not.
        let keeps = channel == Channel::Fill && written.categorical_only;
        if written.ramp != *self.settings || (keeps && !written.bends_fill) {
            return Some("with the marks this chart draws");
        }
        let coloured = !keeps && written.range.as_ref().is_some_and(|r| r.len() >= 2);
        // The plot's list names colours, and these marks do not take them.
        let listed = || {
            let plot = ColourOverride::of_plot(self.node, &self.spec.params);
            plot.range.is_some_and(|r| r.len() >= 2)
        };
        let no_colours = if written.categorical_only && listed() {
            "with the marks this chart draws"
        } else {
            "without a `colorRange`"
        };
        match ending {
            "Clamp" if self.settings.clamp == Some(false) && !coloured => Some(no_colours),
            "Interpolate" if self.settings.mix.is_none() => {
                Some("as `number`, which mixes no colours")
            }
            "Interpolate" if !coloured => Some(no_colours),
            _ => self.off_kind(ending, kind, pivot),
        }
    }

    fn opacity(&self, ending: &str) -> Option<&'static str> {
        if plot_legend_column(self.node, LegendChannel::Opacity).is_none() {
            return Some("on a chart with no opacity column");
        }
        let steps = matches!(self.written("Scale"), Some(SpecValue::String(s)) if s == "quantize");
        match ending {
            "Percent" => self.percent(),
            "TickFormat" | "Label" => self.on_legend(ending),
            "Reverse" => None,
            _ if steps => Some("on an opacity scale in steps"),
            "Clamp" if self.settings.clamp == Some(false) && !self.ranged() => {
                Some("without an `opacityRange`")
            }
            _ => self.off_kind(ending, self.settings.curve().kind, false),
        }
    }

    fn radius(&self, ending: &str, sized: bool) -> Option<&'static str> {
        if !sized {
            return Some("on a chart with no `r` column");
        }
        if self.settings.identity {
            return Some("on a scale that draws each value as its own radius");
        }
        match ending {
            "Percent" => self.percent(),
            _ => self.off_kind(ending, self.settings.curve().kind, false),
        }
    }
}

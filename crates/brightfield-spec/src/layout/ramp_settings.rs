//! What a plot writes for its colour, opacity and radius scales beside their
//! ends and their range.
//!
//! The transform and its numbers are read by [`read_scale_settings`], as an
//! axis's are. This module reads what only these scales take in this form: an
//! end carried to zero or to a round number, a direction, how a diverging scale
//! is evened about its pivot, how the colours of a range are mixed, and how the
//! legend writes its values.

use indexmap::IndexMap;

use crate::ast::{ParamNode, PlotNode, SpecValue};

use super::{
    literal_attribute, read_scale_settings, read_tick_format, scale_setting_needs, AxisFormat,
    ScaleCurve, ScaleReading, ScaleSettings, ScaleType, TickFormatReading, DRAWN_COLOUR_SCALES,
    MAX_TICK_COUNT,
};

/// The steps a scale's ends are rounded to when `{prefix}Nice` is `true`, as in
/// Observable Plot.
const NICE_STEPS: usize = 10;

/// How the colours of a `colorRange` are mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColourMix {
    /// By red, green and blue.
    #[default]
    Rgb,
    /// By hue, saturation and lightness, round the shorter side of the hues.
    Hsl,
    /// By hue, chroma and lightness, round the shorter side of the hues.
    Hcl,
    /// By lightness and the two opponent colours.
    Lab,
}

impl ColourMix {
    /// The mix `name` names; `None` for any other name.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        match name {
            "rgb" => Some(Self::Rgb),
            "hsl" => Some(Self::Hsl),
            "hcl" => Some(Self::Hcl),
            "lab" => Some(Self::Lab),
            _ => None,
        }
    }
}

/// What a plot writes for its colour, opacity or radius scale. A setting it left
/// out, or wrote as a value [`ramp_setting_needs`] refuses, is `None` or `false`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RampSettings {
    /// The transform and its numbers. A `diverging-log` colour scale reads as
    /// `log` here.
    pub scale: ScaleSettings,
    /// The scale runs about a pivot: `{prefix}Scale` is `diverging`, or one of
    /// the names that start with it.
    pub diverging: bool,
    /// `{prefix}Scale` is `linear`, which a radius scale does not run along
    /// until it is named.
    pub linear: bool,
    /// The values are what is drawn, with no scale between: `{prefix}Scale` is
    /// `identity` or `null`.
    pub identity: bool,
    /// `{prefix}Clamp`, as written.
    pub clamp: Option<bool>,
    /// `{prefix}Zero`.
    pub zero: bool,
    /// The steps `{prefix}Nice` rounds the ends to. `true` is ten, and one on a
    /// diverging scale, where Observable Plot hands `true` on as the count.
    pub nice: Option<usize>,
    /// `{prefix}Reverse`.
    pub reverse: bool,
    /// `{prefix}Symmetric`, as written.
    pub symmetric: Option<bool>,
    /// `{prefix}Interpolate`.
    pub mix: Option<ColourMix>,
    /// `{prefix}TickFormat`.
    pub tick_format: Option<AxisFormat>,
}

impl RampSettings {
    /// The transform with the numbers written for it, over the data's numbers.
    #[must_use]
    pub fn curve(&self) -> ScaleCurve {
        self.scale.curve()
    }

    /// How many times the data's numbers the written ones are: a hundred on a
    /// scale in percent.
    #[must_use]
    pub fn shown(&self) -> f64 {
        if self.scale.percent {
            100.0
        } else {
            1.0
        }
    }

    /// A pair written for the scale's domain, in the data's numbers.
    #[must_use]
    pub fn in_data(&self, (lo, hi): (f64, f64)) -> (f64, f64) {
        (lo / self.shown(), hi / self.shown())
    }
}

/// The endings [`ramp_setting`] takes off a name, and the scales that have each.
const ENDINGS: [(&str, &[&str]); 12] = [
    ("Base", &["color", "opacity", "r"]),
    ("Clamp", &["color", "opacity", "r"]),
    ("Constant", &["color", "opacity", "r"]),
    ("Exponent", &["color", "opacity", "r"]),
    ("Interpolate", &["color"]),
    ("Nice", &["color", "opacity", "r"]),
    ("Percent", &["color", "opacity", "r"]),
    ("Reverse", &["opacity"]),
    ("Scale", &["opacity", "r", "symbol"]),
    ("Symmetric", &["color"]),
    ("TickFormat", &["color", "opacity"]),
    ("Zero", &["color", "opacity", "r"]),
];

/// The scale a plot attribute sets (`color`, `opacity`, `r` or `symbol`) and
/// the setting it names there, by its ending; `None` for another name.
/// `colorScale` and `colorReverse` are judged with the rest of a plot's colour
/// keys.
#[must_use]
pub fn ramp_setting(key: &str) -> Option<(&'static str, &'static str)> {
    ENDINGS.iter().find_map(|(ending, scales)| {
        let prefix = key.strip_suffix(ending)?;
        let scale = scales.iter().find(|scale| **scale == prefix)?;
        Some((*scale, *ending))
    })
}

fn steps(value: &SpecValue) -> Option<usize> {
    match value {
        SpecValue::Bool(true) => Some(NICE_STEPS),
        SpecValue::Integer(n) => usize::try_from(*n)
            .ok()
            .filter(|n| (1..=MAX_TICK_COUNT).contains(n)),
        _ => None,
    }
}

/// What `setting` takes on `scale`, one of [`ramp_setting`]'s, when `value` is
/// something else; `None` when `value` is read. A `null` is the key left out.
/// A tick format has a judge of its own, [`read_tick_format`].
#[must_use]
pub fn ramp_setting_needs(scale: &str, setting: &str, value: &SpecValue) -> Option<&'static str> {
    if matches!(value, SpecValue::Null) {
        return None;
    }
    let (taken, needs) = match setting {
        "Nice" => (
            steps(value).is_some() || matches!(value, SpecValue::Bool(false)),
            "true, false or a count of steps",
        ),
        "Zero" | "Reverse" | "Symmetric" => (matches!(value, SpecValue::Bool(_)), "true or false"),
        "Interpolate" => (
            matches!(value, SpecValue::String(name) if name == "number" || ColourMix::from_wire(name).is_some()),
            "`rgb`, `hsl`, `hcl` or `lab`",
        ),
        "Scale" if scale == "symbol" => (
            matches!(value, SpecValue::String(name) if name == "ordinal" || name == "identity"),
            "`ordinal` or `identity`",
        ),
        "Scale" if scale == "opacity" => (
            matches!(value, SpecValue::String(name) if name == "quantize" || ScaleType::from_wire(name).is_some()),
            "`linear`, `pow`, `sqrt`, `log`, `symlog` or `quantize`",
        ),
        "Scale" => (
            matches!(value, SpecValue::String(name) if name == "identity" || ScaleType::from_wire(name).is_some()),
            "`linear`, `pow`, `sqrt`, `log`, `symlog` or `identity`",
        ),
        "TickFormat" => return None,
        _ => return scale_setting_needs(setting, value),
    };
    (!taken).then_some(needs)
}

/// Read what `plot` writes for the scale named by `prefix` (`"color"`,
/// `"opacity"` or `"r"`), a `$param` through the value it holds.
#[must_use]
pub fn read_ramp_settings(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    prefix: &str,
) -> RampSettings {
    let written = |ending: &str| literal_attribute(plot, params, &format!("{prefix}{ending}"));
    let read = |setting: &str| {
        written(setting).filter(|value| ramp_setting_needs(prefix, setting, value).is_none())
    };
    let switch = |setting: &str| match read(setting) {
        Some(SpecValue::Bool(on)) => Some(*on),
        _ => None,
    };
    let mut scale = read_scale_settings(plot, params, prefix);
    // A colour scale alone diverges.
    if let Some(name) = scale
        .scale
        .undrawn()
        .filter(|_| prefix == "color")
        .and_then(|name| name.strip_prefix("diverging-"))
    {
        scale.scale = ScaleReading::of_name(name);
    }
    if prefix != "color" && scale.scale.undrawn().is_some() {
        scale.scale = ScaleReading::Default;
    }
    let named = match written("Scale") {
        Some(SpecValue::String(name)) => name.as_str(),
        Some(SpecValue::Null) => "identity",
        _ => "",
    };
    let diverging =
        prefix == "color" && named.starts_with("diverging") && DRAWN_COLOUR_SCALES.contains(&named);
    RampSettings {
        scale,
        diverging,
        linear: named == "linear",
        identity: named == "identity",
        clamp: switch("Clamp"),
        zero: switch("Zero") == Some(true),
        nice: read("Nice").and_then(|value| match value {
            SpecValue::Bool(true) if diverging => Some(1),
            value => steps(value),
        }),
        reverse: switch("Reverse") == Some(true),
        symmetric: switch("Symmetric"),
        mix: match read("Interpolate") {
            Some(SpecValue::String(name)) => ColourMix::from_wire(name),
            _ => None,
        },
        tick_format: match written("TickFormat").map(read_tick_format) {
            Some(TickFormatReading::Format(format)) => Some(format),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::collect_plot_nodes;
    use crate::{parse_spec, Format, ParseWarning};

    fn parsed(attrs: &str) -> (crate::Spec, Vec<ParseWarning>) {
        let text = format!(
            "params: {{ c: false, bad: hello }}\nplot:\n- {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n{attrs}"
        );
        let out = parse_spec(&text, Format::Yaml).expect("the spec parses");
        (out.spec, out.warnings)
    }

    fn read(attrs: &str, prefix: &str) -> RampSettings {
        let (spec, _) = parsed(attrs);
        read_ramp_settings(collect_plot_nodes(&spec)[0].1, &spec.params, prefix)
    }

    #[test]
    fn each_setting_is_read_for_the_scale_its_prefix_names() {
        let attrs = "colorScale: diverging-symlog\ncolorConstant: 20\ncolorPercent: true\n\
                     colorClamp: $c\ncolorZero: true\ncolorNice: 4\ncolorSymmetric: false\n\
                     colorInterpolate: lab\ncolorTickFormat: +f\n";
        let colour = read(attrs, "color");
        assert_eq!(colour.scale.scale, ScaleReading::Set(ScaleType::Symlog));
        assert!(colour.diverging && !colour.linear);
        assert_eq!(colour.curve().constant, 0.2);
        assert_eq!(colour.in_data((10.0, 50.0)), (0.1, 0.5));
        assert_eq!((colour.clamp, colour.zero), (Some(false), true));
        assert_eq!((colour.nice, colour.symmetric), (Some(4), Some(false)));
        assert_eq!(colour.mix, Some(ColourMix::Lab));
        assert!(colour.tick_format.is_some());
        assert_eq!(read(attrs, "opacity"), RampSettings::default());
        assert!(read("opacityReverse: true\n", "opacity").reverse);
        assert_eq!(read("rNice: true\n", "r").nice, Some(10));
        let diverging = read("colorScale: diverging\ncolorNice: true\n", "color");
        assert_eq!(diverging.nice, Some(1));
        assert!(read("rScale: linear\n", "r").linear);
        for (prefix, asks) in [
            ("r", "rScale: diverging-pow\n"),
            ("opacity", "opacityScale: diverging-log\n"),
        ] {
            assert_eq!(read(asks, prefix), RampSettings::default(), "{asks}");
        }
        for asks in ["rScale: identity\n", "rScale: null\n"] {
            assert!(read(asks, "r").identity, "{asks}");
        }
    }

    #[test]
    fn a_value_a_setting_does_not_take_is_named_and_not_read() {
        for (attrs, key) in [
            ("colorNice: 0", "colorNice"),
            ("colorNice: week", "colorNice"),
            ("opacityZero: 3", "opacityZero"),
            ("colorInterpolate: oklab", "colorInterpolate"),
            ("colorSymmetric: $bad", "colorSymmetric"),
            ("rClamp: $bad", "rClamp"),
            ("rBase: 1", "rBase"),
            ("opacityReverse: up", "opacityReverse"),
            ("rScale: band", "rScale"),
            ("rScale: diverging-pow", "rScale"),
            ("opacityScale: diverging-log", "opacityScale"),
            ("opacityScale: $bad", "opacityScale"),
            ("symbolScale: log", "symbolScale"),
        ] {
            let (spec, mut said) = parsed(&format!("{attrs}\n"));
            let plot = collect_plot_nodes(&spec)[0].1;
            said.extend(crate::layout::param_held_axis_warnings(plot, &spec.params));
            let named: Vec<_> = said
                .iter()
                .filter(|w| {
                    matches!(w, ParseWarning::InvalidScaleSetting { attribute, .. } if attribute == key)
                })
                .collect();
            assert_eq!(named.len(), 1, "{attrs}: {said:?}");
            for prefix in ["color", "opacity", "r"] {
                let read = read_ramp_settings(plot, &spec.params, prefix);
                assert_eq!(read, RampSettings::default(), "{attrs}");
            }
        }
        let (_, said) = parsed("colorTickFormat: nonsense\n");
        assert!(
            said.iter().any(|w| matches!(w, ParseWarning::InvalidTickFormat { attribute, .. } if attribute == "colorTickFormat")),
            "{said:?}"
        );
    }

    #[test]
    fn a_name_is_taken_apart_into_its_scale_and_its_setting() {
        assert_eq!(ramp_setting("colorZero"), Some(("color", "Zero")));
        assert_eq!(ramp_setting("rBase"), Some(("r", "Base")));
        for name in ["rReverse", "xZero", "lengthClamp", "colorReverse", "Zero"] {
            assert_eq!(ramp_setting(name), None, "{name}");
        }
    }
}

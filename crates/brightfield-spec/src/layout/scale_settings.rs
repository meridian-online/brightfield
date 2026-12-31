//! Every setting a plot writes for one scale, read together.
//!
//! Mosaic names a scale's settings by a prefix, so `xClamp` and `yClamp` are
//! one setting on two scales. [`read_scale_settings`] takes the prefix and
//! reads the family, and a reader asks for what it draws. An axis's domain,
//! `zero`, `nice` and `reverse` are read in `axis.rs`.

use indexmap::IndexMap;

use crate::ast::{ParamNode, PlotNode, SpecValue};

use super::axis_settings::split_axis;
use super::facet_settings::FACET_SCALE_SETTINGS;
use super::{literal_attribute, read_domains_in, DomainReading, PlotAxis, ScaleReading, ScaleType};

/// The numbers and shape of the transform a continuous scale applies.
///
/// The renderer maps through it and the lowerers cut bins in its space, so a
/// bar stands on the edge its rows were counted to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaleCurve {
    /// Which transform.
    pub kind: ScaleType,
    /// The base of a `log` scale, 10 unless the plot writes one.
    pub base: f64,
    /// The constant of a `symlog` scale over the data's numbers, 1 unless the
    /// plot writes one. A value well below it is placed as a linear scale places
    /// it.
    pub constant: f64,
    /// The exponent of a `pow` scale, 1 unless the plot writes one; one half on
    /// a `sqrt` scale whatever the plot writes, as in Observable Plot.
    pub exponent: f64,
}

impl ScaleCurve {
    /// `kind` with no numbers written.
    #[must_use]
    pub fn of(kind: ScaleType) -> Self {
        Self {
            kind,
            base: 10.0,
            constant: 1.0,
            exponent: if kind == ScaleType::Sqrt { 0.5 } else { 1.0 },
        }
    }
}

impl Default for ScaleCurve {
    fn default() -> Self {
        Self::of(ScaleType::Linear)
    }
}

impl From<ScaleType> for ScaleCurve {
    fn from(kind: ScaleType) -> Self {
        Self::of(kind)
    }
}

/// The curve of each positional axis of a plot.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlotCurves {
    /// The x axis's curve.
    pub x: ScaleCurve,
    /// The y axis's curve.
    pub y: ScaleCurve,
}

impl PlotCurves {
    /// The curve on one axis.
    #[must_use]
    pub fn axis(self, axis: PlotAxis) -> ScaleCurve {
        match axis {
            PlotAxis::X => self.x,
            PlotAxis::Y => self.y,
        }
    }
}

/// What a plot wrote for one scale. A setting it left out, or wrote as a value
/// [`scale_setting_needs`] refuses, is `None`, `false` or the default.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScaleSettings {
    /// `{prefix}Scale`.
    pub scale: ScaleReading,
    /// `{prefix}Range` as two numbers, in the order written.
    pub range: Option<(f64, f64)>,
    /// `{prefix}Clamp`.
    pub clamp: bool,
    /// `{prefix}Round`.
    pub round: bool,
    /// `{prefix}Percent`.
    pub percent: bool,
    /// `{prefix}Base`.
    pub base: Option<f64>,
    /// `{prefix}Constant`.
    pub constant: Option<f64>,
    /// `{prefix}Exponent`.
    pub exponent: Option<f64>,
    /// `{prefix}Padding`, or the plot's `padding`.
    pub padding: Option<f64>,
    /// `{prefix}PaddingInner`.
    pub padding_inner: Option<f64>,
    /// `{prefix}PaddingOuter`.
    pub padding_outer: Option<f64>,
    /// `{prefix}Align`, or the plot's `align`.
    pub align: Option<f64>,
}

impl ScaleSettings {
    /// The transform with the numbers written for it, over the data's numbers.
    ///
    /// A symlog constant is written for the numbers the axis shows, which are a
    /// hundred times the data's on a percent axis, so there it is a hundredth of
    /// what is written. A base and an exponent bend either set of numbers alike.
    ///
    /// The powers of a base below one are those of its inverse, which is given
    /// for it, so that a greater value has a greater logarithm.
    #[must_use]
    pub fn curve(&self) -> ScaleCurve {
        let plain = ScaleCurve::of(self.scale.scale());
        let shown = if self.percent { 100.0 } else { 1.0 };
        ScaleCurve {
            kind: plain.kind,
            base: match self.base.unwrap_or(plain.base) {
                base if base < 1.0 => base.recip(),
                base => base,
            },
            constant: self.constant.unwrap_or(plain.constant) / shown,
            exponent: match plain.kind {
                ScaleType::Sqrt => plain.exponent,
                _ => self.exponent.unwrap_or(plain.exponent),
            },
        }
    }

    /// Whether the plot writes any of the settings that space bands.
    #[must_use]
    pub fn spaces_bands(&self) -> bool {
        self.round
            || [
                self.padding,
                self.padding_inner,
                self.padding_outer,
                self.align,
            ]
            .iter()
            .any(Option::is_some)
    }
}

/// The endings of the settings [`scale_setting_needs`] judges.
const SETTINGS: [&str; 11] = [
    "Range",
    "Clamp",
    "Round",
    "Percent",
    "Base",
    "Constant",
    "Exponent",
    "Padding",
    "PaddingInner",
    "PaddingOuter",
    "Align",
];

/// The setting a plot attribute names on a positional scale, by its ending:
/// `Clamp` for `xClamp`, and `Padding` for `fxPadding`. The plot-wide `padding` and `align` are `Padding` and `Align`.
/// `None` for any other key.
#[must_use]
pub fn positional_scale_setting(key: &str) -> Option<&'static str> {
    match key {
        "padding" => return Some("Padding"),
        "align" => return Some("Align"),
        _ => {}
    }
    let (axis, ending) = split_axis(key)?;
    let settings = if axis.len() == 1 {
        SETTINGS.as_slice()
    } else {
        FACET_SCALE_SETTINGS.as_slice()
    };
    settings.iter().find(|s| **s == ending).copied()
}

fn number(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(i) => Some(*i as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

fn pair(value: &SpecValue) -> Option<(f64, f64)> {
    match value {
        SpecValue::Array(items) => match items.as_slice() {
            [a, b] => Some((number(a)?, number(b)?)),
            _ => None,
        },
        _ => None,
    }
}

/// What `setting` takes, when `value` is something else; `None` when `value` is
/// read. It is the one judge: the settings are read through it and a refused
/// value is named from it.
///
/// `Fixed` at a range is read: it keeps the range the plot already has, as
/// leaving the key out does. A `null` is the key left out.
#[must_use]
pub fn scale_setting_needs(setting: &str, value: &SpecValue) -> Option<&'static str> {
    if matches!(value, SpecValue::Null) {
        return None;
    }
    let (taken, needs) = match setting {
        "Range" => (
            pair(value).is_some() || matches!(value, SpecValue::String(s) if s == "Fixed"),
            "two numbers",
        ),
        "Clamp" | "Round" | "Percent" => (matches!(value, SpecValue::Bool(_)), "true or false"),
        "Base" => (
            number(value).is_some_and(|n| n > 0.0 && n != 1.0),
            "a number above zero other than 1",
        ),
        "Constant" | "Exponent" => (
            number(value).is_some_and(|n| n > 0.0),
            "a number above zero",
        ),
        _ => (number(value).is_some(), "a number"),
    };
    (!taken).then_some(needs)
}

/// Read what `plot` writes for the scale named by `prefix` (`"x"`, `"y"`, `"fx"`,
/// `"fy"`), a
/// `$param` through the value it holds.
#[must_use]
pub fn read_scale_settings(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    prefix: &str,
) -> ScaleSettings {
    let written = |ending: &str| literal_attribute(plot, params, &format!("{prefix}{ending}"));
    let read = |setting: &str| {
        written(setting).filter(|value| scale_setting_needs(setting, value).is_none())
    };
    let of_plot = |key: &str| literal_attribute(plot, params, key).and_then(number);
    let on = |setting: &str| matches!(read(setting), Some(SpecValue::Bool(true)));
    let of = |setting: &str| read(setting).and_then(number);
    ScaleSettings {
        scale: match written("Scale") {
            Some(SpecValue::String(name)) => ScaleReading::of_name(name),
            _ => ScaleReading::Default,
        },
        range: read("Range").and_then(pair),
        clamp: on("Clamp"),
        round: on("Round"),
        percent: on("Percent"),
        base: of("Base"),
        constant: of("Constant"),
        exponent: of("Exponent"),
        padding: of("Padding").or_else(|| of_plot("padding")),
        padding_inner: of("PaddingInner"),
        padding_outer: of("PaddingOuter"),
        align: of("Align").or_else(|| of_plot("align")),
    }
}

/// The curve of each positional axis `plot` draws with.
#[must_use]
pub fn resolve_plot_curves_in(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> PlotCurves {
    PlotCurves {
        x: read_scale_settings(plot, params, "x").curve(),
        y: read_scale_settings(plot, params, "y").curve(),
    }
}

/// [`read_domains_in`] in the data's own numbers. A percent axis is written in
/// percent, so `[0, 50]` beside `xPercent: true` runs over the data's 0 to 0.5.
/// The two categories of a band of numbers are not in percent and are read from
/// [`read_domains_in`].
#[must_use]
pub fn data_domains_in(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> super::DomainReadings {
    let mut domains = read_domains_in(plot, params);
    for (prefix, reading) in [("x", &mut domains.x), ("y", &mut domains.y)] {
        if let DomainReading::Ends { lo, hi, .. } = reading {
            if read_scale_settings(plot, params, prefix).percent {
                *lo /= 100.0;
                *hi /= 100.0;
            }
        }
    }
    domains
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_spec, Format, ParseWarning};

    fn parsed(attrs: &str) -> (crate::Spec, Vec<ParseWarning>) {
        let yaml = format!(
            "data: {{ t: {{ file: t.csv }} }}\nparams: {{ c: true, e: 3, bad: hello }}\nplot:\n- {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n{attrs}"
        );
        let out = parse_spec(&yaml, Format::Yaml).expect("the spec parses");
        (out.spec, out.warnings)
    }

    fn read(attrs: &str, prefix: &str) -> ScaleSettings {
        let (spec, _) = parsed(attrs);
        let plots = crate::layout::collect_plot_nodes(&spec);
        read_scale_settings(plots[0].1, &spec.params, prefix)
    }

    #[test]
    fn each_setting_is_read_for_the_scale_its_prefix_names() {
        let attrs = "xScale: pow\nxRange: [300, 40]\nxClamp: true\nxRound: true\nxPercent: true\nxBase: 2\nxConstant: 5\nxExponent: 3\nxPadding: 0.2\nxPaddingInner: 0.3\nxPaddingOuter: 0.4\nxAlign: 0\n";
        let x = read(attrs, "x");
        assert_eq!(
            x,
            ScaleSettings {
                scale: ScaleReading::Set(ScaleType::Pow),
                range: Some((300.0, 40.0)),
                clamp: true,
                round: true,
                percent: true,
                base: Some(2.0),
                constant: Some(5.0),
                exponent: Some(3.0),
                padding: Some(0.2),
                padding_inner: Some(0.3),
                padding_outer: Some(0.4),
                align: Some(0.0),
            }
        );
        assert_eq!(read(attrs, "y"), ScaleSettings::default());
        assert_eq!(read(&attrs.replace('x', "y"), "y").range, x.range);
    }

    #[test]
    fn the_plots_padding_and_align_stand_where_a_scale_writes_none() {
        let attrs = "padding: 0.4\nalign: 1\nyPadding: 0.1\n";
        assert_eq!(read(attrs, "x").padding, Some(0.4));
        assert_eq!(read(attrs, "y").padding, Some(0.1));
        assert_eq!(read(attrs, "y").align, Some(1.0));
    }

    #[test]
    fn a_sqrt_scale_is_a_half_power_whatever_exponent_is_written() {
        assert_eq!(
            read("xScale: sqrt\nxExponent: 3\n", "x").curve().exponent,
            0.5
        );
        assert_eq!(
            read("xScale: pow\nxExponent: 3\n", "x").curve().exponent,
            3.0
        );
        assert_eq!(read("xScale: pow\n", "x").curve().exponent, 1.0);
        assert_eq!(read("xScale: log\n", "x").curve().base, 10.0);
        assert_eq!(read("xScale: log\nxBase: 0.25\n", "x").curve().base, 4.0);
    }

    /// The constant is written for the numbers the axis shows.
    #[test]
    fn a_symlog_constant_is_over_the_datas_numbers_on_a_percent_axis() {
        let constant = |attrs: &str| read(attrs, "x").curve().constant;
        assert_eq!(constant("xScale: symlog\nxConstant: 5\n"), 5.0);
        assert_eq!(
            constant("xScale: symlog\nxConstant: 5\nxPercent: true\n"),
            0.05
        );
        assert_eq!(constant("xScale: symlog\nxPercent: true\n"), 0.01);
    }

    #[test]
    fn a_setting_is_read_through_the_param_that_holds_it() {
        let x = read("xClamp: $c\nxExponent: $e\n", "x");
        assert!(x.clamp);
        assert_eq!(x.exponent, Some(3.0));
    }

    #[test]
    fn a_value_no_setting_takes_is_named_and_leaves_the_scale_as_it_was() {
        for (written, needs) in [
            ("xRange: [1]", "two numbers"),
            ("xRange: [0, wide]", "two numbers"),
            ("yClamp: 1", "true or false"),
            ("xBase: 1", "a number above zero other than 1"),
            ("xConstant: 0", "a number above zero"),
            ("xExponent: -2", "a number above zero"),
            ("padding: wide", "a number"),
        ] {
            let (spec, warnings) = parsed(&format!("{written}\n"));
            let attribute = written.split(':').next().expect("a key");
            assert!(
                warnings.iter().any(|w| matches!(w,
                    ParseWarning::InvalidScaleSetting { attribute: a, needs: n, .. }
                        if a == attribute && n == needs)),
                "`{written}` is named: {warnings:?}"
            );
            let plots = crate::layout::collect_plot_nodes(&spec);
            for prefix in ["x", "y"] {
                assert_eq!(
                    read_scale_settings(plots[0].1, &spec.params, prefix),
                    ScaleSettings::default(),
                    "{written}"
                );
            }
        }
        for read in [
            "xRange: Fixed",
            "xRange: [9, 1]",
            "xClamp: false",
            "xBase: null",
        ] {
            let (_, warnings) = parsed(&format!("{read}\n"));
            assert!(warnings.is_empty(), "`{read}` says nothing: {warnings:?}");
        }
    }

    #[test]
    fn a_refused_value_is_named_once_under_plot_defaults_and_through_a_param() {
        let (_, warnings) = parsed("plotDefaults: { xClamp: 1 }\n");
        assert_eq!(
            warnings
                .iter()
                .filter(|w| matches!(w, ParseWarning::InvalidScaleSetting { .. }))
                .count(),
            1
        );
        let (spec, _) = parsed("xClamp: $bad\n");
        let plots = crate::layout::collect_plot_nodes(&spec);
        let held = crate::layout::param_held_axis_warnings(plots[0].1, &spec.params);
        assert!(matches!(
            held.as_slice(),
            [ParseWarning::InvalidScaleSetting { attribute, value, .. }]
                if attribute == "xClamp" && value == "hello"
        ));
    }

    #[test]
    fn a_percent_axis_writes_its_domain_in_percent() {
        let (spec, _) = parsed("xPercent: true\nxyDomain: [0, 50]\n");
        let plots = crate::layout::collect_plot_nodes(&spec);
        let domains = data_domains_in(plots[0].1, &spec.params);
        assert_eq!(domains.x.ends(), Some((0.0, 0.5)));
        assert_eq!(domains.y.ends(), Some((0.0, 50.0)));
    }
}

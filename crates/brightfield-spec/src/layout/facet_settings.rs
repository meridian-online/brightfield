//! What a plot writes for its small charts: the names beside their columns and
//! rows, how the panels are spaced and ordered, and the margins they keep.
//!
//! `fx` is the scale of the columns and `fy` that of the rows. Each takes the
//! settings of an axis ([`read_axis_settings`]) and of a scale of bands
//! ([`read_scale_settings`]) under its own prefix, so `fxTickSize` is read as
//! `xTickSize` is.

use indexmap::IndexMap;

use crate::ast::{ParamNode, PlotNode, SpecValue};

use super::{
    axis_reverse_switch, declared_plot_size, literal_attribute, read_axis_settings,
    read_scale_settings, AxisSettings, AxisTitle, FrameSides, ScaleSettings, DEFAULT_PLOT_HEIGHT,
    DEFAULT_PLOT_WIDTH,
};

/// One value a plot lists for its panels.
#[derive(Debug, Clone, PartialEq)]
pub enum FacetValue {
    /// A number.
    Number(f64),
    /// Text, a date or a true or false, as written.
    Text(String),
    /// `null`: the rows with no value.
    Missing,
}

/// What a plot writes for the columns of its small charts, or for their rows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FacetSideSettings {
    /// The names, their ticks, their title and the lines at their middles.
    pub axis: AxisSettings,
    /// How the panels are spaced.
    pub scale: ScaleSettings,
    /// The panels listed, in the order written; `None` for one for each value
    /// the rows hold. `Fixed` is read by `resolve_fixed_domains`.
    pub panels: Option<Vec<FacetValue>>,
    /// Whether they run the other way.
    pub reverse: bool,
    /// The pixels kept clear before the first panel and after the last.
    pub inset: (f64, f64),
    /// Where the panels run from and to, when the plot writes it: shares of the
    /// plot's declared width or height, so a plot drawn larger or smaller than
    /// it declares keeps the picture the pixels describe.
    pub range: Option<(f64, f64)>,
}

impl FacetSideSettings {
    /// Whether the settings ask for gridlines. Small charts have none unless
    /// the plot asks.
    #[must_use]
    pub fn draws_grid(&self) -> bool {
        self.axis.grid == Some(true)
    }

    /// The title written beside the names. One left to be worked out is not
    /// drawn: the names are the values themselves.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        match &self.axis.label {
            AxisTitle::Override(text) => Some(text),
            _ => None,
        }
    }
}

/// What a plot writes for its small charts.
#[derive(Debug, Clone, PartialEq)]
pub struct FacetSettings {
    /// The columns, `fx`.
    pub x: FacetSideSettings,
    /// The rows, `fy`.
    pub y: FacetSideSettings,
    /// The least margin on each side of the panels as a whole, 0 where none is
    /// written.
    pub margins: FrameSides,
    /// The width and height the plot declares.
    pub declared: (f64, f64),
}

impl Default for FacetSettings {
    fn default() -> Self {
        Self {
            x: FacetSideSettings::default(),
            y: FacetSideSettings::default(),
            margins: FrameSides::default(),
            declared: (DEFAULT_PLOT_WIDTH, DEFAULT_PLOT_HEIGHT),
        }
    }
}

/// The endings of the scale settings a scale of panels takes.
pub(super) const FACET_SCALE_SETTINGS: [&str; 6] = [
    "Range",
    "Round",
    "Padding",
    "PaddingInner",
    "PaddingOuter",
    "Align",
];

fn number(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(i) => Some(*i as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

/// The panels `value` lists, or `None` for a value that is not a list of them.
fn listed_panels(value: &SpecValue) -> Option<Vec<FacetValue>> {
    match value {
        SpecValue::Array(items) if !items.is_empty() => items
            .iter()
            .map(|item| match item {
                SpecValue::String(word) => Some(FacetValue::Text(word.clone())),
                SpecValue::Bool(on) => Some(FacetValue::Text(on.to_string())),
                SpecValue::Null => Some(FacetValue::Missing),
                item => number(item).map(FacetValue::Number),
            })
            .collect(),
        _ => None,
    }
}

/// What the plot attribute `key` takes, when it is a setting of the small charts
/// that no axis and no scale of bands has, and `value` is not one it reads.
pub(super) fn facet_setting_needs(key: &str, value: &SpecValue) -> Option<&'static str> {
    let (taken, needs) = match key {
        "fxDomain" | "fyDomain" => (
            listed_panels(value).is_some()
                || matches!(value, SpecValue::Null)
                || matches!(value, SpecValue::String(word) if word == "Fixed"),
            "a list of values, or `Fixed`",
        ),
        "fxInset" | "fxInsetLeft" | "fxInsetRight" | "fyInset" | "fyInsetTop" | "fyInsetBottom"
        | "facetMargin" | "facetMarginTop" | "facetMarginRight" | "facetMarginBottom"
        | "facetMarginLeft" => (
            matches!(value, SpecValue::Null) || number(value).is_some(),
            "a number",
        ),
        _ => return None,
    };
    (!taken).then_some(needs)
}

fn read_side(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    prefix: &str,
    (before, after): (&str, &str),
    declared: f64,
) -> FacetSideSettings {
    let written = |ending: &str| literal_attribute(plot, params, &format!("{prefix}{ending}"));
    let whole = written("Inset").and_then(number).unwrap_or(0.0);
    let inset = |ending: &str| written(ending).and_then(number).unwrap_or(whole);
    let scale = read_scale_settings(plot, params, prefix);
    FacetSideSettings {
        axis: AxisSettings {
            // Observable Plot draws no line along the names of small charts.
            line: None,
            ..read_axis_settings(plot, params, prefix)
        },
        range: scale
            .range
            .map(|(start, end)| (start / declared, end / declared)),
        scale,
        panels: written("Domain").and_then(listed_panels),
        reverse: written("Reverse").and_then(axis_reverse_switch) == Some(true),
        inset: (inset(before), inset(after)),
    }
}

/// Read what `plot` writes for its small charts, a `$param` through the value it
/// holds.
#[must_use]
pub fn read_facet_settings(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> FacetSettings {
    let margin = |key: &str| literal_attribute(plot, params, key).and_then(number);
    let whole = margin("facetMargin").unwrap_or(0.0);
    let side = |key: &str| margin(key).unwrap_or(whole).max(0.0);
    let (width, height) = declared_plot_size(plot);
    FacetSettings {
        x: read_side(plot, params, "fx", ("InsetLeft", "InsetRight"), width),
        y: read_side(plot, params, "fy", ("InsetTop", "InsetBottom"), height),
        margins: FrameSides {
            top: side("facetMarginTop"),
            right: side("facetMarginRight"),
            bottom: side("facetMarginBottom"),
            left: side("facetMarginLeft"),
        },
        declared: (width, height),
    }
}

/// Whether the plot attribute `key` is a setting of small charts, which a plot
/// that is not split has no use for.
#[must_use]
pub fn is_facet_setting(key: &str) -> bool {
    key.starts_with("facetMargin")
        || matches!(key, "facetGrid" | "facetLabel")
        || ((key.starts_with("fx") || key.starts_with("fy"))
            && crate::axis_vocabulary::is_axis_attribute_name(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{AxisSide, AxisTicks, FrameEdge, LabelAnchor};
    use crate::{parse_spec, Format, ParseWarning};

    fn parsed(attrs: &str) -> (crate::Spec, Vec<ParseWarning>) {
        let yaml = format!(
            "data: {{ t: {{ file: t.csv }} }}\nparams: {{ wide: 12, order: [b, a], bad: [[1]] }}\nplot:\n- {{ mark: dot, data: {{ from: t }}, x: a, y: b, fx: c, fy: d }}\n{attrs}"
        );
        let out = parse_spec(&yaml, Format::Yaml).expect("the spec parses");
        (out.spec, out.warnings)
    }

    fn read(attrs: &str) -> FacetSettings {
        let (spec, _) = parsed(attrs);
        let plots = crate::layout::collect_plot_nodes(&spec);
        read_facet_settings(plots[0].1, &spec.params)
    }

    #[test]
    fn each_side_reads_its_own_settings_as_an_axis_does() {
        let read = read(
            "fxAxis: bottom\nfxTicks: 3\nfxTickSize: 6\nfxTickPadding: 2\nfxTickRotate: -45\nfxTickSpacing: 90\nfxTickFormat: '.1f'\nfxLabel: Region\nfxLabelAnchor: left\nfxLabelOffset: 30\nfxGrid: true\nfxDomain: [b, 2, null, true]\nfxReverse: true\nfxPaddingInner: 0.3\nfxRange: [40, 200]\nfxInset: 4\nfxInsetRight: 9\n",
        );
        assert_eq!(read.x.axis.side, Some(AxisSide::At(FrameEdge::Bottom)));
        assert_eq!(read.x.axis.ticks, Some(AxisTicks::Count(3)));
        assert_eq!(read.x.axis.tick_size, Some(6.0));
        assert_eq!(read.x.axis.tick_padding, Some(2.0));
        assert_eq!(read.x.axis.tick_rotate, Some(-45.0));
        assert_eq!(read.x.axis.tick_spacing, Some(90.0));
        assert!(read.x.axis.tick_format.is_some());
        assert_eq!(read.x.title(), Some("Region"));
        assert_eq!(read.x.axis.label_anchor, Some(LabelAnchor::Left));
        assert_eq!(read.x.axis.label_offset, Some(30.0));
        assert!(read.x.draws_grid());
        assert_eq!(
            read.x.panels,
            Some(vec![
                FacetValue::Text("b".into()),
                FacetValue::Number(2.0),
                FacetValue::Missing,
                FacetValue::Text("true".into()),
            ])
        );
        assert!(read.x.reverse);
        assert_eq!(read.x.scale.padding_inner, Some(0.3));
        assert_eq!(read.x.scale.range, Some((40.0, 200.0)));
        assert_eq!(read.x.inset, (4.0, 9.0));
        let wide = DEFAULT_PLOT_WIDTH;
        assert_eq!(read.x.range, Some((40.0 / wide, 200.0 / wide)));
        assert_eq!(read.y, FacetSideSettings::default());
    }

    /// `facetGrid`, `facetLabel` and the plot's `axis` stand for both sides, and
    /// a side with an axis hidden has no gridlines unless it asks for its own.
    #[test]
    fn the_settings_for_both_sides_stand_where_a_side_writes_none() {
        let both = read("facetGrid: true\nfacetLabel: Group\nfyLabel: Row\nfyGrid: false\n");
        assert_eq!(
            (both.x.title(), both.y.title()),
            (Some("Group"), Some("Row"))
        );
        assert_eq!((both.x.draws_grid(), both.y.draws_grid()), (true, false));
        let hidden = read("facetGrid: true\naxis: null\nfyGrid: true\n");
        assert_eq!(hidden.x.axis.side, Some(AxisSide::Hidden));
        assert_eq!(
            (hidden.x.draws_grid(), hidden.y.draws_grid()),
            (false, true)
        );
        // The gridlines of `grid` are the panels' own.
        assert!(!read("grid: true\n").x.draws_grid());
        // `true` is the side the names stand on where none is written, which
        // the panels' own axes settle.
        assert_eq!(
            read("axis: null\nfxAxis: true\n").x.axis.side,
            Some(AxisSide::Usual)
        );
    }

    #[test]
    fn a_margin_of_one_side_stands_over_the_margin_of_all() {
        let margins = read("facetMargin: 20\nfacetMarginLeft: $wide\nfacetMarginTop: -4\n").margins;
        assert_eq!(
            (margins.top, margins.right, margins.bottom, margins.left),
            (0.0, 20.0, 20.0, 12.0)
        );
    }

    #[test]
    fn a_list_gives_the_panels_and_a_fixed_domain_lists_none() {
        assert_eq!(read("fyDomain: null\n").y.panels, None);
        assert_eq!(read("fyDomain: Fixed\n").y.panels, None);
        let held = read("fyDomain: $order\n").y.panels;
        assert_eq!(held.map(|values| values.len()), Some(2));
        let (spec, warnings) = parsed("fyDomain: Fixed\nfxDomain: null\n");
        assert_eq!(warnings, []);
        let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
        let fixed = crate::layout::resolve_fixed_domains(plot);
        assert_eq!((fixed.fx, fixed.fy), (false, true));
    }

    /// Observable Plot draws no line along the names, so none is read.
    #[test]
    fn a_line_along_the_names_is_noted_and_not_read() {
        let (spec, warnings) = parsed("fxLine: true\n");
        let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
        assert_eq!(
            read_facet_settings(plot, &spec.params),
            FacetSettings::default()
        );
        assert!(
            matches!(warnings.as_slice(), [ParseWarning::SettingLeftOut { setting, .. }] if setting == "fxLine"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_value_a_setting_does_not_take_is_named_and_reads_as_the_key_left_out() {
        for written in [
            "fxAxis: left",
            "fyAxis: top",
            "fxTickSize: big",
            "fxTickSpacing: 0",
            "fyLabelAnchor: left",
            "fxDomain: 3",
            "fxDomain: []",
            "fyDomain: [[1]]",
            "fxRange: [1]",
            "fxRound: 1",
            "fyPadding: wide",
            "fxInset: wide",
            "fyInsetTop: wide",
            "facetMargin: wide",
        ] {
            let key = written.split(':').next().expect("a key");
            let (spec, warnings) = parsed(&format!("{written}\n"));
            assert!(
                matches!(warnings.as_slice(), [ParseWarning::InvalidScaleSetting { attribute, .. }] if attribute == key),
                "`{written}`: {warnings:?}"
            );
            let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
            assert_eq!(
                read_facet_settings(plot, &spec.params),
                FacetSettings::default(),
                "`{written}`"
            );
        }
        let (spec, warnings) = parsed("fxDomain: $bad\n");
        assert_eq!(warnings, []);
        let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
        let held = crate::layout::param_held_axis_warnings(plot, &spec.params);
        assert!(
            matches!(held.as_slice(), [ParseWarning::InvalidScaleSetting { attribute, .. }] if attribute == "fxDomain"),
            "{held:?}"
        );
    }

    #[test]
    fn a_facet_setting_is_told_from_an_axis_setting() {
        for key in [
            "fxAxis",
            "fyDomain",
            "fxInsetLeft",
            "facetGrid",
            "facetMarginTop",
        ] {
            assert!(is_facet_setting(key), "{key}");
        }
        for key in ["xAxis", "margin", "axis", "fxyDomain", "fontSize"] {
            assert!(!is_facet_setting(key), "{key}");
        }
    }
}

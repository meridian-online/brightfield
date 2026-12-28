//! How a mark is painted: the opacity, stroke, dash and offset options every
//! mark shares, read from its options once.
//!
//! The renderers paint from it, and the SQL that adds up a stack's rows reads
//! each number option through [`NumberOrColumn::read`] too, so the two agree
//! about which options name a column.

use indexmap::IndexMap;

use super::shape_words::{Curve, Marker};
use crate::ast::{Mark, ParamNode, SpecValue, ValueOrParamRef};
use crate::transform::computed_column;

/// An option that takes one number for the whole mark or a column of them.
#[derive(Debug, Clone, PartialEq)]
pub enum NumberOrColumn {
    /// The same number for each row.
    Number(f64),
    /// The column each row's number is read from.
    Column(String),
}

impl NumberOrColumn {
    /// The number, when it is one for the whole mark.
    #[must_use]
    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            Self::Column(_) => None,
        }
    }

    /// The column, when it is read from one.
    #[must_use]
    pub fn column(&self) -> Option<&str> {
        match self {
            Self::Number(_) => None,
            Self::Column(column) => Some(column),
        }
    }

    /// The number or the column `value` writes. A string that reads as a
    /// number is that number, as Observable Plot takes it.
    #[must_use]
    pub fn read(value: &SpecValue) -> Option<Self> {
        if let Some(number) = number(value) {
            return Some(Self::Number(number));
        }
        match value {
            SpecValue::String(name) if !name.trim().is_empty() => Some(Self::Column(name.clone())),
            _ => None,
        }
    }
}

/// The length in pixels a dash and its gap must reach to be drawn apart.
const SHORTEST_DASH: f64 = 0.1;

/// How the end of a stroke is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineCap {
    /// Cut square at the end point.
    Butt,
    /// Rounded past it.
    Round,
    /// Cut square half a line's width past it.
    Square,
}

/// How a corner of a stroke is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineJoin {
    /// Cut across.
    Bevel,
    /// Carried to a point.
    Miter,
    /// Rounded.
    Round,
}

/// How a mark's colour mixes with what is under it: CSS's `mix-blend-mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum BlendMode {
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    PlusLighter,
}

/// The paint options a mark sets. A field left `None` was not set, or was set
/// to something it does not take, and the renderer keeps its own default.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MarkStyle {
    /// `fillOpacity:`.
    pub fill_opacity: Option<NumberOrColumn>,
    /// `strokeOpacity:`.
    pub stroke_opacity: Option<NumberOrColumn>,
    /// `strokeWidth:`, in pixels.
    pub stroke_width: Option<NumberOrColumn>,
    /// `strokeLinecap:`.
    pub line_cap: Option<LineCap>,
    /// `strokeLinejoin:`.
    pub line_join: Option<LineJoin>,
    /// `strokeMiterlimit:`.
    pub miter_limit: Option<f64>,
    /// `strokeDasharray:`: the lengths of the dashes and the gaps between
    /// them. Empty for `none`, which is a solid line.
    pub dashes: Option<Vec<f64>>,
    /// `strokeDashoffset:`.
    pub dash_offset: f64,
    /// `mixBlendMode:`.
    pub blend: Option<BlendMode>,
    /// Whether `paintOrder:` puts the stroke under the fill.
    pub stroke_first: Option<bool>,
    /// `dx:`, in pixels.
    pub dx: f64,
    /// `dy:`, in pixels.
    pub dy: f64,
    /// `curve:`.
    pub curve: Curve,
    /// `tension:`.
    pub tension: Option<f64>,
    /// `markerStart:`, or the `marker:` it follows.
    pub marker_start: Option<Marker>,
    /// `markerMid:`, or the `marker:` it follows.
    pub marker_mid: Option<Marker>,
    /// `markerEnd:`, or the `marker:` it follows.
    pub marker_end: Option<Marker>,
    /// `z:`.
    pub series: Series,
    /// `thresholds:`: how many lines a contour draws.
    pub thresholds: Option<f64>,
    /// `binWidth:`: the pixels between a hexgrid's hexagons.
    pub bin_width: Option<f64>,
}

/// What `z:` says about which rows make one line or one area.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Series {
    /// Nothing: a colour column splits the rows, if there is one.
    #[default]
    ByColour,
    /// `z: null`: all the rows are one series.
    One,
    /// The rows that share a value of this column are a series.
    Column(String),
}

impl Series {
    /// What `z`, the value `z:` holds, says. `z` is never a colour, so a name
    /// there is a column's even when it is also a colour's.
    #[must_use]
    pub fn read(z: Option<&SpecValue>) -> Self {
        match z {
            Some(SpecValue::Null) => Self::One,
            Some(SpecValue::String(column)) => Self::Column(column.clone()),
            _ => Self::ByColour,
        }
    }
}

impl MarkStyle {
    /// The paint options `mark` sets, each `$param` read through its value in
    /// `params`.
    #[must_use]
    pub fn of(mark: &Mark, params: &IndexMap<String, ParamNode>) -> Self {
        let value = |key: &str| match mark.options.get(key)? {
            ValueOrParamRef::Value(value) => Some(value),
            ValueOrParamRef::Param(param) => match params.get(&param.0)? {
                ParamNode::Value(value) => Some(value),
                _ => None,
            },
        };
        let word = |key: &str| match value(key)? {
            SpecValue::String(word) => Some(word.trim().to_ascii_lowercase()),
            _ => None,
        };
        // An expression is read from the column it is returned in.
        let computed = |key: &str| {
            matches!(value(key), Some(SpecValue::Transform(_))).then(|| computed_column(key))
        };
        // A mark that draws bins or a fit has no row of the file's to read a
        // column from.
        let summary = mark.kind.draws_a_summary();
        let either = |key: &str| {
            computed(key)
                .map(NumberOrColumn::Column)
                .or_else(|| value(key).and_then(NumberOrColumn::read))
                .filter(|read| !summary || read.column().is_none())
        };
        let plain = |key: &str| value(key).and_then(number);
        // One end's marker is its own when the mark writes it, `none` included.
        let marker = |key: &str| {
            value(key)
                .and_then(read_marker)
                .or_else(|| value("marker").and_then(read_marker))
                .flatten()
        };
        Self {
            fill_opacity: either("fillOpacity"),
            stroke_opacity: either("strokeOpacity"),
            stroke_width: either("strokeWidth"),
            line_cap: word("strokeLinecap").and_then(|word| line_cap(&word)),
            line_join: word("strokeLinejoin").and_then(|word| line_join(&word)),
            miter_limit: plain("strokeMiterlimit").filter(|limit| *limit >= 1.0),
            dashes: value("strokeDasharray").and_then(dashes),
            dash_offset: plain("strokeDashoffset").unwrap_or(0.0),
            blend: word("mixBlendMode").and_then(|word| blend_mode(&word)),
            stroke_first: word("paintOrder").map(|word| word.starts_with("stroke")),
            dx: plain("dx").unwrap_or(0.0),
            dy: plain("dy").unwrap_or(0.0),
            curve: word("curve")
                .and_then(|word| Curve::from_wire(&word))
                .unwrap_or_default(),
            tension: plain("tension"),
            marker_start: marker("markerStart"),
            marker_mid: marker("markerMid"),
            marker_end: marker("markerEnd"),
            series: computed("z").map_or_else(|| Series::read(value("z")), Series::Column),
            thresholds: plain("thresholds").filter(|count| *count >= 1.0),
            bin_width: plain("binWidth").filter(|width| *width > 0.0),
        }
    }

    /// The columns the paint is read from.
    pub fn columns(&self) -> impl Iterator<Item = &str> {
        [&self.fill_opacity, &self.stroke_opacity, &self.stroke_width]
            .into_iter()
            .filter_map(|option| option.as_ref()?.column())
    }
}

/// A marker's word, or `true` for the circle Observable Plot draws for it:
/// `Some(None)` for no marker, and `None` for any other value.
fn read_marker(value: &SpecValue) -> Option<Option<Marker>> {
    match value {
        SpecValue::Bool(true) => Some(Some(Marker::CircleFill)),
        SpecValue::Bool(false) | SpecValue::Null => Some(None),
        SpecValue::String(word) => Marker::from_wire(word.trim()),
        _ => None,
    }
}

/// Whether `value` is something the paint option `key` can be drawn from, so
/// that one which is not is named to the reader and not passed over. `None`
/// for a key that is not a paint option.
#[must_use]
pub fn paint_option_reads(key: &str, value: &SpecValue) -> Option<bool> {
    let word = || match value {
        SpecValue::String(word) => word.trim().to_ascii_lowercase(),
        _ => String::new(),
    };
    Some(match key {
        "fillOpacity" | "strokeOpacity" | "strokeWidth" => NumberOrColumn::read(value).is_some(),
        "strokeLinecap" => line_cap(&word()).is_some(),
        "strokeLinejoin" => line_join(&word()).is_some(),
        "strokeMiterlimit" => number(value).is_some_and(|limit| limit >= 1.0),
        "strokeDasharray" => dashes(value).is_some(),
        "strokeDashoffset" | "dx" | "dy" => number(value).is_some(),
        "mixBlendMode" => word() == "normal" || blend_mode(&word()).is_some(),
        "curve" => Curve::from_wire(&word()).is_some(),
        "tension" => number(value).is_some(),
        "marker" | "markerStart" | "markerMid" | "markerEnd" => read_marker(value).is_some(),
        "z" => matches!(value, SpecValue::Null | SpecValue::String(_)),
        "paintOrder" => ["normal", "fill", "stroke"]
            .iter()
            .any(|first| word().starts_with(first)),
        _ => return None,
    })
}

/// A finite number, or a string that writes one, with or without `px`.
fn number(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(number) => Some(*number as f64),
        SpecValue::Float(number) => Some(*number),
        SpecValue::String(text) => {
            let text = text.trim();
            text.strip_suffix("px").unwrap_or(text).trim().parse().ok()
        }
        _ => None,
    }
    .filter(|number| number.is_finite())
}

/// `strokeDasharray:` as SVG reads it: lengths with commas or spaces between
/// them, none below zero. A single number is a dash and a gap of that length.
fn dashes(value: &SpecValue) -> Option<Vec<f64>> {
    let lengths: Vec<f64> = match value {
        SpecValue::String(text) if text.trim().eq_ignore_ascii_case("none") => Vec::new(),
        SpecValue::String(text) => text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty())
            .map(|part| part.strip_suffix("px").unwrap_or(part).parse().ok())
            .collect::<Option<_>>()
            .filter(|lengths: &Vec<f64>| !lengths.is_empty())?,
        _ => vec![number(value)?],
    };
    if lengths
        .iter()
        .any(|length| !length.is_finite() || *length < 0.0)
    {
        return None;
    }
    // Dashes too short to see are a solid line, and would be a great many.
    if lengths.iter().sum::<f64>() < SHORTEST_DASH {
        return Some(Vec::new());
    }
    // An odd list is said twice, so that each dash has a gap.
    if lengths.len() % 2 == 1 {
        return Some(lengths.repeat(2));
    }
    Some(lengths)
}

fn line_cap(word: &str) -> Option<LineCap> {
    Some(match word {
        "butt" => LineCap::Butt,
        "round" => LineCap::Round,
        "square" => LineCap::Square,
        _ => return None,
    })
}

fn line_join(word: &str) -> Option<LineJoin> {
    Some(match word {
        "bevel" => LineJoin::Bevel,
        "miter" | "miter-clip" | "arcs" => LineJoin::Miter,
        "round" => LineJoin::Round,
        _ => return None,
    })
}

fn blend_mode(word: &str) -> Option<BlendMode> {
    Some(match word {
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "color-dodge" => BlendMode::ColorDodge,
        "color-burn" => BlendMode::ColorBurn,
        "hard-light" => BlendMode::HardLight,
        "soft-light" => BlendMode::SoftLight,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "luminosity" => BlendMode::Luminosity,
        "plus-lighter" => BlendMode::PlusLighter,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Component;
    use crate::{parse_spec, Format};

    fn style(options: &str) -> MarkStyle {
        let yaml = format!(
            "params: {{ wide: 6 }}\nplot:\n- mark: dot\n  data: {{ from: t }}\n  x: a\n  y: b\n{options}"
        );
        let parsed = parse_spec(&yaml, Format::Yaml).expect("spec parses");
        let Some(Component::Plot(plot)) = &parsed.spec.root else {
            panic!("expected a plot");
        };
        let Component::Mark(mark) = &plot.items[0] else {
            panic!("expected a mark");
        };
        MarkStyle::of(mark, &parsed.spec.params)
    }

    #[test]
    fn a_number_a_column_and_a_param_are_told_apart() {
        let style = style("  strokeWidth: $wide\n  fillOpacity: share\n  strokeOpacity: 0.5\n");
        assert_eq!(style.stroke_width, Some(NumberOrColumn::Number(6.0)));
        assert_eq!(style.stroke_opacity, Some(NumberOrColumn::Number(0.5)));
        assert_eq!(style.columns().collect::<Vec<_>>(), ["share"]);
    }

    #[test]
    fn an_expression_is_read_from_the_column_it_is_returned_in() {
        let style = style("  fillOpacity: { sql: a / 10 }\n  z: { sql: upper(b) }\n");
        assert_eq!(style.columns().collect::<Vec<_>>(), ["__bf_ch_fillOpacity"]);
        assert_eq!(style.series, Series::Column("__bf_ch_z".into()));
    }

    #[test]
    fn a_name_on_z_is_a_column_even_when_it_is_a_colour_too() {
        assert_eq!(style("  z: gold\n").series, Series::Column("gold".into()));
        assert_eq!(style("  z: null\n").series, Series::One);
        assert_eq!(style("").series, Series::ByColour);
    }

    #[test]
    fn dashes_are_read_as_svg_reads_them() {
        let dashes = |written: &str| style(&format!("  strokeDasharray: {written}\n")).dashes;
        assert_eq!(dashes("'4,2'"), Some(vec![4.0, 2.0]));
        assert_eq!(dashes("4 2"), Some(vec![4.0, 2.0]));
        assert_eq!(dashes("3"), Some(vec![3.0, 3.0]));
        assert_eq!(dashes("'1,2,3'"), Some(vec![1.0, 2.0, 3.0, 1.0, 2.0, 3.0]));
        assert_eq!(dashes("none"), Some(vec![]));
        assert_eq!(dashes("'0,0'"), Some(vec![]));
        assert_eq!(dashes("'4,-2'"), None);
        assert_eq!(dashes("long"), None);
    }

    #[test]
    fn a_mark_that_sets_nothing_has_the_default_style() {
        assert_eq!(style(""), MarkStyle::default());
    }
}

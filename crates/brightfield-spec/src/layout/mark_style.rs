//! How a mark is painted: the opacity, stroke, dash and offset options every
//! mark shares, read from its options once.
//!
//! The renderers paint from it, and the SQL that adds up a stack's rows reads
//! each number option through [`NumberOrColumn::read`] too, so the two agree
//! about which options name a column.

use indexmap::IndexMap;

use super::shape_words::{
    ArrowSweep, Curve, FontStyle, FontWeight, FrameEdge, Interval, LineAnchor, MarkStackOffset,
    Marker, RowSelect, SortSpec, StackOrder, SymbolOrColumn, TextAnchorWord, TextOverflow,
};
use super::{resolve_mark_clip, FacetAnchor, PlotClip};
use crate::ast::{Mark, ParamNode, SpecValue, ValueOrParamRef};
use crate::transform::computed_column;
use crate::vocab::MarkKind;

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
    /// `insetTop:`, or the `inset:` it falls back to, in pixels.
    pub inset_top: Option<f64>,
    /// `insetRight:`, or the `inset:` it falls back to, in pixels.
    pub inset_right: Option<f64>,
    /// `insetBottom:`, or the `inset:` it falls back to, in pixels.
    pub inset_bottom: Option<f64>,
    /// `insetLeft:`, or the `inset:` it falls back to, in pixels.
    pub inset_left: Option<f64>,
    /// `insetStart:`, or the `inset:` it falls back to, in pixels (on `arrow`).
    pub inset_start: Option<f64>,
    /// `insetEnd:`, or the `inset:` it falls back to, in pixels (on `arrow`).
    pub inset_end: Option<f64>,
    /// `rx:`: horizontal corner radius in pixels.
    pub rx: Option<f64>,
    /// `ry:`: vertical corner radius in pixels.
    pub ry: Option<f64>,
    /// `bend:` on `arrow`, in degrees (`true` resolves to `22.5`, `false` to `0.0`).
    pub bend: Option<f64>,
    /// `sweep:` on `arrow`.
    pub sweep: Option<ArrowSweep>,
    /// `headAngle:` on `arrow`, in degrees.
    pub head_angle: Option<f64>,
    /// `headLength:` on `arrow`, in pixels at `strokeWidth: 1.5`.
    pub head_length: Option<f64>,
    /// `anchor:` on `frame`: one edge of the plot frame rather than all four.
    pub anchor: Option<FrameEdge>,
    /// `offset:` on stacked marks (`area*`, `bar*`, `rect*`).
    pub offset: Option<MarkStackOffset>,
    /// `order:` on stacked marks (`area*`, `bar*`, `rect*`).
    pub order: Option<StackOrder>,
    /// `reverse:` on stacked marks (`area*`, `bar*`, `rect*`) and lines.
    pub reverse: bool,
    /// `interval:` on bars, rects, rules, oriented dots, and oriented text.
    pub interval: Option<Interval>,
    /// `sort:` on `area*` and `line*` marks.
    pub sort: Option<SortSpec>,
    /// `symbol:` on `dot`, `dotX`, and `dotY`.
    pub symbol: Option<SymbolOrColumn>,
    /// `rotate:` in clockwise degrees (constant or column) on dots and text.
    pub rotate: Option<NumberOrColumn>,
    /// `lineAnchor:` on `text`, `textX`, and `textY`.
    pub line_anchor: Option<LineAnchor>,
    /// `textAnchor:` on `text`, `textX`, and `textY`.
    pub text_anchor: Option<TextAnchorWord>,
    /// `lineHeight:` multiplier on `text`, `textX`, and `textY` (default 1.0).
    pub line_height: Option<f64>,
    /// `lineWidth:` maximum line width in ems on `text`, `textX`, and `textY`.
    pub line_width: Option<f64>,
    /// `textOverflow:` truncation mode on `text`, `textX`, and `textY`.
    pub text_overflow: Option<TextOverflow>,
    /// `monospace:` flag switching text labels to the bundled monospace face.
    pub monospace: bool,
    /// `fontWeight:` on `text`, `textX`, and `textY`.
    pub font_weight: Option<FontWeight>,
    /// `fontStyle:` on `text`, `textX`, and `textY`.
    pub font_style: Option<FontStyle>,
    /// `ci:` confidence level on `errorbarX`, `errorbarY`, `regressionX`, and `regressionY`.
    pub ci: Option<f64>,
    /// `precision:` pixel sample step on `regressionX` and `regressionY`.
    pub precision: Option<f64>,
    /// `select:` per-group row picker (`first`, `last`, `minX`, `maxX`, `minY`, `maxY`).
    pub select: Option<RowSelect>,
    /// `facetAnchor:`: which of a split plot's panels the mark is drawn in.
    pub facet_anchor: Option<FacetAnchor>,
    /// `clip:`, which stands over the plot's.
    pub clip: Option<PlotClip>,
}

/// Whether `key`, which is `sort` or `reverse`, puts the rows a mark of `kind`
/// draws in order, the last of them on top. A line, an area and a bar are not
/// here: they join or stack their rows, and order them as they do.
#[must_use]
pub fn mark_kind_orders_rows(kind: MarkKind, key: &str) -> bool {
    let apart = matches!(
        kind,
        MarkKind::Dot
            | MarkKind::DotX
            | MarkKind::DotY
            | MarkKind::Circle
            | MarkKind::Text
            | MarkKind::TextX
            | MarkKind::TextY
            | MarkKind::RuleX
            | MarkKind::RuleY
            | MarkKind::TickX
            | MarkKind::TickY
            | MarkKind::Cell
            | MarkKind::CellX
            | MarkKind::CellY
            | MarkKind::Link
            | MarkKind::Arrow
            | MarkKind::Geo
            | MarkKind::Hexbin
    );
    match key {
        // A rectangle's `reverse` turns its stack.
        "sort" => apart || matches!(kind, MarkKind::Rect | MarkKind::RectX | MarkKind::RectY),
        // An error bar's `sort` orders its bands.
        "reverse" => apart || matches!(kind, MarkKind::ErrorbarX | MarkKind::ErrorbarY),
        _ => false,
    }
}

/// Whether `kind` accepts the six row-picking `select:` modes (`first`, `last`,
/// `minX`, `maxX`, `minY`, `maxY`).
#[must_use]
pub fn mark_kind_row_selects(kind: MarkKind) -> bool {
    matches!(
        kind,
        MarkKind::Dot
            | MarkKind::DotX
            | MarkKind::DotY
            | MarkKind::Circle
            | MarkKind::Text
            | MarkKind::TextX
            | MarkKind::TextY
            | MarkKind::RuleX
            | MarkKind::RuleY
            | MarkKind::TickX
            | MarkKind::TickY
            | MarkKind::BarX
            | MarkKind::BarY
            | MarkKind::Rect
            | MarkKind::RectX
            | MarkKind::RectY
            | MarkKind::Cell
            | MarkKind::CellX
            | MarkKind::CellY
            | MarkKind::Link
            | MarkKind::Arrow
            | MarkKind::ErrorbarX
            | MarkKind::ErrorbarY
            | MarkKind::AxisX
            | MarkKind::AxisY
            | MarkKind::AxisFx
            | MarkKind::AxisFy
            | MarkKind::GridX
            | MarkKind::GridY
            | MarkKind::Area
            | MarkKind::AreaX
            | MarkKind::AreaY
            | MarkKind::Line
            | MarkKind::LineX
            | MarkKind::LineY
            | MarkKind::Geo
            | MarkKind::Hexbin
    )
}

/// The active row-picking `select:` mode on `mark`, resolving a `$param`
/// through `params` when supplied.
#[must_use]
pub fn mark_row_select(
    mark: &Mark,
    params: Option<&IndexMap<String, SpecValue>>,
) -> Option<RowSelect> {
    if !mark_kind_row_selects(mark.kind) {
        return None;
    }
    let written = match mark.options.get("select")? {
        ValueOrParamRef::Value(value) => value,
        ValueOrParamRef::Param(param) => params?.get(&param.0)?,
    };
    match written {
        SpecValue::String(s) => RowSelect::from_wire(s),
        _ => None,
    }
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
        let finite = |key: &str| value(key).and_then(finite_number);
        let inset = finite("inset");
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
            stroke_width: either("strokeWidth")
                .filter(|read| !matches!(read, NumberOrColumn::Number(n) if *n < 0.0)),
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
            inset_top: finite("insetTop").or(inset),
            inset_right: finite("insetRight").or(inset),
            inset_bottom: finite("insetBottom").or(inset),
            inset_left: finite("insetLeft").or(inset),
            inset_start: finite("insetStart").or(inset),
            inset_end: finite("insetEnd").or(inset),
            rx: finite("rx").filter(|r| *r >= 0.0),
            ry: finite("ry").filter(|r| *r >= 0.0),
            bend: value("bend").and_then(read_bend),
            sweep: value("sweep").and_then(read_sweep),
            head_angle: finite("headAngle"),
            head_length: finite("headLength"),
            anchor: word("anchor").and_then(|word| FrameEdge::from_wire(&word)),
            offset: value("offset").and_then(read_stack_offset),
            order: value("order").and_then(read_stack_order),
            reverse: matches!(value("reverse"), Some(SpecValue::Bool(true))),
            interval: value("interval").and_then(read_interval),
            sort: value("sort").and_then(read_sort_spec),
            symbol: computed("symbol")
                .map(SymbolOrColumn::Column)
                .or_else(|| value("symbol").and_then(SymbolOrColumn::read))
                .filter(|read| !summary || read.column().is_none()),
            rotate: either("rotate"),
            line_anchor: word("lineAnchor").and_then(|w| LineAnchor::from_wire(&w)),
            text_anchor: word("textAnchor").and_then(|w| TextAnchorWord::from_wire(&w)),
            line_height: plain("lineHeight").filter(|h| *h > 0.0),
            line_width: plain("lineWidth").filter(|w| *w > 0.0),
            text_overflow: word("textOverflow").and_then(|w| TextOverflow::from_wire(&w)),
            monospace: matches!(value("monospace"), Some(SpecValue::Bool(true))),
            font_weight: value("fontWeight").and_then(read_font_weight),
            font_style: word("fontStyle").and_then(|w| FontStyle::from_wire(&w)),
            ci: plain("ci").filter(|c| (0.0..1.0).contains(c)),
            precision: plain("precision").filter(|p| *p > 0.0),
            select: value("select").and_then(|v| match v {
                SpecValue::String(s) => RowSelect::from_wire(s),
                _ => None,
            }),
            facet_anchor: value("facetAnchor").and_then(FacetAnchor::read),
            clip: resolve_mark_clip(mark, params),
        }
    }

    /// The resolved pixel insets `(left, top, right, bottom)`, defaulting any
    /// unset side to `fallback` (typically `0.0`).
    #[must_use]
    pub fn side_insets(&self, fallback: f64) -> (f64, f64, f64, f64) {
        (
            self.inset_left.unwrap_or(fallback),
            self.inset_top.unwrap_or(fallback),
            self.inset_right.unwrap_or(fallback),
            self.inset_bottom.unwrap_or(fallback),
        )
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
        "fillOpacity" | "strokeOpacity" => NumberOrColumn::read(value).is_some(),
        "strokeWidth" => NumberOrColumn::read(value)
            .is_some_and(|read| !matches!(read, NumberOrColumn::Number(n) if n < 0.0)),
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
        "insetTop" | "insetRight" | "insetBottom" | "insetLeft" | "insetStart" | "insetEnd"
        | "headAngle" | "headLength" => finite_number(value).is_some(),
        "bend" => read_bend(value).is_some(),
        "sweep" => read_sweep(value).is_some(),
        "offset" => read_stack_offset(value).is_some(),
        "order" => read_stack_order(value).is_some(),
        "reverse" => matches!(value, SpecValue::Bool(_)),
        "interval" => read_interval(value).is_some(),
        "symbol" => SymbolOrColumn::read(value).is_some(),
        "rotate" => NumberOrColumn::read(value).is_some(),
        "lineAnchor" => LineAnchor::from_wire(&word()).is_some(),
        "textAnchor" => TextAnchorWord::from_wire(&word()).is_some(),
        "lineHeight" => number(value).is_some_and(|h| h > 0.0),
        "lineWidth" => number(value).is_some_and(|w| w > 0.0),
        "textOverflow" => TextOverflow::from_wire(&word()).is_some(),
        "monospace" => matches!(value, SpecValue::Bool(_)),
        "fontWeight" => read_font_weight(value).is_some(),
        "fontStyle" => FontStyle::from_wire(&word()).is_some(),
        "ci" => number(value).is_some_and(|c| (0.0..1.0).contains(&c)),
        "precision" => number(value).is_some_and(|p| p > 0.0),
        "select" => matches!(value, SpecValue::String(s) if RowSelect::from_wire(s).is_some()),
        "facetAnchor" => FacetAnchor::read(value).is_some(),
        _ => return None,
    })
}

/// Parse a mark-level `offset:` option (`null`, `"none"`, `"normalize"`,
/// `"center"`, `"wiggle"`).
#[must_use]
pub fn read_stack_offset(value: &SpecValue) -> Option<MarkStackOffset> {
    match value {
        SpecValue::Null => Some(MarkStackOffset::None),
        SpecValue::String(word) => MarkStackOffset::from_wire(word),
        _ => None,
    }
}

/// Parse a mark-level `order:` option (`null`, built-in keyword, or column name).
#[must_use]
pub fn read_stack_order(value: &SpecValue) -> Option<StackOrder> {
    match value {
        SpecValue::Null => Some(StackOrder::None),
        SpecValue::String(word) => StackOrder::from_wire(word),
        _ => None,
    }
}

/// Parse a mark-level `interval:` option (positive finite number or time unit string).
fn read_interval(value: &SpecValue) -> Option<Interval> {
    match value {
        SpecValue::Integer(n) if *n > 0 => Some(Interval::Number(*n as f64)),
        SpecValue::Float(f) if f.is_finite() && *f > 0.0 => Some(Interval::Number(*f)),
        SpecValue::String(text) => Interval::from_time_wire(text),
        _ => None,
    }
}

/// Parse a `fontWeight:` option from a keyword string or numeric weight.
fn read_font_weight(value: &SpecValue) -> Option<FontWeight> {
    match value {
        SpecValue::Integer(n) => FontWeight::from_number(*n as f64),
        SpecValue::Float(f) => FontWeight::from_number(*f),
        SpecValue::String(text) => FontWeight::from_wire(text),
        _ => None,
    }
}

/// Parse a row-ordering `sort:` option on `area*` and `line*` marks.
#[must_use]
pub fn read_sort_spec(value: &SpecValue) -> Option<SortSpec> {
    match value {
        SpecValue::Null => Some(SortSpec::None),
        SpecValue::String(text) => {
            let trimmed = text.trim();
            let (descending, rest) = trimmed
                .strip_prefix('-')
                .map_or((false, trimmed), |r| (true, r.trim()));
            (!rest.is_empty()).then(|| SortSpec::Column {
                name: rest.to_string(),
                descending,
            })
        }
        SpecValue::Object(map) => {
            let mut channel: Option<String> = None;
            let mut descending = false;
            let mut reverse = false;
            for (k, v) in map {
                match k.as_str() {
                    "channel" => {
                        let SpecValue::String(raw) = v else {
                            return None;
                        };
                        let trimmed = raw.trim();
                        let (desc, rest) = trimmed
                            .strip_prefix('-')
                            .map_or((false, trimmed), |r| (true, r.trim()));
                        if rest.is_empty() {
                            return None;
                        }
                        descending = desc;
                        channel = Some(rest.to_string());
                    }
                    "reverse" => {
                        let SpecValue::Bool(b) = v else {
                            return None;
                        };
                        reverse = *b;
                    }
                    _ => return None,
                }
            }
            Some(SortSpec::Channel {
                channel: channel?,
                descending: descending ^ reverse,
            })
        }
        _ => None,
    }
}

/// A finite numeric literal (`Integer` or `Float`), rejecting strings.
fn finite_number(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(number) => Some(*number as f64),
        SpecValue::Float(number) if number.is_finite() => Some(*number),
        _ => None,
    }
}

/// `bend:` on an arrow: `true` for 22.5 degrees, `false` for 0, or a finite number.
fn read_bend(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Bool(true) => Some(22.5),
        SpecValue::Bool(false) => Some(0.0),
        other => finite_number(other),
    }
}

/// `sweep:` on an arrow: `+x`, `-x`, `+y`, `-y`, or a finite number.
fn read_sweep(value: &SpecValue) -> Option<ArrowSweep> {
    match value {
        SpecValue::String(word) => ArrowSweep::from_wire(word),
        other => finite_number(other).map(ArrowSweep::from_number),
    }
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

    #[test]
    fn stack_order_offset_reverse_interval_and_sort_parse() {
        let s = style(
            "  offset: wiggle\n  order: inside-out\n  reverse: true\n  interval: 5\n  sort: { channel: '-x' }\n",
        );
        assert_eq!(s.offset, Some(MarkStackOffset::Wiggle));
        assert_eq!(s.order, Some(StackOrder::InsideOut));
        assert!(s.reverse);
        assert_eq!(s.interval, Some(Interval::Number(5.0)));
        assert_eq!(
            s.sort,
            Some(SortSpec::Channel {
                channel: "x".into(),
                descending: true
            })
        );

        let col_sort =
            style("  offset: null\n  order: version\n  interval: '3 months'\n  sort: '-y'\n");
        assert_eq!(col_sort.offset, Some(MarkStackOffset::None));
        assert_eq!(col_sort.order, Some(StackOrder::Column("version".into())));
        assert_eq!(
            col_sort.interval,
            Some(Interval::Time {
                unit: crate::layout::TimeIntervalUnit::Month,
                count: 3
            })
        );
        assert_eq!(
            col_sort.sort,
            Some(SortSpec::Column {
                name: "y".into(),
                descending: true
            })
        );

        assert_eq!(style("  interval: 0\n").interval, None);
        assert_eq!(style("  interval: -2\n").interval, None);
        assert_eq!(style("  offset: bogus\n").offset, None);
        assert_eq!(
            style("  sort: { channel: '-x', reverse: true }\n").sort,
            Some(SortSpec::Channel {
                channel: "x".into(),
                descending: false
            })
        );
    }

    #[test]
    fn ci_precision_and_select_parse_and_reject_invalid_values() {
        let s = style("  ci: 0.8\n  precision: 2.5\n  select: minX\n");
        assert_eq!(s.ci, Some(0.8));
        assert_eq!(s.precision, Some(2.5));
        assert_eq!(s.select, Some(RowSelect::MinX));

        let bad = style("  ci: 1.0\n  precision: 0\n  select: nearestX\n");
        assert_eq!(bad.ci, None);
        assert_eq!(bad.precision, None);
        assert_eq!(bad.select, None);

        assert_eq!(style("  ci: 0\n").ci, Some(0.0));
        assert_eq!(style("  ci: -0.1\n").ci, None);
    }

    #[test]
    fn negative_stroke_width_is_ignored_while_zero_is_kept() {
        assert_eq!(style("  strokeWidth: -1\n").stroke_width, None);
        assert_eq!(
            style("  strokeWidth: 0\n").stroke_width,
            Some(NumberOrColumn::Number(0.0))
        );
        assert_eq!(
            style("  strokeWidth: 2.5\n").stroke_width,
            Some(NumberOrColumn::Number(2.5))
        );
    }
}

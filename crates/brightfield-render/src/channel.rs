//! ChannelMap — typed channel extraction from mark options.
//!
//! A ChannelMap maps visual encoding channels (x, y, fill, stroke, size, etc.)
//! to column names in the RecordBatch. This bridges the spec's mark options
//! and the rendering pipeline.

use std::collections::HashMap;

use crate::mark::{is_specialist, SpecialistOptions};
use brightfield_spec::ast::{
    AggregateFunc, Component, Mark, ParamNode, PlotNode, SpecValue, ValueOrParamRef,
};
use brightfield_spec::layout::{
    data_domains_in, declared_plot_size, grid_switch, mark_kind_row_selects, plot_scale_key,
    read_scale_settings, read_tick_format, resolve_fixed_domains, resolve_mark_facets,
    resolve_plot_scales_in, resolve_plot_stack_offset, AxisFormat, FixedDomains, FrameAnchor,
    LabelAnchor, LabelArrow, MarkFacets, MarkStackOffset, MarkStyle, NumberOrColumn, PlotAxis,
    PlotScales, RowSelect, ScaleType, StackOffset, Symbol, TickFormatReading,
};
use brightfield_spec::transform::{
    bin_high_column, channel_output, computed_column, draws_bin_span, splitting_channels,
    takes_aggregate,
};
use brightfield_spec::vocab::is_colour_literal;
use brightfield_spec::vocab::MarkKind;
use indexmap::IndexMap;
use peniko::Color;

use crate::scale::AxisTuning;

/// Reserved output column the density / hexbin / cell lowerers alias their
/// per-group occupancy count to. Must match `brightfield-sql`'s `__bf_count`
/// alias and `brightfield-render::mark::DENSITY_COUNT_COL`; a `fill: {count:}`
/// channel is read from this column, not a user column.
const AGGREGATE_COUNT_COL: &str = "__bf_count";

/// Reserved output column a summarised `text` mark's label comes back under.
/// Must match `brightfield-sql`'s `LABEL_COL`. It has a name of its own because
/// a label may summarise the very column its axis does, by another function.
pub(crate) const AGGREGATE_LABEL_COL: &str = "__bf_label";

/// Reserved HIGH bin-edge columns a binned rect's lowerer emits, one per axis.
/// Must match `brightfield-sql`'s `BIN_HI_X_COL` / `BIN_HI_Y_COL`. The LOW edge
/// carries the source column's own name, so it needs no reserved name here.
///
/// The two sides agree by CONVENTION rather than by construction, exactly as
/// `__bf_count` and `__bf_hex_dx` already do: [`ChannelMap::from_mark`] is
/// handed the mark AST and never the plan, so there is nothing to read the
/// emitted alias off.
const BIN_HI_X_COL: &str = "__bf_bin_x2";
const BIN_HI_Y_COL: &str = "__bf_bin_y2";

/// Reserved stack-offset columns a GROUPED binned rect's lowerer emits, one
/// PAIR per axis — the bottom and the top of each segment's slab, in the units
/// the count axis is drawn in. Keyed by the axis the stack GROWS on, which is
/// the one opposite the bins. Must match `brightfield-sql`'s `STACK_LO_X_COL`
/// … `STACK_HI_Y_COL`, by the same convention `__bf_bin_x2` already keeps.
pub(crate) const STACK_LO_X_COL: &str = "__bf_stack_x1";
pub(crate) const STACK_HI_X_COL: &str = "__bf_stack_x2";
pub(crate) const STACK_LO_Y_COL: &str = "__bf_stack_y1";
pub(crate) const STACK_HI_Y_COL: &str = "__bf_stack_y2";

/// Reserved output column emitted for `ruleX`/`ruleY` (and inline scalar
/// `dotX`/`dotY`/`textX`/`textY`) marks with inline scalar array data
/// (`data: [0]`). Must match `brightfield-sql`'s `RULE_VALUE_COL`.
pub(crate) const RULE_VALUE_COL: &str = "__bf_rule_value";

/// Reserved output column emitted when a `text`/`textX`/`textY` mark binds
/// `text:` to a `$param` reference. Must match `brightfield-sql`'s
/// `TEXT_VALUE_COL`.
pub(crate) const TEXT_VALUE_COL: &str = "__bf_text";

/// Reserved output column holding each error-bar group's mean. Must match
/// `brightfield-sql`'s `ERRORBAR_AVG_COL` and Mosaic's `ErrorBarMark`.
pub(crate) const ERRORBAR_AVG_COL: &str = "__avg__";

/// Reserved output column holding each error-bar group's standard error. Must
/// match `brightfield-sql`'s `ERRORBAR_SE_COL` and Mosaic's `ErrorBarMark`.
pub(crate) const ERRORBAR_SE_COL: &str = "__se__";

/// Visual encoding channels recognised by the rendering pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channel {
    X,
    Y,
    Fill,
    Stroke,
    Size,
    X1,
    Y1,
    X2,
    Y2,
    /// Text content channel (the label column for text marks).
    Text,
    /// Radius channel (`r` on `dot` marks — constant pixel radius or data column).
    R,
    /// Categorical symbol channel (`symbol` on `dot`, `dotX`, `dotY`).
    Symbol,
}

impl Channel {
    /// The wire name as it appears in Mosaic mark options.
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Fill => "fill",
            Self::Stroke => "stroke",
            Self::Size => "size",
            Self::X1 => "x1",
            Self::Y1 => "y1",
            Self::X2 => "x2",
            Self::Y2 => "y2",
            Self::Text => "text",
            Self::R => "r",
            Self::Symbol => "symbol",
        }
    }

    /// All known channel wire names.
    pub fn all() -> &'static [Self] {
        &[
            Self::X,
            Self::Y,
            Self::Fill,
            Self::Stroke,
            Self::Size,
            Self::X1,
            Self::Y1,
            Self::X2,
            Self::Y2,
            Self::Text,
            Self::R,
            Self::Symbol,
        ]
    }

    /// Look up a channel by wire name.
    pub fn from_wire(name: &str) -> Option<Self> {
        match name {
            "x" => Some(Self::X),
            "y" => Some(Self::Y),
            "fill" => Some(Self::Fill),
            "stroke" => Some(Self::Stroke),
            "size" => Some(Self::Size),
            "x1" => Some(Self::X1),
            "y1" => Some(Self::Y1),
            "x2" => Some(Self::X2),
            "y2" => Some(Self::Y2),
            "text" => Some(Self::Text),
            "r" => Some(Self::R),
            "symbol" => Some(Self::Symbol),
            _ => None,
        }
    }
}

/// The number a mark prints on its own geometry, and what it is a number OF.
///
/// Not a [`Channel`]: a channel binds a column and takes part in scale
/// inference, and this binds neither — it names an ARITHMETIC the renderer does
/// over columns the mark already carries. Binding it as a channel would put it
/// in front of `infer_scales` and give a bar chart a phantom axis.
///
/// Both forms read the same two numbers, and which two depends on the batch
/// rather than on the form:
///
/// * at rest a mark carries one number per group — the group's own aggregate;
/// * under a live `highlight` a mark that aggregates additionally carries the
///   count of rows in that group the selection accounts for
///   (`brightfield-sql`'s `__bf_selected_count`, read in `crate::mark` through
///   the private `SELECTED_COUNT_COLUMN` — a private helper, so this is a name
///   and not a link).
///
/// So a label reads `total` at rest and `selected / total` under a selection,
/// in whichever units the form names. The second is the in-bar form of the
/// part-of-whole reading the geometry already draws, which is the point: the
/// label pins the fraction the ink is showing rather than restating the axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelForm {
    /// The numbers themselves — `1234`, and `567 / 1234` under a selection.
    Count,
    /// The same two numbers as whole percentages **of the values this mark
    /// drew** — `36%`, and `17% / 36%` under a selection.
    ///
    /// Of the drawn values and not of the table: a `sort: { limit: n }` leaves
    /// the mark holding the top `n` groups, and the percentages then sum to
    /// 100% over what is on the page rather than over what was aggregated. That
    /// is the only denominator a renderer holding one batch has; a share of the
    /// whole table would need the untruncated total projected alongside.
    Percent,
}

impl LabelForm {
    /// The spec spelling.
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Percent => "percent",
        }
    }

    /// Read a spec spelling. `None` for anything else, which leaves the mark
    /// unlabelled — the same silence an unrecognised channel value gets.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        match name {
            "count" => Some(Self::Count),
            "percent" => Some(Self::Percent),
            _ => None,
        }
    }
}

/// Which explicit axis or grid mark kind a [`ChannelMap`] belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AxisMarkKind {
    /// `axisX`: horizontal cartesian axis.
    AxisX,
    /// `axisY`: vertical cartesian axis.
    AxisY,
    /// `axisFx`: horizontal facet column header axis.
    AxisFx,
    /// `axisFy`: vertical facet row header axis.
    AxisFy,
    /// `gridX`: vertical cartesian gridlines.
    GridX,
    /// `gridY`: horizontal cartesian gridlines.
    GridY,
    /// `gridFx`: vertical facet gridlines.
    GridFx,
    /// `gridFy`: horizontal facet gridlines.
    GridFy,
}

impl AxisMarkKind {
    /// Convert a [`MarkKind`] into its [`AxisMarkKind`], if it is one of the 8.
    #[must_use]
    pub const fn from_mark_kind(kind: MarkKind) -> Option<Self> {
        match kind {
            MarkKind::AxisX => Some(Self::AxisX),
            MarkKind::AxisY => Some(Self::AxisY),
            MarkKind::AxisFx => Some(Self::AxisFx),
            MarkKind::AxisFy => Some(Self::AxisFy),
            MarkKind::GridX => Some(Self::GridX),
            MarkKind::GridY => Some(Self::GridY),
            MarkKind::GridFx => Some(Self::GridFx),
            MarkKind::GridFy => Some(Self::GridFy),
            _ => None,
        }
    }

    /// Whether this mark is an axis (as opposed to a grid).
    #[must_use]
    pub const fn is_axis(self) -> bool {
        matches!(
            self,
            Self::AxisX | Self::AxisY | Self::AxisFx | Self::AxisFy
        )
    }

    /// Whether this mark runs along the horizontal (`x`/`fx`) dimension.
    #[must_use]
    pub const fn is_horizontal(self) -> bool {
        matches!(
            self,
            Self::AxisX | Self::AxisFx | Self::GridX | Self::GridFx
        )
    }

    /// Whether this mark targets a facet scale (`fx`/`fy`).
    #[must_use]
    pub const fn is_facet(self) -> bool {
        matches!(
            self,
            Self::AxisFx | Self::AxisFy | Self::GridFx | Self::GridFy
        )
    }
}

/// One explicit tick value passed in `ticks: [...]` on an axis or grid mark.
#[derive(Debug, Clone, PartialEq)]
pub enum TickValue {
    /// Numeric value mapped through a continuous scale.
    Number(f64),
    /// Category string mapped through a band scale.
    Text(String),
}

/// Options specific to explicit `axis*` and `grid*` marks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AxisMarkOptions {
    /// Target tick count when `ticks:` is a number.
    pub ticks_count: Option<usize>,
    /// Explicit tick values when `ticks:` is an array.
    pub ticks_values: Option<Vec<TickValue>>,
    /// Desired approximate pixel spacing between adjacent ticks (`tickSpacing:`).
    pub tick_spacing: Option<f64>,
    /// Tick mark length in pixels (`tickSize:`). `0.0` hides tick marks.
    pub tick_size: Option<f64>,
    /// Gap between tick mark and label in pixels (`tickPadding:`).
    pub tick_padding: Option<f64>,
    /// Clockwise rotation of tick labels in degrees (`tickRotate:`).
    pub tick_rotate: Option<f64>,
    /// Tick label formatter (`tickFormat:`).
    pub tick_format: Option<AxisFormat>,
    /// Explicit axis label: `None` = unspecified, `Some(None)` = `null`,
    /// `Some(Some(s))` = label string.
    pub label: Option<Option<String>>,
    /// Placement of the axis label (`labelAnchor:`).
    pub label_anchor: Option<LabelAnchor>,
    /// Directional arrow appended to the axis label (`labelArrow:`).
    pub label_arrow: Option<LabelArrow>,
    /// Outward offset of the axis label in pixels (`labelOffset:`).
    pub label_offset: Option<f64>,
    /// Shorthand colour for both fill and stroke (`color:`).
    pub color: Option<Color>,
    /// Whether `color:` named `var(--plot-background)`.
    pub color_plot_background: bool,
    /// Outline stroke colour for tick text (`textStroke:`).
    pub text_stroke: Option<Color>,
    /// Whether `textStroke:` named `var(--plot-background)`.
    pub text_stroke_plot_background: bool,
    /// Whether `textStroke: null` explicitly disabled the text stroke.
    pub text_stroke_disabled: bool,
    /// Opacity multiplier for `textStroke` (`textStrokeOpacity:`).
    pub text_stroke_opacity: Option<f64>,
    /// Stroke width in pixels for `textStroke` (`textStrokeWidth:`).
    pub text_stroke_width: Option<f64>,
}

impl AxisMarkOptions {
    /// Resolve `color:` for the active theme ink.
    #[must_use]
    pub fn color_in(&self, ink: crate::ink::ChartInk) -> Option<Color> {
        if self.color_plot_background {
            Some(ink.background)
        } else {
            self.color
        }
    }

    /// Resolve `textStroke:` for the active theme ink.
    #[must_use]
    pub fn text_stroke_in(&self, ink: crate::ink::ChartInk) -> Option<Color> {
        if self.text_stroke_disabled {
            None
        } else if self.text_stroke_plot_background {
            Some(ink.background)
        } else {
            self.text_stroke
        }
    }
}

/// Kind and options carried by an explicit axis or grid mark.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisMarkConfig {
    /// Which of the 8 axis/grid marks this is.
    pub kind: AxisMarkKind,
    /// Parsed axis/grid-specific options.
    pub options: AxisMarkOptions,
}

/// Whether the plot explicitly enabled, disabled, or left unset its implicit axis
/// for a positional or facet scale (`xAxis`, `yAxis`, `fxAxis`, `fyAxis`, `axis`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImplicitAxisState {
    /// Neither the axis-specific key nor `axis` was explicitly set.
    #[default]
    Unset,
    /// Explicitly disabled (`null` or `false`).
    Off,
    /// Explicitly requested (`top`, `bottom`, `left`, `right`, `both`, or `true`).
    On,
}

/// Plot-level axis/grid overrides read from a `PlotNode` so explicit `axis*`
/// and `grid*` marks follow the implicit axis suppression rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlotAxisOverrides {
    /// State of `xAxis` (falling back to `axis`).
    pub x: ImplicitAxisState,
    /// State of `yAxis` (falling back to `axis`).
    pub y: ImplicitAxisState,
    /// State of `fxAxis` (falling back to `axis`).
    pub fx: ImplicitAxisState,
    /// State of `fyAxis` (falling back to `axis`).
    pub fy: ImplicitAxisState,
    /// Whether `xGrid` or `grid` was explicitly set to a boolean.
    pub x_grid_explicit: bool,
    /// Whether `yGrid` or `grid` was explicitly set to a boolean.
    pub y_grid_explicit: bool,
}

/// Parse an axis/grid mark's options, resolving `$param` references via `params`.
fn parse_axis_mark_options(mark: &Mark, params: &IndexMap<String, ParamNode>) -> AxisMarkOptions {
    let val = |key: &str| {
        mark.options
            .get(key)
            .and_then(|o| resolve_option_value(o, params))
    };
    let finite = |key: &str| val(key).and_then(spec_number);
    let numeric_str = |v: &SpecValue| match v {
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        SpecValue::String(s) => s
            .trim()
            .strip_suffix("px")
            .unwrap_or(s.trim())
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite()),
        _ => None,
    };

    let max_ticks = brightfield_spec::layout::MAX_TICK_COUNT;
    let (ticks_count, ticks_values) = match val("ticks") {
        Some(SpecValue::Integer(n)) if (0..=max_ticks as i64).contains(n) => {
            (Some(*n as usize), None)
        }
        Some(SpecValue::Float(f)) if f.is_finite() && (0.0..=max_ticks as f64).contains(f) => {
            (Some(f.round() as usize), None)
        }
        Some(SpecValue::Array(items)) => {
            let parsed: Vec<TickValue> = items
                .iter()
                .filter_map(|item| match item {
                    SpecValue::Integer(n) => Some(TickValue::Number(*n as f64)),
                    SpecValue::Float(f) if f.is_finite() => Some(TickValue::Number(*f)),
                    SpecValue::String(s) => Some(TickValue::Text(s.clone())),
                    _ => None,
                })
                .collect();
            (None, Some(parsed))
        }
        _ => (None, None),
    };

    let tick_format = val("tickFormat").and_then(|v| match read_tick_format(v) {
        TickFormatReading::Format(fmt) => Some(fmt),
        _ => None,
    });

    let label = match val("label") {
        Some(SpecValue::Null) => Some(None),
        Some(SpecValue::String(s)) => Some(Some(s.clone())),
        _ => None,
    };
    let label_anchor = val("labelAnchor").and_then(|v| match v {
        SpecValue::String(s) => LabelAnchor::from_wire(s),
        _ => None,
    });
    let label_arrow = val("labelArrow").and_then(|v| match v {
        SpecValue::Bool(true) => Some(LabelArrow::Auto),
        SpecValue::Bool(false) | SpecValue::Null => Some(LabelArrow::None),
        SpecValue::String(s) => LabelArrow::from_wire(s),
        _ => None,
    });

    let (color, color_plot_background) = match val("color") {
        Some(SpecValue::String(s)) if is_colour_literal(s) => {
            if crate::mark::names_plot_background(s) {
                (Some(crate::ink::ChartInk::LIGHT.background), true)
            } else {
                (crate::mark::parse_colour_literal(s), false)
            }
        }
        _ => (None, false),
    };

    let (text_stroke, text_stroke_plot_background, text_stroke_disabled) = match val("textStroke") {
        Some(SpecValue::Null) => (None, false, true),
        Some(SpecValue::String(s)) if is_colour_literal(s) => {
            if crate::mark::names_plot_background(s) {
                (Some(crate::ink::ChartInk::LIGHT.background), true, false)
            } else {
                (crate::mark::parse_colour_literal(s), false, false)
            }
        }
        _ => (None, false, false),
    };

    AxisMarkOptions {
        ticks_count,
        ticks_values,
        tick_spacing: finite("tickSpacing").filter(|s| *s > 0.0),
        tick_size: finite("tickSize"),
        tick_padding: finite("tickPadding"),
        tick_rotate: finite("tickRotate"),
        tick_format,
        label,
        label_anchor,
        label_arrow,
        label_offset: finite("labelOffset"),
        color,
        color_plot_background,
        text_stroke,
        text_stroke_plot_background,
        text_stroke_disabled,
        text_stroke_opacity: val("textStrokeOpacity").and_then(numeric_str),
        text_stroke_width: val("textStrokeWidth")
            .and_then(numeric_str)
            .filter(|w| *w >= 0.0),
    }
}

/// Read plot-level `xAxis`/`yAxis`/`fxAxis`/`fyAxis`/`axis` and `xGrid`/`yGrid`/`grid`
/// overrides from a [`PlotNode`].
fn read_plot_axis_overrides(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> PlotAxisOverrides {
    let resolved = |key: &str| match plot.attributes.get(key)? {
        SpecValue::Param(r) => match params.get(&r.0)? {
            ParamNode::Value(v) => Some(v),
            _ => None,
        },
        v => Some(v),
    };
    let axis_state = |own: &str, sides: &[&str]| -> ImplicitAxisState {
        let Some(v) = resolved(own).or_else(|| resolved("axis")) else {
            return ImplicitAxisState::Unset;
        };
        match v {
            SpecValue::Null | SpecValue::Bool(false) => ImplicitAxisState::Off,
            SpecValue::Bool(true) => ImplicitAxisState::On,
            SpecValue::String(s) => {
                let lower = s.trim().to_ascii_lowercase();
                if lower == "both" || sides.iter().any(|side| *side == lower) {
                    ImplicitAxisState::On
                } else {
                    ImplicitAxisState::Unset
                }
            }
            _ => ImplicitAxisState::Unset,
        }
    };
    let grid_explicit = |own: &str| {
        resolved(own).and_then(grid_switch).is_some()
            || resolved("grid").and_then(grid_switch).is_some()
    };
    PlotAxisOverrides {
        x: axis_state("xAxis", &["top", "bottom"]),
        y: axis_state("yAxis", &["left", "right"]),
        fx: axis_state("fxAxis", &["top", "bottom"]),
        fy: axis_state("fyAxis", &["left", "right"]),
        x_grid_explicit: grid_explicit("xGrid"),
        y_grid_explicit: grid_explicit("yGrid"),
    }
}

/// Maps visual encoding channels to column names in the RecordBatch, plus any
/// channels bound to a constant **literal** value (e.g. `y: 0` for a baseline
/// rule, or `fill: steelblue` for constant ink). Columns and literals are kept
/// in separate maps so existing column-based renderers are unaffected;
/// renderers that accept constants read [`ChannelMap::literal`] or
/// [`ChannelMap::colour`].
///
/// It also carries the mark options that are not channels and that a
/// RENDERER (rather than a lowerer) reads — see [`ChannelMap::label`] and
/// [`ChannelMap::equal_aspect`]. This is the route such an option has:
/// [`crate::mark::MarkRenderer::render`] and
/// [`crate::mark::MarkRenderer::augment_scales`] are handed a batch, a channel
/// map and a scale set, not the mark itself.
#[derive(Debug, Clone, Default)]
pub struct ChannelMap {
    map: HashMap<Channel, String>,
    literals: HashMap<Channel, f64>,
    colours: HashMap<Channel, Color>,
    /// The colour channels that wrote `var(--plot-background)`: painted in the
    /// surface of whichever theme draws them ([`ChannelMap::colour_in`]).
    plot_background: Vec<Channel>,
    /// The non-positional channels bound to a `$param`, which this build does
    /// not draw from yet but which read data all the same.
    param_bound: Vec<Channel>,
    /// What a computed channel is called where a person reads it. Its column's
    /// own name is internal.
    computed_labels: HashMap<Channel, String>,
    label: Option<LabelForm>,
    equal_aspect: bool,
    dx: Option<f64>,
    dy: Option<f64>,
    font_size: Option<f32>,
    frame_anchor: Option<FrameAnchor>,
    inset: Option<f64>,
    opacity: Option<f64>,
    opacity_column: Option<String>,
    opacity_ranges: OpacityRanges,
    opacity_scale: crate::opacity::OpacityScale,
    stack_series_rank: Option<HashMap<Option<String>, usize>>,
    filter_column: Option<String>,
    row_select: Option<RowSelect>,
    r_domain: Option<(f64, f64)>,
    r_range: Option<(f64, f64)>,
    literal_texts: Option<Vec<Option<String>>>,
    symbol_domain: Option<Vec<String>>,
    symbol_range: Option<Vec<Symbol>>,
    symbol_filled: Option<bool>,
    projection: MarkProjection,
    fixed_domains: FixedDomains,
    beside_cartesian_layers: bool,
    scale_types: PlotScales,
    axis_tuning: (AxisTuning, AxisTuning),
    bands: Vec<Channel>,
    ordered_bands: Vec<Channel>,
    /// The output column of the first channel that splits a binned rect's bars,
    /// and what a person calls it.
    stack_group: Option<(String, String)>,
    /// The column a stacked binned rect's segments are measured by, before the
    /// stack divides or places them.
    stack_measure: Option<String>,
    bar_stack: Option<BarStack>,
    area_stack: Option<BarStack>,
    rect_stack: Option<BarStack>,
    facets: MarkFacets,
    specialist: SpecialistOptions,
    grid_bins: Option<i64>,
    grid_cell_size: (Option<f64>, Option<f64>),
    style: MarkStyle,
    axis_mark: Option<AxisMarkConfig>,
    plot_axis_overrides: PlotAxisOverrides,
}

/// The range each opacity option's column is held to, clear at the first end and
/// solid at the second. `None` for one that is not held.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct OpacityRanges {
    /// `opacity:`.
    pub all: Option<(f64, f64)>,
    /// `fillOpacity:`.
    pub fill: Option<(f64, f64)>,
    /// `strokeOpacity:`.
    pub stroke: Option<(f64, f64)>,
}

/// The two axes of a bar that stacks the rows sharing a category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarStack {
    /// The axis the categories are on.
    pub band: Channel,
    /// The axis the rows are stacked along.
    pub value: Channel,
    /// Whether the mark is drawn with no categories, its rows then making one
    /// stack: true of a waffle, where a bar draws nothing.
    pub whole: bool,
}

/// The channels a mark kind draws as bands of categories: a bar's band axis and
/// both of a cell's axes, as [`MarkKind::band_channels`] names them. These
/// renderers size each bar or cell to a band's width, so a continuous scale on
/// one of these channels leaves them nothing to draw.
///
/// Observable Plot puts these channels on a band scale whatever the column
/// holds, so a number column there (a month, an hour) reads as categories in
/// ascending order. [`ChannelMap::wants_band`] is how scale inference asks.
pub fn band_channels_of(kind: MarkKind) -> impl Iterator<Item = Channel> {
    kind.band_channels()
        .iter()
        .filter_map(|name| Channel::from_wire(name))
}

/// Whether `plot` writes a continuous scale this build draws on `axis`: a
/// `linear`, `log` or `symlog` `xScale` / `yScale`, or a `$param` there whose
/// value in `params` is one. Any other word (`band`, `ordinal`, `point`) is
/// not one and leaves a banding mark's band in place, and so does a `$param`
/// that holds no string, which the spec reads as naming no scale.
fn written_continuous(
    plot: &PlotNode,
    axis: PlotAxis,
    params: &IndexMap<String, ParamNode>,
) -> bool {
    let Some(key) = plot_scale_key(axis) else {
        return false;
    };
    let name = match plot.attributes.get(key) {
        Some(SpecValue::String(name)) => Some(name.as_str()),
        Some(SpecValue::Param(r)) => match params.get(&r.0) {
            Some(ParamNode::Value(SpecValue::String(name))) => Some(name.as_str()),
            _ => None,
        },
        _ => None,
    };
    name.is_some_and(|name| ScaleType::from_wire(name).is_some())
}

/// Extract a finite `f64` from a `SpecValue` integer or float.
fn spec_number(val: &SpecValue) -> Option<f64> {
    match val {
        SpecValue::Integer(i) => Some(*i as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

/// Parse a CSS font-size string (`12`, `12px`, `9pt`, `1.2em`) into logical
/// pixels, using the default text mark size (`11.0` px) for `em`.
#[must_use]
pub fn parse_font_size_str(s: &str) -> Option<f32> {
    const DEFAULT_EM_PX: f64 = 11.0;
    const PX_PER_PT: f64 = 96.0 / 72.0;
    let trimmed = s.trim();
    let px = if let Some(num) = trimmed.strip_suffix("px") {
        num.trim().parse::<f64>().ok()
    } else if let Some(num) = trimmed.strip_suffix("pt") {
        num.trim().parse::<f64>().ok().map(|v| v * PX_PER_PT)
    } else if let Some(num) = trimmed.strip_suffix("em") {
        num.trim().parse::<f64>().ok().map(|v| v * DEFAULT_EM_PX)
    } else {
        trimmed.parse::<f64>().ok()
    };
    px.filter(|v| v.is_finite() && *v > 0.0).map(|v| v as f32)
}

/// Parse a `fontSize` option value into logical pixels: a positive finite
/// number, a plain numeric string, a `<n>px` string, a `<n>pt` string
/// (`4/3 px` per CSS point), or a `<n>em` string scaled against the default
/// text mark size (`11.0` px).
fn parse_font_size(val: &SpecValue) -> Option<f32> {
    match val {
        SpecValue::Integer(i) => {
            let v = *i as f64;
            (v.is_finite() && v > 0.0).then_some(v as f32)
        }
        SpecValue::Float(f) => (f.is_finite() && *f > 0.0).then_some(*f as f32),
        SpecValue::String(s) => parse_font_size_str(s),
        _ => None,
    }
}

/// Resolve a mark option to a `SpecValue`, dereferencing a `$param` through
/// `params` when it holds a static `ParamNode::Value`.
fn resolve_option_value<'a>(
    opt: &'a ValueOrParamRef<SpecValue>,
    params: &'a IndexMap<String, ParamNode>,
) -> Option<&'a SpecValue> {
    match opt {
        ValueOrParamRef::Value(v) => Some(v),
        ValueOrParamRef::Param(r) => match params.get(&r.0)? {
            ParamNode::Value(v) => Some(v),
            _ => None,
        },
    }
}

/// Apply `opacity:` from a resolved `SpecValue`: a finite number or numeric
/// string sets a constant multiplier in `[0, 1]`; any other string binds a
/// numeric data column, but on a mark that draws a summary, which has no row of
/// the file's to read it from.
fn apply_opacity_option(cm: &mut ChannelMap, kind: MarkKind, v: &SpecValue) {
    if let Some(op) = spec_number(v) {
        cm.set_opacity(op);
    } else if let SpecValue::String(s) = v {
        if let Ok(op) = s.trim().parse::<f64>() {
            if op.is_finite() {
                cm.set_opacity(op);
                return;
            }
        }
        if !kind.draws_a_summary() {
            cm.set_opacity_column(s.clone());
        }
    } else if matches!(v, SpecValue::Transform(_)) && !kind.draws_a_summary() {
        cm.set_opacity_column(computed_column("opacity"));
    }
}

/// Format a literal spec value inside an inline `text: [...]` array as a label.
fn spec_value_as_label(value: &SpecValue) -> Option<String> {
    match value {
        SpecValue::String(s) => Some(s.clone()),
        SpecValue::Integer(n) => Some(n.to_string()),
        SpecValue::Float(f) => f.is_finite().then(|| (f + 0.0).to_string()),
        SpecValue::Bool(b) => Some(b.to_string()),
        SpecValue::Object(map) if map.len() == 1 => match map.get("date") {
            Some(SpecValue::String(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Resolve a plot attribute as a list of domain strings (`symbolDomain`).
fn string_list_attr(
    plot: &PlotNode,
    key: &str,
    params: &IndexMap<String, ParamNode>,
) -> Option<Vec<String>> {
    let val = match plot.attributes.get(key)? {
        SpecValue::Param(r) => match params.get(&r.0)? {
            ParamNode::Value(v) => v,
            _ => return None,
        },
        v => v,
    };
    let SpecValue::Array(items) = val else {
        return None;
    };
    items.iter().map(spec_value_as_label).collect()
}

/// Resolve a plot attribute as a non-empty list of symbol shapes (`symbolRange`).
fn symbol_list_attr(
    plot: &PlotNode,
    key: &str,
    params: &IndexMap<String, ParamNode>,
) -> Option<Vec<Symbol>> {
    let val = match plot.attributes.get(key)? {
        SpecValue::Param(r) => match params.get(&r.0)? {
            ParamNode::Value(v) => v,
            _ => return None,
        },
        v => v,
    };
    let SpecValue::Array(items) = val else {
        return None;
    };
    items
        .iter()
        .map(|item| match item {
            SpecValue::String(name) => Symbol::from_wire(name),
            _ => None,
        })
        .collect::<Option<Vec<Symbol>>>()
        .filter(|shapes| !shapes.is_empty())
}

/// Bind a resolved `fill`/`stroke` value onto `cm` without invoking
/// `from_mark` (so param-bound colours resolve silently and non-recursively).
fn apply_colour_value(cm: &mut ChannelMap, ch: Channel, value: &SpecValue) {
    match value {
        SpecValue::String(s) if is_colour_literal(s) => {
            if crate::mark::names_plot_background(s) {
                cm.insert_plot_background(ch);
            } else if let Some(colour) = crate::mark::parse_colour_literal(s) {
                cm.insert_colour(ch, colour);
            }
        }
        SpecValue::String(col) => cm.insert(ch, col.clone()),
        SpecValue::Aggregate { .. } => cm.insert(ch, AGGREGATE_COUNT_COL.to_string()),
        SpecValue::Transform(_) => cm.insert(ch, computed_column(ch.wire_name())),
        _ => {}
    }
}

/// Whether the first mark in `plot` that sets `symbol:` fills its shapes,
/// resolving `$param` refs for `fill` and `stroke` to match the symbol
/// legend's filled/outlined default without emitting per-layer warnings.
fn plot_symbols_filled(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> Option<bool> {
    plot.items.iter().find_map(|item| match item {
        Component::Mark(mark) if mark.options.contains_key("symbol") => {
            let mut cm = ChannelMap::new();
            for (ch, key) in [(Channel::Fill, "fill"), (Channel::Stroke, "stroke")] {
                if let Some(opt) = mark.options.get(key) {
                    if let Some(value) = resolve_option_value(opt, params) {
                        apply_colour_value(&mut cm, ch, value);
                    }
                }
            }
            Some(crate::mark::mark_is_filled(
                &cm,
                crate::ink::ChartInk::LIGHT,
            ))
        }
        _ => None,
    })
}

/// Read a two-number plot attribute (`rDomain`, `rRange`), resolving a `$param`
/// through `params` when written as a parameter reference.
fn numeric_pair_attr(
    plot: &PlotNode,
    key: &str,
    params: &IndexMap<String, ParamNode>,
) -> Option<(f64, f64)> {
    let val = match plot.attributes.get(key)? {
        SpecValue::Param(r) => match params.get(&r.0)? {
            ParamNode::Value(v) => v,
            _ => return None,
        },
        v => v,
    };
    let SpecValue::Array(items) = val else {
        return None;
    };
    if items.len() != 2 {
        return None;
    }
    Some((spec_number(&items[0])?, spec_number(&items[1])?))
}

/// Whether `plot` holds a mark, other than a `geo` one, that binds both `x`
/// and `y` to columns: the layer whose scales a `geo` backdrop on an
/// unprojected plot draws in ([`ChannelMap::draws_in_plot_scales`]).
fn binds_cartesian_layer(plot: &PlotNode) -> bool {
    plot.items.iter().any(|item| match item {
        Component::Mark(mark) if mark.kind != MarkKind::Geo => {
            let cm = ChannelMap::from_mark(mark);
            cm.get(Channel::X).is_some() && cm.get(Channel::Y).is_some()
        }
        _ => false,
    })
}

/// What the plot's map projection means for one mark on it.
///
/// A projection is a plot attribute in Mosaic, as it is in Observable Plot, and
/// it replaces the plot's x and y scales. So the question is never "which
/// projection did this mark ask for" — it is "what does the plot's projection do
/// to this mark", and there are exactly four answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkProjection {
    /// The plot names no projection. The mark draws at its raw column numbers
    /// on cartesian axes — every scatter, bar and line in the build.
    #[default]
    None,
    /// The plot names a projection and this mark draws through it.
    Through(crate::mark::Projection),
    /// A `geo` mark on a plot that names no projection. Its longitudes and
    /// latitudes are taken as they stand, in degrees, which is the plate
    /// carrée ([`crate::mark::Projection::Equirectangular`] is the identity),
    /// so it draws as that projection does. What sets it apart from
    /// `Through(Equirectangular)` is that the plot's x and y are still
    /// cartesian axes in degrees: a `geo` layer behind a scatter of
    /// longitudes and latitudes draws in that scatter's scales rather than
    /// fitting its own, and the plot keeps its frame
    /// ([`ChannelMap::draws_in_plot_scales`]).
    PlateCarree,
    /// The plot names a projection and this mark's kind cannot draw through it
    /// ([`MarkKind::draws_through_a_projection`](brightfield_spec::vocab::MarkKind::draws_through_a_projection)).
    ///
    /// **The mark is not drawn.** The plot's axes are in the projection's planar
    /// units — a Mercator `v` of 1.47 where the column says 64 — so drawing this
    /// mark's degrees against them puts a second coordinate system on top of the
    /// first, which reads as a picture rather than as an error. `render_entry`
    /// (`crate::scene`) is the one place that acts on this, and
    /// `ParseWarning::MarkCannotProject` is what tells the author.
    Undrawable(crate::mark::Projection),
}

impl MarkProjection {
    /// What `plot`'s projection means for a mark of kind `kind`.
    ///
    /// **The one delivery of a projection to a mark in the build.** `plot` is
    /// `None` for a mark with no owning plot node.
    ///
    /// A `geo` mark is the one kind that projects even when the plot names
    /// nothing: its column holds longitude/latitude geometry and there is no
    /// cartesian reading of it, so an unnamed projection means the plate carrée
    /// rather than no projection at all — which is what this build has always
    /// drawn for a `geo` mark on a bare plot.
    #[must_use]
    pub fn of(kind: MarkKind, plot: Option<&PlotNode>) -> Self {
        Self::of_resolved(
            kind,
            plot.and_then(brightfield_spec::layout::resolve_projection),
        )
    }

    /// [`MarkProjection::of`] when the plot's projection has already been
    /// resolved — the live-rebuild path, which reads the plot node before it
    /// swaps the spec and cannot hold the borrow across it. The one decision
    /// lives here; `of` is a thin wrapper that resolves first.
    #[must_use]
    pub fn of_resolved(
        kind: MarkKind,
        named: Option<brightfield_spec::layout::ResolvedProjection>,
    ) -> Self {
        match (kind, named) {
            (MarkKind::Geo, None) => Self::PlateCarree,
            (MarkKind::Geo, Some(named)) => Self::Through(crate::mark::Projection::from(named)),
            (_, None) => Self::None,
            (kind, Some(named)) if kind.draws_through_a_projection() => {
                Self::Through(crate::mark::Projection::from(named))
            }
            (_, Some(named)) => Self::Undrawable(crate::mark::Projection::from(named)),
        }
    }

    /// The projection this mark DRAWS through. `None` when it draws cartesian,
    /// and `None` when the plot's projection leaves it undrawable.
    #[must_use]
    pub fn drawn(self) -> Option<crate::mark::Projection> {
        match self {
            Self::Through(p) => Some(p),
            Self::PlateCarree => Some(crate::mark::Projection::Equirectangular),
            Self::None | Self::Undrawable(_) => None,
        }
    }

    /// Whether the plot's projection leaves this mark undrawable.
    #[must_use]
    pub fn is_undrawable(self) -> bool {
        matches!(self, Self::Undrawable(_))
    }

    /// The projection the PLOT names, whether or not this mark can draw through
    /// it. What the plot's axes are in.
    #[must_use]
    pub fn on_the_plot(self) -> Option<crate::mark::Projection> {
        match self {
            Self::Through(p) | Self::Undrawable(p) => Some(p),
            Self::None | Self::PlateCarree => None,
        }
    }
}

impl ChannelMap {
    /// Create an empty channel map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a channel -> column mapping.
    pub fn insert(&mut self, channel: Channel, column: String) {
        self.map.insert(channel, column);
    }

    /// Insert a channel -> constant literal value (e.g. `y: 0`).
    pub fn insert_literal(&mut self, channel: Channel, value: f64) {
        self.literals.insert(channel, value);
    }

    /// Insert a channel -> constant COLOUR (e.g. `fill: steelblue`).
    pub fn insert_colour(&mut self, channel: Channel, colour: Color) {
        self.plot_background.retain(|c| *c != channel);
        self.colours.insert(channel, colour);
    }

    /// Bind a channel to the page behind the plot, `var(--plot-background)` —
    /// Observable Plot's own name for it. It reads as a constant colour to
    /// [`ChannelMap::colour`] (the light surface), and as the surface of the
    /// theme drawn to [`ChannelMap::colour_in`], which is what a renderer
    /// paints with.
    pub fn insert_plot_background(&mut self, channel: Channel) {
        self.colours
            .insert(channel, crate::ink::ChartInk::LIGHT.background);
        if !self.plot_background.contains(&channel) {
            self.plot_background.push(channel);
        }
    }

    /// The constant colour bound to a channel as `ink` paints it: the colour
    /// written, or for `var(--plot-background)` the chart surface of `ink`'s
    /// theme.
    #[must_use]
    pub fn colour_in(&self, channel: Channel, ink: crate::ink::ChartInk) -> Option<Color> {
        if self.plot_background.contains(&channel) {
            return Some(ink.background);
        }
        self.colour(channel)
    }

    /// The constant colour bound to a channel, if the spec wrote a colour
    /// literal there rather than a column name.
    ///
    /// A channel is never in both this map and [`ChannelMap::get`]'s — a
    /// colour-channel string is one or the other, decided lexically by
    /// [`is_colour_literal`]. A renderer that consults this FIRST and the
    /// column path second therefore cannot double-resolve.
    pub fn colour(&self, channel: Channel) -> Option<Color> {
        self.colours.get(&channel).copied()
    }

    /// Look up the column name for a channel.
    pub fn get(&self, channel: Channel) -> Option<&str> {
        self.map.get(&channel).map(|s| s.as_str())
    }

    /// What a computed channel (`{ sql: }`, a transform) is called where a
    /// person reads it, or `None` for a channel that names its column.
    #[must_use]
    pub fn computed_label(&self, channel: Channel) -> Option<&str> {
        self.computed_labels.get(&channel).map(String::as_str)
    }

    /// Look up the constant literal value bound to a channel, if any.
    pub fn literal(&self, channel: Channel) -> Option<f64> {
        self.literals.get(&channel).copied()
    }

    /// Iterator over channels bound to a literal value.
    pub fn literals_iter(&self) -> impl Iterator<Item = (Channel, f64)> + '_ {
        self.literals.iter().map(|(c, v)| (*c, *v))
    }

    /// True if the channel is mapped to a column.
    pub fn has(&self, channel: Channel) -> bool {
        self.map.contains_key(&channel)
    }

    /// Set the in-bar label form (the `label:` mark option).
    pub fn set_label(&mut self, label: LabelForm) {
        self.label = Some(label);
    }

    /// The label form this mark asked to print on its own geometry, or `None`
    /// when it wrote no `label:` — which is every mark in the corpus that
    /// predates the option, so an unlabelled mark draws exactly as before.
    #[must_use]
    pub fn label(&self) -> Option<LabelForm> {
        self.label
    }

    /// Set whether this mark asked for an equal-aspect frame — see
    /// [`ChannelMap::equal_aspect`].
    pub fn set_equal_aspect(&mut self, on: bool) {
        self.equal_aspect = on;
    }

    /// Set the outline width this mark asked for (the `strokeWidth:` mark
    /// option), in pixels.
    pub fn set_stroke_width(&mut self, width: f64) {
        self.style.stroke_width = Some(NumberOrColumn::Number(width));
    }

    /// Hand an `image` mark the pictures read so far.
    pub fn set_pictures(&mut self, pictures: std::sync::Arc<crate::mark::Pictures>) {
        self.specialist.set_pictures(pictures);
    }

    /// Set the horizontal pixel offset (`dx:` mark option).
    pub fn set_dx(&mut self, dx: f64) {
        self.dx = Some(dx);
    }

    /// Horizontal pixel offset (`dx:`), read by `crate::mark::TextRenderer`.
    #[must_use]
    pub fn dx(&self) -> Option<f64> {
        self.dx
    }

    /// Set the vertical pixel offset (`dy:` mark option).
    pub fn set_dy(&mut self, dy: f64) {
        self.dy = Some(dy);
    }

    /// Vertical pixel offset (`dy:`), read by `crate::mark::TextRenderer`.
    #[must_use]
    pub fn dy(&self) -> Option<f64> {
        self.dy
    }

    /// Set the label font size in logical pixels (`fontSize:` mark option).
    pub fn set_font_size(&mut self, size: f32) {
        self.font_size = Some(size);
    }

    /// Label font size in logical pixels (`fontSize:`), read by
    /// `crate::mark::TextRenderer`.
    #[must_use]
    pub fn font_size(&self) -> Option<f32> {
        self.font_size
    }

    /// Set the plot frame anchor (`frameAnchor:` mark option).
    pub fn set_frame_anchor(&mut self, anchor: FrameAnchor) {
        self.frame_anchor = Some(anchor);
    }

    /// Plot frame anchor (`frameAnchor:`), read by `crate::mark::TextRenderer`.
    #[must_use]
    pub fn frame_anchor(&self) -> Option<FrameAnchor> {
        self.frame_anchor
    }

    /// Set the rectangle inset in pixels (`inset:` mark option).
    pub fn set_inset(&mut self, inset: f64) {
        self.inset = Some(inset);
    }

    /// The columns the mark's plot is split into small multiples by, `fx`
    /// across and `fy` down; empty for a mark drawn whole in every panel.
    #[must_use]
    pub fn facets(&self) -> &MarkFacets {
        &self.facets
    }

    /// Bin count used by a density-family lowerer (`raster`, `heatmap`,
    /// `contour`, `density*`), when resolved from a spec mark.
    #[must_use]
    pub fn grid_bins(&self) -> Option<i64> {
        self.grid_bins
    }

    /// Known data-unit cell pitch `(dx, dy)` for a density-family mark whose
    /// enclosing plot fixed numeric `xDomain` / `yDomain` ends. `None` on axes
    /// without fixed ends so renderers fall back to occupied-centre spacing.
    #[must_use]
    pub fn grid_cell_size(&self) -> (Option<f64>, Option<f64>) {
        self.grid_cell_size
    }

    /// Uniform inset fallback in pixels (`inset:`) for per-side insets, read
    /// through `mark_side_insets` (by `BarRenderer`, `RectRenderer`,
    /// `CellRenderer`, `FrameRenderer`, `TickRenderer` and `RuleRenderer`) and
    /// directly by `ArrowRenderer`.
    #[must_use]
    pub fn inset(&self) -> Option<f64> {
        self.inset
    }

    /// The options only the specialist marks read, empty for any other mark.
    #[must_use]
    pub fn specialist(&self) -> &SpecialistOptions {
        &self.specialist
    }

    /// The same options, for a layer drawn a panel at a time to hold a scale
    /// over all of its rows.
    pub fn specialist_mut(&mut self) -> &mut SpecialistOptions {
        &mut self.specialist
    }

    /// The paint options the mark sets: its opacities, stroke, dashes, blending
    /// and offsets, drawn by the renderers through one painter.
    #[must_use]
    pub fn style(&self) -> &MarkStyle {
        &self.style
    }

    /// Set the paint options, for a map built without a mark behind it.
    pub fn set_style(&mut self, style: MarkStyle) {
        self.style = style;
    }

    /// Explicit axis/grid mark kind and options, when this map belongs to an
    /// `axis*` or `grid*` mark.
    #[must_use]
    pub fn axis_mark(&self) -> Option<&AxisMarkConfig> {
        self.axis_mark.as_ref()
    }

    /// Set explicit axis/grid configuration (used by unit tests and custom builders).
    pub fn set_axis_mark(&mut self, config: AxisMarkConfig) {
        self.axis_mark = Some(config);
    }

    /// Plot-level implicit axis/grid overrides read from the enclosing plot.
    #[must_use]
    pub fn plot_axis_overrides(&self) -> PlotAxisOverrides {
        self.plot_axis_overrides
    }

    /// Set the constant mark opacity multiplier in `[0, 1]` (`opacity:` mark option).
    pub fn set_opacity(&mut self, opacity: f64) {
        self.opacity = Some(opacity.clamp(0.0, 1.0));
        self.opacity_column = None;
    }

    /// Constant mark opacity multiplier in `[0, 1]` (`opacity:`), read by every
    /// mark renderer.
    #[must_use]
    pub fn opacity(&self) -> Option<f64> {
        self.opacity
    }

    /// Bind `opacity:` to a numeric data column.
    pub fn set_opacity_column(&mut self, col: String) {
        self.opacity_column = Some(col);
        self.opacity = None;
    }

    /// Numeric column bound to `opacity:`, when the mark wrote a column name
    /// rather than a constant number.
    #[must_use]
    pub fn opacity_column(&self) -> Option<&str> {
        self.opacity_column.as_deref()
    }

    /// Bind a mark's own `filter:` option to the batch column holding its
    /// per-row truthiness values (either a source column or `__bf_filter`).
    pub fn set_filter_column(&mut self, col: String) {
        self.filter_column = Some(col);
    }

    /// Batch column holding the mark's own `filter:` values, if any. Scales
    /// still cover every row of the batch; only rows where this column is
    /// truthy are drawn.
    #[must_use]
    pub fn filter_column(&self) -> Option<&str> {
        self.filter_column.as_deref()
    }

    /// Hold the opacity columns to `ranges` in place of the ranges of the rows
    /// drawn. A layer drawn a panel at a time sets them, so a value looks the
    /// same in each.
    pub fn set_opacity_ranges(&mut self, ranges: OpacityRanges) {
        self.opacity_ranges = ranges;
    }

    /// The ranges [`ChannelMap::set_opacity_ranges`] held.
    #[must_use]
    pub fn opacity_ranges(&self) -> OpacityRanges {
        self.opacity_ranges
    }

    /// Hold the plot-wide series rank for a stacked mark drawn a panel at a
    /// time, so every facet panel stacks series in the same order as scale
    /// inference.
    pub(crate) fn set_stack_series_rank(&mut self, rank: HashMap<Option<String>, usize>) {
        self.stack_series_rank = Some(rank);
    }

    /// The plot-wide series rank held by [`Self::set_stack_series_rank`].
    #[must_use]
    pub(crate) fn stack_series_rank(&self) -> Option<&HashMap<Option<String>, usize>> {
        self.stack_series_rank.as_ref()
    }

    /// What the owning plot writes of its opacity scale: the opacities its
    /// range lists and whether the scale is straight, logarithmic or stepped.
    /// A mark outside a plot has the plain scale.
    #[must_use]
    pub fn opacity_scale(&self) -> &crate::opacity::OpacityScale {
        &self.opacity_scale
    }

    /// Set the owning plot's explicit `rDomain: [d0, d1]` for radial scaling.
    pub fn set_r_domain(&mut self, domain: (f64, f64)) {
        self.r_domain = Some(domain);
    }

    /// The owning plot's explicit `rDomain: [d0, d1]`, if set.
    #[must_use]
    pub fn r_domain(&self) -> Option<(f64, f64)> {
        self.r_domain
    }

    /// Set the owning plot's explicit `rRange: [r0, r1]` for radial scaling.
    pub fn set_r_range(&mut self, range: (f64, f64)) {
        self.r_range = Some(range);
    }

    /// The owning plot's explicit `rRange: [r0, r1]`, if set.
    #[must_use]
    pub fn r_range(&self) -> Option<(f64, f64)> {
        self.r_range
    }

    /// Set inline literal text values (`text: ['2019']` or dataless literal text).
    pub fn set_literal_texts(&mut self, texts: Vec<Option<String>>) {
        self.literal_texts = Some(texts);
    }

    /// Inline literal text values bound to `text:`, if any.
    #[must_use]
    pub fn literal_texts(&self) -> Option<&[Option<String>]> {
        self.literal_texts.as_deref()
    }

    /// Return a copy of this map with multi-element inline `text:` literals
    /// compacted to `kept_rows`, or `None` when no remapping is needed (no
    /// `literal_texts`, or a single-element array that repeats across rows).
    #[must_use]
    pub fn with_rows(&self, kept_rows: &[usize]) -> Option<Self> {
        let texts = self.literal_texts.as_ref().filter(|t| t.len() > 1)?;
        let mut copy = self.clone();
        copy.literal_texts = Some(
            kept_rows
                .iter()
                .map(|&row| texts.get(row).cloned().flatten())
                .collect(),
        );
        Some(copy)
    }

    /// Set the owning plot's explicit `symbolDomain` category order.
    pub fn set_symbol_domain(&mut self, domain: Vec<String>) {
        self.symbol_domain = Some(domain);
    }

    /// The owning plot's explicit `symbolDomain`, if set.
    #[must_use]
    pub fn symbol_domain(&self) -> Option<&[String]> {
        self.symbol_domain.as_deref()
    }

    /// Set the owning plot's explicit `symbolRange` shape cycle.
    pub fn set_symbol_range(&mut self, range: Vec<Symbol>) {
        self.symbol_range = Some(range);
    }

    /// The owning plot's explicit `symbolRange`, if set.
    #[must_use]
    pub fn symbol_range(&self) -> Option<&[Symbol]> {
        self.symbol_range.as_deref()
    }

    /// Record whether the plot's symbol scale defaults to filled shapes.
    pub fn set_symbol_filled(&mut self, filled: bool) {
        self.symbol_filled = Some(filled);
    }

    /// Whether the plot's symbol scale defaults to filled shapes, when known.
    #[must_use]
    pub fn symbol_filled(&self) -> Option<bool> {
        self.symbol_filled
    }

    /// Set the row-picking mode (`select: first|last|minX|maxX|minY|maxY`) for
    /// this mark.
    pub fn set_row_select(&mut self, select: Option<RowSelect>) {
        self.row_select = select;
    }

    /// Row-picking mode (`select:`), when this mark kind supports row picking.
    #[must_use]
    pub fn row_select(&self) -> Option<RowSelect> {
        self.row_select
    }

    /// Set the transform each positional axis of this mark's plot asked for.
    /// Called by [`ChannelMap::from_mark_in`] and by tests that build a map
    /// without a spec behind it.
    pub fn set_scale_types(&mut self, scale_types: PlotScales) {
        self.scale_types = scale_types;
    }

    /// The transform each positional axis of this mark's plot asked for.
    ///
    /// A plot attribute delivered per mark, exactly as the projection is and
    /// for the same reason: `xScale` belongs to the plot, the marks on it draw
    /// through the same one, and the renderer is handed a channel map rather
    /// than the plot. `linear` on both axes for a plot that named nothing,
    /// which is the state the corpus was in before this key was read.
    #[must_use]
    pub fn scale_types(&self) -> PlotScales {
        self.scale_types
    }

    /// What this mark's plot writes for its x and y scales beside their types,
    /// delivered per mark as [`ChannelMap::scale_types`] is.
    #[must_use]
    pub fn axis_tuning(&self) -> (AxisTuning, AxisTuning) {
        self.axis_tuning
    }

    /// The transform the axis carrying `channel` asked for.
    #[must_use]
    pub fn scale_type_for(&self, channel: Channel) -> ScaleType {
        match channel {
            Channel::X | Channel::X1 | Channel::X2 => self.scale_types.x,
            Channel::Y | Channel::Y1 | Channel::Y2 => self.scale_types.y,
            _ => ScaleType::Linear,
        }
    }

    /// Set what the plot's projection means for this mark — see
    /// [`MarkProjection`]. Called by [`ChannelMap::from_mark_in`] and by tests
    /// that build a map without a spec behind it.
    pub fn set_projection(&mut self, projection: MarkProjection) {
        self.projection = projection;
    }

    /// The map projection this mark draws through, or `None` for a cartesian
    /// mark and for one the plot's projection leaves undrawable.
    ///
    /// `crate::mark::DotRenderer` reads this in both halves of its work: its
    /// `MarkRenderer::augment_scales` fits the PROJECTED coordinates rather than
    /// the raw ones, and its `MarkRenderer::render` places each point through
    /// the projection. The graticule behind them is the plot's, drawn from the
    /// scale set ([`crate::mark::PlotGraticule`]).
    #[must_use]
    pub fn projection(&self) -> Option<crate::mark::Projection> {
        self.projection.drawn()
    }

    /// What the plot's projection means for this mark, undrawability included.
    #[must_use]
    pub fn mark_projection(&self) -> MarkProjection {
        self.projection
    }

    /// Which of the owning plot's positional axes write `Domain: Fixed`.
    ///
    /// A plot pins such an axis to the domain its first composition drew, so a
    /// mark that would widen the domain there widens the pin too. A `geo`
    /// backdrop on an unprojected plot reads this to leave a fixed axis to the
    /// plot's other layers (`crate::mark::GeoRenderer`).
    #[must_use]
    pub fn fixed_domains(&self) -> FixedDomains {
        self.fixed_domains
    }

    /// Set which of the owning plot's axes write `Domain: Fixed`. Called by
    /// [`ChannelMap::from_mark_in`] and by tests that build a map without a
    /// spec behind it.
    pub fn set_fixed_domains(&mut self, fixed: FixedDomains) {
        self.fixed_domains = fixed;
    }

    /// Whether this mark's plot holds another layer, not a `geo` one, that
    /// binds both `x` and `y`. Set by [`ChannelMap::from_mark_in`] from the
    /// plot's other marks, and by tests that build a map without a spec.
    pub fn set_beside_cartesian_layers(&mut self, beside: bool) {
        self.beside_cartesian_layers = beside;
    }

    /// Whether this mark's plot holds another layer, not a `geo` one, that
    /// binds both `x` and `y`: the data a `geo` layer is drawn behind. Such a
    /// layer with a constant fill, or with no fill, is a backdrop and leaves the
    /// plot's extent to the other layers, projected or not, as they would set
    /// it with no backdrop
    /// (`a_geo_backdrop_on_a_projected_map_leaves_the_frame_to_the_points`).
    /// One whose fill reads a column, an aggregate or a `$param`
    /// ([`Self::fill_reads_data`]) still frames it. A `geo` layer with no such
    /// sibling is a map in its own right and fits its own shapes.
    #[must_use]
    pub fn beside_cartesian_layers(&self) -> bool {
        self.beside_cartesian_layers
    }

    /// Whether this mark's fill reads data: a column, an aggregate or a
    /// `$param`. A literal colour, or no fill, does not.
    #[must_use]
    pub fn fill_reads_data(&self) -> bool {
        self.get(Channel::Fill).is_some() || self.param_bound.contains(&Channel::Fill)
    }

    /// Whether this mark is a `geo` layer drawn in its plot's cartesian x and y
    /// scales: a plot that names no projection, beside a layer that binds `x`
    /// and `y` (a scatter of longitudes and latitudes, a hexbin).
    ///
    /// Such a plot stays cartesian. Its x and y are that layer's columns, in
    /// degrees, and the shapes' degrees draw through them as they stand: the
    /// geometry fits no domain of its own, records no projection on the scale
    /// set, and leaves the plot its frame and axes (`crate::mark::GeoRenderer`).
    #[must_use]
    pub fn draws_in_plot_scales(&self) -> bool {
        self.beside_cartesian_layers && matches!(self.projection, MarkProjection::PlateCarree)
    }

    /// Whether this mark wrote `aspectRatio: 1`, asking the positional axes it
    /// binds to share one px-per-unit rather than each fitting its own domain
    /// to the plot rect independently — **and is not also projected**.
    ///
    /// A mark option rather than a channel for the reason [`Self::label`]
    /// already is one: there is no column behind it, so `infer_scales` reads
    /// no channel from it. `crate::mark::DotRenderer`'s
    /// `MarkRenderer::augment_scales` implementation is the one reader — a
    /// plain `dot` mark that does not write `aspectRatio: 1` draws exactly as
    /// before, held by `augment_scales_without_the_flag_leaves_scales_untouched`
    /// in that crate's test module.
    ///
    /// # Why a projection refuses it rather than composing with it
    ///
    /// Equal-aspect exists because a point map had no projection: it widens the
    /// narrower of two positional domains until a degree of longitude and a
    /// degree of latitude occupy the same number of pixels, which is the best a
    /// cartesian frame can do at impersonating a map. A projection has already
    /// answered that question — correctly, and differently at every latitude —
    /// and the renderer aspect-fits its output, so widening on top of it would
    /// stretch a map that was right. The two are alternatives, not layers.
    ///
    /// The refusal is HERE, in the accessor a reader goes through, rather than in
    /// the setters or in the renderer — the test
    /// `equal_aspect_and_a_projection_cannot_both_apply` drives both write orders
    /// against it. A setter-side refusal would depend on which of the two was
    /// written first, and a renderer-side one would have to be repeated by each
    /// renderer that grows a projection.
    #[must_use]
    pub fn equal_aspect(&self) -> bool {
        self.equal_aspect && self.projection.on_the_plot().is_none()
    }

    /// Extract a ChannelMap from a mark's options.
    ///
    /// Scans the mark's options for known channel names (x, y, fill, etc.)
    /// and maps them to column name strings. ParamRef channels are skipped
    /// with a warning — they require reactive parameter resolution which is
    /// not yet implemented.
    ///
    /// **A colour channel is the one place a string is not always a column.**
    /// `fill: steelblue` is constant ink and `fill: species` is a column, and
    /// the string itself is the only discriminator — the same overload
    /// [`is_colour_literal`] exists to settle, and the same call the parser
    /// makes when it decides whether a binned rect carries groups. Reading both
    /// through one predicate is what keeps the two sides from disagreeing about
    /// which one a spec wrote.
    pub fn from_mark(mark: &Mark) -> Self {
        let mut cm = Self::new();
        for ch in Channel::all() {
            if let Some(val) = mark.options.get(ch.wire_name()) {
                match val {
                    ValueOrParamRef::Value(SpecValue::String(col))
                        if matches!(ch, Channel::Fill | Channel::Stroke)
                            && is_colour_literal(col) =>
                    {
                        // A colour constant is NOT a column name, so it must not
                        // be bound as one: doing that sends the renderer looking
                        // for a column no batch carries, and the fall-through
                        // paints the default mark ink — which is the whole
                        // defect this arm exists to close.
                        //
                        // Unresolvable-but-recognised forms (`currentColor`,
                        // `rgb(…)`) bind NOTHING and keep the default. That is a
                        // gap; see `mark::parse_colour_literal`.
                        if crate::mark::names_plot_background(col) {
                            cm.insert_plot_background(*ch);
                        } else if let Some(colour) = crate::mark::parse_colour_literal(col) {
                            cm.insert_colour(*ch, colour);
                        }
                    }
                    ValueOrParamRef::Value(SpecValue::String(col))
                        if *ch == Channel::Symbol && Symbol::from_wire(col.trim()).is_some() =>
                    {
                        // Constant symbol words live on `MarkStyle::symbol`, not
                        // as a data column in the symbol scale.
                    }
                    ValueOrParamRef::Value(SpecValue::String(s))
                        if *ch == Channel::Text
                            && mark.data.is_none()
                            && matches!(
                                mark.kind,
                                MarkKind::Text | MarkKind::TextX | MarkKind::TextY
                            ) =>
                    {
                        cm.set_literal_texts(vec![Some(s.clone())]);
                    }
                    ValueOrParamRef::Value(SpecValue::String(col)) => {
                        cm.insert(*ch, col.clone());
                    }
                    ValueOrParamRef::Value(SpecValue::Array(items)) if *ch == Channel::Text => {
                        let texts = items.iter().map(spec_value_as_label).collect();
                        cm.set_literal_texts(texts);
                    }
                    // Numeric literals bind the channel to a constant for all
                    // rows (e.g. `y: 0` for a baseline rule).
                    ValueOrParamRef::Value(SpecValue::Integer(i)) => {
                        cm.insert_literal(*ch, *i as f64);
                    }
                    ValueOrParamRef::Value(SpecValue::Float(f)) => {
                        cm.insert_literal(*ch, *f);
                    }
                    // A self-aggregating channel (`fill: {count:}` / `{avg:
                    // col}`) maps to the column the lowerer emits: the reserved
                    // count column for `count`, or the source column for the
                    // column-taking aggregates (aliased to itself in SQL). The
                    // renderer then reads it like any numeric fill column.
                    ValueOrParamRef::Value(SpecValue::Aggregate { func, column }) => {
                        let col = match func {
                            _ if *ch == Channel::Text => AGGREGATE_LABEL_COL.to_string(),
                            AggregateFunc::Count => AGGREGATE_COUNT_COL.to_string(),
                            AggregateFunc::Sum
                            | AggregateFunc::Avg
                            | AggregateFunc::Min
                            | AggregateFunc::Max => match column {
                                Some(c) => {
                                    let apart = (*ch == Channel::Fill)
                                        .then(|| brightfield_spec::transform::measured_apart(mark))
                                        .flatten();
                                    if apart.is_some() {
                                        cm.computed_labels.insert(*ch, c.clone());
                                    }
                                    apart.unwrap_or_else(|| c.clone())
                                }
                                None => continue,
                            },
                        };
                        cm.insert(*ch, col);
                    }
                    // A positional bin binds THREE channels off one key. The
                    // two interval channels are what the rect actually draws
                    // (its lowerer emits the low edge under the binned
                    // column's own name, or an expression's text, and the high
                    // edge under a reserved one); the bare positional channel
                    // is bound as well, so the axis still derives its title
                    // from what the author named and `infer_scales` sees a
                    // quantitative axis there.
                    ValueOrParamRef::Value(SpecValue::Bin { operand, .. }) => {
                        let (lo, hi, hi_col) = match ch {
                            Channel::X => (Channel::X1, Channel::X2, BIN_HI_X_COL),
                            Channel::Y => (Channel::Y1, Channel::Y2, BIN_HI_Y_COL),
                            // A bin on a non-positional channel has no interval
                            // to draw and no lowerer; leave it unbound rather
                            // than invent a column the batch does not carry.
                            _ => continue,
                        };
                        cm.insert(lo, operand.name().to_string());
                        cm.insert(hi, hi_col.to_string());
                        cm.insert(*ch, operand.name().to_string());
                    }
                    // A computed channel is read from the column its lowerer
                    // returns it under. On a mark that draws a bin from edge
                    // to edge, a bin binds the two edges as well, as the
                    // lifted bin above does.
                    ValueOrParamRef::Value(SpecValue::Transform(computed)) => {
                        let name = ch.wire_name();
                        if computed.expr.aggregates() && !takes_aggregate(mark.kind, name) {
                            continue;
                        }
                        let column = computed_column(name);
                        let edges = match ch {
                            Channel::X => Some((Channel::X1, Channel::X2)),
                            Channel::Y => Some((Channel::Y1, Channel::Y2)),
                            _ => None,
                        };
                        if let Some((lo, hi)) = edges.filter(|_| {
                            computed.as_bin().is_some() && draws_bin_span(mark.kind, name)
                        }) {
                            cm.insert(lo, column.clone());
                            cm.insert(hi, bin_high_column(name));
                        }
                        cm.insert(*ch, column);
                        cm.computed_labels.insert(*ch, computed.label());
                    }
                    ValueOrParamRef::Param(param_ref) => {
                        // A positional channel bound to a `$param` is projected
                        // into the query as `$param AS "<param>"` by the lowerer
                        // (Decision 2), sourced from param_state at
                        // emit time. Map it to that param-named column so the
                        // renderer reads the interpolated value — and so a
                        // param change flows through to the render. Non-positional
                        // channels (fill/stroke/size/text) bound to a param are
                        // the deferred render-only case (Decision 5).
                        if matches!(
                            ch,
                            Channel::X
                                | Channel::Y
                                | Channel::X1
                                | Channel::Y1
                                | Channel::X2
                                | Channel::Y2
                        ) {
                            cm.insert(*ch, param_ref.0.clone());
                        } else if matches!(*ch, Channel::R | Channel::Symbol) {
                            // Resolved against `params` in `from_mark_in_spec`; do not
                            // emit a false unsupported-param warning on stderr here.
                        } else if *ch == Channel::Text
                            && matches!(
                                mark.kind,
                                MarkKind::Text | MarkKind::TextX | MarkKind::TextY
                            )
                        {
                            cm.insert(Channel::Text, TEXT_VALUE_COL.to_string());
                        } else {
                            cm.param_bound.push(*ch);
                            eprintln!(
                                "warning: skipping non-positional channel `{}` \
                                 bound to param `{}` — render-only param channels \
                                 are not yet supported",
                                ch.wire_name(),
                                param_ref.to_wire()
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        // The non-channel options read here. Both are scanned outside the
        // channel loop because neither binds a column: there is no column for
        // `infer_scales` to see and no scale to be built over either.
        if let Some(ValueOrParamRef::Value(SpecValue::String(form))) = mark.options.get("label") {
            if let Some(form) = LabelForm::from_wire(form) {
                cm.set_label(form);
            }
        }
        // `aspectRatio: 1` — the one ratio this build honours. A different
        // number is not a request this renderer refuses; it is a request
        // nothing here reads yet, so it is left unbound rather than rejected,
        // the same silence an unrecognised `label:` value gets.
        let asks_equal_aspect = match mark.options.get("aspectRatio") {
            Some(ValueOrParamRef::Value(SpecValue::Integer(1))) => true,
            Some(ValueOrParamRef::Value(SpecValue::Float(f))) => (*f - 1.0).abs() < f64::EPSILON,
            _ => false,
        };
        if asks_equal_aspect {
            cm.set_equal_aspect(true);
        }
        // `dx:` / `dy:` pixel offsets (read by TextRenderer).
        if let Some(ValueOrParamRef::Value(v)) = mark.options.get("dx") {
            if let Some(dx) = spec_number(v) {
                cm.set_dx(dx);
            }
        }
        if let Some(ValueOrParamRef::Value(v)) = mark.options.get("dy") {
            if let Some(dy) = spec_number(v) {
                cm.set_dy(dy);
            }
        }
        // `fontSize:` in logical pixels or CSS `px`/`em` string (read by TextRenderer).
        if let Some(ValueOrParamRef::Value(v)) = mark.options.get("fontSize") {
            if let Some(size) = parse_font_size(v) {
                cm.set_font_size(size);
            }
        }
        // `frameAnchor:` plot frame anchor (read by TextRenderer).
        if let Some(ValueOrParamRef::Value(SpecValue::String(s))) = mark.options.get("frameAnchor")
        {
            if let Some(anchor) = FrameAnchor::from_wire(s) {
                cm.set_frame_anchor(anchor);
            }
        }
        // `inset:` in pixels; see `ChannelMap::inset` for its readers.
        if let Some(ValueOrParamRef::Value(v)) = mark.options.get("inset") {
            if let Some(inset) = spec_number(v) {
                cm.set_inset(inset);
            }
        }
        // `opacity:` as a constant in `[0, 1]` (number or numeric string) or a
        // numeric data column.
        if let Some(ValueOrParamRef::Value(v)) = mark.options.get("opacity") {
            apply_opacity_option(&mut cm, mark.kind, v);
        }
        if is_specialist(mark.kind) {
            cm.specialist = SpecialistOptions::of(mark, &IndexMap::new());
        }
        cm.style = MarkStyle::of(mark, &IndexMap::new());
        if let Some(kind) = AxisMarkKind::from_mark_kind(mark.kind) {
            cm.axis_mark = Some(AxisMarkConfig {
                kind,
                options: parse_axis_mark_options(mark, &IndexMap::new()),
            });
        }
        cm.row_select = mark_kind_row_selects(mark.kind)
            .then_some(cm.style.select)
            .flatten();
        if matches!(mark.kind, MarkKind::ErrorbarX | MarkKind::ErrorbarY) {
            let value_ch = if mark.kind == MarkKind::ErrorbarX {
                Channel::X
            } else {
                Channel::Y
            };
            if let Some(source_col) = cm.get(value_ch).map(str::to_string) {
                cm.computed_labels.entry(value_ch).or_insert(source_col);
                cm.insert(value_ch, ERRORBAR_AVG_COL.to_string());
            }
        }
        if let Some(filter) = brightfield_spec::layout::resolve_mark_filter(mark) {
            cm.set_filter_column(filter.column_name().to_string());
        }
        cm.bind_stacked_value_axis(mark, false);
        // A band channel bound to a column or to an expression over one. A
        // lifted bin or aggregate there is the lowerer's to shape, and is left
        // as it was.
        for ch in band_channels_of(mark.kind) {
            let names_categories = match mark.options.get(ch.wire_name()) {
                Some(ValueOrParamRef::Value(SpecValue::String(_))) => true,
                Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => !t.expr.aggregates(),
                _ => false,
            };
            if names_categories && cm.has(ch) {
                cm.bands.push(ch);
            }
        }
        cm.bar_stack = match mark.kind {
            MarkKind::BarY | MarkKind::WaffleY => {
                Some((Channel::X, Channel::Y, [Channel::Y1, Channel::Y2]))
            }
            MarkKind::BarX | MarkKind::WaffleX => {
                Some((Channel::Y, Channel::X, [Channel::X1, Channel::X2]))
            }
            _ => None,
        }
        .filter(|(_, _, ends)| {
            !ends
                .iter()
                .any(|end| mark.options.contains_key(end.wire_name()))
        })
        .map(|(band, value, _)| BarStack {
            band,
            value,
            whole: matches!(mark.kind, MarkKind::WaffleX | MarkKind::WaffleY),
        });
        cm.area_stack = match mark.kind {
            MarkKind::Area
                if !["x1", "x2", "y1", "y2"]
                    .iter()
                    .any(|k| mark.options.contains_key(*k)) =>
            {
                Some((Channel::X, Channel::Y))
            }
            MarkKind::AreaY
                if !(mark.options.contains_key("y1") || mark.options.contains_key("y2")) =>
            {
                Some((Channel::X, Channel::Y))
            }
            MarkKind::AreaX
                if !(mark.options.contains_key("x1") || mark.options.contains_key("x2")) =>
            {
                Some((Channel::Y, Channel::X))
            }
            _ => None,
        }
        .map(|(band, value)| BarStack {
            band,
            value,
            whole: false,
        });
        cm.rect_stack = if matches!(cm.style.series, brightfield_spec::layout::Series::One) {
            None
        } else {
            match mark.kind {
                MarkKind::Rect
                    if cm.has(Channel::Y)
                        && !(mark.options.contains_key("y1")
                            || mark.options.contains_key("y2"))
                        && cm.style.interval.is_none()
                        && mark.options.contains_key("x1")
                        && mark.options.contains_key("x2") =>
                {
                    Some(BarStack {
                        band: Channel::X,
                        value: Channel::Y,
                        whole: false,
                    })
                }
                MarkKind::RectY
                    if cm.has(Channel::Y)
                        && !(mark.options.contains_key("y1")
                            || mark.options.contains_key("y2"))
                        && cm.get(Channel::Y1) != Some(STACK_LO_Y_COL)
                        && !(cm.style.interval.is_some()
                            && mark.options.contains_key("x1")
                            && mark.options.contains_key("x2")) =>
                {
                    Some(BarStack {
                        band: Channel::X,
                        value: Channel::Y,
                        whole: false,
                    })
                }
                MarkKind::RectX
                    if cm.has(Channel::X)
                        && !(mark.options.contains_key("x1")
                            || mark.options.contains_key("x2"))
                        && cm.get(Channel::X1) != Some(STACK_LO_X_COL)
                        && !(cm.style.interval.is_some()
                            && mark.options.contains_key("y1")
                            && mark.options.contains_key("y2")) =>
                {
                    Some(BarStack {
                        band: Channel::Y,
                        value: Channel::X,
                        whole: false,
                    })
                }
                _ => None,
            }
        };
        // Inline scalar array data (`data: [0]` or `data: [2, 6]`) on oriented
        // rule, dot, text, axis, and grid marks reads its primary position from
        // the reserved column emitted by `SimpleLowerer` / `AxisGridLowerer`.
        // Facet axis/grid marks (`axisFx`, `axisFy`, `gridFx`, `gridFy`) are
        // excluded so their inline facet filters do not populate panel X/Y
        // scales (`facet_grid_fx_inline_data_preserves_numeric_x_scale`).
        if matches!(
            mark.kind,
            MarkKind::RuleX
                | MarkKind::RuleY
                | MarkKind::DotX
                | MarkKind::DotY
                | MarkKind::TextX
                | MarkKind::TextY
                | MarkKind::AxisX
                | MarkKind::AxisY
                | MarkKind::GridX
                | MarkKind::GridY
        ) {
            let pos = match mark.kind {
                MarkKind::RuleX
                | MarkKind::DotX
                | MarkKind::TextX
                | MarkKind::AxisX
                | MarkKind::GridX => Channel::X,
                _ => Channel::Y,
            };
            if !mark.options.contains_key(pos.wire_name()) {
                if let Some(brightfield_spec::ast::MarkData::Inline(items)) = &mark.data {
                    let scalar = !items.is_empty()
                        && items.iter().all(|v| match v {
                            SpecValue::Object(m) => {
                                m.len() == 1 && matches!(m.get("date"), Some(SpecValue::String(_)))
                            }
                            SpecValue::Array(_) => false,
                            _ => true,
                        });
                    if scalar {
                        cm.insert(pos, RULE_VALUE_COL.to_string());
                    }
                }
            }
        }
        // A lifted `sort:` (`sort: { y: -x }`) orders the band axis in SQL
        // (`BarLowerer`), so scale inference keeps the query's row order
        // instead of re-sorting a numeric or date band by value.
        if let Some(ValueOrParamRef::Value(SpecValue::Sort { channel, .. })) =
            mark.options.get("sort")
        {
            if let Some(ch) = Channel::from_wire(channel) {
                if cm.wants_band(ch) && !cm.ordered_bands.contains(&ch) {
                    cm.ordered_bands.push(ch);
                }
            }
        }
        cm
    }

    /// The axes of a bar whose rows are stacked where they share a category,
    /// or `None` for any other mark and for a bar that writes an end of its
    /// own (`y1`, `y2`), as Observable Plot stacks a bar that names neither.
    /// Set by [`ChannelMap::from_mark`]; scale inference and
    /// [`crate::mark::BarRenderer`] both read it, so the axis reaches the total
    /// the bar is drawn to.
    #[must_use]
    pub fn bar_stack(&self) -> Option<BarStack> {
        self.bar_stack
    }

    /// The axes of an area whose series, when a column splits it into them, are
    /// stacked one on another: the one it runs along and the one it stacks on.
    /// `None` for any other mark.
    #[must_use]
    pub fn area_stack(&self) -> Option<BarStack> {
        self.area_stack
    }

    /// The axes of an unbinned `rectX` or `rectY` that stacks in the renderer
    /// (without explicit value bounds, `z: null`, SQL bin-stack edges, or a
    /// value-axis `interval`). `None` for any other mark.
    #[must_use]
    pub fn rect_stack(&self) -> Option<BarStack> {
        self.rect_stack
    }

    /// Whether this mark draws `channel` as bands of categories, so a number
    /// column there takes a band scale of its distinct values rather than a
    /// linear one. Set by [`ChannelMap::from_mark`] from
    /// [`band_channels_of`], and cleared by [`ChannelMap::from_mark_in`] on an
    /// axis whose plot writes a continuous scale there (`xScale: linear`,
    /// `log`, `symlog`): a written scale is the author's, as Plot keeps a
    /// written `type`. A written `band`, `ordinal` or `point` keeps the band.
    #[must_use]
    pub fn wants_band(&self, channel: Channel) -> bool {
        self.bands.contains(&channel)
    }

    /// Mark `channel` as one this mark draws as bands — see
    /// [`ChannelMap::wants_band`]. For a map built without a mark behind it.
    pub fn set_wants_band(&mut self, channel: Channel) {
        if !self.bands.contains(&channel) {
            self.bands.push(channel);
        }
    }

    /// Whether this mark carries a lifted `sort:` on `channel`'s band, so
    /// scale inference must keep the query's row order rather than sorting a
    /// numeric or date band by value. Set by [`ChannelMap::from_mark`] from a
    /// lifted [`SpecValue::Sort`], and cleared by [`ChannelMap::from_mark_in`]
    /// when the plot writes a continuous scale on that axis.
    #[must_use]
    pub fn keeps_band_order(&self, channel: Channel) -> bool {
        self.bands.contains(&channel) && self.ordered_bands.contains(&channel)
    }

    /// Mark `channel`'s band as keeping the batch's row order; see
    /// [`ChannelMap::keeps_band_order`]. Also marks `channel` as wanting a
    /// band. For a map built without a mark behind it.
    pub fn set_keeps_band_order(&mut self, channel: Channel) {
        self.set_wants_band(channel);
        if !self.ordered_bands.contains(&channel) {
            self.ordered_bands.push(channel);
        }
    }

    /// Bind the value axis's INTERVAL channels to the reserved stack-offset
    /// columns, for a binned rect that [`splitting_channels`] says is split —
    /// and, when `include_ungrouped` is set (under a plot's
    /// `stackOffset: normalize`), for an ungrouped constant-fill binned count
    /// rect too so it shares the normalised `[0, 1]` value axis with its
    /// grouped sibling.
    ///
    /// A plain histogram's bar runs from the zero baseline to its count, so the
    /// value channel alone says where it is. A stacked one's segment runs from
    /// the running total beneath it to the running total including it, and
    /// neither number is the count — so the lowerer emits both and this binds
    /// them. Without `include_ungrouped`, a `fill: steelblue` binds no column
    /// (`get(Fill)` is `None`) and stays on the raw count column, matching the
    /// parser and lowerer. Under `stackOffset: normalize`, the lowerer also
    /// emits `[0.0, 1.0]` stack edges for ungrouped binned rects and
    /// [`ChannelMap::from_mark_in_spec`] passes `include_ungrouped = true`.
    fn bind_stacked_value_axis(&mut self, mark: &Mark, include_ungrouped: bool) {
        let splits = splitting_channels(mark);
        if !include_ungrouped && splits.is_empty() {
            return;
        }
        for (bin_key, count_key, lo, hi, lo_col, hi_col) in [
            (
                "x",
                "y",
                Channel::Y1,
                Channel::Y2,
                STACK_LO_Y_COL,
                STACK_HI_Y_COL,
            ),
            (
                "y",
                "x",
                Channel::X1,
                Channel::X2,
                STACK_LO_X_COL,
                STACK_HI_X_COL,
            ),
        ] {
            let bins = match mark.options.get(bin_key) {
                Some(ValueOrParamRef::Value(SpecValue::Bin { .. })) => true,
                Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => {
                    t.as_bin().is_some() && mark.kind.bins_positionally()
                }
                _ => false,
            };
            let measures = match mark.options.get(count_key) {
                Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. })) => true,
                Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => {
                    t.expr.aggregates() && !t.expr.has_window()
                }
                _ => false,
            };
            if bins && measures {
                self.stack_group = splits
                    .first()
                    .and_then(|key| channel_output(mark, key))
                    .map(|split| (split.column, split.label));
                self.insert(lo, lo_col.to_string());
                self.insert(hi, hi_col.to_string());
                // The BARE value channel moves to the stack top too, and this
                // is the line that gets the axis right. `infer_scales` builds
                // the value scale from it, and a domain built over the raw
                // per-segment count stops at the tallest SEGMENT — so a stack
                // of three would run off the top of a plot scaled to one of
                // them, and under `stackOffset: normalize` an axis of counts
                // would run to the tallest count over bars that stop at 1.
                // The stack top is what the picture actually reaches.
                let value = match lo {
                    Channel::Y1 => Channel::Y,
                    _ => Channel::X,
                };
                if let Some(measure) = self.get(value).filter(|held| *held != hi_col) {
                    self.stack_measure = Some(measure.to_string());
                }
                self.insert(value, hi_col.to_string());
                return;
            }
        }
    }

    /// [`ChannelMap::from_mark`] for a mark inside a plot — the plot's map
    /// projection applied to it.
    ///
    /// **This is the delivery seam.** `from_mark` alone cannot see the plot, and
    /// a projection is a plot attribute — Mosaic has no mark-level key, which
    /// `a_mark_level_projection_is_a_key_nothing_reads` (brightfield-spec) holds
    /// by showing one reports as an unconsumed option. A composition path with a
    /// plot node calls this; a caller with no plot (a bare
    /// composition-level mark, a unit test with no spec) calls `from_mark` and
    /// gets the cartesian reading, which is what such a mark has.
    #[must_use]
    pub fn from_mark_in(mark: &Mark, plot: Option<&PlotNode>) -> Self {
        Self::from_mark_in_spec(mark, plot, &IndexMap::new())
    }

    /// [`ChannelMap::from_mark_in`], reading a `$param` the plot writes for
    /// `xScale` / `yScale` through the spec's `params`, as the spec's own
    /// undrawn-scale check, the shelf and the SQL emitter read it: a param that
    /// holds `log` draws a log axis, one that holds `band` keeps a bar's band,
    /// and one that holds `linear` drops it.
    #[must_use]
    pub fn from_mark_in_spec(
        mark: &Mark,
        plot: Option<&PlotNode>,
        params: &IndexMap<String, ParamNode>,
    ) -> Self {
        let mut cm = Self::from_mark(mark);
        // Resolve value-param bindings for visual mark options that `from_mark`
        // cannot dereference without the spec's `params` table.
        if let Some(opt @ ValueOrParamRef::Param(_)) = mark.options.get("dx") {
            if let Some(dx) = resolve_option_value(opt, params).and_then(spec_number) {
                cm.set_dx(dx);
            }
        }
        if let Some(opt @ ValueOrParamRef::Param(_)) = mark.options.get("dy") {
            if let Some(dy) = resolve_option_value(opt, params).and_then(spec_number) {
                cm.set_dy(dy);
            }
        }
        if let Some(opt @ ValueOrParamRef::Param(_)) = mark.options.get("fontSize") {
            if let Some(size) = resolve_option_value(opt, params).and_then(parse_font_size) {
                cm.set_font_size(size);
            }
        }
        if let Some(opt @ ValueOrParamRef::Param(_)) = mark.options.get("frameAnchor") {
            if let Some(SpecValue::String(s)) = resolve_option_value(opt, params) {
                if let Some(anchor) = FrameAnchor::from_wire(s) {
                    cm.set_frame_anchor(anchor);
                }
            }
        }
        if let Some(opt @ ValueOrParamRef::Param(_)) = mark.options.get("inset") {
            if let Some(inset) = resolve_option_value(opt, params).and_then(spec_number) {
                cm.set_inset(inset);
            }
        }
        if let Some(opt @ ValueOrParamRef::Param(_)) = mark.options.get("opacity") {
            if let Some(v) = resolve_option_value(opt, params) {
                apply_opacity_option(&mut cm, mark.kind, v);
            }
        }
        if let Some(opt @ ValueOrParamRef::Param(_)) = mark.options.get("r") {
            if let Some(v) = resolve_option_value(opt, params) {
                if let Some(r) = spec_number(v) {
                    cm.insert_literal(Channel::R, r);
                } else if let SpecValue::String(col) = v {
                    cm.insert(Channel::R, col.clone());
                }
            }
        }
        if let Some(opt @ ValueOrParamRef::Param(_)) = mark.options.get("symbol") {
            if let Some(SpecValue::String(s)) = resolve_option_value(opt, params) {
                if Symbol::from_wire(s.trim()).is_none() {
                    cm.insert(Channel::Symbol, s.clone());
                }
            }
        }
        if is_specialist(mark.kind) {
            cm.specialist = SpecialistOptions::of(mark, params);
            cm.specialist.set_plot_has_scheme(
                plot.is_some_and(|plot| plot.attributes.contains_key("colorScheme")),
            );
            let length_scale = plot
                .and_then(|plot| plot.attributes.get("lengthScale"))
                .and_then(|written| match written {
                    SpecValue::Param(p) => match params.get(&p.0)? {
                        ParamNode::Value(v) => Some(v),
                        _ => None,
                    },
                    v => Some(v),
                });
            cm.specialist.set_length_in_pixels(match length_scale {
                // Plot turns the scale off for `null`, which reads the same.
                Some(SpecValue::Null) => true,
                Some(SpecValue::String(kind)) => kind == "identity",
                _ => false,
            });
        }
        cm.style = MarkStyle::of(mark, params);
        if let Some(kind) = AxisMarkKind::from_mark_kind(mark.kind) {
            cm.axis_mark = Some(AxisMarkConfig {
                kind,
                options: parse_axis_mark_options(mark, params),
            });
        }
        if let Some(plot) = plot {
            cm.plot_axis_overrides = read_plot_axis_overrides(plot, params);
        }
        cm.row_select = mark_kind_row_selects(mark.kind)
            .then_some(cm.style.select)
            .flatten();
        cm.set_projection(MarkProjection::of(mark.kind, plot));
        cm.facets = plot
            .map(|plot| resolve_mark_facets(mark, plot))
            .unwrap_or_default();
        cm.set_fixed_domains(plot.map(resolve_fixed_domains).unwrap_or_default());
        if mark.kind == MarkKind::Geo {
            cm.set_beside_cartesian_layers(plot.is_some_and(binds_cartesian_layer));
        }
        cm.set_scale_types(
            plot.map(|plot| resolve_plot_scales_in(plot, params))
                .unwrap_or_default(),
        );
        if let Some(plot) = plot {
            let (width, height) = declared_plot_size(plot);
            cm.axis_tuning = (
                AxisTuning::of(&read_scale_settings(plot, params, "x"), width),
                AxisTuning::of(&read_scale_settings(plot, params, "y"), height),
            );
        }
        if matches!(
            mark.kind,
            MarkKind::Density
                | MarkKind::DensityX
                | MarkKind::DensityY
                | MarkKind::Raster
                | MarkKind::Heatmap
                | MarkKind::Contour
        ) {
            // Keep literal-only `bins`/`thresholds` resolution in lockstep with
            // `DensityLowerer::lower` (`opt_f64`), which ignores param refs.
            let bin_opt = |key: &str| {
                mark.options
                    .get(key)
                    .and_then(|o| match o {
                        ValueOrParamRef::Value(v) => Some(v),
                        ValueOrParamRef::Param(_) => None,
                    })
                    .and_then(spec_number)
                    .map(|f| f as i64)
                    .filter(|&n| n > 0)
            };
            let bins = if mark.kind == MarkKind::Contour {
                bin_opt("bins").unwrap_or(100)
            } else {
                bin_opt("thresholds")
                    .or_else(|| bin_opt("bins"))
                    .unwrap_or(100)
            };
            cm.grid_bins = Some(bins);
            if let Some(plot) = plot {
                let domains = data_domains_in(plot, params);
                let pitch = |reading: &brightfield_spec::layout::DomainReading,
                             scale: ScaleType| {
                    reading
                        .ends()
                        .filter(|&(lo, _)| !(scale == ScaleType::Log && lo <= 0.0))
                        .map(|(lo, hi)| (hi - lo) / bins as f64)
                };
                cm.grid_cell_size = (
                    pitch(&domains.x, cm.scale_types.x),
                    pitch(&domains.y, cm.scale_types.y),
                );
            }
        }
        if let Some(plot) = plot {
            if matches!(
                mark.kind,
                MarkKind::Rect | MarkKind::RectX | MarkKind::RectY
            ) && (matches!(cm.style.offset, Some(MarkStackOffset::Normalize))
                || (cm.style.offset.is_none()
                    && resolve_plot_stack_offset(plot) == StackOffset::Normalize))
            {
                cm.bind_stacked_value_axis(mark, true);
                if cm.style.offset.is_none() {
                    cm.style.offset = Some(MarkStackOffset::Normalize);
                }
            }
            // The plot's own opacity scale, which `opacity`, `fillOpacity` and
            // `strokeOpacity` share. A domain it writes is held as the range of
            // each of them on every layer, so no layer reads one from its rows.
            cm.opacity_scale = crate::opacity::OpacityScale::of_plot(plot, params);
            if let Some(domain) = cm.opacity_scale.domain() {
                cm.set_opacity_ranges(OpacityRanges {
                    all: Some(domain),
                    fill: Some(domain),
                    stroke: Some(domain),
                });
            }
            if let Some(domain) = numeric_pair_attr(plot, "rDomain", params) {
                cm.set_r_domain(domain);
            }
            if let Some(range) = numeric_pair_attr(plot, "rRange", params) {
                cm.set_r_range(range);
            }
            if let Some(domain) = string_list_attr(plot, "symbolDomain", params) {
                cm.set_symbol_domain(domain);
            }
            if let Some(range) = symbol_list_attr(plot, "symbolRange", params) {
                cm.set_symbol_range(range);
            }
            if mark.options.contains_key("symbol") || cm.symbol_domain().is_some() {
                if let Some(filled) = plot_symbols_filled(plot, params) {
                    cm.set_symbol_filled(filled);
                }
            }
            for axis in [PlotAxis::X, PlotAxis::Y] {
                if written_continuous(plot, axis, params) {
                    let drop = match axis {
                        PlotAxis::X => Channel::X,
                        PlotAxis::Y => Channel::Y,
                    };
                    cm.bands.retain(|ch| *ch != drop);
                    cm.ordered_bands.retain(|ch| *ch != drop);
                }
            }
        }
        cm
    }

    /// **The column this mark's bins are split by**, when it is a binned rect
    /// that has one — the question a surface asks to find out
    /// whether the picture in front of it is a stack.
    ///
    /// A channel [`splitting_channels`] names makes a stack, and the first of them
    /// answers for it (`a_binned_rect_split_by_any_channel_is_drawn_stacked`). A
    /// `fill` column on a mark that does not bin is a colour and not a stack, and an ungrouped rect bound to `[0, 1]` stack edges under
    /// `stackOffset: normalize` has no group
    /// (`ungrouped_binned_rect_binds_stack_edges_under_normalize_without_claiming_a_group`).
    #[must_use]
    pub fn stacked_group(&self) -> Option<&str> {
        self.stack_group.as_ref().map(|(column, _)| &**column)
    }

    /// The column that holds how much each segment of a stacked binned rect is,
    /// in the measure's own units.
    #[must_use]
    pub fn stack_measure(&self) -> Option<&str> {
        self.stack_measure.as_deref()
    }

    /// What a person calls [`Self::stacked_group`].
    #[must_use]
    pub fn stacked_group_label(&self) -> Option<&str> {
        self.stack_group.as_ref().map(|(_, label)| &**label)
    }

    /// Iterator over all mapped channels.
    pub fn iter(&self) -> impl Iterator<Item = (&Channel, &String)> {
        self.map.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_channel_from_wire_round_trips() {
        for ch in Channel::all() {
            assert_eq!(Channel::from_wire(ch.wire_name()), Some(*ch));
        }
        assert_eq!(Channel::from_wire("unknown"), None);
    }

    #[test]
    fn gpu_channel_map_insert_and_get() {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "col_x".to_string());
        cm.insert(Channel::Fill, "species".to_string());
        assert_eq!(cm.get(Channel::X), Some("col_x"));
        assert_eq!(cm.get(Channel::Fill), Some("species"));
        assert_eq!(cm.get(Channel::Y), None);
        assert!(cm.has(Channel::X));
        assert!(!cm.has(Channel::Y));
    }

    /// A mark that draws a summary has no row of the file's to read an opacity or
    /// a width from, so a column named there is left out, as the parser says it
    /// is. A plain number is kept.
    #[test]
    fn a_summary_mark_reads_no_opacity_or_width_from_a_column() {
        const OPTIONS: [&str; 4] = ["opacity", "fillOpacity", "strokeOpacity", "strokeWidth"];
        for kind in MarkKind::all().iter().filter(|kind| kind.draws_a_summary()) {
            let named = OPTIONS.map(|option| (option, "x"));
            let cm = ChannelMap::from_mark(&mark_of(*kind, &named));
            assert_eq!(cm.opacity_column(), None, "{}", kind.wire_name());
            assert_eq!(cm.style().columns().count(), 0, "{}", kind.wire_name());

            let plain = OPTIONS.map(|option| (option, "0.5"));
            let cm = ChannelMap::from_mark(&mark_of(*kind, &plain));
            assert_eq!(cm.opacity(), Some(0.5), "{}", kind.wire_name());
            let half = Some(NumberOrColumn::Number(0.5));
            assert_eq!(cm.style().fill_opacity, half, "{}", kind.wire_name());
            assert_eq!(cm.style().stroke_opacity, half, "{}", kind.wire_name());
            assert_eq!(cm.style().stroke_width, half, "{}", kind.wire_name());
        }
        let dot = mark_of(MarkKind::Dot, &OPTIONS.map(|option| (option, "x")));
        let cm = ChannelMap::from_mark(&dot);
        assert_eq!(cm.opacity_column(), Some("x"));
        assert_eq!(cm.style().columns().count(), 3);
    }

    fn mark_of(kind: MarkKind, channels: &[(&str, &str)]) -> Mark {
        use brightfield_spec::vocab::ImplStatus;
        Mark {
            kind,
            status: ImplStatus::Implemented,
            data: None,
            options: channels
                .iter()
                .map(|(k, v)| {
                    (
                        (*k).to_string(),
                        ValueOrParamRef::Value(SpecValue::String((*v).to_string())),
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn a_bar_bands_its_band_axis_and_a_cell_both_and_a_line_neither() {
        let bar = ChannelMap::from_mark(&mark_of(MarkKind::BarY, &[("x", "m"), ("y", "v")]));
        assert!(bar.wants_band(Channel::X) && !bar.wants_band(Channel::Y));
        let bar = ChannelMap::from_mark(&mark_of(MarkKind::BarX, &[("x", "v"), ("y", "m")]));
        assert!(bar.wants_band(Channel::Y) && !bar.wants_band(Channel::X));
        let cell = ChannelMap::from_mark(&mark_of(MarkKind::Cell, &[("x", "h"), ("y", "p")]));
        assert!(cell.wants_band(Channel::X) && cell.wants_band(Channel::Y));
        let line = ChannelMap::from_mark(&mark_of(MarkKind::LineY, &[("x", "m"), ("y", "v")]));
        assert!(!line.wants_band(Channel::X) && !line.wants_band(Channel::Y));
    }

    #[test]
    fn a_scale_the_plot_writes_is_kept_on_that_axis_alone() {
        let mark = mark_of(MarkKind::Cell, &[("x", "h"), ("y", "p")]);
        let plot = PlotNode {
            items: Vec::new(),
            attributes: [("xScale".to_string(), SpecValue::String("linear".into()))]
                .into_iter()
                .collect(),
        };
        let cm = ChannelMap::from_mark_in(&mark, Some(&plot));
        assert!(!cm.wants_band(Channel::X), "the file wrote x's scale");
        assert!(cm.wants_band(Channel::Y), "and said nothing of y's");

        for word in ["band", "ordinal", "point"] {
            let plot = PlotNode {
                items: Vec::new(),
                attributes: [("xScale".to_string(), SpecValue::String(word.into()))]
                    .into_iter()
                    .collect(),
            };
            let cm = ChannelMap::from_mark_in(&mark, Some(&plot));
            assert!(cm.wants_band(Channel::X), "`xScale: {word}` keeps the band");
        }
    }

    #[test]
    fn a_lifted_sort_keeps_band_order_unless_plot_writes_a_continuous_scale() {
        let mut bar_x = mark_of(MarkKind::BarX, &[("x", "v"), ("y", "code")]);
        assert!(!ChannelMap::from_mark(&bar_x).keeps_band_order(Channel::Y));

        // An unlifted sort map leaves the band unsorted.
        bar_x.options.insert(
            "sort".to_string(),
            ValueOrParamRef::Value(SpecValue::Object(IndexMap::new())),
        );
        assert!(!ChannelMap::from_mark(&bar_x).keeps_band_order(Channel::Y));

        // A lifted `sort: { y: -x }` keeps y's row order and never x's.
        bar_x.options.insert(
            "sort".to_string(),
            ValueOrParamRef::Value(SpecValue::Sort {
                channel: "y".to_string(),
                by: "x".to_string(),
                descending: true,
                limit: Some(10),
            }),
        );
        let cm = ChannelMap::from_mark(&bar_x);
        assert!(cm.keeps_band_order(Channel::Y));
        assert!(!cm.keeps_band_order(Channel::X));

        // A continuous scale written on the plot drops both the band and its row order.
        let linear_plot = PlotNode {
            items: Vec::new(),
            attributes: [("yScale".to_string(), SpecValue::String("linear".into()))]
                .into_iter()
                .collect(),
        };
        let cm_linear = ChannelMap::from_mark_in(&bar_x, Some(&linear_plot));
        assert!(!cm_linear.wants_band(Channel::Y));
        assert!(!cm_linear.keeps_band_order(Channel::Y));

        // Symmetric check for `barY` with `sort: { x: -y }`.
        let mut bar_y = mark_of(MarkKind::BarY, &[("x", "code"), ("y", "v")]);
        bar_y.options.insert(
            "sort".to_string(),
            ValueOrParamRef::Value(SpecValue::Sort {
                channel: "x".to_string(),
                by: "y".to_string(),
                descending: true,
                limit: None,
            }),
        );
        let cm_y = ChannelMap::from_mark(&bar_y);
        assert!(cm_y.keeps_band_order(Channel::X));
        assert!(!cm_y.keeps_band_order(Channel::Y));
    }

    /// a POSITIONAL channel bound to a `$param` maps to
    /// the param-named column (the lowerer projects `$param AS "<param>"`), so
    /// the renderer reads the interpolated value. A NON-positional channel
    /// (fill/stroke/size/text) bound to a param is still skipped (the deferred
    /// render-only case). Supersedes the old skip-everything behaviour.
    #[test]
    fn from_mark_maps_positional_param_channel() {
        use brightfield_spec::ast::{Mark, ParamRef, SpecValue, ValueOrParamRef};
        use brightfield_spec::vocab::{ImplStatus, MarkKind};

        let mut options: indexmap::IndexMap<String, ValueOrParamRef<SpecValue>> =
            Default::default();
        // y (positional) is a ParamRef — now mapped to the param-named column.
        options.insert(
            "y".to_string(),
            ValueOrParamRef::Param(ParamRef::new("threshold")),
        );
        // x is a literal column reference.
        options.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::String("col_x".to_string())),
        );
        // fill (non-positional) is a ParamRef — still skipped (render-only case).
        options.insert(
            "fill".to_string(),
            ValueOrParamRef::Param(ParamRef::new("colour")),
        );

        let mark = Mark {
            kind: MarkKind::Dot,
            status: ImplStatus::Implemented,
            data: None,
            options,
        };

        let cm = ChannelMap::from_mark(&mark);
        // Positional param channel → mapped to the param name.
        assert_eq!(
            cm.get(Channel::Y),
            Some("threshold"),
            "positional $param channel maps to the param-named column"
        );
        // Column ref unchanged.
        assert_eq!(cm.get(Channel::X), Some("col_x"));
        // Non-positional param channel → still absent (deferred render-only).
        assert!(
            !cm.has(Channel::Fill),
            "non-positional $param channel is still skipped"
        );
    }

    #[test]
    fn from_mark_captures_numeric_literal_channel() {
        use brightfield_spec::ast::{Mark, SpecValue, ValueOrParamRef};
        use brightfield_spec::vocab::{ImplStatus, MarkKind};

        let mut options: indexmap::IndexMap<String, ValueOrParamRef<SpecValue>> =
            Default::default();
        // x is a column reference; y is a numeric literal (e.g. a baseline).
        options.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::String("col_x".to_string())),
        );
        options.insert(
            "y".to_string(),
            ValueOrParamRef::Value(SpecValue::Integer(0)),
        );

        let mark = Mark {
            kind: MarkKind::RuleY,
            status: ImplStatus::Implemented,
            data: None,
            options,
        };

        let cm = ChannelMap::from_mark(&mark);
        assert_eq!(cm.get(Channel::X), Some("col_x"), "x is a column");
        assert_eq!(cm.get(Channel::Y), None, "a literal y is not a column");
        assert_eq!(
            cm.literal(Channel::Y),
            Some(0.0),
            "literal y captured as 0.0"
        );
        assert_eq!(cm.literal(Channel::X), None, "x has no literal");
    }

    /// A raster's fill reads its measure apart from the axis cut over the same
    /// column, and any other measure by the measured column's own name.
    #[test]
    fn a_raster_fill_reads_the_measure_of_its_own_axis_apart() {
        use brightfield_spec::ast::{AggregateFunc, Mark, SpecValue, ValueOrParamRef};
        use brightfield_spec::vocab::{ImplStatus, MarkKind};

        let bound = |kind, measured: &str| {
            let column = |name: &str| ValueOrParamRef::Value(SpecValue::String(name.to_string()));
            let mut mark = Mark {
                kind,
                status: ImplStatus::Implemented,
                data: None,
                options: Default::default(),
            };
            mark.options.insert("x".to_string(), column("v"));
            mark.options.insert("y".to_string(), column("w"));
            mark.options.insert(
                "fill".to_string(),
                ValueOrParamRef::Value(SpecValue::Aggregate {
                    func: AggregateFunc::Avg,
                    column: Some(measured.to_string()),
                }),
            );
            ChannelMap::from_mark(&mark)
                .get(Channel::Fill)
                .map(str::to_string)
        };
        for own_axis in ["v", "w"] {
            assert_eq!(
                bound(MarkKind::Raster, own_axis).as_deref(),
                Some("__bf_ch_fill")
            );
        }
        assert_eq!(bound(MarkKind::Raster, "u").as_deref(), Some("u"));
        assert_eq!(bound(MarkKind::Hexbin, "v").as_deref(), Some("v"));
    }

    /// A positional bin binds THREE channels off one key, and the columns it
    /// names are the ones `RectLowerer` emits.
    ///
    /// The interval pair is what `RectRenderer` actually draws — a `rectY`
    /// reads `X1`/`X2` and never `X` for its edges — so binding only the bare
    /// channel would leave `axis_edges` returning `None` and the mark blank.
    /// Binding `X` as well is what gives the axis its derived title and puts a
    /// quantitative scale on it.
    #[test]
    fn from_mark_synthesises_the_interval_pair_for_a_positional_bin() {
        use brightfield_spec::ast::{AggregateFunc, Mark, SpecValue, ValueOrParamRef};
        use brightfield_spec::vocab::{ImplStatus, MarkKind};

        let mut options: indexmap::IndexMap<String, ValueOrParamRef<SpecValue>> =
            Default::default();
        options.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: brightfield_spec::ast::BinOperand::Column("delay".to_string()),
                steps: None,
            }),
        );
        options.insert(
            "y".to_string(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }),
        );

        let cm = ChannelMap::from_mark(&Mark {
            kind: MarkKind::RectY,
            status: ImplStatus::Implemented,
            data: None,
            options: options.clone(),
        });
        assert_eq!(
            cm.get(Channel::X1),
            Some("delay"),
            "the LOW edge is emitted under the source column's own name"
        );
        assert_eq!(cm.get(Channel::X2), Some(BIN_HI_X_COL));
        assert_eq!(
            cm.get(Channel::X),
            Some("delay"),
            "the bare channel names the field, so the axis has a title"
        );
        assert_eq!(
            cm.get(Channel::Y),
            Some(AGGREGATE_COUNT_COL),
            "the count half needs no new code — the aggregate arm already maps it"
        );

        // The transpose keys its high edge to the other axis, so the two
        // orientations cannot read each other's column.
        let mut transposed: indexmap::IndexMap<String, ValueOrParamRef<SpecValue>> =
            Default::default();
        transposed.insert("y".to_string(), options["x"].clone());
        transposed.insert("x".to_string(), options["y"].clone());
        let cm = ChannelMap::from_mark(&Mark {
            kind: MarkKind::RectX,
            status: ImplStatus::Implemented,
            data: None,
            options: transposed,
        });
        assert_eq!(cm.get(Channel::Y1), Some("delay"));
        assert_eq!(cm.get(Channel::Y2), Some(BIN_HI_Y_COL));
        assert_eq!(cm.get(Channel::X), Some(AGGREGATE_COUNT_COL));
        assert!(
            !cm.has(Channel::X1) && !cm.has(Channel::X2),
            "a rectX binds no x interval — its x is the counted value"
        );
    }

    /// A binned rect split by `stroke` or `z` is drawn from its stack's edges, as
    /// one split by `fill` is.
    #[test]
    fn a_binned_rect_split_by_any_channel_is_drawn_stacked() {
        for (split, stacks, group) in [
            ("fill: c", true, Some("c")),
            ("stroke: c", true, Some("c")),
            ("z: c", true, Some("c")),
            ("stroke: v, fill: c", true, Some("c")),
            ("fill: { avg: v }, stroke: c", true, Some("c")),
            ("fill: steelblue, stroke: red", false, None),
            ("fill: { avg: v }", false, None),
        ] {
            let yaml = format!(
                "data:\n  t: [{{ v: 1, c: a }}]\nplot:\n  - {{ mark: rectY, data: {{ from: t }}, x: {{ bin: v }}, y: {{ count: }}, {split} }}\n"
            );
            let spec =
                brightfield_spec::parse::parse_spec(&yaml, brightfield_spec::parse::Format::Yaml)
                    .expect("parses")
                    .spec;
            let Some(brightfield_spec::ast::Component::Plot(plot)) = &spec.root else {
                panic!("a plot");
            };
            let brightfield_spec::ast::Component::Mark(mark) = &plot.items[0] else {
                panic!("a mark");
            };
            let cm = ChannelMap::from_mark(mark);
            assert_eq!(
                cm.get(Channel::Y1) == Some(STACK_LO_Y_COL),
                stacks,
                "{split}"
            );
            assert_eq!(cm.stacked_group(), group, "{split}");
            // The segment's own count, which a part of it is a fraction of.
            let measure = if split == "fill: c" {
                AGGREGATE_COUNT_COL
            } else {
                "__bf_ch_y"
            };
            assert_eq!(cm.stack_measure(), stacks.then_some(measure), "{split}");
        }
    }

    #[test]
    fn ungrouped_binned_rect_binds_stack_edges_under_normalize_without_claiming_a_group() {
        use brightfield_spec::ast::BinOperand;
        use brightfield_spec::vocab::ImplStatus;

        let mut options: indexmap::IndexMap<String, ValueOrParamRef<SpecValue>> =
            Default::default();
        options.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("month_number".to_string()),
                steps: Some(25),
            }),
        );
        options.insert(
            "y".to_string(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }),
        );
        options.insert(
            "fill".to_string(),
            ValueOrParamRef::Value(SpecValue::String("#b7b3ae".to_string())),
        );
        let mark = Mark {
            kind: MarkKind::RectY,
            status: ImplStatus::Implemented,
            data: None,
            options,
        };

        let mut norm_attrs = indexmap::IndexMap::new();
        norm_attrs.insert(
            "stackOffset".to_string(),
            SpecValue::String("normalize".to_string()),
        );
        let norm_plot = PlotNode {
            items: Vec::new(),
            attributes: norm_attrs,
        };
        let cm = ChannelMap::from_mark_in(&mark, Some(&norm_plot));
        assert_eq!(cm.get(Channel::Y1), Some(STACK_LO_Y_COL));
        assert_eq!(cm.get(Channel::Y2), Some(STACK_HI_Y_COL));
        assert_eq!(cm.get(Channel::Y), Some(STACK_HI_Y_COL));
        assert_eq!(
            cm.stacked_group(),
            None,
            "an ungrouped constant-fill ghost layer must not claim a grouping column"
        );

        let plain_plot = PlotNode {
            items: Vec::new(),
            attributes: indexmap::IndexMap::new(),
        };
        let plain = ChannelMap::from_mark_in(&mark, Some(&plain_plot));
        assert_eq!(plain.get(Channel::Y), Some(AGGREGATE_COUNT_COL));
        assert!(!plain.has(Channel::Y1) && !plain.has(Channel::Y2));
    }

    #[test]
    fn grid_bins_ignores_param_ref_to_match_density_lowerer() {
        let yaml = r#"
data:
  pts:
    - { px: 10, py: 20 }
params:
  n: 20
plot:
  - mark: raster
    data: { from: pts }
    x: px
    y: py
    bins: $n
xDomain: [0, 100]
yDomain: [0, 100]
"#;
        let spec = brightfield_spec::parse::parse_spec(yaml, brightfield_spec::parse::Format::Yaml)
            .expect("parses")
            .spec;
        let plot = match spec.root.as_ref().unwrap() {
            brightfield_spec::ast::Component::Plot(p) => p,
            _ => panic!("expected plot"),
        };
        let mark = match &plot.items[0] {
            brightfield_spec::ast::Component::Mark(m) => m,
            _ => panic!("expected mark"),
        };
        let cm = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
        assert_eq!(cm.grid_bins(), Some(100));
        assert_eq!(cm.grid_cell_size(), (Some(1.0), Some(1.0)));
    }

    #[test]
    fn plot_symbols_filled_resolves_param_bound_stroke_and_fill() {
        let yaml = r#"
params:
  col: species
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
    stroke: $col
    symbol: species
"#;
        let spec = brightfield_spec::parse::parse_spec(yaml, brightfield_spec::parse::Format::Yaml)
            .expect("parses")
            .spec;
        let plot = match spec.root.as_ref().unwrap() {
            brightfield_spec::ast::Component::Plot(p) => p,
            _ => panic!("expected plot"),
        };
        assert_eq!(super::plot_symbols_filled(plot, &spec.params), Some(false));
        let mark = match &plot.items[0] {
            brightfield_spec::ast::Component::Mark(m) => m,
            _ => panic!("expected mark"),
        };
        let cm = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
        assert_eq!(cm.symbol_filled(), Some(false));

        // When `fill` is also param-bound, symbols default to filled.
        let yaml_fill = r#"
params:
  col: species
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
    fill: $col
    symbol: species
"#;
        let spec_fill =
            brightfield_spec::parse::parse_spec(yaml_fill, brightfield_spec::parse::Format::Yaml)
                .expect("parses")
                .spec;
        let plot_fill = match spec_fill.root.as_ref().unwrap() {
            brightfield_spec::ast::Component::Plot(p) => p,
            _ => panic!("expected plot"),
        };
        assert_eq!(
            super::plot_symbols_filled(plot_fill, &spec_fill.params),
            Some(true)
        );

        // Marks without `symbol` or `symbolDomain` do not populate `symbol_filled`.
        let plain_yaml = "plot:\n  - { mark: dot, data: { from: t }, x: a, y: b }\n";
        let plain_spec =
            brightfield_spec::parse::parse_spec(plain_yaml, brightfield_spec::parse::Format::Yaml)
                .expect("parses")
                .spec;
        let plain_plot = match plain_spec.root.as_ref().unwrap() {
            brightfield_spec::ast::Component::Plot(p) => p,
            _ => panic!("expected plot"),
        };
        let plain_mark = match &plain_plot.items[0] {
            brightfield_spec::ast::Component::Mark(m) => m,
            _ => panic!("expected mark"),
        };
        assert_eq!(
            ChannelMap::from_mark_in_spec(plain_mark, Some(plain_plot), &plain_spec.params)
                .symbol_filled(),
            None
        );
    }

    #[test]
    fn errorbar_preserves_computed_label_and_labels_plain_column() {
        let parse = |yaml: &str| {
            let spec =
                brightfield_spec::parse::parse_spec(yaml, brightfield_spec::parse::Format::Yaml)
                    .expect("parses")
                    .spec;
            let brightfield_spec::ast::Component::Plot(plot) = spec.root.as_ref().unwrap() else {
                panic!("expected plot");
            };
            let brightfield_spec::ast::Component::Mark(mark) = &plot.items[0] else {
                panic!("expected mark");
            };
            ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params)
        };
        let plain =
            parse("plot:\n  - { mark: errorbarX, data: { from: t }, x: height, y: sport }\n");
        assert_eq!(plain.get(Channel::X), Some(ERRORBAR_AVG_COL));
        assert_eq!(plain.computed_label(Channel::X), Some("height"));

        let expr = parse(
            "plot:\n  - { mark: errorbarX, data: { from: t }, x: { sql: height * 100 }, y: sport }\n",
        );
        assert_eq!(expr.get(Channel::X), Some(ERRORBAR_AVG_COL));
        assert_eq!(expr.computed_label(Channel::X), Some("height * 100"));
    }

    #[test]
    fn plot_stack_offset_normalize_propagates_to_rect_style_unless_mark_overrides() {
        let parse = |yaml: &str| {
            let spec =
                brightfield_spec::parse::parse_spec(yaml, brightfield_spec::parse::Format::Yaml)
                    .expect("parses")
                    .spec;
            let brightfield_spec::ast::Component::Plot(plot) = spec.root.as_ref().unwrap() else {
                panic!("expected plot");
            };
            let brightfield_spec::ast::Component::Mark(mark) = &plot.items[0] else {
                panic!("expected mark");
            };
            ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params)
        };
        let inherited = parse(
            "plot:\n  - { mark: rectY, data: { from: t }, x: { bin: v }, y: { count: }, fill: g, order: sum }\nstackOffset: normalize\n",
        );
        assert_eq!(inherited.style().offset, Some(MarkStackOffset::Normalize));

        let overridden = parse(
            "plot:\n  - { mark: rectY, data: { from: t }, x: { bin: v }, y: { count: }, fill: g, order: sum, offset: null }\nstackOffset: normalize\n",
        );
        assert_eq!(overridden.style().offset, Some(MarkStackOffset::None));
    }
}

//! Every setting a plot or an axis mark writes for one axis, read together.
//!
//! Mosaic names an axis's settings by a prefix, so `xTickSize` and `yTickSize`
//! are one setting on two axes, and an `axisX` mark writes the same setting as
//! `tickSize`. [`read_axis_settings`] reads a plot's by the prefix and
//! [`read_axis_mark_settings`] reads a mark's, through one reader, so the two
//! cannot come to mean different things. The settings of the whole frame that
//! stand beside them (`aspectRatio`, `clip`, `margins`, `projectionInset` and the other map settings)
//! are judged here too.

use indexmap::IndexMap;

use crate::ast::{ParamNode, PlotNode, SpecValue};

use super::facet_settings::facet_setting_needs;
use super::frame::resolve_axis_label;
use super::projection_shape::projection_shape_needs;
use super::{
    grid_switch, literal_attribute, positional_scale_setting, ramp_setting, ramp_setting_needs,
    read_tick_format, scale_setting_needs, tick_count_target, AxisFormat, AxisTitle, FrameEdge,
    GridLines, LabelAnchor, LabelArrow, TickCounts, TickFormatReading, TickFormats,
    DEFAULT_MARGIN_BOTTOM, DEFAULT_MARGIN_LEFT, DEFAULT_MARGIN_RIGHT, DEFAULT_MARGIN_TOP,
    MAX_TICK_COUNT, PROJECTION_INSET_KEYS, PROJECTION_SHAPE_KEYS, TITLE_BAND,
};

/// Which side of the frame an axis stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisSide {
    /// The plot draws no axis of its own.
    Hidden,
    /// The edge it stands on where none is written, asked for by name with
    /// `true`. Written for the names of small charts, whose edge the panels' own
    /// axes settle.
    Usual,
    /// One edge of the frame.
    At(FrameEdge),
    /// Both edges the axis can stand on, with the label at the usual one.
    Both,
}

/// One tick value an axis lists.
#[derive(Debug, Clone, PartialEq)]
pub enum TickValue {
    /// Numeric or timestamp value.
    Number(f64),
    /// Categorical, band or date value.
    Text(String),
}

/// Which ticks an axis asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum AxisTicks {
    /// About this many.
    Count(usize),
    /// These values.
    Values(Vec<TickValue>),
}

/// What was written for one axis. A setting left out, or written as a value its
/// judge refuses, is `None`, and the axis draws that part by its default.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisSettings {
    /// `{prefix}Axis`, or the plot's `axis`.
    pub side: Option<AxisSide>,
    /// `{prefix}Ticks`.
    pub ticks: Option<AxisTicks>,
    /// `{prefix}TickSpacing`: the pixels to aim for between two ticks.
    pub tick_spacing: Option<f64>,
    /// `{prefix}TickSize`: a tick's length in pixels, into the plot below zero.
    pub tick_size: Option<f64>,
    /// `{prefix}TickPadding`: the pixels between a tick and its label.
    pub tick_padding: Option<f64>,
    /// `{prefix}TickRotate`: the degrees each label is turned clockwise.
    pub tick_rotate: Option<f64>,
    /// `{prefix}TickFormat`.
    pub tick_format: Option<AxisFormat>,
    /// `{prefix}Line`: whether a line is drawn along the axis.
    pub line: Option<bool>,
    /// `{prefix}Label`.
    pub label: AxisTitle,
    /// `{prefix}LabelAnchor`: the end of the axis its label stands at.
    pub label_anchor: Option<LabelAnchor>,
    /// `{prefix}LabelArrow`.
    pub label_arrow: Option<LabelArrow>,
    /// `{prefix}LabelOffset`: the pixels from the frame to the label.
    pub label_offset: Option<f64>,
    /// `{prefix}Grid`, or the plot's `grid`.
    pub grid: Option<bool>,
}

impl Default for AxisSettings {
    fn default() -> Self {
        Self {
            side: None,
            ticks: None,
            tick_spacing: None,
            tick_size: None,
            tick_padding: None,
            tick_rotate: None,
            tick_format: None,
            line: None,
            label: AxisTitle::Derive,
            label_anchor: None,
            label_arrow: None,
            label_offset: None,
            grid: None,
        }
    }
}

impl AxisSettings {
    /// The number of ticks written, when a number was.
    #[must_use]
    pub fn tick_count(&self) -> Option<usize> {
        match self.ticks {
            Some(AxisTicks::Count(count)) => Some(count),
            _ => None,
        }
    }

    /// How many ticks an axis `length` pixels long aims for: the number
    /// written, or the ones its spacing leaves room for, held to
    /// [`MAX_TICK_COUNT`]. `None` when neither is written.
    #[must_use]
    pub fn tick_target(&self, length: f64) -> Option<usize> {
        if let Some(count) = self.tick_count() {
            return Some(count.min(MAX_TICK_COUNT));
        }
        let room = length / self.tick_spacing?;
        Some(if room.is_finite() {
            room.round().clamp(1.0, MAX_TICK_COUNT as f64) as usize
        } else {
            MAX_TICK_COUNT
        })
    }

    /// The edges of the frame the plot draws this axis on, the one its label
    /// stands at first. `usual` is the edge it stands on where none is written.
    #[must_use]
    pub fn edges(&self, usual: FrameEdge) -> Vec<FrameEdge> {
        match self.side {
            None | Some(AxisSide::Usual) => vec![usual],
            Some(AxisSide::Hidden) => Vec::new(),
            Some(AxisSide::At(edge)) => vec![edge],
            Some(AxisSide::Both) => vec![
                usual,
                match usual {
                    FrameEdge::Top => FrameEdge::Bottom,
                    FrameEdge::Bottom => FrameEdge::Top,
                    FrameEdge::Left => FrameEdge::Right,
                    FrameEdge::Right => FrameEdge::Left,
                },
            ],
        }
    }

    /// Whether the plot draws gridlines at this axis's ticks.
    #[must_use]
    pub fn draws_grid(&self) -> bool {
        self.grid.unwrap_or(true)
    }

    /// Whether the settings move an axis's ticks, labels or line from where an
    /// axis with none of them draws them.
    #[must_use]
    pub fn moves_ticks(&self) -> bool {
        self.tick_size.is_some()
            || self.tick_padding.is_some()
            || self.tick_rotate.is_some()
            || self.line.is_some()
    }

    /// Whether the settings say where the label stands.
    #[must_use]
    pub fn moves_label(&self) -> bool {
        self.label_anchor.is_some() || self.label_offset.is_some()
    }

    /// How far past a default axis's labels this one's stand, in pixels, from
    /// the tick size and padding written.
    #[must_use]
    pub fn reach(&self) -> f64 {
        let size = self.tick_size.unwrap_or(DEFAULT_TICK_SIZE);
        (size + self.padding_after(size) - DEFAULT_TICK_SIZE - DEFAULT_TICK_PADDING).max(0.0)
    }

    /// The gap between a tick `size` long and its label, before what a turned
    /// label adds. Observable Plot keeps a label nine pixels off the frame when
    /// a short tick is written.
    #[must_use]
    pub fn padding_after(&self, size: f64) -> f64 {
        self.tick_padding.unwrap_or(match self.tick_size {
            Some(_) => (9.0 - size).max(DEFAULT_TICK_PADDING),
            None => DEFAULT_TICK_PADDING,
        })
    }
}

/// A tick's length where none is written.
pub const DEFAULT_TICK_SIZE: f64 = 5.0;
/// The gap between a tick and its label where none is written.
pub const DEFAULT_TICK_PADDING: f64 = 3.0;

/// The settings of a plot's two positional axes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AxesSettings {
    /// The x axis's.
    pub x: AxisSettings,
    /// The y axis's.
    pub y: AxisSettings,
}

impl AxesSettings {
    /// The tick counts written.
    #[must_use]
    pub fn tick_counts(&self) -> TickCounts {
        TickCounts {
            x: self.x.tick_count(),
            y: self.y.tick_count(),
        }
    }

    /// The tick formats written.
    #[must_use]
    pub fn tick_formats(&self) -> TickFormats {
        TickFormats {
            x: self.x.tick_format.clone(),
            y: self.y.tick_format.clone(),
        }
    }

    /// Which axes draw gridlines.
    #[must_use]
    pub fn grid_lines(&self) -> GridLines {
        GridLines {
            x: self.x.draws_grid(),
            y: self.y.draws_grid(),
        }
    }
}

/// The endings of the settings [`axis_setting_needs`] judges.
const SETTINGS: [&str; 9] = [
    "Axis",
    "TickSpacing",
    "TickSize",
    "TickPadding",
    "TickRotate",
    "Line",
    "LabelAnchor",
    "LabelArrow",
    "LabelOffset",
];

/// An axis attribute's axis and the rest of its name: `("fx", "TickSize")` for
/// `fxTickSize`. `None` for a key that starts with no axis.
pub(super) fn split_axis(key: &str) -> Option<(&str, &str)> {
    let axis = ["fx", "fy", "x", "y"]
        .iter()
        .find(|p| key.starts_with(**p))?;
    Some(key.split_at(axis.len()))
}

/// The setting a plot attribute names on an axis or on a side of its small
/// charts, by its ending: `TickSize` for `xTickSize` and `fxTickSize`. `None`
/// for any other key.
#[must_use]
pub fn positional_axis_setting(key: &str) -> Option<&'static str> {
    let (axis, ending) = split_axis(key)?;
    // Mosaic gives the names of small charts no arrow, and Observable Plot no
    // line.
    SETTINGS
        .iter()
        .find(|s| **s == ending && (axis.len() == 1 || !matches!(ending, "LabelArrow" | "Line")))
        .copied()
}

fn number(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(i) => Some(*i as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

/// The edge an axis stands on where none is written.
fn usual_edge(prefix: &str) -> FrameEdge {
    match prefix {
        "x" => FrameEdge::Bottom,
        _ => FrameEdge::Left,
    }
}

fn runs_across(prefix: &str) -> bool {
    prefix.ends_with('x')
}

fn side(value: &SpecValue, prefix: &str) -> Option<AxisSide> {
    match value {
        SpecValue::Null | SpecValue::Bool(false) => Some(AxisSide::Hidden),
        SpecValue::Bool(true) if prefix.starts_with('f') => Some(AxisSide::Usual),
        SpecValue::Bool(true) => Some(AxisSide::At(usual_edge(prefix))),
        SpecValue::String(word) if word.trim().eq_ignore_ascii_case("both") => Some(AxisSide::Both),
        SpecValue::String(word) => FrameEdge::from_wire(word)
            .filter(|edge| {
                matches!(edge, FrameEdge::Top | FrameEdge::Bottom) == runs_across(prefix)
            })
            .map(AxisSide::At),
        _ => None,
    }
}

fn anchor(value: &SpecValue, across: bool) -> Option<LabelAnchor> {
    let SpecValue::String(word) = value else {
        return None;
    };
    LabelAnchor::from_wire(word).filter(|anchor| match anchor {
        LabelAnchor::Center => true,
        LabelAnchor::Left | LabelAnchor::Right => across,
        LabelAnchor::Top | LabelAnchor::Bottom => !across,
    })
}

fn arrow(value: &SpecValue) -> Option<LabelArrow> {
    match value {
        SpecValue::Bool(true) => Some(LabelArrow::Auto),
        SpecValue::Bool(false) | SpecValue::Null => Some(LabelArrow::None),
        SpecValue::String(word) => LabelArrow::from_wire(word),
        _ => None,
    }
}

/// What the axis setting `setting` of the axis `prefix` names takes, when
/// `value` is something else; `None` when `value` is read. It is the one judge:
/// the settings are read through it and a refused value is named from it.
///
/// A `null` is the key left out, but for `Axis` and `LabelArrow`, where it hides
/// that part.
#[must_use]
pub fn axis_setting_needs(setting: &str, prefix: &str, value: &SpecValue) -> Option<&'static str> {
    if matches!(value, SpecValue::Null) {
        return None;
    }
    let across = runs_across(prefix);
    let (taken, needs) = match setting {
        "Axis" => (
            side(value, prefix).is_some(),
            if across {
                "`top`, `bottom`, `both`, true or false"
            } else {
                "`left`, `right`, `both`, true or false"
            },
        ),
        "TickSpacing" => (
            number(value).is_some_and(|n| n > 0.0),
            "a number above zero",
        ),
        "Line" => (matches!(value, SpecValue::Bool(_)), "true or false"),
        "LabelAnchor" => (
            anchor(value, across).is_some(),
            if across {
                "`left`, `right` or `center`"
            } else {
                "`top`, `bottom` or `center`"
            },
        ),
        "LabelArrow" => (
            arrow(value).is_some(),
            "`auto`, `up`, `right`, `down`, `left`, `none`, true or false",
        ),
        _ => (number(value).is_some(), "a number"),
    };
    (!taken).then_some(needs)
}

/// What the plot attribute `key` takes, when it is a scale setting, an axis
/// setting or a setting of the whole frame and `value` is not one it reads.
/// `None` for any other key, whose judge is its own.
#[must_use]
pub fn plot_setting_needs(key: &str, value: &SpecValue) -> Option<&'static str> {
    if let Some(setting) = positional_scale_setting(key) {
        return scale_setting_needs(setting, value);
    }
    if let Some((scale, setting)) = ramp_setting(key) {
        return ramp_setting_needs(scale, setting, value);
    }
    if let Some(setting) = positional_axis_setting(key) {
        let axis = split_axis(key).map_or(key, |(axis, _)| axis);
        return axis_setting_needs(setting, axis, value);
    }
    if PROJECTION_SHAPE_KEYS.contains(&key) {
        return projection_shape_needs(key, value);
    }
    if let Some(needs) = facet_setting_needs(key, value) {
        return Some(needs);
    }
    let (taken, needs) = match key {
        "axis" => (
            ["x", "y"].iter().any(|p| side(value, p).is_some()),
            "a side, `both`, true or false",
        ),
        "aspectRatio" => (
            matches!(value, SpecValue::Null | SpecValue::Bool(false))
                || aspect_ratio(value).is_some(),
            "a number above zero",
        ),
        "clip" => (
            matches!(value, SpecValue::Null) || plot_clip(value).is_some(),
            "`frame`, `sphere`, true or false",
        ),
        key if PROJECTION_INSET_KEYS.contains(&key) => (
            matches!(value, SpecValue::Null) || number(value).is_some(),
            "a number",
        ),
        "margins" => (
            margin_sides(value).is_some(),
            "a number for any of `top`, `right`, `bottom` and `left`",
        ),
        _ => return None,
    };
    (!taken).then_some(needs)
}

/// The sides a `margins` value sets, when each is one of the four and holds a
/// number or a `$param`.
fn margin_sides(value: &SpecValue) -> Option<()> {
    let SpecValue::Object(sides) = value else {
        return None;
    };
    sides
        .iter()
        .all(|(side, px)| {
            FrameEdge::from_wire(side).is_some_and(|edge| edge.wire_name() == side)
                && (number(px).is_some() || matches!(px, SpecValue::Param(_)))
        })
        .then_some(())
}

/// The settings `written` gives by their endings, for the axis `prefix` names.
fn read_settings<'a>(
    prefix: &str,
    ticks: impl Fn(&SpecValue) -> Option<AxisTicks>,
    written: impl Fn(&str) -> Option<&'a SpecValue>,
) -> AxisSettings {
    let read = |setting: &str| {
        written(setting).filter(|value| axis_setting_needs(setting, prefix, value).is_none())
    };
    let of = |setting: &str| read(setting).and_then(number);
    AxisSettings {
        side: read("Axis").and_then(|value| side(value, prefix)),
        ticks: written("Ticks").and_then(ticks),
        tick_spacing: of("TickSpacing"),
        tick_size: of("TickSize"),
        tick_padding: of("TickPadding"),
        tick_rotate: of("TickRotate"),
        tick_format: match written("TickFormat").map(read_tick_format) {
            Some(TickFormatReading::Format(format)) => Some(format),
            _ => None,
        },
        line: match read("Line") {
            Some(SpecValue::Bool(on)) => Some(*on),
            _ => None,
        },
        label: AxisTitle::Derive,
        label_anchor: read("LabelAnchor").and_then(|value| anchor(value, runs_across(prefix))),
        label_arrow: read("LabelArrow").and_then(arrow),
        label_offset: of("LabelOffset"),
        grid: written("Grid").and_then(grid_switch),
    }
}

/// The ticks a list names: its numbers and words, up to [`MAX_TICK_COUNT`] of
/// them. `None` for a value that is no list, a longer list, or one that holds
/// another kind of value.
fn tick_values(value: &SpecValue) -> Option<AxisTicks> {
    let SpecValue::Array(items) = value else {
        return None;
    };
    if items.len() > MAX_TICK_COUNT {
        return None;
    }
    items
        .iter()
        .map(|item| match item {
            SpecValue::String(word) => Some(TickValue::Text(word.clone())),
            item => number(item).map(TickValue::Number),
        })
        .collect::<Option<Vec<_>>>()
        .map(AxisTicks::Values)
}

/// The ticks a plot's `xTicks` or `yTicks` asks for, or `None` for a value that
/// is neither a count ([`tick_count_target`]) nor a list of values.
#[must_use]
pub fn read_axis_ticks(value: &SpecValue) -> Option<AxisTicks> {
    tick_count_target(value)
        .map(AxisTicks::Count)
        .or_else(|| tick_values(value))
}

/// Read what `plot` writes for the axis named by `prefix` (`"x"`, `"y"`, `"fx"`,
/// `"fy"`), a `$param` through the value it holds. The plot's `axis` and `grid`
/// stand where the axis writes none of its own; the names of small charts take
/// `facetLabel` and, unless they are hidden, `facetGrid` in place of `grid`.
#[must_use]
pub fn read_axis_settings(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    prefix: &str,
) -> AxisSettings {
    let written = |key: &str| literal_attribute(plot, params, key);
    let own = read_settings(prefix, read_axis_ticks, |ending| {
        written(&format!("{prefix}{ending}"))
    });
    let side = own
        .side
        .or_else(|| written("axis").and_then(|value| side(value, prefix)));
    let facet = prefix.starts_with('f');
    let mut label = format!("{prefix}Label");
    if facet && !plot.attributes.contains_key(&label) {
        label = "facetLabel".to_string();
    }
    let shared_grid = match (facet, side) {
        (false, _) => written("grid"),
        (true, Some(AxisSide::Hidden)) => None,
        (true, _) => written("facetGrid"),
    };
    AxisSettings {
        side,
        label: resolve_axis_label(plot, &label),
        grid: own.grid.or_else(|| shared_grid.and_then(grid_switch)),
        ..own
    }
}

/// [`read_axis_settings`] of both positional axes.
#[must_use]
pub fn read_axes_settings(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> AxesSettings {
    AxesSettings {
        x: read_axis_settings(plot, params, "x"),
        y: read_axis_settings(plot, params, "y"),
    }
}

/// Read the axis settings a mark writes, `written` giving the value under each
/// of its option names. `prefix` is the axis the mark draws. A mark may also ask
/// for no ticks at all, and writes `label: null` for no label.
#[must_use]
pub fn read_axis_mark_settings<'a>(
    prefix: &str,
    written: impl Fn(&str) -> Option<&'a SpecValue>,
) -> AxisSettings {
    let ticks = |value: &SpecValue| match value {
        SpecValue::Integer(n) if (0..=MAX_TICK_COUNT as i64).contains(n) => {
            Some(AxisTicks::Count(*n as usize))
        }
        SpecValue::Float(f) if (0.0..=MAX_TICK_COUNT as f64).contains(f) => {
            Some(AxisTicks::Count(f.round() as usize))
        }
        SpecValue::Array(items) => Some(AxisTicks::Values(
            items
                .iter()
                .filter_map(|item| match item {
                    SpecValue::String(word) => Some(TickValue::Text(word.clone())),
                    item => number(item).map(TickValue::Number),
                })
                .take(MAX_TICK_COUNT)
                .collect(),
        )),
        _ => None,
    };
    let settings = read_settings(prefix, ticks, |ending| match ending {
        "TickSpacing" => written("tickSpacing"),
        "TickSize" => written("tickSize"),
        "TickPadding" => written("tickPadding"),
        "TickRotate" => written("tickRotate"),
        "TickFormat" => written("tickFormat"),
        "Ticks" => written("ticks"),
        "LabelAnchor" => written("labelAnchor"),
        "LabelArrow" => written("labelArrow"),
        "LabelOffset" => written("labelOffset"),
        _ => None,
    });
    AxisSettings {
        label: match written("label") {
            Some(SpecValue::Null) => AxisTitle::Suppress,
            Some(SpecValue::String(text)) => AxisTitle::Override(text.clone()),
            _ => AxisTitle::Derive,
        },
        ..settings
    }
}

/// The pixels on each side of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameSides {
    /// Above it.
    pub top: f64,
    /// At its right.
    pub right: f64,
    /// Below it.
    pub bottom: f64,
    /// At its left.
    pub left: f64,
}

/// The margins a plot starts from on the sides it declares none for:
/// Observable Plot's, whose axis at the right takes 40 pixels and whose axis at
/// the top takes 30, and what longer ticks or a wider gap put a label further
/// out by. A side its axis has left keeps what it had.
#[must_use]
pub fn margins_beside(axes: &AxesSettings) -> FrameSides {
    let mut sides = FrameSides {
        top: DEFAULT_MARGIN_TOP,
        right: DEFAULT_MARGIN_RIGHT,
        bottom: DEFAULT_MARGIN_BOTTOM,
        left: DEFAULT_MARGIN_LEFT,
    };
    for (axis, usual) in [(&axes.x, FrameEdge::Bottom), (&axes.y, FrameEdge::Left)] {
        for edge in axis.edges(usual) {
            let reach = axis.reach();
            match edge {
                FrameEdge::Top => sides.top = DEFAULT_MARGIN_BOTTOM + reach,
                FrameEdge::Right => sides.right = DEFAULT_MARGIN_LEFT + reach,
                FrameEdge::Bottom => sides.bottom += reach,
                FrameEdge::Left => sides.left += reach,
            }
        }
    }
    sides
}

/// What each side grows by for the axis titles the plot draws, `titled` saying
/// whether x and y have one (a hidden axis has one where a mark draws it):
/// a [`TITLE_BAND`] on the side the title stands at.
/// A y title at the top or the foot of its axis lies across the margin there
/// and takes no band beside it.
#[must_use]
pub fn title_bands(axes: &AxesSettings, titled: (bool, bool)) -> FrameSides {
    let mut bands = FrameSides::default();
    if titled.0 {
        if axes.x.side == Some(AxisSide::At(FrameEdge::Top)) {
            bands.top = TITLE_BAND;
        } else {
            bands.bottom = TITLE_BAND;
        }
    }
    let across = matches!(
        axes.y.label_anchor,
        Some(LabelAnchor::Top | LabelAnchor::Bottom)
    );
    if titled.1 && !across {
        if axes.y.side == Some(AxisSide::At(FrameEdge::Right)) {
            bands.right = TITLE_BAND;
        } else {
            bands.left = TITLE_BAND;
        }
    }
    bands
}

/// The aspect ratio `value` asks for, `true` being 1, or `None` for a value
/// that is not a ratio.
fn aspect_ratio(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Bool(true) => Some(1.0),
        value => number(value).filter(|ratio| *ratio > 0.0),
    }
}

/// A plot's `aspectRatio`: how many units of y stand as tall as one of x is
/// wide is its inverse, so 1 draws a unit of each the same length. As in
/// Observable Plot it shapes a plot that declares no `height`, and one that does
/// keeps the height it wrote.
#[must_use]
pub fn resolve_aspect_ratio_in(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Option<f64> {
    if plot.attributes.contains_key("height") {
        return None;
    }
    literal_attribute(plot, params, "aspectRatio").and_then(aspect_ratio)
}

/// What a plot holds its marks inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlotClip {
    /// Nothing: a mark may run over the axes.
    Off,
    /// The frame.
    Frame,
    /// The outline of the globe a map draws.
    Sphere,
}

pub(super) fn plot_clip(value: &SpecValue) -> Option<PlotClip> {
    match value {
        SpecValue::Null | SpecValue::Bool(false) => Some(PlotClip::Off),
        SpecValue::Bool(true) => Some(PlotClip::Frame),
        SpecValue::String(word) => match word.to_ascii_lowercase().as_str() {
            "frame" => Some(PlotClip::Frame),
            "sphere" => Some(PlotClip::Sphere),
            _ => None,
        },
        _ => None,
    }
}

/// A plot's `clip`, or `None` where it is not written and each mark is held as its
/// kind is by default.
#[must_use]
pub fn resolve_plot_clip_in(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Option<PlotClip> {
    literal_attribute(plot, params, "clip").and_then(plot_clip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_spec, Format, ParseWarning};

    fn parsed(attrs: &str) -> (crate::Spec, Vec<ParseWarning>) {
        let yaml = format!(
            "data: {{ t: {{ file: t.csv }} }}\nparams: {{ side: top, wide: 12, bad: [1] }}\nplot:\n- {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n{attrs}"
        );
        let out = parse_spec(&yaml, Format::Yaml).expect("the spec parses");
        (out.spec, out.warnings)
    }

    fn read(attrs: &str, prefix: &str) -> AxisSettings {
        let (spec, _) = parsed(attrs);
        let plots = crate::layout::collect_plot_nodes(&spec);
        read_axis_settings(plots[0].1, &spec.params, prefix)
    }

    #[test]
    fn each_setting_is_read_for_the_axis_its_prefix_names() {
        let attrs = "xAxis: top\nxTicks: [1, a]\nxTickSpacing: 60\nxTickSize: 0\nxTickPadding: 4\nxTickRotate: -45\nxLine: false\nxLabel: Speed\nxLabelAnchor: right\nxLabelArrow: false\nxLabelOffset: 28\nxGrid: false\n";
        let x = read(attrs, "x");
        assert_eq!(
            x,
            AxisSettings {
                side: Some(AxisSide::At(FrameEdge::Top)),
                ticks: Some(AxisTicks::Values(vec![
                    TickValue::Number(1.0),
                    TickValue::Text("a".into())
                ])),
                tick_spacing: Some(60.0),
                tick_size: Some(0.0),
                tick_padding: Some(4.0),
                tick_rotate: Some(-45.0),
                tick_format: None,
                line: Some(false),
                label: AxisTitle::Override("Speed".into()),
                label_anchor: Some(LabelAnchor::Right),
                label_arrow: Some(LabelArrow::None),
                label_offset: Some(28.0),
                grid: Some(false),
            }
        );
        assert_eq!(read(attrs, "y"), AxisSettings::default());
        assert_eq!(read("yTickSize: 9\n", "y").tick_size, Some(9.0));
    }

    #[test]
    fn a_plots_axis_stands_where_an_axis_writes_none_of_its_own() {
        let side = |attrs: &str, prefix: &str| read(attrs, prefix).side;
        assert_eq!(side("axis: null\n", "x"), Some(AxisSide::Hidden));
        assert_eq!(side("axis: both\n", "y"), Some(AxisSide::Both));
        assert_eq!(
            side("axis: null\nxAxis: true\n", "x"),
            Some(AxisSide::At(FrameEdge::Bottom))
        );
        // A side only one of the two can stand on moves that one.
        assert_eq!(
            side("axis: right\n", "y"),
            Some(AxisSide::At(FrameEdge::Right))
        );
        assert_eq!(side("axis: right\n", "x"), None);
        assert_eq!(
            side("xAxis: $side\n", "x"),
            Some(AxisSide::At(FrameEdge::Top))
        );
    }

    #[test]
    fn a_value_a_setting_does_not_take_is_named_and_reads_as_the_key_left_out() {
        for (written, key) in [
            ("xAxis: left", "xAxis"),
            ("yAxis: 3", "yAxis"),
            ("axis: middle", "axis"),
            ("xTickSize: big", "xTickSize"),
            ("xTickSpacing: 0", "xTickSpacing"),
            ("xLine: 2", "xLine"),
            ("xLabelAnchor: top", "xLabelAnchor"),
            ("yLabelAnchor: left", "yLabelAnchor"),
            ("yLabelArrow: sideways", "yLabelArrow"),
            ("yLabelOffset: far", "yLabelOffset"),
            ("aspectRatio: 0", "aspectRatio"),
            ("clip: circle", "clip"),
            ("margins: 5", "margins"),
            ("margins: { side: 5 }", "margins"),
        ] {
            let (spec, warnings) = parsed(&format!("{written}\n"));
            assert!(
                matches!(warnings.as_slice(), [ParseWarning::InvalidScaleSetting { attribute, .. }] if attribute == key),
                "`{written}`: {warnings:?}"
            );
            let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
            assert_eq!(
                read_axes_settings(plot, &spec.params),
                AxesSettings::default(),
                "`{written}`"
            );
            assert_eq!(resolve_aspect_ratio_in(plot, &spec.params), None);
            assert_eq!(resolve_plot_clip_in(plot, &spec.params), None);
        }
    }

    #[test]
    fn a_param_that_holds_a_value_no_setting_takes_is_named_as_the_value_is() {
        let (spec, warnings) = parsed("xTickSize: $bad\nyTickSize: $wide\n");
        assert_eq!(warnings, []);
        let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
        let named = crate::layout::param_held_axis_warnings(plot, &spec.params);
        assert!(
            matches!(named.as_slice(), [ParseWarning::InvalidScaleSetting { attribute, .. }] if attribute == "xTickSize"),
            "{named:?}"
        );
        assert_eq!(
            read_axis_settings(plot, &spec.params, "y").tick_size,
            Some(12.0)
        );
    }

    /// A spacing small enough to ask for a billion ticks asks for the most an
    /// axis draws.
    #[test]
    fn a_spacing_asks_for_a_bounded_number_of_ticks() {
        let spaced = |spacing: &str| read(&format!("xTickSpacing: {spacing}\n"), "x");
        assert_eq!(spaced("60").tick_target(300.0), Some(5));
        assert_eq!(spaced("0.0000001").tick_target(300.0), Some(MAX_TICK_COUNT));
        assert_eq!(spaced("9000").tick_target(300.0), Some(1));
        assert_eq!(AxisSettings::default().tick_target(300.0), None);
    }

    #[test]
    fn a_title_takes_its_band_on_the_side_its_axis_stands() {
        let bands = |attrs: &str| {
            let (spec, _) = parsed(attrs);
            let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
            let bands = title_bands(&read_axes_settings(plot, &spec.params), (true, true));
            (bands.top, bands.right, bands.bottom, bands.left)
        };
        assert_eq!(bands(""), (0.0, 0.0, 20.0, 20.0));
        assert_eq!(bands("xAxis: top\nyAxis: right\n"), (20.0, 20.0, 0.0, 0.0));
        assert_eq!(bands("axis: both\n"), (0.0, 0.0, 20.0, 20.0));
        assert_eq!(bands("yLabelAnchor: top\n"), (0.0, 0.0, 20.0, 0.0));
    }

    /// Longer ticks and a moved side take room only where the file declares no
    /// margin, and a plot that sets neither starts from the margins it had.
    #[test]
    fn an_axis_takes_its_room_on_the_side_it_stands() {
        let sides = |attrs: &str| {
            let (spec, _) = parsed(attrs);
            let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
            let sides = margins_beside(&read_axes_settings(plot, &spec.params));
            (sides.top, sides.right, sides.bottom, sides.left)
        };
        assert_eq!(sides(""), (20.0, 20.0, 30.0, 40.0));
        assert_eq!(sides("xAxis: top\nyAxis: both\n"), (30.0, 40.0, 30.0, 40.0));
        assert_eq!(sides("xTickSize: 20\n"), (20.0, 20.0, 45.0, 40.0));
        assert_eq!(
            sides("xAxis: null\nxTickSize: 20\n"),
            (20.0, 20.0, 30.0, 40.0)
        );
        assert_eq!(sides("yTickSize: 0\n"), (20.0, 20.0, 30.0, 41.0));
    }

    #[test]
    fn an_aspect_ratio_yields_to_a_written_height() {
        let ratio = |attrs: &str| {
            let (spec, _) = parsed(attrs);
            let plot = crate::layout::collect_plot_nodes(&spec)[0].1;
            resolve_aspect_ratio_in(plot, &spec.params)
        };
        assert_eq!(ratio("aspectRatio: 2\n"), Some(2.0));
        assert_eq!(ratio("aspectRatio: true\n"), Some(1.0));
        assert_eq!(ratio("aspectRatio: null\n"), None);
        assert_eq!(ratio("aspectRatio: 2\nheight: 300\n"), None);
    }
}

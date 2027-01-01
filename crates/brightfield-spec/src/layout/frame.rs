//! Plot frame geometry, insets, margins, frame-fault checks, and plot, axis,
//! and colour titles.

use indexmap::IndexMap;

use crate::ast::{Component, ParamNode, PlotNode, SpecValue, ValueOrParamRef};
use crate::error::{FrameFault, FrameSide};
use crate::vocab::MarkKind;

use super::{
    literal_attribute, margins_beside, mark_frame::widened_by_marks, plot_height, plot_width,
    read_axes_settings, resolve_projection, title_bands, AxisSide,
};

/// The plot frame anchor a `text` mark uses to position itself when `x` or `y`
/// is absent (Mosaic / Observable Plot `frameAnchor` option).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameAnchor {
    Middle,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl FrameAnchor {
    /// Parse a Mosaic / Observable Plot `frameAnchor` spelling.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        match name {
            "middle" => Some(Self::Middle),
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "top-left" => Some(Self::TopLeft),
            "top-right" => Some(Self::TopRight),
            "bottom-left" => Some(Self::BottomLeft),
            "bottom-right" => Some(Self::BottomRight),
            _ => None,
        }
    }

    /// Canonical Mosaic / Observable Plot `frameAnchor` spelling.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Middle => "middle",
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
        }
    }
}

/// A plot's four per-side insets resolved from its Mosaic inset attributes.
///
/// `None` = the attribute is absent for that side, so the caller applies its
/// own default; `Some(v)` = an explicit value that overrides the default —
/// including an explicit `Some(0.0)`, the Mosaic-exact opt-out. Values are
/// literal-only: a `$param` reference or any non-numeric value resolves to
/// `None` here (a truly non-numeric value also earns a
/// [`crate::parse::ParseWarning::NonNumericInset`]; a lifted `$param` is a
/// recorded deferral, matching hexbin's literal-only `binWidth`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SideInsets {
    /// Left (x range start) inset in pixels.
    pub left: Option<f64>,
    /// Right (x range end) inset in pixels.
    pub right: Option<f64>,
    /// Top (y range end — screen y grows downward) inset in pixels.
    pub top: Option<f64>,
    /// Bottom (y range start) inset in pixels.
    pub bottom: Option<f64>,
}

/// Resolve a plot's four per-side insets from its attributes with Observable
/// Plot most-specific-wins precedence, per side:
/// `left = xInsetLeft ?? xInset ?? inset` (and symmetrically `right`, `top`,
/// `bottom`). Only literal numeric attributes (`Integer`/`Float`) are read;
/// anything else — including a lifted `$param` — is treated as absent for that
/// key and falls through to the next-most-specific one. This is the single
/// framework-free primitive both layout models' insets derive from.
#[must_use]
pub fn resolve_plot_insets(plot: &PlotNode) -> SideInsets {
    let num = |key: &str| -> Option<f64> {
        plot.attributes.get(key).and_then(|v| match v {
            SpecValue::Integer(n) => Some(*n as f64),
            SpecValue::Float(f) => Some(*f),
            _ => None,
        })
    };
    let global = num("inset");
    let x_axis = num("xInset");
    let y_axis = num("yInset");
    SideInsets {
        left: num("xInsetLeft").or(x_axis).or(global),
        right: num("xInsetRight").or(x_axis).or(global),
        top: num("yInsetTop").or(y_axis).or(global),
        bottom: num("yInsetBottom").or(y_axis).or(global),
    }
}

/// The plot settings that keep room round the map a projection draws.
pub const PROJECTION_INSET_KEYS: [&str; 5] = [
    "projectionInset",
    "projectionInsetBottom",
    "projectionInsetLeft",
    "projectionInsetRight",
    "projectionInsetTop",
];

/// `insets` with the sides a plot's projection asks for in their place: a side
/// is `projectionInsetLeft ?? projectionInset`, then what `insets` holds, as in
/// Observable Plot. A `$param` is read through the value it holds. A plot with
/// no drawn projection gets `insets` back, held by
/// `a_projection_keeps_its_own_room_over_the_plots`.
#[must_use]
pub fn resolve_projection_insets(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    insets: SideInsets,
) -> SideInsets {
    if resolve_projection(plot).is_none() {
        return insets;
    }
    let num = |key: &str| match literal_attribute(plot, params, key) {
        Some(SpecValue::Integer(n)) => Some(*n as f64),
        Some(SpecValue::Float(f)) if f.is_finite() => Some(*f),
        _ => None,
    };
    let whole = num("projectionInset");
    let side = |key: &str, under: Option<f64>| num(key).or(whole).or(under);
    SideInsets {
        left: side("projectionInsetLeft", insets.left),
        right: side("projectionInsetRight", insets.right),
        top: side("projectionInsetTop", insets.top),
        bottom: side("projectionInsetBottom", insets.bottom),
    }
}

/// A plot's four per-side margins as its spec declared them.
///
/// `None` = the spec left that side alone, so the caller lays its own default
/// there; `Some(v)` = a value the author wrote, including an explicit
/// `Some(0.0)`, the Mosaic-exact way to ask for no margin at all.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SideMargins {
    /// Left margin in pixels.
    pub left: Option<f64>,
    /// Right margin in pixels.
    pub right: Option<f64>,
    /// Top margin in pixels.
    pub top: Option<f64>,
    /// Bottom margin in pixels.
    pub bottom: Option<f64>,
}

/// Resolve a plot's four per-side margins from its own attributes with
/// Observable Plot most-specific-wins precedence, per side:
/// `left = marginLeft ?? margin` (and symmetrically `right`, `top`, `bottom`).
/// `margins: { left: 5 }` writes `marginLeft: 5`, as in Mosaic, and where a file
/// writes both the later stands.
///
/// Literal numbers are read, as [`resolve_plot_insets`] reads them: a `$param`
/// reference or a non-numeric value is absent for that key and falls through
/// to the next-most-specific one. A negative number reads as `0.0`, since no
/// side has less than no margin; a number that is not finite is absent, since
/// no layout can be drawn from it. A pure reading of the plot node: the plot's
/// titles grow what this returns downstream, and the parse has put what
/// `plotDefaults` gives before the plot's own keys, which so stand over it.
#[must_use]
pub fn resolve_plot_margins(plot: &PlotNode) -> SideMargins {
    resolve_plot_margins_in(plot, &IndexMap::new())
}

/// [`resolve_plot_margins`] with a `$param` read through the number it holds.
/// On a side the plot leaves alone, the most a mark asks for stands over the
/// default, as in Observable Plot.
#[must_use]
pub fn resolve_plot_margins_in(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> SideMargins {
    widened_by_marks(resolve_written_margins(plot, params), plot, params)
}

/// The margins the plot itself writes.
pub(super) fn resolve_written_margins(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> SideMargins {
    let pixels = |value: &SpecValue| -> Option<f64> {
        let value = match value {
            SpecValue::Param(param) => match params.get(&param.0)? {
                ParamNode::Value(held) => held,
                _ => return None,
            },
            value => value,
        };
        match value {
            SpecValue::Integer(n) => Some(*n as f64),
            SpecValue::Float(f) => Some(*f),
            _ => None,
        }
        .filter(|v| v.is_finite())
        .map(|v| v.max(0.0))
    };
    let written = |key: &str| plot.attributes.get(key).and_then(pixels);
    let together = match literal_attribute(plot, params, "margins") {
        Some(SpecValue::Object(sides)) => Some(sides),
        _ => None,
    };
    let place = |key: &str| plot.attributes.get_index_of(key);
    let global = written("margin");
    let side = |own: &str, name: &str| {
        let shared = together.and_then(|sides| sides.get(name)).and_then(pixels);
        let own_stands = place(own) > place("margins");
        match (written(own), shared) {
            (Some(own), Some(shared)) => Some(if own_stands { own } else { shared }),
            (own, shared) => own.or(shared).or(global),
        }
    };
    SideMargins {
        left: side("marginLeft", "left"),
        right: side("marginRight", "right"),
        top: side("marginTop", "top"),
        bottom: side("marginBottom", "bottom"),
    }
}

/// Observable Plot's default top margin, in pixels — the side a plot that
/// declares no `marginTop` is laid out at before its title grows it. The
/// render crate's `Margins::default` reads these four, so the fit check below
/// and the layout the plot is drawn in start from the same numbers.
pub const DEFAULT_MARGIN_TOP: f64 = 20.0;
/// Observable Plot's default right margin, in pixels. See [`DEFAULT_MARGIN_TOP`].
pub const DEFAULT_MARGIN_RIGHT: f64 = 20.0;
/// Observable Plot's default bottom margin, in pixels. See [`DEFAULT_MARGIN_TOP`].
pub const DEFAULT_MARGIN_BOTTOM: f64 = 30.0;
/// Observable Plot's default left margin, in pixels. See [`DEFAULT_MARGIN_TOP`].
pub const DEFAULT_MARGIN_LEFT: f64 = 40.0;

/// The band one present title adds to the margin it sits in: the left for a
/// y title, the bottom for an x title, the top for a plot title. The render
/// crate's `title::TITLE_BAND` is this constant, tied there to its title font.
pub const TITLE_BAND: f64 = 20.0;

/// The band a plot's own `title:` adds to its top margin: the title is the
/// chart's heading, set larger than an axis title and with room beneath it
/// before the plot. The render crate's `title::PLOT_TITLE_BAND` is this
/// constant, tied there to its heading font.
pub const PLOT_TITLE_BAND: f64 = 30.0;

/// **Why this plot has no data area to draw in**, or `None` when it has one.
///
/// Two faults, in the order they are checked:
///
/// 1. its `width` or `height` is NaN, infinite, zero or negative — the plot's
///    own attribute, or [`super::DEFAULT_PLOT_WIDTH`] / [`super::DEFAULT_PLOT_HEIGHT`] when
///    it declares no size;
/// 2. its left and right margins add up to more than its width, or its top
///    and bottom to more than its height, so the data area along that
///    dimension is inverted.
///
/// The margins are the ones the layout builds: each side the plot declares
/// ([`resolve_plot_margins`]) laid over Observable Plot's default, then grown
/// by [`TITLE_BAND`] on each side a title sits ([`title_bands`]). A title is counted when the
/// plot names it (`xLabel: Temperature`, `title:`), not when it suppresses it
/// (`xLabel: null`), and — for a derived axis title, whose text the render
/// crate reads off the lowered channel map — when some mark in the plot binds
/// that axis to a column, a transform, an aggregate or a `$param`. The render
/// crate's channel map titles an axis bound to a column, a bin, an aggregate
/// or a `$param`, and all four are counted here. It binds nothing to title for
/// an expression, an object or a sort, or for a sum, mean, minimum or maximum
/// that names no column, and those are counted too: there the parse reserves
/// a band the layout then does not draw, which refuses a plot within one band
/// of fitting rather than drawing it inverted.
///
/// Judged on the size the spec declares. The window can still hand a plot a
/// smaller allocation than that, and the sampling notice's band is grown at
/// composition, when it is known whether the plot was sampled; neither is
/// visible from the spec.
///
/// **A plot holding no mark is not judged.** It draws no data area — the
/// composition places no chart for it — and Mosaic sizes a plot that only
/// hosts a legend to a zero-size frame on purpose: the curated `legends.yaml`
/// writes `width: 0` for exactly that.
#[must_use]
pub fn plot_frame_fault(plot: &PlotNode) -> Option<FrameFault> {
    if !plot
        .items
        .iter()
        .any(|item| matches!(item, Component::Mark(_)))
    {
        return None;
    }
    let width = plot_width(plot);
    let height = plot_height(plot);
    for (key, value) in [("width", width), ("height", height)] {
        if !(value.is_finite() && value > 0.0) {
            return Some(FrameFault::Dimension { key, value });
        }
    }

    let declared = resolve_plot_margins(plot);
    let titles = resolve_axis_titles(plot);
    let axes = read_axes_settings(plot, &IndexMap::new());
    let base = margins_beside(&axes);
    let bands = title_bands(
        &axes,
        (
            axis_is_drawn(plot, axes.x.side, MarkKind::AxisX)
                && draws_axis_title(plot, &titles.x, "x"),
            axis_is_drawn(plot, axes.y.side, MarkKind::AxisY)
                && draws_axis_title(plot, &titles.y, "y"),
        ),
    );
    let side = |key, declared: Option<f64>, default, title_band| FrameSide {
        key,
        base: declared.unwrap_or(default),
        declared: declared.is_some(),
        title_band,
    };

    let left = side("marginLeft", declared.left, base.left, bands.left);
    let right = side("marginRight", declared.right, base.right, bands.right);
    let top = side(
        "marginTop",
        declared.top,
        base.top,
        bands.top
            + if titles.plot.is_some() {
                PLOT_TITLE_BAND
            } else {
                0.0
            },
    );
    let bottom = side("marginBottom", declared.bottom, base.bottom, bands.bottom);

    for (dimension, size, near, far) in [
        ("width", width, left, right),
        ("height", height, top, bottom),
    ] {
        if near.px() + far.px() > size {
            return Some(FrameFault::Margins {
                dimension,
                size,
                near,
                far,
            });
        }
    }
    None
}

/// Whether anything draws an axis its title can stand beside: the plot itself,
/// unless it hides its axis, or a mark of `kind`.
fn axis_is_drawn(plot: &PlotNode, side: Option<AxisSide>, kind: MarkKind) -> bool {
    side != Some(AxisSide::Hidden)
        || plot
            .items
            .iter()
            .any(|item| matches!(item, Component::Mark(mark) if mark.kind == kind))
}

/// Whether the layout reserves a title band for one positional axis — see
/// [`plot_frame_fault`] for why a derived title is counted from the marks'
/// bindings rather than from the lowered channel map the title's text comes
/// from.
fn draws_axis_title(plot: &PlotNode, decision: &AxisTitle, channel: &str) -> bool {
    match decision {
        AxisTitle::Override(_) => true,
        AxisTitle::Suppress => false,
        AxisTitle::Derive => plot.items.iter().any(|item| {
            let Component::Mark(mark) = item else {
                return false;
            };
            match mark.options.get(channel) {
                Some(ValueOrParamRef::Value(value)) => may_name_an_axis(value),
                // The lowerer projects a positional `$param` as a column named
                // for the param, and the render crate binds the axis to that
                // column and titles it with the param's name.
                Some(ValueOrParamRef::Param(_)) => true,
                None => false,
            }
        }),
    }
}

/// Whether a positional channel's value can bind the axis to something a
/// derived title is read from. Exhaustive with no wildcard, so a new
/// [`SpecValue`] variant chooses here before it compiles. A transform left out
/// would under-count: [`SpecValue::Bin`]'s binned column is one the render
/// crate titles.
fn may_name_an_axis(value: &SpecValue) -> bool {
    match value {
        SpecValue::String(_)
        | SpecValue::Object(_)
        | SpecValue::Expression(_)
        | SpecValue::Aggregate { .. }
        | SpecValue::Bin { .. }
        | SpecValue::Sort { .. }
        | SpecValue::Transform(_) => true,
        SpecValue::Null
        | SpecValue::Bool(_)
        | SpecValue::Integer(_)
        | SpecValue::Float(_)
        | SpecValue::Array(_)
        | SpecValue::Param(_) => false,
    }
}

/// How a diagnostic names a chart to the person reading it: the plot's
/// `title`, else its non-empty `name:`, else `Chart N` counted from one in
/// [`super::collect_plot_nodes`]' document order. `None` for the one plot of a
/// file that gives it neither, which a sentence calls "This chart"
/// (`chart_label_prefers_title_then_name_then_ordinal_and_omits_single_unnamed`).
/// A component path is never part of it.
#[must_use]
pub fn chart_label(plot_index: usize, total_plots: usize, plot: &PlotNode) -> Option<String> {
    if let Some(title) = resolve_plot_title(plot) {
        return Some(title);
    }
    match plot.attributes.get("name") {
        Some(SpecValue::String(name)) if !name.is_empty() => Some(name.clone()),
        _ if total_plots <= 1 => None,
        _ => Some(format!("Chart {}", plot_index + 1)),
    }
}

/// [`chart_label`] for the plot at component path `path` in `spec`. `None`
/// when the file's one plot has no title or name, and when no plot sits at
/// `path`: both are worded "This chart".
#[must_use]
pub fn chart_label_at(spec: &crate::ast::Spec, path: &str) -> Option<String> {
    let plots = super::collect_plot_nodes(spec);
    let total = plots.len();
    plots
        .iter()
        .position(|(at, _)| at == path)
        .and_then(|index| chart_label(index, total, plots[index].1))
}

/// What a sentence about one chart opens with: `Revenue: ` for a chart
/// [`chart_label`] names, and an empty string for the one it does not
/// (`chart_prefix_is_empty_for_an_unnamed_chart`), so the sentence keeps its
/// own capital either way.
#[must_use]
pub fn chart_prefix(plot: Option<&str>) -> String {
    plot.map(|label| format!("{label}: ")).unwrap_or_default()
}

/// One axis title's resolved decision, from a plot's `xLabel` / `yLabel`
/// attribute. Pure: the DERIVE case is turned into a concrete field name at the
/// render site (which holds the channel map). This resolver only decides which
/// of the three a plot asks for, mirroring [`resolve_plot_insets`]'s
/// literal-only reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AxisTitle {
    /// An explicit author string (`xLabel: Arrival Delay`) — used verbatim.
    Override(String),
    /// Explicitly suppressed (`xLabel: null` or `xLabel: ""`) — no title, no
    /// reserved band. The Mosaic-exact opt-out.
    Suppress,
    /// No label attribute (or a `$param` / non-string value that degrades) —
    /// derive the title from the encoding's column name at the render site.
    Derive,
}

/// A plot's resolved axis + plot titles — the DECISIONS. The DERIVE field names
/// and the margin growth resolve downstream (render/assembly). `x`/`y` are
/// per-axis decisions; `plot` is the optional per-plot title text (`None` =
/// absent, empty, null, or non-string).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxisTitles {
    /// The x-axis title decision.
    pub x: AxisTitle,
    /// The y-axis title decision.
    pub y: AxisTitle,
    /// The per-plot title text, if any.
    pub plot: Option<String>,
}

/// Resolve one axis label attribute (`xLabel` / `yLabel`) into an [`AxisTitle`]
/// decision. Literal-only, mirroring [`resolve_plot_insets`]:
/// - a non-empty string → [`AxisTitle::Override`];
/// - an explicit `null` or empty string → [`AxisTitle::Suppress`];
/// - absent, a lifted `$param` (recorded deferral), or any other non-string
///   value → [`AxisTitle::Derive`]. A truly non-string value (number/boolean)
///   also earns a [`crate::parse::ParseWarning::NonStringLabel`] at PARSE time
///   (in `walk_plot`, exactly like `NonNumericInset`) — never here.
pub(super) fn resolve_axis_label(plot: &PlotNode, key: &str) -> AxisTitle {
    match plot.attributes.get(key) {
        Some(SpecValue::String(s)) if !s.is_empty() => AxisTitle::Override(s.clone()),
        Some(SpecValue::String(_)) | Some(SpecValue::Null) => AxisTitle::Suppress,
        _ => AxisTitle::Derive,
    }
}

/// Resolve a plot's optional per-plot title from its `title` attribute — a
/// non-empty literal string, else `None` (absent, empty, null, or non-string).
#[must_use]
pub fn resolve_plot_title(plot: &PlotNode) -> Option<String> {
    match plot.attributes.get("title") {
        Some(SpecValue::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// Resolve a plot's axis + plot titles from its attributes, with the axis-inset
/// literal-only, most-specific convention. A PURE resolver: it returns the
/// Override / Suppress / Derive decision per axis (the DERIVE field name is
/// resolved at the render site from the channel map) plus the optional plot
/// title, and emits NO warnings — the non-string `ParseWarning::NonStringLabel`
/// is raised at parse time in `walk_plot`, exactly as `NonNumericInset` is. This
/// is the single framework-free primitive the render/scene path consumes.
#[must_use]
pub fn resolve_axis_titles(plot: &PlotNode) -> AxisTitles {
    AxisTitles {
        x: resolve_axis_label(plot, "xLabel"),
        y: resolve_axis_label(plot, "yLabel"),
        plot: resolve_plot_title(plot),
    }
}

/// Resolve a plot's colour legend label from its `colorLabel` attribute,
/// mirroring [`resolve_axis_titles`]:
/// - a non-empty string -> [`AxisTitle::Override`];
/// - an explicit `null` or empty string -> [`AxisTitle::Suppress`];
/// - absent, a lifted `$param`, or any other non-string value ->
///   [`AxisTitle::Derive`].
#[must_use]
pub fn resolve_colour_label(plot: &PlotNode) -> AxisTitle {
    resolve_axis_label(plot, "colorLabel")
}

/// Resolve a plot's opacity legend label from its `opacityLabel` attribute, as
/// [`resolve_colour_label`] reads the colour legend's.
#[must_use]
pub fn resolve_opacity_label(plot: &PlotNode) -> AxisTitle {
    resolve_axis_label(plot, "opacityLabel")
}

#[cfg(test)]
mod tests {
    use super::super::tests::plot_with;
    use super::*;
    use crate::ast::{ParamRef, SpecValue};

    // --- plot inset attribute resolution (most-specific-wins) ---

    #[test]
    fn global_inset_sets_all_four_sides() {
        let p = plot_with(&[("inset", SpecValue::Integer(5))]);
        assert_eq!(
            resolve_plot_insets(&p),
            SideInsets {
                left: Some(5.0),
                right: Some(5.0),
                top: Some(5.0),
                bottom: Some(5.0),
            }
        );
    }

    #[test]
    fn per_axis_overrides_global() {
        // xInset governs left+right; yInset governs top+bottom; global fills gaps.
        let p = plot_with(&[
            ("inset", SpecValue::Integer(2)),
            ("xInset", SpecValue::Float(8.0)),
        ]);
        assert_eq!(
            resolve_plot_insets(&p),
            SideInsets {
                left: Some(8.0),
                right: Some(8.0),
                top: Some(2.0),
                bottom: Some(2.0),
            }
        );
    }

    #[test]
    fn per_side_is_most_specific() {
        // Per-side beats per-axis beats global, independently on each side.
        let p = plot_with(&[
            ("inset", SpecValue::Integer(1)),
            ("xInset", SpecValue::Integer(4)),
            ("xInsetLeft", SpecValue::Integer(10)),
            ("yInsetTop", SpecValue::Integer(7)),
        ]);
        assert_eq!(
            resolve_plot_insets(&p),
            SideInsets {
                left: Some(10.0),  // xInsetLeft
                right: Some(4.0),  // xInset
                top: Some(7.0),    // yInsetTop
                bottom: Some(1.0), // global inset
            }
        );
    }

    #[test]
    fn explicit_zero_is_preserved_not_dropped() {
        // Explicit 0 is Some(0.0) — the Mosaic-exact opt-out — not "absent".
        let p = plot_with(&[("xInsetRight", SpecValue::Integer(0))]);
        let got = resolve_plot_insets(&p);
        assert_eq!(got.right, Some(0.0));
        assert_eq!(
            got.left, None,
            "unspecified side stays absent (default applies)"
        );
    }

    #[test]
    fn absent_is_none_and_nonnumeric_falls_through() {
        // No inset attrs at all → all None. A non-numeric per-side value degrades
        // to absent for that key and falls through to the next-most-specific.
        assert_eq!(resolve_plot_insets(&plot_with(&[])), SideInsets::default());
        let p = plot_with(&[
            ("xInset", SpecValue::Integer(6)),
            ("xInsetLeft", SpecValue::String("nope".into())),
        ]);
        // xInsetLeft is non-numeric → falls through to xInset(6).
        assert_eq!(resolve_plot_insets(&p).left, Some(6.0));
    }

    #[test]
    fn a_projection_keeps_its_own_room_over_the_plots() {
        let mut params = IndexMap::new();
        params.insert("room".into(), ParamNode::Value(SpecValue::Integer(9)));
        let mut written = vec![
            ("inset", SpecValue::Integer(3)),
            ("yInsetTop", SpecValue::Integer(4)),
            (
                "projectionInsetLeft",
                SpecValue::Param(ParamRef("room".into())),
            ),
            ("projectionInsetTop", SpecValue::Null),
        ];
        let read = |written: &[(&str, SpecValue)]| {
            let plot = plot_with(written);
            let got = resolve_projection_insets(&plot, &params, resolve_plot_insets(&plot));
            [got.left, got.right, got.top, got.bottom].map(Option::unwrap)
        };
        assert_eq!(read(&written), [3.0, 3.0, 4.0, 3.0]);
        written.push(("projectionType", SpecValue::String("mercator".into())));
        assert_eq!(read(&written), [9.0, 3.0, 4.0, 3.0]);
        written.push(("projectionInsetRight", SpecValue::Float(f64::NAN)));
        written.push(("projectionInset", SpecValue::Float(0.0)));
        assert_eq!(read(&written), [9.0, 0.0, 0.0, 0.0]);
    }

    // --- plot margin attribute resolution (most-specific-wins) ---

    #[test]
    fn each_margin_key_reaches_its_own_side_and_only_that_side() {
        // Four distinct values, so a swapped pair of sides cannot pass.
        let p = plot_with(&[
            ("marginTop", SpecValue::Integer(1)),
            ("marginRight", SpecValue::Integer(2)),
            ("marginBottom", SpecValue::Integer(3)),
            ("marginLeft", SpecValue::Float(4.5)),
        ]);
        assert_eq!(
            resolve_plot_margins(&p),
            SideMargins {
                top: Some(1.0),
                right: Some(2.0),
                bottom: Some(3.0),
                left: Some(4.5),
            }
        );
        // One declared side leaves the other three absent, so the caller's
        // default still applies to them.
        let only_left = resolve_plot_margins(&plot_with(&[("marginLeft", SpecValue::Integer(0))]));
        assert_eq!(
            only_left.left,
            Some(0.0),
            "an explicit 0 is a value, not absent"
        );
        assert_eq!(
            (only_left.top, only_left.right, only_left.bottom),
            (None, None, None)
        );
    }

    #[test]
    fn the_margin_shorthand_sets_every_side_and_a_side_key_overrides_it() {
        let p = plot_with(&[
            ("margin", SpecValue::Integer(7)),
            ("marginBottom", SpecValue::Integer(9)),
        ]);
        assert_eq!(
            resolve_plot_margins(&p),
            SideMargins {
                top: Some(7.0),
                right: Some(7.0),
                bottom: Some(9.0),
                left: Some(7.0),
            }
        );
    }

    #[test]
    fn a_margin_that_is_not_a_usable_number_is_not_a_declared_margin() {
        // No margin attributes at all → nothing declared.
        assert_eq!(
            resolve_plot_margins(&plot_with(&[])),
            SideMargins::default()
        );
        // A non-numeric side key falls through to the shorthand, as insets do.
        let p = plot_with(&[
            ("margin", SpecValue::Integer(6)),
            ("marginLeft", SpecValue::String("wide".into())),
        ]);
        assert_eq!(resolve_plot_margins(&p).left, Some(6.0));
        // A negative number reads as no margin; a non-finite one is absent.
        let p = plot_with(&[
            ("marginLeft", SpecValue::Integer(-12)),
            ("marginRight", SpecValue::Float(f64::INFINITY)),
            ("marginTop", SpecValue::Float(f64::NAN)),
        ]);
        let got = resolve_plot_margins(&p);
        assert_eq!(got.left, Some(0.0));
        assert_eq!((got.right, got.top), (None, None));
    }

    #[test]
    fn resolve_axis_titles_override_suppress_derive() {
        // Override: a non-empty string is used verbatim.
        let p = plot_with(&[
            ("xLabel", SpecValue::String("Arrival Delay".into())),
            ("yLabel", SpecValue::Null),
        ]);
        let t = resolve_axis_titles(&p);
        assert_eq!(t.x, AxisTitle::Override("Arrival Delay".into()));
        assert_eq!(t.y, AxisTitle::Suppress, "explicit null suppresses");

        // Empty string also suppresses (the card's wording; corpus uses null).
        assert_eq!(
            resolve_axis_titles(&plot_with(&[("xLabel", SpecValue::String(String::new()))])).x,
            AxisTitle::Suppress,
        );

        // Absent → Derive; a $param → Derive (recorded deferral, treated absent);
        // a number/boolean → Derive (the warning is a parse-time concern).
        assert_eq!(resolve_axis_titles(&plot_with(&[])).x, AxisTitle::Derive);
        assert_eq!(
            resolve_axis_titles(&plot_with(&[("yLabel", SpecValue::Integer(42))])).y,
            AxisTitle::Derive,
            "a non-string label degrades to Derive here (no warning in the resolver)",
        );
        assert_eq!(
            resolve_axis_titles(&plot_with(&[(
                "xLabel",
                SpecValue::Param(crate::ast::ParamRef::new("p"))
            )]))
            .x,
            AxisTitle::Derive,
        );
    }

    #[test]
    fn resolve_colour_label_override_suppress_derive() {
        assert_eq!(
            resolve_colour_label(&plot_with(&[(
                "colorLabel",
                SpecValue::String("quakes (capped at 110)".into()),
            )])),
            AxisTitle::Override("quakes (capped at 110)".into()),
        );
        assert_eq!(
            resolve_colour_label(&plot_with(&[("colorLabel", SpecValue::Null)])),
            AxisTitle::Suppress,
        );
        assert_eq!(
            resolve_colour_label(&plot_with(&[(
                "colorLabel",
                SpecValue::String(String::new()),
            )])),
            AxisTitle::Suppress,
        );
        assert_eq!(resolve_colour_label(&plot_with(&[])), AxisTitle::Derive);
        assert_eq!(
            resolve_colour_label(&plot_with(&[("colorLabel", SpecValue::Integer(42))])),
            AxisTitle::Derive,
        );
        assert_eq!(
            resolve_colour_label(&plot_with(&[(
                "colorLabel",
                SpecValue::Param(crate::ast::ParamRef::new("p")),
            )])),
            AxisTitle::Derive,
        );
    }

    fn text(value: &str) -> SpecValue {
        SpecValue::String(value.to_string())
    }

    #[test]
    fn chart_label_prefers_title_then_name_then_ordinal_and_omits_single_unnamed() {
        let titled = plot_with(&[("title", text("Revenue")), ("name", text("rev"))]);
        let named = plot_with(&[("name", text("units"))]);
        let plain = plot_with(&[]);
        assert_eq!(chart_label(0, 1, &plain), None);
        assert_eq!(chart_label(0, 1, &titled).as_deref(), Some("Revenue"));
        assert_eq!(chart_label(0, 3, &titled).as_deref(), Some("Revenue"));
        assert_eq!(chart_label(1, 3, &named).as_deref(), Some("units"));
        assert_eq!(chart_label(2, 3, &plain).as_deref(), Some("Chart 3"));
        // An empty title or name is no label.
        let empty = plot_with(&[("title", text("")), ("name", text(""))]);
        assert_eq!(chart_label(0, 1, &empty), None);
        assert_eq!(chart_label(1, 2, &empty).as_deref(), Some("Chart 2"));
    }

    #[test]
    fn chart_prefix_is_empty_for_an_unnamed_chart() {
        assert_eq!(chart_prefix(None), "");
        assert_eq!(chart_prefix(Some("Chart 2")), "Chart 2: ");
    }

    #[test]
    fn resolve_plot_title_string_only() {
        assert_eq!(
            resolve_plot_title(&plot_with(&[(
                "title",
                SpecValue::String("Weather".into())
            )])),
            Some("Weather".to_string()),
        );
        // Absent, empty, null, and non-string all → None (no title, no band).
        assert_eq!(resolve_plot_title(&plot_with(&[])), None);
        assert_eq!(
            resolve_plot_title(&plot_with(&[("title", SpecValue::String(String::new()))])),
            None,
        );
        assert_eq!(
            resolve_plot_title(&plot_with(&[("title", SpecValue::Null)])),
            None
        );
        assert_eq!(
            resolve_plot_title(&plot_with(&[("title", SpecValue::Integer(3))])),
            None,
        );
    }

    #[test]
    fn frame_anchor_round_trips_all_nine_wire_names() {
        for name in [
            "middle",
            "top",
            "bottom",
            "left",
            "right",
            "top-left",
            "top-right",
            "bottom-left",
            "bottom-right",
        ] {
            let anchor = FrameAnchor::from_wire(name).expect("recognised frameAnchor");
            assert_eq!(anchor.wire_name(), name);
        }
        assert_eq!(FrameAnchor::from_wire("center"), None);
        assert_eq!(FrameAnchor::from_wire(""), None);
    }
}

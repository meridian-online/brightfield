//! Layout computation for Mosaic spec composition trees.
//!
//! Pure function of the AST — walks [`Component`] trees and produces positioned
//! [`LayoutNode`] trees with pixel-accurate coordinates.
//!
//! Two sizing regimes, chosen per axis by the viewport handed to
//! [`compute_layout`]. An axis whose viewport extent is not a positive finite
//! number is **unconstrained**: every node takes its intrinsic size on that
//! axis — a plot's declared `width:`/`height:`, or [`DEFAULT_PLOT_WIDTH`] /
//! [`DEFAULT_PLOT_HEIGHT`]. An axis with a positive extent is **constrained**:
//! the root fills it, and each container distributes what is left after its
//! fixed-size children among the ones the private `component_flexes` admits, in
//! proportion to their intrinsic sizes.

mod axis;
mod axis_settings;
mod colour;
mod density;
mod density_option;
mod facet;
mod facet_settings;
mod filter;
mod frame;
mod mark_frame;
mod mark_style;
mod placed;
mod projection;
mod projection_shape;
mod ramp_settings;
mod scale;
mod scale_settings;
mod shape_words;
mod tip;

use indexmap::IndexMap;

use crate::ast::{
    Component, ConcatNode, Input, LegendNode, ParamNode, PlotNode, SpaceNode, Spec, SpecValue,
    ValueOrParamRef,
};
use crate::vocab::{InputKind, LegendChannel};

pub use axis::{
    axis_end_switch, axis_reverse_switch, grid_switch, param_held_axis_warnings, read_domains_in,
    read_tick_format, refused_setting_warning, resolve_axis_ends, resolve_axis_ends_in,
    resolve_axis_reverse, resolve_axis_reverse_in, resolve_domains, resolve_fixed_domains,
    resolve_grid_lines, resolve_grid_lines_in, resolve_tick_counts, resolve_tick_counts_in,
    resolve_tick_formats, resolve_tick_formats_in, tick_count_target, AxisEnd, AxisEnds,
    AxisFormat, AxisReverse, DomainReading, DomainReadings, FixedDomains, GridLines, TickCounts,
    TickFormatReading, TickFormats, DEFAULT_TICK_COUNT, MAX_TICK_COUNT,
};
use axis_settings::plot_clip;
pub use axis_settings::{
    axis_setting_needs, margins_beside, plot_setting_needs, positional_axis_setting,
    read_axes_settings, read_axis_mark_settings, read_axis_settings, read_axis_ticks,
    resolve_aspect_ratio_in, resolve_plot_clip_in, title_bands, AxesSettings, AxisSettings,
    AxisSide, AxisTicks, FrameSides, PlotClip, TickValue, DEFAULT_TICK_PADDING, DEFAULT_TICK_SIZE,
};
pub use colour::{
    colour_domain, colour_pivot, colour_range, colour_reverse_switch, param_held_colour_warnings,
    read_colour_scale, read_colour_scheme, read_colour_steps, resolve_colour_domain,
    resolve_colour_pivot, resolve_colour_range, resolve_colour_reverse,
    resolve_colour_scale_diverging, resolve_colour_scale_log, resolve_colour_scale_quantile,
    resolve_colour_scale_quantize, resolve_colour_scheme_name, resolve_colour_steps, ColourDomain,
    ColourScaleReading, ColourSchemeReading, ColourStepsReading, DEFAULT_COLOUR_STEPS,
    DEFAULT_QUANTILE_STEPS, DRAWN_COLOUR_SCALES, DRAWN_COLOUR_SCHEMES, MAX_COLOUR_STEPS,
};
pub use density::{
    curve_bins, density_groups, density_in_pixels, grid_defaults, GridDefaults, CURVE_OPTION_KEYS,
    DENSITY_WORD, GRID_OPTION_KEYS,
};
pub use density_option::{
    density_option_is_refused, density_option_takes, held_option, idle_density_options,
    FILLING_WORDS,
};
pub(crate) use facet::named_mark_facets;
pub use facet::{
    mark_kind_splits, mark_kind_takes_facet_anchor, plot_can_split, plot_is_split,
    resolve_mark_facets, FacetAnchor, MarkFacets, FACET_OPTION_KEYS,
};
pub use facet_settings::{
    is_facet_setting, read_facet_settings, FacetSettings, FacetSideSettings, FacetValue,
};
pub use filter::{
    mark_is_aggregating, mark_kind_filters, resolve_mark_filter, MarkFilter, MARK_FILTER_COLUMN,
    MARK_FILTER_KEY,
};
use frame::resolve_written_margins;
pub use frame::{
    chart_label, chart_label_at, chart_prefix, plot_frame_fault, resolve_axis_titles,
    resolve_colour_label, resolve_opacity_label, resolve_plot_insets, resolve_plot_margins,
    resolve_plot_margins_in, resolve_plot_title, resolve_projection_insets, AxisTitle, AxisTitles,
    FrameAnchor, SideInsets, SideMargins, DEFAULT_MARGIN_BOTTOM, DEFAULT_MARGIN_LEFT,
    DEFAULT_MARGIN_RIGHT, DEFAULT_MARGIN_TOP, PLOT_TITLE_BAND, PROJECTION_INSET_KEYS, TITLE_BAND,
};
pub use mark_frame::{
    idle_mark_margins, left_to_a_mark, mark_kind_meets_the_frame, resolve_mark_clip,
    MARK_FRAME_KEYS,
};
pub use mark_style::{
    mark_kind_orders_rows, mark_kind_row_selects, mark_row_select, paint_option_reads,
    read_sort_spec, read_stack_offset, read_stack_order, BlendMode, LineCap, LineJoin, MarkStyle,
    NumberOrColumn, Series,
};
pub use placed::{
    below_legends, below_legends_with, collect_input_nodes, collect_legend_nodes,
    collect_plot_nodes, page_legends_with, placed_concat_titles, placed_concat_titles_with,
    placed_input_nodes, placed_inputs, placed_inputs_with, placed_legend_nodes, placed_legends,
    placed_legends_with, placed_plots, placed_plots_with, BelowLegend, PageLegend,
    PlacedConcatTitle, PlacedInput, PlacedLegend, PlacedPlot,
};
pub use projection::{
    resolve_geometry_column, resolve_projection, ResolvedProjection, DEFAULT_GEOMETRY_COLUMN,
};
pub use projection_shape::{
    read_geojson, resolve_projection_domain, resolve_projection_parallels, takes_parallels,
    GeoShape, Position, PROJECTION_SHAPE_KEYS,
};
pub use ramp_settings::{
    ramp_setting, ramp_setting_needs, read_ramp_settings, ColourMix, RampSettings,
};
pub use scale::{
    plot_scale_key, read_plot_scales_in, resolve_plot_scales, resolve_plot_scales_in,
    resolve_plot_stack_offset, PlotAxis, PlotScaleReadings, PlotScales, ScaleReading, ScaleType,
    StackOffset, STACK_OFFSET_KEY,
};
pub use scale_settings::{
    data_domains_in, positional_scale_setting, read_scale_settings, resolve_plot_curves_in,
    scale_setting_needs, PlotCurves, ScaleCurve, ScaleSettings,
};
pub use shape_words::{
    ArrowSweep, Curve, FontStyle, FontWeight, FrameEdge, Interval, LabelAnchor, LabelArrow,
    LineAnchor, MarkStackOffset, Marker, RowSelect, SortSpec, StackOrder, Symbol, SymbolOrColumn,
    TextAnchorWord, TextOverflow, TimeIntervalUnit,
};
pub(crate) use tip::unread_tip_parts;
pub use tip::{
    mark_kind_reads_out, MarkReadout, MarkTip, TipFormat, READOUT_OPTION_KEYS, TIP_RADIUS,
};

// ---------------------------------------------------------------------------
// Rect
// ---------------------------------------------------------------------------

/// An axis-aligned rectangle with position and size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    /// Construct a new Rect.
    #[must_use]
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// A zero-sized rect at the origin.
    #[must_use]
    pub fn zero() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        }
    }
}

// ---------------------------------------------------------------------------
// Default sizes
// ---------------------------------------------------------------------------

/// Default plot width (pixels).
pub const DEFAULT_PLOT_WIDTH: f64 = 640.0;
/// Default plot height (pixels).
pub const DEFAULT_PLOT_HEIGHT: f64 = 400.0;
/// Default input widget width (pixels).
pub const DEFAULT_INPUT_WIDTH: f64 = 200.0;
/// Default input widget height (pixels).
pub const DEFAULT_INPUT_HEIGHT: f64 = 32.0;
/// Default width per unstated table column when `width:` is a partial map (pixels).
pub const DEFAULT_TABLE_COLUMN_WIDTH: f64 = 100.0;
/// Default table input width when neither `width` nor `maxWidth` is declared (pixels).
pub const DEFAULT_TABLE_WIDTH: f64 = 560.0;
/// Default table input height when `height` is not declared (pixels).
pub const DEFAULT_TABLE_HEIGHT: f64 = 240.0;
/// Row height for a `style: radio` input's option rows (the
/// Meridian density row ladder). Shared with the vello resting twin
/// (`brightfield-render` `render_radio`), the SLIDER_* sync convention.
pub const RADIO_ROW_HEIGHT: f64 = 22.0;
/// Vertical chrome padding a radio-presented input adds around its rows —
/// `height = RADIO_ROW_HEIGHT · N + RADIO_CHROME_PAD`. Shared with the
/// render twin like [`RADIO_ROW_HEIGHT`].
pub const RADIO_CHROME_PAD: f64 = 10.0;
/// Default legend width (pixels).
pub const DEFAULT_LEGEND_WIDTH: f64 = 120.0;
/// Default legend height (pixels).
pub const DEFAULT_LEGEND_HEIGHT: f64 = 24.0;
/// The height of the band a colour legend takes under the plot it is for, in a
/// `vconcat` (pixels): the name and the ramp in one row and the ramp's values in
/// the row under it, or the swatches in a row. The band is as wide as the plot
/// above it, and the plot takes the height that is left.
pub const BELOW_LEGEND_HEIGHT: f64 = 44.0;
/// The width of the box a legend is drawn in when it stands on the page by
/// itself and writes no `width:`: in a plot that holds no mark, or beside one
/// and for it ([`page_legend_size`]). Room for the legend's name and, after it,
/// a ramp or a row of swatches.
pub const PAGE_LEGEND_WIDTH: f64 = 480.0;
/// The height of that box when the legend writes no `height:`: the height of a
/// legend under its plot, which is drawn the same way.
pub const PAGE_LEGEND_HEIGHT: f64 = BELOW_LEGEND_HEIGHT;
/// Default base font size for `em` unit conversion (pixels).
pub const DEFAULT_BASE_FONT_SIZE: f64 = 16.0;

// ---------------------------------------------------------------------------
// LayoutNode
// ---------------------------------------------------------------------------

/// A positioned node in the layout tree. Mirrors [`Component`] variants, each
/// carrying a [`Rect`] and children where applicable.
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutNode {
    /// A plot with its computed position and size.
    Plot {
        rect: Rect,
        children: Vec<LayoutNode>,
    },
    /// Horizontal concatenation container.
    HConcat {
        rect: Rect,
        children: Vec<LayoutNode>,
    },
    /// Vertical concatenation container.
    VConcat {
        rect: Rect,
        children: Vec<LayoutNode>,
    },
    /// Horizontal spacer.
    HSpace { rect: Rect },
    /// Vertical spacer.
    VSpace { rect: Rect },
    /// A standalone legend.
    Legend { rect: Rect },
    /// A standalone input widget.
    Input { rect: Rect },
    /// A bare mark at the composition level.
    Mark { rect: Rect },
    /// A bare interactor at the composition level.
    Interactor { rect: Rect },
}

impl LayoutNode {
    /// Get the rect for any layout node variant.
    #[must_use]
    pub fn rect(&self) -> &Rect {
        match self {
            LayoutNode::Plot { rect, .. }
            | LayoutNode::HConcat { rect, .. }
            | LayoutNode::VConcat { rect, .. }
            | LayoutNode::HSpace { rect }
            | LayoutNode::VSpace { rect }
            | LayoutNode::Legend { rect }
            | LayoutNode::Input { rect }
            | LayoutNode::Mark { rect }
            | LayoutNode::Interactor { rect } => rect,
        }
    }
}

/// The result of layout computation — an optional root node (None if the spec
/// has no visible root component).
pub type LayoutTree = Option<LayoutNode>;

// ---------------------------------------------------------------------------
// Space value resolution
// ---------------------------------------------------------------------------

/// Resolve a spacer value to pixels.
///
/// - Integer and float values are treated as pixel values directly.
/// - String values ending in `em` are multiplied by `base_font_size`.
/// - Other string values and non-numeric types return 0.0.
#[must_use]
pub fn resolve_space_value(value: &SpecValue, base_font_size: f64) -> f64 {
    match value {
        SpecValue::Integer(n) => *n as f64,
        SpecValue::Float(f) => *f,
        SpecValue::String(s) => {
            let trimmed = s.trim();
            if let Some(num_str) = trimmed.strip_suffix("em") {
                num_str.trim().parse::<f64>().unwrap_or(0.0) * base_font_size
            } else {
                // Try parsing as a bare number string.
                trimmed.parse::<f64>().unwrap_or(0.0)
            }
        }
        _ => 0.0,
    }
}

// ---------------------------------------------------------------------------
// compute_layout
// ---------------------------------------------------------------------------

/// The size a container offers a child, per axis. `None` on an axis leaves
/// that axis to the child's intrinsic size.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Avail {
    /// Offered width in pixels, or `None` for unconstrained.
    pub width: Option<f64>,
    /// Offered height in pixels, or `None` for unconstrained.
    pub height: Option<f64>,
}

impl Avail {
    /// Nothing offered on either axis — intrinsic sizing throughout.
    #[must_use]
    pub fn unconstrained() -> Self {
        Self::default()
    }

    /// The offer a `viewport` rect carries.
    ///
    /// An extent constrains its axis when it is finite and greater than zero;
    /// anything else — `0.0`, a negative, a NaN — is unconstrained, which is
    /// what [`Rect::zero`] means to every caller that measures a spec's own
    /// intrinsic size.
    #[must_use]
    pub fn from_viewport(viewport: Rect) -> Self {
        Self {
            width: offered(viewport.width),
            height: offered(viewport.height),
        }
    }
}

fn offered(extent: f64) -> Option<f64> {
    (extent.is_finite() && extent > 0.0).then_some(extent)
}

/// Compute the layout tree for a spec.
///
/// Walks `spec.root` and produces a [`LayoutTree`] with positioned nodes.
/// If the spec has no root component, returns `None`.
///
/// `viewport.x` / `viewport.y` place the root; `viewport.width` /
/// `viewport.height` are the size offered to it, read through
/// [`Avail::from_viewport`].
#[must_use]
pub fn compute_layout(spec: &Spec, viewport: Rect) -> LayoutTree {
    compute_layout_with(spec, viewport, &|_, _| PLOT_TITLE_BAND)
}

/// [`compute_layout`], using `title_height(title, width)` to measure the band
/// height of any titled `hconcat` / `vconcat` container at its resolved width.
#[must_use]
pub fn compute_layout_with(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
) -> LayoutTree {
    let hosts = LegendHosts::of(spec);
    spec.root.as_ref().map(|root| {
        layout_component(
            root,
            viewport.x,
            viewport.y,
            Avail::from_viewport(viewport),
            title_height,
            &hosts,
        )
    })
}

/// Recursively lay out a component at the given `(x, y)` origin, taking `avail`
/// on each axis it offers and the component's intrinsic size on each it does
/// not.
fn layout_component(
    component: &Component,
    x: f64,
    y: f64,
    avail: Avail,
    title_height: &dyn Fn(&str, f64) -> f64,
    hosts: &LegendHosts<'_>,
) -> LayoutNode {
    match component {
        Component::Plot(plot) => layout_plot(plot, x, y, avail, title_height, hosts),
        Component::HConcat(concat) => layout_hconcat(concat, x, y, avail, title_height, hosts),
        Component::VConcat(concat) => layout_vconcat(concat, x, y, avail, title_height, hosts),
        Component::HSpace(space) => layout_hspace(space, x, y),
        Component::VSpace(space) => layout_vspace(space, x, y),
        Component::Legend(legend) => {
            let (w, h) = hosts.box_of(legend);
            LayoutNode::Legend {
                rect: Rect::new(x, y, w, h),
            }
        }
        Component::Input(input) => LayoutNode::Input {
            rect: Rect::new(x, y, input_widget_width(input), input_widget_height(input)),
        },
        Component::Mark(_) => LayoutNode::Mark {
            rect: Rect::new(
                x,
                y,
                avail.width.unwrap_or(DEFAULT_PLOT_WIDTH),
                avail.height.unwrap_or(DEFAULT_PLOT_HEIGHT),
            ),
        },
        Component::Interactor(_) => LayoutNode::Interactor {
            rect: Rect::new(x, y, 0.0, 0.0),
        },
    }
}

// ---------------------------------------------------------------------------
// Intrinsic measurement
// ---------------------------------------------------------------------------

/// The size a component takes when nothing is offered to it — the weight a
/// constrained container shares its residual out by, and the answer
/// [`compute_layout`] gives on an unconstrained axis.
///
/// A measurement pass rather than a second layout pass: measuring by laying the
/// subtree out unconstrained and reading its rect would double the recursion at
/// every level of a concat tree.
fn intrinsic_size(
    component: &Component,
    title_height: &dyn Fn(&str, f64) -> f64,
    hosts: &LegendHosts<'_>,
) -> (f64, f64) {
    match component {
        Component::Plot(plot) => {
            legend_host_size(plot).unwrap_or_else(|| (plot_width(plot), plot_height(plot)))
        }
        Component::HConcat(concat) => {
            let (w, h) = concat
                .items
                .iter()
                .map(|item| intrinsic_size(item, title_height, hosts))
                .fold((0.0_f64, 0.0_f64), |(w, h), (cw, ch)| (w + cw, h.max(ch)));
            let title_h = concat
                .title
                .as_deref()
                .map_or(0.0, |title| title_height(title, w));
            (w, h + title_h)
        }
        Component::VConcat(concat) => {
            let (w, h) = concat
                .items
                .iter()
                .enumerate()
                .map(|(i, item)| match plot_above_legend(concat, i, hosts) {
                    // A legend under its plot is as wide as that plot, so it adds
                    // no width of its own to the column.
                    Some(_) => (0.0, BELOW_LEGEND_HEIGHT),
                    None => intrinsic_size(item, title_height, hosts),
                })
                .fold((0.0_f64, 0.0_f64), |(w, h), (cw, ch)| (w.max(cw), h + ch));
            let title_h = concat
                .title
                .as_deref()
                .map_or(0.0, |title| title_height(title, w));
            (w, h + title_h)
        }
        Component::HSpace(space) => (
            resolve_space_value(&space.value, DEFAULT_BASE_FONT_SIZE),
            0.0,
        ),
        Component::VSpace(space) => (
            0.0,
            resolve_space_value(&space.value, DEFAULT_BASE_FONT_SIZE),
        ),
        Component::Legend(legend) => hosts.box_of(legend),
        Component::Input(input) => (input_widget_width(input), input_widget_height(input)),
        Component::Mark(_) => (DEFAULT_PLOT_WIDTH, DEFAULT_PLOT_HEIGHT),
        Component::Interactor(_) => (0.0, 0.0),
    }
}

/// Whether a constrained container gives this component a share of its residual
/// main-axis size, and stretches it on the cross axis. The match below is the
/// enumeration; nothing above it restates the arms.
fn component_flexes(component: &Component) -> bool {
    match component {
        // A plot that holds legends and no mark is as large as its legends.
        Component::Plot(plot) => !is_legend_host(plot),
        Component::HConcat(_) | Component::VConcat(_) | Component::Mark(_) => true,
        Component::HSpace(_)
        | Component::VSpace(_)
        | Component::Legend(_)
        | Component::Input(_)
        | Component::Interactor(_) => false,
    }
}

/// The main-axis size each item of a concat is offered, given `offer` on that
/// axis and each item's `(intrinsic, flexes)` measurement.
///
/// `None` for an item that does not flex, and for every item when the axis is
/// unconstrained. The flexing items' shares sum to the residual **exactly**:
/// the last of them absorbs the difference, so a row of tiles covers the box it
/// was given with no seam left by proportional rounding.
fn distribute(offer: Option<f64>, items: &[(f64, bool)]) -> Vec<Option<f64>> {
    let Some(offer) = offer else {
        return vec![None; items.len()];
    };
    let fixed: f64 = items
        .iter()
        .filter(|(_, flexes)| !flexes)
        .map(|(size, _)| *size)
        .sum();
    let weight: f64 = items
        .iter()
        .filter(|(_, flexes)| *flexes)
        .map(|(size, _)| *size)
        .sum();
    let residual = (offer - fixed).max(0.0);
    let last_flex = items.iter().rposition(|(_, flexes)| *flexes);

    let mut spent = 0.0_f64;
    items
        .iter()
        .enumerate()
        .map(|(i, (size, flexes))| {
            if !flexes {
                return None;
            }
            if Some(i) == last_flex {
                return Some((residual - spent).max(0.0));
            }
            let share = if weight > 0.0 {
                residual * size / weight
            } else {
                0.0
            };
            spent += share;
            Some(share)
        })
        .collect()
}

/// Numeric option value from an input's options bag, when positive and finite.
fn input_positive_number(input: &Input, key: &str) -> Option<f64> {
    match input.options.get(key) {
        Some(ValueOrParamRef::Value(SpecValue::Integer(n))) if *n > 0 => Some(*n as f64),
        Some(ValueOrParamRef::Value(SpecValue::Float(f))) if f.is_finite() && *f > 0.0 => Some(*f),
        _ => None,
    }
}

/// Per-kind input widget width. Sliders honour an explicit numeric `width:`;
/// tables honour `width:` (number or sum of per-column widths) and `maxWidth:`;
/// menus and searches keep [`DEFAULT_INPUT_WIDTH`].
fn input_widget_width(input: &Input) -> f64 {
    match input.kind {
        InputKind::Slider => input_positive_number(input, "width").unwrap_or(DEFAULT_INPUT_WIDTH),
        InputKind::Table => {
            let max_w = input_positive_number(input, "maxWidth");
            let base = if let Some(w) = input_positive_number(input, "width") {
                w
            } else if let Some(ValueOrParamRef::Value(SpecValue::Object(cols))) =
                input.options.get("width")
            {
                let width_for = |name: &str| match cols.get(name) {
                    Some(SpecValue::Integer(n)) if *n > 0 => Some(*n as f64),
                    Some(SpecValue::Float(f)) if f.is_finite() && *f > 0.0 => Some(*f),
                    _ => None,
                };
                if let Some(ValueOrParamRef::Value(SpecValue::Array(declared_cols))) =
                    input.options.get("columns")
                {
                    let names: Vec<&str> = declared_cols
                        .iter()
                        .filter_map(|v| match v {
                            SpecValue::String(s) => Some(s.as_str()),
                            _ => None,
                        })
                        .collect();
                    if !names.is_empty() {
                        let sum: f64 = names
                            .iter()
                            .map(|name| width_for(name).unwrap_or(DEFAULT_TABLE_COLUMN_WIDTH))
                            .sum();
                        sum.max(DEFAULT_INPUT_WIDTH)
                    } else {
                        DEFAULT_TABLE_WIDTH
                    }
                } else {
                    let sum: f64 = cols
                        .values()
                        .filter_map(|v| match v {
                            SpecValue::Integer(n) if *n > 0 => Some(*n as f64),
                            SpecValue::Float(f) if f.is_finite() && *f > 0.0 => Some(*f),
                            _ => None,
                        })
                        .sum();
                    sum.max(DEFAULT_TABLE_WIDTH)
                }
            } else {
                max_w.unwrap_or(DEFAULT_TABLE_WIDTH)
            };
            match max_w {
                Some(cap) => base.min(cap),
                None => base,
            }
        }
        InputKind::Menu | InputKind::Search => DEFAULT_INPUT_WIDTH,
    }
}

/// Per-style input widget height. Tables honour `height:` (defaulting to
/// [`DEFAULT_TABLE_HEIGHT`]). Menu and checkbox presentations keep the fixed
/// `DEFAULT_INPUT_WIDTH × DEFAULT_INPUT_HEIGHT` box; `style: radio` with a
/// LITERAL N-option list reserves one [`RADIO_ROW_HEIGHT`] row per option plus
/// [`RADIO_CHROME_PAD`]. A radio with DERIVED options (from/column — unknown N
/// at layout time; this is a pure spec fn with no engine in reach) is
/// layout-sized as a menu, and app assembly degrades its presentation to menu
/// with a runtime Log Warning so the widget never overflows the rect it was
/// given.
fn input_widget_height(input: &Input) -> f64 {
    if input.kind == InputKind::Table {
        return input_positive_number(input, "height").unwrap_or(DEFAULT_TABLE_HEIGHT);
    }
    // Per-style sizing is a menu-family (`input: menu`) concern only: on any
    // other kind a stray `style: radio` + literal `options:` (inert keys for
    // that kind — e.g. a slider) must not earn a radio-tall rect.
    if input.kind != InputKind::Menu {
        return DEFAULT_INPUT_HEIGHT;
    }
    let style_is_radio = matches!(
        input.options.get("style"),
        Some(ValueOrParamRef::Value(SpecValue::String(s))) if s == "radio"
    );
    if !style_is_radio {
        return DEFAULT_INPUT_HEIGHT;
    }
    match input.options.get("options") {
        Some(ValueOrParamRef::Value(SpecValue::Array(items))) if !items.is_empty() => {
            RADIO_ROW_HEIGHT * items.len() as f64 + RADIO_CHROME_PAD
        }
        _ => DEFAULT_INPUT_HEIGHT,
    }
}

/// The width and height a plot declares, the defaults where it declares none.
#[must_use]
pub fn declared_plot_size(plot: &PlotNode) -> (f64, f64) {
    (plot_width(plot), plot_height(plot))
}

/// Extract a plot's width from its attributes, falling back to the default.
fn plot_width(plot: &PlotNode) -> f64 {
    plot.attributes
        .get("width")
        .and_then(|v| match v {
            SpecValue::Integer(n) => Some(*n as f64),
            SpecValue::Float(f) => Some(*f),
            _ => None,
        })
        .unwrap_or(DEFAULT_PLOT_WIDTH)
}

/// Extract a plot's height from its attributes, falling back to the default.
fn plot_height(plot: &PlotNode) -> f64 {
    plot.attributes
        .get("height")
        .and_then(|v| match v {
            SpecValue::Integer(n) => Some(*n as f64),
            SpecValue::Float(f) => Some(*f),
            _ => None,
        })
        .unwrap_or(DEFAULT_PLOT_HEIGHT)
}

/// The value a plot's attribute `key` holds: what it wrote, or what the value
/// param it names holds *now*, so a plot redrawn after the param is written draws
/// from the value the param then holds. A selection and a param nobody declared
/// hold no value.
#[must_use]
pub fn literal_attribute<'a>(
    plot: &'a PlotNode,
    params: &'a IndexMap<String, ParamNode>,
    key: &str,
) -> Option<&'a SpecValue> {
    match plot.attributes.get(key)? {
        SpecValue::Param(param) => match params.get(&param.0) {
            Some(ParamNode::Value(value)) => Some(value),
            _ => None,
        },
        value => Some(value),
    }
}

fn layout_plot(
    plot: &PlotNode,
    x: f64,
    y: f64,
    avail: Avail,
    title_height: &dyn Fn(&str, f64) -> f64,
    hosts: &LegendHosts<'_>,
) -> LayoutNode {
    if let Some((w, h)) = legend_host_size(plot) {
        // The legends stand one under the other, each in its own box; an item
        // that is no legend takes no room.
        let mut top = y;
        let children = plot
            .items
            .iter()
            .map(|item| match item {
                Component::Legend(legend) => {
                    let (lw, lh) = page_legend_size(legend);
                    let rect = Rect::new(x, top, lw, lh);
                    top += lh;
                    LayoutNode::Legend { rect }
                }
                other => layout_component(
                    other,
                    x,
                    y,
                    Avail {
                        width: Some(0.0),
                        height: Some(0.0),
                    },
                    title_height,
                    hosts,
                ),
            })
            .collect();
        return LayoutNode::Plot {
            rect: Rect::new(x, y, w, h),
            children,
        };
    }
    let w = avail.width.unwrap_or_else(|| plot_width(plot));
    let h = avail.height.unwrap_or_else(|| plot_height(plot));
    // Plot items (marks, interactors, legends) are positioned within the plot
    // and share its footprint, so the resolved box is what they are offered —
    // a bare mark inside a 300x200 plot is 300x200.
    let inner = Avail {
        width: Some(w),
        height: Some(h),
    };
    let children: Vec<LayoutNode> = plot
        .items
        .iter()
        .map(|item| layout_component(item, x, y, inner, title_height, hosts))
        .collect();
    LayoutNode::Plot {
        rect: Rect::new(x, y, w, h),
        children,
    }
}

fn layout_hconcat(
    concat: &ConcatNode,
    x: f64,
    y: f64,
    avail: Avail,
    title_height: &dyn Fn(&str, f64) -> f64,
    hosts: &LegendHosts<'_>,
) -> LayoutNode {
    let measured: Vec<(f64, bool)> = concat
        .items
        .iter()
        .map(|item| {
            (
                intrinsic_size(item, title_height, hosts).0,
                component_flexes(item),
            )
        })
        .collect();
    let concat_w = avail
        .width
        .unwrap_or_else(|| measured.iter().map(|(w, _)| *w).sum());
    let title_h = concat
        .title
        .as_deref()
        .map_or(0.0, |title| title_height(title, concat_w));
    let child_y = y + title_h;
    let child_avail_height = avail.height.map(|h| (h - title_h).max(0.0));
    let shares = distribute(avail.width, &measured);

    let mut children = Vec::with_capacity(concat.items.len());
    let mut cursor_x = x;
    let mut max_height: f64 = 0.0;

    for (item, share) in concat.items.iter().zip(shares) {
        let child = layout_component(
            item,
            cursor_x,
            child_y,
            Avail {
                width: share,
                height: component_flexes(item)
                    .then_some(child_avail_height)
                    .flatten(),
            },
            title_height,
            hosts,
        );
        let r = child.rect();
        cursor_x += r.width;
        max_height = max_height.max(r.height);
        children.push(child);
    }

    LayoutNode::HConcat {
        rect: Rect::new(
            x,
            y,
            avail.width.unwrap_or(cursor_x - x),
            avail.height.unwrap_or(title_h + max_height),
        ),
        children,
    }
}

/// A positive, finite number a legend writes under `key`.
fn legend_positive_number(legend: &LegendNode, key: &str) -> Option<f64> {
    match legend.options.get(key)? {
        ValueOrParamRef::Value(SpecValue::Integer(n)) if *n > 0 => Some(*n as f64),
        ValueOrParamRef::Value(SpecValue::Float(f)) if f.is_finite() && *f > 0.0 => Some(*f),
        _ => None,
    }
}

/// The box a legend takes when it stands on the page by itself: its `width:`
/// by its `height:`, or [`PAGE_LEGEND_WIDTH`] by [`PAGE_LEGEND_HEIGHT`] for
/// the one it does not write.
#[must_use]
pub fn page_legend_size(legend: &LegendNode) -> (f64, f64) {
    (
        legend_positive_number(legend, "width").unwrap_or(PAGE_LEGEND_WIDTH),
        legend_positive_number(legend, "height").unwrap_or(PAGE_LEGEND_HEIGHT),
    )
}

/// Whether `plot` holds one legend or more and no mark: a plot written to
/// show a scale it sets the domain of. It draws no data area, so its own
/// `width:` and `height:` size nothing, and it is as large as its legends.
#[must_use]
pub fn is_legend_host(plot: &PlotNode) -> bool {
    let has = |wanted: fn(&Component) -> bool| plot.items.iter().any(wanted);
    has(|item| matches!(item, Component::Legend(_)))
        && !has(|item| matches!(item, Component::Mark(_)))
}

/// The size of a plot that holds legends and no mark ([`is_legend_host`]):
/// as wide as its widest legend and as tall as its legends stacked one under
/// the other. `None` for any other plot.
fn legend_host_size(plot: &PlotNode) -> Option<(f64, f64)> {
    is_legend_host(plot).then(|| {
        plot.items
            .iter()
            .filter_map(|item| match item {
                Component::Legend(legend) => Some(page_legend_size(legend)),
                _ => None,
            })
            .fold((0.0_f64, 0.0_f64), |(w, h), (lw, lh)| (w.max(lw), h + lh))
    })
}

/// The names that a legend's `for:` resolves to a plot that holds legends and
/// no mark ([`is_legend_host`]), wherever in the file the plot and the legend
/// stand. A name two plots answer to means the later of them, as it does for
/// [`page_legends_with`], which lists the legends this sizes.
pub(crate) struct LegendHosts<'a> {
    names: Vec<&'a str>,
}

impl<'a> LegendHosts<'a> {
    /// The hosts of `spec`.
    pub(crate) fn of(spec: &'a Spec) -> Self {
        let plots = collect_plot_nodes(spec);
        let name_of = |plot: &'a PlotNode| match plot.attributes.get("name") {
            Some(SpecValue::String(name)) => Some(name.as_str()),
            _ => None,
        };
        let names = plots
            .iter()
            .enumerate()
            .filter_map(|(i, (_, plot))| {
                let name = name_of(plot)?;
                let last = !plots[i + 1..]
                    .iter()
                    .any(|(_, later)| name_of(later) == Some(name));
                (last && is_legend_host(plot)).then_some(name)
            })
            .collect();
        Self { names }
    }

    /// Whether `legend` is `for:` a plot that holds legends and no mark. Such
    /// a plot has no band at its right or under it for the legend to be drawn
    /// in, so the legend is drawn where it stands.
    pub(crate) fn hosts(&self, legend: &LegendNode) -> bool {
        matches!(
            legend.options.get("for"),
            Some(ValueOrParamRef::Value(SpecValue::String(named)))
                if self.names.contains(&named.as_str())
        )
    }

    /// The box a legend that stands by itself in the layout takes:
    /// [`page_legend_size`] for one that is drawn where it stands, and
    /// [`DEFAULT_LEGEND_WIDTH`] by [`DEFAULT_LEGEND_HEIGHT`] for any other.
    fn box_of(&self, legend: &LegendNode) -> (f64, f64) {
        if self.hosts(legend) {
            page_legend_size(legend)
        } else {
            (DEFAULT_LEGEND_WIDTH, DEFAULT_LEGEND_HEIGHT)
        }
    }
}

/// The plot a colour legend sits under in a `vconcat`: the index of the nearest
/// earlier sibling plot whose `name:` the legend at `index` names by `for:`, or
/// `None` when the item at `index` is not such a legend.
///
/// The one place the arrangement is decided. A legend that names a plot it is
/// not beside in this `vconcat`, one that names none, one whose `for:` is a
/// `$param`, one that is not a colour legend, and one that comes before the plot
/// it names are all not under a plot, and keep the standalone legend's own rect.
/// So does one whose plot holds legends and no mark (`hosts`): that plot draws
/// no data area for a band to sit under, and the legend takes its own box.
fn plot_above_legend(concat: &ConcatNode, index: usize, hosts: &LegendHosts<'_>) -> Option<usize> {
    let Component::Legend(legend) = concat.items.get(index)? else {
        return None;
    };
    if legend.channel != LegendChannel::Color || hosts.hosts(legend) {
        return None;
    }
    let Some(ValueOrParamRef::Value(SpecValue::String(named))) = legend.options.get("for") else {
        return None;
    };
    concat.items[..index].iter().rposition(|item| {
        matches!(
            item,
            Component::Plot(plot)
                if matches!(plot.attributes.get("name"), Some(SpecValue::String(n)) if n == named)
        )
    })
}

fn layout_vconcat(
    concat: &ConcatNode,
    x: f64,
    y: f64,
    avail: Avail,
    title_height: &dyn Fn(&str, f64) -> f64,
    hosts: &LegendHosts<'_>,
) -> LayoutNode {
    let under: Vec<Option<usize>> = (0..concat.items.len())
        .map(|i| plot_above_legend(concat, i, hosts))
        .collect();
    let intrinsic: Vec<(f64, f64)> = concat
        .items
        .iter()
        .zip(&under)
        .map(|(item, under)| match under {
            Some(_) => (0.0, BELOW_LEGEND_HEIGHT),
            None => intrinsic_size(item, title_height, hosts),
        })
        .collect();
    let concat_w = avail
        .width
        .unwrap_or_else(|| intrinsic.iter().map(|(w, _)| *w).fold(0.0_f64, f64::max));
    let title_h = concat
        .title
        .as_deref()
        .map_or(0.0, |title| title_height(title, concat_w));
    let child_avail_height = avail.height.map(|h| (h - title_h).max(0.0));
    let measured: Vec<(f64, bool)> = concat
        .items
        .iter()
        .zip(&under)
        .zip(&intrinsic)
        .map(|((item, under), &(_, h))| (h, under.is_none() && component_flexes(item)))
        .collect();
    let shares = distribute(child_avail_height, &measured);

    let mut children: Vec<LayoutNode> = Vec::with_capacity(concat.items.len());
    let mut cursor_y = y + title_h;
    let mut max_width: f64 = 0.0;

    for ((item, share), under) in concat.items.iter().zip(shares).zip(under) {
        let child = match under {
            // The band under a plot: as wide as the plot above it, and
            // [`BELOW_LEGEND_HEIGHT`] high whatever the column is offered.
            Some(plot) => LayoutNode::Legend {
                rect: Rect::new(
                    x,
                    cursor_y,
                    children[plot].rect().width,
                    BELOW_LEGEND_HEIGHT,
                ),
            },
            None => layout_component(
                item,
                x,
                cursor_y,
                Avail {
                    width: component_flexes(item).then_some(avail.width).flatten(),
                    height: share,
                },
                title_height,
                hosts,
            ),
        };
        let r = child.rect();
        cursor_y += r.height;
        max_width = max_width.max(r.width);
        children.push(child);
    }

    LayoutNode::VConcat {
        rect: Rect::new(
            x,
            y,
            avail.width.unwrap_or(max_width),
            avail.height.unwrap_or(cursor_y - y),
        ),
        children,
    }
}

fn layout_hspace(space: &SpaceNode, x: f64, y: f64) -> LayoutNode {
    let w = resolve_space_value(&space.value, DEFAULT_BASE_FONT_SIZE);
    LayoutNode::HSpace {
        rect: Rect::new(x, y, w, 0.0),
    }
}

fn layout_vspace(space: &SpaceNode, x: f64, y: f64) -> LayoutNode {
    let h = resolve_space_value(&space.value, DEFAULT_BASE_FONT_SIZE);
    LayoutNode::VSpace {
        rect: Rect::new(x, y, 0.0, h),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::*;
    use crate::parse::{parse_spec, Format};

    /// A viewport that offers nothing on either axis: every assertion made
    /// under it is about the spec's own intrinsic size.
    const UNCONSTRAINED: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };

    /// A vconcat>hconcat>[plot, input:slider] spec used by the slider tests.
    pub(super) const SLIDER_SPEC: &str = r#"
data:
  t:
    - { x: 1, y: 2 }
vconcat:
  - hconcat:
      - plot:
          - { mark: dot, data: { from: t }, x: x, y: y }
        width: 300
        height: 200
      - input: slider
        as: $threshold
        min: 0
        max: 10
        step: 1
"#;

    // Rect struct
    #[test]
    fn rect_fields() {
        let r = Rect::new(10.0, 20.0, 300.0, 200.0);
        assert_eq!(r.x, 10.0);
        assert_eq!(r.y, 20.0);
        assert_eq!(r.width, 300.0);
        assert_eq!(r.height, 200.0);
    }

    #[test]
    fn rect_zero() {
        let r = Rect::zero();
        assert_eq!(r.x, 0.0);
        assert_eq!(r.y, 0.0);
        assert_eq!(r.width, 0.0);
        assert_eq!(r.height, 0.0);
    }

    // LayoutNode enum is exhaustive over Component variants
    #[test]
    fn layout_node_exhaustive_match() {
        fn discriminator(n: &LayoutNode) -> &'static str {
            match n {
                LayoutNode::Plot { .. } => "plot",
                LayoutNode::HConcat { .. } => "hconcat",
                LayoutNode::VConcat { .. } => "vconcat",
                LayoutNode::HSpace { .. } => "hspace",
                LayoutNode::VSpace { .. } => "vspace",
                LayoutNode::Legend { .. } => "legend",
                LayoutNode::Input { .. } => "input",
                LayoutNode::Mark { .. } => "mark",
                LayoutNode::Interactor { .. } => "interactor",
            }
        }
        let node = LayoutNode::Plot {
            rect: Rect::zero(),
            children: vec![],
        };
        assert_eq!(discriminator(&node), "plot");
    }

    #[test]
    fn layout_node_rect_accessor() {
        let node = LayoutNode::Legend {
            rect: Rect::new(5.0, 10.0, 120.0, 24.0),
        };
        assert_eq!(node.rect().x, 5.0);
        assert_eq!(node.rect().width, 120.0);
    }

    // compute_layout basic
    #[test]
    fn single_plot() {
        let spec = Spec {
            root: Some(Component::Plot(PlotNode {
                items: vec![],
                attributes: IndexMap::new(),
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED);
        let node = tree.expect("should have layout");
        match &node {
            LayoutNode::Plot { rect, .. } => {
                assert_eq!(rect.x, 0.0);
                assert_eq!(rect.y, 0.0);
                assert_eq!(rect.width, DEFAULT_PLOT_WIDTH);
                assert_eq!(rect.height, DEFAULT_PLOT_HEIGHT);
            }
            _ => panic!("expected Plot node"),
        }
    }

    #[test]
    fn no_root() {
        let spec = Spec::default();
        let viewport = Rect::new(0.0, 0.0, 800.0, 600.0);
        let tree = compute_layout(&spec, viewport);
        assert!(tree.is_none());
    }

    // hconcat stacks left-to-right
    #[test]
    fn hconcat_two_plots() {
        let spec = Spec {
            root: Some(Component::HConcat(ConcatNode {
                items: vec![
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                ],
                title: None,
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED).unwrap();
        if let LayoutNode::HConcat { children, rect, .. } = &tree {
            assert_eq!(children.len(), 2);
            assert_eq!(children[0].rect().x, 0.0);
            assert_eq!(children[1].rect().x, DEFAULT_PLOT_WIDTH);
            assert_eq!(rect.width, DEFAULT_PLOT_WIDTH * 2.0);
        } else {
            panic!("expected HConcat");
        }
    }

    // vconcat stacks top-to-bottom
    #[test]
    fn vconcat_two_plots() {
        let spec = Spec {
            root: Some(Component::VConcat(ConcatNode {
                items: vec![
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                ],
                title: None,
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED).unwrap();
        if let LayoutNode::VConcat { children, rect, .. } = &tree {
            assert_eq!(children.len(), 2);
            assert_eq!(children[0].rect().y, 0.0);
            assert_eq!(children[1].rect().y, DEFAULT_PLOT_HEIGHT);
            assert_eq!(rect.height, DEFAULT_PLOT_HEIGHT * 2.0);
        } else {
            panic!("expected VConcat");
        }
    }

    // hspace and vspace gaps
    #[test]
    fn hspace_gap() {
        let spec = Spec {
            root: Some(Component::HConcat(ConcatNode {
                items: vec![
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                    Component::HSpace(SpaceNode {
                        value: SpecValue::Integer(35),
                    }),
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                ],
                title: None,
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED).unwrap();
        if let LayoutNode::HConcat { children, .. } = &tree {
            assert_eq!(children.len(), 3);
            let plot1_x = children[0].rect().x;
            assert_eq!(plot1_x, 0.0);
            let space_x = children[1].rect().x;
            assert_eq!(space_x, DEFAULT_PLOT_WIDTH);
            assert_eq!(children[1].rect().width, 35.0);
            let plot2_x = children[2].rect().x;
            assert_eq!(plot2_x, DEFAULT_PLOT_WIDTH + 35.0);
        } else {
            panic!("expected HConcat");
        }
    }

    #[test]
    fn vspace_gap() {
        let spec = Spec {
            root: Some(Component::VConcat(ConcatNode {
                items: vec![
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                    Component::VSpace(SpaceNode {
                        value: SpecValue::String("1em".to_string()),
                    }),
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                ],
                title: None,
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED).unwrap();
        if let LayoutNode::VConcat { children, .. } = &tree {
            assert_eq!(children.len(), 3);
            assert_eq!(children[0].rect().y, 0.0);
            assert_eq!(children[1].rect().y, DEFAULT_PLOT_HEIGHT);
            assert_eq!(children[1].rect().height, 16.0); // 1em = 16px
            assert_eq!(children[2].rect().y, DEFAULT_PLOT_HEIGHT + 16.0);
        } else {
            panic!("expected VConcat");
        }
    }

    // resolve_space_value
    #[test]
    fn numeric_pixels() {
        assert_eq!(resolve_space_value(&SpecValue::Integer(35), 16.0), 35.0);
        assert_eq!(resolve_space_value(&SpecValue::Float(2.5), 16.0), 2.5);
    }

    #[test]
    fn em_units() {
        assert_eq!(
            resolve_space_value(&SpecValue::String("1em".to_string()), 16.0),
            16.0
        );
        assert_eq!(
            resolve_space_value(&SpecValue::String("2.5em".to_string()), 16.0),
            40.0
        );
    }

    #[test]
    fn invalid_returns_zero() {
        assert_eq!(
            resolve_space_value(&SpecValue::String("bogus".to_string()), 16.0),
            0.0
        );
        assert_eq!(resolve_space_value(&SpecValue::Null, 16.0), 0.0);
    }

    // nested composition (grid)
    #[test]
    fn nested_grid() {
        // hconcat [ vconcat [A, B], vconcat [C, D] ]
        // A is at (0,0), B at (0, 400)
        // C is at (640, 0), D at (640, 400)
        let make_plot = || {
            Component::Plot(PlotNode {
                items: vec![],
                attributes: IndexMap::new(),
            })
        };
        let spec = Spec {
            root: Some(Component::HConcat(ConcatNode {
                items: vec![
                    Component::VConcat(ConcatNode {
                        items: vec![make_plot(), make_plot()],
                        title: None,
                    }),
                    Component::VConcat(ConcatNode {
                        items: vec![make_plot(), make_plot()],
                        title: None,
                    }),
                ],
                title: None,
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED).unwrap();
        if let LayoutNode::HConcat { children, .. } = &tree {
            // First column (vconcat)
            if let LayoutNode::VConcat {
                children: col1,
                rect: col1_rect,
                ..
            } = &children[0]
            {
                assert_eq!(col1[0].rect().x, 0.0);
                assert_eq!(col1[0].rect().y, 0.0);
                assert_eq!(col1[1].rect().y, DEFAULT_PLOT_HEIGHT);
                assert_eq!(col1_rect.width, DEFAULT_PLOT_WIDTH);
            } else {
                panic!("expected VConcat for first column");
            }
            // Second column (vconcat) — C.x equals first column width
            if let LayoutNode::VConcat { children: col2, .. } = &children[1] {
                assert_eq!(col2[0].rect().x, DEFAULT_PLOT_WIDTH);
                assert_eq!(col2[0].rect().y, 0.0);
                assert_eq!(col2[1].rect().x, DEFAULT_PLOT_WIDTH);
                assert_eq!(col2[1].rect().y, DEFAULT_PLOT_HEIGHT);
            } else {
                panic!("expected VConcat for second column");
            }
        } else {
            panic!("expected HConcat");
        }
    }

    // mixed component types
    #[test]
    fn mixed_types() {
        use crate::vocab::{ImplStatus, InputKind, LegendChannel};
        let spec = Spec {
            root: Some(Component::HConcat(ConcatNode {
                items: vec![
                    Component::Plot(PlotNode {
                        items: vec![],
                        attributes: IndexMap::new(),
                    }),
                    Component::Input(Input {
                        kind: InputKind::Menu,
                        status: ImplStatus::Implemented,
                        as_param: None,
                        from_source: None,
                        filter_by: None,
                        options: IndexMap::new(),
                    }),
                    Component::Legend(LegendNode {
                        channel: LegendChannel::Color,
                        status: ImplStatus::Implemented,
                        options: IndexMap::new(),
                    }),
                ],
                title: None,
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED).unwrap();
        if let LayoutNode::HConcat { children, .. } = &tree {
            assert_eq!(children.len(), 3);
            // Plot at x=0
            assert_eq!(children[0].rect().x, 0.0);
            assert!(children[0].rect().width > 0.0);
            // Input at x=plot_width
            assert_eq!(children[1].rect().x, DEFAULT_PLOT_WIDTH);
            assert!(children[1].rect().width > 0.0);
            // Legend at x=plot_width+input_width
            assert_eq!(
                children[2].rect().x,
                DEFAULT_PLOT_WIDTH + DEFAULT_INPUT_WIDTH
            );
            assert!(children[2].rect().width > 0.0);
        } else {
            panic!("expected HConcat");
        }
    }

    // plot attributes override defaults
    #[test]
    fn plot_declared_size() {
        let mut attrs = IndexMap::new();
        attrs.insert("height".to_string(), SpecValue::Integer(200));
        attrs.insert("width".to_string(), SpecValue::Integer(500));
        let spec = Spec {
            root: Some(Component::Plot(PlotNode {
                items: vec![],
                attributes: attrs,
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED).unwrap();
        assert_eq!(tree.rect().width, 500.0);
        assert_eq!(tree.rect().height, 200.0);
    }

    #[test]
    fn plot_partial_override() {
        let mut attrs = IndexMap::new();
        attrs.insert("height".to_string(), SpecValue::Integer(200));
        // No width declared — should use default
        let spec = Spec {
            root: Some(Component::Plot(PlotNode {
                items: vec![],
                attributes: attrs,
            })),
            ..Default::default()
        };
        let tree = compute_layout(&spec, UNCONSTRAINED).unwrap();
        assert_eq!(tree.rect().width, DEFAULT_PLOT_WIDTH);
        assert_eq!(tree.rect().height, 200.0);
    }

    // --- constrained layout: the rect the caller hands in wins ---

    fn bare_plot() -> Component {
        Component::Plot(PlotNode {
            items: vec![],
            attributes: IndexMap::new(),
        })
    }

    fn sized_plot(width: i64, height: i64) -> Component {
        let mut attrs = IndexMap::new();
        attrs.insert("width".to_string(), SpecValue::Integer(width));
        attrs.insert("height".to_string(), SpecValue::Integer(height));
        Component::Plot(PlotNode {
            items: vec![],
            attributes: attrs,
        })
    }

    fn spec_of(root: Component) -> Spec {
        Spec {
            root: Some(root),
            ..Default::default()
        }
    }

    #[test]
    fn a_constrained_plot_takes_the_offered_box_over_its_declared_size() {
        let spec = spec_of(sized_plot(500, 200));

        let smaller = compute_layout(&spec, Rect::new(0.0, 0.0, 320.0, 180.0)).unwrap();
        assert_eq!(*smaller.rect(), Rect::new(0.0, 0.0, 320.0, 180.0));

        let larger = compute_layout(&spec, Rect::new(0.0, 0.0, 900.0, 700.0)).unwrap();
        assert_eq!(*larger.rect(), Rect::new(0.0, 0.0, 900.0, 700.0));
    }

    #[test]
    fn a_plot_with_no_declared_size_takes_the_offered_box() {
        let spec = spec_of(bare_plot());
        let tree = compute_layout(&spec, Rect::new(0.0, 0.0, 320.0, 180.0)).unwrap();
        assert_eq!(*tree.rect(), Rect::new(0.0, 0.0, 320.0, 180.0));
    }

    #[test]
    fn each_axis_is_constrained_on_its_own() {
        let spec = spec_of(sized_plot(500, 200));

        let width_only = compute_layout(&spec, Rect::new(0.0, 0.0, 900.0, 0.0)).unwrap();
        assert_eq!(width_only.rect().width, 900.0);
        assert_eq!(width_only.rect().height, 200.0);

        let height_only = compute_layout(&spec, Rect::new(0.0, 0.0, 0.0, 700.0)).unwrap();
        assert_eq!(height_only.rect().width, 500.0);
        assert_eq!(height_only.rect().height, 700.0);
    }

    #[test]
    fn a_constrained_hconcat_splits_by_intrinsic_weight() {
        let spec = spec_of(Component::HConcat(ConcatNode {
            items: vec![sized_plot(300, 200), sized_plot(600, 200)],
            title: None,
        }));

        // 1:2 at the declared sizes, so 900 splits 300/600 and 450 splits
        // 150/300.
        for (offer, left, right) in [(900.0, 300.0, 600.0), (450.0, 150.0, 300.0)] {
            let tree = compute_layout(&spec, Rect::new(0.0, 0.0, offer, 400.0)).unwrap();
            let LayoutNode::HConcat { children, rect } = &tree else {
                panic!("expected HConcat");
            };
            assert_eq!(rect.width, offer);
            assert_eq!(children[0].rect().width, left);
            assert_eq!(children[1].rect().width, right);
            // Tiled with no seam: the second starts where the first ends, and
            // the pair covers the offer exactly.
            assert_eq!(children[1].rect().x, children[0].rect().width);
            assert_eq!(
                children[1].rect().x + children[1].rect().width,
                offer,
                "children tile the offered width exactly"
            );
            // Stretched on the cross axis rather than left at 200.
            assert_eq!(children[0].rect().height, 400.0);
            assert_eq!(children[1].rect().height, 400.0);
        }
    }

    #[test]
    fn a_spacer_keeps_its_gap_out_of_the_residual() {
        let spec = spec_of(Component::HConcat(ConcatNode {
            items: vec![
                bare_plot(),
                Component::HSpace(SpaceNode {
                    value: SpecValue::Integer(64),
                }),
                bare_plot(),
            ],
            title: None,
        }));

        // 1064 - 64 = 1000, halved; and 264 - 64 = 200, halved.
        for (offer, plot_w) in [(1064.0, 500.0), (264.0, 100.0)] {
            let tree = compute_layout(&spec, Rect::new(0.0, 0.0, offer, 400.0)).unwrap();
            let LayoutNode::HConcat { children, .. } = &tree else {
                panic!("expected HConcat");
            };
            assert_eq!(children[0].rect().width, plot_w);
            assert_eq!(children[1].rect().width, 64.0, "the gap is not shared out");
            assert_eq!(children[2].rect().width, plot_w);
            assert_eq!(children[2].rect().x + children[2].rect().width, offer);
        }
    }

    #[test]
    fn an_offer_smaller_than_the_fixed_children_clamps_at_zero() {
        let spec = spec_of(Component::HConcat(ConcatNode {
            items: vec![
                bare_plot(),
                Component::HSpace(SpaceNode {
                    value: SpecValue::Integer(64),
                }),
                bare_plot(),
            ],
            title: None,
        }));
        let tree = compute_layout(&spec, Rect::new(0.0, 0.0, 40.0, 400.0)).unwrap();
        let LayoutNode::HConcat { children, .. } = &tree else {
            panic!("expected HConcat");
        };
        assert_eq!(children[0].rect().width, 0.0);
        assert_eq!(children[2].rect().width, 0.0);
    }

    #[test]
    fn a_constrained_vconcat_reserves_its_inputs_height() {
        let parsed = parse_spec(SLIDER_SPEC, Format::Yaml).expect("parse");
        // vconcat > hconcat > [plot 300x200, slider 200x32].
        let tree = compute_layout(&parsed.spec, Rect::new(0.0, 0.0, 800.0, 500.0)).unwrap();
        let LayoutNode::VConcat { children, .. } = &tree else {
            panic!("expected VConcat");
        };
        let LayoutNode::HConcat { children: row, .. } = &children[0] else {
            panic!("expected HConcat");
        };
        assert_eq!(row[1].rect().width, DEFAULT_INPUT_WIDTH);
        assert_eq!(row[1].rect().height, DEFAULT_INPUT_HEIGHT);
        assert_eq!(row[0].rect().width, 800.0 - DEFAULT_INPUT_WIDTH);
        assert_eq!(row[0].rect().height, 500.0);

        // The joined view the menu resolver and the rail read is placed to
        // match.
        let inputs = placed_inputs(&parsed.spec, Rect::new(0.0, 0.0, 800.0, 500.0));
        assert_eq!(inputs.len(), 1);
        assert_eq!(
            inputs[0].rect,
            Rect::new(800.0 - DEFAULT_INPUT_WIDTH, 0.0, 200.0, 32.0)
        );
    }

    #[test]
    fn a_plots_items_are_offered_the_plots_box() {
        let spec = spec_of(Component::Plot(PlotNode {
            items: vec![Component::Mark(Mark {
                kind: crate::vocab::MarkKind::Dot,
                status: crate::vocab::ImplStatus::Implemented,
                data: None,
                options: IndexMap::new(),
            })],
            attributes: IndexMap::new(),
        }));
        let tree = compute_layout(&spec, Rect::new(0.0, 0.0, 320.0, 180.0)).unwrap();
        let LayoutNode::Plot { children, rect } = &tree else {
            panic!("expected Plot");
        };
        assert_eq!(*rect, Rect::new(0.0, 0.0, 320.0, 180.0));
        assert_eq!(*children[0].rect(), Rect::new(0.0, 0.0, 320.0, 180.0));
    }

    #[test]
    fn a_constrained_grid_tiles_the_offered_box() {
        let spec = spec_of(Component::HConcat(ConcatNode {
            items: vec![
                Component::VConcat(ConcatNode {
                    items: vec![bare_plot(), bare_plot()],
                    title: None,
                }),
                Component::VConcat(ConcatNode {
                    items: vec![bare_plot(), bare_plot()],
                    title: None,
                }),
            ],
            title: None,
        }));
        let plots = placed_plots(&spec, Rect::new(0.0, 0.0, 1000.0, 600.0));
        let rects: Vec<Rect> = plots.iter().map(|p| p.rect).collect();
        assert_eq!(
            rects,
            vec![
                Rect::new(0.0, 0.0, 500.0, 300.0),
                Rect::new(0.0, 300.0, 500.0, 300.0),
                Rect::new(500.0, 0.0, 500.0, 300.0),
                Rect::new(500.0, 300.0, 500.0, 300.0),
            ]
        );
    }

    #[test]
    fn the_origin_still_offsets_a_constrained_root() {
        let spec = spec_of(sized_plot(500, 200));
        let tree = compute_layout(&spec, Rect::new(12.0, 34.0, 320.0, 180.0)).unwrap();
        assert_eq!(*tree.rect(), Rect::new(12.0, 34.0, 320.0, 180.0));
    }

    // REVISED: `as:` on a legend is a selection
    // PRODUCER binding (clicking a swatch WRITES the selection), so the
    // corpus legends with `as: $toggle` / `as: $interval` must NOT appear in
    // the subscriber graph. The original assertion pinned the backwards wiring
    // (legend-as-subscriber); the fixed analysis arm skips the `as:` key and
    // surfaces the binding via `legend_bindings` instead.
    #[test]
    fn legend_subscriber_graph() {
        use std::path::PathBuf;
        let legends_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("vendor")
            .join("mosaic-specs")
            .join("yaml")
            .join("legends.yaml");
        let source = std::fs::read_to_string(&legends_path).expect("read legends.yaml");
        let out = parse_spec(&source, Format::Yaml).expect("parse legends.yaml");

        let graph = crate::analysis::build_subscriber_graph(&out.spec);

        // The params stay in the graph (declared params are seeded), but no
        // legend subscribes to the selection it produces.
        for param in ["toggle", "interval"] {
            let subs = graph.get(param).expect("declared param in graph");
            assert!(
                subs.iter().all(|cp| !cp.0.contains("legend")),
                "`as: ${param}` is a producer binding — no legend subscriber, got: {subs:?}"
            );
        }
    }

    // vendored corpus specs with composition
    #[test]
    fn corpus_layout() {
        use std::path::PathBuf;
        let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("vendor")
            .join("mosaic-specs")
            .join("yaml");
        let viewport = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let mut tested = 0;
        for entry in std::fs::read_dir(&corpus).expect("corpus dir").flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read");
            let out = parse_spec(&source, Format::Yaml)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));

            // Only test specs that have composition (hconcat/vconcat).
            let has_composition = source.contains("hconcat") || source.contains("vconcat");
            if !has_composition {
                continue;
            }

            // Should not panic.
            let tree = compute_layout(&out.spec, viewport);
            if out.spec.root.is_some() {
                assert!(
                    tree.is_some(),
                    "{}: spec has root but layout returned None",
                    path.display()
                );
            }
            tested += 1;
        }
        assert!(tested > 0, "no composition specs found in corpus");
    }

    pub(super) fn plot_with(attrs: &[(&str, SpecValue)]) -> PlotNode {
        let mut attributes = IndexMap::new();
        for (k, v) in attrs {
            attributes.insert((*k).to_string(), v.clone());
        }
        PlotNode {
            items: vec![],
            attributes,
        }
    }

    // -----------------------------------------------------------------------
    // per-style input widget sizing at the Input arm.
    // -----------------------------------------------------------------------

    /// Parse a single composition-level input spec and return its layout rect.
    fn input_rect(yaml: &str) -> Rect {
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let inputs = placed_inputs(&parsed.spec, Rect::new(0.0, 0.0, 0.0, 0.0));
        assert_eq!(inputs.len(), 1, "one composition-level input");
        inputs[0].rect
    }

    /// `style: radio` with a literal N-option list reserves
    /// `RADIO_ROW_HEIGHT · N + RADIO_CHROME_PAD` — pinned against the SHARED
    /// constants (the SLIDER_* sync convention), not a recomputed value.
    #[test]
    fn radio_literal_height_formula() {
        let rect = input_rect(
            r#"
vconcat:
  - input: menu
    style: radio
    as: $shape
    options: [circle, square, triangle]
"#,
        );
        assert_eq!(rect.width, DEFAULT_INPUT_WIDTH);
        assert_eq!(
            rect.height,
            RADIO_ROW_HEIGHT * 3.0 + RADIO_CHROME_PAD,
            "three literal options → three 22px rows + the shared chrome pad"
        );
    }

    /// a radio with DERIVED options (from/column — unknown N at
    /// layout time) is layout-sized as a menu; assembly degrades the
    /// presentation to match.
    #[test]
    fn radio_derived_options_menu_sized() {
        let rect = input_rect(
            r#"
data:
  t: [{ region: east }]
vconcat:
  - input: menu
    style: radio
    as: $region
    from: t
    column: region
"#,
        );
        assert_eq!(
            rect,
            Rect::new(0.0, 0.0, DEFAULT_INPUT_WIDTH, DEFAULT_INPUT_HEIGHT),
            "derived radio keeps the menu box — the degrade rule keeps geometry honest"
        );
    }

    /// menu and checkbox presentations keep the fixed 200×32 box.
    #[test]
    fn menu_and_checkbox_unchanged_200x32() {
        let menu = input_rect(
            r#"
vconcat:
  - input: menu
    as: $region
    options: [east, west]
"#,
        );
        assert_eq!(menu, Rect::new(0.0, 0.0, 200.0, 32.0));

        let checkbox = input_rect(
            r#"
vconcat:
  - input: menu
    style: checkbox
    as: $flag
"#,
        );
        assert_eq!(checkbox, Rect::new(0.0, 0.0, 200.0, 32.0));
    }

    /// sizing gates on `InputKind::Menu` — an `input: slider`
    /// carrying a stray `style: radio` + literal `options:` (both inert keys
    /// on a slider) keeps the fixed 200×32 box, never a radio-tall rect.
    #[test]
    fn non_menu_kind_ignores_style_keys() {
        let slider = input_rect(
            r#"
vconcat:
  - input: slider
    style: radio
    as: $threshold
    options: [a, b, c]
"#,
        );
        assert_eq!(
            slider,
            Rect::new(0.0, 0.0, DEFAULT_INPUT_WIDTH, DEFAULT_INPUT_HEIGHT),
            "non-menu kinds ignore the menu-family style keys"
        );
    }

    /// **A spec that declares no `plotDefaults` resolves the same plot
    /// attributes and the same `FixedDomains` as before this change.** One
    /// line per plot, across the vendored and curated specs whose
    /// `plotDefaults` bag is empty, captured against the tree at
    /// `origin/main` = `cd7a4c6` — before `Walker::walk_plot` touched a
    /// plot's attributes. The merge in `walk_plot` iterates
    /// `self.plot_defaults`, so an empty bag leaves a plot's own attributes
    /// untouched; this pins that down as an exact,
    /// reviewable value rather than an assumption. A bug that let a default
    /// leak onto the wrong plot, or that mutated attributes even off an
    /// empty bag, would redden this — an omitted spec here is a gap in the
    /// baseline, not a passing case, so a corpus-membership change (a vendor
    /// bump, a new curated fixture) that silently drops a line would also
    /// redden it.
    #[test]
    fn a_spec_with_no_plot_defaults_resolves_the_same_plot_attributes_and_fixed_domains_as_before()
    {
        const BASELINE: &str = r#"aeromagnetic-survey.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: true } {"colorScale": String("diverging"), "colorDomain": String("Fixed")}
airline-travelers.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"yGrid": Bool(true), "yLabel": String("↑ Travelers per day"), "yTickFormat": String("s")}
area-sine.yaml::root/vconcat[0] FixedDomains { x: false, y: true, fx: false, fy: false, colour: true } {"yDomain": String("Fixed"), "colorDomain": String("Fixed"), "xLabel": Null, "width": Integer(680), "height": Integer(180)}
area-sine.yaml::root/vconcat[2] FixedDomains { x: false, y: true, fx: false, fy: false, colour: true } {"yDomain": String("Fixed"), "colorDomain": String("Fixed"), "xLabel": Null, "width": Integer(680), "height": Integer(180)}
area-sine.yaml::root/vconcat[4] FixedDomains { x: false, y: true, fx: false, fy: false, colour: false } {"yDomain": String("Fixed"), "width": Integer(680), "height": Integer(90)}
athlete-birth-waffle.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xLabel": Null, "xTickSize": Integer(0), "xTickFormat": String("d")}
athlete-height.yaml::root/hconcat[0]/vconcat[1] FixedDomains { x: false, y: true, fx: false, fy: false, colour: false } {"name": String("heights"), "xDomain": Array([Float(1.5), Float(2.1)]), "yDomain": String("Fixed"), "yGrid": Bool(true), "yLabel": Null, "marginTop": Integer(5), "marginLeft": Integer(105), "marginRight": Integer(30), "height": Integer(420)}
athletes.yaml::root/hconcat[0]/vconcat[2] FixedDomains { x: true, y: true, fx: false, fy: false, colour: true } {"xyDomain": String("Fixed"), "colorDomain": String("Fixed"), "margins": Object({"left": Integer(35), "top": Integer(20), "right": Integer(1)}), "width": Integer(570), "height": Integer(350)}
axes.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xDomain": Array([Integer(0), Integer(100)]), "yDomain": Array([Integer(0), Integer(100)]), "xInsetLeft": Integer(36), "marginLeft": Integer(0), "marginRight": Integer(35), "width": Integer(680)}
bias.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(680), "height": Integer(200)}
contours.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xAxis": String("bottom"), "xLabelAnchor": String("center"), "yAxis": String("right"), "yLabelAnchor": String("center"), "margins": Object({"top": Integer(5), "bottom": Integer(30), "left": Integer(5), "right": Integer(50)}), "width": Integer(700), "height": Integer(480)}
crossfilter.yaml::root/vconcat[0] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Arrival Delay (min)"), "xLabelAnchor": String("center"), "yTickFormat": String("s"), "height": Integer(200)}
crossfilter.yaml::root/vconcat[1] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Departure Time (hour)"), "xLabelAnchor": String("center"), "yTickFormat": String("s"), "height": Integer(200)}
cumulative-precipitation.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xScale": String("band"), "xTickFormat": String("%b"), "xLabel": Null, "yLabel": String("Monthly precipitation (mm)"), "yGrid": Bool(true), "width": Integer(680), "height": Integer(200)}
cumulative-precipitation.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xTickFormat": String("%b"), "xLabel": Null, "yLabel": String("Cumulative precipitation (mm)"), "yGrid": Bool(true), "yZero": Bool(true), "width": Integer(680), "height": Integer(240)}
density-groups.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"marginLeft": Integer(50), "height": Integer(200)}
density1d.yaml::root/vconcat[1] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"yAxis": Null, "xDomain": String("Fixed"), "width": Integer(600), "marginLeft": Integer(10), "height": Integer(200)}
density1d.yaml::root/vconcat[2] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"yAxis": Null, "xScale": String("log"), "xDomain": String("Fixed"), "width": Integer(600), "marginLeft": Integer(10), "height": Integer(200)}
density2d.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"rRange": Array([Integer(0), Integer(16)]), "xAxis": String("bottom"), "xLabelAnchor": String("center"), "yAxis": String("right"), "yLabelAnchor": String("center"), "margins": Object({"top": Integer(5), "bottom": Integer(30), "left": Integer(5), "right": Integer(50)}), "width": Integer(700), "height": Integer(480)}
driving-shifts.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"inset": Integer(10), "grid": Bool(true), "xLabel": String("Miles driven (per person-year)"), "yLabel": String("Cost of gasoline ($ per gallon)")}
earthquakes-feed.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"margin": Integer(2), "projectionType": String("equirectangular")}
earthquakes-globe.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"margin": Integer(10), "style": String("overflow: visible;"), "projectionType": String("orthographic"), "projectionRotate": Param(ParamRef("rotate"))}
facet-interval.yaml::root/hconcat[0] FixedDomains { x: true, y: true, fx: true, fy: true, colour: false } {"name": String("plot"), "grid": Bool(true), "marginRight": Integer(60), "xDomain": String("Fixed"), "yDomain": String("Fixed"), "fxDomain": String("Fixed"), "fyDomain": String("Fixed"), "fxLabel": Null, "fyLabel": Null}
flights-10m.yaml::root/vconcat[0] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Arrival Delay (min)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
flights-10m.yaml::root/vconcat[1] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Departure Time (hour)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
flights-10m.yaml::root/vconcat[2] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Flight Distance (miles)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
flights-200k.yaml::root/vconcat[0] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Arrival Delay (min)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
flights-200k.yaml::root/vconcat[1] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Departure Time (hour)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
flights-200k.yaml::root/vconcat[2] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Flight Distance (miles)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
flights-density.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"colorScale": String("symlog"), "colorScheme": String("ylgnbu"), "xAxis": String("top"), "xLabelAnchor": String("center"), "xZero": Bool(true), "yAxis": String("right"), "yLabelAnchor": String("center"), "marginTop": Integer(30), "marginLeft": Integer(5), "marginRight": Integer(40), "width": Integer(700), "height": Integer(500)}
flights-hexbin.yaml::root/vconcat[1]/hconcat[0] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"margins": Object({"left": Integer(5), "right": Integer(5), "top": Integer(30), "bottom": Integer(0)}), "xDomain": String("Fixed"), "xAxis": String("top"), "yAxis": Null, "xLabelAnchor": String("center"), "width": Integer(605), "height": Integer(70)}
flights-hexbin.yaml::root/vconcat[2]/hconcat[0] FixedDomains { x: true, y: true, fx: false, fy: false, colour: false } {"name": String("hexbins"), "colorScheme": String("ylgnbu"), "colorScale": Param(ParamRef("scale")), "margins": Object({"left": Integer(5), "right": Integer(0), "top": Integer(0), "bottom": Integer(5)}), "xAxis": Null, "yAxis": Null, "xyDomain": String("Fixed"), "width": Integer(600), "height": Integer(455)}
flights-hexbin.yaml::root/vconcat[2]/hconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"margins": Object({"left": Integer(0), "right": Integer(50), "top": Integer(4), "bottom": Integer(5)}), "yDomain": Array([Integer(-60), Integer(180)]), "xAxis": Null, "yAxis": String("right"), "yLabelAnchor": String("center"), "width": Integer(80), "height": Integer(455)}
gaia.yaml::root/hconcat[0]/vconcat[0] FixedDomains { x: true, y: true, fx: false, fy: false, colour: false } {"xyDomain": String("Fixed"), "colorScale": Param(ParamRef("scaleType")), "colorScheme": String("viridis"), "width": Integer(440), "height": Integer(250), "marginLeft": Integer(25), "marginTop": Integer(20), "marginRight": Integer(1)}
gaia.yaml::root/hconcat[0]/vconcat[1]/hconcat[0] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "yScale": Param(ParamRef("scaleType")), "yGrid": Bool(true), "width": Integer(220), "height": Integer(120), "marginLeft": Integer(65)}
gaia.yaml::root/hconcat[0]/vconcat[1]/hconcat[1] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "yScale": Param(ParamRef("scaleType")), "yGrid": Bool(true), "width": Integer(220), "height": Integer(120), "marginLeft": Integer(65)}
gaia.yaml::root/hconcat[2] FixedDomains { x: true, y: true, fx: false, fy: false, colour: false } {"xyDomain": String("Fixed"), "colorScale": Param(ParamRef("scaleType")), "colorScheme": String("viridis"), "yReverse": Bool(true), "width": Integer(230), "height": Integer(370), "marginLeft": Integer(25), "marginTop": Integer(20), "marginRight": Integer(1)}
line-density.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"colorScheme": Param(ParamRef("schemeColor")), "colorScale": Param(ParamRef("scaleColor")), "yLabel": String("Close (Normalized) ↑"), "yNice": Bool(true), "margins": Object({"left": Integer(30), "top": Integer(20), "right": Integer(0)}), "width": Integer(680), "height": Integer(240)}
line-density.yaml::root/vconcat[3] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"colorScheme": Param(ParamRef("schemeColor")), "colorScale": Param(ParamRef("scaleColor")), "yLabel": String("Close (Unnormalized) ↑"), "yNice": Bool(true), "margins": Object({"left": Integer(30), "top": Integer(20), "right": Integer(0)}), "width": Integer(680), "height": Integer(240)}
line-multi-series.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"marginLeft": Integer(24), "xLabel": Null, "xTicks": Integer(10), "yLabel": String("Unemployment (%)"), "yGrid": Bool(true), "style": String("overflow: visible;"), "width": Integer(680)}
line.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(680), "height": Integer(200)}
linear-regression-10m.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: true } {"xDomain": Array([Integer(0), Integer(24)]), "yDomain": Array([Integer(-60), Integer(180)]), "colorScale": String("symlog"), "colorScheme": String("blues"), "colorDomain": String("Fixed")}
linear-regression.yaml::root FixedDomains { x: true, y: true, fx: false, fy: false, colour: true } {"xyDomain": String("Fixed"), "colorDomain": String("Fixed")}
moving-average.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xLabel": String("day"), "width": Integer(680), "height": Integer(300)}
normalize.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"yScale": String("log"), "yDomain": Array([Float(0.2), Integer(6)]), "yGrid": Bool(true), "xLabel": Null, "yLabel": Null, "yTickFormat": String("%"), "width": Integer(680), "height": Integer(400), "marginRight": Integer(35)}
nyc-taxi-rides.yaml::root/vconcat[0]/hconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(335), "height": Integer(550), "margin": Integer(0), "xAxis": Null, "yAxis": Null, "xDomain": Array([Float(975000.0), Float(1005000.0)]), "yDomain": Array([Float(190000.0), Float(240000.0)]), "colorScale": String("symlog"), "colorScheme": String("blues")}
nyc-taxi-rides.yaml::root/vconcat[0]/hconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(335), "height": Integer(550), "margin": Integer(0), "xAxis": Null, "yAxis": Null, "xDomain": Array([Float(975000.0), Float(1005000.0)]), "yDomain": Array([Float(190000.0), Float(240000.0)]), "colorScale": String("symlog"), "colorScheme": String("oranges")}
nyc-taxi-rides.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"yTickFormat": String("s"), "xLabel": String("Pickup Hour →"), "width": Integer(680), "height": Integer(100)}
observable-latency.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: true } {"colorDomain": String("Fixed"), "colorScheme": String("observable10"), "opacityDomain": Array([Integer(0), Integer(25)]), "opacityClamp": Bool(true), "yScale": String("log"), "yLabel": String("↑ Duration (ms)"), "yDomain": Array([Float(0.5), Integer(10000)]), "yTickFormat": String("s"), "xScale": String("utc"), "xLabel": Null, "xDomain": Array([Integer(1706227200000), Integer(1706832000000)]), "width": Integer(680), "height": Integer(300), "margins": Object({"left": Integer(35), "top": Integer(20), "bottom": Integer(30), "right": Integer(20)})}
observable-latency.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: true } {"colorDomain": String("Fixed"), "xLabel": String("Routes by Total Requests"), "xTickFormat": String("s"), "yLabel": Null, "width": Integer(680), "height": Integer(300), "marginTop": Integer(5), "marginLeft": Integer(220), "marginBottom": Integer(35)}
overview-detail.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(680), "height": Integer(200)}
overview-detail.yaml::root/vconcat[1] FixedDomains { x: false, y: true, fx: false, fy: false, colour: false } {"yDomain": String("Fixed"), "width": Integer(680), "height": Integer(200)}
pan-zoom.yaml::root/hconcat[0]/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(320), "height": Integer(240)}
pan-zoom.yaml::root/hconcat[0]/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(320), "height": Integer(240)}
pan-zoom.yaml::root/hconcat[2]/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(320), "height": Integer(240)}
pan-zoom.yaml::root/hconcat[2]/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(320), "height": Integer(240)}
population-arrows.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"name": String("arrows"), "grid": Bool(true), "inset": Integer(10), "xScale": String("log"), "xLabel": String("Population →"), "yLabel": String("↑ Inequality"), "yTicks": Integer(4), "colorScheme": String("BuRd"), "colorTickFormat": String("+f")}
presidential-opinion.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xInset": Integer(20), "xLabel": String("First inauguration date →"), "yInsetTop": Integer(4), "yGrid": Bool(true), "yLabel": String("↑ Opinion (%)"), "yTickFormat": String("+f")}
protein-design.yaml::root/vconcat[2]/hconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: true } {"width": Integer(600), "height": Integer(55), "xAxis": Null, "yAxis": Null, "xDomain": Param(ParamRef("plddt_domain")), "colorDomain": String("Fixed"), "colorScheme": Param(ParamRef("scheme")), "marginLeft": Integer(40), "marginRight": Integer(0), "marginTop": Integer(0), "marginBottom": Integer(0)}
protein-design.yaml::root/vconcat[3]/hconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: true } {"name": String("scatter"), "opacityDomain": Array([Integer(0), Integer(2)]), "opacityClamp": Bool(true), "colorDomain": String("Fixed"), "colorScheme": Param(ParamRef("scheme")), "xDomain": Param(ParamRef("plddt_domain")), "yDomain": Param(ParamRef("pae_domain")), "xLabelAnchor": String("center"), "yLabelAnchor": String("center"), "marginTop": Integer(0), "marginLeft": Integer(40), "marginRight": Integer(0), "width": Integer(600), "height": Integer(450)}
protein-design.yaml::root/vconcat[3]/hconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: true } {"width": Integer(55), "height": Integer(450), "xAxis": Null, "yAxis": Null, "marginTop": Integer(0), "marginLeft": Integer(0), "marginRight": Integer(0), "yDomain": Param(ParamRef("pae_domain")), "colorDomain": String("Fixed"), "colorScheme": Param(ParamRef("scheme"))}
region-tests.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"marginLeft": Integer(24), "xLabel": Null, "xTicks": Integer(10), "xLine": Bool(true), "yLine": Bool(true), "yLabel": String("Unemployment (%)"), "yGrid": Bool(true), "marginRight": Integer(0)}
region-tests.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"margin": Integer(2), "projectionType": String("equirectangular")}
region-tests.yaml::root/vconcat[4] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"margin": Integer(0), "projectionType": String("albers")}
seattle-temp.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xTickFormat": String("%b"), "yLabel": String("Temperature Range (°C)"), "width": Integer(680), "height": Integer(300)}
sketch-aggregates.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xLabel": String("Height (m) →"), "yLabel": String("↑ Athletes"), "width": Integer(700), "height": Integer(150)}
sketch-aggregates.yaml::root/vconcat[1]/hconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xLabel": String("Median weight (kg) →"), "yLabel": Null, "marginLeft": Integer(110), "width": Integer(350), "height": Integer(500)}
sketch-aggregates.yaml::root/vconcat[1]/hconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xLabel": String("Distinct nationalities →"), "yLabel": Null, "marginLeft": Integer(110), "width": Integer(350), "height": Integer(500)}
sorted-bars.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xLabel": String("Gold Medals"), "yLabel": String("Nationality"), "yLabelAnchor": String("top"), "marginTop": Integer(15)}
symbols.yaml::root/vconcat[2]/hconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"name": String("stroked"), "grid": Bool(true), "xLabel": String("Body mass (g) →"), "yLabel": String("↑ Flipper length (mm)")}
symbols.yaml::root/vconcat[4]/hconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"name": String("filled"), "grid": Bool(true), "xLabel": String("Body mass (g) →"), "yLabel": String("↑ Flipper length (mm)")}
triangle-wave.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xLabel": Null, "width": Integer(680), "height": Integer(150)}
triangle-wave.yaml::root/vconcat[2] FixedDomains { x: false, y: true, fx: false, fy: false, colour: true } {"yDomain": String("Fixed"), "colorDomain": String("Fixed"), "xLabel": Null, "width": Integer(680), "height": Integer(150)}
triangle-wave.yaml::root/vconcat[4] FixedDomains { x: false, y: true, fx: false, fy: false, colour: true } {"yDomain": String("Fixed"), "colorDomain": String("Fixed"), "xLabel": Null, "width": Integer(680), "height": Integer(150)}
unemployment.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"name": String("county-map"), "margin": Integer(0), "colorScale": String("quantile"), "colorN": Integer(9), "colorScheme": String("blues"), "projectionType": String("albers-usa")}
us-county-map.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"margin": Integer(0), "projectionType": String("albers")}
us-state-map.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"margin": Integer(0), "projectionType": String("albers")}
voronoi.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"inset": Integer(10), "width": Integer(680)}
walmart-openings.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"margin": Integer(0), "fyLabel": Null, "projectionType": String("albers")}
weather.yaml::root/vconcat[0]/hconcat[0] FixedDomains { x: true, y: true, fx: false, fy: false, colour: false } {"xyDomain": String("Fixed"), "xTickFormat": String("%b"), "colorDomain": Param(ParamRef("domain")), "colorRange": Param(ParamRef("colors")), "rDomain": String("Fixed"), "rRange": Array([Integer(2), Integer(10)]), "width": Integer(680), "height": Integer(300)}
weather.yaml::root/vconcat[1] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "yDomain": Param(ParamRef("domain")), "yLabel": Null, "colorDomain": Param(ParamRef("domain")), "colorRange": Param(ParamRef("colors")), "width": Integer(680)}
wind-map.yaml::root/vconcat[1] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"name": String("wind-map"), "lengthScale": String("identity"), "colorZero": Bool(true), "inset": Integer(10), "aspectRatio": Integer(1), "width": Integer(680)}
window-frame.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"yLabel": String("Close"), "width": Integer(680), "height": Integer(200)}
wnba-shots.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: true } {"name": String("shot-chart"), "xAxis": Null, "yAxis": Null, "margin": Integer(5), "xDomain": Array([Integer(0), Integer(50)]), "yDomain": Array([Integer(0), Integer(40)]), "colorDomain": String("Fixed"), "colorScheme": String("YlOrRd"), "colorScale": String("linear"), "colorLabel": String("Avg. Shot Value"), "rScale": String("log"), "rRange": Array([Integer(3), Integer(9)]), "rLabel": String("Shot Count"), "aspectRatio": Integer(1), "width": Integer(510)}
crossfilter.yaml::root/vconcat[0] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Arrival Delay (min)"), "xLabelAnchor": String("center"), "yTickFormat": String("s"), "height": Integer(200)}
crossfilter.yaml::root/vconcat[1] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Departure Time (hour)"), "xLabelAnchor": String("center"), "yTickFormat": String("s"), "height": Integer(200)}
facet-interval.yaml::root/hconcat[0] FixedDomains { x: true, y: true, fx: true, fy: true, colour: false } {"name": String("plot"), "grid": Bool(true), "marginRight": Integer(60), "xDomain": String("Fixed"), "yDomain": String("Fixed"), "fxDomain": String("Fixed"), "fyDomain": String("Fixed"), "fxLabel": Null, "fyLabel": Null}
flights-200k.yaml::root/vconcat[0] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Arrival Delay (min)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
flights-200k.yaml::root/vconcat[1] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Departure Time (hour)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
flights-200k.yaml::root/vconcat[2] FixedDomains { x: true, y: false, fx: false, fy: false, colour: false } {"xDomain": String("Fixed"), "xLabel": String("Flight Distance (miles)"), "yTickFormat": String("s"), "width": Integer(600), "height": Integer(200)}
line.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(680), "height": Integer(200)}
overview-detail.yaml::root/vconcat[0] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"width": Integer(680), "height": Integer(200)}
overview-detail.yaml::root/vconcat[1] FixedDomains { x: false, y: true, fx: false, fy: false, colour: false } {"yDomain": String("Fixed"), "width": Integer(680), "height": Integer(200)}
seattle-temp.yaml::root FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xTickFormat": String("%b"), "yLabel": String("Temperature Range (°C)"), "width": Integer(680), "height": Integer(300)}
sorted-bars.yaml::root/vconcat[2] FixedDomains { x: false, y: false, fx: false, fy: false, colour: false } {"xLabel": String("Gold Medals"), "yLabel": String("Nationality"), "yLabelAnchor": String("top"), "marginTop": Integer(15)}"#;

        let vendored =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vendor/mosaic-specs/yaml");
        let curated = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../brightfield-conformance/vendor/curated/yaml");

        let mut lines = Vec::new();
        for dir in [vendored, curated] {
            let mut entries: Vec<_> = std::fs::read_dir(&dir)
                .unwrap_or_else(|e| panic!("read {dir:?}: {e}"))
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("yaml"))
                .collect();
            entries.sort();
            for path in entries {
                let src =
                    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
                let Ok(parsed) = parse_spec(&src, Format::Yaml) else {
                    continue; // corpus_totality is the gate for parse failures
                };
                if !parsed.spec.plot_defaults.is_empty() {
                    continue; // this card's whole point is that these DO change
                }
                for (at, plot) in collect_plot_nodes(&parsed.spec) {
                    lines.push(format!(
                        "{}::{at} {:?} {:?}",
                        path.file_name().unwrap().to_str().unwrap(),
                        resolve_fixed_domains(plot),
                        plot.attributes
                    ));
                }
            }
        }
        let actual = lines.join("\n");
        assert_eq!(
            actual, BASELINE,
            "a spec declaring no plotDefaults resolved differently than it did \
             before this change; the merge should be a no-op on an empty bag"
        );
    }

    #[test]
    fn titled_hconcat_reserves_title_band_and_places_title() {
        let yaml = r#"
title: Fares, trip times and card tips
hconcat:
  - title: Median fare
    plot:
      - mark: barX
        x: a
        y: b
    width: 300
    height: 200
  - title: Median time
    plot:
      - mark: barX
        x: a
        y: b
    width: 300
    height: 200
"#;
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let titles = placed_concat_titles(&parsed.spec, UNCONSTRAINED);
        assert_eq!(
            titles,
            vec![PlacedConcatTitle {
                path: "root".into(),
                rect: Rect::new(0.0, 0.0, 600.0, PLOT_TITLE_BAND),
                title: "Fares, trip times and card tips".into(),
            }]
        );
        let plots = placed_plots(&parsed.spec, UNCONSTRAINED);
        assert_eq!(plots.len(), 2);
        assert_eq!(plots[0].rect, Rect::new(0.0, PLOT_TITLE_BAND, 300.0, 200.0));
        assert_eq!(
            plots[1].rect,
            Rect::new(300.0, PLOT_TITLE_BAND, 300.0, 200.0)
        );
        // Constrained viewport subtracts the title band from children's height.
        let constrained = placed_plots(&parsed.spec, Rect::new(0.0, 0.0, 800.0, 300.0));
        assert_eq!(
            constrained[0].rect,
            Rect::new(0.0, PLOT_TITLE_BAND, 400.0, 300.0 - PLOT_TITLE_BAND)
        );
        // Round-trip serialisation preserves the concat title.
        let serialised = crate::serialise_spec(&parsed.spec).expect("serialise");
        let reparsed = parse_spec(&serialised, Format::Yaml).expect("reparse");
        assert_eq!(placed_concat_titles(&reparsed.spec, UNCONSTRAINED), titles);
    }

    #[test]
    fn titled_vconcat_reserves_title_band_and_places_title() {
        let yaml = r#"
title: Vertical stack
vconcat:
  - plot: []
    width: 300
    height: 120
  - plot: []
    width: 300
    height: 120
"#;
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let titles = placed_concat_titles(&parsed.spec, UNCONSTRAINED);
        assert_eq!(
            titles,
            vec![PlacedConcatTitle {
                path: "root".into(),
                rect: Rect::new(0.0, 0.0, 300.0, PLOT_TITLE_BAND),
                title: "Vertical stack".into(),
            }]
        );
        let plots = placed_plots(&parsed.spec, UNCONSTRAINED);
        assert_eq!(plots[0].rect, Rect::new(0.0, PLOT_TITLE_BAND, 300.0, 120.0));
        assert_eq!(
            plots[1].rect,
            Rect::new(0.0, PLOT_TITLE_BAND + 120.0, 300.0, 120.0)
        );
    }

    #[test]
    fn concat_title_null_empty_or_non_string_reserves_no_band() {
        for (title_line, expect_warn) in [
            ("title: null", false),
            ("title: \"\"", false),
            ("title: 42", true),
        ] {
            let yaml =
                format!("{title_line}\nhconcat:\n  - plot: []\n    width: 200\n    height: 100\n");
            let parsed = parse_spec(&yaml, Format::Yaml).expect("parse");
            assert!(
                placed_concat_titles(&parsed.spec, UNCONSTRAINED).is_empty(),
                "{title_line}"
            );
            let plots = placed_plots(&parsed.spec, UNCONSTRAINED);
            assert_eq!(plots[0].rect.y, 0.0, "{title_line}");
            let warned = parsed.warnings.iter().any(|w| {
                matches!(w, crate::ParseWarning::NonStringLabel { attribute } if attribute == "title")
            });
            assert_eq!(warned, expect_warn, "{title_line}: {:?}", parsed.warnings);
        }
    }
}

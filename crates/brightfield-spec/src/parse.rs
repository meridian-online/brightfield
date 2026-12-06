//! Entry points and the Value → typed-AST walker.
//!
//! Parsing is two-stage:
//!
//! 1. Deserialise YAML/JSON into an intermediate [`serde_yaml::Value`].
//! 2. Walk the Value with vocabulary lookup, param-ref lifting at
//!    [`LIFT_SURFACE_FIELDS`] positions, SQL expression tokenisation, and
//!    Option Z handling of unknown-vs-unimplemented names.
//!
//! A textual round-trip through YAML/JSON is NOT a goal of v1; the
//! guarantee is AST idempotence: `parse → serialise → parse` yields an
//! equal Spec, with `ParamRef` canonicalised to `$name` string form.

use std::fmt;
use std::path::Path;

use indexmap::IndexMap;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};

use crate::ast::{
    AggregateFunc, BinOperand, Component, ConcatNode, Config, DataSource, DataSourceKind, Input,
    Interactor, LegendNode, Mark, MarkData, Meta, ParamNode, ParamRef, PlotDefaults, PlotNode,
    SelectionNode, SpaceNode, Spec, SpecValue, ValueOrParamRef,
};
use crate::error::{NameSurface, ParseError, SourceSpan};
use crate::expr;
use crate::vocab::{
    is_colour_literal, ImplStatus, InputKind, InteractorKind, LegendChannel, MarkKind,
    SelectionResolution,
};

/// Surface of field positions at which a bare `$param` string or a
/// `{param: name}` / `{selection: name}` object is lifted to a structural
/// [`ParamRef`] rather than kept as a string value.
///
/// Pinned to upstream Mosaic 0.24.x `parse-spec.js` `maybeParam` call sites.
/// The list is authoritative — fields not in this list are NEVER lifted, even
/// if they happen to carry a `$`-prefixed string.
pub const LIFT_SURFACE_FIELDS: &[&str] = &[
    // Mark-level
    "filterBy",
    "x",
    "y",
    "x1",
    "x2",
    "y1",
    "y2",
    "z",
    "r",
    "fx",
    "fy",
    "fill",
    "stroke",
    "opacity",
    "fillOpacity",
    "strokeOpacity",
    "strokeWidth",
    "strokeDasharray",
    "strokeLinecap",
    "strokeLinejoin",
    "strokeMiterlimit",
    "symbol",
    "text",
    "title",
    "href",
    "src",
    "width",
    "height",
    "rotate",
    "length",
    "shape",
    "anchor",
    "frameAnchor",
    "textAnchor",
    "lineAnchor",
    "lineWidth",
    "fontFamily",
    "fontSize",
    "fontStyle",
    "fontVariant",
    "fontWeight",
    "interval",
    "domain",
    "range",
    "offset",
    "inset",
    "insetTop",
    "insetRight",
    "insetBottom",
    "insetLeft",
    "dx",
    "dy",
    "padding",
    "paddingInner",
    "paddingOuter",
    "value",
    "order",
    "reverse",
    "sort",
    "tip",
    "channels",
    "pointerEvents",
    "ariaLabel",
    "ariaDescription",
    "ariaHidden",
    "clip",
    "facet",
    "facetAnchor",
    "curve",
    "tension",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
    "bend",
    "pixelSize",
    "binWidth",
    "bandwidth",
    "bins",
    "thresholds",
    "weight",
    "select",
    // Statistical mark options (density / regression)
    "normalize",
    "stack",
    "ci",
    // Interactor/input
    "as",
    // `by:` on a `highlight` interactor names the selection it CONSUMES
    // — lifted to a `Param` ref symmetric with `as:`, so a
    // downstream `HighlightBinding` reads it exactly like a producer's `as:`.
    "by",
    "field",
    "fields",
    "column",
    "columns",
    "source",
    "options",
    "label",
    "format",
    "filter",
    "peers",
    "empty",
    "cross",
    "step",
    "min",
    "max",
    // Legend / plot attributes we might see in option bags
    "for",
    "marginTop",
    "marginRight",
    "marginBottom",
    "marginLeft",
    "xDomain",
    "yDomain",
    "xyDomain",
    "fxDomain",
    "fyDomain",
    "xRange",
    "yRange",
    "colorDomain",
    "colorRange",
    "colorScheme",
    "opacityDomain",
    "opacityRange",
    "symbolDomain",
    "symbolRange",
];

/// Mark channel fields that may carry a self-aggregating transform
/// (`fill: {count:}`, `fill: {avg: col}`, `r: {count:}`). Scoped to the
/// encoding channels the hexbin / self-aggregating-cell corpus uses, so a
/// single-key map at, say, `x: {bin: t}` (a positional bin transform) is not
/// mistaken for an aggregate. Pinned to what the vendored corpus exercises.
pub const AGGREGATE_CHANNEL_FIELDS: &[&str] = &["fill", "r"];

/// Single-key channel-map keys that are recognised Mosaic channel TRANSFORMS,
/// not aggregates — so a `{sql: 'POW(10, mag)'}` expression channel (the
/// vendored region-tests / earthquakes corpus uses `r: {sql: …}`) is left to
/// ordinary lifting instead of being mistaken for a typo'd aggregate and
/// warned about. Aggregates (`count`/`avg`/…) are matched by
/// [`AggregateFunc::from_wire`]; anything else on this list is a transform we
/// carry as a plain object; only a genuinely unknown key warns.
const CHANNEL_TRANSFORM_KEYS: &[&str] = &["sql"];

/// The mark channels a renderer maps to ink. A single-key map on one of these
/// is a request to *compute* the channel — `x: {bin: t}`, `y: {count:}` — and
/// no lowerer computes any of them, so each one is a hole in the drawing
/// rather than an ignored knob.
///
/// Deliberately narrower than [`crate::vocab::CONSUMED_MARK_OPTION_KEYS`],
/// which also carries scalars (`bins`, `binWidth`, `thresholds`, `geometry`,
/// `type`, `filterBy`) read as plain values that never carry a transform.
/// Warning on those would be guessing at a shape the corpus does not show.
const RENDERED_CHANNEL_FIELDS: &[&str] = &[
    "x", "y", "x1", "y1", "x2", "y2", "fill", "stroke", "size", "text",
];

/// The two positional channels a `bin` + `count` pair can occupy, in the order
/// [`binned_histogram`] tries them: `bin` on `x` counting on `y` (a `rectY`
/// histogram), then the transpose (`rectX`).
const BIN_COUNT_AXES: [(&str, &str); 2] = [("x", "y"), ("y", "x")];

/// The modifier keys a `{bin: col, …}` map may carry and still be lifted.
/// Anything else means the author asked for something the lowerer does not do,
/// and the pair is left uncomputed rather than half-honoured.
const BIN_MODIFIER_KEYS: &[&str] = &["steps"];

/// The channels that, bound to a COLUMN, split a binned rect into groups. `z`
/// is the explicit grouping channel; `fill`/`stroke` group implicitly when they
/// name a field rather than a colour constant.
const GROUPING_CHANNEL_FIELDS: &[&str] = &["z", "fill", "stroke"];

/// One mark's lifted positional `bin` + `count` pair.
struct BinnedHistogram {
    /// The positional channel carrying `{bin: …}` (`"x"` or `"y"`).
    bin_channel: &'static str,
    /// The opposite positional channel, carrying `{count:}`.
    count_channel: &'static str,
    /// What the `bin` names: a column, or an expression.
    operand: BinOperand,
    /// The `steps:` hint, when written.
    steps: Option<i64>,
}

/// The interval channels that make a bar a PRE-EXTENTED one — the author has
/// written both ends themselves, so there is nothing to aggregate and the
/// band lift is refused. Present on a mark, any one of them is enough.
const INTERVAL_CHANNEL_FIELDS: &[&str] = &["x1", "x2", "y1", "y2"];

/// The one key a `sort:` map may carry beside its channel entry.
const SORT_MODIFIER_KEYS: &[&str] = &["limit"];

/// One mark's lifted `sort:` — the ranked half of a ranked category bar:
/// `sort: { y: -x, limit: 10 }` on a `barX`.
struct MarkSort {
    /// The channel whose order the sort sets — the mark's band axis.
    channel: &'static str,
    /// The channel the order is read from — the mark's value axis.
    by: &'static str,
    /// Whether the spec wrote the `-` prefix.
    descending: bool,
    /// `limit:`, when written.
    limit: Option<u64>,
}

/// One mark's lifted positional aggregate over a band channel — the ranked
/// category bar: `x: {sum: gold}` with `y: nationality` on a `barX`.
struct BandedAggregate {
    /// The positional channel carrying the aggregate (`"x"` on a `barX`).
    value_channel: &'static str,
    /// The aggregate written there.
    func: AggregateFunc,
    /// The column the aggregate consumes; `None` for `{count:}`.
    column: Option<String>,
}

/// Wire format of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// YAML source (`.yaml` / `.yml`).
    Yaml,
    /// JSON source (`.json`).
    Json,
}

/// Non-fatal observations collected during parsing.
#[derive(Debug, Clone, PartialEq)]
pub enum ParseWarning {
    /// An unknown option key was encountered on a `deny_unknown_fields` head
    /// that has been narrowed to accept it silently (spec constraint #4e —
    /// only `Meta` is strict; `Config` and `PlotDefaults` are open). Retained
    /// here for future strict heads.
    UnknownOption {
        /// The dotted field path where the unknown key was found.
        path: String,
        /// The unknown key.
        key: String,
    },

    /// A known-but-unimplemented mark / interactor / input / component /
    /// legend-channel name was encountered. Parse produced an AST stub with
    /// `ImplStatus::Unimplemented` or `Planned`.
    Unimplemented {
        /// The name as it appeared in the source.
        name: String,
        /// Which vocabulary surface this name was used on.
        surface: NameSurface,
        /// Status assigned.
        status: ImplStatus,
    },

    /// `meta.version` does not match [`crate::SUPPORTED_MOSAIC_MAJOR_MINOR`]
    /// on major+minor.
    VersionMismatch {
        /// Declared version string.
        declared: String,
        /// What this parser supports.
        supported: &'static str,
    },

    /// A declared param has zero subscribers in the spec.
    DeadParam {
        /// The param name with no consumers.
        name: String,
    },

    /// An input widget's output type is provably incompatible with its
    /// target param's declared type.
    ParamTypeMismatch {
        /// The param name.
        param: String,
        /// The expected type from the param declaration.
        expected: String,
        /// The widget kind that writes to this param.
        widget_kind: String,
    },

    /// An interactor's `as:` references a param name that is not declared
    /// in `params:`. Non-fatal because Mosaic may create selections implicitly.
    InteractorBindingMissing {
        /// The undeclared param name.
        name: String,
    },

    /// An interactor's `as:` references a param that is declared as a
    /// `ParamNode::Value`, not a `ParamNode::Selection`.
    InteractorBindingNonSelection {
        /// The param name.
        name: String,
    },

    /// A legend's `as:` references a param name that is not declared in
    /// `params:`. The legend stays display-only — unlike
    /// interactors, a legend producer binding requires a declared selection
    /// because its self-exclusion contract depends on the declared
    /// resolution.
    LegendBindingMissing {
        /// The undeclared param name.
        name: String,
    },

    /// A legend's `as:` references a param that is declared as a
    /// `ParamNode::Value`, not a `ParamNode::Selection`. The legend stays
    /// display-only.
    LegendBindingNonSelection {
        /// The param name.
        name: String,
    },

    /// A mark channel carried a single-key aggregate-shaped map (`fill: {X:}`)
    /// whose key `X` is not a recognised aggregate function. The channel
    /// degrades — it is left as a plain object, NOT read as a column named `X`
    /// (no silent column lookup) — and this names the offending key so an
    /// author sees the typo (hexbin / self-aggregating cell).
    UnknownAggregate {
        /// The channel field the map appeared on (e.g. `fill`).
        field: String,
        /// The unrecognised aggregate key.
        name: String,
    },

    /// A legend's `as:` references a selection whose resolution is not
    /// `crossfilter`. Only crossfilter resolution self-excludes the
    /// contributor's own plot (`compile_selection`), so any other resolution
    /// would let the legend filter its own `for:` plot and invalidate the
    /// launch-time colour-scale snapshot; the legend stays display-only.
    LegendBindingNonCrossfilter {
        /// The param name.
        name: String,
        /// The declared resolution's wire name (e.g. `single`).
        resolution: String,
    },

    /// A plot-level inset attribute (`inset`, `xInset`, `yInset`,
    /// `xInsetLeft`/`xInsetRight`/`yInsetTop`/`yInsetBottom`) carried a value
    /// that is neither a literal number nor a `$param` reference. The attribute
    /// degrades to absent for range insetting (the axis falls back to its
    /// default inset), and this names it so an author sees the typo rather than
    /// silently losing the inset (axis-inset round).
    NonNumericInset {
        /// The offending attribute key.
        attribute: String,
    },

    /// A `highlight` interactor's `by:` references a param name that is not
    /// declared in `params:` and is not created by any `as:` binding. The
    /// highlight stays inert (no binding forms) — like a legend producer, a
    /// highlight consumer needs a real selection to dim against.
    HighlightBindingMissing {
        /// The undeclared / unbound selection name.
        name: String,
    },

    /// A `highlight` interactor's `by:` references a param that is declared as
    /// a `ParamNode::Value`, not a `ParamNode::Selection` (and is not an
    /// `as:`-bound selection). The highlight stays inert.
    HighlightBindingNonSelection {
        /// The value-param name.
        name: String,
    },

    /// A `highlight` interactor sits on a plot whose data mark AGGREGATES in
    /// SQL (a density/heatmap/contour/raster/cell/hexbin/regression kind). The
    /// per-row `__bf_selected` membership projection would evaluate against the
    /// grouped output — a predicate over a non-group-key column would SQL-error
    /// — so the highlight is guarded out (no binding, no projection) rather than
    /// risking a runtime crash. A row-level mark (dot/bar/rect/text) is
    /// unaffected: the projection there evaluates against the full source table.
    HighlightOnAggregate {
        /// The `by:` selection name.
        selection: String,
        /// The aggregating mark kind's wire name (e.g. `heatmap`).
        mark: String,
    },

    /// A `highlight` interactor sits on a plot with a bar mark aggregating by a
    /// non-additive function (`avg`, `min`, `max`). A part-of-whole bar needs
    /// an additive measure (`count` or `sum`) so the selected rows' value is a
    /// fraction of the whole bar; for non-additive aggregates the highlight is
    /// withheld rather than drawn against a row count.
    HighlightOnNonAdditiveAggregate {
        /// The `by:` selection name.
        selection: String,
        /// The bar mark kind's wire name (`barX` or `barY`).
        mark: String,
        /// The aggregate's canonical wire name (`avg`, `min`, or `max`).
        aggregate: String,
    },

    /// A plot-level axis-title, colour-legend-label, or plot-title attribute
    /// (`xLabel`, `yLabel`, `colorLabel`, `title`) carried a value that is
    /// neither a string nor `null`/`$param`. The label degrades — the axis or
    /// legend falls back to its derived name, or the plot title is dropped —
    /// and this names it so an author sees the typo rather than silently losing
    /// the label.
    NonStringLabel {
        /// The offending attribute key.
        attribute: String,
    },

    /// A plot-level tick-count attribute (`xTicks`, `yTicks`) carried a value
    /// that is not a literal whole number from 1 to
    /// [`crate::layout::MAX_TICK_COUNT`] — zero, a negative or fractional
    /// number, a count past the bound, or a non-numeric value. Mosaic also
    /// takes an interval or a list of tick values at these keys; a build that
    /// does not read those names them here too. The axis degrades to its
    /// default count, and this names the key so an author sees the typo rather
    /// than silently losing the count (axis tick-count round).
    ///
    /// [`crate::layout::tick_count_target`] is the sole judge of what is valid,
    /// so a form a later build reads narrows this warning in the same edit.
    InvalidTickCount {
        /// The offending attribute key.
        attribute: String,
    },

    /// A plot-level gridline attribute (`grid`, `xGrid`, `yGrid`) carried a
    /// value that is neither a literal `true` nor a literal `false`: a colour
    /// string, a number, `null`, a list. This build reads no other value at
    /// these keys, so the key is ignored and the plot draws the gridlines it
    /// draws without it. This names the key so an author sees the typo rather
    /// than silently losing the setting.
    ///
    /// [`crate::layout::grid_switch`] is the sole judge of what a switch is,
    /// so a form a later build reads narrows this warning in the same edit.
    InvalidGridSwitch {
        /// The offending attribute key.
        attribute: String,
    },

    /// A plot-level axis-end attribute (`xZero`, `xNice`, `yZero`, `yNice`)
    /// carried a value that is neither a literal `true` nor a literal `false`:
    /// a string, a number, `null`, a list. A number at a `nice` key is a tick
    /// count to Observable Plot and is no switch here. This build reads no
    /// other value at these keys, so the key is ignored and the axis starts and
    /// ends where it does without it. This names the key so an author sees the
    /// typo rather than silently losing the setting.
    ///
    /// [`crate::layout::axis_end_switch`] is the sole judge of what a switch
    /// is, so a form a later build reads narrows this warning in the same edit.
    InvalidAxisEndSwitch {
        /// The offending attribute key.
        attribute: String,
    },

    /// A plot-level axis-reverse attribute (`xReverse`, `yReverse`) carried a
    /// value that is neither a literal `true` nor a literal `false`: a string, a
    /// number, `null`, a list. This build reads no other value at these keys, so
    /// the key is ignored and the axis runs the way it does without it. This
    /// names the key so an author sees the typo rather than silently losing the
    /// setting.
    ///
    /// [`crate::layout::axis_reverse_switch`] is the sole judge of what a switch
    /// is, so a form a later build reads narrows this warning in the same edit.
    InvalidAxisReverseSwitch {
        /// The offending attribute key.
        attribute: String,
    },

    /// A plot, or `plotDefaults:`, set `regions` to something other than
    /// `off`. `regions: off` is the Brightfield extension that turns a plot's
    /// region outlines and names off, and it is the only value written, since
    /// the regions are on wherever the key is absent: `on`, a `$param` or any
    /// other word is read by nothing, and the regions draw as they do without
    /// it. This names the value so an author sees the typo.
    InvalidRegionsSwitch {
        /// What the author wrote, on one line.
        value: String,
    },

    /// `plotDefaults:` set `regions`. The key is a plot's own: the switch that
    /// turns one plot's regions on again takes the key out of that plot, and a
    /// key inherited from the defaults has no line on the plot to take out. So
    /// it is not handed to the plots, and the regions draw as they do without
    /// it.
    RegionsOnPlotDefaults {
        /// What the author wrote, on one line.
        value: String,
    },

    /// A plot, or `plotDefaults:`, set an axis attribute Mosaic's schema
    /// declares and this build does not read: `xTickRotate`, `yAxis`,
    /// `xLabelAnchor`, or one of the bare names that carry no `x` or `y` of their
    /// own (`axis`, `align`, `padding`, `facetGrid`, `facetLabel`, and `xyDomain`
    /// set to Mosaic's `Fixed`, which this build does not read; two numbers it does).
    /// The plot draws as it does without the key. This names the key and the
    /// plot that carries it, so an author can tell a gap in brightfield from a
    /// typing mistake and trust the rest of the chart.
    ///
    /// [`crate::axis_vocabulary::unread_axis_entries`] is the sole judge, so
    /// a resolver that learns a name narrows this warning in the same edit.
    UnreadAxisAttribute {
        /// The attribute key, as written.
        attribute: String,
        /// The plot that sets it, as [`crate::layout::plot_label`] names one:
        /// its component path, and its `name:` when it declares one. `None`
        /// when the key is under `plotDefaults:`, which is named once there
        /// rather than at each plot that inherits it.
        plot: Option<String>,
    },

    /// A plot-level tick-format attribute (`xTickFormat`, `yTickFormat`) carried
    /// a value that is neither a d3-format number specifier nor a d3-time-format
    /// date specifier: `~~`, `.f`, a number, a list. The axis degrades to its
    /// default tick text, and this names the key and the value so an author sees
    /// the typo rather than silently losing the format.
    ///
    /// [`crate::layout::read_tick_format`] is the sole judge of what a format is,
    /// so a form a later build reads narrows this warning in the same edit.
    InvalidTickFormat {
        /// The offending attribute key.
        attribute: String,
        /// What the attribute held, as written: the string itself, a number's
        /// digits, or `<non-string>` for a list or map.
        value: String,
    },

    /// A plot-level tick-format attribute held a date specifier with a directive
    /// this build does not read: `%K`, or a `%` with nothing after it. The axis
    /// degrades to its default tick text, and this names the key, the value and
    /// the directive, because a date specifier is otherwise a valid one and the
    /// directive alone says what to change.
    ///
    /// [`crate::date_format::DateFormat::parse`] is the sole judge of which
    /// directives are read.
    UnreadDateDirective {
        /// The offending attribute key.
        attribute: String,
        /// The specifier as written.
        value: String,
        /// The directive this build does not read, with its `%` and any padding
        /// modifier: `%K`, `%-K`.
        directive: String,
    },

    /// A plot-level tick format is a kind the axis it sits on cannot draw: a
    /// number format on a date axis, or a date format on a number axis. The
    /// axis draws its default text. This is known only once the data has typed
    /// the axis, so it is raised where the composition finds the scales, not at
    /// parse time; it names the key, the value and both kinds.
    ///
    /// `brightfield_render::axis::tick_format_crosses_axis` is the sole judge, and
    /// the axis draws through it, so the warning and the drawing cannot disagree.
    TickFormatOnWrongAxis {
        /// The offending attribute key.
        attribute: String,
        /// The specifier as written.
        value: String,
        /// The kind of format it is: `number` or `date`.
        format: String,
        /// The kind of axis it sits on: `number` or `date`.
        axis: String,
    },

    /// A plot sets an x or y axis instruction that the axis it meets does not
    /// act on: `yNice` or `yZero` on a log, symlog, date or category axis, since
    /// a linear axis's ends follow them and no other kind's, `xTicks` on a
    /// log, symlog or category axis,
    /// whose ticks are decades and names and not a count's, or `xTickFormat` of
    /// either kind on a category axis, which prints its names. The plot draws as
    /// it does without the key. Known only once the data has typed the axis, so it
    /// is raised where the composition finds the scales, not at parse time; it
    /// names the key, the plot that carries it and the kind of axis.
    ///
    /// `brightfield_render::scene::axis_ends_apply`,
    /// `brightfield_render::axis::tick_count_applies` and
    /// `brightfield_render::axis::tick_format_applies` are the judges, and the
    /// axis draws through them, so the warning and the drawing cannot disagree.
    AxisAttributeOnWrongAxis {
        /// The attribute key: `xZero`, `xNice`, `xTicks`, `xTickFormat` or the
        /// `y` of each.
        attribute: String,
        /// The plot that sets it, as [`crate::layout::plot_label`] names one.
        plot: String,
        /// The kind of axis it had no effect on, as
        /// `brightfield_render::axis::axis_scale_word` words it: `log`,
        /// `symlog`, `date` or `category`.
        axis: String,
    },

    /// A plot's `xDomain`, `yDomain` or `xyDomain` held a value that is not two
    /// numbers with the low end first: `[100, 0]`, `[0, "high"]`, `[0]`; or a
    /// list of categories (`[2001, 2002, 2003]`, `[a, b]`) on an axis that is
    /// not a band, the one kind of axis a list orders. The axis draws as if the
    /// key were absent, with the domain its rows give, and this names the key,
    /// the value as written and the plot. `Fixed` and a `null` are not this:
    /// `Fixed` is Mosaic's own word and is read elsewhere.
    ///
    /// A list of categories is known to land on the wrong kind of axis only
    /// once the data has typed it, so for a list this is raised by the shell's
    /// composition, where the scales are found, and not at parse time. Any
    /// other value is raised by analysis, after the whole spec is built, because a `$param`
    /// cannot be read before `params:` has been parsed and a plot inherits
    /// `plotDefaults:` only once it is built: a `$param` holding two numbers
    /// draws them and says nothing, one holding a bad literal is named as the
    /// literal is, and one the file never declares or that holds a selection
    /// holds no value and says nothing.
    /// [`crate::layout::read_domains_in`] is the sole judge, and it is the
    /// reading the pinned ends are taken from.
    UnreadAxisEnds {
        /// The attribute key: `xDomain`, `yDomain` or `xyDomain`.
        attribute: String,
        /// The value as written.
        value: String,
        /// The plot, as [`crate::layout::plot_label`] names one.
        plot: String,
    },

    /// A plot sets `xNice`, `xZero`, `yNice` or `yZero` beside an `xDomain`,
    /// `yDomain` or `xyDomain` of two numbers on the same axis. The ends the
    /// file wrote stay as written, and the plot draws as it does without the
    /// nice or zero key. Known once the data has typed the axis, as
    /// [`ParseWarning::AxisAttributeOnWrongAxis`] is: two numbers fix the ends
    /// of a linear, log or symlog axis and no other.
    ///
    /// `brightfield_render::scale::written_ends_apply` is the judge, and the
    /// draw leaves the ends through it, so the warning and the drawing cannot
    /// disagree.
    AxisEndsOnFixedAxis {
        /// The attribute key: `xZero`, `xNice` or the `y` of each.
        attribute: String,
        /// The plot that sets it, as [`crate::layout::plot_label`] names one.
        plot: String,
    },

    /// A plot's `xDomain`, `yDomain` or `xyDomain` wrote two ends that reach zero
    /// or go below it on an axis drawn as a log scale, which cannot draw them: the
    /// axis runs over its rows. `brightfield_render::scale::log_ends_refused` is
    /// the judge, and the draw leaves the ends through it.
    AxisEndsThroughZeroOnLog {
        /// The attribute key that wrote the ends.
        attribute: String,
        /// The ends as written, `[0, 100]`.
        value: String,
        /// The plot that sets them, as [`crate::layout::plot_label`] names one.
        plot: String,
    },

    /// A plot with a map projection sets an x or y axis instruction: `xReverse`,
    /// `xZero` or `xNice` with a request, `xTicks` with a count, `xTickFormat`
    /// with a format this build reads, or `xGrid` or the bare `grid` with
    /// `true`, and the `y` of each. A projection replaces the plot's x and y
    /// with planar units, which are no axis: the map draws no axis, the
    /// graticule stands where its gridlines would, and the plot draws as it
    /// does without the key. Known once the composition has built the scales;
    /// it names the key and the plot.
    ///
    /// `brightfield_render::scene::axis_keys_apply` is the judge. The draw asks
    /// it before it moves the ends or turns the axis; the tick, format and grid
    /// keys act only on a frame, which a plot with a projection does not draw,
    /// so it is the draw's missing frame that leaves them without an effect.
    AxisAttributeUnderProjection {
        /// The attribute key: any of the keys above.
        attribute: String,
        /// The plot that sets it, as [`crate::layout::plot_label`] names one.
        plot: String,
    },

    /// A plot-level colour attribute (`colorScheme`, `colorScale`, `colorPivot`,
    /// `colorReverse`, `colorN`) carried a value brightfield cannot draw: a scheme
    /// name it has no ramp for (`magma`, `ylgnbu`, a misspelt `viridis`), a scale
    /// type it does not draw (`quantile`, `symlog`), a pivot that is no number, a
    /// `colorReverse` that is neither `true` nor `false`, a `colorN` that is no
    /// whole number from one up to the most steps a plot can draw, or a value that
    /// is no name. The plot draws as if the key were absent, and this names the key and
    /// the value so an author sees why the colours are not the file's.
    ///
    /// A `null` and a lifted `$param` are deferrals and say nothing.
    /// [`crate::layout::read_colour_scheme`], [`crate::layout::read_colour_scale`],
    /// [`crate::layout::colour_pivot`], [`crate::layout::colour_reverse_switch`]
    /// and [`crate::layout::read_colour_steps`] are the judges, and for a value written as a literal the renderer draws
    /// exactly what they accept. A `$param` is read when the plot is drawn, so the
    /// parser raises nothing for one; a `colorScheme` param that holds a value
    /// [`crate::layout::read_colour_scheme`] refuses is named when the plot is
    /// composed, by [`crate::layout::param_held_colour_warnings`], as this
    /// warning. A param holding a value no other colour key's judge accepts
    /// draws the default and raises nothing: the case where the warning and the
    /// drawing still differ. A later colour key a build cannot read is another
    /// value of this one warning rather than a new variant.
    UnreadColourKey {
        /// The offending attribute key.
        attribute: String,
        /// What the attribute held, as written: the string itself, a number's
        /// digits, or `<non-string>` for a list or map.
        value: String,
    },

    /// A plot's `xScale` or `yScale` named a scale this build does not draw:
    /// `sqrt`, `pow`, `band`, a wrong-case `LOG`. The axis draws linear, so the
    /// picture differs from the file, and this names the key, the word and the
    /// plot so an author sees why. A lifted `$param` is read through its
    /// declared value, so a param holding `sqrt` is named as a literal is; a
    /// `$param` that declares no value names no scale and says nothing.
    ///
    /// Raised by analysis, after the whole spec is built, because a `$param`
    /// cannot be read before `params:` has been parsed and a plot inherits
    /// `plotDefaults:` only once it is built.
    /// [`crate::layout::read_plot_scales_in`] is the sole judge, and it is the
    /// reading the drawn scale is taken from, so a name a later build draws
    /// narrows this warning in the same edit.
    UndrawnScale {
        /// The attribute key, `xScale` or `yScale`.
        attribute: String,
        /// The scale name the file asked for, as written.
        value: String,
        /// The plot, as [`crate::layout::plot_label`] names one.
        plot: String,
        /// Whether a bar or a cell on the plot draws this axis as bands
        /// ([`crate::vocab::MarkKind::band_channels`]), which it does whatever
        /// the file names here: the axis draws as bands, not linear.
        banded: bool,
    },

    /// A plot's `projectionType` carried a value outside Mosaic's
    /// `ProjectionName` vocabulary, or a non-string value. The plot then names
    /// no projection at all — it draws as a cartesian plot — and this names the
    /// value so an author sees the unsupported projection rather than silently
    /// getting a different picture.
    ///
    /// [`crate::layout::ResolvedProjection::from_wire`] is the sole judge of
    /// what is recognised, so widening the catalogue narrows this warning and
    /// widens [`crate::layout::resolve_projection`] in the same edit.
    UnknownProjection {
        /// The unrecognised projection value (or `<non-string>` for a non-string).
        value: String,
    },

    /// A mark asked for `aspectRatio: 1` on a plot that names a
    /// `projectionType`. The two
    /// are alternatives, not layers: equal-aspect widens the narrower positional
    /// domain until a degree of longitude and a degree of latitude take the same
    /// number of pixels, which is a cartesian frame's best impersonation of a
    /// map, and a projection has already answered that question — correctly, and
    /// differently at each latitude. The projection decides the frame and the
    /// `aspectRatio` is dropped.
    ///
    /// `brightfield_render::channel::ChannelMap::equal_aspect` is what makes the
    /// refusal true rather than merely announced; this is what tells the author
    /// it happened.
    AspectRatioWithProjection {
        /// The mark that asked for both.
        mark: String,
    },

    /// A plot names a `projectionType` and carries a mark whose kind cannot
    /// draw through it — see
    /// [`crate::vocab::MarkKind::draws_through_a_projection`].
    ///
    /// The plot's axes are in the projection's planar units, so this mark's raw
    /// column numbers would land somewhere arbitrary on them: a second
    /// coordinate system drawn over the first, which reads as a picture rather
    /// than as an error. **The mark is not drawn**, and this is what says so.
    MarkCannotProject {
        /// The mark kind's wire name.
        mark: String,
        /// The `projectionType` the plot named.
        projection: String,
    },

    /// A plot names a `projectionType` whose two axes do not invert separately,
    /// and carries an `intervalX` / `intervalY` / `intervalXY` interactor.
    ///
    /// A rectangle swept in pixels has a rectangle of longitudes and latitudes
    /// behind it when the planar `u` depends on the longitude alone and the
    /// planar `v` on the latitude alone, and not otherwise — see
    /// [`crate::layout::ResolvedProjection::axes_invert_separately`], enumerated
    /// by `four_of_mosaics_names_invert_per_axis`. Under a
    /// conic or an azimuthal it does not, so the `column BETWEEN lo AND hi`
    /// clause the brush would build names bounds the reader never swept.
    /// **The interactor is not installed**, and this is what says so.
    IntervalBrushUnderCurvedProjection {
        /// The interactor kind's wire name.
        interactor: String,
        /// The `projectionType` the plot named.
        projection: String,
    },

    /// A mark carried an option key that **no lowerer and no renderer reads**
    /// — see [`crate::vocab::CONSUMED_MARK_OPTION_KEYS`]. The key is parsed,
    /// held in the AST and serialised back out faithfully, and then dropped:
    /// the drawing it asks for never happens.
    ///
    /// Raised only for marks whose kind is `Implemented`. An unimplemented
    /// mark already carries [`ParseWarning::Unimplemented`], and itemising the
    /// options of something that draws nothing at all is noise, not honesty.
    UnconsumedMarkOption {
        /// The mark kind's wire name (e.g. `barX`).
        mark: String,
        /// The option key, dotted one level for a key nested inside an
        /// ignored map (`sort.limit`).
        key: String,
    },

    /// A mark wrote a `sort:` in a shape no lowerer orders by — see the
    /// private `mark_sort` resolver for each refusal and its reason. The rows
    /// arrive in whatever order the query returned them and any `limit:`
    /// inside the same map is dropped with it.
    ///
    /// Distinct from [`ParseWarning::UnconsumedMarkOption`], which is about a
    /// *key* nothing reads: `sort` is on
    /// [`crate::vocab::CONSUMED_MARK_OPTION_KEYS`], so the key-level check
    /// passes and only the value SHAPE is left to report. The same split
    /// [`ParseWarning::UnconsumedChannelTransform`] makes for a channel.
    ///
    /// Raised only for marks whose kind is `Implemented`, on the same grounds
    /// as [`ParseWarning::UnconsumedMarkOption`].
    UnconsumedSort {
        /// The mark kind's wire name (e.g. `dot`).
        mark: String,
    },

    /// A node declaring `input: slider` over an interval `select:` is missing
    /// one of the four literals the widget cannot be built without — `as:`,
    /// `column:`, `min:`, `max:` — so **no control is drawn for it at all**.
    ///
    /// The drop is deliberate (a range the spec did not declare is refused
    /// rather than guessed at from a domain query), but until this warning it
    /// was also silent: the widget simply did not appear and nothing said why.
    /// Statically decidable in full — all four are literals in the spec text,
    /// so no data is needed to know the control will be missing.
    IntervalSliderIncomplete {
        /// Component path of the slider node, so the author can find it.
        path: String,
        /// The option keys it needs and does not have as literals, in the
        /// order the collector reads them.
        missing: Vec<String>,
    },

    /// A channel the renderer maps carried a single-key **transform** map —
    /// `x: {bin: t}`, `y: {count:}` — that no lowerer computes. The channel is
    /// held in the AST as a plain object, the renderer's channel extraction
    /// finds no column in it, and the mark draws nothing at all.
    ///
    /// Distinct from [`ParseWarning::UnconsumedMarkOption`], which is about a
    /// *key* nothing reads. Here the key is one the renderer very much reads;
    /// it is the *value shape* that has no reader. That is why the key-level
    /// check passes silently and this one is needed: `x` is on
    /// [`crate::vocab::CONSUMED_MARK_OPTION_KEYS`], so an unconsumed transform
    /// sitting on it was the one degradation that cost a whole frame and said
    /// nothing.
    UnconsumedChannelTransform {
        /// The channel the transform sat on (e.g. `x`).
        channel: String,
        /// The transform key as written (e.g. `bin`, `count`).
        transform: String,
    },

    /// A binned mark's `fill`/`stroke` named a CSS colour keyword that is ALSO
    /// a column of the inline source the mark reads — `fill: gold` over rows
    /// with a `gold` column.
    ///
    /// **Advisory only — nothing about the render changes.** The colour reading
    /// stands and the histogram lifts, so its bins carry whole-row counts. All
    /// this warning does is tell an author who meant the COLUMN that the spec
    /// does not say so; see `shadowed_colour` for why that is a warning and
    /// not a refusal.
    ///
    /// **It offers no remedy, because there is none.** The obvious one —
    /// `z: {name}` to mean the column — is dead advice: `z` is in
    /// `GROUPING_CHANNEL_FIELDS`, so it refuses the lift, and nothing
    /// downstream reads it either (`brightfield-render`'s `Channel` has no `z`
    /// variant and no `"z"` arm in `from_wire`). A spec that takes the advice
    /// draws a blank frame.
    ///
    /// **The bars are painted the named colour.** `brightfield_render`'s
    /// `ChannelMap::from_mark` binds a colour-channel string this module
    /// classifies with [`is_colour_literal`] as constant ink rather than as a
    /// column name, and `resolve_colour` returns it. The message said the
    /// opposite until the keyword table landed, which was true when written and
    /// is the reason this paragraph exists rather than a bare statement.
    ///
    /// So the only thing the author loses is the SPLIT, and that is all the
    /// message now claims.
    ///
    /// Only ever raised where the shadow is provable — see
    /// `inline_source_columns`. A `file:` or `query:` source's schema is not
    /// in the document, so the same collision there stays silent.
    ColourNameShadowsColumn {
        /// The channel it sat on (`fill` or `stroke`).
        field: String,
        /// The name that is both a colour and a column.
        name: String,
        /// The data source that has a column by that name.
        source: String,
    },

    /// A plot's categorical colour scale has more categories than the palette
    /// has colours, so the categories past the palette's next-to-last colour
    /// share its last one and the legend names them together as "Other".
    ///
    /// Raised by composition, which is where the categories the data holds are
    /// known. Not raised when the plot writes its own `colorRange`: those colours
    /// are the author's choice.
    ColoursRepeat {
        /// How many categories the colour scale has.
        categories: usize,
        /// How many colours the palette has.
        palette: usize,
    },

    /// A mark had rows to draw and laid down no ink: a plot with axes and no
    /// bars, cells or points in it, which says nothing about why unless this
    /// does.
    ///
    /// Raised by composition, which is where the scales the rows were placed
    /// against are known. A mark with no rows is not raised: an empty table is
    /// a plot with nothing in it, and the picture says so.
    MarkDrewNothing {
        /// The mark's name (`barY`, `cell`).
        mark: String,
        /// Why, in words: what the mark needed that its rows or its scales did
        /// not give it.
        reason: String,
    },
}

/// The words after the palette's size in the colours-repeat note, which a
/// reader of diagnostics finds the note by.
pub const COLOURS_REPEAT_MARK: &str = " colours, so the last ";

impl fmt::Display for ParseWarning {
    /// One honest line per warning — what was seen and what it cost.
    ///
    /// This exists because a warning nobody can read is a warning nobody
    /// receives: the window renders these strings, and a `{:?}` dump of a
    /// struct variant is not something to put in front of a person.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOption { path, key } => {
                write!(f, "unknown option `{key}` at {path} — ignored")
            }
            Self::Unimplemented {
                name,
                surface,
                status,
            } => write!(
                f,
                "{} `{name}` is {status} — it parses but does not render",
                surface.label()
            ),
            Self::VersionMismatch {
                declared,
                supported,
            } => write!(
                f,
                "spec declares Mosaic version {declared}; this build targets {supported}"
            ),
            Self::DeadParam { name } => {
                write!(f, "param `{name}` has no subscribers — nothing reads it")
            }
            Self::ParamTypeMismatch {
                param,
                expected,
                widget_kind,
            } => write!(
                f,
                "input `{widget_kind}` writes to param `{param}`, declared {expected}"
            ),
            Self::InteractorBindingMissing { name } => write!(
                f,
                "interactor binds `{name}`, which no `params:` entry declares"
            ),
            Self::InteractorBindingNonSelection { name } => write!(
                f,
                "interactor binds `{name}`, which is declared a value, not a selection"
            ),
            Self::LegendBindingMissing { name } => write!(
                f,
                "legend binds `{name}`, which no `params:` entry declares — legend stays display-only"
            ),
            Self::LegendBindingNonSelection { name } => write!(
                f,
                "legend binds `{name}`, which is declared a value, not a selection — legend stays display-only"
            ),
            Self::UnknownAggregate { field, name } => write!(
                f,
                "channel `{field}` names aggregate `{name}`, which is not a known aggregate — channel degrades"
            ),
            Self::LegendBindingNonCrossfilter { name, resolution } => write!(
                f,
                "legend binds `{name}`, resolved `{resolution}` rather than crossfilter — legend stays display-only"
            ),
            Self::NonNumericInset { attribute } => write!(
                f,
                "plot attribute `{attribute}` is not a number — inset falls back to the default"
            ),
            Self::HighlightBindingMissing { name } => write!(
                f,
                "highlight reads `{name}`, which is neither declared nor bound — highlight stays inert"
            ),
            Self::HighlightBindingNonSelection { name } => write!(
                f,
                "highlight reads `{name}`, which is declared a value, not a selection — highlight stays inert"
            ),
            Self::HighlightOnAggregate { selection, mark } => write!(
                f,
                "highlight on `{selection}` sits over aggregating mark `{mark}` — highlight is guarded off"
            ),
            Self::HighlightOnNonAdditiveAggregate {
                selection,
                mark,
                aggregate,
            } => write!(
                f,
                "highlight on `{selection}` is withheld on `{mark}` aggregating with `{aggregate}`: part-of-whole bars require `count` or `sum`"
            ),
            Self::NonStringLabel { attribute } => write!(
                f,
                "plot attribute `{attribute}` is not a string — the label falls back to its derived form"
            ),
            Self::InvalidTickCount { attribute } => write!(
                f,
                "plot attribute `{attribute}` is not a whole number from 1 to {} — ticks fall back to the default count",
                crate::layout::MAX_TICK_COUNT
            ),
            Self::InvalidGridSwitch { attribute } => write!(
                f,
                "plot attribute `{attribute}` is not `true` or `false` — the key is ignored and gridlines draw as they do without it"
            ),
            Self::InvalidAxisEndSwitch { attribute } => write!(
                f,
                "plot attribute `{attribute}` is not `true` or `false` — the key is ignored and the axis starts and ends as it does without it"
            ),
            Self::InvalidAxisReverseSwitch { attribute } => write!(
                f,
                "plot attribute `{attribute}` is not `true` or `false` — the key is ignored and the axis runs the way it does without it"
            ),
            Self::InvalidRegionsSwitch { value } => write!(
                f,
                "plot attribute `regions: {value}` is not `regions: off` — the key is ignored and the plot's regions draw as they do without it"
            ),
            Self::RegionsOnPlotDefaults { value } => write!(
                f,
                "`regions: {value}` under `plotDefaults:` is ignored — `regions` belongs on a plot, written there as `regions: off`"
            ),
            Self::UnreadAxisAttribute { attribute, plot } => match plot {
                Some(plot) => write!(
                    f,
                    "plot {plot} sets `{attribute}`, an axis attribute this build does not read — the plot draws without it"
                ),
                None => write!(
                    f,
                    "`plotDefaults` sets `{attribute}`, an axis attribute this build does not read — each plot draws without it"
                ),
            },
            Self::InvalidTickFormat { attribute, value } => write!(
                f,
                "plot attribute `{attribute}` is `{value}`, which is neither a number format nor a date format — ticks draw their default text"
            ),
            Self::UnreadDateDirective {
                attribute,
                value,
                directive,
            } => write!(
                f,
                "plot attribute `{attribute}` is `{value}`, and `{directive}` in it is not a date directive this build reads — ticks draw their default text"
            ),
            Self::TickFormatOnWrongAxis {
                attribute,
                value,
                format,
                axis,
            } => write!(
                f,
                "plot attribute `{attribute}` is `{value}`, a {format} format on a {axis} axis — ticks draw their default text"
            ),
            Self::AxisAttributeOnWrongAxis {
                attribute,
                plot,
                axis,
            } => write!(
                f,
                "plot {plot} sets `{attribute}`, which changes nothing on a {axis} axis — the plot draws as it does without it"
            ),
            Self::UnreadAxisEnds {
                attribute,
                value,
                plot,
            } => write!(
                f,
                "plot {plot} sets `{attribute}: {value}`, which is not two numbers with the low end first, nor a list of categories on an axis of names — the axis draws the ends its rows give"
            ),
            Self::AxisEndsOnFixedAxis { attribute, plot } => write!(
                f,
                "plot {plot} sets `{attribute}`, which changes nothing on an axis with fixed ends — the axis keeps the ends the file wrote"
            ),
            Self::AxisEndsThroughZeroOnLog {
                attribute,
                value,
                plot,
            } => write!(
                f,
                "plot {plot} sets `{attribute}: {value}`, which a log axis cannot draw because it does not reach zero — the axis runs over its rows"
            ),
            Self::AxisAttributeUnderProjection { attribute, plot } => write!(
                f,
                "plot {plot} sets `{attribute}`, which changes nothing on a plot with a map projection — the plot draws as it does without it"
            ),
            Self::UnreadColourKey { attribute, value } => write!(
                f,
                "plot attribute `{attribute}` is `{value}`, which this build does not draw — the plot draws its default colours"
            ),
            Self::UndrawnScale {
                attribute,
                value,
                plot,
                banded,
            } => write!(
                f,
                "plot {plot} sets `{attribute}: {value}`, a scale this build does not draw — the axis draws {}",
                if *banded { "as bands" } else { "linear" }
            ),
            Self::UnknownProjection { value } => write!(
                f,
                "projection `{value}` is not supported — the plot draws unprojected"
            ),
            Self::AspectRatioWithProjection { mark } => write!(
                f,
                "mark `{mark}` sets `aspectRatio` on a plot with a `projectionType` — the projection decides the frame and `aspectRatio` is dropped"
            ),
            Self::MarkCannotProject { mark, projection } => write!(
                f,
                "mark `{mark}` cannot draw through the plot's `{projection}` projection — it is not drawn, because its coordinates are not in the units the plot's axes are in"
            ),
            Self::IntervalBrushUnderCurvedProjection {
                interactor,
                projection,
            } => write!(
                f,
                "`{interactor}` cannot filter under the plot's `{projection}` projection — the axes do not invert separately, so no interval brush is installed"
            ),
            Self::UnconsumedMarkOption { mark, key } => write!(
                f,
                "mark `{mark}` sets `{key}`, which nothing in the render path reads — it has no effect"
            ),
            // The key IS read, so the line has to say that it is the SHAPE
            // that was refused — an author told "`sort` has no effect" would
            // go looking for the missing reader rather than at what they
            // wrote. It names the `limit:` too, for the reason the nested
            // `sort.limit` line did before this warning replaced it.
            Self::UnconsumedSort { mark } => write!(
                f,
                "mark `{mark}` asks for a `sort:` brightfield does not compute — the rows keep \
                 the order the query returned them in, and a `limit:` written beside it is \
                 dropped with it"
            ),
            // "no literal", not "no value". A slider may well declare
            // `min: $lo`, and telling its author they declared no `min:` sends
            // them looking for a line that is already there. The rail needs the
            // ends as numbers it can draw against; a param reference is a value
            // the spec has and this control cannot use.
            Self::IntervalSliderIncomplete { path, missing } => write!(
                f,
                "interval slider at {path} gives no literal {} — no control is drawn for it",
                missing
                    .iter()
                    .map(|k| format!("`{k}:`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            // Says the cost, not just the fact. `x: {bin: t}` does not degrade
            // the mark, it empties it — and the author is looking at a blank
            // frame, so the line has to account for the whole blank frame or
            // they will keep looking elsewhere.
            Self::UnconsumedChannelTransform { channel, transform } => write!(
                f,
                "channel `{channel}` asks for `{transform}`, which brightfield does not compute — \
                 the channel resolves to nothing and the mark draws no ink"
            ),
            // States the reading and the ONE thing the author does not get,
            // and stops. No remedy is offered; the variant doc says why.
            //
            // It said "and the bars stay the default colour" too, until
            // brightfield learned to resolve CSS keywords. That clause is now
            // false — the bars ARE the named colour — and a warning that
            // overstates the cost sends an author looking for a second problem
            // that is not there.
            Self::ColourNameShadowsColumn {
                field,
                name,
                source,
            } => write!(
                f,
                "`{field}: {name}` names a CSS colour and also a column of `{source}` — it is \
                 read as a colour constant, the same as Mosaic, so each bin counts every row in \
                 it rather than splitting by `{name}`. Brightfield cannot group a binned rect \
                 yet, so that split is not available from this spec"
            ),
            Self::ColoursRepeat {
                categories,
                palette,
            } => write!(
                f,
                "{categories} series share {palette}{COLOURS_REPEAT_MARK}{} are drawn as one \
                 \"Other\"; highlight the series that matter or split the chart",
                categories + 1 - palette
            ),
            Self::MarkDrewNothing { mark, reason } => {
                write!(f, "`{mark}` drew nothing: {reason}")
            }
        }
    }
}

/// Result of a successful parse.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParseOutput {
    /// The parsed Spec.
    pub spec: Spec,
    /// Non-fatal observations.
    pub warnings: Vec<ParseWarning>,
    /// The parent directory of the source file, if parsed from a path.
    /// `None` when parsed from a string. Used by the SQL emitter to resolve
    /// relative `file:` paths against the spec's location.
    pub base_dir: Option<std::path::PathBuf>,
}

/// Parse a Mosaic spec from source text.
///
/// # Errors
/// Returns [`ParseError::YamlSyntax`] / [`ParseError::JsonSyntax`] if the
/// input is not a well-formed document in the declared format;
/// [`ParseError::UnknownName`] for vocabulary not in the registry; and
/// various [`ParseError::SchemaViolation`] / [`ParseError::MalformedDataDef`]
/// / [`ParseError::MalformedParamDef`] variants for structural failures; and
/// [`ParseError::PlotFrame`] for a plot whose size or margins leave it no data
/// area.
pub fn parse_spec(source: &str, format: Format) -> Result<ParseOutput, ParseError> {
    let value: serde_yaml::Value = match format {
        Format::Yaml => serde_yaml::from_str(source).map_err(|e| ParseError::YamlSyntax {
            msg: e.to_string(),
            span: e.location().map(|l| SourceSpan::point(l.index())),
        })?,
        Format::Json => {
            // Route JSON through serde_json first to get JSON-shaped error messages,
            // then convert into a serde_yaml::Value for unified walking.
            let jv: serde_json::Value =
                serde_json::from_str(source).map_err(|e| ParseError::JsonSyntax {
                    msg: e.to_string(),
                    span: None,
                })?;
            json_to_yaml_value(&jv)
        }
    };

    let mut walker = Walker::default();
    let spec = walker.walk_spec(&value)?;
    refuse_unframed_plots(&spec)?;
    Ok(ParseOutput {
        spec,
        warnings: walker.warnings,
        base_dir: None,
    })
}

/// Parse a Mosaic spec from a path. Format is sniffed from the extension
/// (`.yaml` / `.yml` → YAML; `.json` → JSON).
///
/// # Errors
/// Returns [`ParseError::UnknownFormat`] for unrecognised extensions,
/// [`ParseError::Io`] for read failures, or any error from [`parse_spec`].
pub fn parse_spec_path(path: impl AsRef<Path>) -> Result<ParseOutput, ParseError> {
    let path = path.as_ref();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format = match ext.as_str() {
        "yaml" | "yml" => Format::Yaml,
        "json" => Format::Json,
        other => {
            return Err(ParseError::UnknownFormat {
                ext: other.to_string(),
            })
        }
    };
    let source = std::fs::read_to_string(path)?;
    let mut output = parse_spec(&source, format)?;
    output.base_dir = path.parent().map(std::path::Path::to_path_buf);
    Ok(output)
}

/// Refuse the first plot, in component-path order, whose frame leaves it no
/// data area — see [`crate::layout::plot_frame_fault`]. The plots judged are
/// the ones the composition places ([`crate::layout::collect_plot_nodes`]), so
/// the path in the diagnostic is the path a caller would find the plot at.
fn refuse_unframed_plots(spec: &Spec) -> Result<(), ParseError> {
    for (path, plot) in crate::layout::collect_plot_nodes(spec) {
        if let Some(fault) = crate::layout::plot_frame_fault(plot) {
            return Err(ParseError::PlotFrame {
                plot: crate::layout::plot_label(&path, plot),
                fault: Box::new(fault),
                span: None,
            });
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Walker: Value → typed AST
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Walker {
    warnings: Vec<ParseWarning>,
    /// Column names per INLINE data source — the only schema a spec carries in
    /// itself. Harvested from the raw document before anything is walked,
    /// because YAML key order is the author's and `plot:` may precede `data:`.
    /// See `inline_source_columns`.
    inline_columns: InlineColumns,
    /// `plotDefaults:` — set on `self`, in addition to the `Spec` being
    /// built, so `walk_plot` can read it: the per-key loop over the root
    /// map in `walk_spec` finishes before `walk_component` walks into any
    /// plot, regardless of where `plotDefaults:` sits in the file, so this
    /// is fully populated (or left empty) by the time a plot is walked.
    plot_defaults: PlotDefaults,
    /// The component path of the node being walked, one segment per level:
    /// `root`, then `vconcat[i]` / `hconcat[i]`. Joined with `/` it is the path
    /// [`crate::layout::collect_plot_nodes`] gives the same plot, so a warning
    /// that names a plot names it where a caller would find it.
    component_path: Vec<String>,
    /// Whether the plot being walked holds a `geo` mark, set by `walk_plot`
    /// before it walks the plot's items. A `select: toggle` there is a click
    /// on a shape, which this build draws; on any other plot it is not.
    in_geo_plot: bool,
}

impl Walker {
    fn walk_spec(&mut self, v: &serde_yaml::Value) -> Result<Spec, ParseError> {
        let map = match v {
            serde_yaml::Value::Null => return Ok(Spec::default()),
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: String::new(),
                    detail: "root must be a mapping".into(),
                    span: None,
                })
            }
        };

        // Before the walk, not during it: a mark's colour/column disambiguation
        // needs the schema of a source that may be declared further down the
        // file than the mark that reads it.
        self.inline_columns = inline_source_columns(map);

        let mut spec = Spec::default();
        let mut root_map = serde_yaml::Mapping::new();

        for (k, val) in map {
            let key = match k.as_str() {
                Some(s) => s,
                None => continue,
            };
            match key {
                "meta" => spec.meta = Some(self.walk_meta(val)?),
                "data" => spec.data = self.walk_data_block(val)?,
                "params" => spec.params = self.walk_params_block(val)?,
                "config" => spec.config = Config(self.walk_open_map(val, "config")?),
                "plotDefaults" => {
                    let defaults = PlotDefaults(self.walk_open_map(val, "plotDefaults")?);
                    // A default is merged into each plot AFTER `walk_plot`'s own
                    // per-attribute checks, so a malformed attribute written
                    // here would reach the plots that inherit it and be dropped
                    // without a word. Name it once, where it is declared.
                    for key in PLOT_LABEL_KEYS {
                        if defaults.get(key).is_some_and(|v| {
                            !matches!(
                                v,
                                SpecValue::String(_) | SpecValue::Null | SpecValue::Param(_)
                            )
                        }) {
                            self.warnings.push(ParseWarning::NonStringLabel {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for key in PLOT_TICK_COUNT_KEYS {
                        if defaults
                            .get(key)
                            .is_some_and(|v| !is_tick_count_or_deferred(v))
                        {
                            self.warnings.push(ParseWarning::InvalidTickCount {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for key in PLOT_TICK_FORMAT_KEYS {
                        if let Some(v) = defaults.get(key) {
                            self.warn_tick_format(key, v);
                        }
                    }
                    for key in PLOT_COLOUR_KEYS {
                        if let Some(v) = defaults.get(key) {
                            self.warn_colour_key(key, v);
                        }
                    }
                    for key in PLOT_GRID_KEYS {
                        if defaults
                            .get(key)
                            .is_some_and(|v| !is_grid_switch_or_deferred(v))
                        {
                            self.warnings.push(ParseWarning::InvalidGridSwitch {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for key in PLOT_AXIS_END_KEYS {
                        if defaults
                            .get(key)
                            .is_some_and(|v| !is_axis_end_switch_or_deferred(v))
                        {
                            self.warnings.push(ParseWarning::InvalidAxisEndSwitch {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    for key in PLOT_AXIS_REVERSE_KEYS {
                        if defaults
                            .get(key)
                            .is_some_and(|v| !is_axis_reverse_switch_or_deferred(v))
                        {
                            self.warnings.push(ParseWarning::InvalidAxisReverseSwitch {
                                attribute: key.to_string(),
                            });
                        }
                    }
                    // `regions` is a plot's own key, so it is named and kept
                    // out of the bag each plot fills its unset keys from; the
                    // spec's own `plotDefaults:` keeps it as written.
                    let mut inherited = defaults.clone();
                    if let Some(v) = inherited.0.shift_remove(REGIONS_KEY) {
                        self.warnings.push(ParseWarning::RegionsOnPlotDefaults {
                            value: written_value_text(&v),
                        });
                    }
                    // An axis attribute no resolver reads is named here, once,
                    // for the same reason: each plot that inherits it would
                    // otherwise drop it in silence.
                    for attribute in crate::axis_vocabulary::unread_axis_entries(
                        defaults.iter().map(|(key, value)| (key.as_str(), value)),
                        crate::axis_vocabulary::SCHEMA_AXIS_ATTRIBUTES,
                    ) {
                        self.warnings.push(ParseWarning::UnreadAxisAttribute {
                            attribute: attribute.to_string(),
                            plot: None,
                        });
                    }
                    self.plot_defaults = inherited;
                    spec.plot_defaults = defaults;
                }
                _ => {
                    // Anything else is a root-level component key (plot, vconcat,
                    // hconcat, hspace, vspace, legend, or a mark discriminator).
                    root_map.insert(k.clone(), val.clone());
                }
            }
        }

        if !root_map.is_empty() {
            let root_value = serde_yaml::Value::Mapping(root_map);
            self.component_path.push("root".to_string());
            spec.root = Some(self.walk_component(&root_value)?);
            self.component_path.pop();
        }

        // Version mismatch warning (major.minor only).
        if let Some(meta) = &spec.meta {
            if let Some(declared) = &meta.version {
                if !version_matches(declared) {
                    self.warnings.push(ParseWarning::VersionMismatch {
                        declared: declared.clone(),
                        supported: crate::SUPPORTED_MOSAIC_VERSION,
                    });
                }
            }
        }

        Ok(spec)
    }

    fn walk_meta(&mut self, v: &serde_yaml::Value) -> Result<Meta, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "meta".into(),
                    detail: "meta must be a mapping".into(),
                    span: None,
                })
            }
        };
        let mut meta = Meta::default();
        for (k, val) in map {
            let key = k.as_str().unwrap_or("");
            match key {
                "title" => meta.title = val.as_str().map(str::to_string),
                "description" => meta.description = val.as_str().map(str::to_string),
                "version" => meta.version = val.as_str().map(str::to_string),
                other => {
                    // Detour 2026-04-20: Corpus totality evidence (20/54 files
                    // declare `meta.credit`; one uses `meta.descriptions`)
                    // forced narrowing meta strictness further. We accept
                    // unknown meta keys as a non-fatal warning rather than
                    // fail the corpus. Typed accessors remain for
                    // title/description/version.
                    self.warnings.push(ParseWarning::UnknownOption {
                        path: "meta".into(),
                        key: other.to_string(),
                    });
                }
            }
            // Strict-context $param detection on string fields (applies to
            // both typed and unknown scalar fields under meta).
            if let Some(s) = val.as_str() {
                if let Some(name) = dollar_ident(s) {
                    return Err(ParseError::StrictContextUnresolvedRef {
                        field_path: format!("meta.{key}"),
                        name: name.to_string(),
                        span: None,
                    });
                }
            }
        }
        Ok(meta)
    }

    fn walk_open_map(
        &mut self,
        v: &serde_yaml::Value,
        head: &str,
    ) -> Result<IndexMap<String, SpecValue>, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: head.into(),
                    detail: format!("{head} must be a mapping"),
                    span: None,
                })
            }
        };
        let mut out = IndexMap::new();
        for (k, val) in map {
            let key = k
                .as_str()
                .ok_or_else(|| ParseError::SchemaViolation {
                    path: head.into(),
                    detail: "non-string key".into(),
                    span: None,
                })?
                .to_string();
            // Strict $param detection on scalar string fields under open heads
            // (constraint #4e still says strict-context detection fires on
            // string-typed fields under meta/config/plotDefaults).
            if let Some(s) = val.as_str() {
                if let Some(name) = dollar_ident(s) {
                    return Err(ParseError::StrictContextUnresolvedRef {
                        field_path: format!("{head}.{key}"),
                        name: name.to_string(),
                        span: None,
                    });
                }
            }
            out.insert(key, self.spec_value(val));
        }
        Ok(out)
    }

    fn walk_data_block(
        &mut self,
        v: &serde_yaml::Value,
    ) -> Result<IndexMap<String, DataSource>, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "data".into(),
                    detail: "data must be a mapping".into(),
                    span: None,
                })
            }
        };
        let mut out = IndexMap::new();
        for (k, val) in map {
            let name = k
                .as_str()
                .ok_or_else(|| ParseError::MalformedDataDef {
                    span: None,
                    detail: "non-string data source name".into(),
                })?
                .to_string();
            out.insert(name, self.walk_data_source(val)?);
        }
        Ok(out)
    }

    fn walk_data_source(&mut self, v: &serde_yaml::Value) -> Result<DataSource, ParseError> {
        match v {
            serde_yaml::Value::String(s) => Ok(DataSource {
                kind: DataSourceKind::Shorthand(s.clone()),
                extras: IndexMap::new(),
            }),
            serde_yaml::Value::Sequence(seq) => Ok(DataSource {
                kind: DataSourceKind::InlineRows(seq.iter().map(|x| self.spec_value(x)).collect()),
                extras: IndexMap::new(),
            }),
            serde_yaml::Value::Mapping(m) => {
                let mut extras = IndexMap::new();
                let mut kind: Option<DataSourceKind> = None;
                for (k, val) in m {
                    let key = k.as_str().unwrap_or("").to_string();
                    match key.as_str() {
                        "file" => {
                            if let Some(s) = val.as_str() {
                                kind = Some(DataSourceKind::File(s.to_string()));
                            } else {
                                return Err(ParseError::MalformedDataDef {
                                    span: None,
                                    detail: "data.file must be a string".into(),
                                });
                            }
                        }
                        "query" => {
                            let s = match val {
                                serde_yaml::Value::String(s) => s.clone(),
                                _ => {
                                    return Err(ParseError::MalformedDataDef {
                                        span: None,
                                        detail: "data.query must be a string".into(),
                                    })
                                }
                            };
                            kind = Some(DataSourceKind::Query(s));
                        }
                        "type" => {
                            if let Some(s) = val.as_str() {
                                kind.get_or_insert(DataSourceKind::Typed(s.to_string()));
                                extras.insert(key, self.spec_value(val));
                            }
                        }
                        _ => {
                            extras.insert(key, self.spec_value(val));
                        }
                    }
                }
                Ok(DataSource {
                    kind: kind.unwrap_or(DataSourceKind::Opaque),
                    extras,
                })
            }
            _ => Err(ParseError::MalformedDataDef {
                span: None,
                detail: "data source must be a string, array, or mapping".into(),
            }),
        }
    }

    fn walk_params_block(
        &mut self,
        v: &serde_yaml::Value,
    ) -> Result<IndexMap<String, ParamNode>, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "params".into(),
                    detail: "params must be a mapping".into(),
                    span: None,
                })
            }
        };
        let mut out = IndexMap::new();
        for (k, val) in map {
            let name = k
                .as_str()
                .ok_or_else(|| ParseError::MalformedParamDef {
                    name: String::new(),
                    span: None,
                    detail: "non-string param name".into(),
                })?
                .to_string();
            out.insert(name.clone(), self.walk_param(&name, val)?);
        }
        Ok(out)
    }

    fn walk_param(&mut self, name: &str, v: &serde_yaml::Value) -> Result<ParamNode, ParseError> {
        if let serde_yaml::Value::Mapping(m) = v {
            if let Some(sel) = m.get(serde_yaml::Value::String("select".into())) {
                let resolution_name =
                    sel.as_str().ok_or_else(|| ParseError::MalformedParamDef {
                        name: name.to_string(),
                        span: None,
                        detail: "select must be a string resolution name".into(),
                    })?;
                let (kind, status) = match SelectionResolution::from_wire(resolution_name) {
                    Some(k) => (k, k.status()),
                    None => {
                        return Err(ParseError::UnknownName {
                            name: resolution_name.to_string(),
                            surface: NameSurface::Interactor,
                            span: None,
                        });
                    }
                };
                let mut options = IndexMap::new();
                for (k, val) in m {
                    let key = k.as_str().unwrap_or("").to_string();
                    if key == "select" {
                        continue;
                    }
                    options.insert(key, self.spec_value(val));
                }
                return Ok(ParamNode::Selection(SelectionNode {
                    select: kind,
                    status,
                    options,
                }));
            }
        }
        Ok(ParamNode::Value(self.spec_value(v)))
    }

    fn walk_component(&mut self, v: &serde_yaml::Value) -> Result<Component, ParseError> {
        let map = match v {
            serde_yaml::Value::Mapping(m) => m,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "<component>".into(),
                    detail: "component must be a mapping".into(),
                    span: None,
                })
            }
        };

        // Discriminator precedence per Mosaic: plot | vconcat | hconcat |
        // hspace | vspace | legend | mark | select (interactor) | input.
        let has = |k: &str| -> Option<&serde_yaml::Value> {
            map.get(serde_yaml::Value::String(k.into()))
        };

        if let Some(items) = has("plot") {
            return Ok(Component::Plot(self.walk_plot(items, map)?));
        }
        if let Some(items) = has("vconcat") {
            return Ok(Component::VConcat(self.walk_concat(items, map, "vconcat")?));
        }
        if let Some(items) = has("hconcat") {
            return Ok(Component::HConcat(self.walk_concat(items, map, "hconcat")?));
        }
        if let Some(val) = has("hspace") {
            return Ok(Component::HSpace(SpaceNode {
                value: self.spec_value(val),
            }));
        }
        if let Some(val) = has("vspace") {
            return Ok(Component::VSpace(SpaceNode {
                value: self.spec_value(val),
            }));
        }
        if let Some(channel_val) = has("legend") {
            return Ok(Component::Legend(self.walk_legend(channel_val, map)?));
        }
        if let Some(mark_name) = has("mark") {
            return Ok(Component::Mark(self.walk_mark(mark_name, map)?));
        }
        if let Some(select_name) = has("select") {
            return Ok(Component::Interactor(
                self.walk_interactor(select_name, map)?,
            ));
        }
        if let Some(input_name) = has("input") {
            return Ok(Component::Input(self.walk_input(input_name, map)?));
        }

        Err(ParseError::SchemaViolation {
            path: "<component>".into(),
            detail: "no recognised discriminator (plot, vconcat, hconcat, hspace, vspace, legend, mark, select, input)".into(),
            span: None,
        })
    }

    fn walk_plot(
        &mut self,
        items: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<PlotNode, ParseError> {
        let seq = match items {
            serde_yaml::Value::Sequence(s) => s,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "plot".into(),
                    detail: "plot must be a sequence".into(),
                    span: None,
                })
            }
        };
        let has_geo = seq.iter().any(|item| {
            item.get("mark").and_then(serde_yaml::Value::as_str) == Some(MarkKind::Geo.wire_name())
        });
        let outer_geo = std::mem::replace(&mut self.in_geo_plot, has_geo);
        let mut plot_items = Vec::with_capacity(seq.len());
        for item in seq {
            match self.walk_component(item) {
                Ok(component) => plot_items.push(component),
                Err(e) => {
                    self.in_geo_plot = outer_geo;
                    return Err(e);
                }
            }
        }
        self.in_geo_plot = outer_geo;
        // Plot-level inset attributes (axis-inset round). Distinct
        // from the mark-level `inset*` names in the attribute allowlist — these
        // resolve into positional-scale range insets.
        const PLOT_INSET_KEYS: [&str; 7] = [
            "inset",
            "xInset",
            "yInset",
            "xInsetLeft",
            "xInsetRight",
            "yInsetTop",
            "yInsetBottom",
        ];
        let mut attributes = IndexMap::new();
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "plot" {
                continue;
            }
            let value = self.spec_value(val);
            // A non-numeric inset value degrades to "absent" for range
            // insetting; name it so the author sees the typo. A lifted `$param`
            // is an intentional (recorded) deferral, not a typo — don't warn.
            if PLOT_INSET_KEYS.contains(&key.as_str())
                && !matches!(
                    value,
                    SpecValue::Integer(_) | SpecValue::Float(_) | SpecValue::Param(_)
                )
            {
                self.warnings.push(ParseWarning::NonNumericInset {
                    attribute: key.clone(),
                });
            }
            // A plot-level axis, colour-legend, or plot title attribute. A valid
            // label is a string (override), or `null` / `""` (suppress); a
            // lifted `$param` is a recorded deferral. Anything else (number,
            // boolean, …) degrades to the derived title — name it so the author
            // sees the typo rather than silently losing the label.
            if PLOT_LABEL_KEYS.contains(&key.as_str())
                && !matches!(
                    value,
                    SpecValue::String(_) | SpecValue::Null | SpecValue::Param(_)
                )
            {
                self.warnings.push(ParseWarning::NonStringLabel {
                    attribute: key.clone(),
                });
            }
            // A plot-level tick-count attribute (`xTicks`, `yTicks`) that is
            // not a literal whole number above zero degrades to the axis's
            // default tick count; name it so the author sees the typo. A
            // lifted `$param` is a recorded deferral, not a typo — don't warn,
            // mirroring the inset and label checks above.
            if PLOT_TICK_COUNT_KEYS.contains(&key.as_str()) && !is_tick_count_or_deferred(&value) {
                self.warnings.push(ParseWarning::InvalidTickCount {
                    attribute: key.clone(),
                });
            }
            // A plot-level tick-format attribute (`xTickFormat`, `yTickFormat`)
            // that is no number format and no date format, or a date format with
            // a directive this build does not read, degrades to the axis's
            // default tick text; name it, with what was written. A `$param` and
            // `null` are deferrals, not typos.
            if PLOT_TICK_FORMAT_KEYS.contains(&key.as_str()) {
                self.warn_tick_format(&key, &value);
            }
            // A plot-level colour attribute (`colorScheme`, `colorScale`,
            // `colorPivot`, `colorReverse`, `colorN`) this build cannot draw is
            // drawn as if it were absent; name it, with what was written. A
            // `$param` and `null` are deferrals, not typos.
            if PLOT_COLOUR_KEYS.contains(&key.as_str()) {
                self.warn_colour_key(&key, &value);
            }
            // `log` and `quantile` are drawn by a dot or a geo mark only; a plot
            // whose marks are others (a raster, a heatmap, a cell, a hexbin) keeps
            // its linear ramp, so name the value there as before it was drawn.
            if key == "colorScale"
                && matches!(&value, SpecValue::String(name) if name == "log" || name == "quantile")
            {
                let marks: Vec<MarkKind> = plot_items
                    .iter()
                    .filter_map(|c| match c {
                        Component::Mark(m) => Some(m.kind),
                        _ => None,
                    })
                    .collect();
                let draws = marks.iter().any(|k| {
                    matches!(
                        k,
                        MarkKind::Dot
                            | MarkKind::DotX
                            | MarkKind::DotY
                            | MarkKind::Circle
                            | MarkKind::Geo
                    )
                });
                if !marks.is_empty() && !draws {
                    self.warnings.push(ParseWarning::UnreadColourKey {
                        attribute: key.clone(),
                        value: written_value_text(&value),
                    });
                }
            }
            // A plot-level gridline attribute (`grid`, `xGrid`, `yGrid`) that is
            // no literal `true` or `false` is ignored and the plot draws its
            // default gridlines; name it so the author sees the typo. A lifted
            // `$param` is a recorded deferral, not a typo — don't warn.
            if PLOT_GRID_KEYS.contains(&key.as_str()) && !is_grid_switch_or_deferred(&value) {
                self.warnings.push(ParseWarning::InvalidGridSwitch {
                    attribute: key.clone(),
                });
            }
            // A plot-level axis-end attribute (`xZero`, `xNice`, `yZero`,
            // `yNice`) that is no literal `true` or `false` is ignored and the
            // axis starts and ends where it does without it; name it so the
            // author sees the typo. A lifted `$param` is a recorded deferral,
            // not a typo — don't warn.
            if PLOT_AXIS_END_KEYS.contains(&key.as_str()) && !is_axis_end_switch_or_deferred(&value)
            {
                self.warnings.push(ParseWarning::InvalidAxisEndSwitch {
                    attribute: key.clone(),
                });
            }
            // A plot-level axis-reverse attribute (`xReverse`, `yReverse`) that
            // is no literal `true` or `false` is ignored and the axis runs the
            // way it does without it; name it so the author sees the typo. A
            // lifted `$param` is a recorded deferral, not a typo — don't warn.
            if PLOT_AXIS_REVERSE_KEYS.contains(&key.as_str())
                && !is_axis_reverse_switch_or_deferred(&value)
            {
                self.warnings.push(ParseWarning::InvalidAxisReverseSwitch {
                    attribute: key.clone(),
                });
            }
            // A plot-level `projectionType` that names a projection v1 can't
            // render (or a non-string value) is not drawn through: a `geo` mark
            // falls back to the default equirectangular fit and a `dot` mark to
            // an unprojected scatter — name it so the author sees the
            // unsupported projection. A lifted `$param` is a recorded deferral.
            if key == "projectionType" {
                self.warn_unknown_projection(&value);
            }
            if key == REGIONS_KEY {
                self.warn_regions_switch(&value);
            }
            attributes.insert(key, value);
        }
        // The axis attributes this plot sets itself and no resolver reads,
        // taken before `plotDefaults:` fills in the rest: an inherited key was
        // named once, under `plotDefaults:`, and is not named again here.
        let unread: Vec<String> = crate::axis_vocabulary::unread_axis_entries(
            attributes.iter().map(|(key, value)| (key.as_str(), value)),
            crate::axis_vocabulary::SCHEMA_AXIS_ATTRIBUTES,
        )
        .into_iter()
        .map(str::to_string)
        .collect();
        // `plotDefaults:` fills in whatever this plot left unset — key-agnostic,
        // the whole bag, not a chosen few — so a value already on the plot
        // always wins over the same key's default.
        for (key, value) in self.plot_defaults.iter() {
            attributes
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
        let node = PlotNode {
            items: plot_items,
            attributes,
        };
        if !unread.is_empty() {
            let label = crate::layout::plot_label(&self.component_path.join("/"), &node);
            for attribute in unread {
                self.warnings.push(ParseWarning::UnreadAxisAttribute {
                    attribute,
                    plot: Some(label.clone()),
                });
            }
        }
        self.warn_plot_projection(&node);
        Ok(node)
    }

    /// Name what a plot's `projectionType` costs the items inside it.
    ///
    /// A projection is a PLOT attribute and it replaces the plot's x and y
    /// scales, so it is not a per-mark decision and the marks cannot each answer
    /// it differently. Three consequences, and an author is told about each
    /// rather than shown a picture that quietly means something else:
    ///
    /// - a mark whose kind cannot project ([`MarkKind::draws_through_a_projection`])
    ///   is not drawn, because its degrees would land arbitrarily on axes in the
    ///   projection's planar units;
    /// - a mark asking for `aspectRatio: 1` has already had that question
    ///   answered, better, by the projection;
    /// - an interval brush over a projection whose axes do not invert
    ///   separately is not installed, because its `BETWEEN` bounds would be
    ///   bounds nobody swept.
    ///
    /// Runs over the built [`PlotNode`] rather than over the YAML, so it asks
    /// [`crate::layout::resolve_projection`] — the same function the renderer
    /// asks — instead of re-reading the attribute here.
    fn warn_plot_projection(&mut self, node: &PlotNode) {
        let Some(projection) = crate::layout::resolve_projection(node) else {
            return;
        };
        let name = match node.attributes.get("projectionType") {
            Some(SpecValue::String(s)) => s.clone(),
            _ => String::new(),
        };
        for item in &node.items {
            match item {
                Component::Mark(mark) => {
                    if mark.status != ImplStatus::Implemented {
                        continue;
                    }
                    if !mark.kind.draws_through_a_projection() {
                        self.warnings.push(ParseWarning::MarkCannotProject {
                            mark: mark.kind.wire_name().to_string(),
                            projection: name.clone(),
                        });
                        continue;
                    }
                    let asks_aspect = matches!(
                        mark.options.get("aspectRatio"),
                        Some(ValueOrParamRef::Value(SpecValue::Integer(1)))
                    ) || matches!(
                        mark.options.get("aspectRatio"),
                        Some(ValueOrParamRef::Value(SpecValue::Float(f))) if (*f - 1.0).abs() < f64::EPSILON
                    );
                    if asks_aspect {
                        self.warnings.push(ParseWarning::AspectRatioWithProjection {
                            mark: mark.kind.wire_name().to_string(),
                        });
                    }
                }
                Component::Interactor(interactor) => {
                    let is_interval = matches!(
                        interactor.kind,
                        InteractorKind::IntervalX
                            | InteractorKind::IntervalY
                            | InteractorKind::IntervalXY
                    );
                    if is_interval && !projection.axes_invert_separately() {
                        self.warnings
                            .push(ParseWarning::IntervalBrushUnderCurvedProjection {
                                interactor: interactor.kind.wire_name().to_string(),
                                projection: name.clone(),
                            });
                    }
                }
                _ => {}
            }
        }
    }

    fn walk_concat(
        &mut self,
        items: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
        kind: &str,
    ) -> Result<ConcatNode, ParseError> {
        let seq = match items {
            serde_yaml::Value::Sequence(s) => s,
            _ => {
                return Err(ParseError::SchemaViolation {
                    path: "vconcat|hconcat".into(),
                    detail: "concat value must be a sequence".into(),
                    span: None,
                })
            }
        };
        let title = match parent.get(serde_yaml::Value::String("title".into())) {
            None => None,
            Some(val) => match self.spec_value(val) {
                SpecValue::String(s) if !s.is_empty() => Some(s),
                SpecValue::String(_) | SpecValue::Null | SpecValue::Param(_) => None,
                _ => {
                    self.warnings.push(ParseWarning::NonStringLabel {
                        attribute: "title".to_string(),
                    });
                    None
                }
            },
        };
        let mut out = Vec::with_capacity(seq.len());
        for (i, item) in seq.iter().enumerate() {
            self.component_path.push(format!("{kind}[{i}]"));
            out.push(self.walk_component(item)?);
            self.component_path.pop();
        }
        Ok(ConcatNode { items: out, title })
    }

    fn walk_legend(
        &mut self,
        channel_val: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<LegendNode, ParseError> {
        let name = channel_val
            .as_str()
            .ok_or_else(|| ParseError::SchemaViolation {
                path: "legend".into(),
                detail: "legend value must be a channel name".into(),
                span: None,
            })?;
        let channel = LegendChannel::from_wire(name).ok_or_else(|| ParseError::UnknownName {
            name: name.to_string(),
            surface: NameSurface::LegendChannel,
            span: None,
        })?;
        let status = channel.status();
        if status != ImplStatus::Implemented {
            self.warnings.push(ParseWarning::Unimplemented {
                name: name.to_string(),
                surface: NameSurface::LegendChannel,
                status,
            });
        }
        let mut options = IndexMap::new();
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "legend" {
                continue;
            }
            let lifted = self.lift_field(&key, val);
            options.insert(key, lifted);
        }
        Ok(LegendNode {
            channel,
            status,
            options,
        })
    }

    fn walk_mark(
        &mut self,
        mark_name_v: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<Mark, ParseError> {
        let name = mark_name_v
            .as_str()
            .ok_or_else(|| ParseError::SchemaViolation {
                path: "mark".into(),
                detail: "mark discriminator must be a string".into(),
                span: None,
            })?;
        let kind = MarkKind::from_wire(name).ok_or_else(|| ParseError::UnknownName {
            name: name.to_string(),
            surface: NameSurface::Mark,
            span: None,
        })?;
        let status = kind.status();
        if status != ImplStatus::Implemented {
            self.warnings.push(ParseWarning::Unimplemented {
                name: name.to_string(),
                surface: NameSurface::Mark,
                status,
            });
        }

        // Resolved BEFORE the per-key loop, because it is a property of the
        // PAIR: a `bin` is only computable when the opposite positional channel
        // counts, and vice versa. Deciding it per key would let `x` lift while
        // `y` warned. The shadow check sits outside [`binned_histogram`]
        // because it only reports and never changes the lift.
        let histogram = binned_histogram(kind, parent);
        if histogram.is_some() {
            if let Some(shadow) = shadowed_colour(parent, &self.inline_columns) {
                self.warnings.push(ParseWarning::ColourNameShadowsColumn {
                    field: shadow.field.to_string(),
                    name: shadow.name,
                    source: shadow.source,
                });
            }
        }

        // Resolved BEFORE the per-key loop for the same reason the histogram
        // is: an aggregate on `x` is only computable when `y` names a category
        // to group it by, so the decision belongs to the PAIR. The two idioms
        // are disjoint by mark kind — no kind both bins positionally and has a
        // band axis — but the histogram is asked first so that stays true by
        // construction rather than by coincidence.
        let banded = match histogram {
            Some(_) => None,
            None => banded_aggregate(kind, parent),
        };

        // Resolved here rather than in the per-key loop for the same reason:
        // whether `sort: {y: -x}` is computable is decided by the mark KIND,
        // which names which axis is the band and which the value.
        let sort = mark_sort(kind, parent);

        let mut data: Option<MarkData> = None;
        let mut options = IndexMap::new();
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "mark" {
                continue;
            }
            if key == "data" {
                data = Some(self.walk_mark_data(val)?);
                continue;
            }
            if let Some(h) = &histogram {
                if key == h.bin_channel {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Bin {
                            operand: h.operand.clone(),
                            steps: h.steps,
                        }),
                    );
                    continue;
                }
                if key == h.count_channel {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Aggregate {
                            func: AggregateFunc::Count,
                            column: None,
                        }),
                    );
                    continue;
                }
            }
            if let Some(b) = &banded {
                if key == b.value_channel {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Aggregate {
                            func: b.func,
                            column: b.column.clone(),
                        }),
                    );
                    continue;
                }
            }
            if let Some(s) = &sort {
                if key == "sort" {
                    options.insert(
                        key.clone(),
                        ValueOrParamRef::Value(SpecValue::Sort {
                            channel: s.channel.to_string(),
                            by: s.by.to_string(),
                            descending: s.descending,
                            limit: s.limit,
                        }),
                    );
                    continue;
                }
            }
            if let Some(lifted) = self.maybe_aggregate_channel(&key, val) {
                options.insert(key.clone(), lifted);
                continue;
            }
            self.warn_unconsumed_channel_transform(&key, val);
            options.insert(key.clone(), self.lift_field(&key, val));
        }
        if status == ImplStatus::Implemented {
            self.warn_unconsumed_mark_options(name, parent);
            if sort.is_none() && parent.contains_key(serde_yaml::Value::String("sort".into())) {
                self.warnings
                    .push(ParseWarning::UnconsumedSort { mark: name.into() });
            }
        }
        Ok(Mark {
            kind,
            status,
            data,
            options,
        })
    }

    /// Name a transform sitting on a channel the renderer maps but no lowerer
    /// computes, so an author who wrote `x: {bin: t}` and got a blank frame is
    /// told which channel and which transform emptied it.
    ///
    /// Fires for a map on a [`RENDERED_CHANNEL_FIELDS`] channel whose leading
    /// key is neither a lift (`{param: …}` / `{selection: …}`) nor a recognised
    /// channel transform ([`CHANNEL_TRANSFORM_KEYS`]).
    ///
    /// **Multi-key maps count.** A transform can carry modifiers beside it —
    /// `x: {bin: plddt_total, steps: 60}`, `y: {avg: cases, orderby: day, rows:
    /// $frame}` — and the corpus vendored in this crate holds five such maps
    /// across `protein-design`, `moving-average` and `window-frame`. Skipping
    /// them was worse than saying nothing: `protein-design` binds `bin` on `x`
    /// and `count` on `y` of the *same* mark, so a single-key-only check named
    /// the `count`, stayed silent on the `bin`, and left an author who fixed the
    /// named half still looking at a blank frame with nothing to explain it. A
    /// partial diagnostic on a two-part failure is a wrong diagnostic.
    ///
    /// The transform is the **leading** key in all five, so that is what gets
    /// named. If a spec ever put the modifier first the line would name the
    /// modifier — still pointing at the right channel, and still true that the
    /// channel is uncomputed, so it degrades honestly rather than silently.
    ///
    /// Aggregate-capable channels reach here only when multi-key. The caller
    /// tries [`Self::maybe_aggregate_channel`] first, and for a **single**-key
    /// non-lift non-`sql` map on `fill`/`r` that always returns `Some` —
    /// consuming a recognised aggregate, or warning
    /// [`ParseWarning::UnknownAggregate`] for an unrecognised one. Those never
    /// arrive.
    ///
    /// A multi-key one does, because `maybe_aggregate_channel` bails on
    /// `m.len() != 1`. `fill: {avg: c, orderby: t}` is therefore reported here
    /// as an uncomputed `avg` on `fill`, which is the accurate line: brightfield
    /// computes no windowed average on any channel. It is still exactly ONE
    /// line — the aggregate path returned before its own warn — so there is no
    /// guard for them here and no double report.
    fn warn_unconsumed_channel_transform(&mut self, field: &str, v: &serde_yaml::Value) {
        if !RENDERED_CHANNEL_FIELDS.contains(&field) {
            return;
        }
        // `{param: name}` / `{selection: name}` is a param lift the lowerer
        // does read — ordinary lifting handles it.
        if maybe_lift(v).is_some() {
            return;
        }
        let serde_yaml::Value::Mapping(m) = v else {
            return;
        };
        // An empty map asks for nothing and is not a transform.
        if m.is_empty() {
            return;
        }
        let Some(key) = m.iter().next().and_then(|(k, _)| k.as_str()) else {
            return;
        };
        if CHANNEL_TRANSFORM_KEYS.contains(&key) {
            return;
        }
        self.warnings
            .push(ParseWarning::UnconsumedChannelTransform {
                channel: field.to_string(),
                transform: key.to_string(),
            });
    }

    /// Raise the warning a `xTickFormat` / `yTickFormat` value earns, if any.
    ///
    /// ONE function for the plot attribute and `plotDefaults`, asking
    /// [`crate::layout::read_tick_format`] — the same question the resolver
    /// asks — so a value the axis drops is a value that was named. A format this
    /// build reads, `null` and a lifted `$param` say nothing.
    fn warn_tick_format(&mut self, key: &str, value: &SpecValue) {
        use crate::layout::{read_tick_format, TickFormatReading};
        match read_tick_format(value) {
            TickFormatReading::Format(_) | TickFormatReading::Deferred => {}
            TickFormatReading::Invalid => self.warnings.push(ParseWarning::InvalidTickFormat {
                attribute: key.to_string(),
                value: written_value_text(value),
            }),
            TickFormatReading::UnreadDirective(directive) => {
                self.warnings.push(ParseWarning::UnreadDateDirective {
                    attribute: key.to_string(),
                    value: written_value_text(value),
                    directive,
                });
            }
        }
    }

    /// Raise [`ParseWarning::UnreadColourKey`] when a plot's colour attribute
    /// holds a value this build cannot draw.
    ///
    /// ONE function for the plot attribute and `plotDefaults`, asking
    /// [`crate::layout::read_colour_scheme`] — the same list the renderer draws
    /// from — so a value the plot draws as absent is a value that was named. A
    /// scheme this build draws, `null` and a lifted `$param` say nothing.
    fn warn_colour_key(&mut self, key: &str, value: &SpecValue) {
        use crate::layout::{
            colour_pivot, colour_reverse_switch, read_colour_scale, read_colour_scheme,
            read_colour_steps, ColourScaleReading, ColourSchemeReading, ColourStepsReading,
        };
        let unread = match key {
            "colorScheme" => read_colour_scheme(value) == ColourSchemeReading::Unknown,
            "colorScale" => read_colour_scale(value) == ColourScaleReading::Unknown,
            // A pivot is a number; `null` and a `$param` are deferrals.
            "colorPivot" => {
                colour_pivot(value).is_none()
                    && !matches!(value, SpecValue::Param(_) | SpecValue::Null)
            }
            // A step count is a whole number from one up; `null` and a `$param`
            // are deferrals. A count no `quantize` scale reads is named whether
            // or not the plot writes `colorScale: quantize`, as a pivot is.
            "colorN" => read_colour_steps(value) == ColourStepsReading::Unknown,
            // A reverse is a literal `true` or `false`; `null` and a `$param`
            // are deferrals.
            "colorReverse" => {
                colour_reverse_switch(value).is_none()
                    && !matches!(value, SpecValue::Param(_) | SpecValue::Null)
            }
            _ => false,
        };
        if unread {
            self.warnings.push(ParseWarning::UnreadColourKey {
                attribute: key.to_string(),
                value: written_value_text(value),
            });
        }
    }

    /// Raise [`ParseWarning::InvalidRegionsSwitch`] when a plot's `regions`
    /// value is not `off` (`an_unknown_regions_value_warns`).
    fn warn_regions_switch(&mut self, value: &SpecValue) {
        if !is_regions_off(value) {
            self.warnings.push(ParseWarning::InvalidRegionsSwitch {
                value: written_value_text(value),
            });
        }
    }

    /// Raise [`ParseWarning::UnknownProjection`] when `value` is a
    /// `projectionType` this build cannot draw.
    ///
    /// ONE function for the plot attribute and the mark option, asking
    /// [`crate::layout::ResolvedProjection::from_wire`] — the same question the
    /// renderer's resolution asks. A lifted `$param` is a recorded deferral and
    /// not a bad name, so it does not warn; a value that is not a string cannot
    /// name a projection.
    fn warn_unknown_projection(&mut self, value: &SpecValue) {
        let unsupported = match value {
            SpecValue::String(s) => crate::layout::ResolvedProjection::from_wire(s).is_none(),
            SpecValue::Param(_) => false,
            _ => true,
        };
        if !unsupported {
            return;
        }
        let shown = match value {
            SpecValue::String(s) => s.clone(),
            _ => "<non-string>".to_string(),
        };
        self.warnings
            .push(ParseWarning::UnknownProjection { value: shown });
    }

    /// Name every option key on `mark_name`'s node that no lowerer and no
    /// renderer reads — see [`crate::vocab::CONSUMED_MARK_OPTION_KEYS`].
    ///
    /// Walked over the SOURCE mapping rather than the lifted option bag,
    /// because a key nested inside an ignored map (`sort: { y: -x, limit: 10 }`)
    /// is a distinct ignored knob and deserves its own line: an author who
    /// reads "`sort` has no effect" still does not know that the `limit: 10`
    /// they wrote is gone too. One level of nesting only — deeper than that
    /// and the path stops being something a person can find by eye.
    fn warn_unconsumed_mark_options(&mut self, mark_name: &str, parent: &serde_yaml::Mapping) {
        for (k, val) in parent {
            let Some(key) = k.as_str() else { continue };
            // `mark` is the discriminator and `data` is lifted into MarkData;
            // neither is an option. A consumed option written in a shape the
            // renderer drops (for example `dot` `r: {sql: ...}`, `fontSize: large`,
            // `dx: '5'`, or `opacity: '50%'`) still emits `UnconsumedMarkOption`
            // (`dot_r_map_transforms_still_warn_while_literals_and_columns_stay_silent`).
            if key == "mark"
                || key == "data"
                || (crate::vocab::mark_option_is_consumed_by(mark_name, key)
                    && consumed_option_shape_is_readable(mark_name, key, val))
            {
                continue;
            }
            self.warnings.push(ParseWarning::UnconsumedMarkOption {
                mark: mark_name.to_string(),
                key: key.to_string(),
            });
            if let serde_yaml::Value::Mapping(nested) = val {
                for (nk, _) in nested {
                    let Some(nested_key) = nk.as_str() else {
                        continue;
                    };
                    self.warnings.push(ParseWarning::UnconsumedMarkOption {
                        mark: mark_name.to_string(),
                        key: format!("{key}.{nested_key}"),
                    });
                }
            }
        }
    }

    fn walk_mark_data(&mut self, v: &serde_yaml::Value) -> Result<MarkData, ParseError> {
        match v {
            serde_yaml::Value::Sequence(seq) => Ok(MarkData::Inline(
                seq.iter().map(|x| self.spec_value(x)).collect(),
            )),
            serde_yaml::Value::Mapping(m) => {
                let mut source: Option<String> = None;
                let mut filter_by: Option<ParamRef> = None;
                let mut extras = IndexMap::new();
                for (k, val) in m {
                    let key = k.as_str().unwrap_or("").to_string();
                    match key.as_str() {
                        "from" => source = val.as_str().map(str::to_string),
                        "filterBy" => {
                            filter_by = maybe_lift(val);
                            if filter_by.is_none() {
                                // Preserve under extras if it wasn't liftable.
                                extras.insert(key, self.spec_value(val));
                            }
                        }
                        _ => {
                            extras.insert(key, self.spec_value(val));
                        }
                    }
                }
                match source {
                    Some(name) => Ok(MarkData::From {
                        source: name,
                        filter_by,
                        extras,
                    }),
                    None => Err(ParseError::SchemaViolation {
                        path: "mark.data".into(),
                        detail: "mark.data mapping must include `from:`".into(),
                        span: None,
                    }),
                }
            }
            _ => Err(ParseError::SchemaViolation {
                path: "mark.data".into(),
                detail: "mark.data must be a sequence or mapping".into(),
                span: None,
            }),
        }
    }

    fn walk_interactor(
        &mut self,
        kind_val: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<Interactor, ParseError> {
        let name = kind_val
            .as_str()
            .ok_or_else(|| ParseError::SchemaViolation {
                path: "select".into(),
                detail: "select discriminator must be a string".into(),
                span: None,
            })?;
        let kind = InteractorKind::from_wire(name).ok_or_else(|| ParseError::UnknownName {
            name: name.to_string(),
            surface: NameSurface::Interactor,
            span: None,
        })?;
        let status = kind.status();
        // A `toggle` on a plot that draws shapes selects the shape clicked,
        // which this build does; on any other plot it does nothing yet.
        let shape_toggle = kind == InteractorKind::Toggle && self.in_geo_plot;
        if status != ImplStatus::Implemented && !shape_toggle {
            self.warnings.push(ParseWarning::Unimplemented {
                name: name.to_string(),
                surface: NameSurface::Interactor,
                status,
            });
        }
        let mut options = IndexMap::new();
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "select" {
                continue;
            }
            options.insert(key.clone(), self.lift_field(&key, val));
        }
        Ok(Interactor {
            kind,
            status,
            options,
        })
    }

    fn walk_input(
        &mut self,
        kind_val: &serde_yaml::Value,
        parent: &serde_yaml::Mapping,
    ) -> Result<Input, ParseError> {
        let name = kind_val
            .as_str()
            .ok_or_else(|| ParseError::SchemaViolation {
                path: "input".into(),
                detail: "input discriminator must be a string".into(),
                span: None,
            })?;
        let kind = InputKind::from_wire(name).ok_or_else(|| ParseError::UnknownName {
            name: name.to_string(),
            surface: NameSurface::Input,
            span: None,
        })?;
        let status = kind.status();
        if status != ImplStatus::Implemented {
            self.warnings.push(ParseWarning::Unimplemented {
                name: name.to_string(),
                surface: NameSurface::Input,
                status,
            });
        }
        let mut options = IndexMap::new();
        let mut as_param: Option<ParamRef> = None;
        let mut from_source: Option<String> = None;
        let mut filter_by: Option<ParamRef> = None;
        for (k, val) in parent {
            let key = k.as_str().unwrap_or("").to_string();
            if key == "input" {
                continue;
            }
            match key.as_str() {
                "as" => {
                    let lifted = self.lift_field(&key, val);
                    if let ValueOrParamRef::Param(pr) = lifted {
                        as_param = Some(pr);
                    } else {
                        // Non-param `as:` value — store in options for compatibility
                        options.insert(key, lifted);
                    }
                }
                "filterBy" => {
                    let lifted = self.lift_field(&key, val);
                    if let ValueOrParamRef::Param(pr) = lifted {
                        filter_by = Some(pr);
                    } else {
                        options.insert(key, lifted);
                    }
                }
                "from" => {
                    if let Some(s) = val.as_str() {
                        from_source = Some(s.to_string());
                    } else {
                        let lifted = self.lift_field(&key, val);
                        options.insert(key, lifted);
                    }
                }
                _ => {
                    options.insert(key.clone(), self.lift_field(&key, val));
                }
            }
        }
        Ok(Input {
            kind,
            status,
            as_param,
            from_source,
            filter_by,
            options,
        })
    }

    /// Lift a self-aggregating channel transform (`fill: {count:}`,
    /// `fill: {avg: col}`, `r: {count:}`) at a mark channel position into a
    /// typed [`SpecValue::Aggregate`]. Returns `None` when the field is not an
    /// aggregate-capable channel or the value is not a single-key map — the
    /// caller then falls back to ordinary lifting, so plain column / literal /
    /// param channels are untouched.
    ///
    /// A single-key map on an aggregate channel whose key is NOT a recognised
    /// aggregate degrades: it warns ([`ParseWarning::UnknownAggregate`]) and is
    /// kept as a plain object (which the renderer's channel extraction ignores),
    /// so it is never silently read as a column named after the key.
    fn maybe_aggregate_channel(
        &mut self,
        field: &str,
        v: &serde_yaml::Value,
    ) -> Option<ValueOrParamRef<SpecValue>> {
        if !AGGREGATE_CHANNEL_FIELDS.contains(&field) {
            return None;
        }
        // A `{param: name}` / `{selection: name}` shorthand is a param lift, not
        // an aggregate — defer to ordinary lifting.
        if maybe_lift(v).is_some() {
            return None;
        }
        let serde_yaml::Value::Mapping(m) = v else {
            return None;
        };
        if m.len() != 1 {
            return None;
        }
        let (k, inner) = m.iter().next()?;
        let key = k.as_str()?;
        // A recognised channel transform (e.g. `{sql: …}`) is not an aggregate
        // and not a typo — defer to ordinary lifting (stored as a plain object),
        // no warning.
        if CHANNEL_TRANSFORM_KEYS.contains(&key) {
            return None;
        }
        match AggregateFunc::from_wire(key) {
            Some(func) => {
                // `{count:}` carries a null value → no column; `{avg: col}`
                // carries the source column name. A non-string, non-null inner
                // (e.g. a nested object) leaves the column `None`.
                let column = match inner {
                    serde_yaml::Value::Null => None,
                    other => other.as_str().map(str::to_string),
                };
                Some(ValueOrParamRef::Value(SpecValue::Aggregate {
                    func,
                    column,
                }))
            }
            None => {
                self.warnings.push(ParseWarning::UnknownAggregate {
                    field: field.to_string(),
                    name: key.to_string(),
                });
                // Degrade to a plain object — never a column lookup.
                Some(ValueOrParamRef::Value(self.spec_value(v)))
            }
        }
    }

    /// Produce a [`ValueOrParamRef`] for a field value. If the field name is
    /// on [`LIFT_SURFACE_FIELDS`] and the value is a lift-shaped form, the
    /// outer wrapper becomes [`ValueOrParamRef::Param`]; otherwise a
    /// [`SpecValue`] is stored.
    fn lift_field(&mut self, field: &str, v: &serde_yaml::Value) -> ValueOrParamRef<SpecValue> {
        if LIFT_SURFACE_FIELDS.contains(&field) {
            if let Some(r) = maybe_lift(v) {
                return ValueOrParamRef::Param(r);
            }
        }
        ValueOrParamRef::Value(self.spec_value(v))
    }

    /// Convert a raw YAML value to a [`SpecValue`]. Interior `"$ident"`
    /// strings lift to [`SpecValue::Param`]; SQL-like strings that contain a
    /// `$ident` outside literal contexts lift to [`SpecValue::Expression`].
    fn spec_value(&mut self, v: &serde_yaml::Value) -> SpecValue {
        match v {
            serde_yaml::Value::Null => SpecValue::Null,
            serde_yaml::Value::Bool(b) => SpecValue::Bool(*b),
            serde_yaml::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    SpecValue::Integer(i)
                } else if let Some(f) = n.as_f64() {
                    SpecValue::Float(f)
                } else {
                    SpecValue::Null
                }
            }
            serde_yaml::Value::String(s) => string_to_spec_value(s),
            serde_yaml::Value::Sequence(seq) => {
                SpecValue::Array(seq.iter().map(|x| self.spec_value(x)).collect())
            }
            serde_yaml::Value::Mapping(m) => {
                // `{param: name}` / `{selection: name}` interior shorthands
                // lift to SpecValue::Param.
                if let Some(r) = maybe_lift(v) {
                    return SpecValue::Param(r);
                }
                let mut out = IndexMap::new();
                for (k, val) in m {
                    let key = k.as_str().unwrap_or("").to_string();
                    out.insert(key, self.spec_value(val));
                }
                SpecValue::Object(out)
            }
            serde_yaml::Value::Tagged(tv) => self.spec_value(&tv.value),
        }
    }
}

/// Resolve a mark's positional `bin` + `count` pair, or `None` when the mark
/// is not the histogram idiom brightfield computes.
///
/// Every condition below is a refusal that keeps a spec's uncomputed-transform
/// diagnostic rather than drawing something wrong:
///
/// - **The mark kind** must bin positionally ([`MarkKind::bins_positionally`]).
/// - **Both halves** must be present, on opposite positional axes. A lone
///   `x: {bin: t}` has nothing to aggregate and a lone `y: {count:}` has
///   nothing to group by; either alone keeps warning.
/// - **The `bin` map's keys** must be `bin`, `steps`, or a
///   [`BIN_MODIFIER_KEYS`] entry. An unrecognised modifier refuses the lift
///   rather than dropping it: honouring the `bin` and ignoring the modifier
///   would draw a different chart from the one asked for.
/// - **No grouping channel the lowerer cannot carry**
///   ([`binned_grouping_is_unsupported`]). A `fill:` naming a column is
///   carried: `RectLowerer` adds it to the GROUP BY and stacks the segments it
///   produces. `z` and `stroke` are not, and lifting a mark that binds either
///   would collapse its groups into one bar per bin — the right TOTAL, with the
///   composition the author asked for silently gone. A different chart, drawn
///   confidently.
fn binned_histogram(kind: MarkKind, parent: &serde_yaml::Mapping) -> Option<BinnedHistogram> {
    if !kind.bins_positionally() || binned_grouping_is_unsupported(parent) {
        return None;
    }
    BIN_COUNT_AXES
        .iter()
        .find_map(|(bin_channel, count_channel)| {
            let (operand, steps) = bin_transform(channel_map_at(parent, bin_channel)?)?;
            is_count_transform(channel_map_at(parent, count_channel)?).then_some(BinnedHistogram {
                bin_channel,
                count_channel,
                operand,
                steps,
            })
        })
}

/// Resolve a mark's positional aggregate over a band channel, or `None` when
/// the mark is not the ranked-category-bar idiom brightfield computes.
///
/// The shape is one aggregate on the mark's VALUE axis and a plain column on
/// its BAND axis — `x: {sum: gold}` with `y: nationality` on a `barX` — which
/// lowers to one `GROUP BY` on the band column and one aggregate call.
///
/// Like [`binned_histogram`], every condition below is a refusal that keeps a
/// spec's uncomputed-transform diagnostic rather than drawing something wrong:
///
/// - **The mark kind** must have a band axis
///   ([`MarkKind::band_aggregate_axes`]), and the aggregate must sit on the
///   VALUE half of that pair. An aggregate on the band axis is a different
///   chart from the one the kind names.
/// - **The band channel** must name a plain column. A `$param`, a map or a
///   number is not a category to group by, and inventing one would group by an
///   expression the author never wrote.
/// - **No interval channel** ([`INTERVAL_CHANNEL_FIELDS`]). A bar carrying
///   `x1`/`x2` already has both ends written; aggregating over it would throw
///   one of them away.
/// - **No grouping channel beyond the band itself**
///   ([`mark_is_grouped_beyond`]). Mosaic STACKS a bar split by a second
///   column and brightfield does not, so lifting one would collapse the
///   stacks into a single bar — the right TOTAL with the composition silently
///   gone, which is the same failure the binned rect refuses.
/// - **A column-taking aggregate must name its column.** A bare `{sum:}` has
///   nothing to sum; degrading it to a count would answer a question nobody
///   asked.
/// - **`count` must take no column.** `{count: col}` is `COUNT(col)` in
///   Mosaic and `COUNT(*)` is what this path emits — a different number
///   wherever `col` is nullable, so the pair is refused rather than
///   approximated.
fn banded_aggregate(kind: MarkKind, parent: &serde_yaml::Mapping) -> Option<BandedAggregate> {
    let (value_channel, band_channel) = kind.band_aggregate_axes()?;
    if INTERVAL_CHANNEL_FIELDS
        .iter()
        .any(|f| parent.contains_key(serde_yaml::Value::String((*f).to_string())))
    {
        return None;
    }
    let band_column = plain_column_at(parent, band_channel)?;
    if mark_is_grouped_beyond(parent, &band_column) {
        return None;
    }
    let (func, column) = aggregate_transform(channel_map_at(parent, value_channel)?)?;
    Some(BandedAggregate {
        value_channel,
        func,
        column,
    })
}

/// Resolve a mark's `sort:` into the order a lowerer can emit, or `None` when
/// the shape is one nothing computes.
///
/// `sort: { y: -x, limit: 10 }` on a `barX` orders the `y` band by the `x`
/// value, descending, and keeps ten bars.
///
/// Every condition below is a refusal that keeps the mark's
/// [`ParseWarning::UnconsumedSort`] rather than ordering by something the
/// author did not ask for:
///
/// - **The mark kind** must have a band axis
///   ([`MarkKind::band_aggregate_axes`]) — the one list `BarLowerer` is
///   registered against, so a lifted sort always has a reader.
/// - **The sort key** must be that band axis. `sort: {x: -y}` on a `barX` asks
///   for the value axis to be re-ordered, which is a continuous scale with no
///   order to set.
/// - **The value** must name the mark's value axis, optionally behind a single
///   `-`. Ordering a band by a channel that is not on the mark would need a
///   column the query does not select.
/// - **`limit:`** must be a positive integer. `0` and a negative both mean a
///   chart with nothing in it, which is worth a diagnostic rather than a blank
///   frame.
/// - **No other key.** Mosaic's `sort:` also takes `reverse`, `reduce` and an
///   explicit `order`; none of them reaches a lowerer, and honouring the half
///   of a map that does would order the bars while silently dropping the rest
///   of the instruction.
fn mark_sort(kind: MarkKind, parent: &serde_yaml::Mapping) -> Option<MarkSort> {
    let (value_channel, band_channel) = kind.band_aggregate_axes()?;
    let m = channel_map_at(parent, "sort")?;
    let mut descending = None;
    let mut limit = None;
    for (k, v) in m {
        let key = k.as_str()?;
        if key == band_channel {
            let written = v.as_str()?;
            let (desc, named) = written
                .strip_prefix('-')
                .map_or((false, written), |rest| (true, rest));
            if named != value_channel {
                return None;
            }
            descending = Some(desc);
        } else if SORT_MODIFIER_KEYS.contains(&key) {
            let n = v.as_u64()?;
            if n == 0 {
                return None;
            }
            limit = Some(n);
        } else {
            return None;
        }
    }
    Some(MarkSort {
        channel: band_channel,
        by: value_channel,
        descending: descending?,
        limit,
    })
}

/// The column name written plainly at `channel` — a bare string that is not a
/// `$param` reference. `None` for every other shape.
fn plain_column_at(parent: &serde_yaml::Mapping, channel: &str) -> Option<String> {
    let s = parent
        .get(serde_yaml::Value::String(channel.to_string()))?
        .as_str()?;
    (dollar_ident(s).is_none()).then(|| s.to_string())
}

/// The `(func, column)` of a single-key aggregate map — `{count:}`,
/// `{sum: col}`, `{avg: col}`. `None` for any other shape, including a
/// recognised aggregate name carrying the wrong argument (see
/// [`banded_aggregate`] for why each of those is a refusal rather than a
/// best effort).
fn aggregate_transform(m: &serde_yaml::Mapping) -> Option<(AggregateFunc, Option<String>)> {
    let mut entries = m.iter();
    let (k, v) = entries.next()?;
    if entries.next().is_some() {
        return None;
    }
    let func = AggregateFunc::from_wire(k.as_str()?)?;
    match (func, v) {
        (AggregateFunc::Count, serde_yaml::Value::Null) => Some((func, None)),
        (AggregateFunc::Count, _) => None,
        (_, serde_yaml::Value::String(col)) if dollar_ident(col).is_none() => {
            Some((func, Some(col.clone())))
        }
        _ => None,
    }
}

/// Whether a mark carries a grouping channel that would split each band into
/// MORE than one bar.
///
/// The band column itself does not count. `observable-latency.yaml` writes
/// `fill: route` beside `y: route`: that colours one bar per route, it does
/// not stack two routes into one. A colour constant does not count either,
/// for the same reason [`binned_grouping_is_unsupported`] excludes it.
/// Anything else does.
fn mark_is_grouped_beyond(parent: &serde_yaml::Mapping, band_column: &str) -> bool {
    GROUPING_CHANNEL_FIELDS.iter().any(|field| {
        match parent.get(serde_yaml::Value::String((*field).to_string())) {
            None => false,
            Some(serde_yaml::Value::String(s)) => {
                s != band_column && (*field == "z" || !is_colour_literal(s))
            }
            // A non-string binding on a grouping channel (a map, a `$param`, a
            // number) is not the band column and not a colour constant, so it
            // may carry groups.
            Some(_) => true,
        }
    })
}

/// The mapping written at `channel`, or `None` when the channel is absent or
/// is not a map (a plain column, a literal, a `$param`).
fn channel_map_at<'a>(
    parent: &'a serde_yaml::Mapping,
    channel: &str,
) -> Option<&'a serde_yaml::Mapping> {
    match parent.get(serde_yaml::Value::String(channel.to_string()))? {
        serde_yaml::Value::Mapping(m) => Some(m),
        _ => None,
    }
}

/// The `(operand, steps)` of a `{bin: col}` / `{bin: col, steps: n}` map.
///
/// The operand is a column name or, in the spelling Mosaic's spec gives a
/// `SQLExpression` (`TransformField = string | ParamRef | SQLExpression |
/// Transform` in `packages/vgplot/spec/src/spec/Transform.ts`), an expression:
///
/// ```yaml
/// x: { bin: { sql: '"revenue" / 1e9' } }
/// ```
///
/// `None` for any other shape — including a `bin` whose value is neither, an
/// expression map carrying a key beside `sql:` (its `label:` included), and a
/// map carrying a modifier this lowerer does not honour.
fn bin_transform(m: &serde_yaml::Mapping) -> Option<(BinOperand, Option<i64>)> {
    let mut column: Option<BinOperand> = None;
    let mut steps: Option<i64> = None;
    for (k, v) in m {
        match k.as_str()? {
            "bin" => column = Some(bin_operand(v)?),
            "steps" => steps = Some(v.as_i64()?),
            other if BIN_MODIFIER_KEYS.contains(&other) => {}
            _ => return None,
        }
    }
    Some((column?, steps))
}

/// The value of a `bin:` key as a [`BinOperand`]: a column name, or a map
/// whose one key is `sql:`.
///
/// An expression that is one bare identifier, `{sql: revenue}`, is that column
/// and lifts as one. Kept as an expression it would be projected under its own
/// text, `(revenue) AS "revenue"`, beside the source's `revenue`, and the bins
/// would name a column the query holds twice.
fn bin_operand(v: &serde_yaml::Value) -> Option<BinOperand> {
    match v {
        serde_yaml::Value::String(column) => Some(BinOperand::Column(column.clone())),
        serde_yaml::Value::Mapping(m) if m.len() == 1 => {
            let expr = m.get(serde_yaml::Value::String("sql".to_string()))?;
            let expr = expr.as_str()?.to_string();
            Some(if is_bare_identifier(&expr) {
                BinOperand::Column(expr)
            } else {
                BinOperand::Expression(expr)
            })
        }
        _ => None,
    }
}

/// Whether `text` is an unquoted SQL identifier: a letter or `_`, then letters,
/// digits and `_`.
fn is_bare_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether a channel map is exactly `{count:}` — the corpus writes it both
/// bare and as `{count: null}`, and both mean "count the rows in the group".
fn is_count_transform(m: &serde_yaml::Mapping) -> bool {
    let mut entries = m.iter();
    let Some((k, v)) = entries.next() else {
        return false;
    };
    entries.next().is_none() && k.as_str() == Some("count") && v.is_null()
}

/// The plot attributes that set an axis, colour-legend, or plot label.
const PLOT_LABEL_KEYS: [&str; 4] = ["xLabel", "yLabel", "colorLabel", "title"];

/// The plot attributes that set an axis's target tick count.
const PLOT_TICK_COUNT_KEYS: [&str; 2] = ["xTicks", "yTicks"];

/// The plot attributes that set an axis's tick format.
const PLOT_TICK_FORMAT_KEYS: [&str; 2] = ["xTickFormat", "yTickFormat"];

/// The plot attributes that set a colour, whose values
/// [`ParseWarning::UnreadColourKey`] judges.
const PLOT_COLOUR_KEYS: [&str; 5] = [
    "colorScheme",
    "colorScale",
    "colorPivot",
    "colorReverse",
    "colorN",
];

/// The plot attributes that switch gridlines on or off: the bare `grid` for
/// both axes, and each axis's own key.
const PLOT_GRID_KEYS: [&str; 3] = ["grid", "xGrid", "yGrid"];

/// The plot attributes that carry an axis to zero or to round ends: each
/// axis's own `Zero` and `Nice` key.
const PLOT_AXIS_END_KEYS: [&str; 4] = ["xZero", "xNice", "yZero", "yNice"];

/// The plot attributes that run an axis from high to low: each axis's own
/// `Reverse` key.
const PLOT_AXIS_REVERSE_KEYS: [&str; 2] = ["xReverse", "yReverse"];

/// The plot attribute that turns a plot's regions off: a Brightfield
/// extension to Mosaic, written only as `regions: off`.
pub const REGIONS_KEY: &str = "regions";

/// The one value [`REGIONS_KEY`] takes.
pub const REGIONS_OFF: &str = "off";

/// Whether `value` is the `off` that turns a plot's regions off. A value
/// that is not, `on` among them, is one nothing reads, and
/// [`ParseWarning::InvalidRegionsSwitch`] names it
/// (`an_unknown_regions_value_warns`).
#[must_use]
pub fn is_regions_off(value: &SpecValue) -> bool {
    matches!(value, SpecValue::String(v) if v == REGIONS_OFF)
}

/// An attribute value as [`ParseWarning::InvalidTickFormat`] and
/// [`ParseWarning::UnreadColourKey`] show it: what the author wrote, where it
/// can be written on one line.
pub(crate) fn written_value_text(value: &SpecValue) -> String {
    match value {
        SpecValue::String(s) => s.clone(),
        SpecValue::Integer(n) => n.to_string(),
        SpecValue::Float(f) => f.to_string(),
        SpecValue::Bool(b) => b.to_string(),
        _ => "<non-string>".to_string(),
    }
}

/// Whether a `xTicks` / `yTicks` value is one [`ParseWarning::InvalidTickCount`]
/// should stay silent about: a valid target, as
/// [`crate::layout::tick_count_target`] judges it, or a lifted `$param`, a
/// recorded deferral rather than a typo. Anything else is the malformed case
/// the warning names.
fn is_tick_count_or_deferred(value: &SpecValue) -> bool {
    matches!(value, SpecValue::Param(_)) || crate::layout::tick_count_target(value).is_some()
}

/// Whether a `grid` / `xGrid` / `yGrid` value is one
/// [`ParseWarning::InvalidGridSwitch`] should stay silent about: a switch, as
/// [`crate::layout::grid_switch`] judges it, or a lifted `$param`, a recorded
/// deferral rather than a typo. Anything else is the malformed case the
/// warning names.
fn is_grid_switch_or_deferred(value: &SpecValue) -> bool {
    matches!(value, SpecValue::Param(_)) || crate::layout::grid_switch(value).is_some()
}

/// Whether an `xZero` / `xNice` / `yZero` / `yNice` value is one
/// [`ParseWarning::InvalidAxisEndSwitch`] should stay silent about: a switch, as
/// [`crate::layout::axis_end_switch`] judges it, or a lifted `$param`, a
/// recorded deferral rather than a typo. Anything else is the malformed case
/// the warning names.
fn is_axis_end_switch_or_deferred(value: &SpecValue) -> bool {
    matches!(value, SpecValue::Param(_)) || crate::layout::axis_end_switch(value).is_some()
}

/// Whether an `xReverse` / `yReverse` value is one
/// [`ParseWarning::InvalidAxisReverseSwitch`] should stay silent about: a
/// switch, as [`crate::layout::axis_reverse_switch`] judges it, or a lifted
/// `$param`, a recorded deferral rather than a typo. Anything else is the
/// malformed case the warning names.
fn is_axis_reverse_switch_or_deferred(value: &SpecValue) -> bool {
    matches!(value, SpecValue::Param(_)) || crate::layout::axis_reverse_switch(value).is_some()
}

/// Column names per inline data source, keyed by the `data:` entry's name.
///
/// An inline `data: { obs: [ {v: 1}, … ] }` is the only schema a spec carries
/// in itself; a `file:` or `query:` source's columns are DuckDB's and the
/// parser never asks.
type InlineColumns = std::collections::HashMap<String, std::collections::HashSet<String>>;

/// Harvest [`InlineColumns`] from the raw root mapping.
///
/// Every key of every row object counts, not just the first row's: a ragged
/// source still HAS the column its later rows carry, and the question asked of
/// this map is "could this name be a column", where a false negative is the
/// expensive answer.
fn inline_source_columns(root: &serde_yaml::Mapping) -> InlineColumns {
    let mut out = InlineColumns::new();
    let Some(serde_yaml::Value::Mapping(data)) =
        root.get(serde_yaml::Value::String("data".to_string()))
    else {
        return out;
    };
    for (name, def) in data {
        let (Some(name), serde_yaml::Value::Sequence(rows)) = (name.as_str(), def) else {
            continue;
        };
        let columns: std::collections::HashSet<String> = rows
            .iter()
            .filter_map(|row| match row {
                serde_yaml::Value::Mapping(m) => Some(m),
                _ => None,
            })
            .flat_map(|m| m.keys().filter_map(|k| k.as_str().map(str::to_string)))
            .collect();
        if !columns.is_empty() {
            out.insert(name.to_string(), columns);
        }
    }
    out
}

/// A `fill`/`stroke` string that reads as a colour constant but is also a
/// COLUMN of the mark's own source.
struct ShadowedColour {
    /// The channel it sat on (`fill` or `stroke`).
    field: &'static str,
    /// The name that is both, as written.
    name: String,
    /// The data source that has a column by that name.
    source: String,
}

/// The colour-versus-column collision, reported where the schema is knowable.
///
/// **This changes NOTHING about what is drawn — it reports, and that is all.**
/// The temptation is to refuse the histogram lift here, on the theory that a
/// real column means real groups. Refusing would blank a frame Mosaic renders:
/// unlifted, the two channels stay plain objects, which is exactly the
/// [`ParseWarning::UnconsumedChannelTransform`] case — no column reaches the
/// renderer and the mark draws no ink. Under the colour-constant rule
/// ([`is_colour_literal`]) `fill: gold` means the constant, so one bar per bin
/// carrying whole-row counts is the correct reading and there is no ambiguity
/// to protect the author from. Only their intent is in doubt, and a warning is
/// the right instrument for that.
///
/// Raised only where the shadow is PROVABLE: the mark reads an inline source
/// and that source has a column by that name.
fn shadowed_colour(parent: &serde_yaml::Mapping, inline: &InlineColumns) -> Option<ShadowedColour> {
    let columns = mark_source_columns(parent, inline)?;
    GROUPING_CHANNEL_FIELDS.iter().find_map(|field| {
        if *field == "z" {
            return None;
        }
        let name = parent
            .get(serde_yaml::Value::String((*field).to_string()))?
            .as_str()?;
        (is_colour_literal(name) && columns.contains(name)).then(|| ShadowedColour {
            field,
            name: name.to_string(),
            source: mark_source_name(parent).unwrap_or_default().to_string(),
        })
    })
}

/// The inline columns of the source a mark reads, when it reads one.
fn mark_source_columns<'a>(
    parent: &serde_yaml::Mapping,
    inline: &'a InlineColumns,
) -> Option<&'a std::collections::HashSet<String>> {
    inline.get(mark_source_name(parent)?)
}

/// The `data: { from: … }` source name a mark reads.
fn mark_source_name(parent: &serde_yaml::Mapping) -> Option<&str> {
    let serde_yaml::Value::Mapping(data) =
        parent.get(serde_yaml::Value::String("data".to_string()))?
    else {
        return None;
    };
    data.get(serde_yaml::Value::String("from".to_string()))?
        .as_str()
}

/// Whether a mark binds a grouping channel the binned-rect lowerer does not
/// carry — the refusal [`binned_histogram`] turns on.
///
/// `fill: species`, a field name on the one grouping channel with a renderer
/// behind it, is carried and so is NOT a refusal: the lowerer groups by it and
/// the rect stacks the segments. The other bindings in
/// `GROUPING_CHANNEL_FIELDS` still refuse, each for its own reason:
///
/// - **`z`**, whatever its value. `brightfield-render`'s `Channel` has no `z`
///   variant, so no colour, no stack order and no legend could be recovered
///   from it downstream.
/// - **`stroke`** naming a field. A rect is drawn as a fill and reads no
///   per-row stroke column, so a split on it would be invisible.
/// - **A non-string binding on a colour channel** (a map, a `$param`, a
///   number) — not a colour constant, and not a column name either.
///
/// A name that is BOTH a colour keyword and a column classifies as a colour
/// constant here, and is reported one level up by `shadowed_colour` rather
/// than silently taken (see [`is_colour_literal`]).
fn binned_grouping_is_unsupported(parent: &serde_yaml::Mapping) -> bool {
    GROUPING_CHANNEL_FIELDS.iter().any(|field| {
        match parent.get(serde_yaml::Value::String((*field).to_string())) {
            None => false,
            Some(_) if *field == "z" => true,
            Some(serde_yaml::Value::String(s)) => *field != "fill" && !is_colour_literal(s),
            Some(_) => true,
        }
    })
}

/// If `v` is a lift-shaped form, return the lifted ParamRef.
/// Accepts: bare `"$name"`; `{param: name}`; `{selection: name}`.
/// Whether a mark option value is written in a shape the renderer actually
/// reads, for keys whose consumption depends on value shape (`dx`, `dy`,
/// `inset`, `fontSize`, `opacity`, and `r` on `dot`). Shapes the renderer
/// drops still emit `ParseWarning::UnconsumedMarkOption`.
fn consumed_option_shape_is_readable(mark_name: &str, key: &str, val: &serde_yaml::Value) -> bool {
    if maybe_lift(val).is_some() {
        return true;
    }
    let is_finite_number = |v: &serde_yaml::Value| match v {
        serde_yaml::Value::Number(n) => {
            n.as_i64().is_some() || n.as_u64().is_some() || n.as_f64().is_some_and(f64::is_finite)
        }
        _ => false,
    };
    match (mark_name, key) {
        ("dot", "r") => is_finite_number(val) || matches!(val, serde_yaml::Value::String(_)),
        ("text", "dx" | "dy")
        | ("barX" | "barY" | "rect" | "rectX" | "rectY" | "cell", "inset") => is_finite_number(val),
        ("text", "fontSize") => match val {
            serde_yaml::Value::Number(n) => n.as_f64().is_some_and(|v| v.is_finite() && v > 0.0),
            serde_yaml::Value::String(s) => {
                let trimmed = s.trim();
                let num = trimmed
                    .strip_suffix("px")
                    .or_else(|| trimmed.strip_suffix("pt"))
                    .or_else(|| trimmed.strip_suffix("em"))
                    .unwrap_or(trimmed)
                    .trim();
                num.parse::<f64>().is_ok_and(|v| v.is_finite() && v > 0.0)
            }
            _ => false,
        },
        (_, "opacity") => {
            is_finite_number(val)
                || matches!(val, serde_yaml::Value::String(s) if !s.trim().ends_with('%'))
        }
        _ => true,
    }
}

fn maybe_lift(v: &serde_yaml::Value) -> Option<ParamRef> {
    match v {
        serde_yaml::Value::String(s) => dollar_ident(s).map(|n| ParamRef::new(n.to_string())),
        serde_yaml::Value::Mapping(m) => {
            if m.len() != 1 {
                return None;
            }
            for (k, val) in m {
                let key = k.as_str().unwrap_or("");
                if (key == "param" || key == "selection") && val.as_str().is_some() {
                    return val.as_str().map(|n| ParamRef::new(n.to_string()));
                }
            }
            None
        }
        _ => None,
    }
}

/// If `s` is exactly `$ident` (nothing else), return the identifier.
fn dollar_ident(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    if b.len() < 2 || b[0] != b'$' {
        return None;
    }
    if !(b[1].is_ascii_alphabetic() || b[1] == b'_') {
        return None;
    }
    for c in &b[2..] {
        if !(c.is_ascii_alphanumeric() || *c == b'_') {
            return None;
        }
    }
    Some(&s[1..])
}

/// Decide whether a string value is a bare `$ident` (→ `SpecValue::Param`),
/// contains `$ident` outside literal contexts (→ `SpecValue::Expression`),
/// or is a plain literal string.
fn string_to_spec_value(s: &str) -> SpecValue {
    if let Some(n) = dollar_ident(s) {
        return SpecValue::Param(ParamRef::new(n.to_string()));
    }
    let tok = expr::tokenise(s);
    if tok.is_literal() {
        SpecValue::String(s.to_string())
    } else {
        SpecValue::Expression(tok)
    }
}

/// True iff `declared` shares major+minor with [`crate::SUPPORTED_MOSAIC_MAJOR_MINOR`].
/// Pre-release tags (`0.24.0-alpha.1`) and trailing components are ignored for
/// comparison purposes.
fn version_matches(declared: &str) -> bool {
    let (maj_sup, min_sup) = crate::SUPPORTED_MOSAIC_MAJOR_MINOR;
    let stem = declared.split(['-', '+']).next().unwrap_or("");
    let mut parts = stem.split('.');
    let maj = parts.next().and_then(|x| x.parse::<u16>().ok());
    let min = parts.next().and_then(|x| x.parse::<u16>().ok());
    matches!((maj, min), (Some(a), Some(b)) if a == maj_sup && b == min_sup)
}

fn json_to_yaml_value(j: &serde_json::Value) -> serde_yaml::Value {
    match j {
        serde_json::Value::Null => serde_yaml::Value::Null,
        serde_json::Value::Bool(b) => serde_yaml::Value::Bool(*b),
        serde_json::Value::Number(n) => serde_yaml::Value::Number(if let Some(i) = n.as_i64() {
            serde_yaml::Number::from(i)
        } else if let Some(u) = n.as_u64() {
            serde_yaml::Number::from(u)
        } else if let Some(f) = n.as_f64() {
            serde_yaml::Number::from(f)
        } else {
            serde_yaml::Number::from(0)
        }),
        serde_json::Value::String(s) => serde_yaml::Value::String(s.clone()),
        serde_json::Value::Array(a) => {
            serde_yaml::Value::Sequence(a.iter().map(json_to_yaml_value).collect())
        }
        serde_json::Value::Object(o) => {
            let mut m = serde_yaml::Mapping::new();
            for (k, v) in o {
                m.insert(serde_yaml::Value::String(k.clone()), json_to_yaml_value(v));
            }
            serde_yaml::Value::Mapping(m)
        }
    }
}

// ---------------------------------------------------------------------------
// Serialize: ParamRef canonicalises to "$name" string form.
// ---------------------------------------------------------------------------

/// The Meridian sequential ramp as CSS hex stops (blue-240, steps 100..=700).
/// `colorScheme: meridian` is Brightfield-local sugar a vanilla Mosaic
/// renderer would reject, so [`serialise_spec`] expands it to an explicit
/// `colorRange` of these stops on export (deviations.yaml DEV-0004). Pinned
/// byte-equal to the design crate's `viz::SEQUENTIAL_MERIDIAN` by an
/// agreement test in brightfield-render (which depends on both crates); this
/// crate stays dependency-light and carries the hex forms directly.
pub const MERIDIAN_COLOR_RANGE_HEX: [&str; 13] = [
    "#c6e4fb", "#a6d7fa", "#87c8f6", "#69baf0", "#4daae6", "#359bd9", "#238cc7", "#1d7cb2",
    "#216d9b", "#285e81", "#2d4f67", "#274154", "#1b3546",
];

/// Canonically re-serialise a [`Spec`] to a YAML string (commit).
///
/// The command-log commit re-serialises the working (edited) Spec through this
/// single canonical path (the `impl Serialize for Spec` below) into the editor
/// buffer, then lets the unchanged `set_value` -> save -> watcher pipeline carry
/// it. The write is LOSSY by design — it reformats, drops comments, and emits a
/// fixed block order — so it is confined to the deliberate commit and
/// round-trip-tested on the target within-plot-edited specs (`parse -> apply ->
/// serialise -> re-parse` yields the same AST).
pub fn serialise_spec(spec: &Spec) -> Result<String, String> {
    serde_yaml::to_string(spec).map_err(|e| e.to_string())
}

/// One [`SpecValue`] as YAML, spelled the way [`serialise_spec`] spells it
/// inside a whole spec, with the trailing newline.
///
/// A scalar comes back as one line (`log\n`, `'yes'\n` for a string YAML
/// would otherwise read as a boolean); an array or object comes back in block
/// style over several lines. A caller writing the value into a line of an
/// existing file decides what it can place.
pub fn serialise_value(value: &SpecValue) -> Result<String, String> {
    serde_yaml::to_string(&SerSpecValue(value)).map_err(|e| e.to_string())
}

impl Serialize for Spec {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        // Rough field count for hint only.
        let mut count = 0;
        if self.meta.is_some() {
            count += 1;
        }
        if !self.data.is_empty() {
            count += 1;
        }
        if !self.params.is_empty() {
            count += 1;
        }
        if !self.config.is_empty() {
            count += 1;
        }
        if !self.plot_defaults.is_empty() {
            count += 1;
        }
        if self.root.is_some() {
            // Root contributes one key (plot, vconcat, hconcat, …).
            count += 1;
        }
        let mut map = s.serialize_map(Some(count))?;
        if let Some(meta) = &self.meta {
            map.serialize_entry("meta", meta)?;
        }
        if !self.data.is_empty() {
            map.serialize_entry("data", &SerData(&self.data))?;
        }
        if !self.params.is_empty() {
            map.serialize_entry("params", &SerParams(&self.params))?;
        }
        if !self.config.is_empty() {
            map.serialize_entry("config", &SerSpecValueMap(&self.config.0))?;
        }
        if !self.plot_defaults.is_empty() {
            map.serialize_entry("plotDefaults", &SerSpecValueMap(&self.plot_defaults.0))?;
        }
        if let Some(root) = &self.root {
            // Root is emitted as a nested component under its discriminator
            // keys by ComponentSer — it writes its own entries via a helper
            // that flattens into the parent map.
            emit_component_into(&mut map, root)?;
        }
        map.end()
    }
}

impl Serialize for Meta {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        if let Some(t) = &self.title {
            map.serialize_entry("title", t)?;
        }
        if let Some(d) = &self.description {
            map.serialize_entry("description", d)?;
        }
        if let Some(v) = &self.version {
            map.serialize_entry("version", v)?;
        }
        map.end()
    }
}

struct SerData<'a>(&'a IndexMap<String, DataSource>);

impl Serialize for SerData<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            map.serialize_entry(k, &SerDataSource(v))?;
        }
        map.end()
    }
}

struct SerDataSource<'a>(&'a DataSource);

impl Serialize for SerDataSource<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.0.kind {
            DataSourceKind::Shorthand(x) => s.serialize_str(x),
            DataSourceKind::InlineRows(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for v in items {
                    seq.serialize_element(&SerSpecValue(v))?;
                }
                seq.end()
            }
            _ => {
                let mut map = s.serialize_map(None)?;
                match &self.0.kind {
                    DataSourceKind::File(p) => map.serialize_entry("file", p)?,
                    DataSourceKind::Query(q) => map.serialize_entry("query", q)?,
                    DataSourceKind::Typed(_) | DataSourceKind::Opaque => {}
                    _ => {}
                }
                for (k, v) in &self.0.extras {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
        }
    }
}

struct SerParams<'a>(&'a IndexMap<String, ParamNode>);

impl Serialize for SerParams<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            map.serialize_entry(k, &SerParamNode(v))?;
        }
        map.end()
    }
}

struct SerParamNode<'a>(&'a ParamNode);

impl Serialize for SerParamNode<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            ParamNode::Value(v) => SerSpecValue(v).serialize(s),
            ParamNode::Selection(sel) => {
                let mut map = s.serialize_map(None)?;
                map.serialize_entry("select", sel.select.wire_name())?;
                for (k, v) in &sel.options {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
        }
    }
}

struct SerSpecValueMap<'a>(&'a IndexMap<String, SpecValue>);

impl Serialize for SerSpecValueMap<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            map.serialize_entry(k, &SerSpecValue(v))?;
        }
        map.end()
    }
}

struct SerSpecValue<'a>(&'a SpecValue);

impl Serialize for SerSpecValue<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            SpecValue::Null => s.serialize_unit(),
            SpecValue::Bool(b) => s.serialize_bool(*b),
            SpecValue::Integer(i) => s.serialize_i64(*i),
            SpecValue::Float(f) => s.serialize_f64(*f),
            SpecValue::String(x) => s.serialize_str(x),
            SpecValue::Array(a) => {
                let mut seq = s.serialize_seq(Some(a.len()))?;
                for v in a {
                    seq.serialize_element(&SerSpecValue(v))?;
                }
                seq.end()
            }
            SpecValue::Object(m) => {
                let mut map = s.serialize_map(Some(m.len()))?;
                for (k, v) in m {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
            SpecValue::Param(r) => s.serialize_str(&r.to_wire()),
            SpecValue::Expression(e) => s.serialize_str(&e.to_wire()),
            // Re-serialise the aggregate transform to its single-key map form:
            // `{count: null}` / `{avg: "col"}`, so parse → serialise → parse is
            // idempotent.
            SpecValue::Aggregate { func, column } => {
                let mut map = s.serialize_map(Some(1))?;
                match column {
                    Some(col) => map.serialize_entry(func.wire_name(), col)?,
                    None => map.serialize_entry(func.wire_name(), &())?,
                }
                map.end()
            }
            // Likewise for the positional bin: back to `{bin: col}` or
            // `{bin: {sql: expr}}` — plus `{steps: n}` only when the spec wrote
            // one, so a spec that took the default does not gain a key it
            // never had.
            SpecValue::Bin { operand, steps } => {
                let mut map = s.serialize_map(Some(1 + usize::from(steps.is_some())))?;
                match operand {
                    BinOperand::Column(column) => map.serialize_entry("bin", column)?,
                    BinOperand::Expression(expr) => {
                        let sql: IndexMap<&str, &str> = IndexMap::from([("sql", expr.as_str())]);
                        map.serialize_entry("bin", &sql)?;
                    }
                }
                if let Some(n) = steps {
                    map.serialize_entry("steps", n)?;
                }
                map.end()
            }
            // And likewise back to `{y: -x, limit: n}`. The `-` is written
            // only when the lift read one, and `limit:` only when the spec
            // carried one, so a re-serialised spec gains no key it never had.
            SpecValue::Sort {
                channel,
                by,
                descending,
                limit,
            } => {
                let mut map = s.serialize_map(Some(1 + usize::from(limit.is_some())))?;
                let sign = if *descending { "-" } else { "" };
                map.serialize_entry(channel, &format!("{sign}{by}"))?;
                if let Some(n) = limit {
                    map.serialize_entry("limit", n)?;
                }
                map.end()
            }
        }
    }
}

struct SerValueOrParamRef<'a>(&'a ValueOrParamRef<SpecValue>);

impl Serialize for SerValueOrParamRef<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            ValueOrParamRef::Value(v) => SerSpecValue(v).serialize(s),
            ValueOrParamRef::Param(r) => s.serialize_str(&r.to_wire()),
        }
    }
}

fn emit_component_into<S>(map: &mut S, c: &Component) -> Result<(), S::Error>
where
    S: SerializeMap,
{
    match c {
        Component::Plot(p) => {
            let items: Vec<SerComponent> = p.items.iter().map(SerComponent).collect();
            map.serialize_entry("plot", &items)?;
            for (k, v) in &p.attributes {
                // `colorScheme: meridian` is Brightfield-local sugar
                // (DEV-0004): export expands it to explicit `colorRange`
                // stops so the emitted spec stays vanilla-Mosaic-portable.
                // With an explicit colorRange ALSO present the sugar is
                // dropped instead (never emit a duplicate key; the explicit
                // range already wins consumption-side).
                if k == "colorScheme" && matches!(v, SpecValue::String(s) if s == "meridian") {
                    if !p.attributes.contains_key("colorRange") {
                        map.serialize_entry("colorRange", &MERIDIAN_COLOR_RANGE_HEX)?;
                    }
                    continue;
                }
                map.serialize_entry(k, &SerSpecValue(v))?;
            }
        }
        Component::HConcat(c) => {
            if let Some(title) = &c.title {
                map.serialize_entry("title", title)?;
            }
            let items: Vec<SerComponent> = c.items.iter().map(SerComponent).collect();
            map.serialize_entry("hconcat", &items)?;
        }
        Component::VConcat(c) => {
            if let Some(title) = &c.title {
                map.serialize_entry("title", title)?;
            }
            let items: Vec<SerComponent> = c.items.iter().map(SerComponent).collect();
            map.serialize_entry("vconcat", &items)?;
        }
        Component::HSpace(sp) => {
            map.serialize_entry("hspace", &SerSpecValue(&sp.value))?;
        }
        Component::VSpace(sp) => {
            map.serialize_entry("vspace", &SerSpecValue(&sp.value))?;
        }
        Component::Legend(l) => {
            map.serialize_entry("legend", l.channel.wire_name())?;
            for (k, v) in &l.options {
                map.serialize_entry(k, &SerValueOrParamRef(v))?;
            }
        }
        Component::Mark(m) => {
            map.serialize_entry("mark", m.kind.wire_name())?;
            if let Some(data) = &m.data {
                map.serialize_entry("data", &SerMarkData(data))?;
            }
            for (k, v) in &m.options {
                map.serialize_entry(k, &SerValueOrParamRef(v))?;
            }
        }
        Component::Interactor(i) => {
            map.serialize_entry("select", i.kind.wire_name())?;
            for (k, v) in &i.options {
                map.serialize_entry(k, &SerValueOrParamRef(v))?;
            }
        }
        Component::Input(inp) => {
            map.serialize_entry("input", inp.kind.wire_name())?;
            if let Some(ref pr) = inp.as_param {
                map.serialize_entry("as", &pr.to_wire())?;
            }
            if let Some(ref src) = inp.from_source {
                map.serialize_entry("from", src)?;
            }
            if let Some(ref pr) = inp.filter_by {
                map.serialize_entry("filterBy", &pr.to_wire())?;
            }
            for (k, v) in &inp.options {
                map.serialize_entry(k, &SerValueOrParamRef(v))?;
            }
        }
    }
    Ok(())
}

struct SerComponent<'a>(&'a Component);

impl Serialize for SerComponent<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        emit_component_into(&mut map, self.0)?;
        map.end()
    }
}

struct SerMarkData<'a>(&'a MarkData);

impl Serialize for SerMarkData<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            MarkData::From {
                source,
                filter_by,
                extras,
            } => {
                let mut map = s.serialize_map(None)?;
                map.serialize_entry("from", source)?;
                if let Some(r) = filter_by {
                    map.serialize_entry("filterBy", &r.to_wire())?;
                }
                for (k, v) in extras {
                    map.serialize_entry(k, &SerSpecValue(v))?;
                }
                map.end()
            }
            MarkData::Inline(rows) => {
                let mut seq = s.serialize_seq(Some(rows.len()))?;
                for r in rows {
                    seq.serialize_element(&SerSpecValue(r))?;
                }
                seq.end()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_spec_yaml_entry() {
        let src = "meta:\n  title: hello\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert_eq!(
            out.spec.meta.as_ref().unwrap().title.as_deref(),
            Some("hello")
        );
    }

    #[test]
    fn parse_spec_json_entry() {
        let src = r#"{"meta":{"title":"hi"}}"#;
        let out = parse_spec(src, Format::Json).expect("parses");
        assert_eq!(out.spec.meta.as_ref().unwrap().title.as_deref(), Some("hi"));
    }

    #[test]
    fn parse_spec_path_unknown_ext() {
        let p = std::path::PathBuf::from("/tmp/nope.toml");
        let err = parse_spec_path(&p).unwrap_err();
        assert!(matches!(err, ParseError::UnknownFormat { .. }));
    }

    #[test]
    fn dollar_ident_detection() {
        assert_eq!(dollar_ident("$brush"), Some("brush"));
        assert_eq!(dollar_ident("$snake_case"), Some("snake_case"));
        assert_eq!(dollar_ident("$a1"), Some("a1"));
        assert_eq!(dollar_ident("$1bad"), None);
        assert_eq!(dollar_ident("$"), None);
        assert_eq!(dollar_ident("plain"), None);
        assert_eq!(dollar_ident("$a b"), None);
    }

    #[test]
    fn maybe_lift_string_and_object_shorthands() {
        let s = serde_yaml::Value::String("$foo".into());
        assert_eq!(maybe_lift(&s), Some(ParamRef::new("foo")));

        let src = "{ param: bar }";
        let v: serde_yaml::Value = serde_yaml::from_str(src).unwrap();
        assert_eq!(maybe_lift(&v), Some(ParamRef::new("bar")));

        let src = "{ selection: sel }";
        let v: serde_yaml::Value = serde_yaml::from_str(src).unwrap();
        assert_eq!(maybe_lift(&v), Some(ParamRef::new("sel")));

        let src = "{ other: x }";
        let v: serde_yaml::Value = serde_yaml::from_str(src).unwrap();
        assert_eq!(maybe_lift(&v), None);
    }

    #[test]
    fn unknown_mark_errors() {
        let src = r#"
plot:
  - mark: fooBar
"#;
        let err = parse_spec(src, Format::Yaml).unwrap_err();
        match err {
            ParseError::UnknownName { name, surface, .. } => {
                assert_eq!(name, "fooBar");
                assert_eq!(surface, NameSurface::Mark);
            }
            other => panic!("expected UnknownName, got {other:?}"),
        }
    }

    #[test]
    fn unimplemented_mark_warns_with_stub() {
        // `voronoi` is a genuinely-unimplemented mark (no renderer/lowerer), so
        // it still warns. (cell was this test's stub until the density
        // marks promoted it — the swap keeps exactly one always-unimplemented
        // stand-in exercising the warning path.)
        let src = r#"
plot:
  - mark: voronoi
    x: a
    y: b
"#;
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::Unimplemented { name, .. } if name == "voronoi")));
    }

    #[test]
    fn version_match_rules() {
        assert!(version_matches("0.24.0"));
        assert!(version_matches("0.24.1"));
        assert!(version_matches("0.24"));
        assert!(version_matches("0.24.0-alpha.1"));
        assert!(!version_matches("0.23.9"));
        assert!(!version_matches("1.0.0"));
    }

    #[test]
    fn version_mismatch_warns() {
        let src = "meta:\n  version: 0.23.0\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::VersionMismatch { .. })));
    }

    #[test]
    fn version_match_no_warning() {
        let src = "meta:\n  version: 0.24.2\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(!out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::VersionMismatch { .. })));
    }

    #[test]
    fn version_absent_no_warning() {
        let src = "meta:\n  title: no version\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(!out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::VersionMismatch { .. })));
    }

    #[test]
    fn version_invalid_warns() {
        let src = "meta:\n  version: bogus\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::VersionMismatch { .. })));
    }

    #[test]
    fn strict_context_reject_dollar() {
        let src = "meta:\n  title: $dynamic\n";
        let err = parse_spec(src, Format::Yaml).unwrap_err();
        assert!(matches!(err, ParseError::StrictContextUnresolvedRef { .. }));
    }

    #[test]
    fn paramref_serialises_to_dollar_form() {
        // Round-trip a SpecValue::Param through YAML and confirm "$foo" shape.
        let v = SpecValue::Param(ParamRef::new("foo"));
        let s = serde_yaml::to_string(&SerSpecValue(&v)).unwrap();
        assert!(s.contains("$foo"));
    }

    #[test]
    fn ast_round_trip_idempotent() {
        let src = r#"
meta:
  title: rt
params:
  brush:
    select: crossfilter
plot:
  - mark: dot
    x: a
    y: b
    filterBy: $brush
"#;
        let a = parse_spec(src, Format::Yaml).expect("first parse");
        let serialised = serde_yaml::to_string(&a.spec).expect("serialise");
        let b = parse_spec(&serialised, Format::Yaml).expect("second parse");
        assert_eq!(a.spec, b.spec);
    }

    /// verification (spec-mandated): for every entry in
    /// [`LIFT_SURFACE_FIELDS`], placing that field on a Mark's option bag
    /// with a `"$foo"` string form produces `ValueOrParamRef::Param`.
    /// Parametrised — omissions surface as failures, not silent
    /// under-coverage. Mark is chosen as the universal parent because
    /// `Walker::lift_field` is uniformly called for all option-bag walks.
    #[test]
    fn lift_surface_parametrised_string_form() {
        for field in LIFT_SURFACE_FIELDS {
            let src = format!("mark: dot\n{field}: $foo\n");
            let out = parse_spec(&src, Format::Yaml)
                .unwrap_or_else(|e| panic!("parse failed for field `{field}`: {e}"));
            let root = out
                .spec
                .root
                .unwrap_or_else(|| panic!("no root for field `{field}`"));
            let m = match root {
                Component::Mark(m) => m,
                other => panic!("root was not a Mark for field `{field}`: {other:?}"),
            };
            let entry = m
                .options
                .get(*field)
                .unwrap_or_else(|| panic!("mark options has no `{field}` entry"));
            match entry {
                ValueOrParamRef::Param(r) => {
                    assert_eq!(
                        r.to_wire(),
                        "$foo",
                        "field `{field}` lifted, but wrong name"
                    );
                }
                ValueOrParamRef::Value(v) => {
                    panic!("field `{field}` did not lift from string form: kept as Value {v:?}")
                }
            }
        }
    }

    /// verification: same contract as the string-form parametrisation
    /// but with the object shorthand `{param: foo}` at every lift position.
    #[test]
    fn lift_surface_parametrised_object_form() {
        for field in LIFT_SURFACE_FIELDS {
            let src = format!("mark: dot\n{field}: {{ param: foo }}\n");
            let out = parse_spec(&src, Format::Yaml)
                .unwrap_or_else(|e| panic!("parse failed for field `{field}`: {e}"));
            let root = out
                .spec
                .root
                .unwrap_or_else(|| panic!("no root for field `{field}`"));
            let m = match root {
                Component::Mark(m) => m,
                other => panic!("root was not a Mark for field `{field}`: {other:?}"),
            };
            let entry = m
                .options
                .get(*field)
                .unwrap_or_else(|| panic!("mark options has no `{field}` entry"));
            match entry {
                ValueOrParamRef::Param(r) => {
                    assert_eq!(
                        r.to_wire(),
                        "$foo",
                        "field `{field}` lifted, but wrong name"
                    );
                }
                ValueOrParamRef::Value(v) => {
                    panic!("field `{field}` did not lift from object form: kept as Value {v:?}")
                }
            }
        }
    }

    /// **AC3.** `xyDomain` carries a `$param` reference the way `fxDomain` and
    /// `fyDomain` already do. The two parametrised tests above cover this
    /// once `xyDomain` is IN [`LIFT_SURFACE_FIELDS`], but they iterate the
    /// array rather than naming a field, so removing an entry only shrinks
    /// the loop instead of failing it; this test names `xyDomain` directly
    /// and reddens if it is ever removed from the list.
    #[test]
    fn xy_domain_lifts_a_param_reference() {
        let out = parse_spec("mark: dot\nxyDomain: $foo\n", Format::Yaml).expect("parse");
        let root = out.spec.root.expect("root");
        let m = match root {
            Component::Mark(m) => m,
            other => panic!("root was not a Mark: {other:?}"),
        };
        match m.options.get("xyDomain") {
            Some(ValueOrParamRef::Param(r)) => {
                assert_eq!(r.to_wire(), "$foo", "xyDomain lifted, but wrong name");
            }
            other => panic!("xyDomain did not lift a $param reference: {other:?}"),
        }
    }

    /// unknown keys under `meta` parse successfully and emit
    /// exactly one `ParseWarning::UnknownOption { path: "meta", key }`.
    /// Post-D2 contract (narrowed from fatal SchemaViolation).
    #[test]
    fn meta_unknown_key_warns() {
        let src = "meta:\n  credit: Observable\n  title: x\n";
        let out = parse_spec(src, Format::Yaml).expect("parses despite unknown meta key");
        let matches: Vec<_> = out
            .warnings
            .iter()
            .filter(|w| {
                matches!(
                    w,
                    ParseWarning::UnknownOption { path, key }
                        if path == "meta" && key == "credit"
                )
            })
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "expected one UnknownOption warning for meta.credit; got {:?}",
            out.warnings
        );
        // Typed accessor still filled.
        assert_eq!(out.spec.meta.as_ref().unwrap().title.as_deref(), Some("x"));
    }

    #[test]
    fn nonnumeric_plot_inset_warns_but_param_defers() {
        // A non-numeric plot inset degrades to absent AND names itself (not a
        // silent drop) — the "malformed" case.
        let bad = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\ninset: nope\n";
        let out = parse_spec(bad, Format::Yaml).expect("parses despite a bad inset");
        let n = out
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::NonNumericInset { attribute } if attribute == "inset"))
            .count();
        assert_eq!(
            n, 1,
            "one NonNumericInset naming `inset`; got {:?}",
            out.warnings
        );

        // Numeric inset: silent.
        let good = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\ninset: 5\n";
        let out2 = parse_spec(good, Format::Yaml).expect("parses");
        assert!(
            !out2
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::NonNumericInset { .. })),
            "a numeric inset must not warn; got {:?}",
            out2.warnings
        );

        // A lifted $param is a recorded deferral, not a typo — no warning.
        let param = "params:\n  pad: 5\ndata:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxInset: $pad\n";
        let out3 = parse_spec(param, Format::Yaml).expect("parses");
        assert!(
            !out3
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::NonNumericInset { .. })),
            "a $param inset defers silently; got {:?}",
            out3.warnings
        );
    }

    #[test]
    fn nonstring_label_warns_but_string_null_param_defer() {
        // A number for an axis label degrades to the derived title AND names
        // itself — mirroring the NonNumericInset parse-time check.
        let bad = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxLabel: 42\n";
        let out = parse_spec(bad, Format::Yaml).expect("parses despite a bad label");
        let n = out
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "xLabel"))
            .count();
        assert_eq!(
            n, 1,
            "one NonStringLabel naming `xLabel`; got {:?}",
            out.warnings
        );

        // A string override, an explicit null (suppress), and a lifted $param
        // (recorded deferral) all pass silently — for xLabel/yLabel AND title.
        // The `$p` cases exercise the `SpecValue::Param(_)` exclusion arm: a
        // lifted param defers without a warning (they'd spuriously warn if the
        // exclusion were dropped).
        for ok in [
            "yLabel: Travelers",
            "yLabel: null",
            "title: Weather",
            "title: null",
            "xLabel: $p",
            "title: $p",
        ] {
            let src = format!(
                "params:\n  p: 1\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{ok}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert!(
                !o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::NonStringLabel { .. })),
                "`{ok}` must not warn; got {:?}",
                o.warnings
            );
        }
        // A boolean title degrades and warns, naming `title`.
        let bt = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\ntitle: true\n";
        let obt = parse_spec(bt, Format::Yaml).expect("parses");
        assert!(
            obt.warnings.iter().any(
                |w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "title")
            ),
            "a boolean title warns naming `title`; got {:?}",
            obt.warnings
        );

        // `colorLabel` follows the same rule: non-string warns, while string,
        // `null`, empty string and `$param` pass without warning, and a
        // malformed `plotDefaults` entry warns once across multiple plots.
        let bad_cl = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\ncolorLabel: 42\n";
        let obcl = parse_spec(bad_cl, Format::Yaml).expect("parses");
        assert_eq!(
            obcl.warnings
                .iter()
                .filter(
                    |w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "colorLabel")
                )
                .count(),
            1,
            "one NonStringLabel naming `colorLabel`; got {:?}",
            obcl.warnings
        );
        for ok in [
            "colorLabel: quakes (capped at 110)",
            "colorLabel: null",
            "colorLabel: \"\"",
            "colorLabel: $p",
        ] {
            let src = format!(
                "params:\n  p: 1\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{ok}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert!(
                !o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::NonStringLabel { .. })),
                "`{ok}` must not warn; got {:?}",
                o.warnings
            );
        }
        let bad_defaults = "data:\n  t:\n    - { x: 1, y: 2 }\nplotDefaults:\n  colorLabel: 42\nvconcat:\n  - plot:\n      - { mark: dot, data: { from: t }, x: x, y: y }\n  - plot:\n      - { mark: dot, data: { from: t }, x: x, y: y }\n";
        let obd = parse_spec(bad_defaults, Format::Yaml).expect("parses");
        assert_eq!(
            obd.warnings
                .iter()
                .filter(
                    |w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "colorLabel")
                )
                .count(),
            1,
            "a malformed plotDefaults colorLabel warns once; got {:?}",
            obd.warnings
        );
    }

    #[test]
    fn invalid_tick_count_warns_but_valid_and_param_defer() {
        // AC4: a tick count that is not a whole number above zero degrades to
        // the default count AND names itself — mirroring the NonNumericInset /
        // NonStringLabel parse-time checks. `xTicks: -3` is the card's own
        // example.
        let bad = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxTicks: -3\n";
        let out = parse_spec(bad, Format::Yaml).expect("parses despite a bad tick count");
        let n = out
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::InvalidTickCount { attribute } if attribute == "xTicks"))
            .count();
        assert_eq!(
            n, 1,
            "one InvalidTickCount naming `xTicks`; got {:?}",
            out.warnings
        );

        // A valid whole number above zero, on either axis: silent.
        for ok in ["xTicks: 10", "yTicks: 4", "xTicks: 2.0", "xTicks: 1000"] {
            let src = format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{ok}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert!(
                !o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
                "`{ok}` must not warn; got {:?}",
                o.warnings
            );
        }

        // A lifted $param is a recorded deferral, not a typo — no warning.
        let param = "params:\n  n: 5\ndata:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxTicks: $n\n";
        let out3 = parse_spec(param, Format::Yaml).expect("parses");
        assert!(
            !out3
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
            "a $param tick count defers silently; got {:?}",
            out3.warnings
        );

        // Zero, a fraction and a count past the bound each warn too, not just a
        // negative literal; the bound itself is a count and stays silent.
        for bad_value in ["xTicks: 0", "yTicks: 2.5", "xTicks: 1001"] {
            let src = format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{bad_value}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses despite a bad tick count");
            assert!(
                o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
                "`{bad_value}` must warn; got {:?}",
                o.warnings
            );
        }
    }

    /// A malformed tick count under `plotDefaults` is named once, where it is
    /// declared, however many plots inherit it: the merge into each plot runs
    /// after `walk_plot`'s own check, so a bad default would otherwise be
    /// dropped without a word on the plots that inherit it.
    #[test]
    fn a_bad_plot_defaults_tick_count_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("xTicks: -3"), Format::Yaml).expect("parses");
        let named = bad
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::InvalidTickCount { attribute } if attribute == "xTicks"))
            .count();
        assert_eq!(
            named, 1,
            "one InvalidTickCount for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("xTicks: 3"), Format::Yaml).expect("parses");
        assert!(
            !good
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InvalidTickCount { .. })),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    fn axis_end_switch_warnings(out: &ParseOutput) -> Vec<&str> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InvalidAxisEndSwitch { attribute } => Some(attribute.as_str()),
                _ => None,
            })
            .collect()
    }

    /// An axis-end attribute that is no literal `true` or `false` is ignored by
    /// the resolver and named by the parser, so a plot that meant to start its
    /// axis at zero and wrote `"yes"` hears that the key was dropped. A literal
    /// switch and a lifted `$param` stay silent.
    #[test]
    fn an_invalid_axis_end_switch_warns_but_a_switch_and_a_param_stay_silent() {
        let spec = |attr: &str| {
            format!(
                "params:\n  z: true\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };
        for (attr, key) in [
            ("yZero: 'yes'", "yZero"),
            ("xZero: 1", "xZero"),
            ("yNice: 5", "yNice"),
            ("xNice: null", "xNice"),
            ("yNice: [1, 2]", "yNice"),
        ] {
            let out = parse_spec(&spec(attr), Format::Yaml).expect("parses despite a bad switch");
            assert_eq!(
                axis_end_switch_warnings(&out),
                vec![key],
                "`{attr}` must warn once, naming `{key}`; got {:?}",
                out.warnings
            );
        }
        for silent in [
            "yZero: true",
            "yZero: false",
            "xNice: true",
            "xNice: false",
            "yNice: $z",
        ] {
            let out = parse_spec(&spec(silent), Format::Yaml).expect("parses");
            assert!(
                axis_end_switch_warnings(&out).is_empty(),
                "`{silent}` must not warn; got {:?}",
                out.warnings
            );
        }
    }

    /// A malformed axis-end switch under `plotDefaults` is named once, where it
    /// is declared, however many plots inherit it — the same reasoning as
    /// [`a_bad_plot_defaults_grid_switch_warns_once_however_many_plots_inherit_it`].
    #[test]
    fn a_bad_plot_defaults_axis_end_switch_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("yNice: 'yes'"), Format::Yaml).expect("parses");
        assert_eq!(
            axis_end_switch_warnings(&bad),
            vec!["yNice"],
            "one InvalidAxisEndSwitch for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("yNice: true"), Format::Yaml).expect("parses");
        assert!(
            axis_end_switch_warnings(&good).is_empty(),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    fn axis_reverse_switch_warnings(out: &ParseOutput) -> Vec<&str> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InvalidAxisReverseSwitch { attribute } => Some(attribute.as_str()),
                _ => None,
            })
            .collect()
    }

    /// An axis-reverse attribute that is no literal `true` or `false` is ignored
    /// by the resolver and named by the parser, so a plot that meant to flip its
    /// axis and wrote `"yes"` hears that the key was dropped. A literal switch
    /// and a lifted `$param` stay silent.
    #[test]
    fn an_invalid_axis_reverse_switch_warns_but_a_switch_and_a_param_stay_silent() {
        let spec = |attr: &str| {
            format!(
                "params:\n  z: true\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };
        for (attr, key) in [
            ("yReverse: 'yes'", "yReverse"),
            ("xReverse: 1", "xReverse"),
            ("yReverse: null", "yReverse"),
            ("xReverse: [1, 2]", "xReverse"),
        ] {
            let out = parse_spec(&spec(attr), Format::Yaml).expect("parses despite a bad switch");
            assert_eq!(
                axis_reverse_switch_warnings(&out),
                vec![key],
                "`{attr}` must warn once, naming `{key}`; got {:?}",
                out.warnings
            );
        }
        for silent in [
            "yReverse: true",
            "yReverse: false",
            "xReverse: true",
            "xReverse: false",
            "yReverse: $z",
        ] {
            let out = parse_spec(&spec(silent), Format::Yaml).expect("parses");
            assert!(
                axis_reverse_switch_warnings(&out).is_empty(),
                "`{silent}` must not warn; got {:?}",
                out.warnings
            );
        }
    }

    /// A malformed axis-reverse switch under `plotDefaults` is named once, where
    /// it is declared, however many plots inherit it — the same reasoning as
    /// [`a_bad_plot_defaults_axis_end_switch_warns_once_however_many_plots_inherit_it`].
    #[test]
    fn a_bad_plot_defaults_axis_reverse_switch_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("yReverse: 'yes'"), Format::Yaml).expect("parses");
        assert_eq!(
            axis_reverse_switch_warnings(&bad),
            vec!["yReverse"],
            "one InvalidAxisReverseSwitch for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("yReverse: true"), Format::Yaml).expect("parses");
        assert!(
            axis_reverse_switch_warnings(&good).is_empty(),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    fn grid_switch_warnings(out: &ParseOutput) -> Vec<&str> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InvalidGridSwitch { attribute } => Some(attribute.as_str()),
                _ => None,
            })
            .collect()
    }

    /// A gridline attribute that is no literal `true` or `false` is ignored by
    /// the resolver and named by the parser, so a plot that meant to leave its
    /// gridlines out and wrote `"off"` hears that the key was dropped. A literal
    /// switch and a lifted `$param` stay silent.
    #[test]
    fn an_invalid_grid_switch_warns_but_a_switch_and_a_param_stay_silent() {
        let spec = |attr: &str| {
            format!(
                "params:\n  g: true\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };
        for (attr, key) in [
            ("yGrid: 'off'", "yGrid"),
            ("xGrid: 0", "xGrid"),
            ("grid: null", "grid"),
            ("grid: '#eeeeee'", "grid"),
            ("yGrid: [1, 2]", "yGrid"),
        ] {
            let out = parse_spec(&spec(attr), Format::Yaml).expect("parses despite a bad switch");
            assert_eq!(
                grid_switch_warnings(&out),
                vec![key],
                "`{attr}` must warn once, naming `{key}`; got {:?}",
                out.warnings
            );
        }
        for silent in [
            "grid: true",
            "grid: false",
            "xGrid: false",
            "yGrid: true",
            "yGrid: $g",
        ] {
            let out = parse_spec(&spec(silent), Format::Yaml).expect("parses");
            assert!(
                grid_switch_warnings(&out).is_empty(),
                "`{silent}` must not warn; got {:?}",
                out.warnings
            );
        }
    }

    /// A malformed gridline switch under `plotDefaults` is named once, where it
    /// is declared, however many plots inherit it — the same reasoning as
    /// [`a_bad_plot_defaults_tick_count_warns_once_however_many_plots_inherit_it`].
    #[test]
    fn a_bad_plot_defaults_grid_switch_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("yGrid: 'off'"), Format::Yaml).expect("parses");
        assert_eq!(
            grid_switch_warnings(&bad),
            vec!["yGrid"],
            "one InvalidGridSwitch for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("yGrid: false"), Format::Yaml).expect("parses");
        assert!(
            grid_switch_warnings(&good).is_empty(),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    fn tick_format_warnings(out: &ParseOutput) -> Vec<(&str, &str)> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InvalidTickFormat { attribute, value } => {
                    Some((attribute.as_str(), value.as_str()))
                }
                _ => None,
            })
            .collect()
    }

    /// A tick format that is neither a number format nor a date format degrades
    /// to the axis's default text AND names the key and the value:
    /// `xTickFormat: "~~"` is the card's own example. A format the reader takes,
    /// a date format, `null` and a lifted `$param` say nothing.
    #[test]
    fn invalid_tick_format_warns_but_a_format_a_date_and_a_param_defer() {
        let spec = |attr: &str| {
            format!(
                "params:\n  f: s\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };

        let out = parse_spec(&spec("xTickFormat: \"~~\""), Format::Yaml).expect("parses");
        assert_eq!(
            tick_format_warnings(&out),
            [("xTickFormat", "~~")],
            "one warning naming the key and the value; got {:?}",
            out.warnings
        );

        // Either axis, and a value that is not a string.
        let out = parse_spec(&spec("yTickFormat: 5"), Format::Yaml).expect("parses");
        assert_eq!(tick_format_warnings(&out), [("yTickFormat", "5")]);
        let out = parse_spec(&spec("xTickFormat: [s]"), Format::Yaml).expect("parses");
        assert_eq!(
            tick_format_warnings(&out),
            [("xTickFormat", "<non-string>")]
        );

        // The formats of the vendored corpus, the specifiers d3-format reads
        // that it does not, the date formats this build reads, `null` and a
        // `$param`: silent.
        for ok in [
            "xTickFormat: s",
            "yTickFormat: d",
            "yTickFormat: '%'",
            "yTickFormat: '+f'",
            "xTickFormat: '.2s'",
            "xTickFormat: ',d'",
            "xTickFormat: '$,.2f'",
            "xTickFormat: '%b'",
            "xTickFormat: '%Y-%m-%d'",
            "xTickFormat: null",
            "xTickFormat: $f",
        ] {
            let out = parse_spec(&spec(ok), Format::Yaml).expect("parses");
            assert!(
                tick_format_warnings(&out).is_empty(),
                "`{ok}` must not warn; got {:?}",
                out.warnings
            );
        }

        // Other unreadable specifiers warn too, not just the one in the card.
        for bad in [".f", "d3", "++f", "1,0d"] {
            let out =
                parse_spec(&spec(&format!("xTickFormat: '{bad}'")), Format::Yaml).expect("parses");
            assert_eq!(
                tick_format_warnings(&out),
                [("xTickFormat", bad)],
                "`{bad}` must warn"
            );
        }
    }

    fn unread_directive_warnings(out: &ParseOutput) -> Vec<(&str, &str, &str)> {
        out.warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::UnreadDateDirective {
                    attribute,
                    value,
                    directive,
                } => Some((attribute.as_str(), value.as_str(), directive.as_str())),
                _ => None,
            })
            .collect()
    }

    /// A date format with a directive this build does not read degrades to the
    /// axis's default text AND names the key, the value and the directive. It
    /// is a different warning from a value that is no format at all, and the two
    /// never both fire for one value.
    #[test]
    fn a_date_format_with_an_unread_directive_names_the_key_the_value_and_the_directive() {
        let spec = |attr: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{attr}\n"
            )
        };

        for (written, directive) in [
            ("%K", "%K"),
            ("%Y-%-K", "%-K"),
            ("%b %", "%"),
            ("%Y-%m-%F", "%F"),
        ] {
            let out = parse_spec(&spec(&format!("yTickFormat: '{written}'")), Format::Yaml)
                .expect("parses");
            assert_eq!(
                unread_directive_warnings(&out),
                [("yTickFormat", written, directive)],
                "`{written}` must name `{directive}`; got {:?}",
                out.warnings
            );
            assert!(
                tick_format_warnings(&out).is_empty(),
                "`{written}` is a date format and not `InvalidTickFormat`: {:?}",
                out.warnings
            );
        }

        // A value that names no directive at all is the other warning.
        let out = parse_spec(&spec("xTickFormat: 'abc'"), Format::Yaml).expect("parses");
        assert!(unread_directive_warnings(&out).is_empty());
        assert_eq!(tick_format_warnings(&out), [("xTickFormat", "abc")]);
    }

    /// A malformed tick format under `plotDefaults` is named once, where it is
    /// declared, however many plots inherit it, for the reason a bad tick count
    /// is: the merge into each plot runs after `walk_plot`'s own check.
    #[test]
    fn a_bad_plot_defaults_tick_format_warns_once_however_many_plots_inherit_it() {
        let two_plots = |defaults: &str| {
            format!(
                "data:\n  t:\n    - {{ x: 1, y: 2 }}\nplotDefaults:\n  {defaults}\nvconcat:\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - plot:\n      - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n"
            )
        };
        let bad = parse_spec(&two_plots("yTickFormat: \"~~\""), Format::Yaml).expect("parses");
        assert_eq!(
            tick_format_warnings(&bad),
            [("yTickFormat", "~~")],
            "one warning for the one default; got {:?}",
            bad.warnings
        );

        let good = parse_spec(&two_plots("yTickFormat: s"), Format::Yaml).expect("parses");
        assert!(
            tick_format_warnings(&good).is_empty(),
            "a valid default must not warn; got {:?}",
            good.warnings
        );
    }

    #[test]
    fn unknown_projection_warns_but_supported_defer() {
        // A name outside Mosaic's `ProjectionName` vocabulary resolves to no
        // projection, so the `dot` below draws as an unprojected scatter, AND
        // names itself — mirroring the NonStringLabel check. `mollweide` is a real d3 EXTENSION projection
        // rather than a typo, which is the case worth naming: it is the shape of
        // request this warning exists to answer.
        let bad = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nprojectionType: mollweide\n";
        let out = parse_spec(bad, Format::Yaml).expect("parses despite unsupported projection");
        assert!(
            out.warnings.iter().any(
                |w| matches!(w, ParseWarning::UnknownProjection { value } if value == "mollweide")
            ),
            "one UnknownProjection naming `mollweide`; got {:?}",
            out.warnings
        );

        // Supported projections and a lifted $param pass silently.
        for ok in [
            "projectionType: albers",
            "projectionType: albers-usa",
            "projectionType: equirectangular",
            "projectionType: mercator",
            "projectionType: orthographic",
            "projectionType: equal-earth",
            "projectionType: transverse-mercator",
            "projectionType: $p",
        ] {
            let src = format!(
                "params:\n  p: 1\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n{ok}\n"
            );
            let o = parse_spec(&src, Format::Yaml).expect("parses");
            assert!(
                !o.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::UnknownProjection { .. })),
                "`{ok}` must not warn; got {:?}",
                o.warnings
            );
        }
    }

    /// **`projectionType` on a MARK is a key no lowerer and no renderer reads.**
    /// Mosaic has no mark-level projection: a projection is a plot attribute and
    /// it replaces the plot's x and y scales, so a mark cannot ask for a
    /// different one. This
    /// build read one for a while, which made the mark option and the plot
    /// attribute two mechanisms with nothing arbitrating between them.
    ///
    /// It now reports as `UnconsumedMarkOption` like `curve` does — including
    /// when the value IS one of Mosaic's names, which is the case a reader would
    /// otherwise expect to work.
    #[test]
    fn a_mark_level_projection_is_a_key_nothing_reads() {
        let mark = |opts: &str| {
            format!("data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y, {opts} }}\n")
        };
        for value in ["mercator", "equal-earth", "mollweide"] {
            let out = parse_spec(&mark(&format!("projectionType: {value}")), Format::Yaml)
                .expect("parses");
            assert!(
                out.warnings.iter().any(|w| matches!(
                    w,
                    ParseWarning::UnconsumedMarkOption { mark, key }
                        if mark == "dot" && key == "projectionType"
                )),
                "`projectionType: {value}` on a mark must report as unconsumed; got {:?}",
                out.warnings
            );
            // And it is NOT judged as a projection name — the vocabulary check
            // is the plot attribute's alone, so a mark-level name neither
            // resolves nor warns about resolving.
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::UnknownProjection { .. })),
                "a mark-level value is not judged as a projection name; got {:?}",
                out.warnings
            );
        }
    }

    /// A mark that asks for `aspectRatio: 1` on a plot that names a
    /// `projectionType` is refused the combination. The warning is what tells the
    /// author; `ChannelMap::equal_aspect` is what makes it true, and
    /// `crates/brightfield-render/tests/projected_point_map.rs` holds that half.
    #[test]
    fn aspect_ratio_alongside_a_projection_warns() {
        let plot = |mark_opts: &str, attrs: &str| {
            format!("data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y{mark_opts} }}\n{attrs}")
        };
        let out = parse_spec(
            &plot(", aspectRatio: 1", "projectionType: mercator\n"),
            Format::Yaml,
        )
        .expect("parses");
        assert!(
            out.warnings.iter().any(
                |w| matches!(w, ParseWarning::AspectRatioWithProjection { mark } if mark == "dot")
            ),
            "asking for both warns naming the mark; got {:?}",
            out.warnings
        );

        // Each alone is silent — the warning is about the COMBINATION, and
        // without these two a warning that fired on `aspectRatio` alone would
        // pass the assertion above.
        for (mark_opts, attrs) in [(", aspectRatio: 1", ""), ("", "projectionType: mercator\n")] {
            let out = parse_spec(&plot(mark_opts, attrs), Format::Yaml).expect("parses");
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::AspectRatioWithProjection { .. })),
                "`{mark_opts}` / `{attrs}` alone must not warn; got {:?}",
                out.warnings
            );
        }

        // An `aspectRatio` on a plot naming a projection this build cannot draw
        // is not the refusal — the plot names no projection, so the mark keeps
        // its equal-aspect frame and hears about the name instead.
        let out = parse_spec(
            &plot(", aspectRatio: 1", "projectionType: mollweide\n"),
            Format::Yaml,
        )
        .expect("parses");
        assert!(
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::AspectRatioWithProjection { .. })),
            "an unrecognised projection does not displace `aspectRatio`; got {:?}",
            out.warnings
        );
        assert!(
            out.warnings.iter().any(
                |w| matches!(w, ParseWarning::UnknownProjection { value } if value == "mollweide")
            ),
            "the unrecognised name is what the author hears about; got {:?}",
            out.warnings
        );
    }

    /// **A mark whose kind cannot project is not drawn, and is named.** A plot
    /// that carries a projection has axes in the projection's planar units; a
    /// `barY` or a `line` on it would draw its raw columns against those axes,
    /// which is a second coordinate system laid over the first.
    ///
    /// `crates/brightfield-render`'s `scene::render_entry` is what makes the
    /// "not drawn" half true; this is the half that tells the author.
    #[test]
    fn a_mark_that_cannot_project_is_named_rather_than_drawn() {
        let plot = |kind: &str, attrs: &str| {
            format!("data:\n  t:\n    - {{ x: 1, y: 2 }}\nplot:\n  - {{ mark: {kind}, data: {{ from: t }}, x: x, y: y }}\n{attrs}")
        };
        // `dot` and `geo` draw through a projection; nothing else does.
        for kind in ["dot", "geo"] {
            let out = parse_spec(&plot(kind, "projectionType: orthographic\n"), Format::Yaml)
                .expect("parses");
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::MarkCannotProject { .. })),
                "`{kind}` draws through a projection; got {:?}",
                out.warnings
            );
        }
        for kind in ["line", "barY", "rectY", "text"] {
            let out = parse_spec(&plot(kind, "projectionType: orthographic\n"), Format::Yaml)
                .expect("parses");
            assert!(
                out.warnings.iter().any(|w| matches!(
                    w,
                    ParseWarning::MarkCannotProject { mark, projection }
                        if mark == kind && projection == "orthographic"
                )),
                "`{kind}` cannot project and must be named; got {:?}",
                out.warnings
            );
            // The control: the SAME mark on a plot naming no projection is
            // silent, so the warning is about the projection and not the kind.
            let bare = parse_spec(&plot(kind, ""), Format::Yaml).expect("parses");
            assert!(
                !bare
                    .warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::MarkCannotProject { .. })),
                "`{kind}` on an unprojected plot is fine; got {:?}",
                bare.warnings
            );
        }
    }

    /// **An interval brush over a curved projection is refused, and named.** The
    /// warning is here; `analysis::build_brushable_bindings` is what stops the
    /// interactor being installed, held by
    /// `an_interval_brush_is_not_installed_over_a_curved_projection`.
    #[test]
    fn an_interval_brush_over_a_curved_projection_warns() {
        let plot = |interactor: &str, projection: &str| {
            format!(
                "params:\n  sel: {{ select: crossfilter }}\ndata:\n  t:\n    - {{ x: 1, y: 2 }}\n\
                 plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: y }}\n  \
                 - {{ select: {interactor}, as: $sel }}\nprojectionType: {projection}\n"
            )
        };
        for interactor in ["intervalX", "intervalY", "intervalXY"] {
            // Separable: the per-axis inverse is exact, so the brush stands.
            for ok in ["equirectangular", "mercator", "identity", "reflect-y"] {
                let out = parse_spec(&plot(interactor, ok), Format::Yaml).expect("parses");
                assert!(
                    !out.warnings.iter().any(|w| matches!(
                        w,
                        ParseWarning::IntervalBrushUnderCurvedProjection { .. }
                    )),
                    "`{interactor}` under `{ok}` inverts per axis; got {:?}",
                    out.warnings
                );
            }
            // Curved: no rectangle of degrees stands behind the swept pixels.
            for curved in ["orthographic", "albers", "equal-earth", "conic-conformal"] {
                let out = parse_spec(&plot(interactor, curved), Format::Yaml).expect("parses");
                assert!(
                    out.warnings.iter().any(|w| matches!(
                        w,
                        ParseWarning::IntervalBrushUnderCurvedProjection { interactor: i, projection: p }
                            if i == interactor && p == curved
                    )),
                    "`{interactor}` under `{curved}` must be refused; got {:?}",
                    out.warnings
                );
            }
        }
    }

    #[test]
    fn dollar_in_label_text_degrades_to_derive_round_trip() {
        // A label whose text contains a bare `$ident` (a currency/unit literal
        // like "Cost in $usd") is lifted to an Expression at parse time, so it
        // can't be used verbatim — it warns NonStringLabel and the axis falls
        // back to its derived field-name title. Same substrate as a lifted
        // $param label (recorded deferral); pinned here as a parse→resolve round
        // trip so the documented degrade can't silently change.
        use crate::ast::Component;
        use crate::layout::{resolve_axis_titles, AxisTitle};
        let src = "data:\n  t:\n    - { x: 1, y: 2 }\nplot:\n  - { mark: dot, data: { from: t }, x: x, y: y }\nxLabel: Cost in $usd\n";
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(
            out.warnings.iter().any(
                |w| matches!(w, ParseWarning::NonStringLabel { attribute } if attribute == "xLabel")
            ),
            "a $-in-text label warns; got {:?}",
            out.warnings
        );
        let plot = match out.spec.root {
            Some(Component::Plot(p)) => p,
            other => panic!("expected a plot root, got {other:?}"),
        };
        assert_eq!(
            resolve_axis_titles(&plot).x,
            AxisTitle::Derive,
            "a $-in-text xLabel degrades to the derived title"
        );
    }

    /// unknown keys on mark option bags are accepted silently
    /// (open bag — no warning, no error).
    #[test]
    fn mark_unknown_option_is_accepted() {
        let src = "mark: dot\nweirdKey: 42\n";
        let out = parse_spec(src, Format::Yaml).expect("parses with unknown mark option");
        // No UnknownOption warnings for mark option bags — they are open.
        assert!(
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::UnknownOption { .. })),
            "mark options are open bags; no UnknownOption warnings expected, got {:?}",
            out.warnings
        );
        // Value is present in the options.
        let m = match out.spec.root.unwrap() {
            Component::Mark(m) => m,
            _ => panic!("not a mark"),
        };
        assert!(m.options.contains_key("weirdKey"));
    }

    /// Statistical-mark options pass parser cleanly
    /// (no SchemaViolation, no UnknownOption warning).
    #[test]
    fn statistical_mark_options_accepted() {
        let cases = [
            ("density", "bandwidth: 0.5"),
            ("density", "normalize: \"max\""),
            ("density", "stack: true"),
            ("densityX", "thresholds: 32"),
            ("regressionY", "ci: 0.95"),
            ("regressionY", "stroke: \"red\""),
        ];
        for (mark, opt) in cases {
            let src = format!("mark: {mark}\n{opt}\n");
            let out = parse_spec(&src, Format::Yaml).expect("parses statistical mark");
            assert!(
                !out.warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::UnknownOption { .. })),
                "no UnknownOption warning for {mark}/{opt}; got {:?}",
                out.warnings
            );
        }
    }

    // -----------------------------------------------------------------------
    // Self-aggregating channel transforms (fill/r {count:}/{avg:})
    // -----------------------------------------------------------------------

    use crate::ast::{AggregateFunc, BinOperand};

    fn mark_channel(src: &str, channel: &str) -> ValueOrParamRef<SpecValue> {
        let out = parse_spec(src, Format::Yaml).expect("parses");
        let m = match out.spec.root.expect("root") {
            Component::Mark(m) => m,
            other => panic!("expected mark, got {other:?}"),
        };
        m.options.get(channel).expect("channel present").clone()
    }

    /// `fill: {count:}` (flights-hexbin / mark-types) parses to a
    /// typed count aggregate with no source column.
    #[test]
    fn fill_count_parses_to_aggregate() {
        let entry = mark_channel("mark: hexbin\nfill: { count: }\n", "fill");
        assert_eq!(
            entry,
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            })
        );
    }

    /// `fill: {avg: score_value}` (wnba-shots) parses to a typed avg
    /// aggregate carrying its source column.
    #[test]
    fn fill_avg_parses_to_aggregate_with_column() {
        let entry = mark_channel("mark: hexbin\nfill: { avg: score_value }\n", "fill");
        assert_eq!(
            entry,
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Avg,
                column: Some("score_value".to_string()),
            })
        );
    }

    /// `r: {count:}` (wnba-shots) parses to an aggregate on the r
    /// channel — recorded, deferred at execution, NOT a parse error.
    #[test]
    fn r_count_parses_to_aggregate() {
        let out = parse_spec("mark: hexbin\nr: { count: }\n", Format::Yaml).expect("parses");
        let m = match out.spec.root.unwrap() {
            Component::Mark(m) => m,
            _ => panic!("mark"),
        };
        assert_eq!(
            m.options.get("r"),
            Some(&ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }))
        );
        assert!(
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::UnknownAggregate { .. })),
            "count is a recognised aggregate — no warning"
        );
    }

    /// `mean` is an accepted alias for `avg`.
    #[test]
    fn mean_aliases_avg() {
        let entry = mark_channel("mark: hexbin\nfill: { mean: v }\n", "fill");
        assert_eq!(
            entry,
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Avg,
                column: Some("v".to_string()),
            })
        );
    }

    /// an UNKNOWN aggregate name warns (naming it) and degrades to a
    /// plain object — never a silent column lookup for a column named after the
    /// key. The renderer's channel extraction ignores the object.
    #[test]
    fn unknown_aggregate_warns_and_degrades() {
        let out = parse_spec("mark: hexbin\nfill: { stdev: v }\n", Format::Yaml).expect("parses");
        assert!(
            out.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::UnknownAggregate { field, name }
                    if field == "fill" && name == "stdev"
            )),
            "expected UnknownAggregate for fill.stdev, got {:?}",
            out.warnings
        );
        let m = match out.spec.root.unwrap() {
            Component::Mark(m) => m,
            _ => panic!("mark"),
        };
        // Degraded to an object, NOT an aggregate and NOT a column ref.
        assert!(matches!(
            m.options.get("fill"),
            Some(ValueOrParamRef::Value(SpecValue::Object(_)))
        ));
    }

    // -----------------------------------------------------------------------
    // Positional bin + count (the rect histogram idiom)
    // -----------------------------------------------------------------------

    /// A `rectY` binding `{bin: col}` on one positional channel and `{count:}`
    /// on the other lifts BOTH, as a pair — with the `steps:` hint carried.
    #[test]
    fn a_rect_bin_and_count_pair_lifts_together() {
        let src = "mark: rectY\nx: { bin: delay, steps: 60 }\ny: { count: }\nfill: steelblue\n";
        assert_eq!(
            mark_channel(src, "x"),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("delay".to_string()),
                steps: Some(60),
            })
        );
        assert_eq!(
            mark_channel(src, "y"),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            })
        );
        // The transpose, and the bare `{bin: col}` with no hint.
        assert_eq!(
            mark_channel("mark: rectX\nx: { count: }\ny: { bin: delay }\n", "y"),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("delay".to_string()),
                steps: None,
            })
        );
    }

    /// Every refusal, in one place. Each leaves the channels as plain objects,
    /// which is what keeps the uncomputed-transform diagnostic firing. The
    /// one grouping channel the lowerer CAN carry — a column-valued `fill` —
    /// is pinned separately, as a LIFT rather than a refusal, in
    /// [`a_column_valued_fill_still_lifts_the_bin_as_a_stack`].
    #[test]
    fn the_bin_lift_refuses_everything_it_cannot_compute() {
        let refused = |src: &str, why: &str| {
            let entry = mark_channel(src, if src.contains("y: { bin") { "y" } else { "x" });
            assert!(
                !matches!(entry, ValueOrParamRef::Value(SpecValue::Bin { .. })),
                "{why}: lifted anyway ({entry:?})"
            );
        };
        // A mark kind with no binning lowerer.
        refused(
            "mark: dot\nx: { bin: delay }\ny: { count: }\n",
            "only the rect family bins positionally",
        );
        // Half the idiom: a bin with nothing to aggregate.
        refused(
            "mark: rectY\nx: { bin: delay }\ny: value\n",
            "a bin with no count opposite it has nothing to group",
        );
        // An explicit `z`, whatever the fill.
        refused(
            "mark: rectY\nx: { bin: delay }\ny: { count: }\nz: version\nfill: steelblue\n",
            "`z` is Mosaic's grouping channel",
        );
        // A field-valued `stroke`: a rect draws no per-row stroke, so a
        // split on it would be invisible.
        refused(
            "mark: rectY\nx: { bin: delay }\ny: { count: }\nstroke: version\nfill: steelblue\n",
            "a rect reads no per-row stroke column",
        );
        // A non-string binding on a colour channel (here a map): not a
        // colour constant, and not a column name either.
        refused(
            "mark: rectY\nx: { bin: delay }\ny: { count: }\nfill: { sql: 'a + b' }\n",
            "a non-string binding on a colour channel is neither literal nor column",
        );
        // A modifier the lowerer does not honour. Honouring the `bin` and
        // ignoring the modifier would draw a chart nobody asked for.
        refused(
            "mark: rectY\nx: { bin: delay, interval: day }\ny: { count: }\n",
            "an unknown modifier beside the bin",
        );
        // A bin over an aggregate: one number per group is not a value each
        // row carries, so there is nothing to cut into bins.
        refused(
            "mark: rectY\nx: { bin: { agg: 'sum(a)' } }\ny: { count: }\n",
            "the bin must name a column or a row-level expression",
        );
        // An expression carrying a key beside its `sql:`. Mosaic's `label:`
        // titles the axis, which this lift has nowhere to carry, so it is
        // refused rather than dropped.
        refused(
            "mark: rectY\nx: { bin: { sql: 'a + b', label: Total } }\ny: { count: }\n",
            "an expression key the lift does not honour",
        );
    }

    /// A bin takes an expression as well as a column, in the spelling
    /// Mosaic's spec gives an expression anywhere it takes a transform field:
    /// a map whose one key is `sql:`.
    #[test]
    fn bin_takes_an_expression() {
        let src = "mark: rectY\nx: { bin: { sql: '\"revenue\" / 1e9' } }\ny: { count: }\n";
        assert_eq!(
            mark_channel(src, "x"),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Expression("\"revenue\" / 1e9".to_string()),
                steps: None,
            })
        );
    }

    /// An expression that is one bare column name is that column. Lifted as
    /// an expression, the bin would project a second `revenue` beside the
    /// source's own.
    #[test]
    fn an_expression_naming_one_column_bins_that_column() {
        let src = "mark: rectY\nx: { bin: { sql: revenue } }\ny: { count: }\n";
        assert_eq!(
            mark_channel(src, "x"),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("revenue".to_string()),
                steps: None,
            })
        );
    }

    /// The one grouping channel the lowerer CAN carry: a `fill:` naming a
    /// column lifts the bin exactly as a plain histogram does.
    /// `RectLowerer` carries the column into the GROUP BY and stacks the
    /// segments it produces, so the refusal pinned in
    /// [`the_bin_lift_refuses_everything_it_cannot_compute`] does not reach
    /// this case.
    #[test]
    fn a_column_valued_fill_still_lifts_the_bin_as_a_stack() {
        let entry = mark_channel(
            "mark: rectY\nx: { bin: delay }\ny: { count: }\nfill: version\n",
            "x",
        );
        assert_eq!(
            entry,
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("delay".to_string()),
                steps: None,
            })
        );
    }

    /// A CSS colour keyword that is also a COLUMN of the mark's own source
    /// still draws, and says so.
    ///
    /// **The histogram must still lift.** Refusing it would blank a frame
    /// Mosaic renders, over a grouping the spec never asked for. Only the
    /// author's intent is in doubt, which no amount of parsing can settle —
    /// hence a warning and not a refusal. This pins both halves at once,
    /// because getting the warning right while quietly dropping the picture is
    /// the failure that shipped here first.
    ///
    /// Two sources make it a test of the RESOLUTION rather than of the keyword:
    /// identical mark text, one source with a `gold` column and one without,
    /// same lifted result, different diagnostic.
    #[test]
    fn a_colour_name_that_is_also_a_column_still_lifts_and_says_so() {
        let spec = |rows: &str| {
            format!(
                "data:\n  obs: {rows}\nplot:\n  - mark: rectY\n    data: {{ from: obs }}\n    \
                 x: {{ bin: v }}\n    y: {{ count: }}\n    fill: gold\n"
            )
        };
        let parse = |src: &str| parse_spec(src, Format::Yaml).expect("parses");

        // No `gold` column: `fill: gold` is unambiguously the colour, the pair
        // lifts, and nothing is said.
        let clean = parse(&spec("[ { v: 1 }, { v: 2 } ]"));
        let mark = match &clean.spec.root {
            Some(Component::Plot(p)) => match &p.items[0] {
                Component::Mark(m) => m.clone(),
                other => panic!("expected mark, got {other:?}"),
            },
            other => panic!("expected plot, got {other:?}"),
        };
        assert!(
            matches!(
                mark.options.get("x"),
                Some(ValueOrParamRef::Value(SpecValue::Bin { .. }))
            ),
            "an unshadowed colour keyword still lifts: {:?}",
            mark.options.get("x")
        );
        assert!(
            !clean
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::ColourNameShadowsColumn { .. })),
            "nothing to shadow, so nothing to say: {:?}",
            clean.warnings
        );

        // Same mark, a source that HAS a `gold` column. The lift is identical;
        // the only difference is that the collision is named.
        let shadowed = parse(&spec("[ { v: 1, gold: 3 }, { v: 2, gold: 4 } ]"));
        let mark = match &shadowed.spec.root {
            Some(Component::Plot(p)) => match &p.items[0] {
                Component::Mark(m) => m.clone(),
                other => panic!("expected mark, got {other:?}"),
            },
            other => panic!("expected plot, got {other:?}"),
        };
        assert!(
            matches!(
                mark.options.get("x"),
                Some(ValueOrParamRef::Value(SpecValue::Bin { .. }))
            ),
            "a shadowed colour name must not blank a frame Mosaic renders: {:?}",
            mark.options.get("x")
        );
        let uncomputed: Vec<String> = shadowed
            .warnings
            .iter()
            .filter(|w| matches!(w, ParseWarning::UnconsumedChannelTransform { .. }))
            .map(ToString::to_string)
            .collect();
        assert!(
            uncomputed.is_empty(),
            "the pair lifted, so neither channel is uncomputed: {uncomputed:?}"
        );

        // And the collision names itself, so an author who meant the column
        // learns that the spec does not say so.
        let said = shadowed
            .warnings
            .iter()
            .find(|w| matches!(w, ParseWarning::ColourNameShadowsColumn { .. }))
            .map(ToString::to_string)
            .expect("the shadow must be reported");
        assert!(
            said.contains("fill: gold"),
            "names what was written: {said}"
        );
        assert!(said.contains('`'), "quotes the names: {said}");
        assert!(
            said.contains("obs"),
            "names the source that has the column: {said}"
        );

        // The three above pin the message's SHAPE — which names it mentions —
        // and the false message this line replaced satisfied every one, so they
        // are not enough on their own. What follows pins CLAIMS.
        //
        // Both are stated as bans on saying something FALSE, never as a
        // required phrase. An earlier attempt asserted the exact wording and
        // rejected a truer rewrite for not matching it; a message can be
        // rephrased freely, it just may not assert either of these.
        assert!(
            !said.contains("z: "),
            "must not offer `z:` as the remedy — it is dead advice. `z` is a \
             GROUPING_CHANNEL_FIELD, so it refuses the lift, and nothing in the \
             render path reads it: a spec that takes the advice draws a blank \
             frame. Measured, not reasoned — {said}"
        );
        assert!(
            !said.contains("uncomputed"),
            "must not say the pair was left uncomputed: it lifted, and the \
             assertion above proves it — {said}"
        );
        assert!(
            !said.contains("default colour"),
            "must not say the bars stay the default colour: a colour keyword \
             now reaches the canvas, and this clause outlived the gap it \
             described. `crates/brightfield-shell/tests/colour_literals.rs` \
             renders `fill: gold` over a source WITH a `gold` column and reads \
             #ffd700 off the picture — {said}"
        );
    }

    /// The shadow check reads the mark's OWN source, reads the whole file, and
    /// reads every row of it.
    ///
    /// Four failure modes it would be easy to ship: keying off any inline
    /// source rather than the one the mark names (which would report a
    /// collision over a source that does not have the column), depending on
    /// `data:` preceding `plot:` in the document, which is the author's key
    /// order and not a guarantee, harvesting only the first row's keys, which
    /// misses a ragged source, and mistaking the `file:` gap for coverage.
    #[test]
    fn the_shadow_is_resolved_against_the_marks_own_source_whatever_the_key_order() {
        let quiet = |src: &str| {
            let out = parse_spec(src, Format::Yaml).expect("parses");
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::ColourNameShadowsColumn { .. }))
        };
        // `plot:` written first, `data:` last: the harvest is a pre-pass, so
        // the column is still found.
        assert!(
            !quiet(
                "plot:\n  - mark: rectY\n    data: { from: obs }\n    x: { bin: v }\n    \
                 y: { count: }\n    fill: gold\ndata:\n  obs: [ { v: 1, gold: 3 } ]\n"
            ),
            "a source declared after the mark that reads it is still its source"
        );
        // A `gold` column on a DIFFERENT source is not this mark's problem.
        assert!(
            quiet(
                "data:\n  obs: [ { v: 1 } ]\n  other: [ { gold: 3 } ]\nplot:\n  - mark: rectY\n    \
                 data: { from: obs }\n    x: { bin: v }\n    y: { count: }\n    fill: gold\n"
            ),
            "the shadow is per-source, not per-document"
        );
        // A RAGGED source: `gold` appears only on the second row. Inline rows
        // are free-form mappings, so the column set is the union of every
        // row's keys and not the first row's. Harvesting one row would go
        // quiet here, which is the expensive direction to be wrong in — the
        // author who meant the column would never learn they lost it.
        assert!(
            !quiet(
                "data:\n  obs: [ { v: 1 }, { v: 2, gold: 3 } ]\nplot:\n  - mark: rectY\n    \
                 data: { from: obs }\n    x: { bin: v }\n    y: { count: }\n    fill: gold\n"
            ),
            "the column set is the union of every row's keys, not the first row's"
        );
        // A `file:` source carries no schema here, so the same spec is
        // unresolvable and keeps the reference reading. This is the honest
        // limit of the check, and pinning it stops it being mistaken for
        // coverage it does not have.
        assert!(
            quiet(
                "data:\n  obs: { file: obs.parquet }\nplot:\n  - mark: rectY\n    \
                 data: { from: obs }\n    x: { bin: v }\n    y: { count: }\n    fill: gold\n"
            ),
            "nothing in the parse path knows a parquet's columns"
        );
    }

    /// The lifted pair re-serialises to the shape it was written in, so
    /// `parse → serialise → parse` stays idempotent. The `steps:` key appears
    /// only when the spec wrote one.
    #[test]
    fn a_lifted_bin_re_serialises_to_its_wire_form() {
        for src in [
            "mark: rectY\nx: { bin: delay }\ny: { count: }\n",
            "mark: rectY\nx: { bin: delay, steps: 60 }\ny: { count: }\n",
            "mark: rectY\nx: { bin: { sql: '\"revenue\" / 1e9' } }\ny: { count: }\n",
        ] {
            let first = parse_spec(src, Format::Yaml).expect("parses");
            let wire = serialise_spec(&first.spec).expect("serialises");
            let second = parse_spec(&wire, Format::Yaml).expect("re-parses");
            assert_eq!(
                first.spec, second.spec,
                "round trip changed the spec; wire form was:\n{wire}"
            );
        }
        let wire = serialise_spec(
            &parse_spec(
                "mark: rectY\nx: { bin: delay }\ny: { count: }\n",
                Format::Yaml,
            )
            .expect("parses")
            .spec,
        )
        .expect("serialises");
        assert!(
            !wire.contains("steps"),
            "a spec that took the default must not gain a `steps` key: {wire}"
        );
    }

    /// plain column/literal/param fill channels are untouched by
    /// aggregate detection.
    #[test]
    fn plain_fill_channels_untouched() {
        // String column.
        assert_eq!(
            mark_channel("mark: dot\nfill: species\n", "fill"),
            ValueOrParamRef::Value(SpecValue::String("species".to_string()))
        );
        // Literal colour.
        assert_eq!(
            mark_channel("mark: dot\nfill: steelblue\n", "fill"),
            ValueOrParamRef::Value(SpecValue::String("steelblue".to_string()))
        );
        // Param ref still lifts to the outer Param wrapper.
        assert!(mark_channel("mark: dot\nfill: $c\n", "fill").is_param());
        // `{param: c}` shorthand at fill still lifts to a ParamRef, not an aggregate.
        assert!(mark_channel("mark: dot\nfill: { param: c }\n", "fill").is_param());
    }

    /// the three vendored corpus specs with aggregate channels parse
    /// cleanly (no error) after the aggregate form lands.
    #[test]
    fn vendored_hexbin_corpus_parses() {
        for name in ["flights-hexbin", "wnba-shots", "mark-types"] {
            let path = format!(
                "{}/vendor/mosaic-specs/yaml/{name}.yaml",
                env!("CARGO_MANIFEST_DIR")
            );
            let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
            parse_spec(&src, Format::Yaml)
                .unwrap_or_else(|e| panic!("corpus {name} failed to parse: {e}"));
        }
    }

    /// A Mosaic `{sql: …}` channel-transform expression is NOT a
    /// typo'd aggregate — the vendored specs that carry `r: {sql: 'POW(10, mag)'}`
    /// must parse with ZERO `UnknownAggregate` warnings (the warning is
    /// author-facing via the app's stderr).
    #[test]
    fn f2_sql_channel_expression_emits_no_unknown_aggregate_warning() {
        for name in ["region-tests", "earthquakes-feed", "earthquakes-globe"] {
            let path = format!(
                "{}/vendor/mosaic-specs/yaml/{name}.yaml",
                env!("CARGO_MANIFEST_DIR")
            );
            let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
            let out = parse_spec(&src, Format::Yaml)
                .unwrap_or_else(|e| panic!("corpus {name} failed to parse: {e}"));
            let unknown: Vec<_> = out
                .warnings
                .iter()
                .filter(|w| matches!(w, ParseWarning::UnknownAggregate { .. }))
                .collect();
            assert!(
                unknown.is_empty(),
                "corpus {name}: sql channel transform must not warn, got {unknown:?}"
            );
        }
    }

    /// an aggregate channel round-trips through serialise → parse.
    #[test]
    fn aggregate_channel_round_trips() {
        let src = "mark: hexbin\nfill: { avg: score_value }\nr: { count: }\n";
        let a = parse_spec(src, Format::Yaml).expect("first parse");
        let serialised = serde_yaml::to_string(&a.spec).expect("serialise");
        let b = parse_spec(&serialised, Format::Yaml).expect("second parse");
        assert_eq!(a.spec, b.spec, "serialised:\n{serialised}");
    }

    /// case (c) — post-D2: a `meta:` unknown field is not a
    /// `SchemaViolation`; it is a `ParseWarning::UnknownOption`. Locking
    /// the D2 adjustment against regression.
    #[test]
    fn meta_unknown_field_is_warning_not_error() {
        let src = "meta:\n  bogus: x\n  title: t\n";
        let out = parse_spec(src, Format::Yaml).expect("parses under D2");
        assert!(
            out.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::UnknownOption { path, key } if path == "meta" && key == "bogus"
            )),
            "expected UnknownOption warning for meta.bogus, got {:?}",
            out.warnings
        );
    }

    /// a `highlight` interactor's `by:` lifts to a `Param`
    /// ref — symmetric with a producer's `as:` — while its literal `opacity`
    /// override stays a plain value. No `Unimplemented` warning fires (Highlight
    /// is already vocab `Implemented`).
    #[test]
    fn highlight_by_lifts_to_param() {
        let yaml = r#"
params:
  brush: { select: single }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - select: intervalXY
    as: $brush
  - select: highlight
    by: $brush
    opacity: 0.1
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let Some(Component::Plot(plot)) = &out.spec.root else {
            panic!("expected a plot root");
        };
        let hl = plot
            .items
            .iter()
            .find_map(|it| match it {
                Component::Interactor(i) if i.kind == InteractorKind::Highlight => Some(i),
                _ => None,
            })
            .expect("highlight interactor present");
        assert!(
            matches!(hl.options.get("by"), Some(ValueOrParamRef::Param(pr)) if pr.0 == "brush"),
            "`by:` must lift to a Param ref, got {:?}",
            hl.options.get("by")
        );
        assert!(
            matches!(
                hl.options.get("opacity"),
                Some(ValueOrParamRef::Value(SpecValue::Float(f))) if (*f - 0.1).abs() < 1e-9
            ),
            "literal opacity stays a plain value"
        );
        assert!(
            !out.warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::Unimplemented { .. })),
            "highlight is Implemented — no Unimplemented warning"
        );
    }

    /// **A `select: toggle` on a plot that draws shapes is read, and on any
    /// other plot it is still named as doing nothing.** The geo plot's `tip`
    /// is read too, so a choropleth parses clean; the same two keys on a dot
    /// plot each earn their warning.
    #[test]
    fn a_toggle_on_a_plot_of_shapes_is_read_and_elsewhere_is_named() {
        let shapes = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: geo
    data: { from: t, filterBy: $sel }
    fill: { count: }
    tip: true
  - select: toggle
    as: $sel
"#;
        let out = parse_spec(shapes, Format::Yaml).expect("parses");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let analysis = crate::analysis::build_brushable_bindings(&out.spec);
        assert_eq!(
            analysis.iter().map(|b| b.kind).collect::<Vec<_>>(),
            [crate::analysis::BrushKind::Shape],
            "the toggle is a click on a shape"
        );

        let dots = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
    tip: true
  - select: toggle
    as: $sel
"#;
        let out = parse_spec(dots, Format::Yaml).expect("parses");
        assert!(
            out.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::Unimplemented { name, surface: NameSurface::Interactor, .. }
                    if name == "toggle"
            )),
            "{:?}",
            out.warnings
        );
        assert!(
            out.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::UnconsumedMarkOption { mark, key } if mark == "dot" && key == "tip"
            )),
            "{:?}",
            out.warnings
        );
        assert!(crate::analysis::build_brushable_bindings(&out.spec).is_empty());
    }

    // --- design phase 4 PR B: `colorScheme: meridian` export expansion ---

    /// `colorScheme: meridian` is Brightfield-local sugar (DEV-0004): export
    /// expands it to the explicit 13-stop `colorRange`, so the emitted spec
    /// stays vanilla-Mosaic-portable. Portable scheme names pass through.
    #[test]
    fn dsb_serialise_expands_meridian_scheme_to_color_range() {
        let src = "\
data:
  t: { file: data/t.parquet }
plot:
  - mark: raster
    data: { from: t }
    x: u
    y: v
colorScheme: meridian
";
        let spec = parse_spec(src, Format::Yaml).expect("parses").spec;
        let out = serialise_spec(&spec).expect("serialises");
        assert!(
            !out.contains("colorScheme"),
            "the Brightfield-local scheme name must not be exported:\n{out}"
        );
        assert!(out.contains("colorRange"), "expanded to colorRange:\n{out}");
        for stop in [MERIDIAN_COLOR_RANGE_HEX[0], MERIDIAN_COLOR_RANGE_HEX[12]] {
            assert!(
                out.contains(stop),
                "colorRange carries the ramp stop {stop}:\n{out}"
            );
        }
        // The expansion re-parses cleanly (the export is consumable).
        let reparsed = parse_spec(&out, Format::Yaml).expect("expanded export re-parses");
        let plots = crate::layout::collect_plot_nodes(&reparsed.spec);
        let (_, node) = plots.first().expect("one plot");
        assert!(
            matches!(node.attributes.get("colorRange"), Some(SpecValue::Array(a)) if a.len() == 13),
            "re-parsed export carries the 13 explicit stops"
        );

        // A portable scheme name is exported unchanged.
        let portable = src.replace("meridian", "viridis");
        let spec2 = parse_spec(&portable, Format::Yaml).expect("parses").spec;
        let out2 = serialise_spec(&spec2).expect("serialises");
        assert!(
            out2.contains("colorScheme: viridis") && !out2.contains("colorRange"),
            "portable scheme names pass through untouched:\n{out2}"
        );
    }

    /// With an explicit `colorRange` ALSO present, the sugar is dropped
    /// instead of expanded — never a duplicate `colorRange` key.
    #[test]
    fn dsb_serialise_meridian_with_explicit_color_range_drops_sugar() {
        let src = "\
data:
  t: { file: data/t.parquet }
plot:
  - mark: raster
    data: { from: t }
    x: u
    y: v
colorScheme: meridian
colorRange: ['#000000', '#ffffff']
";
        let spec = parse_spec(src, Format::Yaml).expect("parses").spec;
        let out = serialise_spec(&spec).expect("serialises");
        assert!(!out.contains("colorScheme"), "sugar dropped:\n{out}");
        assert_eq!(
            out.matches("colorRange").count(),
            1,
            "exactly one colorRange key:\n{out}"
        );
        assert!(
            out.contains("#000000") && !out.contains(MERIDIAN_COLOR_RANGE_HEX[0]),
            "the author's explicit range wins:\n{out}"
        );
    }
}

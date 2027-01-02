//! Non-fatal parse warnings and their human-readable formatting.

use std::fmt;

use crate::error::NameSurface;
use crate::support::ExceptionReason;
use crate::vocab::ImplStatus;

/// Where a plot attribute a warning names was written.
///
/// A key under `plotDefaults:` and a key on a file's one unnamed chart are
/// different places, and neither has a chart label, so an `Option` of a label
/// cannot tell them apart
/// (`a_single_charts_own_unread_key_is_not_a_plot_defaults_key`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChartRef {
    /// Under `plotDefaults:`, so it applies to every chart in the file.
    PlotDefaults,
    /// On the file's one chart, which has no title or name.
    ThisChart,
    /// On the chart [`crate::layout::chart_label`] gives this label.
    Named(String),
}

impl ChartRef {
    /// The origin of a key written on a chart `chart_label` gave `label`.
    #[must_use]
    pub fn of_chart(label: Option<String>) -> Self {
        label.map_or(Self::ThisChart, Self::Named)
    }

    /// The chart's label, when the key sits on a chart that has one.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Named(label) => Some(label),
            Self::PlotDefaults | Self::ThisChart => None,
        }
    }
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

    /// A `data:` entry sets a loading option that what it loads does not use
    /// ([`crate::source_options::unused_source_options`]).
    UnusedDataOption {
        /// The entry's name under `data:`.
        source: String,
        /// The option's key.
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
    /// in `params:` and that nothing filters by or highlights on. Non-fatal
    /// because the interactor makes the selection, as it does in Mosaic.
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

    /// A click, a hover or a region publishes the value of a channel that no
    /// mark of its plot it can pick from draws a column on, so it has nothing
    /// to publish. A click and a region cannot pick from a mark that draws a
    /// summary of its rows.
    /// `channel` is `channels` when the file names none and has to.
    InteractorChannelMissing {
        /// The interactor kind's wire name.
        interactor: String,
        /// The channel, or `channels`.
        channel: String,
    },

    /// A legend's `as:` references a param that is declared as a
    /// `ParamNode::Value`, not a `ParamNode::Selection`. The legend stays
    /// display-only.
    LegendBindingNonSelection {
        /// The param name.
        name: String,
    },

    /// A legend's `as:` names a selection, and its plot has marks, but none of
    /// them draws a plain column on the legend's channel, so a click on the
    /// legend has no column to compare and publishes nothing. A channel worked
    /// out in SQL or by an aggregate is not a plain column.
    LegendChannelMissing {
        /// The legend channel's wire name (`color`, `opacity` or `symbol`).
        channel: String,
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

    /// A channel names a transform whose arguments or options cannot be read:
    /// `argmax` of one column, a window frame of three bounds.
    MalformedTransform {
        /// The channel it is on.
        channel: String,
        /// The transform's name, as a spec writes it.
        transform: String,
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
    /// number, a count past the bound, or a value that is no number and no list
    /// of tick values. Mosaic also takes an interval at these keys, which this
    /// build does not read and names here too. The axis degrades to its
    /// default count, and this names the key so an author sees the typo rather
    /// than silently losing the count (axis tick-count round).
    ///
    /// [`crate::layout::read_axis_ticks`] is the sole judge of what is valid,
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

    /// A plot-level setting of a scale (`xRange`, `yClamp`, `padding`), an axis
    /// (`xTickSize`, `yAxis`, `axis`) or the frame (`aspectRatio`, `clip`,
    /// `margins`) carried a value it does not take, so the plot is drawn as it is
    /// without the key. [`crate::layout::plot_setting_needs`] is the sole judge.
    InvalidScaleSetting {
        /// The offending attribute key.
        attribute: String,
        /// What the author wrote, on one line.
        value: String,
        /// What the setting takes, as the sentence says it.
        needs: String,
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
    /// declares and this build does not read. The plot draws as it does without the key. This names the key and the
    /// plot that carries it, so an author can tell a gap in Brightfield from a
    /// typing mistake and trust the rest of the chart.
    ///
    /// [`crate::axis_vocabulary::unread_axis_attributes`] is the sole judge, so
    /// a resolver that learns a name narrows this warning in the same edit.
    UnreadAxisAttribute {
        /// The attribute key, as written.
        attribute: String,
        /// Where the key was written: under `plotDefaults:`, which is named
        /// once there and not at each plot that inherits it, or on one chart.
        plot: ChartRef,
    },

    /// A plot attribute Mosaic's schema declares, that is not an axis's and
    /// that no resolver reads: `lengthClamp`, `projectionRotate`. The plot draws as
    /// a file without it. [`crate::support::is_unread_plot_setting`] is the
    /// judge.
    UnreadPlotSetting {
        /// The attribute key, as written.
        attribute: String,
        /// Where the key was written, as [`Self::UnreadAxisAttribute`] says it.
        plot: ChartRef,
    },

    /// A plot attribute or a mark option that is left undrawn on purpose
    /// ([`crate::support::exception_for`]). Said once in a file for each name,
    /// however many marks set it.
    SettingLeftOut {
        /// The name, as written.
        setting: String,
        /// Why it is left out.
        reason: ExceptionReason,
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
        /// The chart's label, as [`crate::layout::chart_label`] gives it: `None`
        /// for a file's one unnamed chart.
        plot: Option<String>,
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
        /// The chart's label, as [`crate::layout::chart_label`] gives it: `None`
        /// for a file's one unnamed chart.
        plot: Option<String>,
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
        /// The chart's label, as [`crate::layout::chart_label`] gives it: `None`
        /// for a file's one unnamed chart.
        plot: Option<String>,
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
        /// The chart's label, as [`crate::layout::chart_label`] gives it: `None`
        /// for a file's one unnamed chart.
        plot: Option<String>,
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
        /// The chart's label, as [`crate::layout::chart_label`] gives it: `None`
        /// for a file's one unnamed chart.
        plot: Option<String>,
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
    /// `identity`, `band`, a wrong-case `LOG`. The axis draws linear, so the
    /// picture differs from the file, and this names the key, the word and the
    /// plot so an author sees why. A lifted `$param` is read through its
    /// declared value, so a param holding `identity` is named as a literal is; a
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
        /// The chart's label, as [`crate::layout::chart_label`] gives it: `None`
        /// for a file's one unnamed chart.
        plot: Option<String>,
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

    /// A plot split into small multiples by `fx` or `fy` carries an interactor
    /// that filters by a drag or a click.
    ///
    /// The pointer's position is read through scales that place the first
    /// small chart, so a sweep over any other would name values the reader
    /// never swept. **The interactor is not installed**, and this is what says
    /// so.
    BrushOnSplitPlot {
        /// The interactor kind's wire name.
        interactor: String,
    },

    /// An `image` mark names pictures that could not be drawn: the address
    /// answered with none, it is not a kind this build reads, or it is past a
    /// limit. **The rest of the chart is drawn without them.**
    PicturesLeftOut {
        /// The pictures left out.
        missing: usize,
        /// The pictures the chart names.
        total: usize,
        /// Whether the web was not asked, as the chart's Protocol is not trusted.
        untrusted: bool,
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
        /// Component path of the slider node. Kept for a caller that looks
        /// the node up; the sentence does not print it.
        path: String,
        /// The option keys it needs and does not have as literals, in the
        /// order the collector reads them.
        missing: Vec<String>,
    },

    /// A channel the renderer maps carried a map that is not computed: one
    /// whose key is not a transform's, or an aggregate on a mark that cannot take one
    /// ([`crate::transform::takes_aggregate`]). The renderer finds no column in
    /// it, and the mark draws nothing at all.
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
    /// **It offers no remedy.** `z: {name}` splits the bars by the column, and
    /// cannot colour them by it.
    ///
    /// **The bars are painted the named colour.** `brightfield_render`'s
    /// `ChannelMap::from_mark` binds a colour-channel string this module
    /// classifies with [`crate::vocab::is_colour_literal`] as constant ink rather than as a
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

    /// A plot is split into more small charts than it has room for, so the
    /// first of them are drawn and the rest are not.
    ///
    /// Raised by composition, which is where the size of the chart and the
    /// values it is split by are both known.
    SmallChartsLeftOut {
        /// How many were drawn.
        drawn: usize,
        /// How many the split asks for.
        total: usize,
    },

    /// A density is split by more values than it draws apart, so the values past
    /// the first of them are drawn together as one.
    ///
    /// Raised by composition, which is where the values and the size of the
    /// mark's cells are both known.
    GroupsDrawnTogether {
        /// The mark's name (`raster`, `densityY`).
        mark: String,
        /// How many values are drawn on their own.
        own: usize,
        /// How many values there are.
        total: usize,
        /// Whether larger cells would leave room for more of them.
        cells: bool,
    },

    /// A setting of a plot's whole frame (`aspectRatio` or `clip`) that
    /// this plot cannot act on.
    ///
    /// Raised by composition, which is where the plot's scales are known.
    FrameSettingUnused {
        /// The attribute key.
        attribute: String,
        /// The chart's label, as [`crate::layout::chart_label`] gives it: `None`
        /// for a file's one unnamed chart.
        plot: Option<String>,
        /// What stands in its way, after "has no effect".
        because: String,
    },
}

/// The axis a plot attribute belongs to, as a reader sees it: `xTicks` is the
/// horizontal axis's and `yTicks` the vertical's. A key for both (`xyDomain`)
/// or for neither (`grid`, `inset`) is the plain "axis". Small charts have an axis
/// of names for their columns (`fx`) and one for their rows (`fy`).
fn axis_name(attribute: &str) -> &'static str {
    if attribute.starts_with("fx") {
        "small charts' column axis"
    } else if attribute.starts_with("fy") {
        "small charts' row axis"
    } else if attribute.starts_with("facet") {
        "small charts' axis"
    } else if attribute.starts_with("color") {
        "colour legend"
    } else if attribute.starts_with("opacity") {
        "opacity legend"
    } else if attribute.starts_with("xy") {
        "axis"
    } else if attribute.starts_with('x') {
        "horizontal axis"
    } else if attribute.starts_with('y') {
        "vertical axis"
    } else {
        "axis"
    }
}

/// What a label key titles, and what Brightfield shows when its value is not
/// text.
fn label_words(attribute: &str) -> (String, &'static str) {
    match attribute {
        "title" => ("title".to_string(), "left it out"),
        "colorLabel" => ("colour legend title".to_string(), "used the column's name"),
        "opacityLabel" => ("opacity legend title".to_string(), "used the column's name"),
        "rLabel" => ("radius name".to_string(), "used the column's name"),
        other => (
            format!("{} title", axis_name(other)),
            if other.starts_with('f') {
                "left it out"
            } else {
                "used the column's name"
            },
        ),
    }
}

/// What an axis setting sets, after the axis's own name.
fn axis_setting_words(setting: &str) -> &'static str {
    match setting {
        "Axis" => "position",
        "TickSpacing" => "tick spacing",
        "TickSize" => "tick length",
        "TickPadding" => "tick label gap",
        "TickRotate" => "tick label rotation",
        "Line" => "line setting",
        "LabelAnchor" => "title position",
        "LabelArrow" => "title arrow",
        _ => "title offset",
    }
}

/// What a scale, axis or frame setting sets, as the start of a sentence.
fn scale_setting_words(attribute: &str) -> String {
    if let Some(setting) = crate::layout::positional_axis_setting(attribute) {
        return format!(
            "The {} {}",
            axis_name(attribute),
            axis_setting_words(setting)
        );
    }
    match attribute {
        "axis" => return "The chart's axis position".to_string(),
        "aspectRatio" => return "The chart's aspect ratio".to_string(),
        "clip" => return "The chart's clip setting".to_string(),
        "margins" => return "The chart's margins".to_string(),
        key if crate::layout::PROJECTION_INSET_KEYS.contains(&key) => {
            return "The map's inset".to_string();
        }
        "projectionDomain" => return "The area the map is fitted to".to_string(),
        "projectionParallels" => return "The map's pair of parallels".to_string(),
        "facetGrid" | "facetLabel" | "fxGrid" | "fyGrid" | "fxLabel" | "fyLabel" | "fxTicks"
        | "fyTicks" | "fxTickFormat" | "fyTickFormat" | "fxReverse" | "fyReverse" => {
            let part = match attribute
                .trim_start_matches("facet")
                .trim_start_matches(['f', 'x', 'y'])
            {
                "Grid" => "gridlines",
                "Label" => "title",
                "Ticks" => "ticks",
                "TickFormat" => "tick format",
                _ => "reversal",
            };
            return format!("The {} {part}", axis_name(attribute));
        }
        "fxDomain" => return "The small charts' list of columns".to_string(),
        "fyDomain" => return "The small charts' list of rows".to_string(),
        key if key.starts_with("fxInset") || key.starts_with("fyInset") => {
            return format!("The {} inset", axis_name(attribute));
        }
        key if key.starts_with("facetMargin") => {
            return "The small charts' margin".to_string();
        }
        _ => {}
    }
    if let Some((scale, setting)) = crate::layout::ramp_setting(attribute) {
        let scale = match scale {
            "color" => "colour",
            "r" => "dot size",
            other => other,
        };
        let words = match setting {
            "Base" => "log base",
            "Clamp" => "clamp setting",
            "Constant" => "symlog constant",
            "Exponent" => "power exponent",
            "Interpolate" => "mixing setting",
            "Nice" => "rounding setting",
            "Percent" => "percent setting",
            "Reverse" => "reversal",
            "Scale" => return format!("The {scale} scale"),
            "Symmetric" => "evening setting",
            "TickFormat" => "tick format",
            _ => "start-at-zero setting",
        };
        return format!("The {scale} {words}");
    }
    let words = match crate::layout::positional_scale_setting(attribute) {
        Some("Range") => "range",
        Some("Clamp") => "clamp setting",
        Some("Round") => "rounding setting",
        Some("Percent") => "percent setting",
        Some("Base") => "log base",
        Some("Constant") => "symlog constant",
        Some("Exponent") => "power exponent",
        Some("Padding") => "band padding",
        Some("PaddingInner") => "inner band padding",
        Some("PaddingOuter") => "outer band padding",
        _ => "band alignment",
    };
    match attribute {
        "padding" | "align" => format!("The chart's {words}"),
        _ => format!("The {} {words}", axis_name(attribute)),
    }
}

/// What an axis-end switch asks for: `xZero` starts the axis at zero and
/// `xNice` rounds its ends.
fn axis_end_words(attribute: &str) -> &'static str {
    if attribute.ends_with("Zero") {
        "start-at-zero setting"
    } else {
        "rounding setting"
    }
}

/// A param's declared type in plain words, from the name
/// `check_param_type_mismatches` hands over.
fn param_type_words(expected: &str) -> &str {
    match expected {
        "ScalarNumeric" => "a number",
        "ScalarString" => "text",
        "ScalarBool" => "true or false",
        "Selection" => "a selection",
        "Array" => "a list",
        other => other,
    }
}

/// Keys in backticks, joined as a sentence lists them: `a`, `b` and `c`.
fn key_list(keys: &[String]) -> String {
    let quoted: Vec<String> = keys.iter().map(|key| format!("`{key}`")).collect();
    match quoted.split_last() {
        None => String::new(),
        Some((only, [])) => only.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

impl fmt::Display for ParseWarning {
    /// One plain sentence per warning: what was written, by its plain name
    /// with the YAML key beside it, and what Brightfield drew instead.
    ///
    /// The window shows these sentences as they are, two narrow lines to a
    /// note, so each stands alone and stays short. `docs/copy-standard.md` is
    /// the standard they are written to.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use crate::layout::chart_prefix;
        match self {
            // `path` is a place in the file (`meta`, `data.orders`), not a
            // component path, so it helps an author find the key.
            Self::UnknownOption { path, key } => write!(
                f,
                "The setting `{key}` under `{path}` is not recognised, so Brightfield ignored it."
            ),
            Self::UnusedDataOption { source, key } => write!(
                f,
                "The setting `{key}` has no effect on the data `{source}`, so Brightfield ignored \
                 it."
            ),
            Self::Unimplemented { name, surface, .. } => write!(
                f,
                "The {} `{name}` is not supported yet, so it was not drawn.",
                surface.label()
            ),
            Self::VersionMismatch {
                declared,
                supported,
            } => write!(
                f,
                "This chart was written for Mosaic {declared}; Brightfield supports {supported}."
            ),
            Self::DeadParam { name } => write!(
                f,
                "The parameter `{name}` is not used by any chart or control."
            ),
            Self::ParamTypeMismatch {
                param,
                expected,
                widget_kind,
            } => write!(
                f,
                "The `{widget_kind}` control sets the parameter `{param}`, which is declared as \
                 {}, so the control may not work.",
                param_type_words(expected)
            ),
            Self::InteractorBindingMissing { name } => write!(
                f,
                "An interactive selection references `{name}`, which is not declared under \
                 `params:`."
            ),
            Self::InteractorBindingNonSelection { name } => write!(
                f,
                "An interactive selection references `{name}`, which `params:` declares as a \
                 value, not a selection."
            ),
            Self::InteractorChannelMissing {
                interactor,
                channel,
            } if channel == "channels" => write!(
                f,
                "The interaction `{interactor}` needs `channels:` to say which columns it \
                 filters by, so it does nothing."
            ),
            Self::InteractorChannelMissing {
                interactor,
                channel,
            } => write!(
                f,
                "The interaction `{interactor}` filters by `{channel}`, which no mark it can \
                 pick from sets to a column, so it does nothing."
            ),
            Self::LegendBindingNonSelection { name } => write!(
                f,
                "The legend references `{name}`, which is a value and not a selection, so \
                 clicking it will not filter the chart."
            ),
            Self::LegendChannelMissing { channel } => {
                let (legend, drawn) = match channel.as_str() {
                    "opacity" => ("opacity", "opacity"),
                    "symbol" => ("symbol", "symbol"),
                    _ => ("colour", "fill or stroke"),
                };
                write!(
                    f,
                    "Clicking the {legend} legend (`legend: {channel}`) selects nothing, because \
                     no mark of its chart sets its {drawn} to a column."
                )
            }
            // The channel is left unread. It is not looked up as a column, so
            // the sentence does not say the raw values were drawn.
            Self::UnknownAggregate { field, name } => write!(
                f,
                "The aggregate `{name}` on `{field}` is not recognised, so Brightfield ignored \
                 `{field}`."
            ),
            Self::MalformedTransform { channel, transform } => write!(
                f,
                "The calculation `{transform}` on `{channel}` is not written in a way Brightfield \
                 can read, so it ignored `{channel}`. Check its values and options."
            ),
            Self::NonNumericInset { attribute } => write!(
                f,
                "The {} inset (`{attribute}`) must be a number, so Brightfield used the default \
                 inset.",
                axis_name(attribute)
            ),
            Self::HighlightBindingMissing { name } => write!(
                f,
                "Highlighting references `{name}`, which no `params:` entry or selection \
                 declares, so nothing is highlighted."
            ),
            Self::HighlightBindingNonSelection { name } => write!(
                f,
                "Highlighting references `{name}`, which is a value and not a selection, so \
                 nothing is highlighted."
            ),
            Self::HighlightOnAggregate { selection, mark } => write!(
                f,
                "Highlighting on `{selection}` is turned off for `{mark}`, which summarises its \
                 rows before drawing them."
            ),
            Self::HighlightOnNonAdditiveAggregate {
                selection,
                mark,
                aggregate,
            } => write!(
                f,
                "Highlighting on `{selection}` is turned off for `{mark}` with `{aggregate}`: \
                 part-of-whole bars require `count` or `sum`."
            ),
            Self::NonStringLabel { attribute } => {
                let (what, drawn) = label_words(attribute);
                write!(
                    f,
                    "The {what} (`{attribute}`) must be text, so Brightfield {drawn}."
                )
            }
            Self::InvalidTickCount { attribute } => write!(
                f,
                "The {} tick count (`{attribute}`) needs a whole number from 1 to {} or a list \
                 of values, so Brightfield used the default tick count.",
                axis_name(attribute),
                crate::layout::MAX_TICK_COUNT
            ),
            Self::InvalidGridSwitch { attribute } => write!(
                f,
                "The {} gridline setting (`{attribute}`) must be true or false, so Brightfield \
                 ignored it.",
                axis_name(attribute)
            ),
            Self::InvalidAxisEndSwitch { attribute } => write!(
                f,
                "The {} {} (`{attribute}`) must be true or false, so Brightfield ignored it.",
                axis_name(attribute),
                axis_end_words(attribute)
            ),
            Self::InvalidAxisReverseSwitch { attribute } => write!(
                f,
                "The {} direction setting (`{attribute}`) must be true or false, so Brightfield \
                 ignored it.",
                axis_name(attribute)
            ),
            Self::InvalidScaleSetting {
                attribute,
                value,
                needs,
            } => write!(
                f,
                "{} (`{attribute}: {value}`) needs {needs}, so Brightfield ignored it.",
                scale_setting_words(attribute)
            ),
            Self::InvalidRegionsSwitch { value } => write!(
                f,
                "The dense-regions setting (`regions: {value}`) only accepts `off`, so \
                 Brightfield left regions on."
            ),
            Self::RegionsOnPlotDefaults { value } => write!(
                f,
                "The dense-regions setting (`regions: {value}`) has no effect under \
                 `plotDefaults:`. Set `regions: off` on each chart instead."
            ),
            // Three origins, three wordings: a key under `plotDefaults:` is
            // every chart's, and a key on the one unnamed chart is that
            // chart's own.
            Self::UnreadPlotSetting { attribute, plot } => {
                let (under, target) = match plot {
                    ChartRef::PlotDefaults => {
                        (" under `plotDefaults:`", "every chart in this file")
                    }
                    ChartRef::ThisChart | ChartRef::Named(_) => ("", "this chart"),
                };
                write!(
                    f,
                    "{}The chart setting `{attribute}`{under} is not supported yet, so \
                     Brightfield drew {target} without it.",
                    chart_prefix(plot.label())
                )
            }
            Self::SettingLeftOut { setting, reason } => match reason {
                ExceptionReason::WebPage => write!(
                    f,
                    "The setting `{setting}` is for charts on a web page, so it changes nothing \
                     here."
                ),
                ExceptionReason::BrowserDrawing => write!(
                    f,
                    "The setting `{setting}` tells a web browser how to draw, so it changes \
                     nothing here."
                ),
                ExceptionReason::NoEffect => write!(
                    f,
                    "The setting `{setting}` changes nothing in a Mosaic chart, so it changes \
                     nothing here."
                ),
                ExceptionReason::NoEffectOnAxis => write!(
                    f,
                    "The setting `{setting}` changes nothing on the axis or grid mark that sets \
                     it in a Mosaic chart, so it changes nothing here."
                ),
                ExceptionReason::NoRows => write!(
                    f,
                    "The setting `{setting}` acts on a mark's rows, and the mark that sets it \
                     draws none of its own, so it was not used."
                ),
                ExceptionReason::Typeface => write!(
                    f,
                    "The setting `{setting}` picks a typeface. Brightfield drew the text in its \
                     own."
                ),
            },
            Self::UnreadAxisAttribute { attribute, plot } => {
                let (under, target) = match plot {
                    ChartRef::PlotDefaults => {
                        (" under `plotDefaults:`", "every chart in this file")
                    }
                    ChartRef::ThisChart | ChartRef::Named(_) => ("", "this chart"),
                };
                write!(
                    f,
                    "{}The axis setting `{attribute}`{under} is not supported yet, so \
                     Brightfield drew {target} without it.",
                    chart_prefix(plot.label())
                )
            }
            Self::InvalidTickFormat { attribute, value } => write!(
                f,
                "The {} tick format (`{attribute}: {value}`) is not a number or date format, so \
                 Brightfield used the default labels.",
                axis_name(attribute)
            ),
            Self::UnreadDateDirective {
                attribute,
                value,
                directive,
            } => write!(
                f,
                "The {} tick format (`{attribute}: {value}`) uses `{directive}`, which is not \
                 supported yet, so Brightfield used the default labels.",
                axis_name(attribute)
            ),
            Self::TickFormatOnWrongAxis {
                attribute,
                value,
                format,
                axis,
            } => write!(
                f,
                "The {} tick format (`{attribute}: {value}`) is a {format} format on a {axis} \
                 axis, so Brightfield used the default labels.",
                axis_name(attribute)
            ),
            Self::AxisAttributeOnWrongAxis {
                attribute,
                plot,
                axis,
            } => write!(
                f,
                "{}The {} setting (`{attribute}`) has no effect on a {axis} axis, so Brightfield \
                 ignored it.",
                chart_prefix(plot.as_deref()),
                axis_name(attribute)
            ),
            Self::UnreadAxisEnds {
                attribute,
                value,
                plot,
            } => write!(
                f,
                "{}The {} range (`{attribute}: {value}`) needs two numbers, lowest first, so \
                 Brightfield fit the axis to your data.",
                chart_prefix(plot.as_deref()),
                axis_name(attribute)
            ),
            Self::AxisEndsOnFixedAxis { attribute, plot } => write!(
                f,
                "{}The {} {} (`{attribute}`) has no effect beside a set axis range, so \
                 Brightfield kept that range.",
                chart_prefix(plot.as_deref()),
                axis_name(attribute),
                axis_end_words(attribute)
            ),
            Self::AxisEndsThroughZeroOnLog {
                attribute,
                value,
                plot,
            } => write!(
                f,
                "{}The {} range (`{attribute}: {value}`) starts at or below zero, which a log \
                 scale cannot show, so Brightfield fit the axis to your data.",
                chart_prefix(plot.as_deref()),
                axis_name(attribute)
            ),
            Self::AxisAttributeUnderProjection { attribute, plot } => write!(
                f,
                "{}The {} setting (`{attribute}`) has no effect on a map, which draws no axes, \
                 so Brightfield ignored it.",
                chart_prefix(plot.as_deref()),
                axis_name(attribute)
            ),
            Self::UnreadColourKey { attribute, value } => write!(
                f,
                "The colour setting `{attribute}` (`{value}`) is not recognised, so Brightfield \
                 used the default colours."
            ),
            Self::UndrawnScale {
                attribute,
                value,
                plot,
                banded,
            } => write!(
                f,
                "{}The {} scale (`{attribute}: {value}`) is not supported yet, so Brightfield \
                 drew it {}.",
                chart_prefix(plot.as_deref()),
                axis_name(attribute),
                if *banded {
                    "as bands"
                } else {
                    "as a linear scale"
                }
            ),
            Self::UnknownProjection { value } => write!(
                f,
                "The map projection (`projectionType: {value}`) is not supported yet, so \
                 Brightfield drew the chart flat."
            ),
            Self::AspectRatioWithProjection { mark } => write!(
                f,
                "The aspect ratio (`aspectRatio`) on `{mark}` has no effect on a map, where the \
                 projection sets the shape, so Brightfield ignored it."
            ),
            Self::MarkCannotProject { mark, projection } => write!(
                f,
                "The `{mark}` layer cannot be drawn on a `{projection}` map projection, so \
                 Brightfield left it out."
            ),
            Self::IntervalBrushUnderCurvedProjection {
                interactor,
                projection,
            } => write!(
                f,
                "Drag-to-filter (`{interactor}`) is not available on a curved `{projection}` map \
                 projection."
            ),
            Self::BrushOnSplitPlot { interactor } => write!(
                f,
                "Filtering from a chart split into small charts (`{interactor}`) is not \
                 available yet."
            ),
            Self::FrameSettingUnused {
                attribute,
                plot,
                because,
            } => write!(
                f,
                "{}The `{attribute}` setting has no effect {because}, so Brightfield ignored it.",
                chart_prefix(plot.as_deref())
            ),
            Self::SmallChartsLeftOut { drawn, total } => write!(
                f,
                "Only the first {drawn} of {total} small charts fit. Make the chart larger, or \
                 split it by a column with fewer values."
            ),
            Self::GroupsDrawnTogether {
                mark,
                own,
                total,
                cells,
            } => write!(
                f,
                "Only the first {own} of the {total} values that split `{mark}` are drawn on \
                 their own, and the rest are drawn together. Split it by a column with fewer \
                 values{}.",
                if *cells {
                    ", or give it larger cells with `pixelSize`"
                } else {
                    ""
                }
            ),
            Self::PicturesLeftOut {
                missing,
                total,
                untrusted: true,
            } => write!(
                f,
                "{missing} of the chart's {total} pictures could not be drawn. Brightfield does \
                 not fetch pictures from the web until you trust the Protocol."
            ),
            Self::PicturesLeftOut {
                missing,
                total,
                untrusted: false,
            } => write!(
                f,
                "{missing} of the chart's {total} pictures could not be drawn. Check that each \
                 address opens a PNG, JPEG, GIF, WebP or SVG picture under 10 MB. A \
                 chart draws up to 2,000 pictures."
            ),
            Self::UnconsumedMarkOption { mark, key } => write!(
                f,
                "The `{key}` option on `{mark}` is not supported yet, so it had no effect."
            ),
            // The key is read, so the sentence says it is this form of `sort`
            // that is not supported: an author told "`sort` had no effect"
            // would look for a missing reader and not at what they wrote. It
            // names the `limit` too, which is skipped with it.
            Self::UnconsumedSort { mark } => write!(
                f,
                "Sorting on `{mark}` (`sort`) is not supported in this form, so rows stayed in \
                 query order (and any `limit` beside it was skipped)."
            ),
            // "a fixed value", not "a value". A slider may well declare
            // `min: $lo`, and telling its author they declared no `min` sends
            // them looking for a line that is already there. The slider needs
            // its ends as numbers written in the file.
            Self::IntervalSliderIncomplete { missing, .. } => write!(
                f,
                "A range slider is missing a fixed value for {}, so the slider was not shown.",
                key_list(missing)
            ),
            // Says the cost and not only the fact. `x: {bin: t}` empties the
            // layer, and the author is looking at a blank frame.
            Self::UnconsumedChannelTransform { channel, transform } => write!(
                f,
                "The `{transform}` transform on `{channel}` is not supported yet, so this layer \
                 drew nothing."
            ),
            // States the reading and the one thing the author does not get,
            // and stops. No remedy is offered; the variant doc says why. The
            // bars are drawn the named colour, so the sentence claims no more
            // than the lost split.
            Self::ColourNameShadowsColumn {
                field,
                name,
                source,
            } => write!(
                f,
                "The setting `{field}: {name}` matches both a colour name and a column in \
                 `{source}`. Brightfield drew it as the colour `{name}`; grouping binned \
                 rectangles by a column is not supported yet."
            ),
            Self::ColoursRepeat {
                categories,
                palette,
            } => write!(
                f,
                "{categories} series share {palette} colours, so the last {} are grouped as \
                 \"Other\". Highlight the series you care about or split the chart.",
                categories + 1 - palette
            ),
            Self::MarkDrewNothing { mark, reason } => {
                write!(f, "The `{mark}` layer drew nothing: {reason}.")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> String {
        text.to_string()
    }

    /// One of each variant, with values of the kind a real file gives it and
    /// a named chart wherever a variant takes one.
    fn one_of_each() -> Vec<ParseWarning> {
        use ParseWarning as W;
        let chart = || Some(s("Chart 2"));
        vec![
            W::UnknownOption {
                path: s("meta"),
                key: s("credit"),
            },
            W::UnusedDataOption {
                source: s("orders"),
                key: s("where"),
            },
            W::Unimplemented {
                name: s("rule"),
                surface: NameSurface::Mark,
                status: ImplStatus::Unimplemented,
            },
            W::VersionMismatch {
                declared: s("0.10.0"),
                supported: crate::SUPPORTED_MOSAIC_VERSION,
            },
            W::DeadParam { name: s("limit") },
            W::ParamTypeMismatch {
                param: s("brush"),
                expected: s("Selection"),
                widget_kind: s("slider"),
            },
            W::InteractorBindingMissing { name: s("brush") },
            W::InteractorBindingNonSelection { name: s("brush") },
            W::InteractorChannelMissing {
                interactor: s("region"),
                channel: s("z"),
            },
            W::LegendBindingNonSelection { name: s("brush") },
            W::LegendChannelMissing {
                channel: s("color"),
            },
            W::UnknownAggregate {
                field: s("fill"),
                name: s("stdev"),
            },
            W::MalformedTransform {
                channel: s("y"),
                transform: s("argmax"),
            },
            W::NonNumericInset {
                attribute: s("xInsetLeft"),
            },
            W::HighlightBindingMissing { name: s("brush") },
            W::HighlightBindingNonSelection { name: s("brush") },
            W::HighlightOnAggregate {
                selection: s("brush"),
                mark: s("heatmap"),
            },
            W::HighlightOnNonAdditiveAggregate {
                selection: s("brush"),
                mark: s("barY"),
                aggregate: s("avg"),
            },
            W::NonStringLabel {
                attribute: s("colorLabel"),
            },
            W::InvalidTickCount {
                attribute: s("xTicks"),
            },
            W::InvalidGridSwitch {
                attribute: s("yGrid"),
            },
            W::InvalidAxisEndSwitch {
                attribute: s("yZero"),
            },
            W::InvalidAxisReverseSwitch {
                attribute: s("xReverse"),
            },
            W::InvalidScaleSetting {
                attribute: s("xBase"),
                value: s("1"),
                needs: s("a number above zero other than 1"),
            },
            W::InvalidRegionsSwitch { value: s("on") },
            W::RegionsOnPlotDefaults { value: s("off") },
            W::UnreadAxisAttribute {
                attribute: s("fxTickRotate"),
                plot: ChartRef::Named(s("Chart 2")),
            },
            W::UnreadPlotSetting {
                attribute: s("lengthClamp"),
                plot: ChartRef::Named(s("Chart 2")),
            },
            W::SettingLeftOut {
                setting: s("ariaLabel"),
                reason: ExceptionReason::WebPage,
            },
            W::InvalidTickFormat {
                attribute: s("xTickFormat"),
                value: s("~~"),
            },
            W::UnreadDateDirective {
                attribute: s("xTickFormat"),
                value: s("%K:%M"),
                directive: s("%K"),
            },
            W::TickFormatOnWrongAxis {
                attribute: s("yTickFormat"),
                value: s("%b"),
                format: s("date"),
                axis: s("number"),
            },
            W::AxisAttributeOnWrongAxis {
                attribute: s("yNice"),
                plot: chart(),
                axis: s("category"),
            },
            W::UnreadAxisEnds {
                attribute: s("xyDomain"),
                value: s("[100, 0]"),
                plot: chart(),
            },
            W::AxisEndsOnFixedAxis {
                attribute: s("yNice"),
                plot: chart(),
            },
            W::AxisEndsThroughZeroOnLog {
                attribute: s("yDomain"),
                value: s("[0, 100]"),
                plot: chart(),
            },
            W::AxisAttributeUnderProjection {
                attribute: s("xReverse"),
                plot: chart(),
            },
            W::UnreadColourKey {
                attribute: s("colorScheme"),
                value: s("magma"),
            },
            W::UndrawnScale {
                attribute: s("yScale"),
                value: s("identity"),
                plot: chart(),
                banded: false,
            },
            W::UnknownProjection {
                value: s("mollweide"),
            },
            W::AspectRatioWithProjection { mark: s("dot") },
            W::MarkCannotProject {
                mark: s("barY"),
                projection: s("albers"),
            },
            W::IntervalBrushUnderCurvedProjection {
                interactor: s("intervalXY"),
                projection: s("orthographic"),
            },
            W::BrushOnSplitPlot {
                interactor: s("intervalXY"),
            },
            W::PicturesLeftOut {
                missing: 3,
                total: 40,
                untrusted: false,
            },
            W::FrameSettingUnused {
                attribute: s("aspectRatio"),
                plot: chart(),
                because: s("on a chart that sets its height"),
            },
            W::SmallChartsLeftOut {
                drawn: 12,
                total: 40,
            },
            W::GroupsDrawnTogether {
                mark: s("raster"),
                own: 12,
                total: 40,
                cells: true,
            },
            W::UnconsumedMarkOption {
                mark: s("areaY"),
                key: s("curve"),
            },
            W::UnconsumedSort { mark: s("dot") },
            W::IntervalSliderIncomplete {
                path: s("root/vconcat[0]"),
                missing: vec![s("min"), s("max")],
            },
            W::UnconsumedChannelTransform {
                channel: s("x"),
                transform: s("bin"),
            },
            W::ColourNameShadowsColumn {
                field: s("fill"),
                name: s("gold"),
                source: s("medals"),
            },
            W::ColoursRepeat {
                categories: 12,
                palette: 8,
            },
            W::MarkDrewNothing {
                mark: s("barY"),
                reason: s("y names `total`, which its rows do not have"),
            },
        ]
    }

    /// Every variant's sentence meets the form the copy standard sets: it
    /// opens with a capital or a count, ends with a full stop, uses no dash as
    /// punctuation, prints no component path and none of the words the
    /// standard retires, and stays short enough for a tile's note band.
    #[test]
    fn every_warning_is_a_plain_sentence() {
        let mut all = one_of_each();
        let kinds: std::collections::HashSet<_> = all.iter().map(std::mem::discriminant).collect();
        assert_eq!(kinds.len(), all.len(), "a variant is listed twice");
        assert_eq!(all.len(), 55, "one of each variant");
        // A sentence of its own, for the same variant.
        let untrusted = ParseWarning::PicturesLeftOut {
            missing: 40,
            total: 40,
            untrusted: true,
        };
        all.push(untrusted);
        // Said in other words when it is `channels:` itself that is missing.
        all.push(ParseWarning::InteractorChannelMissing {
            interactor: "toggle".to_string(),
            channel: "channels".to_string(),
        });
        // Each legend channel has its own words.
        for channel in ["opacity", "symbol"] {
            all.push(ParseWarning::LegendChannelMissing {
                channel: channel.to_string(),
            });
        }
        // A setting left out has a sentence for each reason.
        all.extend(
            [
                ("imageFilter", ExceptionReason::BrowserDrawing),
                ("fontFamily", ExceptionReason::Typeface),
            ]
            .map(|(setting, reason)| ParseWarning::SettingLeftOut {
                setting: setting.to_string(),
                reason,
            }),
        );
        for warning in &all {
            let said = warning.to_string();
            let first = said.chars().next().expect("a sentence");
            assert!(
                first.is_uppercase() || first.is_ascii_digit(),
                "opens in lowercase: {said}"
            );
            assert!(said.ends_with('.'), "no full stop: {said}");
            assert!(!said.ends_with(".."), "two full stops: {said}");
            for banned in [
                "\u{2014}",
                "\u{2013}",
                "this build",
                "render path",
                "degrades",
                "guarded off",
                "root",
                "vconcat",
                "hconcat",
                "brightfield",
                "analyst",
                "subscribers",
                "inert",
                "withheld",
                "  ",
            ] {
                assert!(!said.contains(banned), "says `{banned}`: {said}");
            }
            assert!(said.chars().count() <= 200, "too long for a note: {said}");
        }
    }

    /// A chart that has a label opens its sentence with it, and the file's one
    /// unnamed chart opens with the sentence's own capital.
    #[test]
    fn a_chart_scoped_warning_opens_with_the_charts_label_when_it_has_one() {
        let scale = |plot: Option<&str>| {
            ParseWarning::UndrawnScale {
                attribute: s("yScale"),
                value: s("identity"),
                plot: plot.map(s),
                banded: false,
            }
            .to_string()
        };
        assert_eq!(
            scale(None),
            "The vertical axis scale (`yScale: identity`) is not supported yet, so Brightfield drew \
             it as a linear scale."
        );
        assert_eq!(scale(Some("Revenue")), format!("Revenue: {}", scale(None)));
    }

    /// The axis a key belongs to is named as the reader sees it, and the tick
    /// count's bound is the one the layout enforces.
    #[test]
    fn a_tick_count_names_its_axis_and_the_bound() {
        let said = |attribute: &str| {
            ParseWarning::InvalidTickCount {
                attribute: s(attribute),
            }
            .to_string()
        };
        assert_eq!(
            said("xTicks"),
            format!(
                "The horizontal axis tick count (`xTicks`) needs a whole number from 1 to {} or \
                 a list of values, so Brightfield used the default tick count.",
                crate::layout::MAX_TICK_COUNT
            )
        );
        assert!(said("yTicks").starts_with("The vertical axis tick count (`yTicks`)"));
    }

    /// The colours-repeat sentence counts the series that share the last
    /// colour.
    #[test]
    fn the_colours_repeat_sentence_counts_the_grouped_series() {
        let said = ParseWarning::ColoursRepeat {
            categories: 9,
            palette: 8,
        }
        .to_string();
        assert_eq!(
            said,
            "9 series share 8 colours, so the last 2 are grouped as \"Other\". Highlight the \
             series you care about or split the chart."
        );
    }

    /// A slider's missing keys are listed as a sentence lists them, and its
    /// component path is not printed.
    #[test]
    fn a_slider_lists_its_missing_keys_without_its_path() {
        let said = |missing: &[&str]| {
            ParseWarning::IntervalSliderIncomplete {
                path: s("root/hconcat[1]"),
                missing: missing.iter().map(|key| s(key)).collect(),
            }
            .to_string()
        };
        assert_eq!(
            said(&["min"]),
            "A range slider is missing a fixed value for `min`, so the slider was not shown."
        );
        assert!(said(&["as", "min", "max"]).contains("for `as`, `min` and `max`,"));
        assert!(!said(&["min"]).contains("hconcat"));
    }
}

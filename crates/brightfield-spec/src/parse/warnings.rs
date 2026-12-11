//! Non-fatal parse warnings and their human-readable formatting.

use std::fmt;

use crate::error::NameSurface;
use crate::vocab::ImplStatus;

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

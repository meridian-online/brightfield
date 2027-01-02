//! Positional scale-type and stack-offset resolvers (`xScale`, `yScale`, and
//! `stackOffset`).

use indexmap::IndexMap;

use crate::ast::{PlotNode, SpecValue};

/// Which positional axis a plot attribute speaks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlotAxis {
    /// The x axis.
    X,
    /// The y axis.
    Y,
}

/// The transform a positional scale applies between a data value and its
/// pixel, as Mosaic and Observable Plot name it.
///
/// A plot with no such key takes [`ScaleType::Linear`] — the reading a spec
/// written before this key existed already had, held by
/// `a_plot_written_x_scale_log_resolves_log`.
///
/// This is a PURE spec reading — the arithmetic lives in
/// `brightfield_render::scale::Scale`, and the binning that has to happen in
/// the same space lives in `brightfield_sql`'s rect lowerer. Both convert from
/// this; neither re-parses the attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScaleType {
    /// `value` maps straight onto the pixel range. The default.
    #[default]
    Linear,
    /// `log(value)` maps onto the pixel range. Undefined at and below zero:
    /// Mosaic drops those rows rather than drawing them somewhere arbitrary.
    Log,
    /// `sign(v) * log1p(|v| / C)` — logarithmic away from the origin and
    /// linear through it, so a column holding a zero keeps that row.
    Symlog,
    /// `sign(v) * |v|^e`, the exponent [`super::ScaleCurve`] carries.
    Pow,
    /// [`ScaleType::Pow`] with an exponent of one half.
    Sqrt,
}

impl ScaleType {
    /// The wire name Mosaic writes, and the one this build reads back.
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Log => "log",
            Self::Symlog => "symlog",
            Self::Pow => "pow",
            Self::Sqrt => "sqrt",
        }
    }

    /// Read a wire name, or `None` for a spelling this build does not know.
    ///
    /// Matched exactly rather than case-insensitively, for the reason the
    /// private `FIXED` literal above is: a spec written for Mosaic is the
    /// thing being read, and Mosaic resolves the name and not a spelling of
    /// it.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        match name {
            "linear" => Some(Self::Linear),
            "log" => Some(Self::Log),
            "symlog" => Some(Self::Symlog),
            "pow" => Some(Self::Pow),
            "sqrt" => Some(Self::Sqrt),
            _ => None,
        }
    }

    /// Whether this transform is undefined at or below zero — the question the
    /// lowerer asks before it decides which rows can be binned at all.
    #[must_use]
    pub fn drops_nonpositive(self) -> bool {
        matches!(self, Self::Log)
    }
}

/// The scale type each of a plot's positional axes resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlotScales {
    /// The x axis's transform.
    pub x: ScaleType,
    /// The y axis's transform.
    pub y: ScaleType,
}

impl PlotScales {
    /// The transform on one axis.
    #[must_use]
    pub fn axis(self, axis: PlotAxis) -> ScaleType {
        match axis {
            PlotAxis::X => self.x,
            PlotAxis::Y => self.y,
        }
    }

    /// Whether both axes are linear — the shape of every spec written before
    /// this key was read, and the one a caller may skip work for.
    #[must_use]
    pub fn is_linear(self) -> bool {
        self.x == ScaleType::Linear && self.y == ScaleType::Linear
    }
}

/// **What a stacked mark's segments are measured against** — Observable Plot's
/// stack `offset`, as a plot attribute.
///
/// Plot writes it on the stack transform (`stackY({offset: "normalize"})`);
/// brightfield writes it on the PLOT, because the control that throws it is a
/// plot's control and the switch beside it already writes `xScale` there.
/// The deviation is recorded as DEV-0007 in `deviations.yaml`.
///
/// **`normalize` here is not Mosaic's density `normalize`.** That key sits on a
/// `density` mark and divides a kernel estimate by its own sum or maximum so a
/// curve integrates to one. This divides each stacked segment by its own bin's
/// total so a bar reads as a composition. Two features, one English word, and
/// the reason this one is spelled as an OFFSET rather than as a bare
/// `normalize:` attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StackOffset {
    /// Segments carry their own values and the stack reaches the group's total.
    /// The default, and the reading every spec written before this key had.
    #[default]
    None,
    /// Each segment is divided by its stack's total, so every occupied stack
    /// reaches the same height and the bar reads as shares.
    Normalize,
}

impl StackOffset {
    /// The wire name this build reads back, matched exactly for the reason
    /// [`ScaleType::from_wire`] is.
    #[must_use]
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Normalize => "normalize",
        }
    }

    /// Read a wire name, or `None` for a spelling this build does not know.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        match name {
            "none" => Some(Self::None),
            "normalize" => Some(Self::Normalize),
            _ => None,
        }
    }
}

/// The plot attribute [`resolve_plot_stack_offset`] reads — **the consumed
/// key**, read out of this constant at the one lookup, so a rename here is a
/// rename everywhere and `a_click_writes_the_stack_offset_into_the_canonical_spec`
/// reads back its exact wire name.
pub const STACK_OFFSET_KEY: &str = "stackOffset";

/// Resolve a plot's `stackOffset` attribute.
///
/// A pure spec reading, on the same standing as [`resolve_plot_scales`]: it
/// says what the author asked for and holds no opinion about what a lowerer
/// then does with it. A name outside the two `StackOffset::from_wire` knows
/// leaves the plot unnormalised, the same degradation an unknown scale name
/// takes: a word this build cannot draw is a reason to draw the default, not
/// a reason to blank the frame.
#[must_use]
pub fn resolve_plot_stack_offset(plot: &PlotNode) -> StackOffset {
    match plot.attributes.get(STACK_OFFSET_KEY) {
        Some(SpecValue::String(s)) => StackOffset::from_wire(s).unwrap_or_default(),
        _ => StackOffset::default(),
    }
}

/// The plot attribute naming each positional axis's scale type — **the
/// consumed list**.
///
/// [`resolve_plot_scales_in`] reads an axis's key OUT of this table rather
/// than writing the string at the lookup, so a key removed here is a key
/// nothing reads, and `a_plot_written_x_scale_log_resolves_log` says so.
const SCALE_KEYS: [(PlotAxis, &str); 2] = [(PlotAxis::X, "xScale"), (PlotAxis::Y, "yScale")];

/// The attribute key this build reads as `axis`'s scale type, or `None` when
/// that axis has no key on the consumed list.
#[must_use]
pub fn plot_scale_key(axis: PlotAxis) -> Option<&'static str> {
    SCALE_KEYS
        .iter()
        .find(|(a, _)| *a == axis)
        .map(|(_, key)| *key)
}

/// **What a plot's file said of one axis's scale** — the part of the reading
/// [`PlotScales`] cannot keep, because the resolved scale is the same
/// [`ScaleType::Linear`] whether the file left the key out, named `linear`, or
/// named a scale this build does not draw.
///
/// A value is the analyst's when it differs from brightfield's own default, not
/// when its key is present, so `linear` reads as [`ScaleReading::Default`] and
/// `log` reads as [`ScaleReading::Set`]. [`ScaleReading::Undrawn`] is the third
/// case: the file asked for a scale this build cannot draw, so the axis is
/// drawn as the default and the record keeps the word the file used.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ScaleReading {
    /// The axis is on brightfield's default, linear: the plot has no key for
    /// it, or the key names `linear`, or it is a `$param` that declares no
    /// value. Nothing here was chosen.
    #[default]
    Default,
    /// The file sets a transform this build draws and that differs from the
    /// default: `log`, `symlog`, `pow` or `sqrt`. A file that names `linear` reads as
    /// [`ScaleReading::Default`] instead.
    Set(ScaleType),
    /// The file names a scale this build does not draw (`band`, `point`, a
    /// wrong-case `LOG`), as written. The axis draws as
    /// [`ScaleReading::Default`] does.
    Undrawn(String),
}

impl ScaleReading {
    /// The transform the axis draws with: the set one, or linear.
    #[must_use]
    pub fn scale(&self) -> ScaleType {
        match self {
            Self::Set(scale) => *scale,
            Self::Default | Self::Undrawn(_) => ScaleType::Linear,
        }
    }

    /// Whether the file chose a transform this build draws and that differs
    /// from the default.
    #[must_use]
    pub fn is_set(&self) -> bool {
        matches!(self, Self::Set(_))
    }

    /// The scale name the file asked for and this build does not draw, as
    /// written; `None` for the other two readings.
    #[must_use]
    pub fn undrawn(&self) -> Option<&str> {
        match self {
            Self::Undrawn(name) => Some(name),
            Self::Default | Self::Set(_) => None,
        }
    }

    /// The reading of one scale name, as [`ScaleType::from_wire`] judges it.
    pub(super) fn of_name(name: &str) -> Self {
        match ScaleType::from_wire(name) {
            Some(ScaleType::Linear) => Self::Default,
            Some(scale) => Self::Set(scale),
            None => Self::Undrawn(name.to_string()),
        }
    }
}

/// [`ScaleReading`] for each of a plot's positional axes: the record beside
/// [`PlotScales`], which stays `Copy` for the crates that hold it by value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlotScaleReadings {
    /// What the file said of the x axis's scale.
    pub x: ScaleReading,
    /// What the file said of the y axis's scale.
    pub y: ScaleReading,
}

impl PlotScaleReadings {
    /// The reading of one axis.
    #[must_use]
    pub fn axis(&self, axis: PlotAxis) -> &ScaleReading {
        match axis {
            PlotAxis::X => &self.x,
            PlotAxis::Y => &self.y,
        }
    }

    /// The transforms the plot draws with.
    #[must_use]
    pub fn scales(&self) -> PlotScales {
        PlotScales {
            x: self.x.scale(),
            y: self.y.scale(),
        }
    }
}

/// Read what a plot's `xScale` / `yScale` attributes say, reading a lifted
/// `$param` through its declared value.
///
/// The one judge of those attributes: [`resolve_plot_scales_in`] is this
/// reading's [`PlotScaleReadings::scales`], so the scale a plot draws and the
/// word the record keeps cannot disagree about what the file asked for.
///
/// A `$param` at the attribute position resolves through `params` — one hop,
/// not a chain, because a param whose value is another param reference is not
/// a form the spec language produces. A reference that resolves to no string
/// reads as [`ScaleReading::Default`] and carries no word. A value that is no
/// string, a number or a list, does the same: it names no scale.
#[must_use]
pub fn read_plot_scales_in(
    plot: &PlotNode,
    params: &IndexMap<String, crate::ast::ParamNode>,
) -> PlotScaleReadings {
    let read = |axis: PlotAxis| -> ScaleReading {
        let Some(key) = plot_scale_key(axis) else {
            return ScaleReading::Default;
        };
        let named = match plot.attributes.get(key) {
            Some(SpecValue::String(s)) => Some(s.as_str()),
            Some(SpecValue::Param(r)) => match params.get(&r.0) {
                Some(crate::ast::ParamNode::Value(SpecValue::String(s))) => Some(s.as_str()),
                _ => None,
            },
            _ => None,
        };
        named.map_or(ScaleReading::Default, ScaleReading::of_name)
    };
    PlotScaleReadings {
        x: read(PlotAxis::X),
        y: read(PlotAxis::Y),
    }
}

/// Resolve a plot's `xScale` / `yScale` attributes, reading a lifted `$param`
/// through its declared value.
///
/// A pure spec reading, mirroring [`super::resolve_fixed_domains`] and
/// [`super::resolve_plot_insets`]: it says what the author asked for and holds no
/// opinion about what a renderer or a lowerer then does with it.
///
/// The names read are the set [`ScaleType::from_wire`] holds. A name outside that set leaves the axis
/// linear, which `an_unknown_scale_name_degrades_to_linear` holds over a list
/// of near-misses; it is the same degradation an unreadable `xDomain` takes,
/// since a name this build cannot draw is not a reason to draw nothing. The
/// name is kept by [`read_plot_scales_in`], which this is the scales of, and
/// `ParseWarning::UndrawnScale` says it.
///
/// A `$param` at the attribute position resolves through `params`, as
/// [`read_plot_scales_in`] reads it. An unresolvable reference leaves the
/// axis linear.
#[must_use]
pub fn resolve_plot_scales_in(
    plot: &PlotNode,
    params: &IndexMap<String, crate::ast::ParamNode>,
) -> PlotScales {
    read_plot_scales_in(plot, params).scales()
}

/// [`resolve_plot_scales_in`] with no params in scope — the literal-only
/// reading, which is what a render path that was handed a plot and not a spec
/// can answer.
#[must_use]
pub fn resolve_plot_scales(plot: &PlotNode) -> PlotScales {
    resolve_plot_scales_in(plot, &IndexMap::new())
}

#[cfg(test)]
mod tests {
    use super::super::placed::collect_plot_nodes;
    use super::super::tests::plot_with;
    use super::*;
    use crate::ast::{ParamNode, ParamRef, SpecValue};
    use crate::parse::{parse_spec, Format};

    // --- positional scale type (`xScale` / `yScale`) ---

    /// The key is read, per axis, and a plot that never mentions it is linear.
    ///
    /// The second half is what makes the first a measurement: every spec in
    /// the corpus predates this attribute, so a resolver that answered `Log`
    /// unconditionally would also pass a test that only looked at the `log`
    /// plot.
    #[test]
    fn a_plot_written_x_scale_log_resolves_log() {
        let log = || SpecValue::String("log".to_string());
        assert_eq!(
            resolve_plot_scales(&plot_with(&[("xScale", log())])),
            PlotScales {
                x: ScaleType::Log,
                y: ScaleType::Linear
            },
        );
        assert_eq!(
            resolve_plot_scales(&plot_with(&[("yScale", log())])),
            PlotScales {
                x: ScaleType::Linear,
                y: ScaleType::Log
            },
        );
        let none = resolve_plot_scales(&plot_with(&[]));
        assert!(
            none.is_linear(),
            "a plot without the key is linear on both axes, got {none:?}"
        );
    }

    /// `symlog` is its own resolved kind and not a spelling of `log` — the
    /// two differ exactly at zero, which is the reason both are offered.
    #[test]
    fn symlog_resolves_to_its_own_kind() {
        let p = plot_with(&[("xScale", SpecValue::String("symlog".to_string()))]);
        assert_eq!(resolve_plot_scales(&p).x, ScaleType::Symlog);
        assert!(
            !ScaleType::Symlog.drops_nonpositive(),
            "symlog is defined at zero; only log drops those rows"
        );
        assert!(ScaleType::Log.drops_nonpositive());
    }

    /// A name this build cannot draw degrades to linear rather than to
    /// nothing, and the degradation is per axis.
    #[test]
    fn an_unknown_scale_name_degrades_to_linear() {
        for name in ["band", "identity", "LOG", "", "utc"] {
            let p = plot_with(&[("xScale", SpecValue::String(name.to_string()))]);
            assert!(
                resolve_plot_scales(&p).is_linear(),
                "xScale: {name:?} is not a name this build reads and must not leave linear"
            );
        }
    }

    /// The attribute may be a lifted `$param`, and it resolves through the
    /// param's declared value.
    #[test]
    fn a_lifted_param_scale_resolves_through_its_declaration() {
        let p = plot_with(&[("xScale", SpecValue::Param(ParamRef::new("s")))]);
        let mut params = IndexMap::new();
        params.insert(
            "s".to_string(),
            ParamNode::Value(SpecValue::String("log".to_string())),
        );
        assert_eq!(resolve_plot_scales_in(&p, &params).x, ScaleType::Log);
        // Undeclared, and a selection rather than a value, both degrade.
        assert!(resolve_plot_scales_in(&p, &IndexMap::new()).is_linear());
    }

    fn read_scales(attrs: &[(&str, SpecValue)]) -> PlotScaleReadings {
        read_plot_scales_in(&plot_with(attrs), &IndexMap::new())
    }

    fn scale_word(word: &str) -> SpecValue {
        SpecValue::String(word.to_string())
    }

    /// `yScale: log` reads y as set and log; no `yScale`, and `yScale: linear`,
    /// both read y as the default linear; and x does not move with y's key.
    #[test]
    fn a_y_scale_is_read_as_set_only_when_it_differs_from_the_default() {
        let log = read_scales(&[("yScale", scale_word("log"))]);
        assert_eq!(log.y, ScaleReading::Set(ScaleType::Log));
        assert!(log.y.is_set());
        assert_eq!(log.y.scale(), ScaleType::Log);
        assert_eq!(log.x, ScaleReading::Default, "x is unaffected by y's key");

        let none = read_scales(&[]);
        let linear = read_scales(&[("yScale", scale_word("linear"))]);
        for (what, reading) in [("no yScale", none), ("yScale: linear", linear)] {
            assert_eq!(reading.y, ScaleReading::Default, "{what}");
            assert!(!reading.y.is_set(), "{what} is not the analyst's choice");
            assert_eq!(reading.y.scale(), ScaleType::Linear, "{what}");
            assert_eq!(reading.y.undrawn(), None, "{what} carries no word");
            assert_eq!(reading.x, ScaleReading::Default, "{what}: x is unaffected");
        }
    }

    /// A file that sets `xScale: log` and no `yScale` reads x as set and y as
    /// the default.
    #[test]
    fn an_x_scale_set_alone_leaves_y_on_the_default() {
        let read = read_scales(&[("xScale", scale_word("log"))]);
        assert_eq!(read.x, ScaleReading::Set(ScaleType::Log));
        assert!(read.x.is_set());
        assert_eq!(read.y, ScaleReading::Default);
        assert!(!read.y.is_set());
        assert_eq!(read.scales().x, ScaleType::Log);
        assert_eq!(read.scales().y, ScaleType::Linear);
    }

    /// `yScale: identity`, written literally or through a `$param` holding it,
    /// reads as the default linear and carries the word `identity`; a `$param`
    /// nobody declared carries no word.
    #[test]
    fn an_undrawn_scale_name_reads_as_default_and_carries_the_word() {
        let literal = read_scales(&[("yScale", scale_word("identity"))]);
        assert_eq!(literal.y.scale(), ScaleType::Linear, "drawn linear");
        assert!(!literal.y.is_set(), "it reads as the default");
        assert_eq!(literal.y.undrawn(), Some("identity"));
        assert_eq!(literal.x.undrawn(), None, "x is unaffected by y's key");

        let p = plot_with(&[("yScale", SpecValue::Param(ParamRef::new("s")))]);
        let mut params = IndexMap::new();
        params.insert(
            "s".to_string(),
            ParamNode::Value(SpecValue::String("identity".to_string())),
        );
        let through = read_plot_scales_in(&p, &params);
        assert_eq!(through.y.scale(), ScaleType::Linear);
        assert!(!through.y.is_set());
        assert_eq!(through.y.undrawn(), Some("identity"));

        let undeclared = read_plot_scales_in(&p, &IndexMap::new());
        assert_eq!(undeclared.y, ScaleReading::Default);
        assert_eq!(
            undeclared.y.undrawn(),
            None,
            "no word for a param nobody set"
        );
    }

    /// The word is kept as written, for each name `from_wire` refuses: the
    /// near-misses the degradation test lists, and a wrong-case `LOG`.
    #[test]
    fn every_name_from_wire_refuses_is_carried_as_written() {
        for name in ["band", "identity", "LOG", "", "utc"] {
            let read = read_scales(&[("xScale", scale_word(name))]);
            assert_eq!(read.x.undrawn(), Some(name), "xScale: {name:?}");
            assert_eq!(read.x.scale(), ScaleType::Linear, "xScale: {name:?}");
        }
    }

    /// The drawn scale is the record's `scales()`: one judge, so a plot cannot
    /// draw a scale the record did not read.
    #[test]
    fn the_resolved_scales_are_the_records_scales() {
        for (x, y) in [("log", "identity"), ("symlog", "linear"), ("utc", "log")] {
            let p = plot_with(&[("xScale", scale_word(x)), ("yScale", scale_word(y))]);
            assert_eq!(
                resolve_plot_scales_in(&p, &IndexMap::new()),
                read_plot_scales_in(&p, &IndexMap::new()).scales(),
                "xScale: {x}, yScale: {y}"
            );
        }
    }

    /// The resolver reads the axis's key out of the consumed list, so a key
    /// dropped from that list is a key nothing reads.
    #[test]
    fn each_axis_has_its_key_on_the_consumed_list() {
        assert_eq!(plot_scale_key(PlotAxis::X), Some("xScale"));
        assert_eq!(plot_scale_key(PlotAxis::Y), Some("yScale"));
    }

    /// The attribute survives a real parse: `xScale: log` written in a YAML
    /// document reaches `PlotNode::attributes` as the string the resolver
    /// reads, rather than being dropped or lifted into something else.
    #[test]
    fn the_scale_attribute_survives_a_parse() {
        let spec = parse_spec(
            r#"
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: v }
    y: { count: }
xScale: log
"#,
            Format::Yaml,
        )
        .expect("parses");
        let plots = collect_plot_nodes(&spec.spec);
        assert_eq!(resolve_plot_scales(plots[0].1).x, ScaleType::Log);
    }
}

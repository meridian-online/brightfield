//! Positional axis attribute resolvers: fixed and literal domains, tick counts
//! and formats, gridlines, axis ends, axis reversal, and parameter-held axis
//! warnings.

use indexmap::IndexMap;

use crate::ast::{ParamNode, PlotNode, SpecValue};
use crate::date_format::DateFormat;
use crate::number_format::NumberFormat;
use crate::parse::{written_value_text, ParseWarning};

use super::{literal_attribute, plot_setting_needs, read_axis_ticks, PlotAxis};

/// Which of a plot's positional axes are pinned by a `Domain: Fixed`
/// attribute — the request that an axis hold its frame of reference while the
/// dashboard is filtered around it.
///
/// A pure spec reading, mirroring [`super::resolve_plot_insets`] and
/// [`super::resolve_axis_titles`]: it says what the author asked for, and holds no
/// opinion about what a scale then does with it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FixedDomains {
    /// `xDomain: Fixed`, or `xyDomain: Fixed`, is declared on this plot.
    pub x: bool,
    /// `yDomain: Fixed`, or `xyDomain: Fixed`, is declared on this plot.
    pub y: bool,
    /// `fxDomain: Fixed` is declared on this plot: its small charts keep the
    /// columns of its first draw.
    pub fx: bool,
    /// `fyDomain: Fixed` is declared on this plot.
    pub fy: bool,
    /// `colorDomain: Fixed` is declared on this plot: the colour scale holds
    /// the domain of its first draw while filters move the rows.
    pub colour: bool,
}

impl FixedDomains {
    /// Whether no axis, side of the small charts or colour asks for a pin: the
    /// shape of a plot that writes no `Fixed`, and the one a caller may skip work
    /// for.
    #[must_use]
    pub fn is_empty(self) -> bool {
        !self.x && !self.y && !self.fx && !self.fy && !self.colour
    }
}

/// The attribute value Mosaic reads as "pin this domain".
///
/// In a Mosaic spec `Fixed` is a JavaScript symbol; on the YAML/JSON wire it
/// arrives as this bare string, which is the form the vendored corpus carries.
/// Matched exactly rather than case-insensitively: a spec written for Mosaic is
/// the thing being read, and Mosaic resolves the name, not a spelling of it.
const FIXED: &str = "Fixed";

/// Resolve a plot's `xDomain` / `yDomain` pin request from its attributes.
///
/// Literal-only and per-axis, the same reading [`super::resolve_plot_insets`] gives
/// its keys. Any other value — a two-element array of explicit endpoints, a
/// lifted `$param`, an absent key — leaves that axis unpinned here; explicit
/// endpoints are a different instruction with a different effect, not a weaker
/// version of this one, and [`read_domains_in`] reads them.
///
/// `xyDomain: Fixed` stands for each axis that writes no domain of its own, as
/// its two numbers do in [`read_domains_in`], and not for `fxDomain` or
/// `fyDomain`, which hold the panels of small charts.
#[must_use]
pub fn resolve_fixed_domains(plot: &PlotNode) -> FixedDomains {
    let pinned =
        |key: &str| matches!(plot.attributes.get(key), Some(SpecValue::String(s)) if s == FIXED);
    let axis = |own: &str| {
        pinned(if plot.attributes.contains_key(own) {
            own
        } else {
            "xyDomain"
        })
    };
    FixedDomains {
        x: axis("xDomain"),
        y: axis("yDomain"),
        fx: pinned("fxDomain"),
        fy: pinned("fyDomain"),
        colour: pinned("colorDomain"),
    }
}

/// What one positional axis's `xDomain` / `yDomain`, or the both-axes
/// `xyDomain`, writes as the axis's ends.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum DomainReading {
    /// No ends written: no key, a `null`, Mosaic's `Fixed` (which
    /// [`resolve_fixed_domains`] reads), or a `$param` the file does not declare
    /// or that holds a selection. The axis draws the domain its rows give.
    #[default]
    Absent,
    /// Two finite numbers, low end first. `key` is the attribute that wrote
    /// them, `xDomain` or `yDomain` or `xyDomain`.
    Ends {
        /// The attribute that wrote the ends.
        key: &'static str,
        /// The low end.
        lo: f64,
        /// The high end.
        hi: f64,
    },
    /// A list read as a band's categories, in the order the file lists them:
    /// three or more numbers, or two or more words, each listed once. A band
    /// draws its categories in this order, and a category with no rows keeps an
    /// empty slot. A number is named as a band over a number column names its
    /// categories, so `2009` is `"2009"`. Only a band takes it: on any other
    /// axis it changes nothing and is named as a refused domain is.
    ///
    /// Two numbers low first are [`DomainReading::Ends`] even on a band, since
    /// the file cannot say which it meant; a band of numbers reads them as its
    /// two categories.
    Categories {
        /// The attribute that wrote the list.
        key: &'static str,
        /// Each category, as the band names it, in the file's order.
        values: Vec<String>,
        /// The list as written, for the warning that names it.
        value: String,
    },
    /// A value that is not two finite numbers with the low end first, nor a
    /// list of categories: `[100, 0]`, `[0, "high"]`, `[0]`, a number, a word
    /// other than `Fixed`.
    /// The axis draws as if the key were absent. `value` is the value as
    /// written, for the warning that names it.
    Refused {
        /// The attribute that wrote the value.
        key: &'static str,
        /// The value as written.
        value: String,
    },
}

impl DomainReading {
    /// The ends this reading fixes, low first, when it fixes any.
    #[must_use]
    pub fn ends(&self) -> Option<(f64, f64)> {
        match self {
            Self::Ends { lo, hi, .. } => Some((*lo, *hi)),
            Self::Absent | Self::Refused { .. } | Self::Categories { .. } => None,
        }
    }
}

/// The categories a domain list names, in the file's order, or `None` for a
/// list that is not one: fewer than three numbers, a single word, a list that
/// mixes numbers and words, or one that names a category twice.
fn domain_categories(items: &[SpecValue]) -> Option<Vec<String>> {
    let numbers: Option<Vec<String>> = items
        .iter()
        .map(|item| domain_end(item).map(|n| n.to_string()))
        .collect();
    let words: Option<Vec<String>> = items
        .iter()
        .map(|item| match item {
            SpecValue::String(word) => Some(word.clone()),
            _ => None,
        })
        .collect();
    let values = match (numbers, words) {
        (Some(numbers), _) if numbers.len() >= 3 => numbers,
        (_, Some(words)) if words.len() >= 2 => words,
        _ => return None,
    };
    let mut seen = std::collections::HashSet::new();
    values
        .iter()
        .all(|value| seen.insert(value.as_str()))
        .then_some(values)
}

/// [`DomainReading`] for each of a plot's positional axes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DomainReadings {
    /// What the file wrote of the x axis's ends.
    pub x: DomainReading,
    /// What the file wrote of the y axis's ends.
    pub y: DomainReading,
}

impl DomainReadings {
    /// The reading of one axis.
    #[must_use]
    pub fn axis(&self, axis: PlotAxis) -> &DomainReading {
        match axis {
            PlotAxis::X => &self.x,
            PlotAxis::Y => &self.y,
        }
    }
}

/// A number the way a domain end is read: an integer, or a float that is
/// finite.
fn domain_end(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

/// A domain value as the file wrote it, for the warning that names it: a list
/// as `[0, "high"]`, a string in quotes, a lifted `$param` as `$name`.
fn domain_value_text(value: &SpecValue) -> String {
    match value {
        SpecValue::Null => "null".to_string(),
        SpecValue::Bool(b) => b.to_string(),
        SpecValue::Integer(n) => n.to_string(),
        SpecValue::Float(f) => f.to_string(),
        SpecValue::String(s) => format!("\"{s}\""),
        SpecValue::Array(items) => {
            let items: Vec<String> = items.iter().map(domain_value_text).collect();
            format!("[{}]", items.join(", "))
        }
        SpecValue::Param(r) => r.to_wire(),
        _ => "<non-number>".to_string(),
    }
}

/// Read what a plot's `xDomain` / `yDomain`, and the both-axes `xyDomain`, write
/// as each positional axis's ends, reading a lifted `$param` through the value
/// it holds *now*.
///
/// A pure spec reading, mirroring [`resolve_fixed_domains`], which reads the
/// other thing these keys take, Mosaic's `Fixed`. Two numbers with the low end
/// first are [`DomainReading::Ends`]; three or more numbers, or two or more
/// words, are [`DomainReading::Categories`], the order a band draws in
/// (`a_list_of_words_or_of_three_numbers_is_categories`); any other value but
/// `Fixed` or `null` is [`DomainReading::Refused`], so a file that writes
/// `[100, 0]` draws as one without the key and the reading keeps the value to
/// name. The
/// high end first is refused and not read as a reversal, because `xReverse` is
/// the key that turns an axis.
///
/// An axis's own key shadows `xyDomain`: a file that writes `yDomain: Fixed`
/// beside `xyDomain: [0, 1]` fixes y to the data's own domain and x to 0 to 1.
/// A `$param` the file does not declare, or one that holds a selection, holds no
/// value, so the key reads as absent and `xyDomain` stands for that axis.
/// `xyDomain: Fixed` names no ends, so it reads as absent here.
#[must_use]
pub fn read_domains_in(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> DomainReadings {
    let read = |own: &'static str| -> DomainReading {
        let (key, value) = match literal_attribute(plot, params, own) {
            Some(value) => (own, value),
            None => match literal_attribute(plot, params, "xyDomain") {
                Some(value) => ("xyDomain", value),
                None => return DomainReading::Absent,
            },
        };
        match value {
            SpecValue::Null => DomainReading::Absent,
            SpecValue::String(word) if word == FIXED => DomainReading::Absent,
            SpecValue::Array(items) => match items.as_slice() {
                [lo, hi] if domain_end(lo).is_some() && domain_end(hi).is_some() => {
                    match (domain_end(lo), domain_end(hi)) {
                        (Some(lo), Some(hi)) if lo < hi => DomainReading::Ends { key, lo, hi },
                        _ => DomainReading::Refused {
                            key,
                            value: domain_value_text(value),
                        },
                    }
                }
                listed => match domain_categories(listed) {
                    Some(values) => DomainReading::Categories {
                        key,
                        values,
                        value: domain_value_text(value),
                    },
                    None => DomainReading::Refused {
                        key,
                        value: domain_value_text(value),
                    },
                },
            },
            _ => DomainReading::Refused {
                key,
                value: domain_value_text(value),
            },
        }
    };
    DomainReadings {
        x: read("xDomain"),
        y: read("yDomain"),
    }
}

/// [`read_domains_in`] with no params in scope: the literal-only reading, which
/// is what a caller handed a plot and not a spec can answer.
#[must_use]
pub fn resolve_domains(plot: &PlotNode) -> DomainReadings {
    read_domains_in(plot, &IndexMap::new())
}

/// The tick count a renderer draws when a plot sets neither key — the count
/// the scene builder's `compute_ticks` calls drew before this resolver
/// existed, and what [`TickCounts::x_target`]/[`TickCounts::y_target`] fall
/// back to.
pub const DEFAULT_TICK_COUNT: usize = 5;

/// Which positional axes carry a `xTicks` / `yTicks` target tick count, and
/// what it is.
///
/// A pure spec reading, mirroring [`FixedDomains`] and [`super::AxisTitles`]: it says
/// what the author asked for, and holds no opinion about what a scale then
/// does with it. `None` covers both "the key is absent" and "the key is
/// present but not a request this build can act on" — see
/// [`tick_count_target`] for what is — which
/// [`crate::parse::ParseWarning::InvalidTickCount`] has already named at
/// parse time, exactly as [`super::resolve_plot_insets`]'s malformed inset is named
/// by `NonNumericInset` rather than by this resolver.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickCounts {
    /// `xTicks`'s target count, when the plot wrote a valid one.
    pub x: Option<usize>,
    /// `yTicks`'s target count, when the plot wrote a valid one.
    pub y: Option<usize>,
}

impl TickCounts {
    /// The x axis's target tick count: what the plot asked for, or
    /// [`DEFAULT_TICK_COUNT`].
    #[must_use]
    pub fn x_target(self) -> usize {
        self.x.unwrap_or(DEFAULT_TICK_COUNT)
    }

    /// The y axis's target tick count: what the plot asked for, or
    /// [`DEFAULT_TICK_COUNT`].
    #[must_use]
    pub fn y_target(self) -> usize {
        self.y.unwrap_or(DEFAULT_TICK_COUNT)
    }
}

/// The most ticks one axis is asked to aim for.
///
/// A count reaches the tick loop as a step of `span / count` and the loop
/// draws one labelled tick per step, so a count with no upper bound is an
/// allocation with none: `xTicks: 1000000000` would try to build a billion
/// labelled ticks on the thread that draws the window. A count past this is
/// judged the malformed value it almost certainly is — a slip of extra zeros —
/// and named, rather than clamped to a number the author did not write.
pub const MAX_TICK_COUNT: usize = 1000;

/// The one judge of a `xTicks` / `yTicks` value: the target count it sets, or
/// `None` when the value is not a target.
///
/// A target is a literal whole number from 1 to [`MAX_TICK_COUNT`], written as
/// an integer or as a float with no fractional part. d3's tick rule
/// (`nice_step`, `crates/brightfield-render/src/axis.rs`) takes the count as a
/// target to aim a 1/2/5 step at, and a target of zero, a negative one or a
/// fractional one is not one it can aim at.
///
/// `None` is not itself a warning. The parser reads a lifted `$param` as a
/// recorded deferral and judges nothing, having not yet seen the value the param
/// will hold; [`resolve_tick_counts_in`] reads the value the param holds, and
/// [`param_held_axis_warnings`] names it when this function refuses it. The
/// parser asks this same function to decide which `None`s are malformed values
/// to name, so the resolver and the warning cannot disagree about what a valid
/// count is.
#[must_use]
pub fn tick_count_target(value: &SpecValue) -> Option<usize> {
    let whole = match value {
        SpecValue::Integer(n) => usize::try_from(*n).ok()?,
        // Saturating cast: a float too large for `usize` lands on `usize::MAX`
        // and fails the range check below like any other oversized count.
        SpecValue::Float(f) if f.fract() == 0.0 => *f as usize,
        _ => return None,
    };
    (1..=MAX_TICK_COUNT).contains(&whole).then_some(whole)
}

/// Resolve a plot's `xTicks` / `yTicks` target tick count from its attributes:
/// a literal, or a `$param` whose value param holds a target *now*, so a plot
/// redrawn after the param is written draws at the count the param then holds
/// ([`literal_attribute`]). Per-axis, as [`read_domains_in`] reads its keys.
///
/// A param that holds no target, a selection, and a param nobody declared ask for
/// no count, and the plot draws as a file without the key does.
#[must_use]
pub fn resolve_tick_counts_in(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> TickCounts {
    let target = |key: &str| literal_attribute(plot, params, key).and_then(tick_count_target);
    TickCounts {
        x: target("xTicks"),
        y: target("yTicks"),
    }
}

/// [`resolve_tick_counts_in`] with no params in scope: the literal-only reading,
/// which is what a caller handed a plot and not a spec can answer.
#[must_use]
pub fn resolve_tick_counts(plot: &PlotNode) -> TickCounts {
    resolve_tick_counts_in(plot, &IndexMap::new())
}

/// A tick format a plot asked for, read as the kind of axis text it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AxisFormat {
    /// A d3-format number specifier (`s`, `.2s`, `,d`), for a number axis.
    Number(NumberFormat),
    /// A d3-time-format date specifier (`%b`, `%Y-%m-%d`), for a date axis.
    Date(DateFormat),
}

/// Which positional axes carry an `xTickFormat` / `yTickFormat` this build
/// reads, and what it is.
///
/// A pure spec reading, like [`TickCounts`]: it says what the author asked for
/// and holds no opinion about what a scale then does with it — whether the axis
/// is one the format is for is settled where the scale is known, by
/// `brightfield_render::axis::tick_format_crosses_axis`. `None` covers the key
/// being absent or `null`, being a `$param` that holds no format (a selection
/// holds no value, and neither does a param nobody declared), and being a value
/// that is no format or
/// names a directive this build does not read, which
/// [`crate::parse::ParseWarning`] has named at parse time, or
/// [`param_held_axis_warnings`] names when the value is a param's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickFormats {
    /// `xTickFormat`, when the plot wrote a format this build reads.
    pub x: Option<AxisFormat>,
    /// `yTickFormat`, when the plot wrote a format this build reads.
    pub y: Option<AxisFormat>,
}

/// What a `xTickFormat` / `yTickFormat` value is, as the one judge reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TickFormatReading {
    /// A format this build reads.
    Format(AxisFormat),
    /// A date format that names a directive this build does not read, as it was
    /// written (`%K`). The axis draws its default text.
    UnreadDirective(String),
    /// `null` (Mosaic's "no format") or a lifted `$param` handed to this judge
    /// itself: a recorded deferral, not a typo. The axis draws its default text
    /// and nothing is said. [`resolve_tick_formats_in`] reads a `$param` through
    /// to the value it holds before it asks, so a param is judged on that value.
    Deferred,
    /// A value that is no format: `~~`, `.f`, a number, a list. The axis draws
    /// its default text and the parser names the value.
    Invalid,
}

/// The one judge of a `xTickFormat` / `yTickFormat` value, for the parser that
/// warns and the resolver that reads, so the two cannot disagree about what a
/// valid format is.
///
/// A string is a number format when d3-format's grammar reads it
/// ([`NumberFormat::parse`]). Otherwise it is a date format when it holds a
/// `%` directive and each directive in it is one d3-time-format reads
/// ([`DateFormat::parse`]), as `what_the_parser_warns_about_and_what_the_reader_accepts_do_not_overlap`
/// holds. A `%` ends a d3-format specifier (`%`, `+.1%`) and so
/// never has a character after it there, which is what tells a date directive
/// from a number specifier's percent sign: `abc%` is a mistyped number format, and
/// `%K` a date format with a directive this build does not read.
#[must_use]
pub fn read_tick_format(value: &SpecValue) -> TickFormatReading {
    match value {
        SpecValue::Param(_) | SpecValue::Null => TickFormatReading::Deferred,
        SpecValue::String(spec) => {
            if let Some(number) = NumberFormat::parse(spec) {
                return TickFormatReading::Format(AxisFormat::Number(number));
            }
            let dated = spec.match_indices('%').any(|(at, _)| at + 1 < spec.len());
            match DateFormat::parse(spec) {
                Ok(date) if dated && date.has_directive() => {
                    TickFormatReading::Format(AxisFormat::Date(date))
                }
                Err(directive) if dated => TickFormatReading::UnreadDirective(directive),
                _ => TickFormatReading::Invalid,
            }
        }
        _ => TickFormatReading::Invalid,
    }
}

/// Resolve a plot's `xTickFormat` / `yTickFormat` from its attributes: a literal,
/// or a `$param` whose value param holds a format *now*, as
/// [`resolve_tick_counts_in`] reads its keys. A param that holds no format, a
/// selection, and a param nobody declared ask for none.
#[must_use]
pub fn resolve_tick_formats_in(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> TickFormats {
    let read = |key: &str| match literal_attribute(plot, params, key).map(read_tick_format) {
        Some(TickFormatReading::Format(format)) => Some(format),
        _ => None,
    };
    TickFormats {
        x: read("xTickFormat"),
        y: read("yTickFormat"),
    }
}

/// [`resolve_tick_formats_in`] with no params in scope: the literal-only reading.
#[must_use]
pub fn resolve_tick_formats(plot: &PlotNode) -> TickFormats {
    resolve_tick_formats_in(plot, &IndexMap::new())
}

/// Which positional axes draw gridlines behind the marks.
///
/// A pure spec reading, like [`TickCounts`]: it says what the author asked for
/// and holds no opinion about what a scene then does with it. Each axis
/// resolves in three steps: the key that names the axis (`xGrid`, `yGrid`)
/// when it holds a switch, else the bare `grid` when it holds one, else the
/// default, which is to draw. A plot that sets none of the three draws the
/// gridlines it drew before these keys were read, and the axis key outranks
/// the bare one: `grid: true` with `xGrid: false` draws the horizontal rules
/// and leaves the vertical ones out.
///
/// A value that is no switch reads as absent — [`grid_switch`] is the judge,
/// and [`crate::parse::ParseWarning::InvalidGridSwitch`] names it at parse
/// time, exactly as [`resolve_tick_counts`]'s malformed count is named by
/// `InvalidTickCount` rather than by this resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridLines {
    /// Whether the x axis draws its vertical rules, one at each x tick.
    pub x: bool,
    /// Whether the y axis draws its horizontal rules, one at each y tick.
    pub y: bool,
}

impl Default for GridLines {
    /// Both axes draw: the gridlines a plot drew before `grid`, `xGrid` and
    /// `yGrid` were read.
    fn default() -> Self {
        Self { x: true, y: true }
    }
}

/// The one judge of a `grid` / `xGrid` / `yGrid` value: the switch it sets.
///
/// A literal `true` or `false` is a switch. A colour string, a number, a list,
/// `null` and a lifted `$param` are no switch this build reads. `None` is not
/// itself a warning. The parser reads a lifted `$param` as a recorded deferral
/// and judges nothing; [`resolve_grid_lines_in`] reads the value the param holds,
/// and [`param_held_axis_warnings`] names it when this function refuses it. The
/// parser asks this same function to decide which `None`s are malformed values
/// to name, so the resolver and the warning cannot disagree about what a valid
/// switch is.
#[must_use]
pub fn grid_switch(value: &SpecValue) -> Option<bool> {
    match value {
        SpecValue::Bool(on) => Some(*on),
        _ => None,
    }
}

/// Resolve a plot's `grid` / `xGrid` / `yGrid` from its attributes: a literal, or
/// a `$param` whose value param holds a switch *now*, as
/// [`resolve_tick_counts_in`] reads its keys, with the axis key outranking the
/// bare one. A param that holds no switch, a selection, and a param nobody
/// declared read as the key absent, so the axis key a param fails to answer
/// leaves the bare `grid` standing.
#[must_use]
pub fn resolve_grid_lines_in(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> GridLines {
    let read = |key: &str| literal_attribute(plot, params, key).and_then(grid_switch);
    let both = read("grid");
    let default = GridLines::default();
    GridLines {
        x: read("xGrid").or(both).unwrap_or(default.x),
        y: read("yGrid").or(both).unwrap_or(default.y),
    }
}

/// [`resolve_grid_lines_in`] with no params in scope: the literal-only reading.
#[must_use]
pub fn resolve_grid_lines(plot: &PlotNode) -> GridLines {
    resolve_grid_lines_in(plot, &IndexMap::new())
}

/// The warnings a plot's `xTicks` / `yTicks`, `xTickFormat` / `yTickFormat`,
/// `grid` / `xGrid` / `yGrid`, `xZero` / `yZero`, `xNice` / `yNice` and
/// `xReverse` / `yReverse` earn when the key is a `$param` whose value param
/// holds a value the key's judge refuses: the warning the same value written in
/// the file raises at parse time, so a file that writes `xTicks: 0` and one that
/// writes `xTicks: $n` beside `n: 0` are named alike
/// (`a_param_holding_a_bad_literal_raises_the_warning_the_literal_raises`).
///
/// The parser reads `$n` as a recorded deferral and says nothing, because it has
/// not yet seen the value the param will hold; the value is known where the
/// params are, when the plot is composed, and again after each write. A
/// selection, a param nobody declared, a param that holds a param (a deferral,
/// as a literal `$name` is: `a_param_holding_a_param_raises_no_warning_and_reads_as_the_key_absent`),
/// a held value the judge reads, and a key written as a literal (named at parse
/// time) raise nothing here.
///
/// Each arm asks the judge the resolver reads the key through, and builds the
/// variant the parser builds, with the value text the parser shows, so the
/// literal's warning and the param's are one warning.
#[must_use]
pub fn param_held_axis_warnings(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Vec<ParseWarning> {
    let mut out = Vec::new();
    for (key, value) in &plot.attributes {
        let SpecValue::Param(param) = value else {
            continue;
        };
        let Some(ParamNode::Value(held)) = params.get(&param.0) else {
            continue;
        };
        // A param that holds a param is a deferral, as a literal `$name` is.
        if matches!(held, SpecValue::Param(_)) {
            continue;
        }
        out.extend(refused_setting_warning(key, held));
    }
    out
}

/// The warning a plot's setting earns when `value`, written at `key` or held by
/// a param it names, is one the key's judge refuses.
///
/// A title that is not text is left to the parser, which names it.
#[must_use]
pub fn refused_setting_warning(key: &str, value: &SpecValue) -> Option<ParseWarning> {
    let attribute = key.to_string();
    match key {
        "xTicks" | "yTicks" | "fxTicks" | "fyTicks" => read_axis_ticks(value)
            .is_none()
            .then_some(ParseWarning::InvalidTickCount { attribute }),
        "xTickFormat" | "yTickFormat" | "fxTickFormat" | "fyTickFormat" => {
            match read_tick_format(value) {
                TickFormatReading::Format(_) | TickFormatReading::Deferred => None,
                TickFormatReading::Invalid => Some(ParseWarning::InvalidTickFormat {
                    attribute,
                    value: written_value_text(value),
                }),
                TickFormatReading::UnreadDirective(directive) => {
                    Some(ParseWarning::UnreadDateDirective {
                        attribute,
                        value: written_value_text(value),
                        directive,
                    })
                }
            }
        }
        "grid" | "xGrid" | "yGrid" | "facetGrid" | "fxGrid" | "fyGrid" => grid_switch(value)
            .is_none()
            .then_some(ParseWarning::InvalidGridSwitch { attribute }),
        "xZero" | "yZero" | "xNice" | "yNice" => axis_end_switch(value)
            .is_none()
            .then_some(ParseWarning::InvalidAxisEndSwitch { attribute }),
        "xReverse" | "yReverse" | "fxReverse" | "fyReverse" => axis_reverse_switch(value)
            .is_none()
            .then_some(ParseWarning::InvalidAxisReverseSwitch { attribute }),
        key => plot_setting_needs(key, value).map(|needs| ParseWarning::InvalidScaleSetting {
            attribute,
            value: written_value_text(value),
            needs: needs.to_string(),
        }),
    }
}

/// What one positional axis asks of where it starts and ends: `xZero` and
/// `xNice`, or `yZero` and `yNice`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AxisEnd {
    /// The axis carries its domain to zero if the data stops short of it. It
    /// extends a domain and does not narrow one: a data range that already holds
    /// zero is left as it is.
    pub zero: bool,
    /// The axis ends on round numbers — the steps its ticks are drawn at — and
    /// widens its domain outward to reach them.
    pub nice: bool,
}

impl AxisEnd {
    /// Whether the axis asks for neither, the state in which the renderer has
    /// nothing to do to its domain.
    #[must_use]
    pub fn is_empty(self) -> bool {
        !self.zero && !self.nice
    }
}

/// Where a plot's positional axes start and end — `xZero`, `xNice`, `yZero`
/// and `yNice`.
///
/// A pure spec reading, mirroring [`GridLines`] and [`TickCounts`]: it says what
/// the author asked for and holds no opinion about the scale it lands on. The
/// default asks for nothing on either axis, which is what a plot drew before the
/// four keys were read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AxisEnds {
    /// The x axis's request.
    pub x: AxisEnd,
    /// The y axis's request.
    pub y: AxisEnd,
}

impl AxisEnds {
    /// Whether neither axis asks for anything — the shape of a plot that
    /// writes no one of the four keys, and the one a caller may skip work for.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.x.is_empty() && self.y.is_empty()
    }
}

/// The one judge of an `xZero` / `yZero` / `xNice` / `yNice` value: the switch
/// it sets.
///
/// A literal `true` or `false` is a switch. Observable Plot also reads a number
/// or an interval at a `nice` key, as the count or the step to round to; this
/// build reads neither, and neither is a switch. A string, a list, `null` and a
/// lifted `$param` are no switch either. `None` is not itself a warning. The
/// parser reads a lifted `$param` as a recorded deferral and judges nothing;
/// [`resolve_axis_ends_in`] reads the value the param holds, and
/// [`param_held_axis_warnings`] names it when this function refuses it. The
/// parser asks this same function to decide which `None`s are malformed values
/// to name, so the resolver and the warning cannot disagree about what a valid
/// switch is.
#[must_use]
pub fn axis_end_switch(value: &SpecValue) -> Option<bool> {
    match value {
        SpecValue::Bool(on) => Some(*on),
        _ => None,
    }
}

/// Resolve a plot's `xZero` / `xNice` / `yZero` / `yNice` from its attributes: a
/// literal, or a `$param` whose value param holds a switch *now*, as
/// [`resolve_grid_lines_in`] reads its keys; a key that is absent, or is no
/// switch, asks for nothing, and so does a param that holds no switch, a
/// selection, or a param nobody declared.
#[must_use]
pub fn resolve_axis_ends_in(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> AxisEnds {
    let on = |key: &str| {
        literal_attribute(plot, params, key)
            .and_then(axis_end_switch)
            .unwrap_or(false)
    };
    AxisEnds {
        x: AxisEnd {
            zero: on("xZero"),
            nice: on("xNice"),
        },
        y: AxisEnd {
            zero: on("yZero"),
            nice: on("yNice"),
        },
    }
}

/// [`resolve_axis_ends_in`] with no params in scope: the literal-only reading.
#[must_use]
pub fn resolve_axis_ends(plot: &PlotNode) -> AxisEnds {
    resolve_axis_ends_in(plot, &IndexMap::new())
}

/// Which positional axes a plot's spec asked to draw from high to low:
/// `xReverse` and `yReverse`.
///
/// A pure spec reading, mirroring [`AxisEnds`]: it says what the author asked
/// for and holds no opinion about the scale it lands on. The default reverses
/// neither axis, which is what a plot drew before the two keys were read — x
/// from the left edge to the right, y from the bottom edge to the top.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AxisReverse {
    /// The x axis draws its lowest value at the right.
    pub x: bool,
    /// The y axis draws its lowest value at the top.
    pub y: bool,
}

impl AxisReverse {
    /// Whether neither axis is reversed — the shape of a plot that writes
    /// neither key, and the one a caller may skip work for.
    #[must_use]
    pub fn is_empty(self) -> bool {
        !self.x && !self.y
    }
}

/// The one judge of an `xReverse` / `yReverse` value: the switch it sets.
///
/// A literal `true` or `false` is a switch. A string, a number, a list, `null`
/// and a lifted `$param` are no switch. `None` is not itself a warning. The
/// parser reads a lifted `$param` as a recorded deferral and judges nothing;
/// [`resolve_axis_reverse_in`] reads the value the param holds, and
/// [`param_held_axis_warnings`] names it when this function refuses it. The
/// parser asks this same function to decide which `None`s are malformed values
/// to name, so the resolver and the warning cannot disagree about what a valid
/// switch is.
#[must_use]
pub fn axis_reverse_switch(value: &SpecValue) -> Option<bool> {
    match value {
        SpecValue::Bool(on) => Some(*on),
        _ => None,
    }
}

/// Resolve a plot's `xReverse` / `yReverse` from its attributes: a literal, or a
/// `$param` whose value param holds a switch *now*, as [`resolve_axis_ends_in`]
/// reads its keys; a key that is absent, or is no switch, reverses nothing, and
/// so does a param that holds no switch, a selection, or a param nobody declared.
#[must_use]
pub fn resolve_axis_reverse_in(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> AxisReverse {
    let on = |key: &str| {
        literal_attribute(plot, params, key)
            .and_then(axis_reverse_switch)
            .unwrap_or(false)
    };
    AxisReverse {
        x: on("xReverse"),
        y: on("yReverse"),
    }
}

/// [`resolve_axis_reverse_in`] with no params in scope: the literal-only reading.
#[must_use]
pub fn resolve_axis_reverse(plot: &PlotNode) -> AxisReverse {
    resolve_axis_reverse_in(plot, &IndexMap::new())
}

#[cfg(test)]
mod tests {
    use super::super::colour::colour_domain;
    use super::super::placed::collect_plot_nodes;
    use super::super::tests::plot_with;
    use super::*;
    use crate::ast::{ParamNode, ParamRef, SelectionNode, SpecValue};
    use crate::parse::{parse_spec, Format};

    // --- positional domain pinning (`Domain: Fixed`) ---

    /// Each positional axis is read on its own key, and neither reaches across.
    #[test]
    fn fixed_is_read_per_axis() {
        let fixed = || SpecValue::String("Fixed".to_string());
        assert_eq!(
            resolve_fixed_domains(&plot_with(&[("xDomain", fixed())])),
            FixedDomains {
                x: true,
                y: false,
                colour: false,
                ..FixedDomains::default()
            }
        );
        assert_eq!(
            resolve_fixed_domains(&plot_with(&[("yDomain", fixed())])),
            FixedDomains {
                x: false,
                y: true,
                colour: false,
                ..FixedDomains::default()
            }
        );
        assert_eq!(
            resolve_fixed_domains(&plot_with(&[("xDomain", fixed()), ("yDomain", fixed())])),
            FixedDomains {
                x: true,
                y: true,
                colour: false,
                ..FixedDomains::default()
            }
        );
        assert!(resolve_fixed_domains(&plot_with(&[])).is_empty());
    }

    /// `colorDomain: Fixed` asks for a colour pin, and is still no domain.
    #[test]
    fn color_domain_fixed_asks_for_a_colour_pin() {
        let plot = plot_with(&[("colorDomain", SpecValue::String("Fixed".to_string()))]);
        assert_eq!(
            resolve_fixed_domains(&plot),
            FixedDomains {
                x: false,
                y: false,
                colour: true,
                ..FixedDomains::default()
            }
        );
        assert_eq!(colour_domain(&SpecValue::String("Fixed".into())), None);
    }

    /// **Every other value at these keys leaves the axis unpinned.** A
    /// two-element domain and a `$param` are different instructions with
    /// different effects, which [`read_domains_in`] reads — a resolver that
    /// treated any `xDomain` as a `Fixed` pin would capture the rows' domain
    /// over `mark-types.yaml`'s explicit `[-1, 8]`.
    #[test]
    fn only_the_fixed_literal_pins_an_axis() {
        for value in [
            SpecValue::Array(vec![SpecValue::Integer(0), SpecValue::Integer(100)]),
            SpecValue::Param(ParamRef::new("domain")),
            SpecValue::String("fixed".to_string()),
            SpecValue::String("FIXED".to_string()),
            SpecValue::Null,
            SpecValue::Bool(true),
        ] {
            let p = plot_with(&[("xDomain", value.clone())]);
            assert!(
                resolve_fixed_domains(&p).is_empty(),
                "xDomain: {value:?} is not the Fixed literal and must not pin the axis"
            );
        }
    }

    /// `xyDomain: Fixed` pins each axis that writes no domain of its own, a
    /// facet's domain pins neither, and an axis that writes its own keeps it.
    #[test]
    fn the_shorthand_pins_the_axes_that_write_no_domain_of_their_own() {
        let fixed = || SpecValue::String("Fixed".to_string());
        let pinned = |attrs: &[(&str, SpecValue)]| {
            let fixed = resolve_fixed_domains(&plot_with(attrs));
            (fixed.x, fixed.y)
        };
        assert_eq!(pinned(&[("xyDomain", fixed())]), (true, true));
        assert_eq!(
            pinned(&[
                ("xyDomain", fixed()),
                (
                    "xDomain",
                    SpecValue::Array(vec![SpecValue::Integer(0), SpecValue::Integer(9)])
                )
            ]),
            (false, true)
        );
        for key in ["fxDomain", "fyDomain"] {
            assert_eq!(pinned(&[(key, fixed())]), (false, false), "{key}");
            let sides = resolve_fixed_domains(&plot_with(&[(key, fixed())]));
            let wanted = (key == "fxDomain", key == "fyDomain");
            assert_eq!((sides.fx, sides.fy), wanted, "{key}");
        }
    }

    /// A pin written under `plotDefaults` reaches a plot that sets no
    /// `xDomain`/`yDomain` of its own: `Walker::walk_plot` merges the whole
    /// `plotDefaults` bag into a plot's attributes before `resolve_fixed_domains`
    /// ever runs, so the resolver — which reads `plot.attributes` alone and
    /// cannot tell where an entry came from — sees the default exactly as it
    /// would a value written on the plot directly. This closes the
    /// `plotDefaults` clause of `deviations.yaml` DEV-0005.
    #[test]
    fn a_plot_defaults_pin_reaches_a_plot_that_does_not_set_its_own() {
        let parsed = parse_spec(
            r"
data:
  t:
    - { x: 1, y: 2 }
plotDefaults:
  xDomain: Fixed
plot:
  - { mark: dot, data: { from: t }, x: x, y: y }
",
            Format::Yaml,
        )
        .expect("parse");
        let nodes = collect_plot_nodes(&parsed.spec);
        assert_eq!(nodes.len(), 1, "one plot");
        assert!(
            resolve_fixed_domains(nodes[0].1).x,
            "the plot sets no xDomain of its own; the plotDefaults pin should reach it"
        );
    }

    /// **The override, not just the reach.** The merge only fills a key the
    /// plot left unset (`attributes.entry(key).or_insert(default)`), so a
    /// plot's own, different instruction at the same key is not overwritten
    /// by the default sitting next to it — the first of three
    /// precedence pairs, "a per-plot value of the same attribute wins over
    /// the default".
    #[test]
    fn a_plots_own_xdomain_wins_over_the_same_key_under_plot_defaults() {
        let parsed = parse_spec(
            r"
data:
  t:
    - { x: 1, y: 2 }
plotDefaults:
  xDomain: Fixed
plot:
  - { mark: dot, data: { from: t }, x: x, y: y }
xDomain: [0, 100]
",
            Format::Yaml,
        )
        .expect("parse");
        let nodes = collect_plot_nodes(&parsed.spec);
        assert_eq!(nodes.len(), 1, "one plot");
        assert!(
            !resolve_fixed_domains(nodes[0].1).x,
            "the plot's own xDomain is an explicit two-element domain, not \
             Fixed; the plotDefaults entry must not overwrite it with a pin"
        );
    }

    // --- positional domain ends written as two numbers ---

    fn pair(lo: SpecValue, hi: SpecValue) -> SpecValue {
        SpecValue::Array(vec![lo, hi])
    }

    fn word(w: &str) -> SpecValue {
        SpecValue::String(w.to_string())
    }

    /// Two finite numbers, low end first, are the axis's ends, whichever of an
    /// integer or a float each is written as, and a negative end is an end.
    #[test]
    fn two_numbers_low_first_are_read_as_the_ends() {
        let read = |lo: SpecValue, hi: SpecValue| {
            read_domains_in(&plot_with(&[("xDomain", pair(lo, hi))]), &IndexMap::new())
                .x
                .ends()
        };
        assert_eq!(
            read(SpecValue::Integer(0), SpecValue::Integer(100)),
            Some((0.0, 100.0))
        );
        assert_eq!(
            read(SpecValue::Float(1.5), SpecValue::Float(2.1)),
            Some((1.5, 2.1))
        );
        assert_eq!(
            read(SpecValue::Integer(-60), SpecValue::Float(180.5)),
            Some((-60.0, 180.5))
        );
    }

    /// **Each axis is read on its own key, and `xyDomain` stands for an axis
    /// whose own key writes no ends.** An axis's own key wins, even when what it
    /// says is `Fixed`, which is no ends: `yDomain: Fixed` beside
    /// `xyDomain: [0, 1]` leaves y to the rows.
    #[test]
    fn an_axis_is_read_on_its_own_key_before_the_shorthand() {
        let ends = || pair(SpecValue::Integer(0), SpecValue::Integer(1));
        let other = || pair(SpecValue::Integer(5), SpecValue::Integer(9));
        let params = IndexMap::new();

        let x_only = read_domains_in(&plot_with(&[("xDomain", ends())]), &params);
        assert_eq!(x_only.x.ends(), Some((0.0, 1.0)));
        assert_eq!(x_only.y, DomainReading::Absent);

        let both = read_domains_in(&plot_with(&[("xyDomain", ends())]), &params);
        assert_eq!(both.x.ends(), Some((0.0, 1.0)));
        assert_eq!(both.y.ends(), Some((0.0, 1.0)));

        let own_wins = read_domains_in(
            &plot_with(&[("xyDomain", ends()), ("yDomain", other())]),
            &params,
        );
        assert_eq!(own_wins.x.ends(), Some((0.0, 1.0)));
        assert_eq!(own_wins.y.ends(), Some((5.0, 9.0)));

        let fixed_wins = read_domains_in(
            &plot_with(&[("xyDomain", ends()), ("yDomain", word("Fixed"))]),
            &params,
        );
        assert_eq!(fixed_wins.x.ends(), Some((0.0, 1.0)));
        assert_eq!(fixed_wins.y, DomainReading::Absent);
    }

    /// **`Fixed`, a `null`, and a `$param` with no value to read are no ends.**
    /// `Fixed` is [`resolve_fixed_domains`]'s, a param the file does not declare
    /// or one that holds a selection writes no ends, and each of them reads as
    /// absent and not as refused: a refusal is a warning.
    #[test]
    fn fixed_null_and_a_param_with_no_value_are_no_ends() {
        let mut params: IndexMap<String, ParamNode> = IndexMap::new();
        params.insert(
            "picked".to_string(),
            ParamNode::Selection(SelectionNode {
                select: crate::vocab::SelectionResolution::Crossfilter,
                status: crate::vocab::ImplStatus::Implemented,
                options: IndexMap::new(),
            }),
        );
        for value in [
            word("Fixed"),
            SpecValue::Null,
            SpecValue::Param(ParamRef::new("picked")),
            SpecValue::Param(ParamRef::new("nowhere")),
        ] {
            let read = read_domains_in(&plot_with(&[("xDomain", value.clone())]), &params);
            assert_eq!(read.x, DomainReading::Absent, "xDomain: {value:?}");
        }
    }

    /// **A `$param` is read through the value it holds.** A pair is the ends, a
    /// bad value is refused with its own text, as the literal would be.
    #[test]
    fn a_param_is_read_through_its_value() {
        let mut params: IndexMap<String, ParamNode> = IndexMap::new();
        params.insert(
            "ends".to_string(),
            ParamNode::Value(pair(SpecValue::Integer(0), SpecValue::Integer(100))),
        );
        params.insert(
            "backwards".to_string(),
            ParamNode::Value(pair(SpecValue::Integer(100), SpecValue::Integer(0))),
        );
        let read = |name: &str| {
            read_domains_in(
                &plot_with(&[("xDomain", SpecValue::Param(ParamRef::new(name)))]),
                &params,
            )
            .x
        };
        assert_eq!(read("ends").ends(), Some((0.0, 100.0)));
        assert_eq!(
            read("backwards"),
            DomainReading::Refused {
                key: "xDomain",
                value: "[100, 0]".to_string()
            }
        );
    }

    /// **A value that is not two finite numbers low first, nor a list of
    /// categories, is refused, with the key and the value as the file wrote
    /// it.** High first, equal ends, a string end beside a number, one end, an
    /// infinite end, an empty list, a bare number and a word that is not
    /// `Fixed`: each is refused and not read as a reversal, half a pair or a pin.
    #[test]
    fn a_value_that_is_not_two_numbers_low_first_is_refused_with_its_text() {
        let int = SpecValue::Integer;
        for (value, text) in [
            (pair(int(100), int(0)), "[100, 0]"),
            (pair(int(5), int(5)), "[5, 5]"),
            (pair(int(0), word("high")), "[0, \"high\"]"),
            (SpecValue::Array(vec![int(0)]), "[0]"),
            (pair(int(0), SpecValue::Float(f64::INFINITY)), "[0, inf]"),
            (SpecValue::Array(vec![]), "[]"),
            (int(50), "50"),
            (word("fixed"), "\"fixed\""),
            (SpecValue::Bool(true), "true"),
        ] {
            let read = read_domains_in(&plot_with(&[("yDomain", value.clone())]), &IndexMap::new());
            assert_eq!(
                read.y,
                DomainReading::Refused {
                    key: "yDomain",
                    value: text.to_string()
                },
                "yDomain: {value:?}"
            );
            assert_eq!(read.x, DomainReading::Absent, "the key names y alone");
        }
    }

    /// **A listed domain orders a band.** A run of years written as a list,
    /// with 2009 among them though no row holds it, parses with no warning
    /// and reads as the band's categories in the file's order, each named as
    /// a band over a number column names it. The render crate's test of the
    /// same name draws it.
    #[test]
    fn a_listed_domain_orders_the_band() {
        let years: Vec<String> = (2001..=2024).map(|y| y.to_string()).collect();
        let source = format!(
            "data:\n  t:\n    - {{ year: 2001 }}\n    - {{ year: 2024 }}\n\
             plot:\n  - {{ mark: barY, data: {{ from: t }}, x: year, y: {{ count: }} }}\n\
             xDomain: [{}]\n",
            years.join(", ")
        );
        let parsed = parse_spec(&source, Format::Yaml).expect("parse");
        assert!(
            parsed.warnings.is_empty(),
            "a listed domain raises no warning: {:?}",
            parsed.warnings
        );
        let nodes = collect_plot_nodes(&parsed.spec);
        let read = read_domains_in(nodes[0].1, &parsed.spec.params);
        let DomainReading::Categories { key, values, .. } = &read.x else {
            panic!("a list of years is a band's categories: {:?}", read.x);
        };
        assert_eq!(*key, "xDomain");
        assert_eq!(values, &years, "the band's order is the file's");
        assert_eq!(read.x.ends(), None, "a list fixes no ends");
    }

    /// **Two or more words, or three or more numbers, are categories; a list
    /// that names one twice or mixes the two is refused.** Two numbers low
    /// first stay the axis's ends: the file cannot say it meant two
    /// categories, and a band of numbers reads them as its two.
    #[test]
    fn a_list_of_words_or_of_three_numbers_is_categories() {
        let int = SpecValue::Integer;
        let read = |value: SpecValue| {
            read_domains_in(&plot_with(&[("xDomain", value)]), &IndexMap::new()).x
        };
        assert_eq!(
            read(SpecValue::Array(vec![word("c"), word("a")])),
            DomainReading::Categories {
                key: "xDomain",
                values: vec!["c".to_string(), "a".to_string()],
                value: "[\"c\", \"a\"]".to_string(),
            }
        );
        assert_eq!(
            read(SpecValue::Array(vec![
                int(0),
                SpecValue::Float(2.5),
                int(9)
            ])),
            DomainReading::Categories {
                key: "xDomain",
                values: vec!["0".to_string(), "2.5".to_string(), "9".to_string()],
                value: "[0, 2.5, 9]".to_string(),
            }
        );
        assert_eq!(read(pair(int(0), int(9))).ends(), Some((0.0, 9.0)));
        for (value, text) in [
            (SpecValue::Array(vec![int(1), int(2), int(1)]), "[1, 2, 1]"),
            (
                SpecValue::Array(vec![int(1), word("a"), int(2)]),
                "[1, \"a\", 2]",
            ),
            (SpecValue::Array(vec![word("a")]), "[\"a\"]"),
        ] {
            assert_eq!(
                read(value),
                DomainReading::Refused {
                    key: "xDomain",
                    value: text.to_string()
                }
            );
        }
    }

    // --- tick count (`xTicks` / `yTicks`) ---

    /// Each positional axis is read on its own key, and neither reaches
    /// across — mirroring [`fixed_is_read_per_axis`].
    #[test]
    fn tick_count_is_read_per_axis() {
        assert_eq!(
            resolve_tick_counts(&plot_with(&[("xTicks", SpecValue::Integer(2))])),
            TickCounts {
                x: Some(2),
                y: None
            }
        );
        assert_eq!(
            resolve_tick_counts(&plot_with(&[("yTicks", SpecValue::Integer(4))])),
            TickCounts {
                x: None,
                y: Some(4)
            }
        );
        assert_eq!(
            resolve_tick_counts(&plot_with(&[
                ("xTicks", SpecValue::Integer(10)),
                ("yTicks", SpecValue::Integer(4)),
            ])),
            TickCounts {
                x: Some(10),
                y: Some(4)
            }
        );
        assert_eq!(resolve_tick_counts(&plot_with(&[])), TickCounts::default());
    }

    /// A plot that sets neither key is drawn at [`DEFAULT_TICK_COUNT`], and that
    /// is five: the target the scene builder's `compute_ticks` calls drew
    /// before either key was read. The drawn ticks are pinned by the shell's default-arm tests
    /// on domains where four and six would draw differently; this pins the
    /// number they are pinning.
    #[test]
    fn a_plot_that_asks_for_nothing_is_drawn_at_five() {
        assert_eq!(DEFAULT_TICK_COUNT, 5);
        let none = resolve_tick_counts(&plot_with(&[]));
        assert_eq!((none.x_target(), none.y_target()), (5, 5));
        let one = resolve_tick_counts(&plot_with(&[("xTicks", SpecValue::Integer(7))]));
        assert_eq!((one.x_target(), one.y_target()), (7, 5));
    }

    /// A whole float (`xTicks: 2.0`) sets the same target an integer would —
    /// the AST's numeric split by literal syntax, not by the author's
    /// intent, is not a second instruction.
    #[test]
    fn a_whole_float_sets_a_target_same_as_the_integer() {
        assert_eq!(
            resolve_tick_counts(&plot_with(&[("xTicks", SpecValue::Float(2.0))])).x,
            Some(2)
        );
    }

    /// **A value that is not a target leaves that axis at the default,
    /// and is warned about.** Zero, negative, fractional and non-numeric are
    /// each a value `nice_step` cannot aim a step at; a `$param` is a
    /// recorded deferral (`resolve_fixed_domains`'s own exclusion), not
    /// a bad request, and defers the same way.
    #[test]
    fn only_a_positive_whole_number_sets_a_target() {
        for value in [
            SpecValue::Integer(0),
            SpecValue::Integer(-3),
            SpecValue::Float(2.5),
            SpecValue::Float(-1.0),
            SpecValue::Float(f64::NAN),
            SpecValue::Float(f64::INFINITY),
            SpecValue::String("10".to_string()),
            SpecValue::Bool(true),
            SpecValue::Null,
            SpecValue::Param(ParamRef::new("n")),
        ] {
            let p = plot_with(&[("xTicks", value.clone())]);
            assert_eq!(
                resolve_tick_counts(&p).x,
                None,
                "xTicks: {value:?} is not a positive whole number and must not set a target"
            );
        }
    }

    /// **The bound is inclusive at the top and exact.** [`MAX_TICK_COUNT`] is
    /// a count an axis can be asked for and one past it is not, as an integer
    /// and as a whole float — so the bound is where it is written, not a
    /// neighbouring number.
    #[test]
    fn the_bound_is_inclusive_and_one_past_it_is_not_a_target() {
        let at = MAX_TICK_COUNT;
        let past = i64::try_from(MAX_TICK_COUNT).expect("the bound fits an i64") + 1;
        assert_eq!(tick_count_target(&SpecValue::Integer(past - 1)), Some(at));
        assert_eq!(tick_count_target(&SpecValue::Integer(past)), None);
        assert_eq!(
            tick_count_target(&SpecValue::Float((past - 1) as f64)),
            Some(at)
        );
        assert_eq!(tick_count_target(&SpecValue::Float(past as f64)), None);
        assert_eq!(tick_count_target(&SpecValue::Integer(1)), Some(1));
    }

    /// A tick count written under `plotDefaults` reaches a plot that sets no
    /// `xTicks`/`yTicks` of its own, exactly as
    /// [`a_plot_defaults_pin_reaches_a_plot_that_does_not_set_its_own`]
    /// verifies for `xDomain`: `Walker::walk_plot` merges the whole
    /// `plotDefaults` bag key-agnostically, before either resolver ever
    /// runs.
    #[test]
    fn a_plot_defaults_tick_count_reaches_a_plot_that_does_not_set_its_own() {
        let parsed = parse_spec(
            r"
data:
  t:
    - { x: 1, y: 2 }
plotDefaults:
  xTicks: 3
plot:
  - { mark: dot, data: { from: t }, x: x, y: y }
",
            Format::Yaml,
        )
        .expect("parse");
        let nodes = collect_plot_nodes(&parsed.spec);
        assert_eq!(nodes.len(), 1, "one plot");
        assert_eq!(
            resolve_tick_counts(nodes[0].1).x,
            Some(3),
            "the plot sets no xTicks of its own; the plotDefaults value should reach it"
        );
    }

    // --- where an axis starts and ends (`xZero` / `xNice` / `yZero` / `yNice`) ---

    /// A plot that writes none of the four keys asks for nothing, which is what
    /// it drew before the keys were read, and `false` asks for the same.
    #[test]
    fn a_plot_that_sets_no_axis_end_key_asks_for_nothing() {
        assert!(resolve_axis_ends(&plot_with(&[])).is_empty());
        let all_false: Vec<(&str, SpecValue)> = ["xZero", "xNice", "yZero", "yNice"]
            .into_iter()
            .map(|key| (key, SpecValue::Bool(false)))
            .collect();
        assert!(
            resolve_axis_ends(&plot_with(&all_false)).is_empty(),
            "`false` on each key asks for what an unset plot gets"
        );
    }

    /// Each key sets its own switch on its own axis, and neither reaches across:
    /// `yZero` does not set `yNice`, and `xNice` does not set `yNice`.
    #[test]
    fn each_axis_end_key_sets_its_own_switch_on_its_own_axis() {
        let only = |key: &str| resolve_axis_ends(&plot_with(&[(key, SpecValue::Bool(true))]));
        let zero = AxisEnd {
            zero: true,
            nice: false,
        };
        let nice = AxisEnd {
            zero: false,
            nice: true,
        };
        let none = AxisEnd::default();
        assert_eq!(only("xZero"), AxisEnds { x: zero, y: none });
        assert_eq!(only("xNice"), AxisEnds { x: nice, y: none });
        assert_eq!(only("yZero"), AxisEnds { x: none, y: zero });
        assert_eq!(only("yNice"), AxisEnds { x: none, y: nice });
    }

    /// A value that is no switch reads as absent, so the axis asks for nothing.
    /// The judge is [`axis_end_switch`], the same one the parser's warning asks.
    /// A number at a `nice` key is a count to Observable Plot and is no switch
    /// here.
    #[test]
    fn a_value_that_is_no_axis_end_switch_reads_as_absent() {
        let no_switches = [
            SpecValue::String("true".to_string()),
            SpecValue::Integer(1),
            SpecValue::Integer(5),
            SpecValue::Null,
            SpecValue::Array(vec![]),
            SpecValue::Param(ParamRef::new("z")),
        ];
        for value in no_switches {
            assert_eq!(axis_end_switch(&value), None, "the judge on {value:?}");
            for key in ["xZero", "xNice", "yZero", "yNice"] {
                assert!(
                    resolve_axis_ends(&plot_with(&[(key, value.clone())])).is_empty(),
                    "`{key}: {value:?}` is read as absent"
                );
            }
        }
        assert_eq!(axis_end_switch(&SpecValue::Bool(true)), Some(true));
        assert_eq!(axis_end_switch(&SpecValue::Bool(false)), Some(false));
    }

    // --- which way an axis runs (`xReverse` / `yReverse`) ---

    /// A plot that writes neither key reverses nothing, which is what it drew
    /// before the keys were read, and `false` asks for the same.
    #[test]
    fn a_plot_that_sets_no_reverse_key_reverses_nothing() {
        assert!(resolve_axis_reverse(&plot_with(&[])).is_empty());
        let both_false = [
            ("xReverse", SpecValue::Bool(false)),
            ("yReverse", SpecValue::Bool(false)),
        ];
        assert!(
            resolve_axis_reverse(&plot_with(&both_false)).is_empty(),
            "`false` on each key asks for what an unset plot gets"
        );
    }

    /// Each key reverses its own axis and neither reaches across: `yReverse`
    /// does not reverse x, and `xReverse` does not reverse y.
    #[test]
    fn each_reverse_key_reverses_its_own_axis_only() {
        let only = |key: &str| resolve_axis_reverse(&plot_with(&[(key, SpecValue::Bool(true))]));
        assert_eq!(only("xReverse"), AxisReverse { x: true, y: false });
        assert_eq!(only("yReverse"), AxisReverse { x: false, y: true });
    }

    /// A value that is no switch reads as absent, so no axis is reversed. The
    /// judge is [`axis_reverse_switch`], the same one the parser's warning asks.
    #[test]
    fn a_value_that_is_no_reverse_switch_reads_as_absent() {
        let no_switches = [
            SpecValue::String("true".to_string()),
            SpecValue::Integer(1),
            SpecValue::Null,
            SpecValue::Array(vec![]),
            SpecValue::Param(ParamRef::new("z")),
        ];
        for value in no_switches {
            assert_eq!(axis_reverse_switch(&value), None, "the judge on {value:?}");
            for key in ["xReverse", "yReverse"] {
                assert!(
                    resolve_axis_reverse(&plot_with(&[(key, value.clone())])).is_empty(),
                    "`{key}: {value:?}` is read as absent"
                );
            }
        }
        assert_eq!(axis_reverse_switch(&SpecValue::Bool(true)), Some(true));
        assert_eq!(axis_reverse_switch(&SpecValue::Bool(false)), Some(false));
    }

    // --- gridlines (`grid` / `xGrid` / `yGrid`) ---

    /// A plot that sets none of the three keys draws gridlines on both axes,
    /// the reading it had before the keys were read. A plot that only asks for
    /// them on is asking for what it already got.
    #[test]
    fn a_plot_that_sets_no_grid_key_draws_gridlines_on_both_axes() {
        let both = GridLines { x: true, y: true };
        assert_eq!(GridLines::default(), both);
        assert_eq!(resolve_grid_lines(&plot_with(&[])), both);
        assert_eq!(
            resolve_grid_lines(&plot_with(&[("grid", SpecValue::Bool(true))])),
            both
        );
        assert_eq!(
            resolve_grid_lines(&plot_with(&[("yGrid", SpecValue::Bool(true))])),
            both,
            "`yGrid: true` alone leaves x at its default rather than turning it off"
        );
    }

    /// Each axis is read on its own key, and neither reaches across.
    #[test]
    fn an_axis_grid_key_is_read_on_its_own_axis() {
        assert_eq!(
            resolve_grid_lines(&plot_with(&[("yGrid", SpecValue::Bool(false))])),
            GridLines { x: true, y: false }
        );
        assert_eq!(
            resolve_grid_lines(&plot_with(&[("xGrid", SpecValue::Bool(false))])),
            GridLines { x: false, y: true }
        );
        assert_eq!(
            resolve_grid_lines(&plot_with(&[
                ("xGrid", SpecValue::Bool(false)),
                ("yGrid", SpecValue::Bool(false)),
            ])),
            GridLines { x: false, y: false }
        );
    }

    /// **The key that names an axis outranks the bare `grid`.** `grid: true`
    /// with `xGrid: false` draws the horizontal rules and not the vertical
    /// ones, and the mirror case turns one axis on under a bare `grid: false`.
    #[test]
    fn the_key_that_names_an_axis_outranks_the_bare_grid() {
        let on = SpecValue::Bool(true);
        let off = SpecValue::Bool(false);
        let cases: [(&[(&str, &SpecValue)], GridLines); 5] = [
            (&[("grid", &off)], GridLines { x: false, y: false }),
            (
                &[("grid", &on), ("xGrid", &off)],
                GridLines { x: false, y: true },
            ),
            (
                &[("grid", &on), ("yGrid", &off)],
                GridLines { x: true, y: false },
            ),
            (
                &[("grid", &off), ("xGrid", &on)],
                GridLines { x: true, y: false },
            ),
            (
                &[("grid", &off), ("xGrid", &on), ("yGrid", &on)],
                GridLines { x: true, y: true },
            ),
        ];
        for (attrs, expected) in cases {
            let owned: Vec<(&str, SpecValue)> =
                attrs.iter().map(|(k, v)| (*k, (*v).clone())).collect();
            assert_eq!(
                resolve_grid_lines(&plot_with(&owned)),
                expected,
                "the reading of {attrs:?}"
            );
        }
    }

    /// A value that is no switch reads as absent, so the axis falls through to
    /// the bare `grid` and then to the default. The judge is
    /// [`grid_switch`], the same one the parser's warning asks.
    #[test]
    fn a_value_that_is_no_grid_switch_reads_as_absent() {
        let draws = GridLines { x: true, y: true };
        let no_switches = [
            SpecValue::String("off".to_string()),
            SpecValue::String("false".to_string()),
            SpecValue::Integer(0),
            SpecValue::Null,
            SpecValue::Array(vec![]),
            SpecValue::Param(ParamRef::new("g")),
        ];
        for value in no_switches {
            assert_eq!(grid_switch(&value), None, "the judge on {value:?}");
            assert_eq!(
                resolve_grid_lines(&plot_with(&[("yGrid", value.clone())])),
                draws,
                "`yGrid: {value:?}` is read as absent, so the default draws"
            );
            assert_eq!(
                resolve_grid_lines(&plot_with(&[
                    ("grid", SpecValue::Bool(false)),
                    ("yGrid", value.clone()),
                ])),
                GridLines { x: false, y: false },
                "`yGrid: {value:?}` is read as absent, so the bare `grid: false` decides"
            );
        }
        assert_eq!(grid_switch(&SpecValue::Bool(true)), Some(true));
        assert_eq!(grid_switch(&SpecValue::Bool(false)), Some(false));
    }

    /// A `plotDefaults` switch reaches a plot that does not write its own, and
    /// a switch the plot writes wins over it — the merge in `walk_plot` is
    /// key-agnostic and keeps the plot's own value.
    #[test]
    fn a_plot_defaults_grid_key_reaches_a_plot_that_does_not_set_its_own() {
        let parsed = parse_spec(
            r"
data:
  t:
    - { x: 1, y: 2 }
plotDefaults:
  yGrid: false
vconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: x, y: y }
  - plot:
      - { mark: dot, data: { from: t }, x: x, y: y }
    yGrid: true
",
            Format::Yaml,
        )
        .expect("parse");
        let nodes = collect_plot_nodes(&parsed.spec);
        assert_eq!(nodes.len(), 2, "two plots");
        assert_eq!(
            resolve_grid_lines(nodes[0].1),
            GridLines { x: true, y: false },
            "the first plot sets no yGrid of its own; the plotDefaults value should reach it"
        );
        assert_eq!(
            resolve_grid_lines(nodes[1].1),
            GridLines { x: true, y: true },
            "the second plot writes yGrid: true, which wins over the default"
        );
    }

    // --- xTickFormat / yTickFormat ---

    fn format_attr(key: &'static str, spec: &str) -> PlotNode {
        plot_with(&[(key, SpecValue::String(spec.to_string()))])
    }

    /// Each axis reads its own key, and a key the plot does not write resolves
    /// to nothing rather than to a default: what an axis then draws is the
    /// renderer's to say.
    #[test]
    fn a_tick_format_is_read_per_axis() {
        let x = resolve_tick_formats(&format_attr("xTickFormat", "s"));
        assert_eq!(x.x, NumberFormat::parse("s").map(AxisFormat::Number));
        assert!(
            x.x.is_some() && x.y.is_none(),
            "only x wrote a format: {x:?}"
        );

        let y = resolve_tick_formats(&format_attr("yTickFormat", "+.1f"));
        assert_eq!(y.y, NumberFormat::parse("+.1f").map(AxisFormat::Number));
        assert!(
            y.x.is_none() && y.y.is_some(),
            "only y wrote a format: {y:?}"
        );

        assert_eq!(
            resolve_tick_formats(&plot_with(&[])),
            TickFormats::default()
        );
    }

    /// A value the judge does not accept resolves to none, whether it is a
    /// typo, a date format with a directive this build does not read, or not a
    /// string; and a date format it does read resolves to a date format.
    #[test]
    fn a_value_that_is_no_format_resolves_to_none() {
        for spec in ["~~", ".f", "%K", "%Y-%K", "abc"] {
            assert_eq!(
                resolve_tick_formats(&format_attr("xTickFormat", spec)).x,
                None,
                "`{spec}` is no format this build reads"
            );
        }
        for value in [
            SpecValue::Integer(3),
            SpecValue::Bool(true),
            SpecValue::Null,
        ] {
            assert_eq!(
                resolve_tick_formats(&plot_with(&[("xTickFormat", value.clone())])).x,
                None,
                "{value:?} is no format"
            );
        }
        for spec in ["%b", "%Y-%m-%d", "%B %Y", "%H:%M"] {
            assert_eq!(
                resolve_tick_formats(&format_attr("xTickFormat", spec)).x,
                DateFormat::parse(spec).ok().map(AxisFormat::Date),
                "`{spec}` is a date format"
            );
        }
    }

    /// The parser stays silent about exactly the values the reader accepts and
    /// the values this build defers, and speaks about the rest. The reader and
    /// the warning are one judgement asked twice, so a value the reader accepts
    /// is never one the warning names.
    #[test]
    fn what_the_parser_warns_about_and_what_the_reader_accepts_do_not_overlap() {
        let s = |v: &str| SpecValue::String(v.to_string());
        let unread = |d: &str| TickFormatReading::UnreadDirective(d.to_string());
        let number = |v: &str| {
            TickFormatReading::Format(AxisFormat::Number(NumberFormat::parse(v).expect("number")))
        };
        let date = |v: &str| {
            TickFormatReading::Format(AxisFormat::Date(DateFormat::parse(v).expect("date")))
        };
        let cases = [
            (s("s"), number("s")),
            (s(".2s"), number(".2s")),
            (s("+f"), number("+f")),
            (s("%"), number("%")),
            (s("+.1%"), number("+.1%")),
            (s("d"), number("d")),
            (s(""), number("")),
            (s("%b"), date("%b")),
            (s("%Y-%m-%d"), date("%Y-%m-%d")),
            (s("%-d %B"), date("%-d %B")),
            (SpecValue::Null, TickFormatReading::Deferred),
            (s("%K"), unread("%K")),
            (s("%Y-%-K"), unread("%-K")),
            (s("%Y-%"), unread("%")),
            (s("~~"), TickFormatReading::Invalid),
            (s(".f"), TickFormatReading::Invalid),
            (s("ss"), TickFormatReading::Invalid),
            (s("abc%"), TickFormatReading::Invalid),
            (SpecValue::Integer(5), TickFormatReading::Invalid),
            (SpecValue::Bool(false), TickFormatReading::Invalid),
            (SpecValue::Array(vec![]), TickFormatReading::Invalid),
        ];
        for (value, reading) in cases {
            assert_eq!(read_tick_format(&value), reading, "the judge on {value:?}");
        }
    }

    /// A `plotDefaults` format reaches a plot that writes no format of its own,
    /// exactly as a `plotDefaults` tick count does: `Walker::walk_plot` merges
    /// the whole bag key-agnostically before either resolver runs.
    #[test]
    fn a_plot_defaults_tick_format_reaches_a_plot_that_does_not_set_its_own() {
        let parsed = parse_spec(
            r"
data:
  t:
    - { x: 1, y: 2 }
plotDefaults:
  yTickFormat: '%'
plot:
  - { mark: dot, data: { from: t }, x: x, y: y }
",
            Format::Yaml,
        )
        .expect("parse");
        let nodes = collect_plot_nodes(&parsed.spec);
        assert_eq!(nodes.len(), 1, "one plot");
        assert_eq!(
            resolve_tick_formats(nodes[0].1).y,
            NumberFormat::parse("%").map(AxisFormat::Number),
            "the plot sets no yTickFormat of its own; the plotDefaults value should reach it"
        );
    }
}

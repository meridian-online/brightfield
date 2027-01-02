//! Plot colour attribute resolvers: colour schemes, colour scales, step counts,
//! pivots, reversal, domains, ranges, and parameter-held colour warnings.

use indexmap::IndexMap;

use crate::ast::{ParamNode, PlotNode, SpecValue};
use crate::parse::{written_value_text, ParseWarning};

use super::literal_attribute;

/// The name a plot's `colorScheme` gives, as the spec wrote it.
///
/// A string is the name. A `$param` is the name its value param holds *now*, so
/// a plot redrawn after the param is written draws in the scheme the param
/// then names; a param that holds anything but a string, a selection, and a
/// param nobody declared are no name. Having no name is not a warning here:
/// whether a written name is one a renderer draws is [`read_colour_scheme`]'s
/// to judge, at parse time, and a plot with no `colorScheme` draws its default.
#[must_use]
pub fn resolve_colour_scheme_name<'a>(
    plot: &'a PlotNode,
    params: &'a IndexMap<String, ParamNode>,
) -> Option<&'a str> {
    match plot.attributes.get("colorScheme")? {
        SpecValue::String(name) => Some(name),
        SpecValue::Param(param) => match params.get(&param.0) {
            Some(ParamNode::Value(SpecValue::String(name))) => Some(name),
            _ => None,
        },
        _ => None,
    }
}

/// The names a plot's `colorScheme` can give and be drawn in, in the order the
/// renderer cycles them, default first.
///
/// This is the list the parser's warning judges against
/// ([`read_colour_scheme`]). `brightfield_render::scale::SequentialScheme` holds
/// its own list of every scheme it draws, and a render-side test holds the two
/// equal in both directions, so a name on one list and not the other fails
/// there. That holds for a name written as a string; a `$param` is read when
/// the plot is drawn, and a param that holds a name on neither list draws the
/// default, which [`param_held_colour_warnings`] names when the plot is composed.
pub const DRAWN_COLOUR_SCHEMES: [&str; 5] = ["viridis", "blues", "turbo", "meridian", "rdbu"];

/// What a plot's `colorScheme` value is, to the parser that warns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourSchemeReading {
    /// A name in [`DRAWN_COLOUR_SCHEMES`]: the plot draws along that ramp.
    Drawn,
    /// `null` or a lifted `$param`: a recorded deferral, not a typo. The name is
    /// read when the spec is drawn, and nothing is said here.
    Deferred,
    /// A name no renderer draws (`magma`, `Viridis`), or a value that is no name
    /// (a number, a list). The plot draws its default ramp and the parser names
    /// the value.
    Unknown,
}

/// The one judge of a plot's `colorScheme` value, for the parser that warns.
///
/// The names it accepts are [`DRAWN_COLOUR_SCHEMES`], case-exact as the
/// renderer's reading is. A `$param` is judged by the parser as a deferral
/// whatever it holds, because the parser has not yet seen the value the param
/// will hold; [`resolve_colour_scheme_name`] reads it when the plot is drawn,
/// and [`param_held_colour_warnings`] asks this judge of what it holds.
#[must_use]
pub fn read_colour_scheme(value: &SpecValue) -> ColourSchemeReading {
    match value {
        SpecValue::Param(_) | SpecValue::Null => ColourSchemeReading::Deferred,
        SpecValue::String(name) if DRAWN_COLOUR_SCHEMES.contains(&name.as_str()) => {
            ColourSchemeReading::Drawn
        }
        _ => ColourSchemeReading::Unknown,
    }
}

/// The names a plot's `colorScale` can give and be drawn in: the straight ramp,
/// the ones that run along a power, a square root, a logarithm or a symmetric
/// logarithm, each of them diverging about a pivot, the one that steps in equal
/// widths (`quantize`, with `colorN`), and the one that steps at the data's own
/// quantiles (`quantile`, with `colorN`). Any other Mosaic scale type
/// (`threshold`, `cyclical`) is drawn as `linear`, and the parser names it.
pub const DRAWN_COLOUR_SCALES: [&str; 12] = [
    "linear",
    "pow",
    "sqrt",
    "log",
    "symlog",
    "diverging",
    "diverging-pow",
    "diverging-sqrt",
    "diverging-log",
    "diverging-symlog",
    "quantize",
    "quantile",
];

/// What a plot's `colorScale` value is, to the parser that warns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourScaleReading {
    /// A name in [`DRAWN_COLOUR_SCALES`].
    Drawn,
    /// `null` or a lifted `$param`: a recorded deferral, not a typo.
    Deferred,
    /// A scale type no renderer draws here, or a value that is no name. The
    /// plot draws the linear ramp and the parser names the value.
    Unknown,
}

/// The one judge of a plot's `colorScale` value, for the parser that warns.
/// Case-exact, as Mosaic's own names are.
#[must_use]
pub fn read_colour_scale(value: &SpecValue) -> ColourScaleReading {
    match value {
        SpecValue::Param(_) | SpecValue::Null => ColourScaleReading::Deferred,
        SpecValue::String(name) if DRAWN_COLOUR_SCALES.contains(&name.as_str()) => {
            ColourScaleReading::Drawn
        }
        _ => ColourScaleReading::Unknown,
    }
}

/// The name a plot's `colorScale` gives: the literal, or a `$param` that holds a
/// string *now*, as [`resolve_colour_scheme_name`] reads its own key. A plot with
/// no `colorScale`, and a param that holds a value other than a string, give no
/// name.
fn resolve_colour_scale_name<'a>(
    plot: &'a PlotNode,
    params: &'a IndexMap<String, ParamNode>,
) -> Option<&'a str> {
    match plot.attributes.get("colorScale") {
        Some(SpecValue::String(name)) => Some(name.as_str()),
        Some(SpecValue::Param(param)) => match params.get(&param.0) {
            Some(ParamNode::Value(SpecValue::String(name))) => Some(name.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a plot's `colorScale` draws about a pivot: the literal `diverging`,
/// or a `$param` that holds it *now*, as [`resolve_colour_scheme_name`] reads
/// its own key. A plot with no `colorScale`, a name no renderer draws, and a
/// param that holds some other value is not diverging and draws the linear ramp.
#[must_use]
pub fn resolve_colour_scale_diverging(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> bool {
    resolve_colour_scale_name(plot, params)
        .is_some_and(|name| name.starts_with("diverging") && DRAWN_COLOUR_SCALES.contains(&name))
}

/// Whether a plot's `colorScale` draws in steps: the literal `quantize`, or a
/// `$param` that holds it *now*. A plot with no `colorScale`, a name no renderer
/// draws, and a param that holds some other value does not step and draws the
/// ramp it drew before the key was read.
#[must_use]
pub fn resolve_colour_scale_quantize(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> bool {
    resolve_colour_scale_name(plot, params) == Some("quantize")
}

/// Whether a plot's `colorScale` runs along the logarithm: the literal `log`, or
/// a `$param` that holds it *now*.
#[must_use]
pub fn resolve_colour_scale_log(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> bool {
    resolve_colour_scale_name(plot, params) == Some("log")
}

/// Whether a plot's `colorScale` steps at the data's quantiles: the literal
/// `quantile`, or a `$param` that holds it *now*.
#[must_use]
pub fn resolve_colour_scale_quantile(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> bool {
    resolve_colour_scale_name(plot, params) == Some("quantile")
}

/// How many steps a `quantize` scale draws when the plot gives no count, which is
/// the count Mosaic's renderer draws when `colorN` is absent.
pub const DEFAULT_COLOUR_STEPS: usize = 5;

/// How many steps a `quantile` scale draws when the plot gives no count: the
/// nine of Mosaic's own unemployment map.
pub const DEFAULT_QUANTILE_STEPS: usize = 9;

/// The most steps a plot's `colorN` can ask for. A count past it is no count the
/// legend could draw a block for in the room a number legend has, and a file
/// cannot make the colour scale as long as it likes.
pub const MAX_COLOUR_STEPS: usize = 256;

/// What a plot's `colorN` value is, to the parser that warns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourStepsReading {
    /// A whole number from one to [`MAX_COLOUR_STEPS`]: the plot draws that many
    /// steps under `colorScale: quantize`.
    Steps(usize),
    /// `null` or a lifted `$param`: a recorded deferral, not a typo.
    Deferred,
    /// A value that is no count (zero, a negative, a fraction, a string, a list,
    /// a count past [`MAX_COLOUR_STEPS`]). The plot draws
    /// [`DEFAULT_COLOUR_STEPS`] and the parser names the value.
    Unknown,
}

/// The one judge of a plot's `colorN` value, for the parser that warns and the
/// resolver that draws. An integer, or a float that is a whole number, from one
/// to [`MAX_COLOUR_STEPS`].
#[must_use]
pub fn read_colour_steps(value: &SpecValue) -> ColourStepsReading {
    let most = MAX_COLOUR_STEPS as i64;
    match value {
        SpecValue::Param(_) | SpecValue::Null => ColourStepsReading::Deferred,
        SpecValue::Integer(n) if (1..=most).contains(n) => ColourStepsReading::Steps(*n as usize),
        SpecValue::Float(f)
            if f.is_finite() && f.fract() == 0.0 && (1.0..=most as f64).contains(f) =>
        {
            ColourStepsReading::Steps(*f as usize)
        }
        _ => ColourStepsReading::Unknown,
    }
}

/// The count of steps a plot's `colorN` gives, if it gives one: a count
/// [`read_colour_steps`] accepts, or a `$param` whose value param holds one
/// *now*. `None` is the plot asking for [`DEFAULT_COLOUR_STEPS`], which is what
/// a missing key, a value that is no count and a param that holds no count draw.
#[must_use]
pub fn resolve_colour_steps(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Option<usize> {
    let value = match plot.attributes.get("colorN")? {
        SpecValue::Param(param) => match params.get(&param.0) {
            Some(ParamNode::Value(value)) => value,
            _ => return None,
        },
        value => value,
    };
    match read_colour_steps(value) {
        ColourStepsReading::Steps(n) => Some(n),
        ColourStepsReading::Deferred | ColourStepsReading::Unknown => None,
    }
}

/// The pivot a plot's `colorPivot` gives, if it gives one: a number, or a
/// `$param` whose value param holds a number *now*. `None` is the plot asking
/// for the pivot to be chosen from its rows; whether a written value is a number
/// is [`colour_pivot`]'s to judge at parse time.
#[must_use]
pub fn resolve_colour_pivot(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> Option<f64> {
    match plot.attributes.get("colorPivot")? {
        SpecValue::Param(param) => match params.get(&param.0) {
            Some(ParamNode::Value(value)) => colour_pivot(value),
            _ => None,
        },
        value => colour_pivot(value),
    }
}

/// A `colorPivot` value read as a number: an integer or a finite float. The
/// parser asks this same function which written values are no pivot, so the
/// resolver and the warning cannot disagree about what a pivot is.
#[must_use]
pub fn colour_pivot(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

/// A `colorReverse` value read as the switch it sets: a literal `true` or
/// `false`. A string, a number, a list and `null` are no switch.
///
/// The parser asks this same function which written values to name, and the
/// resolver reads the key through it, so a value the parser accepts is a value
/// the plot draws and a value it names is one the plot draws as absent.
#[must_use]
pub fn colour_reverse_switch(value: &SpecValue) -> Option<bool> {
    match value {
        SpecValue::Bool(on) => Some(*on),
        _ => None,
    }
}

/// Whether a plot's `colorReverse` runs its colour ramp or its category list the
/// other way: the literal `true`, or a `$param` whose value param holds `true`
/// *now*, as [`resolve_colour_pivot`] reads its own key. A plot with no
/// `colorReverse`, a value that is no switch, and a param that holds something
/// else or that nobody declared draws as a file without the key draws.
#[must_use]
pub fn resolve_colour_reverse(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> bool {
    let switch = match plot.attributes.get("colorReverse") {
        Some(SpecValue::Param(param)) => match params.get(&param.0) {
            Some(ParamNode::Value(value)) => colour_reverse_switch(value),
            _ => None,
        },
        Some(value) => colour_reverse_switch(value),
        None => None,
    };
    switch.unwrap_or(false)
}

/// What a plot's `colorDomain` fixes: the two ends of a number ramp, or the
/// categories of a string column in the order the legend lists them.
#[derive(Debug, Clone, PartialEq)]
pub enum ColourDomain {
    /// Two numbers, low then high: a linear or diverging ramp's ends, and the ends a
    /// stepped scale is cut between.
    Ends(f64, f64),
    /// One or more categories, first to last.
    Categories(Vec<String>),
}

/// A `colorDomain` value read as the domain it fixes: a list of two finite
/// numbers with the low end first, or a non-empty list of strings.
///
/// A string, a list of any other shape, a pair of numbers with the high end
/// first or equal, and a list that mixes strings with numbers are no domain
/// here. Mosaic's `Fixed` is one of them: it fixes no ends of its own, and
/// [`super::resolve_fixed_domains`] reads it instead, as a request to hold the colour
/// scale's ends from the plot's first draw.
#[must_use]
pub fn colour_domain(value: &SpecValue) -> Option<ColourDomain> {
    let SpecValue::Array(items) = value else {
        return None;
    };
    let number = |item: &SpecValue| match item {
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    };
    if let [lo, hi] = items.as_slice() {
        if let (Some(lo), Some(hi)) = (number(lo), number(hi)) {
            return (lo < hi).then_some(ColourDomain::Ends(lo, hi));
        }
    }
    let categories: Option<Vec<String>> = items
        .iter()
        .map(|item| match item {
            SpecValue::String(name) => Some(name.clone()),
            _ => None,
        })
        .collect();
    categories
        .filter(|names| !names.is_empty())
        .map(ColourDomain::Categories)
}

/// A `colorRange` value read as the colours it lists, as written: a non-empty
/// list of strings. Whether each string is a colour is the renderer's to judge,
/// which has the parser for one.
#[must_use]
pub fn colour_range(value: &SpecValue) -> Option<Vec<&str>> {
    let SpecValue::Array(items) = value else {
        return None;
    };
    let names: Option<Vec<&str>> = items
        .iter()
        .map(|item| match item {
            SpecValue::String(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    names.filter(|names| !names.is_empty())
}

/// The domain a plot's `colorDomain` fixes, if it fixes one: a literal list, or a
/// `$param` whose value param holds a list *now*. `None` is a plot that draws the
/// domain its rows give, whether it wrote no key, wrote `Fixed`, or wrote a value
/// [`colour_domain`] reads as no domain.
#[must_use]
pub fn resolve_colour_domain(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Option<ColourDomain> {
    colour_domain(literal_attribute(plot, params, "colorDomain")?)
}

/// The warning a plot's `colorScheme` earns when the key is a `$param` whose
/// value param holds a name [`read_colour_scheme`] refuses: the warning the same
/// value written in the file raises at parse time, so a file that writes
/// `colorScheme: magma` and one that writes `colorScheme: $s` beside `s: magma`
/// are named alike, and the plot draws the default ramp under either.
///
/// The parser reads `$s` as a recorded deferral and says nothing, because it has
/// not yet seen the value the param will hold; the value is known where the
/// params are, when the plot is composed, and again after each write. A
/// selection, a param nobody declared, a param that holds a name this build
/// draws or `null`, and a key written as a literal (named at parse time) raise
/// nothing here.
///
/// The question is asked of [`read_colour_scheme`], the judge the parser asks,
/// and the warning is the parser's variant with the parser's value text.
#[must_use]
pub fn param_held_colour_warnings(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
) -> Vec<ParseWarning> {
    let Some(SpecValue::Param(param)) = plot.attributes.get("colorScheme") else {
        return Vec::new();
    };
    let Some(ParamNode::Value(held)) = params.get(&param.0) else {
        return Vec::new();
    };
    // A drawn name, `null` and a param that holds a param are each a reading
    // the parser stays silent on, so each is silent here.
    if read_colour_scheme(held) != ColourSchemeReading::Unknown {
        return Vec::new();
    }
    vec![ParseWarning::UnreadColourKey {
        attribute: "colorScheme".to_string(),
        value: written_value_text(held),
    }]
}

/// The colours a plot's `colorRange` lists, if it lists any: a literal list, or a
/// `$param` whose value param holds a list *now*, as [`resolve_colour_domain`]
/// reads its own key.
#[must_use]
pub fn resolve_colour_range<'a>(
    plot: &'a PlotNode,
    params: &'a IndexMap<String, ParamNode>,
) -> Option<Vec<&'a str>> {
    colour_range(literal_attribute(plot, params, "colorRange")?)
}

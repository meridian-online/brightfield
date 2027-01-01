//! Mark, axis and colour settings rows, parsers, format presets, and row-stepping rules.

use brightfield_engine::{ColumnMoments, ColumnProfile};
use brightfield_render::axis::{axis_kind, tick_count_applies, top_tick_text, AxisKind};
use brightfield_render::channel::Channel;
use brightfield_render::mark::{zero_baseline_channel_for, DOT_RADIUS};
use brightfield_render::past_ends::{grouped as grouped_count, EndCounts, PastEnds};
use brightfield_render::scale::{log_ends_refused, Scale, ScaleSet, SequentialScheme};
use brightfield_render::scene::{
    axis_ends_apply, axis_keys_apply, axis_reverse_applies, colour_categories_apply,
    colour_diverging_applies, colour_log_quantile_applies, colour_reverse_applies,
    colour_steps_applies,
};
use brightfield_spec::ast::{
    Component, Mark, ParamNode, PlotNode, Spec, SpecValue, ValueOrParamRef,
};
use brightfield_spec::edit::colour_legend_placement;
use brightfield_spec::layout::{
    colour_domain, literal_attribute, read_colour_scale, read_domains_in, read_plot_scales_in,
    read_ramp_settings, read_tick_format, resolve_axis_ends, resolve_axis_reverse,
    resolve_axis_titles, resolve_colour_pivot, resolve_colour_range, resolve_colour_reverse,
    resolve_colour_scale_diverging, resolve_colour_scale_log, resolve_colour_scale_quantile,
    resolve_colour_scale_quantize, resolve_colour_scheme_name, resolve_colour_steps,
    resolve_grid_lines, resolve_tick_counts, tick_count_target, AxisTitle, ColourDomain,
    ColourScaleReading, DomainReading, PlotAxis, ScaleReading, ScaleType, TickFormatReading,
    DEFAULT_COLOUR_STEPS, DEFAULT_QUANTILE_STEPS, DEFAULT_TICK_COUNT, MAX_COLOUR_STEPS,
    MAX_TICK_COUNT,
};
use brightfield_spec::number_format::NumberFormat;
use brightfield_spec::vocab::{mark_option_is_consumed_by, MarkKind};
use brightfield_workbench::channel::ShelfChannel;
use indexmap::IndexMap;

use super::{binding, Binding, ShelfChannels, AN_EXPRESSION};
use crate::shelf_edit::{
    axis_summary, column_name_of, holds_no_numbers, mark_cell_marks, marks_of, number_value,
    reads_selection, summary_word, NO_SUMMARY, SUMMARY_STEPS,
};

// ---------------------------------------------------------------------------
// The settings list: the rows of the mark, an axis or colour, read from the plot.
// ---------------------------------------------------------------------------

/// The word a row carries while its value is brightfield's own.
pub const AUTO: &str = "auto";

/// What a title row reads where the axis draws no title: the file suppresses
/// it, or the channel holds no column to name it from.
pub const NO_TITLE: &str = "none";

/// The name of the summary row, the first on an axis whose mark can draw one
/// figure a group.
pub const SUMMARY_ROW: &str = "summary";

/// The foot's sentence for the summary row.
const SUMMARY_SAYS: &str =
    "The figure drawn for each group: its average, total, smallest, largest or count. None draws the column's own values.";

/// Why the summary row does not step on a count of rows (`{ count: }`).
const SUMMARY_COUNTS_ROWS: &str =
    "This counts rows, so there is no column to summarise. Choose one from the columns first";

/// Why the summary row does not step over a count of a column of names or dates.
const SUMMARY_NO_NUMBERS: &str =
    "This column holds no numbers, so it can only be counted. Choose a column of numbers first";

/// The name of the title row.
pub const TITLE_ROW: &str = "title";

/// The name of the scale row.
pub const SCALE_ROW: &str = "scale";

/// The name of the format row.
pub const FORMAT_ROW: &str = "format";

/// The name of the range row.
pub const RANGE_ROW: &str = "range";

/// The foot's sentence for the range row.
const RANGE_SAYS: &str = "The two numbers the axis runs between, which auto leaves to the rows.";

/// Why the range row does not apply to an axis of names.
const RANGE_NAMES: &str = "An axis of names has no range to set";

/// Why the range row does not apply to an axis of dates, whose reader is not cut.
const RANGE_DATES: &str = "Custom ranges on date axes are not supported yet";

/// What the refusal of a range through zero on a log axis, or on a log colour
/// scale, begins with.
pub const LOG_CANNOT: &str = "A log scale cannot include zero or cross it";

/// **The two ends of a range**, low first and finite by construction, so the
/// equality the row model derives is total.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ends {
    /// The low end.
    pub lo: f64,
    /// The high end, above the low.
    pub hi: f64,
}

// `Ends::new` admits finite numbers alone, so no end is NaN and `==` is reflexive.
impl Eq for Ends {}

impl Ends {
    /// The ends `lo` and `hi`, where both are finite and the low is below the high.
    #[must_use]
    pub fn new(lo: f64, hi: f64) -> Option<Self> {
        (lo.is_finite() && hi.is_finite() && lo < hi).then_some(Self { lo, hi })
    }
}

/// A finite number a row writes: a pivot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Number(f64);

// `Number::new` admits finite numbers alone, so `==` is reflexive.
impl Eq for Number {}

impl Number {
    /// `n`, where it is finite.
    #[must_use]
    pub fn new(n: f64) -> Option<Self> {
        n.is_finite().then_some(Self(n))
    }

    /// The number.
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

/// What a step on colour's scale row writes: the scale, with the parameter it
/// carries named in the file, since Mosaic's own pivot is 0 and its steps are
/// rounded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColourScaleWrite {
    /// One ramp: `colorScale`, `colorPivot` and `colorN` come out.
    Linear,
    /// Diverging about `pivot`, or about the chart's own pivot where it is
    /// `None` because brightfield knows of no auto pivot.
    Diverging { pivot: Option<Number> },
    /// Stepped in `count` colours.
    Steps { count: usize },
    /// Cut into `count` colours at the rows' own quantiles.
    Quantile { count: usize },
    /// Along the logarithm: `colorPivot` and `colorN` come out.
    Log,
}

/// An end as the row writes it: no trailing zeros, and no exponent.
#[must_use]
pub fn end_text(n: f64) -> String {
    let fixed = format!("{n:.10}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The two ends as the row reads them: `0 \u{2013} 100`.
fn ends_text(ends: Ends) -> String {
    format!("{} \u{2013} {}", end_text(ends.lo), end_text(ends.hi))
}

/// **What a range field holds, read as an end**: a finite number, or the sentence
/// that says why the row refuses it.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn end_number(text: &str) -> Result<f64, String> {
    let typed = text.trim();
    typed
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| {
            let takes = "Enter two numbers for the range";
            if typed.is_empty() {
                return format!("{takes}.");
            }
            let quoted: String = typed.chars().take(QUOTED_AT_MOST).collect();
            let more = if typed.chars().count() > QUOTED_AT_MOST {
                "\u{2026}"
            } else {
                ""
            };
            format!("{takes}; \"{quoted}{more}\" is not a number.")
        })
}

/// The sentence for a low end a log axis or colour scale cannot draw.
pub(crate) fn log_refusal(lo: f64) -> String {
    format!("{LOG_CANNOT}, and {} is not above zero.", end_text(lo))
}

/// What only the range row knows: the ends the axis was drawn over, the ends the
/// file sets, whether the axis is a log scale, and how many rows lie past each
/// fixed end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeFacts {
    /// The plot attribute the row writes: `xDomain`.
    pub key: &'static str,
    /// The ends the axis was drawn over, where a scale has been drawn that has
    /// two numbers for them.
    pub drawn: Option<Ends>,
    /// The ends the file sets for the axis.
    pub set: Option<Ends>,
    /// Whether the axis, or colour, is on a log scale, which takes no ends
    /// through zero.
    pub log: bool,
    /// Whether colour is on a quantile scale, whose cuts are the rows' own and
    /// which takes no typed ends. `false` on an axis.
    pub quantile: bool,
    /// How many rows lie past each fixed end of the axis, matching the counts
    /// drawn at the axis's ends.
    pub past: EndCounts,
}

impl RangeFacts {
    /// Why the ends the file sets are not drawn: a log scale cannot reach zero,
    /// and a quantile colour scale is cut from its rows. The row says so, and
    /// the scale runs over its rows.
    #[must_use]
    pub fn flag(&self) -> Option<String> {
        let set = self.set?;
        if self.quantile {
            return Some(format!(
                "Quantiles are cut from the rows, so the range {} to {} is not used",
                end_text(set.lo),
                end_text(set.hi)
            ));
        }
        (self.log && log_ends_refused(set.lo)).then(|| {
            format!(
                "{LOG_CANNOT}, so the range {} to {} is not used",
                end_text(set.lo),
                end_text(set.hi)
            )
        })
    }

    /// The foot's opening sentence saying how many rows the picture does not
    /// show when the file's fixed ends leave rows out; `None` when no row falls
    /// past either end.
    #[must_use]
    pub fn past_note(&self) -> Option<String> {
        let (lo_n, hi_n) = (self.past.low, self.past.high);
        if lo_n == 0 && hi_n == 0 {
            return None;
        }
        let rows = |n: u64| if n == 1 { "row" } else { "rows" };
        let (lo_end, hi_end) = self
            .set
            .map(|ends| (end_text(ends.lo), end_text(ends.hi)))
            .unwrap_or_else(|| ("the low end".to_string(), "the high end".to_string()));
        Some(match (lo_n > 0, hi_n > 0) {
            (true, false) => format!(
                "{} {} below {lo_end}, not shown.",
                grouped_count(lo_n),
                rows(lo_n),
            ),
            (false, true) => format!(
                "{} {} above {hi_end}, not shown.",
                grouped_count(hi_n),
                rows(hi_n),
            ),
            (true, true) => format!(
                "{} rows not shown ({} below {lo_end}, {} above {hi_end}).",
                grouped_count(self.past.total()),
                grouped_count(lo_n),
                grouped_count(hi_n),
            ),
            (false, false) => unreachable!(),
        })
    }
}

/// The two numbers an axis was drawn over, for a scale that has them, as its
/// file writes them: in percent on a percent axis.
fn drawn_ends(scale: &Scale) -> Option<Ends> {
    let (lo, hi) = scale.number_domain()?;
    let shown = if scale.tuning().is_some_and(|tuning| tuning.percent) {
        100.0
    } else {
        1.0
    };
    Ends::new(as_shown(lo, shown), as_shown(hi, shown))
}

/// How many times the data's numbers a file's `colorDomain` and `colorPivot`
/// are: a hundred on a colour scale in percent.
pub(crate) fn colour_shown(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> f64 {
    read_ramp_settings(plot, params, "color").shown()
}

/// The data's `value` as its file writes it, `shown` times as large, without
/// the last digits a product in floating point adds.
pub(crate) fn as_shown(value: f64, shown: f64) -> f64 {
    if shown == 1.0 {
        return value;
    }
    format!("{:.13e}", value * shown)
        .parse()
        .unwrap_or(value * shown)
}

/// The name of the ticks row, which is found by typing it.
pub const TICKS_ROW: &str = "ticks";

/// The name of the grid row, which is found by typing it.
pub const GRID_ROW: &str = "grid";

/// The name of the zero row, which is found by typing it.
pub const ZERO_ROW: &str = "zero";

/// The name of the reverse row, which is found by typing it on an axis and is a
/// head row on colour.
pub const REVERSE_ROW: &str = "reverse";
/// The name of colour's legend row, a head row.
pub const LEGEND_ROW: &str = "legend";
/// Where the legend row steps the legend, in the order `l` steps them.
pub const LEGEND_STEPS: [&str; 3] = ["right", "below", "none"];
const LEGEND_SAYS: &str = "Where the chart's colour legend is drawn: at its right, \
    below it, or not at all. Auto is right.";

/// The name of colour's scheme row.
pub const SCHEME_ROW: &str = "scheme";

/// The name of colour's pivot row, found by typing it.
pub const PIVOT_ROW: &str = "pivot";

/// The name of colour's steps row, found by typing it.
pub const STEPS_ROW: &str = "steps";

/// The name of colour's domain row, found by typing it.
pub const DOMAIN_ROW: &str = "domain";

/// The domain row's word for `colorDomain: Fixed`.
pub const FIXED_DOMAIN: &str = "fixed";

/// The foot's sentence for colour's domain row.
const DOMAIN_SAYS: &str = "The two values the colours run between. Auto fits \
    the rows drawn, so a sweep elsewhere re-fits them; fixed holds the first draw's.";

/// Why the domain row does not apply to a colour of names.
const DOMAIN_NAMES: &str = "Colour by names has no ends to set";

/// The foot's sentence for colour's domain row on a quantile scale, which takes
/// no typed ends.
const DOMAIN_QUANTILE_SAYS: &str = "Which rows the quantiles are cut from. Auto cuts \
    the rows drawn, so a sweep elsewhere re-cuts them; fixed holds the first draw's.";

/// The values colour's scale row steps through, in the order `l` steps them.
/// `steps` is Mosaic's `quantize`. [`ColourScaleFacts::offered`] keeps the
/// scales this chart's marks draw (`colour_scales_are_offered_only_where_a_mark_draws_them`).
pub const COLOUR_SCALE_STEPS: [&str; 5] = ["linear", "diverging", "steps", "quantile", "log"];

/// The subset of [`COLOUR_SCALE_STEPS`] a chart's marks draw, in order.
fn offered_colour_scales(
    diverging: bool,
    steps: bool,
    log_quantile: bool,
) -> &'static [&'static str] {
    match (diverging, steps, log_quantile) {
        (true, true, true) => &COLOUR_SCALE_STEPS,
        (true, true, false) => &["linear", "diverging", "steps"],
        (true, false, true) => &["linear", "diverging", "quantile", "log"],
        (true, false, false) => &["linear", "diverging"],
        (false, true, true) => &["linear", "steps", "quantile", "log"],
        (false, true, false) => &["linear", "steps"],
        (false, false, true) => &["linear", "quantile", "log"],
        (false, false, false) => &["linear"],
    }
}

/// What the scheme row reads on a diverging scale that names no scheme: the
/// pair brightfield draws, which a file holds as its three colours.
pub const OWN_PAIR: &str = "blue-red";

/// What the scheme row reads where the file writes colours of the analyst's own
/// as `colorRange`: the chart draws those in place of any scheme.
pub const CUSTOM_RANGE: &str = "custom";

/// The colours of an analyst's own `colorRange` on `plot`: two or more that the
/// renderer reads as colours, and not brightfield's diverging pair. The renderer
/// draws such a range in place of any scheme, on every scale. `None` where the
/// plot writes no range, writes the pair, or writes one the renderer does not
/// draw.
#[must_use]
pub fn own_colour_range(spec: &Spec, plot: &PlotNode) -> Option<Vec<[f32; 4]>> {
    drawn_colour_range(spec, plot)
        .filter(|colours| !brightfield_render::scale::is_own_diverging_range(colours))
}

/// The colours of any `colorRange` on `plot` the renderer draws: two or more
/// that it reads as colours, brightfield's pair included. A stepped scale over
/// them draws one step per colour and leaves `colorN` unread.
pub(crate) fn drawn_colour_range(spec: &Spec, plot: &PlotNode) -> Option<Vec<[f32; 4]>> {
    let colours = resolve_colour_range(plot, &spec.params)?
        .into_iter()
        .map(|name| brightfield_render::mark::parse_colour_literal(name).map(|c| c.components))
        .collect::<Option<Vec<[f32; 4]>>>()?;
    (colours.len() >= 2).then_some(colours)
}

/// The schemes colour's scheme row offers on a diverging scale: brightfield's pair,
/// which is its auto, and Mosaic's `rdbu`.
#[must_use]
pub fn diverging_strip() -> [&'static str; 2] {
    [OWN_PAIR, "rdbu"]
}

/// A pivot as the scale row displays it: four significant figures, no fewer
/// than the whole part, no trailing zeros. Two pivots that display the same are
/// the same to the row.
#[must_use]
pub fn pivot_text(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return "0".to_string();
    }
    let places = (3.0 - n.abs().log10().floor()).clamp(0.0, 10.0);
    let fixed = format!("{n:.*}", places as usize);
    let trimmed = if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.')
    } else {
        fixed.as_str()
    };
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The foot's sentence for colour's scale row.
const COLOUR_SCALE_SAYS: &str = "How values map onto colours: along one ramp, \
    diverging either side of a pivot, or cut into steps. Auto is linear.";

/// The foot's sentence for colour's scale row on a quantile scale.
const SCALE_QUANTILE_SAYS: &str =
    "Each colour holds about as many rows as the next, however the values bunch. Auto is linear.";

/// The foot's sentence for colour's scale row on a log scale.
const SCALE_LOG_SAYS: &str =
    "One ramp along the values' logarithm. Zero and below take its low end. Auto is linear.";

/// The foot's sentence for colour's pivot row.
const PIVOT_SAYS: &str = "The value at the middle of a diverging scale. Auto is \
    0 where the column crosses it, else the column's median.";

/// The foot's sentence for colour's steps row.
const STEPS_SAYS: &str = "How many colours a stepped scale cuts the values into. Auto is 5.";

/// The foot's sentence for colour's steps row on a quantile scale.
const QUANTILES_SAYS: &str =
    "How many colours a quantile scale cuts the rows into, about as many rows in each. Auto is 9.";

/// Why the pivot row does not apply to a scale that is not diverging.
const PIVOT_OFF: &str = "Pivot applies only to a diverging scale";

/// Why the steps row does not apply to a scale that is not stepped.
const STEPS_OFF: &str = "Steps applies only to a stepped scale";

/// Why the scale row does not apply to a colour that paints names.
const SCALE_NAMES: &str = "Colour by names has no scale to choose";

/// The name of the mark's size row.
pub const SIZE_ROW: &str = "size";

/// The name of the mark's opacity row.
pub const OPACITY_ROW: &str = "opacity";

/// The largest dot radius the size row takes, in pixels.
pub const MAX_DOT_SIZE: f64 = 100.0;

/// The foot's sentence for the mark's size row.
const SIZE_SAYS: &str = "The radius of each dot in pixels, which auto draws at 4.";

/// The foot's sentence for the mark's opacity row.
const OPACITY_SAYS: &str =
    "How solid the mark is drawn, from 0, which is clear, to 1, which is solid. Auto is 1.";

/// Why the size row does not apply to a mark that is not a dot.
const SIZE_DOTS: &str = "Size applies only to dots";

/// Why the size row leaves a size the file writes that is not one number, such
/// as a column or a `$param`.
const SIZE_THE_FILES: &str =
    "The chart's file sets this size, and the chart shelf leaves it as written";

/// Why the size row leaves a size the file binds to one column, which the shelf's
/// size cell names and changes.
const SIZE_A_COLUMN: &str = "A column sets this size, on the chart shelf's size cell";

/// Why the opacity row leaves an opacity the file writes that is not one number,
/// such as a column or a `$param`.
const OPACITY_THE_FILES: &str =
    "The chart's file sets this opacity, and the chart shelf leaves it as written";

/// A typed number `takes` admits, or the sentence that says why the row refuses
/// it: `asks`, with what was typed quoted back.
fn number_within(text: &str, asks: &str, takes: impl Fn(f64) -> bool) -> Result<Number, String> {
    let typed = text.trim();
    typed
        .parse::<f64>()
        .ok()
        .filter(|n| takes(*n))
        .and_then(Number::new)
        .ok_or_else(|| {
            if typed.is_empty() {
                format!("{asks}.")
            } else {
                format!("{asks}; \"{}\" is not one.", quoted_back(typed))
            }
        })
}

/// **What the size field holds, read as a dot's radius**: a number above 0 and
/// up to [`MAX_DOT_SIZE`].
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn size_number(text: &str) -> Result<Number, String> {
    let asks = format!(
        "Enter a number above 0 and up to {}",
        end_text(MAX_DOT_SIZE)
    );
    number_within(text, &asks, |n| n > 0.0 && n <= MAX_DOT_SIZE)
}

/// **What the opacity field holds, read as an opacity**: a number from 0 to 1.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn opacity_number(text: &str) -> Result<Number, String> {
    number_within(text, "Enter a number from 0 to 1", |n| {
        (0.0..=1.0).contains(&n)
    })
}

/// What a switch row reads while the key is on.
pub const ON: &str = "on";

/// What a switch row reads while the key is off.
pub const OFF: &str = "off";

/// The foot's sentence for the ticks row.
const TICKS_SAYS: &str = "About how many ticks the axis draws, which auto leaves to its own step.";

/// The foot's sentence for the grid row.
const GRID_SAYS: &str = "Whether a line crosses the plot at each tick, which auto draws.";

/// The foot's sentence for the zero row.
const ZERO_SAYS: &str = "Whether the axis reaches zero, which auto leaves to the data.";

/// The foot's sentence for the reverse row.
const REVERSE_SAYS: &str = "Whether the axis runs from high to low, which auto runs low to high.";

/// The foot's sentence for colour's scheme row.
const SCHEME_SAYS: &str = "The ramp a number's colour runs along, which auto draws as viridis.";

/// The foot's sentence for colour's scheme row over colours of the analyst's own.
const SCHEME_CUSTOM_SAYS: &str =
    "The colours the file writes for the ramp, drawn in place of a scheme. Choosing a scheme replaces them.";

/// The foot's sentence for colour's scheme row on a diverging scale.
const SCHEME_DIVERGING_SAYS: &str =
    "The colours a diverging scale runs through, which auto draws as Brightfield's blue and red.";

/// The foot's sentence for colour's reverse row.
const COLOUR_REVERSE_SAYS: &str =
    "Whether colour runs the other way, a ramp from its far end and names from the last, which auto does not.";

/// Why the scheme row does not apply to a colour that paints names.
const SCHEME_NAMES: &str =
    "A column of names gets one colour for each name, so there is no scheme to choose";

/// Why the scheme row takes no scheme on a colour that paints names in colours
/// the file writes as `colorRange`, on marks that draw them, one to a name.
const SCHEME_NAMES_THE_FILES: &str =
    "The chart's file sets the colours of these names, and the chart shelf leaves them as written";

/// Why the legend row does not apply to a plot with nothing on colour.
const LEGEND_UNBOUND: &str = "Nothing is on colour, so there is no legend to place";

/// Why the scale row does not apply to a plot with nothing on colour.
const SCALE_UNBOUND: &str = "Nothing is on colour, so there is no scale to set";

/// Why the domain row does not apply to a plot with nothing on colour.
const DOMAIN_UNBOUND: &str = "Nothing is on colour, so there are no ends to set";

/// Why the scale row leaves a scale the file writes that the shelf does not
/// offer, such as a `$param`, or `log` and `quantile` on a chart whose marks do
/// not draw them. A word the chart does not draw, those two there or `symlog`
/// anywhere, is left as written too, and the row warns by its
/// [`SettingRow::drawn_instead`].
const SCALE_THE_FILES: &str =
    "The chart's file sets this scale, and the chart shelf leaves it as written";

/// Why the domain row leaves a domain the file writes that the shelf does not
/// offer, such as a `$param`.
const DOMAIN_THE_FILES: &str =
    "The chart's file sets this domain, and the chart shelf leaves it as written";

/// The reasons of a row the shelf leaves as the file writes it: such a row is
/// muted, and warns where the chart cannot draw the file's word
/// ([`SettingRow::warns`]), as
/// `a_scale_or_domain_the_shelf_does_not_offer_reads_as_the_files` holds.
const LEFT_AS_WRITTEN: [&str; 8] = [
    SCHEME_NAMES_THE_FILES,
    SUMMARY_COUNTS_ROWS,
    SUMMARY_NO_NUMBERS,
    SCALE_THE_FILES,
    DOMAIN_THE_FILES,
    SIZE_THE_FILES,
    SIZE_A_COLUMN,
    OPACITY_THE_FILES,
];

/// A colour key's value the file writes as a word the shelf neither offers nor
/// writes: a `colorScale` outside the words `offered` lists, or a
/// `colorDomain` word other than `Fixed`, a `$param` included. The rows read it
/// as the file's and write nothing over it.
fn files_own_word(value: Option<&SpecValue>, offered: &[&str]) -> Option<String> {
    match value {
        Some(SpecValue::String(word)) if !offered.contains(&word.as_str()) => Some(word.clone()),
        Some(SpecValue::Param(param)) => Some(format!("${}", param.0)),
        _ => None,
    }
}

/// Why the pivot row does not apply to a plot with nothing on colour.
const PIVOT_UNBOUND: &str = "Nothing is on colour, so there is no pivot to set";

/// Why the steps row does not apply to a stepped scale over colours the file
/// writes, which give one step each.
const STEPS_OWN_COLOURS: &str = "The chart file's own colours set the number of steps";

/// Why the steps row does not apply to a plot with nothing on colour.
const STEPS_UNBOUND: &str = "Nothing is on colour, so there are no steps to set";

/// Why colour's reverse row does not apply to a chart that draws no dot.
const COLOUR_REVERSE_DOTS: &str =
    "Only a dot plot's colours can be reversed, and this chart draws none";

/// The schemes colour's scheme row offers and steps through, in the order
/// `SequentialScheme::ALL` visits them, less the diverging one, which is a
/// pivot's colour and not a ramp to choose
/// (`the_strip_is_the_renderers_schemes_but_the_diverging_one`).
#[must_use]
pub fn scheme_strip() -> Vec<SequentialScheme> {
    SequentialScheme::ALL
        .into_iter()
        .filter(|scheme| *scheme != SequentialScheme::Rdbu)
        .collect()
}

/// **What the pivot field holds, read as a pivot**: a finite number, or the
/// sentence that says why the row refuses it.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn pivot_number(text: &str) -> Result<Number, String> {
    let typed = text.trim();
    typed
        .parse::<f64>()
        .ok()
        .and_then(Number::new)
        .ok_or_else(|| {
            if typed.is_empty() {
                "Enter a number for the pivot.".to_string()
            } else {
                format!(
                    "Enter a number for the pivot; \"{}\" is not a number.",
                    quoted_back(typed)
                )
            }
        })
}

/// **What the steps field holds, read as a count of steps**: a whole number from
/// 2 to [`MAX_COLOUR_STEPS`], or the sentence that says why the row refuses it.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn steps_count(text: &str) -> Result<usize, String> {
    let typed = text.trim();
    let takes = format!("Enter a whole number from 2 to {MAX_COLOUR_STEPS} for steps");
    let n: usize = typed.parse().map_err(|_| {
        if typed.is_empty() {
            format!("{takes}.")
        } else {
            format!("{takes}; \"{}\" is not a whole number.", quoted_back(typed))
        }
    })?;
    if (2..=MAX_COLOUR_STEPS).contains(&n) {
        Ok(n)
    } else {
        Err(format!("{takes}; {n} is outside that range."))
    }
}

/// What a refused entry is quoted back as: whole, or cut to
/// [`QUOTED_AT_MOST`] characters with an ellipsis.
fn quoted_back(typed: &str) -> String {
    if typed.chars().count() > QUOTED_AT_MOST {
        let cut: String = typed.chars().take(QUOTED_AT_MOST).collect();
        format!("{cut}\u{2026}")
    } else {
        typed.to_string()
    }
}

/// What the scale row reads after its word, fullest first: the pivot of a
/// diverging scale, `about 3.47`, or the count of a stepped or quantile one, `\u{b7} 5`. A
/// pivot gives way to the bare number where the row is too narrow for both the
/// word and the chips. The domain row's auto value also takes the ends the
/// colours were drawn over, `\u{b7} 0 \u{2013} 10`, muted.
pub(super) fn scale_parameter(row: &SettingRow) -> Option<Vec<String>> {
    if row.reason.is_some() {
        return None;
    }
    if row.name == DOMAIN_ROW {
        // An auto domain shows the ends the colours were drawn over.
        let drawn = row.range.as_ref()?.drawn?;
        return (row.value == AUTO).then(|| vec![format!("\u{b7} {}", ends_text(drawn))]);
    }
    if row.name == FORMAT_ROW {
        // An auto format shows the specifier the rule chose, and a default one
        // offers it.
        let rule = row.format.as_ref()?.rule.as_ref()?;
        return matches!(row.value.as_str(), AUTO | DEFAULT_FORMAT)
            .then(|| vec![format!("\u{b7} {rule}")]);
    }
    if row.name != SCALE_ROW {
        return None;
    }
    let facts = row.colour.as_ref()?;
    match row.value.as_str() {
        "diverging" => facts.pivot.map(|p| {
            let n = pivot_text(p);
            vec![format!("about {n}"), n]
        }),
        "steps" | "quantile" => facts.count.map(|n| vec![format!("\u{b7} {n}")]),
        _ => None,
    }
}

/// The foot's sentence for the title row: what it does, and the rule for its
/// default.
const TITLE_SAYS: &str = "The words along the axis, which auto takes from the column's name.";

/// What the title row's field says when `Enter` finds no text typed in it.
pub const TITLE_NEEDS_TEXT: &str = "Enter some text for the title.";

/// The longest stretch of a refused count the sentence quotes back.
const QUOTED_AT_MOST: usize = 16;

/// **What the ticks row's field holds, read as a count**: a whole number the
/// spec's own reader takes as a target
/// ([`brightfield_spec::layout::tick_count_target`]), or the sentence that says
/// why the row refuses it.
///
/// The judge is the reader's, not a range typed here, so a count the field keeps
/// is a count the plot draws at: `0`, `2.5`, `abc` and a count past
/// [`MAX_TICK_COUNT`] are refused for the one reason, that the axis cannot aim its
/// ticks at them, and `the_field_and_the_reader_agree_over_what_is_a_count` asks
/// both sides about each count from zero past the ceiling.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn ticks_count(text: &str) -> Result<usize, String> {
    let typed = text.trim();
    let count = typed.parse::<usize>().ok().filter(|n| {
        i64::try_from(*n).is_ok_and(|n| tick_count_target(&SpecValue::Integer(n)).is_some())
    });
    count.ok_or_else(|| {
        let takes = format!("Enter a whole number from 1 to {MAX_TICK_COUNT}");
        if typed.is_empty() {
            return format!("{takes}.");
        }
        let quoted: String = typed.chars().take(QUOTED_AT_MOST).collect();
        let more = if typed.chars().count() > QUOTED_AT_MOST {
            "\u{2026}"
        } else {
            ""
        };
        format!("{takes}; \"{quoted}{more}\" is not one.")
    })
}

/// The foot's sentence for the scale row.
const SCALE_SAYS: &str = "How values are spaced along the axis, which auto draws linear.";

/// The foot's sentence for the scale row on a zero-baseline value axis
/// (`barX`/`barY`, `areaX`/`areaY`, `rectX`/`rectY`), which leaves `log` and
/// `symlog` off the builder's picker.
const SCALE_SAYS_ZERO_BASELINE: &str = "Linear only on a value axis that baselines at zero.";

/// The foot's sentence for the scale row of an axis of names, which the chart
/// draws as a band scale.
const SCALE_SAYS_BAND: &str =
    "How values are spaced along the axis, which auto draws band for names.";

/// The foot's sentence for the scale row of a banded axis of days (such as a
/// bar or cell over a `DATE` column).
const SCALE_SAYS_BAND_DAYS: &str =
    "How values are spaced along the axis, which auto draws band for days.";

/// The foot's sentence for the scale row of an axis of dates, which the chart
/// draws as a time scale.
const SCALE_SAYS_TIME: &str =
    "How values are spaced along the axis, which auto draws time for dates.";

/// What the scale row reads on an axis of names, which the chart draws as a
/// band scale.
pub const BAND_SCALE: &str = "band";

/// What the scale row reads on an axis of dates, which the chart draws as a time
/// scale.
pub const TIME_SCALE: &str = "time";

/// The foot's sentence for the format row.
const FORMAT_SAYS: &str =
    "How a tick's number or date is written, which auto takes from the column's type and default leaves to the axis's own tick text.";

/// What the format row reads while its specifier is no preset's: the one the
/// field holds, or a file's.
pub const CUSTOM_FORMAT: &str = "custom";

/// What the format row reads while the file holds no specifier, so the axis
/// prints its own tick text.
pub const DEFAULT_FORMAT: &str = "default";

/// The presets the format row steps through, in the order `l` steps them, and
/// the specifier each writes. `default` takes the key out and writes no specifier.
/// `auto` has no fixed one in this table either, because its specifier is the rule's for the
/// row's own column ([`FormatFacts::rule`]), so [`SettingRow::step_to`] resolves
/// it per row. Custom is last and has no specifier of its own: it is the field's.
///
/// Number writes `,f` and currency `$,f`, because with no type d3-format takes
/// one significant digit from the step and a population axis would print
/// `1e+4`; short is `~s` and percent `%`.
pub const FORMAT_PRESETS: [(&str, Option<&str>); 7] = [
    (DEFAULT_FORMAT, None),
    (AUTO, None),
    ("number", Some(",f")),
    ("short", Some("~s")),
    ("percent", Some("%")),
    ("currency", Some("$,f")),
    (CUSTOM_FORMAT, None),
];

/// The preset a specifier written to the file reads as: its name where a preset
/// writes exactly it, and custom where none does.
#[must_use]
pub fn format_preset(specifier: &str) -> &'static str {
    FORMAT_PRESETS
        .iter()
        .find(|(_, writes)| *writes == Some(specifier))
        .map_or(CUSTOM_FORMAT, |(name, _)| *name)
}

/// The presets a row with `rule` steps through, in order. `auto` is there only
/// where the rule gives a specifier, and a preset that writes the rule's own
/// specifier is left out, since stepping onto it is the same step as `auto`.
pub(super) fn reachable_presets(rule: Option<&str>) -> Vec<(&'static str, Option<&'static str>)> {
    FORMAT_PRESETS
        .iter()
        .copied()
        .filter(|(name, writes)| {
            if *name == AUTO {
                rule.is_some()
            } else {
                writes.is_none() || *writes != rule
            }
        })
        .collect()
}

/// The names of the presets, as the foot lists them: `default, auto, number, ...`.
pub(super) fn format_preset_names(rule: Option<&str>) -> String {
    reachable_presets(rule)
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The letters a specifier's type may be, spaced as a sentence names them.
fn type_letters() -> String {
    NumberFormat::TYPE_LETTERS
        .chars()
        .map(String::from)
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the format row's field says under the row while it is open.
pub(super) const FORMAT_FIELD_SAYS: &str =
    "Type your own number format, such as $,.2f or ~s. Press Enter to keep it.";

/// **What the format row's field holds, read as a specifier**: the text as d3-format
/// reads it, or the sentence that says why the row refuses it.
///
/// The judge is the spec's own, so a specifier the field keeps is one the axis
/// draws: [`NumberFormat::parse`] says whether the text is a specifier, and
/// [`NumberFormat::names_its_type`] whether its type is a letter d3-format names,
/// which the reader does not ask because it draws an unknown letter as `.12~g`.
/// `the_field_refuses_what_the_reader_takes_exactly_at_a_type_no_format_names`
/// asks both about each letter.
///
/// # Errors
///
/// The sentence the row prints under itself.
pub fn format_specifier(text: &str) -> Result<String, String> {
    let letters = type_letters();
    let takes = format!("Use a number format like ,.0f or .1% (ending in one of {letters})");
    if text.is_empty() {
        return Err(format!("{takes}."));
    }
    let quoted: String = text.chars().take(QUOTED_AT_MOST).collect();
    let more = if text.chars().count() > QUOTED_AT_MOST {
        "\u{2026}"
    } else {
        ""
    };
    match NumberFormat::parse(text) {
        None => Err(format!(
            "{takes}; \"{quoted}{more}\" is not a number format."
        )),
        Some(format) if !format.names_its_type() => Err(format!(
            "{takes}; \"{quoted}{more}\" ends in a letter no number format uses."
        )),
        Some(_) => Ok(text.to_string()),
    }
}

/// The plot attribute each axis's tick format is written under, which
/// [`brightfield_spec::layout::resolve_tick_formats`] reads. The row reads the
/// same key through the same judge, and
/// `a_format_row_agrees_with_the_reader_over_what_is_a_format` holds the two
/// together.
const TICK_FORMAT_KEYS: [(ShelfChannel, &str); 2] = [
    (ShelfChannel::X, "xTickFormat"),
    (ShelfChannel::Y, "yTickFormat"),
];

/// How a settings row takes a value, which the cards that set one read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    /// One of a short list, stepped through by `h` and `l`: scale, format.
    Enumerated,
    /// Text typed into the row, in a field `Enter` opens: title, ticks, and the
    /// mark's size and opacity. The format is enumerated and opens the same field behind its presets.
    Typed,
}

/// What a settings row is set to by a step or a `⌫`, in the terms the row reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingValue {
    /// A scale's wire name: `log`.
    Word(String),
    /// A switch: grid, zero or reverse.
    Switch(bool),
    /// A count of ticks.
    Count(usize),
    /// Text typed into a row: the title's words.
    Text(String),
    /// The two ends of a range, low first.
    Ends(Ends),
    /// Colour's scale, with the pivot or count it carries.
    ColourScale(ColourScaleWrite),
    /// A number typed into a row: a pivot, a size or an opacity.
    Number(Number),
    /// Back to brightfield's own: the key comes out of the file. Colour's scheme
    /// row is the exception, since brightfield's default there is not Mosaic's:
    /// the window answers it by naming viridis, and with no edit where the plot
    /// names no scheme
    /// (`backspace_names_viridis_only_where_a_scheme_is_named_and_takes_reverse_out`).
    Auto,
}

/// One write a settings row asked for: which row of which axis, and to what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowEdit {
    /// The axis the row belongs to.
    pub channel: ShelfChannel,
    /// The row's name: `scale`.
    pub row: &'static str,
    /// What the row is set to.
    pub value: SettingValue,
}

/// The scale names a scale row steps through, in the order `l` steps them.
pub const SCALE_STEPS: [&str; 3] = ["linear", "log", "symlog"];

/// The scales a file can name that the strip leaves out.
const POWER_SCALES: [&str; 2] = ["pow", "sqrt"];

/// The plot attribute `row` of `axis` is written under, as Mosaic spells it, for
/// the rows a step, a typed value or a `⌫` writes: title, scale, format, ticks,
/// grid, zero and reverse of an axis, and scheme and reverse of colour. The
/// mark's size and opacity are options of the mark and not of the plot.
#[must_use]
pub fn row_key(axis: ShelfChannel, row: &str) -> Option<&'static str> {
    let x = match axis {
        ShelfChannel::X => true,
        ShelfChannel::Y => false,
        ShelfChannel::Colour => {
            return match row {
                SCHEME_ROW => Some("colorScheme"),
                REVERSE_ROW => Some("colorReverse"),
                PIVOT_ROW => Some("colorPivot"),
                STEPS_ROW => Some("colorN"),
                DOMAIN_ROW => Some("colorDomain"),
                _ => None,
            }
        }
        ShelfChannel::Label | ShelfChannel::Size => return None,
        ShelfChannel::Mark => {
            return match row {
                SIZE_ROW => Some("r"),
                OPACITY_ROW => Some("opacity"),
                _ => None,
            }
        }
    };
    Some(match (row, x) {
        (TITLE_ROW, true) => "xLabel",
        (TITLE_ROW, false) => "yLabel",
        (FORMAT_ROW, true) => "xTickFormat",
        (FORMAT_ROW, false) => "yTickFormat",
        (SCALE_ROW, true) => "xScale",
        (SCALE_ROW, false) => "yScale",
        (RANGE_ROW, true) => "xDomain",
        (RANGE_ROW, false) => "yDomain",
        (TICKS_ROW, true) => "xTicks",
        (TICKS_ROW, false) => "yTicks",
        (GRID_ROW, true) => "xGrid",
        (GRID_ROW, false) => "yGrid",
        (ZERO_ROW, true) => "xZero",
        (ZERO_ROW, false) => "yZero",
        (REVERSE_ROW, true) => "xReverse",
        (REVERSE_ROW, false) => "yReverse",
        _ => return None,
    })
}

/// brightfield's own value for `row`, as the file holds it: the value
/// a row reads *auto* at. `None` for a row with no attribute of the kind a step
/// or a `⌫` writes.
#[must_use]
pub fn row_default(row: &str) -> Option<SpecValue> {
    Some(match row {
        SCALE_ROW => SpecValue::String("linear".to_string()),
        // Mosaic's own, no format: the axis draws its own tick text.
        FORMAT_ROW | RANGE_ROW | DOMAIN_ROW => SpecValue::Null,
        // No value of the scheme is the one a file leaves out: brightfield's
        // default is not Mosaic's, so a saved file names viridis, and a default
        // no value equals is what makes every scheme written by name.
        SCHEME_ROW => SpecValue::Null,
        // A pivot is always written by name, as the scheme is.
        PIVOT_ROW => SpecValue::Null,
        STEPS_ROW => SpecValue::Integer(5),
        TICKS_ROW => SpecValue::Integer(i64::try_from(DEFAULT_TICK_COUNT).unwrap_or(5)),
        SIZE_ROW => number_value(DOT_RADIUS),
        OPACITY_ROW => number_value(1.0),
        GRID_ROW => SpecValue::Bool(true),
        ZERO_ROW | REVERSE_ROW => SpecValue::Bool(false),
        _ => return None,
    })
}

/// What a step of `h` or `l` does to a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowStep {
    /// Write this value.
    Set(SettingValue),
    /// Open the row's field on the specifier it reads: the step landed on the
    /// format's custom, which has no value of its own to write.
    Field,
}

impl SettingRow {
    /// Whether the row carries the warning mark, and its channel's cell with it:
    /// the file sets a value brightfield cannot draw, or sets one that does not
    /// apply to the axis as it is drawn, such as `yZero: true` on a log axis.
    /// Putting the value or the scale back takes the mark away.
    ///
    /// A row muted only because the shelf leaves the file's own word as written
    /// (a `$param`) does not warn: the chart draws what the
    /// file asks, and the shelf just does not offer that word. One whose word the
    /// chart cannot draw (`colorScale: threshold`, or `log` on a hexbin) warns by its
    /// `drawn_instead`.
    #[must_use]
    pub fn warns(&self) -> bool {
        self.drawn_instead.is_some()
            || (self.set
                && self
                    .reason
                    .as_deref()
                    .is_some_and(|reason| !LEFT_AS_WRITTEN.contains(&reason)))
    }

    /// Whether `h` and `l` step this row's value: a scale, a format or a switch
    /// that applies to the axis. The ticks and the title take typed text, which
    /// `Enter` opens a field for ([`RowField`](super::RowField)), and so does the format, behind its
    /// presets. A scale row that reads band or
    /// time does not step: the chart draws those two for names and dates, and
    /// the three it steps through are for numbers.
    #[must_use]
    pub fn steps(&self) -> bool {
        self.reason.is_none()
            && match self.name {
                SCALE_ROW if self.colour.is_some() => self.colour.as_ref().is_some_and(|f| {
                    let offered = f.offered();
                    offered.len() > 1 && offered.contains(&self.value.as_str())
                }),
                SCALE_ROW if self.linear_only_scale => {
                    (SCALE_STEPS.contains(&self.value.as_str()) && self.value != SCALE_STEPS[0])
                        || self.steps_only_to_linear()
                }
                SCALE_ROW => {
                    SCALE_STEPS.contains(&self.value.as_str()) || self.steps_only_to_linear()
                }
                SUMMARY_ROW | FORMAT_ROW | GRID_ROW | ZERO_ROW | REVERSE_ROW | SCHEME_ROW
                | LEGEND_ROW => true,
                DOMAIN_ROW => matches!(self.value.as_str(), AUTO | FIXED_DOMAIN),
                _ => false,
            }
    }

    /// Whether the scale the file names stands off the strip a scale row steps
    /// through: a power scale, which the strip does not offer, or a name this
    /// build cannot draw.
    fn steps_only_to_linear(&self) -> bool {
        self.drawn_instead.is_some() || POWER_SCALES.contains(&self.value.as_str())
    }

    /// Whether `Enter` opens a field on this row: the rows that take typed text,
    /// the format, which takes it behind its presets, and colour's scale row on
    /// a diverging, stepped or quantile scale, which takes its pivot or count.
    /// Colour's domain row opens none on a quantile scale, which has no ends to
    /// type.
    #[must_use]
    pub fn takes_field(&self) -> bool {
        self.reason.is_none()
            && !self.range.as_ref().is_some_and(|facts| facts.quantile)
            && (self.kind == SettingKind::Typed
                || self.name == FORMAT_ROW
                || (self.name == SCALE_ROW
                    && self
                        .colour
                        .as_ref()
                        .is_some_and(|f| match self.value.as_str() {
                            "diverging" => true,
                            // Colours the file writes set a stepped scale's count.
                            "steps" | "quantile" => f.count.is_some(),
                            _ => false,
                        })))
    }

    /// What one step `by` from the row's own does, or `None` where the row does
    /// not step or stands at the end of its values. The format steps through its
    /// presets: `default` takes the key out, `auto` writes the rule's specifier
    /// where the column has one, the next four write their own, and a step that
    /// lands on custom opens the field.
    #[must_use]
    pub fn step_to(&self, by: isize) -> Option<RowStep> {
        if self.name != FORMAT_ROW {
            return self.stepped(by).map(RowStep::Set);
        }
        if !self.steps() {
            return None;
        }
        let rule = self.format.as_ref().and_then(|facts| facts.rule.as_deref());
        let presets = reachable_presets(rule);
        let at = presets.iter().position(|(name, _)| *name == self.value)?;
        let next = at.checked_add_signed(by).filter(|n| *n < presets.len())?;
        Some(match presets[next] {
            (AUTO, _) => RowStep::Set(SettingValue::Text(rule?.to_string())),
            (_, Some(writes)) => RowStep::Set(SettingValue::Text(writes.to_string())),
            (CUSTOM_FORMAT, None) => RowStep::Field,
            (_, None) => RowStep::Set(SettingValue::Auto),
        })
    }

    /// The value one step `by` from the row's own, or `None` where the row does
    /// not step or stands at the end of its values. A switch turns over.
    #[must_use]
    pub fn stepped(&self, by: isize) -> Option<SettingValue> {
        if !self.steps() || self.name == FORMAT_ROW {
            return None;
        }
        if self.name == SUMMARY_ROW {
            let at = SUMMARY_STEPS.iter().position(|(w, _)| *w == self.value)?;
            let (word, _) = SUMMARY_STEPS.get(at.checked_add_signed(by)?)?;
            return Some(SettingValue::Word((*word).to_string()));
        }
        if self.name == DOMAIN_ROW {
            return match (self.value.as_str(), by.signum()) {
                (AUTO, 1) => Some(SettingValue::Word(FIXED_DOMAIN.to_string())),
                (FIXED_DOMAIN, -1) => Some(SettingValue::Auto),
                _ => None,
            };
        }
        if self.name == LEGEND_ROW {
            let at = LEGEND_STEPS.iter().position(|w| *w == self.value)?;
            let next = at
                .checked_add_signed(by)
                .filter(|n| *n < LEGEND_STEPS.len())?;
            return Some(SettingValue::Word(LEGEND_STEPS[next].to_string()));
        }
        if self.name == SCALE_ROW && self.colour.is_some() {
            let facts = self.colour.as_ref()?;
            let offered = facts.offered();
            let at = offered.iter().position(|w| *w == self.value)?;
            let next = at.checked_add_signed(by).filter(|n| *n < offered.len())?;
            return Some(SettingValue::ColourScale(match offered[next] {
                "diverging" => ColourScaleWrite::Diverging {
                    pivot: facts.auto_pivot.and_then(Number::new),
                },
                "steps" => ColourScaleWrite::Steps {
                    count: DEFAULT_COLOUR_STEPS,
                },
                "quantile" => ColourScaleWrite::Quantile {
                    count: DEFAULT_QUANTILE_STEPS,
                },
                "log" => ColourScaleWrite::Log,
                _ => ColourScaleWrite::Linear,
            }));
        }
        if self.name == SCALE_ROW && self.linear_only_scale {
            // On a zero-baseline value axis, only linear is offered; when a
            // hand-written file sets log, symlog, a power scale or an undrawn
            // one, stepping either way returns it to linear.
            return (by != 0 && self.value != SCALE_STEPS[0])
                .then(|| SettingValue::Word(SCALE_STEPS[0].to_string()));
        }
        if self.name == SCALE_ROW && self.steps_only_to_linear() {
            // A scale off the strip stands before its first step: `l` reaches
            // linear, and `h` has nowhere to go.
            return (by > 0).then(|| SettingValue::Word(SCALE_STEPS[0].to_string()));
        }
        if self.name == SCALE_ROW {
            let at = SCALE_STEPS.iter().position(|w| *w == self.value)?;
            let next = at
                .checked_add_signed(by)
                .filter(|n| *n < SCALE_STEPS.len())?;
            return Some(SettingValue::Word(SCALE_STEPS[next].to_string()));
        }
        if self.name == SCHEME_ROW && self.value == CUSTOM_RANGE {
            // Custom colours stand off the strip: on a diverging scale between
            // the pair and `rdbu`, as a scheme off its strip does, and on the
            // others before the strip's first, which `l` reaches.
            let diverging = self.colour.as_ref().is_some_and(|f| f.diverging);
            return Some(match (diverging, by > 0) {
                (true, true) => SettingValue::Word(diverging_strip()[1].to_string()),
                (true, false) => SettingValue::Auto,
                (false, true) => SettingValue::Word(scheme_strip()[0].wire_name().to_string()),
                (false, false) => return None,
            });
        }
        if self.name == SCHEME_ROW && self.colour.as_ref().is_some_and(|f| f.diverging) {
            // Along the two a diverging scale offers; the first is auto.
            let strip = diverging_strip();
            // A scheme off the strip stands before `rdbu`: `l` reaches it, and
            // `h` goes back to the pair.
            let next = match strip.iter().position(|w| *w == self.value) {
                Some(at) => *strip.get(at.checked_add_signed(by)?)?,
                None if by > 0 => strip[1],
                None => strip[0],
            };
            return Some(if next == OWN_PAIR {
                SettingValue::Auto
            } else {
                SettingValue::Word(next.to_string())
            });
        }
        if self.name == SCHEME_ROW {
            // Along the order the renderer visits the schemes in, stopping at
            // the ends of the strip. A scheme off the strip (rdbu, which a file
            // may name) steps from where it stands in that order.
            let at = SequentialScheme::ALL
                .iter()
                .position(|s| s.wire_name() == self.value)?;
            let next = SequentialScheme::ALL.get(at.checked_add_signed(by)?)?;
            return scheme_strip()
                .contains(next)
                .then(|| SettingValue::Word(next.wire_name().to_string()));
        }
        Some(SettingValue::Switch(self.value != ON))
    }

    /// Whether the scale row's pivot or count is the analyst's: it differs from
    /// brightfield's own. Compared at the precision the row displays, so a median
    /// written back to the file reads auto.
    #[must_use]
    pub fn parameter_set(&self) -> bool {
        let Some(facts) = &self.colour else {
            return false;
        };
        match self.value.as_str() {
            "diverging" => facts.pivot_set(),
            "steps" | "quantile" => facts.steps_set(),
            _ => false,
        }
    }
}

/// brightfield's auto pivot for a column: 0 where its values cross zero, else
/// its median. Read from the whole table's profile, so a sweep on another tile
/// does not move it.
#[must_use]
pub fn auto_pivot(moments: &ColumnMoments) -> f64 {
    if moments.min < 0.0 && moments.max > 0.0 {
        0.0
    } else {
        moments.median
    }
}

/// One row of a channel's settings list: what it is called, what it reads, and
/// whether the value is the analyst's.
///
/// **The row model every settings card inherits.** A row has a name, a value
/// text, whether it is set, a reason when it does not apply, and a kind. A
/// value is *set* when it differs from brightfield's own, by value and not by
/// whether the file wrote it, so `yScale: linear` is written and reads *auto*.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingRow {
    /// The row's name: `title`.
    pub name: &'static str,
    /// What the row reads: the value as the analyst would say it.
    pub value: String,
    /// Whether the value differs from brightfield's own.
    pub set: bool,
    /// Why the row does not apply to the chart as it is, where it does not.
    /// The judges are the render crate's own and are asked, not re-derived:
    /// `axis_ends_apply` for zero, `tick_count_applies` for ticks,
    /// `axis_reverse_applies` for reverse, and `axis_keys_apply` for ticks, grid
    /// and zero under a map projection, and the range row's own reasons on an axis
    /// of dates, an axis of names and a map. The title, scale and format rows apply
    /// to an axis of any kind, so none carries one.
    pub reason: Option<String>,
    /// Whether the row is listed only where the query names it: ticks, grid,
    /// zero and reverse. A head row is listed with no query as well.
    pub by_name: bool,
    /// How the row takes a value.
    pub kind: SettingKind,
    /// The one sentence the list's foot reads under the cursor: what the row
    /// does, and the rule for its default.
    pub says: &'static str,
    /// The key the value is read from where the axis's own key is absent and a
    /// key for both axes stands in for it: `grid` for a row of the grid. The
    /// foot says so, and `⌫` on the row cannot take it out, since it is not the
    /// axis's own.
    pub from: Option<&'static str>,
    /// What only the format row knows: the key it writes, the specifier the file
    /// holds, and the sample. `None` on the title, ticks, grid, zero and reverse
    /// rows and on the scale row.
    pub format: Option<FormatFacts>,
    /// What only the range row knows. `None` on the title, scale, format, ticks,
    /// grid, zero and reverse rows.
    pub range: Option<RangeFacts>,
    /// What colour's scale, pivot and steps rows carry, which the rows
    /// of the axes leave `None`.
    pub colour: Option<ColourScaleFacts>,
    /// What the chart draws in place of the value the row reads, where the
    /// value is one the file sets and brightfield cannot draw: `yScale: identity`
    /// reads `identity` and draws `linear`. The row and its cell carry the warning
    /// mark, and the foot says what is drawn instead. `None` where the chart
    /// draws what the row reads.
    pub drawn_instead: Option<&'static str>,
    /// True on the scale row of a zero-baseline mark's value axis (`barY`,
    /// `barX`, `areaY`, `areaX`, `rectY`, `rectX`), leaving `log` and `symlog`
    /// off the picker while still allowing a hand-written non-linear scale to
    /// step back to `linear`.
    pub linear_only_scale: bool,
}

/// What only colour's scale, pivot and steps rows know.
#[derive(Clone, Debug, PartialEq)]
pub struct ColourScaleFacts {
    /// The pivot the file writes, else the one the chart drew. `None` off diverging.
    pub pivot: Option<f64>,
    /// brightfield's auto pivot for the column, from its load-time profile. On a
    /// diverging scale whose file writes no pivot it is the pivot the chart drew,
    /// so that file reads auto. `None` where neither is known.
    pub auto_pivot: Option<f64>,
    /// The count the file writes, else the default. `None` off steps, and on a
    /// stepped scale over colours the file writes, whose count they set. A
    /// quantile scale has one either way: its colours are sampled along the
    /// file's at the count.
    pub count: Option<usize>,
    /// Whether the scale is cut at the rows' quantiles, whose auto count is its own.
    pub quantile: bool,
    /// The scale words this chart's marks draw, in [`COLOUR_SCALE_STEPS`] order.
    /// Always begins with `"linear"`.
    pub offered_scales: &'static [&'static str],
    /// Whether the file's scale is one Brightfield draws on other marks and
    /// this chart's marks do not, which the foot words as the chart's limit.
    pub undrawn_here: bool,
    /// Whether the scale is diverging, which the scheme row offers its own two
    /// schemes for.
    pub diverging: bool,
    /// The colours of a rendered `colorRange`, which the chart draws in place
    /// of any scheme and the scheme row reads as custom. `None` where the file
    /// writes no range, or writes brightfield's diverging pair on an active
    /// diverging scale (where the pair reads as `blue-red`, auto). Off
    /// diverging, brightfield's pair is kept as `Some` so it reads as custom
    /// and can be replaced or cleared.
    pub range: Option<Vec<[f32; 4]>>,
}

// Pivots and colours are finite where present, so `==` is reflexive.
impl Eq for ColourScaleFacts {}

impl ColourScaleFacts {
    /// Whether the pivot differs from auto at the precision the row shows it.
    #[must_use]
    pub fn pivot_set(&self) -> bool {
        match (self.pivot, self.auto_pivot) {
            (Some(pivot), Some(auto)) => pivot_text(pivot) != pivot_text(auto),
            _ => false,
        }
    }

    /// The values the scale row steps through on this chart.
    #[must_use]
    pub fn offered(&self) -> &'static [&'static str] {
        self.offered_scales
    }

    /// brightfield's own count for the scale: nine quantiles, else five steps.
    #[must_use]
    pub fn auto_count(&self) -> usize {
        if self.quantile {
            DEFAULT_QUANTILE_STEPS
        } else {
            DEFAULT_COLOUR_STEPS
        }
    }

    /// Whether the count differs from brightfield's own. `None` counts, a
    /// scale off steps or one whose colours set the count, are not set.
    #[must_use]
    pub fn steps_set(&self) -> bool {
        self.count.is_some_and(|count| count != self.auto_count())
    }
}

/// An offer to keep this axis's format specifier as its column's preference
/// in the source record, so the grid, the tooltip and generated tiles follow it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatPreferenceOffer {
    /// The column whose preference would be updated.
    pub column: String,
    /// Whether the preference writes `number_format` or `date_format`.
    pub kind: crate::column_format::FormatKind,
    /// The specifier to record.
    pub specifier: String,
}

impl FormatPreferenceOffer {
    /// The inline action text drawn beneath the format row.
    #[must_use]
    pub fn label(&self) -> String {
        format!("Use as {}'s format", self.column)
    }
}

/// What the format row carries beyond its value, read from the plot and the scale
/// the chart was drawn against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatFacts {
    /// The plot attribute the row writes: `xTickFormat`.
    pub key: &'static str,
    /// The specifier the file holds for the axis, where it names a format the
    /// axis reads. The row's value is the preset it equals, or custom.
    pub specifier: Option<String>,
    /// The specifier the rule gives this axis's column from its type, which a
    /// file holding exactly it reads as `auto`, and which a file holding none
    /// shows as a suggestion. `None` for an unlabelled column, or until
    /// [`ChannelSettings::with_rule_formats`] has been told.
    pub rule: Option<String>,
    /// What the axis's largest drawn tick prints as under the row's format, drawn
    /// in muted ink beside the value. `None` where no scale has been drawn, or the
    /// axis draws no text a number format sets.
    pub sample: Option<String>,
    /// Offer to keep this axis's specifier as the column's recorded preference.
    /// Populated by [`ChannelSettings::with_preference_offers`] when the axis
    /// holds a valid specifier that differs from the column's rule and current
    /// preference, and the column belongs to a source with a lasting record.
    pub prefer_offer: Option<FormatPreferenceOffer>,
}

/// The settings rows of the four channels: the mark's size and opacity, and the
/// rows of x, y and colour.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelSettings {
    mark: Vec<SettingRow>,
    x: Vec<SettingRow>,
    y: Vec<SettingRow>,
    colour: Vec<SettingRow>,
}

impl ChannelSettings {
    /// The rows of `plot`'s two axes, with `channels` saying what each axis
    /// holds and `spec` the params a lifted scale name resolves through. `path`
    /// is where `plot` stands in `spec`, which colour's legend row reads its
    /// placement by.
    ///
    /// Each value is the resolved one: the title is the resolver's
    /// override, suppression or derivation, the scale is the type the plot
    /// resolves to (and a name this build cannot draw reads as the file writes
    /// it, with the linear it is drawn as in [`SettingRow::drawn_instead`]), and
    /// the format is the one the judge reads.
    ///
    /// **No scale has been drawn here, so no judge speaks**: a by-name row
    /// carries no reason, and an axis of names or dates reads the type the plot
    /// resolves to. A window hands the scales its chart was drawn against to
    /// [`Self::of_plot_drawn`], which reads such an axis as band or time.
    #[must_use]
    pub fn of_plot(spec: &Spec, plot: &PlotNode, path: &str, channels: &ShelfChannels) -> Self {
        Self::of_plot_drawn(spec, plot, path, channels, &ScaleSet::new())
    }

    /// [`Self::of_plot`] with the scales `plot` was drawn against, which the
    /// render crate's judges are asked of: a row that does not apply to the axis
    /// those scales draw carries the reason.
    #[must_use]
    pub fn of_plot_drawn(
        spec: &Spec,
        plot: &PlotNode,
        path: &str,
        channels: &ShelfChannels,
        drawn: &ScaleSet,
    ) -> Self {
        Self::build(spec, plot, path, channels, drawn, None, None)
    }

    /// [`Self::of_plot_drawn`] with the marks `plot` drew, which colour's
    /// reverse row is judged by: the render crate's `colour_reverse_applies`
    /// says whether a dot is among them. **Without the marks no judge speaks**
    /// and the row carries no reason, as the axes' by-name rows carry none while
    /// nothing has been drawn.
    #[must_use]
    pub fn of_plot_marked(
        spec: &Spec,
        plot: &PlotNode,
        path: &str,
        channels: &ShelfChannels,
        drawn: &ScaleSet,
        marks: &[MarkKind],
    ) -> Self {
        Self::build(spec, plot, path, channels, drawn, Some(marks), None)
    }

    /// [`Self::of_plot_marked`] with the load-time profile of colour's column,
    /// which the scale row's auto pivot is read from. Without it the auto pivot
    /// is the one the chart drew.
    #[must_use]
    pub fn of_plot_profiled(
        spec: &Spec,
        plot: &PlotNode,
        path: &str,
        channels: &ShelfChannels,
        drawn: &ScaleSet,
        marks: &[MarkKind],
        moments: Option<&ColumnMoments>,
    ) -> Self {
        Self::build(spec, plot, path, channels, drawn, Some(marks), moments)
    }

    fn build(
        spec: &Spec,
        plot: &PlotNode,
        path: &str,
        channels: &ShelfChannels,
        drawn: &ScaleSet,
        marks: Option<&[MarkKind]>,
        moments: Option<&ColumnMoments>,
    ) -> Self {
        let titles = resolve_axis_titles(plot);
        let scales = read_plot_scales_in(plot, &spec.params);
        let domains = read_domains_in(plot, &spec.params);
        let mut rows = Self {
            mark: mark_rows(plot, 0),
            x: axis_rows(AxisRowInputs {
                plot,
                axis: ShelfChannel::X,
                title: &titles.x,
                reading: &scales.x,
                binding: &channels.x,
                drawn,
                domain: &domains.x,
                marks,
            }),
            y: axis_rows(AxisRowInputs {
                plot,
                axis: ShelfChannel::Y,
                title: &titles.y,
                reading: &scales.y,
                binding: &channels.y,
                drawn,
                domain: &domains.y,
                marks,
            }),
            colour: colour_rows(
                spec,
                plot,
                path,
                channels.colour != Binding::Unset,
                drawn,
                marks,
                moments,
            ),
        };
        rows.put_summary_rows(plot, 0, drawn);
        rows
    }

    /// These rows with the mark's, and the summary of x and y, read from `layer`
    /// of `plot` ([`shelf_layers`](crate::shelf_edit::shelf_layers)), the layer
    /// the cells name, and judged against `drawn`. The constructors read the
    /// first.
    #[must_use]
    pub fn with_mark_layer(mut self, plot: &PlotNode, layer: usize, drawn: &ScaleSet) -> Self {
        self.mark = mark_rows(plot, layer);
        self.put_summary_rows(plot, layer, drawn);
        self
    }

    /// These rows with the summary row judged by the type `table`, the layer's
    /// profile, gives each axis's column. A plain column that holds no numbers
    /// has no summary row, whether or not the axis has a scale drawn to say so.
    /// A file's count of one is left as it is, with the reason: there is no
    /// average of a station's name for the row to step to.
    #[must_use]
    pub fn with_columns_counted(
        mut self,
        plot: &PlotNode,
        layer: usize,
        table: &[ColumnProfile],
    ) -> Self {
        for (rows, axis) in [(&mut self.x, PlotAxis::X), (&mut self.y, PlotAxis::Y)] {
            let Some(held) = axis_summary(plot, layer, axis) else {
                continue;
            };
            if !held.column.is_some_and(|c| holds_no_numbers(&c, table)) {
                continue;
            }
            if held.func.is_none() {
                rows.retain(|row| row.name != SUMMARY_ROW);
            } else if let Some(row) = rows.iter_mut().find(|row| row.name == SUMMARY_ROW) {
                row.reason = Some(SUMMARY_NO_NUMBERS.to_string());
                row.set = false;
            }
        }
        self
    }

    /// Put the summary row of `layer` at the head of each axis that has one.
    fn put_summary_rows(&mut self, plot: &PlotNode, layer: usize, drawn: &ScaleSet) {
        for (rows, axis) in [
            (&mut self.x, ShelfChannel::X),
            (&mut self.y, ShelfChannel::Y),
        ] {
            rows.retain(|row| row.name != SUMMARY_ROW);
            if let Some(row) = summary_row(plot, layer, axis, drawn) {
                rows.insert(0, row);
            }
        }
    }

    /// These rows with the format each axis's column gets from its type
    /// (`x` and `y`, the rule's tick format, `None` for a column the rule gives
    /// no format). A format row whose file holds exactly that specifier reads
    /// `auto`, and every format row carries it for `auto` to write and for the
    /// row to suggest. A saved chart is not rewritten: its row reads `auto` only
    /// while the rule still gives what it holds.
    #[must_use]
    pub fn with_rule_formats(mut self, x: Option<&str>, y: Option<&str>) -> Self {
        for (rows, rule) in [(&mut self.x, x), (&mut self.y, y)] {
            let Some(row) = rows.iter_mut().find(|row| row.name == FORMAT_ROW) else {
                continue;
            };
            let Some(facts) = row.format.as_mut() else {
                continue;
            };
            facts.rule = rule.map(str::to_string);
            if rule.is_some() && facts.specifier.as_deref() == rule {
                row.value = AUTO.to_string();
                row.set = false;
            }
        }
        self
    }

    /// Offer to keep each axis's format specifier as its column's recorded preference where
    /// `x` / `y` gives `(column, kind, current_prefer)`. Only offered when the format row
    /// applies, does not warn, holds a specifier that parses for `kind`, and that specifier
    /// differs from both the column's rule format and its currently recorded preference.
    #[must_use]
    pub fn with_preference_offers(
        mut self,
        x: Option<(&str, crate::column_format::FormatKind, Option<&str>)>,
        y: Option<(&str, crate::column_format::FormatKind, Option<&str>)>,
    ) -> Self {
        for (rows, axis) in [(&mut self.x, x), (&mut self.y, y)] {
            let Some((column, kind, current_prefer)) = axis else {
                continue;
            };
            let Some(row) = rows.iter_mut().find(|row| row.name == FORMAT_ROW) else {
                continue;
            };
            if row.reason.is_some() || row.warns() {
                continue;
            }
            let Some(facts) = row.format.as_mut() else {
                continue;
            };
            let Some(specifier) = facts.specifier.as_deref() else {
                continue;
            };
            if facts.rule.as_deref() == Some(specifier) || current_prefer == Some(specifier) {
                continue;
            }
            if !kind.accepts(specifier) {
                continue;
            }
            facts.prefer_offer = Some(FormatPreferenceOffer {
                column: column.to_string(),
                kind,
                specifier: specifier.to_string(),
            });
        }
        self
    }

    /// These rows with the counts of rows falling past each axis's fixed ends,
    /// read from the composed plot.
    #[must_use]
    pub fn with_rows_past(mut self, past: PastEnds) -> Self {
        self.set_rows_past(past);
        self
    }

    /// Update each axis's range row with the latest out-of-range counts from a
    /// re-composed plot (such as after a brush or zoom).
    pub fn set_rows_past(&mut self, past: PastEnds) {
        for (rows, counts) in [(&mut self.x, past.x), (&mut self.y, past.y)] {
            if let Some(facts) = rows
                .iter_mut()
                .find(|row| row.name == RANGE_ROW)
                .and_then(|row| row.range.as_mut())
            {
                facts.past = counts;
            }
        }
    }

    /// Every channel that has a settings list, in the order the band draws
    /// them: mark, x, y, colour.
    pub const CHANNELS: [ShelfChannel; 4] = ShelfChannel::STANDING;

    /// `channel`'s rows, in the order the list draws them. Empty for a channel
    /// with no settings list.
    #[must_use]
    pub fn rows(&self, channel: ShelfChannel) -> &[SettingRow] {
        match channel {
            ShelfChannel::X => &self.x,
            ShelfChannel::Y => &self.y,
            ShelfChannel::Colour => &self.colour,
            ShelfChannel::Mark => &self.mark,
            ShelfChannel::Label | ShelfChannel::Size => &[],
        }
    }

    /// How many settings are set across the chart.
    #[must_use]
    pub fn set_count(&self) -> usize {
        Self::CHANNELS
            .into_iter()
            .map(|ch| self.rows(ch).iter().filter(|r| r.set).count())
            .sum()
    }

    /// The channels that hold settings, `open` first and the others in the
    /// band's order behind it.
    #[must_use]
    pub fn set_channels(open: ShelfChannel) -> Vec<ShelfChannel> {
        let mut order = Vec::with_capacity(Self::CHANNELS.len());
        if Self::CHANNELS.contains(&open) {
            order.push(open);
        }
        for ch in Self::CHANNELS {
            if ch != open {
                order.push(ch);
            }
        }
        order
    }
}

/// The rows of the mark `layer` of `plot` names: size and opacity, each reading
/// *auto* or the number the mark sets.
///
/// Where the cell stands for a ghost and the layer highlighted over it, the
/// highlighted one is read. A size or opacity the file binds to a column, an
/// expression or a `$param` reads as the file's own and is left as written.
/// **Size applies to a dot alone**, the one mark whose `r` the chart draws.
fn mark_rows(plot: &PlotNode, layer: usize) -> Vec<SettingRow> {
    let Some((kind, ordinals)) = mark_cell_marks(plot, layer) else {
        return Vec::new();
    };
    let marks = marks_of(plot);
    let Some(mark) = ordinals
        .iter()
        .map(|&i| marks[i])
        .find(|m| reads_selection(m))
        .or_else(|| ordinals.first().map(|&i| marks[i]))
    else {
        return Vec::new();
    };
    let row = |name, own: MarkNumber, default: f64, says, off: Option<&str>, files: &str| {
        let (value, set, left) = match own {
            // Off its mark an unset size has no number to show.
            MarkNumber::Unset if off.is_some() => (String::new(), false, false),
            MarkNumber::Unset => (end_text(default), false, false),
            MarkNumber::Number(n) => (end_text(n), end_text(n) != end_text(default), false),
            MarkNumber::TheFiles(word) => (word, true, true),
        };
        SettingRow {
            name,
            value,
            set,
            reason: off.or(left.then_some(files)).map(str::to_string),
            by_name: false,
            kind: SettingKind::Typed,
            says,
            from: None,
            format: None,
            range: None,
            colour: None,
            drawn_instead: None,
            linear_only_scale: false,
        }
    };
    let size = mark_number(mark, "r");
    let no_dots = matches!(size, MarkNumber::Number(n) if n <= 0.0);
    let opacity = mark_number(mark, "opacity");
    let clamped = match opacity {
        MarkNumber::Number(n) if n > 1.0 => Some("1"),
        MarkNumber::Number(n) if n < 0.0 => Some("0"),
        _ => None,
    };
    let dots = mark_option_is_consumed_by(kind.wire_name(), "r");
    let size_left = if column_name_of(mark, "r").is_some() {
        SIZE_A_COLUMN
    } else {
        SIZE_THE_FILES
    };
    vec![
        SettingRow {
            drawn_instead: (dots && no_dots).then_some("no dots"),
            ..row(
                SIZE_ROW,
                size,
                DOT_RADIUS,
                SIZE_SAYS,
                (!dots).then_some(SIZE_DOTS),
                size_left,
            )
        },
        SettingRow {
            drawn_instead: clamped,
            ..row(
                OPACITY_ROW,
                opacity,
                1.0,
                OPACITY_SAYS,
                None,
                OPACITY_THE_FILES,
            )
        },
    ]
}

/// What a mark's option holds, for a row that takes one number.
enum MarkNumber {
    /// The mark does not write the option.
    Unset,
    /// One number.
    Number(f64),
    /// A column, an expression or a `$param`, as the row reads it.
    TheFiles(String),
}

/// Whether `mark` writes `key` as a column, an expression or a `$param`, which
/// the mark's rows leave as written.
pub(crate) fn mark_option_is_the_files(mark: &Mark, key: &str) -> bool {
    matches!(mark_number(mark, key), MarkNumber::TheFiles(_))
}

/// What `key` holds on `mark`. A string is a column's name, save an opacity
/// that spells a number, which the renderer draws as one.
fn mark_number(mark: &Mark, key: &str) -> MarkNumber {
    match mark.options.get(key) {
        None | Some(ValueOrParamRef::Value(SpecValue::Null)) => MarkNumber::Unset,
        Some(ValueOrParamRef::Param(param)) => MarkNumber::TheFiles(format!("${}", param.0)),
        Some(ValueOrParamRef::Value(SpecValue::Integer(n))) => MarkNumber::Number(*n as f64),
        Some(ValueOrParamRef::Value(SpecValue::Float(n))) => MarkNumber::Number(*n),
        Some(ValueOrParamRef::Value(SpecValue::String(word))) => word
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| key == "opacity" && n.is_finite())
            .map_or_else(|| MarkNumber::TheFiles(word.clone()), MarkNumber::Number),
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => {
            computed.as_struct_field().map_or_else(
                || MarkNumber::TheFiles(AN_EXPRESSION.to_string()),
                |(_, label)| MarkNumber::TheFiles(label),
            )
        }
        Some(ValueOrParamRef::Value(_)) => MarkNumber::TheFiles(AN_EXPRESSION.to_string()),
    }
}

/// Whether `mark` reads colour from data (a non-literal `fill` binding, or a
/// transform-filled mark whose spec omits `fill:`), rather than painting a
/// literal-ink backdrop or ghost layer.
pub(crate) fn mark_reads_colour_data(mark: &Mark) -> bool {
    binding(mark, "fill") != Binding::Unset
        || (matches!(
            mark.kind,
            MarkKind::Hexbin | MarkKind::Raster | MarkKind::Heatmap
        ) && !mark.options.contains_key("fill"))
}

/// The marks on `plot` whose colour reads data (excluding literal-ink backdrop
/// or ghost layers), optionally restricted to the marks `drawn` rendered.
///
/// Falls back to `drawn` (or all marks of `plot`) when `plot` itself declares
/// no data-coloured mark, as in unit fixtures that omit `fill:` on the spec and
/// pass the mark kind explicitly. When `plot` declares data-coloured marks whose
/// intersection with `drawn` is empty (for instance, a crossfiltered hexbin that
/// returned zero rows while its literal-ink ghost dots still rendered), keeps
/// the plot's data-coloured marks so literal-ink layers never leak in.
pub(crate) fn coloured_marks_of(plot: &PlotNode, drawn: Option<&[MarkKind]>) -> Vec<MarkKind> {
    let plot_coloured: Vec<MarkKind> = marks_of(plot)
        .into_iter()
        .filter(|mark| mark_reads_colour_data(mark))
        .map(|mark| mark.kind)
        .collect();
    if plot_coloured.is_empty() {
        return drawn.map_or_else(
            || marks_of(plot).into_iter().map(|m| m.kind).collect(),
            <[MarkKind]>::to_vec,
        );
    }
    match drawn {
        Some(marks) => {
            let active: Vec<MarkKind> = plot_coloured
                .iter()
                .copied()
                .filter(|kind| marks.contains(kind))
                .collect();
            if active.is_empty() {
                plot_coloured
            } else {
                active
            }
        }
        None => plot_coloured,
    }
}

/// The rows of colour: the head rows scheme, scale, legend and reverse, in that
/// order, each reading *auto* or the value the plot sets.
///
/// The scheme reads the name the resolver gives, and a name this build cannot
/// draw, like none, reads viridis, which is what the plot draws. It is the
/// analyst's when it is any other. **It does not apply to a colour that paints
/// names**, which the chart draws as a categorical scale with no ramp, so the
/// row is muted with its reason while the fill scale drawn is one. Reverse
/// reads the switch the resolver gives and applies to a colour of either kind,
/// reversing a ramp or the order of the categories; the render crate's
/// `colour_reverse_applies` says it does not when no dot is among `marks`, and
/// no judge speaks while `marks` are not handed in.
fn colour_rows(
    spec: &Spec,
    plot: &PlotNode,
    path: &str,
    bound: bool,
    drawn: &ScaleSet,
    marks: Option<&[MarkKind]>,
    moments: Option<&ColumnMoments>,
) -> Vec<SettingRow> {
    let scheme = resolve_colour_scheme_name(plot, &spec.params)
        .and_then(SequentialScheme::from_wire)
        .unwrap_or_default();
    let reverse = resolve_colour_reverse(plot, &spec.params);
    // The file writes its pivot and ends in percent on a scale in percent, so the
    // rows show the chart's numbers and the column's the same way.
    let shown = colour_shown(plot, &spec.params);
    let names = matches!(drawn.get(Channel::Fill), Some(Scale::Colour { .. }));
    let row = |name, value, set, says, reason| SettingRow {
        name,
        value,
        set,
        reason,
        by_name: false,
        kind: SettingKind::Enumerated,
        says,
        from: None,
        format: None,
        range: None,
        colour: None,
        drawn_instead: None,
        linear_only_scale: false,
    };
    // A plot with nothing on colour has no scale, domain, pivot or steps to set:
    // those rows are muted with the reason, before any other they would give.
    let unbound = |reason: &str| (!bound).then(|| reason.to_string());
    // While no marks are handed in no judge speaks, and every scale is offered.
    let (diverging_applies, steps_applies, log_quantile_applies) = match marks {
        Some(marks) => {
            let judged = coloured_marks_of(plot, Some(marks));
            (
                colour_diverging_applies(&judged),
                colour_steps_applies(&judged),
                colour_log_quantile_applies(&judged),
            )
        }
        None => (true, true, true),
    };
    let offered_scales =
        offered_colour_scales(diverging_applies, steps_applies, log_quantile_applies);
    let files_diverging = resolve_colour_scale_diverging(plot, &spec.params);
    let files_quantize = resolve_colour_scale_quantize(plot, &spec.params);
    let files_quantile = resolve_colour_scale_quantile(plot, &spec.params);
    let files_log = resolve_colour_scale_log(plot, &spec.params);
    let files_bent = matches!(
        literal_attribute(plot, &spec.params, "colorScale"),
        Some(SpecValue::String(name)) if matches!(name.as_str(), "pow" | "sqrt" | "symlog")
    );
    let diverging = diverging_applies && files_diverging;
    let quantize = steps_applies && files_quantize;
    let quantile = log_quantile_applies && files_quantile;
    let log = log_quantile_applies && files_log;
    let undrawn_here = bound
        && ((!diverging_applies && files_diverging)
            || (!steps_applies && files_quantize)
            || (!log_quantile_applies && (files_quantile || files_log))
            || (!log_quantile_applies && !steps_applies && files_bent));
    let drawn_pivot = match drawn.get(Channel::Fill) {
        Some(Scale::Diverging { pivot, .. }) => Some(*pivot),
        Some(Scale::Ramp(ramp)) => ramp.curve.pivot,
        _ => None,
    }
    .map(|pivot| as_shown(pivot, shown));
    let columns_pivot = moments.map(|moments| as_shown(auto_pivot(moments), shown));
    let written_pivot = resolve_colour_pivot(plot, &spec.params);
    let facts = ColourScaleFacts {
        pivot: diverging.then(|| written_pivot.or(drawn_pivot)).flatten(),
        // A file that writes no pivot leaves the chart to pick its own, so the
        // pivot it drew is the auto one: nothing in the file is the analyst's
        // beyond the scale.
        auto_pivot: if diverging && written_pivot.is_none() {
            drawn_pivot.or(columns_pivot)
        } else {
            columns_pivot.or(drawn_pivot)
        },
        // Colours the file writes set a stepped scale's count, so there is no
        // count to show, compare or type. A quantile scale samples them.
        count: if quantile {
            Some(resolve_colour_steps(plot, &spec.params).unwrap_or(DEFAULT_QUANTILE_STEPS))
        } else {
            (quantize && drawn_colour_range(spec, plot).is_none())
                .then(|| resolve_colour_steps(plot, &spec.params).unwrap_or(DEFAULT_COLOUR_STEPS))
        },
        quantile,
        offered_scales,
        undrawn_here,
        diverging,
        // On a diverging scale brightfield's own blue-red pair is auto (`blue-red`),
        // not custom. Off diverging (including a chart whose marks ignore
        // `diverging`), any rendered `colorRange`, the pair included, overrides
        // `colorScheme`, so the scheme row reads it as custom and lets the user
        // replace or clear it.
        range: if diverging {
            own_colour_range(spec, plot)
        } else {
            drawn_colour_range(spec, plot)
        },
    };
    // With nothing on colour the file's scale and domain keys draw nothing, and
    // the muted rows offer no way to clear them: those rows read their auto,
    // unset, as the legend row does.
    let wire_offered: Vec<&'static str> = offered_scales
        .iter()
        .map(|&word| if word == "steps" { "quantize" } else { word })
        .collect();
    let files_scale = files_own_word(plot.attributes.get("colorScale"), &wire_offered);
    let scale_word = if !bound {
        "linear"
    } else if let Some(word) = files_scale.as_deref() {
        word
    } else if diverging {
        "diverging"
    } else if quantize {
        "steps"
    } else if quantile {
        "quantile"
    } else if log {
        "log"
    } else {
        "linear"
    };
    // A word the file writes that no renderer here draws, such as `threshold`,
    // draws the linear ramp: the row keeps the file's word and warns. A `$param`
    // is judged by the value it holds now.
    let undrawn = bound
        && files_scale.is_some()
        && plot
            .attributes
            .get("colorScale")
            .map(|value| match value {
                SpecValue::Param(param) => match spec.params.get(&param.0) {
                    Some(ParamNode::Value(held)) => held,
                    _ => value,
                },
                _ => value,
            })
            .is_some_and(|value| read_colour_scale(value) == ColourScaleReading::Unknown);
    let scale = SettingRow {
        colour: Some(facts.clone()),
        // A colour that paints names draws no ramp, so its row gives that reason
        // and warns by it.
        drawn_instead: (undrawn || (undrawn_here && !names)).then_some("linear"),
        ..row(
            SCALE_ROW,
            scale_word.to_string(),
            scale_word != "linear",
            match scale_word {
                "quantile" if quantile => SCALE_QUANTILE_SAYS,
                "log" if log => SCALE_LOG_SAYS,
                _ => COLOUR_SCALE_SAYS,
            },
            unbound(SCALE_UNBOUND)
                .or_else(|| (undrawn_here && names).then(|| SCALE_NAMES.to_string()))
                .or_else(|| files_scale.as_ref().map(|_| SCALE_THE_FILES.to_string()))
                .or_else(|| names.then(|| SCALE_NAMES.to_string())),
        )
    };
    // Each parameter row is set by its own value on its own scale, so a muted
    // row never shows the other's dot. The scale is the one the file resolves
    // to, a `$param`'s included, and with nothing on colour neither is set.
    let pivot_set = bound && diverging && facts.pivot_set();
    // Over colours of the analyst's own, the chart draws one step per colour
    // and leaves `colorN` unread, so the steps row has no count to set.
    let own_steps = quantize && facts.count.is_none();
    let steps_set = bound && !own_steps && facts.steps_set();
    let pivot = SettingRow {
        by_name: true,
        kind: SettingKind::Typed,
        colour: Some(facts.clone()),
        ..row(
            PIVOT_ROW,
            facts.pivot.map(pivot_text).unwrap_or_default(),
            pivot_set,
            PIVOT_SAYS,
            unbound(PIVOT_UNBOUND).or_else(|| (!diverging).then(|| PIVOT_OFF.to_string())),
        )
    };
    let steps = SettingRow {
        by_name: true,
        kind: SettingKind::Typed,
        colour: Some(facts.clone()),
        ..row(
            STEPS_ROW,
            facts.count.map(|n| n.to_string()).unwrap_or_default(),
            steps_set,
            if quantile { QUANTILES_SAYS } else { STEPS_SAYS },
            unbound(STEPS_UNBOUND)
                .or_else(|| (!quantize && !quantile).then(|| STEPS_OFF.to_string()))
                .or_else(|| own_steps.then(|| STEPS_OWN_COLOURS.to_string())),
        )
    };
    // Over names, the marks the composition gives the file's colours draw
    // them (matching `compose.rs`: data-coloured marks under `steps_applies`,
    // or any categorical-override mark). A map coloured by names keeps the
    // default colours, so its row warns.
    let custom_names_reason = if steps_applies || marks.is_some_and(colour_categories_apply) {
        SCHEME_NAMES_THE_FILES
    } else {
        SCHEME_NAMES
    };
    // Colours of the analyst's own are drawn in place of any scheme, on every
    // scale, so the row reads them as custom, set. A diverging scale with no
    // scheme is drawn in brightfield's pair, which is its auto; one that names a
    // scheme reads it, and `rdbu` is the one the strip offers.
    let scheme_row = if facts.range.is_some() {
        SettingRow {
            colour: Some(facts.clone()),
            ..row(
                SCHEME_ROW,
                CUSTOM_RANGE.to_string(),
                true,
                SCHEME_CUSTOM_SAYS,
                names.then(|| custom_names_reason.to_string()),
            )
        }
    } else if diverging {
        let named =
            resolve_colour_scheme_name(plot, &spec.params).and_then(SequentialScheme::from_wire);
        SettingRow {
            colour: Some(facts.clone()),
            ..row(
                SCHEME_ROW,
                named
                    .map_or(OWN_PAIR, SequentialScheme::wire_name)
                    .to_string(),
                named.is_some(),
                SCHEME_DIVERGING_SAYS,
                names.then(|| SCHEME_NAMES.to_string()),
            )
        }
    } else {
        row(
            SCHEME_ROW,
            scheme.wire_name().to_string(),
            scheme != SequentialScheme::default(),
            SCHEME_SAYS,
            names.then(|| SCHEME_NAMES.to_string()),
        )
    };
    let fixed = matches!(
        plot.attributes.get("colorDomain"),
        Some(SpecValue::String(word)) if word == "Fixed"
    );
    let files_domain = files_own_word(plot.attributes.get("colorDomain"), &["Fixed"]);
    let set_ends = match plot.attributes.get("colorDomain").and_then(colour_domain) {
        Some(ColourDomain::Ends(lo, hi)) => Ends::new(lo, hi),
        _ => None,
    };
    let drawn_ends = match drawn.get(Channel::Fill) {
        Some(
            Scale::Sequential {
                domain_min,
                domain_max,
                ..
            }
            | Scale::Diverging {
                domain_min,
                domain_max,
                ..
            }
            | Scale::Quantized {
                domain_min,
                domain_max,
                ..
            }
            | Scale::LogSequential {
                domain_min,
                domain_max,
                ..
            },
        ) => Some((*domain_min, *domain_max)),
        Some(Scale::Ramp(ramp)) => Some((ramp.curve.min, ramp.curve.max)),
        Some(Scale::Quantile { thresholds, .. }) => thresholds
            .first()
            .zip(thresholds.last())
            .map(|(lo, hi)| (*lo, *hi)),
        _ => None,
    }
    .and_then(|(lo, hi)| Ends::new(as_shown(lo, shown), as_shown(hi, shown)));
    let domain = SettingRow {
        by_name: true,
        kind: SettingKind::Typed,
        range: Some(RangeFacts {
            key: "colorDomain",
            drawn: drawn_ends,
            set: set_ends,
            log,
            quantile,
            past: EndCounts::default(),
        }),
        ..row(
            DOMAIN_ROW,
            match (bound, fixed, set_ends, &files_domain) {
                (true, true, _, _) => FIXED_DOMAIN.to_string(),
                (true, false, Some(ends), _) => ends_text(ends),
                (true, false, None, Some(word)) => word.clone(),
                _ => AUTO.to_string(),
            },
            bound && (fixed || set_ends.is_some() || files_domain.is_some()),
            if quantile {
                DOMAIN_QUANTILE_SAYS
            } else {
                DOMAIN_SAYS
            },
            unbound(DOMAIN_UNBOUND)
                .or_else(|| files_domain.as_ref().map(|_| DOMAIN_THE_FILES.to_string()))
                .or_else(|| names.then(|| DOMAIN_NAMES.to_string())),
        )
    };
    // A plot that paints nothing by colour has no legend to place: the row reads
    // the auto it would be given, muted, and writes nothing.
    let placed = if bound {
        colour_legend_placement(spec, path).wire_name()
    } else {
        LEGEND_STEPS[0]
    };
    vec![
        scheme_row,
        scale,
        row(
            LEGEND_ROW,
            placed.to_string(),
            placed != LEGEND_STEPS[0],
            LEGEND_SAYS,
            (!bound).then(|| LEGEND_UNBOUND.to_string()),
        ),
        row(
            REVERSE_ROW,
            if reverse { ON } else { OFF }.to_string(),
            reverse,
            COLOUR_REVERSE_SAYS,
            marks
                .is_some_and(|marks| !colour_reverse_applies(marks))
                .then(|| COLOUR_REVERSE_DOTS.to_string()),
        ),
        pivot,
        steps,
        domain,
    ]
}

/// Inputs for building one positional axis's settings rows.
struct AxisRowInputs<'a> {
    plot: &'a PlotNode,
    axis: ShelfChannel,
    title: &'a AxisTitle,
    reading: &'a ScaleReading,
    binding: &'a Binding,
    drawn: &'a ScaleSet,
    domain: &'a DomainReading,
    marks: Option<&'a [MarkKind]>,
}

/// The rows of one axis: the head rows, title, scale, range and format, in that
/// order, and the four found by name, ticks, grid, zero and reverse, behind them.
fn axis_rows(inputs: AxisRowInputs<'_>) -> Vec<SettingRow> {
    let AxisRowInputs {
        plot,
        axis,
        title,
        reading,
        binding,
        drawn,
        domain,
        marks,
    } = inputs;
    // brightfield's own title is the name of the column the axis holds, and
    // `Count` over a count.
    let derived = binding.derived_title();
    let (title_value, title_set) = match title {
        AxisTitle::Derive => (derived.unwrap_or(NO_TITLE).to_string(), false),
        AxisTitle::Override(text) => (text.clone(), derived != Some(text.as_str())),
        AxisTitle::Suppress => (NO_TITLE.to_string(), derived.is_some()),
    };
    let format_key = TICK_FORMAT_KEYS
        .iter()
        .find(|(channel, _)| *channel == axis)
        .map(|(_, key)| *key);
    let written = format_key.and_then(|key| plot.attributes.get(key));
    // The format the file names and the axis reads, and the specifier it names
    // it by: a preset's name where a preset writes exactly it, and custom where
    // none does, a date format included.
    let (format_value, format_set, format_read, specifier) =
        match (written.map(read_tick_format), written) {
            (Some(TickFormatReading::Format(read)), Some(SpecValue::String(text))) => (
                format_preset(text).to_string(),
                true,
                Some(read),
                Some(text.clone()),
            ),
            _ => (DEFAULT_FORMAT.to_string(), false, None, None),
        };
    let row = |name, value, set, kind, says| SettingRow {
        name,
        value,
        set,
        reason: None,
        by_name: false,
        kind,
        says,
        from: None,
        format: None,
        range: None,
        colour: None,
        drawn_instead: None,
        linear_only_scale: false,
    };
    // The scale the chart draws: band for names and time for dates, which are
    // brightfield's own choice and so leave the row unset, and otherwise the
    // type the plot resolves to.
    let scale = reading.scale();
    let channel = if axis == ShelfChannel::X {
        Channel::X
    } else {
        Channel::Y
    };
    let zero_baseline = match marks {
        Some(ms) => ms
            .iter()
            .any(|&kind| zero_baseline_channel_for(kind) == Some(channel)),
        None => plot.items.iter().any(|item| {
            matches!(
                item,
                Component::Mark(mark) if zero_baseline_channel_for(mark.kind) == Some(channel)
            )
        }),
    };
    let (scale_value, scale_says) = match drawn.get(channel) {
        Some(named @ Scale::Band { .. }) if matches!(axis_kind(named), Some(AxisKind::Date)) => {
            (BAND_SCALE, SCALE_SAYS_BAND_DAYS)
        }
        Some(Scale::Band { .. }) => (BAND_SCALE, SCALE_SAYS_BAND),
        Some(Scale::Time { .. }) => (TIME_SCALE, SCALE_SAYS_TIME),
        _ if zero_baseline => (scale.wire_name(), SCALE_SAYS_ZERO_BASELINE),
        _ => (scale.wire_name(), SCALE_SAYS),
    };
    let linear_only_scale = zero_baseline && scale_value == scale.wire_name();
    // The range: the file's two ends, or the ends the axis was drawn over, which
    // an axis of names, an axis of dates and a map do not take.
    let scale_drawn = drawn.get(channel);
    let set_ends = match domain {
        DomainReading::Ends { lo, hi, .. } => Ends::new(*lo, *hi),
        _ => None,
    };
    let range_from = match domain {
        DomainReading::Ends {
            key: "xyDomain", ..
        } => Some("xyDomain"),
        _ => None,
    };
    let range_reason = if axis_keys_apply(drawn) {
        match scale_drawn {
            Some(named @ Scale::Band { .. })
                if matches!(axis_kind(named), Some(AxisKind::Date)) =>
            {
                Some(RANGE_DATES.to_string())
            }
            Some(Scale::Band { .. }) => Some(RANGE_NAMES.to_string()),
            Some(Scale::Time { .. }) => Some(RANGE_DATES.to_string()),
            _ => None,
        }
    } else {
        Some(PROJECTED.to_string())
    };
    let drawn_over = scale_drawn.and_then(drawn_ends);
    let range_row = SettingRow {
        reason: range_reason,
        from: range_from,
        range: Some(RangeFacts {
            key: row_key(axis, RANGE_ROW).unwrap_or("xDomain"),
            drawn: drawn_over,
            set: set_ends,
            log: matches!(scale_drawn, Some(Scale::Log { .. }))
                || (scale_drawn.is_none() && scale == ScaleType::Log),
            quantile: false,
            past: EndCounts::default(),
        }),
        ..row(
            RANGE_ROW,
            set_ends.or(drawn_over).map_or_else(String::new, ends_text),
            set_ends.is_some(),
            SettingKind::Typed,
            RANGE_SAYS,
        )
    };
    let mut rows = vec![
        row(
            TITLE_ROW,
            title_value,
            title_set,
            SettingKind::Typed,
            TITLE_SAYS,
        ),
        // A name the file sets and this build cannot draw reads as the file
        // writes it, set, with the linear it is drawn as said beside it. An axis
        // of names or dates draws its own scale whatever the file names, as it
        // does for log, so the row reads that scale.
        match reading.undrawn() {
            Some(name) if scale_value == scale.wire_name() => SettingRow {
                drawn_instead: Some(scale_value),
                linear_only_scale,
                ..row(
                    SCALE_ROW,
                    name.to_string(),
                    true,
                    SettingKind::Enumerated,
                    scale_says,
                )
            },
            _ => SettingRow {
                linear_only_scale,
                ..row(
                    SCALE_ROW,
                    scale_value.to_string(),
                    scale != ScaleType::Linear,
                    SettingKind::Enumerated,
                    scale_says,
                )
            },
        },
        range_row,
        SettingRow {
            format: format_key.map(|key| FormatFacts {
                key,
                specifier,
                rule: None,
                // The axis's own top tick, which the same call the chart was
                // drawn through reads off the scale it was drawn against: no
                // scale drawn, no sample.
                sample: drawn.get(channel).and_then(|scale| {
                    let target = resolve_tick_counts(plot);
                    let target = if axis == ShelfChannel::X {
                        target.x_target()
                    } else {
                        target.y_target()
                    };
                    top_tick_text(scale, target, format_read.as_ref())
                }),
                prefer_offer: None,
            }),
            ..row(
                FORMAT_ROW,
                format_value,
                format_set,
                SettingKind::Enumerated,
                FORMAT_SAYS,
            )
        },
    ];
    rows.extend(by_name_rows(plot, axis, drawn));
    rows
}

/// The summary row of `axis` on `layer` of `plot`, or `None` where the layer's
/// mark draws no summary there ([`axis_summary`]) or the axis was drawn over
/// names or dates.
///
/// The row is set while the file holds a summary of a column, save the average a
/// bar starts on, which is brightfield's own.
fn summary_row(
    plot: &PlotNode,
    layer: usize,
    axis: ShelfChannel,
    drawn: &ScaleSet,
) -> Option<SettingRow> {
    let (along, channel) = if axis == ShelfChannel::X {
        (PlotAxis::X, Channel::X)
    } else {
        (PlotAxis::Y, Channel::Y)
    };
    let held = axis_summary(plot, layer, along)?;
    if held.func.is_none()
        && matches!(
            drawn.get(channel),
            Some(Scale::Band { .. } | Scale::Time { .. })
        )
    {
        return None;
    }
    Some(SettingRow {
        name: SUMMARY_ROW,
        value: held.func.map_or(NO_SUMMARY, summary_word).to_string(),
        set: held.column.is_some() && held.func.is_some() && held.func != held.starts_on(),
        reason: held
            .column
            .is_none()
            .then(|| SUMMARY_COUNTS_ROWS.to_string()),
        by_name: false,
        kind: SettingKind::Enumerated,
        says: SUMMARY_SAYS,
        from: None,
        format: None,
        range: None,
        colour: None,
        drawn_instead: None,
        linear_only_scale: false,
    })
}

/// The rows found by name on one axis: ticks, grid, zero and reverse, each
/// reading *auto* or the value the plot sets, and carrying the reason where the
/// render crate's judge says the key does not apply to the axis `drawn` holds.
fn by_name_rows(plot: &PlotNode, axis: ShelfChannel, drawn: &ScaleSet) -> [SettingRow; 4] {
    let x = axis == ShelfChannel::X;
    let channel = if x { Channel::X } else { Channel::Y };
    let scale = drawn.get(channel);
    let projected = !axis_keys_apply(drawn);

    let ticks = {
        let asked = resolve_tick_counts(plot);
        if x {
            asked.x
        } else {
            asked.y
        }
    };
    let grid = {
        let lines = resolve_grid_lines(plot);
        if x {
            lines.x
        } else {
            lines.y
        }
    };
    let zero = {
        let ends = resolve_axis_ends(plot);
        if x {
            ends.x.zero
        } else {
            ends.y.zero
        }
    };
    let reverse = {
        let turned = resolve_axis_reverse(plot);
        if x {
            turned.x
        } else {
            turned.y
        }
    };
    let word = |on: bool| if on { ON } else { OFF }.to_string();
    let row = |name, value, set, kind, says, reason| SettingRow {
        name,
        value,
        set,
        reason,
        by_name: true,
        kind,
        says,
        from: None,
        format: None,
        range: None,
        colour: None,
        drawn_instead: None,
        linear_only_scale: false,
    };
    let grid_key = if x { "xGrid" } else { "yGrid" };
    let grid_from = (!plot.attributes.contains_key(grid_key)
        && plot.attributes.contains_key("grid"))
    .then_some("grid");

    let ticks_reason = if projected {
        Some(PROJECTED.to_string())
    } else {
        scale
            .filter(|scale| !tick_count_applies(scale))
            .map(ticks_reason)
    };
    let zero_reason = if projected {
        Some(PROJECTED.to_string())
    } else {
        scale
            .filter(|scale| !axis_ends_apply(scale))
            .map(zero_reason)
    };
    [
        row(
            TICKS_ROW,
            ticks.unwrap_or(DEFAULT_TICK_COUNT).to_string(),
            ticks.is_some_and(|count| count != DEFAULT_TICK_COUNT),
            SettingKind::Typed,
            TICKS_SAYS,
            ticks_reason,
        ),
        SettingRow {
            from: grid_from,
            format: None,
            ..row(
                GRID_ROW,
                word(grid),
                !grid,
                SettingKind::Enumerated,
                GRID_SAYS,
                projected.then(|| PROJECTED.to_string()),
            )
        },
        row(
            ZERO_ROW,
            word(zero),
            zero,
            SettingKind::Enumerated,
            ZERO_SAYS,
            zero_reason,
        ),
        row(
            REVERSE_ROW,
            word(reverse),
            reverse,
            SettingKind::Enumerated,
            REVERSE_SAYS,
            (!axis_reverse_applies(drawn)).then(|| PROJECTED.to_string()),
        ),
    ]
}

/// The reason a key does not apply under a map projection, which every key of
/// the four shares: the plot's x and y are the projection's, and there is no
/// axis to set.
const PROJECTED: &str = "A map has no x or y axis to set";

/// What the axis `scale` is, said with its article: the words a reason names the
/// axis it does not apply to by.
fn axis_phrase(scale: &Scale) -> &'static str {
    match scale {
        Scale::Log { .. } => "a log axis",
        Scale::Symlog { .. } => "a symlog axis",
        Scale::Pow { .. } => "a power axis",
        Scale::Time { .. } => "a time axis",
        Scale::Band { .. } => match axis_kind(scale) {
            Some(AxisKind::Date) => "an axis of days",
            _ => "an axis of names",
        },
        _ => "this axis",
    }
}

/// Why a tick count does not aim the ticks of `scale`, an axis
/// `tick_count_applies` has judged one it does not reach: a band has a tick for
/// each category, and a log or symlog axis one for each decade.
fn ticks_reason(scale: &Scale) -> String {
    match scale {
        Scale::Band { .. } => match axis_kind(scale) {
            Some(AxisKind::Date) => {
                "An axis of days has a tick for each day, so a tick count does not change it"
            }
            _ => "An axis of names has a tick for each name, so a tick count does not change it",
        },
        Scale::Log { .. } => {
            "A log axis has a tick at each power of ten, so a tick count does not change it"
        }
        Scale::Symlog { .. } => {
            "A symlog axis has a tick at each power of ten, so a tick count does not change it"
        }
        _ => "This axis does not use a tick count",
    }
    .to_string()
}

/// Why zero does not move the ends of `scale`, an axis `axis_ends_apply` has
/// judged one it does not: a linear or power axis's alone.
fn zero_reason(scale: &Scale) -> String {
    format!(
        "Only a linear or power axis reaches zero, and this is {}",
        axis_phrase(scale)
    )
}

#[cfg(test)]
mod tests {
    use super::{end_number, format_specifier, pivot_number, steps_count, MAX_COLOUR_STEPS};

    /// Whether `said` opens with a capital and holds none of the words a
    /// refusal must not use.
    fn plain(said: &str) -> bool {
        said.chars().next().is_some_and(char::is_uppercase)
            && !said.contains("d3-format")
            && !said.contains("specifier")
    }

    #[test]
    fn format_refusal_uses_plain_examples_not_d3_format() {
        for typed in ["", "not a format", ",.2q"] {
            let said = format_specifier(typed).expect_err("the field keeps no such format");
            assert!(said.contains(",.0f") && said.contains(".1%"), "{said}");
            assert!(plain(&said), "{said}");
        }
        assert_eq!(format_specifier(",.0f").as_deref(), Ok(",.0f"));
    }

    #[test]
    fn a_refused_number_is_asked_for_in_sentence_case() {
        let range = end_number("abc").expect_err("abc is no end");
        assert_eq!(
            range,
            "Enter two numbers for the range; \"abc\" is not a number."
        );
        assert_eq!(
            end_number("").expect_err("nothing is no end"),
            "Enter two numbers for the range."
        );
        let pivot = pivot_number("abc").expect_err("abc is no pivot");
        assert_eq!(
            pivot,
            "Enter a number for the pivot; \"abc\" is not a number."
        );
        let many = MAX_COLOUR_STEPS + 1;
        let over = steps_count(&many.to_string()).expect_err("one step too many");
        assert_eq!(
            over,
            format!(
                "Enter a whole number from 2 to {MAX_COLOUR_STEPS} for steps; {many} is outside that range."
            )
        );
        let word = steps_count("few").expect_err("few is no count");
        assert!(word.contains("\"few\" is not a whole number"), "{word}");
        for said in [range, pivot, over, word] {
            assert!(plain(&said), "{said}");
        }
    }

    #[test]
    fn mark_number_reads_struct_field_label() {
        let yaml = "data:\n  t: { file: 'x.parquet' }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    r: { sql: '\"category\".\"margin\"', label: 'category.margin' }\n";
        let spec = brightfield_spec::parse_spec(yaml, brightfield_spec::Format::Yaml)
            .expect("parse")
            .spec;
        let plot = brightfield_spec::edit::plot_at_path(&spec, "root").expect("plot");
        let mark = crate::shelf_edit::marks_of(plot)[0];
        assert!(matches!(
            super::mark_number(mark, "r"),
            super::MarkNumber::TheFiles(ref s) if s == "category.margin"
        ));
    }
}

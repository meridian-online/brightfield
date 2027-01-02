//! Axis rendering — tick computation, tick marks, labels, and axis lines.
//!
//! Tick computation is a pure function: `compute_ticks(scale, target_count) ->
//! Vec<Tick>`. The scene builder draws ticks as lines and labels as text.

use brightfield_spec::date_format::{
    civil_from_days, days_from_civil, iso_date_micros, DateFormat, DAY_US,
};
use brightfield_spec::layout::AxisFormat;
use brightfield_spec::number_format::{NumberFormat, TickFormat};
use kurbo::{Affine, Line, Point, Rect};
use vello::Scene;

use crate::ink::ChartInk;
use crate::layout::ChartLayout;
use crate::scale::{Scale, Tuning};
use crate::text::{
    draw_heading, draw_text, draw_text_rotated, measure_heading_width, measure_width, TextAnchor,
    HEADING_SIZE, LABEL_SIZE, TITLE_SIZE,
};

/// A computed tick mark with its position and label.
#[derive(Debug, Clone)]
pub struct Tick {
    /// The data value this tick represents.
    pub value: f64,
    /// Human-readable label string.
    pub label: String,
    /// Pixel position along the axis.
    pub position: f64,
}

/// How far an axis line's target reaches into the data area, in pixels. The
/// 5 px (`TICK_LENGTH`) between an x axis and its labels are too few to hit with
/// a pointer, so the line's strip takes this much of the plot above
/// it. The reach is a place a pointer may be read and draws nothing.
pub const LINE_REACH: f64 = 8.0;

/// How far below its baseline a run of text hangs, as a fraction of its size.
pub(crate) const DESCENT: f64 = 0.25;

/// **The three parts of one axis a pointer can land on**, each a rect in the
/// plot's own scene, whose origin is the tile's top-left corner.
///
/// Reported by the code that draws the axis, from the labels it actually drew:
/// a label thinned away, dropped to fit the tile or rotated is the extent it was
/// drawn at, and a rect restated elsewhere could not follow it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisTargets {
    /// The title's text box. `None` when the axis drew no title.
    pub title: Option<Rect>,
    /// The tick labels' strip: the union of the labels drawn. `None` when the
    /// axis drew no label.
    pub labels: Option<Rect>,
    /// The axis line with its tick marks, reaching [`LINE_REACH`] into the data
    /// area and ending where the labels begin.
    pub line: Rect,
}

/// What a plot's axes reported, one per positional channel it draws.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlotAxes {
    /// The x axis's parts. `None` when the plot draws no x axis.
    pub x: Option<AxisTargets>,
    /// The y axis's parts. `None` when the plot draws no y axis.
    pub y: Option<AxisTargets>,
}

/// `rect` joined to what `into` already covers.
fn cover(into: &mut Option<Rect>, rect: Rect) {
    *into = Some(into.map_or(rect, |held| held.union(rect)));
}

// The tick and axis inks are [`ChartInk::tick`] and [`ChartInk::axis`] — the
// mode's baseline ink. Recessive axes: the domain line and ticks sit back while
// the data ink carries the chart; tick-label TEXT stays legible via the muted
// ink ([`ChartInk::label`]), which is a step closer to the primary.

/// Tick mark length in pixels.
pub(crate) const TICK_LENGTH: f64 = 5.0;

/// Gap (px) between the tick-label band and an axis / plot title baseline.
pub(crate) const TITLE_GAP: f64 = 4.0;

/// The y-axis title baseline's x, measured from the plot's left window edge: it
/// sits in the leftmost grown-margin band, left of the (right-aligned) tick
/// labels. Fixed-band placement — a pathologically wide tick label is the
/// recorded measured-fit deferral, not handled here.
pub(crate) const Y_TITLE_X: f64 = 12.0;

/// Baseline y for the x-axis title — below the tick-label band, inside the
/// (grown) bottom margin. Exposed so the tick-clearance test can pin it.
pub(crate) fn x_title_baseline(layout: &ChartLayout) -> f64 {
    layout.plot_y_end() + TICK_LENGTH + f64::from(LABEL_SIZE) + f64::from(TITLE_SIZE) + TITLE_GAP
}

/// Minimum bottom margin (in logical pixels) required to keep horizontal x-axis
/// tick labels, an optional x-axis title band, and an optional sampling notice
/// inside the plot tile without clipping.
#[must_use]
pub fn x_axis_bottom_floor(has_x_title_band: bool, sampled: bool) -> f64 {
    let axis = if has_x_title_band {
        TICK_LENGTH
            + f64::from(LABEL_SIZE)
            + f64::from(TITLE_SIZE)
            + TITLE_GAP
            + f64::from(TITLE_SIZE) * DESCENT
            + 2.0
    } else {
        TICK_LENGTH + f64::from(LABEL_SIZE) * (1.0 + DESCENT) + 2.0
    };
    axis + if sampled {
        crate::sample_notice::NOTICE_BAND
    } else {
        0.0
    }
}

/// Horizontal breathing room kept clear at the right edge of a plot or concat
/// tile's heading so adjacent tiles in an `hconcat` never touch or collide
/// across their shared boundary.
pub const PLOT_TITLE_RIGHT_GUTTER: f64 = 14.0;

/// Minimum vertical clearance (in logical pixels) between the bottom of a
/// plot's heading and the top edge of its rotated y-axis title.
const Y_TITLE_HEADING_GAP: f64 = 4.0;

/// Minimum font size (px) a squeezed y-axis tick label scales down to before
/// vertical thinning drops colliding ticks.
const MIN_Y_LABEL_SIZE: f32 = 7.5;

/// The least distance (px) between two rows of a y axis at which both keep
/// their labels: the height of one at the smallest size it is drawn at.
pub const MIN_Y_LABEL_PITCH: f64 = MIN_Y_LABEL_SIZE as f64 * (1.0 + DESCENT);

/// Effective wrap width for a heading inside a tile `tile_width` wide, leaving
/// [`PLOT_TITLE_RIGHT_GUTTER`] clear on the right edge.
#[must_use]
pub fn plot_title_width(tile_width: f64) -> f64 {
    if !tile_width.is_finite() || tile_width <= 0.0 {
        return tile_width;
    }
    (tile_width - PLOT_TITLE_RIGHT_GUTTER).max(tile_width * 0.5)
}

/// Top vertical coordinate below a plot heading that the rotated y-axis title
/// must stay beneath.
pub(crate) fn y_title_top_bound(title: &str, tile_width: f64) -> f64 {
    plot_title_box(title, tile_width).y1 + Y_TITLE_HEADING_GAP
}

/// Right edge (in plot-local x) of the rotated y-axis title band.
pub(crate) fn y_title_right_edge() -> f64 {
    Y_TITLE_X + f64::from(TITLE_SIZE) * DESCENT
}

/// The lower edge of a row of horizontal x tick labels, in the plot's own
/// pixels: the bottom of the box [`AxisTargets::labels`] reports for them. A
/// map's graticule labels sit on the same baseline, though a projected plot
/// reports no axis parts, so a caller placing something below the labels of
/// either reads it here.
#[must_use]
pub fn x_tick_labels_bottom(layout: &ChartLayout) -> f64 {
    layout.plot_y_end() + TICK_LENGTH + f64::from(LABEL_SIZE) * (1.0 + DESCENT)
}

/// Baseline y for the plot title: the heading's own size down from the
/// chart's top edge, so it heads the chart in the band its top margin grew by
/// ([`crate::title::PLOT_TITLE_BAND`]), with the rest of that band and the
/// base top margin beneath it before the plot.
pub(crate) fn plot_title_baseline() -> f64 {
    f64::from(HEADING_SIZE) + 2.0
}

/// Render a chart heading at `(x, y)` inside a box `width` wide: the heading
/// size, in the semibold face, left-aligned at `x`.
///
/// A heading wider than `width` wraps onto a second line at the same size
/// ([`heading_lines`]), so headings side by side are the one size; one that
/// two lines cannot hold is set smaller down to the axis-title size, and any
/// line that still exceeds `width` there is cut short with an ellipsis.
pub fn render_heading_at(
    scene: &mut Scene,
    x: f64,
    y: f64,
    width: f64,
    title: &str,
    ink: ChartInk,
) {
    let heading = heading_lines(title, width);
    let mut baseline = y + plot_title_baseline();
    for line in &heading.lines {
        draw_heading(scene, line, x, baseline, heading.size, ink.title);
        baseline += HEADING_LINE_HEIGHT;
    }
}

/// Render a per-plot title as the chart's heading: the heading size, in the
/// semibold face, left-aligned with the chart's outer left edge, which the
/// y-axis title and tick labels stand in from, rather than with the frame.
/// Called only when the plot declares a title (so the top margin has grown
/// to make room).
///
/// A title wider than the chart wraps onto a second line at the same size
/// ([`heading_lines`]), so headings side by side are the one size; one that
/// two lines cannot hold is set smaller down to the axis-title size, and any
/// line that still exceeds the chart width there is cut short with an ellipsis.
pub fn render_plot_title(scene: &mut Scene, layout: &ChartLayout, title: &str, ink: ChartInk) {
    render_heading_at(
        scene,
        0.0,
        0.0,
        plot_title_width(layout.heading_width),
        title,
        ink,
    );
}

/// The bounding box occupied by a plot's heading when set in a chart `width`
/// wide, in plot-local coordinates from `(0, 0)`: `x1` is the widest line's
/// measured pixel width and `y1` reaches the last line's descent
/// (`baseline + size * DESCENT`).
///
/// Shares [`plot_title_width`], [`heading_lines`], `plot_title_baseline`,
/// [`HEADING_LINE_HEIGHT`], and `DESCENT` with [`render_plot_title`], so
/// chrome checking clearance against the heading measures the same geometry
/// the renderer paints.
#[must_use]
pub fn plot_title_box(title: &str, width: f64) -> Rect {
    let heading = heading_lines(title, plot_title_width(width));
    let line_width = heading
        .lines
        .iter()
        .map(|line| measure_heading_width(line, heading.size))
        .fold(0.0_f64, f64::max);
    let last_baseline = plot_title_baseline()
        + HEADING_LINE_HEIGHT * (heading.lines.len().saturating_sub(1) as f64);
    let bottom = last_baseline + f64::from(heading.size) * DESCENT;
    Rect::new(0.0, 0.0, line_width, bottom)
}

/// The distance between the baselines of a heading's two lines.
pub const HEADING_LINE_HEIGHT: f64 = HEADING_SIZE as f64 * 1.25;

/// A plot title as it is set: its lines, one or two, and their size.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadingLines {
    /// The lines, first first.
    pub lines: Vec<String>,
    /// The size every line is set at.
    pub size: f32,
}

/// The vertical extent a plot heading's glyphs actually occupy from `y = 0`
/// when wrapped to `width`, plus a small air gap below the last baseline.
///
/// Used as the `top_floor` in [`crate::layout::Margins::fit_in`] so a plot
/// squeezed vertically trims blank margin padding before letting marks touch
/// its heading text.
#[must_use]
pub fn heading_text_height(title: &str, width: f64) -> f64 {
    let lines = heading_lines(title, plot_title_width(width)).lines.len();
    plot_title_baseline() + HEADING_LINE_HEIGHT * (lines.saturating_sub(1) as f64) + 4.0
}

/// How the plot title `title` is set in a chart `width` wide: on one line at
/// the heading size when it fits; else broken between words onto a second
/// line at the same size; else, when two lines cannot hold it either, at the
/// largest size at which two lines do, never below the axis title's size. If
/// two lines still exceed `width` at the axis-title size, each overflowing
/// line is cut short with an ellipsis so it stays within `width`.
#[must_use]
pub fn heading_lines(title: &str, width: f64) -> HeadingLines {
    if measure_heading_width(title, HEADING_SIZE) <= width {
        return HeadingLines {
            lines: vec![title.to_string()],
            size: HEADING_SIZE,
        };
    }
    let mut size = HEADING_SIZE;
    loop {
        let lines = wrap_in_two(title, width, size);
        let fits = lines
            .iter()
            .all(|line| measure_heading_width(line, size) <= width);
        if fits {
            return HeadingLines { lines, size };
        }
        if size <= TITLE_SIZE {
            let lines = lines
                .into_iter()
                .map(|line| {
                    if !width.is_finite() || width <= 0.0 {
                        line
                    } else {
                        ellipsize(&line, width, |s| measure_heading_width(s, size))
                            .map_or_else(String::new, |(text, _)| text)
                    }
                })
                .collect();
            return HeadingLines { lines, size };
        }
        size = (size - 0.5).max(TITLE_SIZE);
    }
}

/// Truncate `text` with a trailing ellipsis so `measure` is at most `avail`,
/// returning `(text, measured_width)` or `None` when not even an ellipsis fits.
/// Strings that already fit `avail` are returned unchanged.
pub(crate) fn ellipsize(
    text: &str,
    avail: f64,
    measure: impl Fn(&str) -> f64,
) -> Option<(String, f64)> {
    if text.is_empty() {
        return None;
    }
    let full = measure(text);
    if full <= avail {
        return Some((text.to_string(), full));
    }
    let ellipsis = measure("\u{2026}");
    if ellipsis > avail {
        return None;
    }
    let mut kept = text.to_string();
    while !kept.is_empty() {
        let candidate = format!("{}\u{2026}", kept.trim_end());
        let width = measure(&candidate);
        if width <= avail {
            return Some((candidate, width));
        }
        kept.pop();
    }
    Some(("\u{2026}".to_string(), ellipsis))
}

/// `title` broken between words into at most two lines at `size`: as many
/// words on the first line as fit `width` (at least one), the rest on the
/// second.
fn wrap_in_two(title: &str, width: f64, size: f32) -> Vec<String> {
    let words: Vec<&str> = title.split_whitespace().collect();
    let mut first = 1;
    while first < words.len() && measure_heading_width(&words[..=first].join(" "), size) <= width {
        first += 1;
    }
    let (head, rest) = words.split_at(first.min(words.len()));
    let mut lines = vec![head.join(" ")];
    if !rest.is_empty() {
        lines.push(rest.join(" "));
    }
    lines
}

/// Compute ticks for a scale.
///
/// Returns tick marks with positions and labels appropriate for the scale type.
pub fn compute_ticks(scale: &Scale, target_count: usize) -> Vec<Tick> {
    compute_ticks_formatted(scale, target_count, None)
}

/// The kind of text an axis prints, which decides what a plot's `xTickFormat` /
/// `yTickFormat` can be for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisKind {
    /// A linear, log, symlog or power axis: numbers, and a d3-format specifier. A band
    /// whose categories are all whole numbers reads as one too, for its text.
    Number,
    /// A timestamp axis, or a band of calendar days: dates, and a
    /// d3-time-format specifier.
    Date,
    /// A band of names. It takes no format, and a plot that sets one is told so
    /// ([`tick_format_applies`]).
    Category,
}

impl AxisKind {
    /// The word the warning banner uses for this kind.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Date => "date",
            Self::Category => "category",
        }
    }
}

/// The kind of axis a scale draws, or `None` for a colour ramp, which draws no
/// positional axis.
///
/// A `DATE` column under a bar or cell takes a band scale whose categories are
/// its days spelled `YYYY-MM-DD`, while a `DATE` under dot, line or area and a
/// `TIMESTAMP` take a [`Scale::Time`]. A band is a date axis when each of its
/// categories is such a day and a band of names when one is not, as
/// `a_format_crosses_an_axis_of_the_other_kind_and_no_other` holds, so a text
/// column of ISO dates reads as a date axis too. Likewise a band of whole
/// numbers, each spelled the way an integer prints, is a number axis for its
/// text, as `whole_number_band_is_a_number_axis` holds: it takes a number
/// format, and the order of its categories is untouched.
#[must_use]
pub fn axis_kind(scale: &Scale) -> Option<AxisKind> {
    match scale {
        Scale::Linear { .. } | Scale::Log { .. } | Scale::Symlog { .. } | Scale::Pow { .. } => {
            Some(AxisKind::Number)
        }
        Scale::Time { .. } => Some(AxisKind::Date),
        Scale::Band { categories, .. } => Some(if day_categories(categories).is_some() {
            AxisKind::Date
        } else if whole_categories(categories).is_some() {
            AxisKind::Number
        } else {
            AxisKind::Category
        }),
        Scale::Colour { .. }
        | Scale::Sequential { .. }
        | Scale::Diverging { .. }
        | Scale::Quantized { .. }
        | Scale::LogSequential { .. }
        | Scale::Ramp(_)
        | Scale::Quantile { .. }
        | Scale::Sqrt { .. }
        | Scale::Symbol { .. } => None,
    }
}

/// The word the warning banner uses for the axis a scale draws, finer than
/// [`AxisKind::word`]: a linear, a log and a symlog axis read as a number axis
/// there, and an instruction that one takes and another does not has to name
/// which it met. A band is a date axis when it is a band of days and a category
/// axis otherwise, a band of whole numbers included: it takes a number format,
/// but it has no ends and no tick count to set, as
/// `the_word_for_an_axis_tells_a_log_axis_from_a_linear_one` holds.
/// `None` for a colour ramp, which draws no positional axis.
#[must_use]
pub fn axis_scale_word(scale: &Scale) -> Option<&'static str> {
    match scale {
        Scale::Linear { .. } => Some("linear"),
        Scale::Log { .. } => Some("log"),
        Scale::Symlog { .. } => Some("symlog"),
        Scale::Pow { .. } => Some("power"),
        Scale::Band { .. } => Some(if matches!(axis_kind(scale), Some(AxisKind::Date)) {
            AxisKind::Date.word()
        } else {
            AxisKind::Category.word()
        }),
        Scale::Time { .. }
        | Scale::Colour { .. }
        | Scale::Sequential { .. }
        | Scale::Diverging { .. }
        | Scale::Quantized { .. }
        | Scale::LogSequential { .. }
        | Scale::Ramp(_)
        | Scale::Quantile { .. }
        | Scale::Sqrt { .. }
        | Scale::Symbol { .. } => axis_kind(scale).map(AxisKind::word),
    }
}

/// Whether the axis `scale` draws aims its ticks at the count a plot's `xTicks`
/// / `yTicks` asks for. A linear, a power and a time axis step toward it; a band has a
/// tick per category and a log or symlog axis a tick per decade, so a count
/// reaches none of them. A log axis of a base the plot writes steps over powers
/// when it holds more than the count.
///
/// It is the one judge the composition warns through, and
/// `tick_count_applies_where_the_ticks_follow_the_count` holds it to
/// [`compute_ticks_formatted`] by drawing each kind of scale at two counts.
#[must_use]
pub fn tick_count_applies(scale: &Scale) -> bool {
    match scale {
        Scale::Linear { .. } | Scale::Pow { .. } | Scale::Time { .. } => true,
        Scale::Log { tuning, .. } => tuning.base != 10.0,
        _ => false,
    }
}

/// The instant each category names, when every category is a calendar day.
fn day_categories(categories: &[String]) -> Option<Vec<i64>> {
    if categories.is_empty() {
        return None;
    }
    categories.iter().map(|c| iso_date_micros(c)).collect()
}

/// The value each category names, when every category is a whole number spelled
/// the way `i64` prints it: digits with an optional leading `-` and no `+`, no
/// leading zero and no blank. Text that merely parses (`"02134"`, `"+7"`, `""`)
/// is an identifier or a gap and stays a name, so a format never rewrites it. A
/// value past 2^53 prints as the nearest `f64`, as any number axis would.
fn whole_categories(categories: &[String]) -> Option<Vec<i64>> {
    if categories.is_empty() {
        return None;
    }
    categories
        .iter()
        .map(|c| c.parse::<i64>().ok().filter(|n| n.to_string() == *c))
        .collect()
}

/// Whether the axis `scale` draws has text a plot's `xTickFormat` /
/// `yTickFormat` can set: a number axis (linear, log or symlog) and a date axis
/// (a time scale, or a band of calendar days), and a band of whole numbers takes
/// a number format. A band of names prints its names, whatever format is asked of
/// it and even when they read as numbers without being whole ones (`"02134"`), so
/// a format on one changes nothing, and Mosaic's own band axis prints the
/// names too.
///
/// The composition warns through it, as through [`tick_count_applies`], and
/// `tick_format_applies_where_the_ticks_follow_a_format` holds it to
/// [`compute_ticks_formatted`] by drawing each kind of scale under a number
/// format and a date format.
#[must_use]
pub fn tick_format_applies(scale: &Scale) -> bool {
    matches!(axis_kind(scale), Some(AxisKind::Number | AxisKind::Date))
}

/// Whether `format` is a kind the axis `scale` draws cannot take: a number
/// format on a date axis, or a date format on a number axis. It is the one judge
/// the axis draws through and the composition warns through, so a format the axis
/// drops is a format that was named. An axis of names takes a format of neither
/// kind and is named through [`tick_format_applies`] instead, which says the
/// format has no text to set there rather than that it is the other kind; a
/// colour ramp draws no positional axis, so the question is not asked of it.
#[must_use]
pub fn tick_format_crosses_axis(scale: &Scale, format: &AxisFormat) -> bool {
    matches!(
        (axis_kind(scale), format),
        (Some(AxisKind::Date), AxisFormat::Number(_))
            | (Some(AxisKind::Number), AxisFormat::Date(_))
    )
}

/// [`compute_ticks`], with the tick text a plot's `xTickFormat` / `yTickFormat`
/// asked for.
///
/// A number format sets the text of a number axis, linear, log or symlog: a
/// linear axis takes d3-scale's precision from the step its ticks are drawn at,
/// and a log or symlog axis prints each decade as d3-format does. A date format
/// sets the text of a date axis, a timestamp's ticks or a date column's days,
/// printed in UTC. A format of the other kind, a band of names, and `None` draw
/// the text an axis drew before a format could be asked for. The tick POSITIONS
/// never follow a format: a time axis steps on UTC calendar intervals and a
/// banded date column still has a tick per day.
pub fn compute_ticks_formatted(
    scale: &Scale,
    target_count: usize,
    format: Option<&AxisFormat>,
) -> Vec<Tick> {
    let number = match format {
        Some(AxisFormat::Number(number)) => Some(*number),
        _ => None,
    };
    let date = match format {
        Some(AxisFormat::Date(date)) => Some(date),
        _ => None,
    };
    if let Some(shown) = shown_in_percent(scale) {
        return of_the_data(compute_ticks_formatted(&shown, target_count, format));
    }
    match scale {
        Scale::Linear { .. } | Scale::Pow { .. } => {
            compute_linear_ticks(scale, target_count, number)
        }
        Scale::Band { categories, .. } => compute_band_ticks(scale, categories, number, date),
        Scale::Time {
            domain_min_us,
            domain_max_us,
            ..
        } => compute_time_ticks(scale, *domain_min_us, *domain_max_us, target_count, date),
        // A log axis's ticks are the DECADES, not a nice decimal step: the
        // whole point of the transform is that equal pixel distances are equal
        // ratios, and a 1/2/5 step read off the data extent labels a line at
        // the wrong place for that. `nice_step` is deliberately not reachable
        // from here.
        Scale::Log {
            domain_min,
            domain_max,
            tuning,
            ..
        } => {
            let text = number
                .unwrap_or_else(|| NumberFormat::parse(",").expect("a grouping specifier parses"))
                .decade_format();
            let values = if tuning.base == 10.0 {
                log_tick_values(*domain_min, *domain_max)
            } else {
                base_tick_values(*domain_min, *domain_max, tuning.base, target_count)
            };
            positioned(scale, &values, &text)
        }
        // Symlog's ticks are SIGNED decades with zero among them — the choice
        // recorded for this build. Zero is the value the transform exists to
        // keep, so an axis that could not label it would be hiding the reason
        // it was chosen over log.
        Scale::Symlog {
            domain_min,
            domain_max,
            ..
        } => {
            let text = number
                .unwrap_or_else(|| NumberFormat::parse(",").expect("a grouping specifier parses"))
                .decade_format();
            positioned(scale, &symlog_tick_values(*domain_min, *domain_max), &text)
        }
        // Colour ramps (categorical, sequential or stepped) have no positional axis ticks.
        Scale::Colour { .. }
        | Scale::Sequential { .. }
        | Scale::Diverging { .. }
        | Scale::Quantized { .. }
        | Scale::LogSequential { .. }
        | Scale::Ramp(_)
        | Scale::Quantile { .. }
        | Scale::Sqrt { .. }
        | Scale::Symbol { .. } => Vec::new(),
    }
}

/// **The text of the largest tick the axis `scale` draws under `format`**: the
/// sample a settings row shows beside the format it names, so the analyst reads
/// what the axis prints before keeping it.
///
/// It is the tick [`compute_ticks_formatted`] returns with the largest value, so
/// it is the axis's own top tick (a number axis with a domain to 5,565 draws its
/// top tick at 5,000, and that is what this reads, not the domain's end), and a
/// target count or a format the plot changes moves it as it moves the axis.
/// `None` where the axis draws no text a number or date format sets (an axis of
/// names, a colour ramp), where `format` is a kind the axis drops
/// ([`tick_format_crosses_axis`]), and where the axis has no ticks.
#[must_use]
pub fn top_tick_text(
    scale: &Scale,
    target_count: usize,
    format: Option<&AxisFormat>,
) -> Option<String> {
    if !tick_format_applies(scale) || format.is_some_and(|f| tick_format_crosses_axis(scale, f)) {
        return None;
    }
    compute_ticks_formatted(scale, target_count, format)
        .into_iter()
        .max_by(|a, b| a.value.total_cmp(&b.value))
        .map(|tick| tick.label)
}

/// Turn tick VALUES into ticks, placing each one through the scale itself so
/// the label and the bar it stands under cannot be positioned by two different
/// rules. `text` is the axis's resolved tick format.
fn positioned(scale: &Scale, values: &[f64], text: &TickFormat) -> Vec<Tick> {
    values
        .iter()
        .map(|value| Tick {
            value: *value,
            label: text.format(*value),
            position: scale.map_f64(*value),
        })
        .collect()
}

/// The powers of ten inside `[lo, hi]`.
///
/// Under two decades that list is one label or none, which is not an axis; the
/// fallback subdivides each decade at 1, 2 and 5, which is `d3.scaleLog`'s own
/// treatment of a short domain.
fn log_tick_values(lo: f64, hi: f64) -> Vec<f64> {
    let lo = if lo > 0.0 { lo } else { f64::MIN_POSITIVE };
    if hi <= lo {
        return Vec::new();
    }
    let decades: Vec<f64> = (lo.log10().ceil() as i32..=hi.log10().floor() as i32)
        .map(|e| 10_f64.powi(e))
        .collect();
    if decades.len() >= 2 {
        return decades;
    }
    let mut out = Vec::new();
    for e in lo.log10().floor() as i32..=hi.log10().ceil() as i32 {
        for mantissa in [1.0, 2.0, 5.0] {
            let v = mantissa * 10_f64.powi(e);
            if v >= lo && v <= hi {
                out.push(v);
            }
        }
    }
    out
}

/// The ticks of a log axis whose base the plot writes: the whole powers of
/// `base` inside `[lo, hi]`, stepped as d3-scale steps them when there are more
/// than `count`. A domain that holds fewer than two powers takes the whole
/// multiples of each power instead, as a base-ten axis takes its 2 and 5. A
/// large base has more multiples there than the axis has room for, so past
/// `count` of them the ticks are a base-ten axis's, or round numbers where the
/// domain is too short for two of those
/// (`a_large_base_draws_a_few_ticks_at_once` in `tests/scale_settings.rs`).
fn base_tick_values(lo: f64, hi: f64, base: f64, count: usize) -> Vec<f64> {
    let lo = if lo > 0.0 { lo } else { f64::MIN_POSITIVE };
    if hi <= lo || count == 0 {
        return Vec::new();
    }
    // The logarithm of a whole power can land a few ulps off the whole number.
    let exponent = |v: f64| {
        let e = v.ln() / base.ln();
        if (e - e.round()).abs() < 1e-9 {
            e.round()
        } else {
            e
        }
    };
    let (a, b) = (exponent(lo), exponent(hi));
    let (first, last) = (a.min(b), a.max(b));
    let step = if last - first > count as f64 {
        nice_step(last - first, count).round().max(1.0)
    } else {
        1.0
    };
    let powers = linear_tick_values_by(first, last, step);
    if powers.len() >= 2 {
        return powers.into_iter().map(|e| base.powf(e)).collect();
    }
    // Counted off lazily, so the walk stops just past `count` whatever the
    // base. The spare two are the ends of the domain, where rounding can put a
    // multiple outside it.
    let largest = (base.ceil() - 1.0).max(1.0);
    let mut multiples: Vec<f64> = (first.floor() as i32..=last.ceil() as i32)
        .flat_map(|e| {
            let power = base.powi(e);
            let from = (lo / power).ceil().max(1.0);
            let to = (hi / power).floor().min(largest);
            std::iter::successors(Some(from), |k| Some(k + 1.0))
                .take_while(move |k| *k <= to)
                .take(count + 3)
                .map(move |k| k * power)
        })
        .filter(|v| *v >= lo && *v <= hi)
        .take(count + 1)
        .collect();
    if multiples.len() <= count {
        multiples.sort_by(f64::total_cmp);
        return multiples;
    }
    let decades = log_tick_values(lo, hi);
    if decades.len() >= 2 {
        let every = decades.len().div_ceil(count);
        return decades.into_iter().step_by(every).collect();
    }
    let step = nice_step(hi - lo, count);
    let from = (lo / step).ceil();
    (0..=2 * count)
        .map(|i| (from + i as f64) * step)
        .take_while(|v| *v <= hi)
        .collect()
}

/// The whole multiples of `step` inside `[lo, hi]`.
pub(crate) fn linear_tick_values_by(lo: f64, hi: f64, step: f64) -> Vec<f64> {
    let mut value = (lo / step).ceil() * step;
    let mut out = Vec::new();
    while value <= hi + step * 0.001 {
        out.push(value);
        value += step;
    }
    out
}

/// An axis in percent as the same axis over the numbers it shows, a hundred times
/// the data's. `None` for any other axis. A tick it makes stands in its place, and
/// [`of_the_data`] gives it the value of the data's own there.
pub(crate) fn shown_in_percent(scale: &Scale) -> Option<Scale> {
    let tuning = scale.tuning().filter(|tuning| tuning.percent)?;
    let (lo, hi) = scale.number_domain()?;
    let shown = scale.with_number_domain(lo * 100.0, hi * 100.0);
    Some(shown.tuned(Tuning {
        percent: false,
        // Over the data's numbers, as the domain was.
        constant: tuning.constant * 100.0,
        ..tuning
    }))
}

/// The ticks of an axis [`shown_in_percent`] as those of the axis itself: each at
/// the value it reads as a percentage of.
pub(crate) fn of_the_data(mut ticks: Vec<Tick>) -> Vec<Tick> {
    for tick in &mut ticks {
        tick.value /= 100.0;
    }
    ticks
}

/// Zero and the signed powers of ten inside `[lo, hi]`, ascending.
fn symlog_tick_values(lo: f64, hi: f64) -> Vec<f64> {
    if hi <= lo {
        return Vec::new();
    }
    let reach = lo.abs().max(hi.abs());
    let top = if reach >= 1.0 {
        reach.log10().floor() as i32
    } else {
        0
    };
    let mut out: Vec<f64> = Vec::new();
    for e in (0..=top).rev() {
        out.push(-10_f64.powi(e));
    }
    out.push(0.0);
    for e in 0..=top {
        out.push(10_f64.powi(e));
    }
    out.retain(|v| *v >= lo && *v <= hi);
    out
}

/// `format` as a linear axis stepping by `step` prints it: a whole-number format
/// takes the decimals a fractional step needs, trimmed so a whole tick prints
/// whole, and any other is left as it is.
fn widened(format: NumberFormat, step: f64) -> NumberFormat {
    format
        .widened_for_step(step)
        .map_or(format, NumberFormat::trimmed)
}

/// The tick format the axis `scale` draws with when a plot asked for `format`
/// and `target_count` ticks, so a readout beside the axis prints a value the way
/// its ticks do. It differs from `format` only where a linear axis widens a
/// whole-number format over a fractional step.
#[must_use]
pub fn tick_format_as_drawn(scale: &Scale, target_count: usize, format: &AxisFormat) -> AxisFormat {
    match (scale, format) {
        (
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            }
            | Scale::Pow {
                domain_min,
                domain_max,
                ..
            },
            AxisFormat::Number(number),
        ) if domain_max > domain_min && target_count > 0 => AxisFormat::Number(widened(
            *number,
            nice_step(domain_max - domain_min, target_count),
        )),
        _ => format.clone(),
    }
}

fn compute_linear_ticks(
    scale: &Scale,
    target_count: usize,
    format: Option<NumberFormat>,
) -> Vec<Tick> {
    let Some((domain_min, domain_max)) = scale.number_domain() else {
        return vec![];
    };
    let span = domain_max - domain_min;
    if span.abs() < f64::EPSILON || target_count == 0 {
        return vec![];
    }

    let step = nice_step(span, target_count);
    // The precision follows the step these ticks are DRAWN at, so the text can
    // never carry a digit the ticks do not differ by, nor lose one they do.
    // With no explicit format, fixed-point grouping with trailing zeros trimmed
    // (`,~f`) carries as many decimals as `step` needs so fine steps below 0.1
    // do not round adjacent ticks to the same label. A whole-number format is
    // widened for the same reason.
    let format =
        format.unwrap_or_else(|| NumberFormat::parse(",~f").expect("a grouping specifier parses"));
    let text = widened(format, step).tick_format(domain_min, domain_max, step);
    positioned(
        scale,
        &linear_tick_values_by(domain_min, domain_max, step),
        &text,
    )
}

/// A band's ticks: one per category, at its centre. `number` and `date` are the
/// formats the plot asked for. A date format sets the text when each category is
/// a calendar day and a number format when each is a whole number (see
/// [`axis_kind`]); the categories print as they are when one is not, or when the
/// plot asked for no format, as
/// `a_date_format_prints_a_time_axis_and_a_band_of_days_and_leaves_names_alone`
/// and `whole_number_band_is_a_number_axis` hold.
fn compute_band_ticks(
    scale: &Scale,
    categories: &[String],
    number: Option<NumberFormat>,
    date: Option<&DateFormat>,
) -> Vec<Tick> {
    let days = date.and_then(|format| day_categories(categories).map(|days| (format, days)));
    let wholes = number.and_then(|format| whole_categories(categories).map(|ns| (format, ns)));

    categories
        .iter()
        .enumerate()
        .filter_map(|(i, cat)| {
            Some(Tick {
                value: i as f64,
                label: match (&days, &wholes) {
                    (Some((format, days)), _) => format.format(days[i]),
                    (None, Some((format, wholes))) => format.format(wholes[i] as f64),
                    (None, None) => cat.clone(),
                },
                position: scale.band_centre(i)?,
            })
        })
        .collect()
}

const US_PER_SEC: i64 = 1_000_000;
const US_PER_MIN: i64 = 60 * US_PER_SEC;
const US_PER_HOUR: i64 = 60 * US_PER_MIN;
const US_PER_WEEK: i64 = 7 * DAY_US;
/// 1970-01-04 00:00:00 UTC was Sunday, the day UTC weekly ticks align to.
const SUNDAY_EPOCH_US: i64 = 3 * DAY_US;

/// Calendar-aligned UTC interval for [`compute_time_ticks`].
#[derive(Debug, Clone, Copy)]
enum TimeStep {
    Fixed(i64),
    Weeks(i64),
    Months(i64),
    Years(i64),
}

/// UTC tick intervals, sorted by duration, matching d3-time's UTC tick ladder.
const TIME_STEPS: [(i64, TimeStep); 18] = [
    (US_PER_SEC, TimeStep::Fixed(US_PER_SEC)),
    (5 * US_PER_SEC, TimeStep::Fixed(5 * US_PER_SEC)),
    (15 * US_PER_SEC, TimeStep::Fixed(15 * US_PER_SEC)),
    (30 * US_PER_SEC, TimeStep::Fixed(30 * US_PER_SEC)),
    (US_PER_MIN, TimeStep::Fixed(US_PER_MIN)),
    (5 * US_PER_MIN, TimeStep::Fixed(5 * US_PER_MIN)),
    (15 * US_PER_MIN, TimeStep::Fixed(15 * US_PER_MIN)),
    (30 * US_PER_MIN, TimeStep::Fixed(30 * US_PER_MIN)),
    (US_PER_HOUR, TimeStep::Fixed(US_PER_HOUR)),
    (3 * US_PER_HOUR, TimeStep::Fixed(3 * US_PER_HOUR)),
    (6 * US_PER_HOUR, TimeStep::Fixed(6 * US_PER_HOUR)),
    (12 * US_PER_HOUR, TimeStep::Fixed(12 * US_PER_HOUR)),
    (DAY_US, TimeStep::Fixed(DAY_US)),
    (2 * DAY_US, TimeStep::Fixed(2 * DAY_US)),
    (US_PER_WEEK, TimeStep::Weeks(1)),
    (30 * DAY_US, TimeStep::Months(1)),
    (90 * DAY_US, TimeStep::Months(3)),
    (365 * DAY_US, TimeStep::Years(1)),
];

fn choose_time_step(span_us: f64, target_count: usize) -> TimeStep {
    let target = span_us / target_count as f64;
    if target < US_PER_SEC as f64 {
        let step = (nice_step(span_us, target_count).round() as i64).max(1);
        return TimeStep::Fixed(step);
    }
    if target >= (365 * DAY_US) as f64 {
        let span_years = span_us / (365.25 * DAY_US as f64);
        let years = (nice_step(span_years, target_count).round() as i64).max(1);
        return TimeStep::Years(years);
    }
    let idx = TIME_STEPS.partition_point(|&(dur, _)| (dur as f64) < target);
    if idx == 0 {
        return TIME_STEPS[0].1;
    }
    let (lo_dur, lo_step) = TIME_STEPS[idx - 1];
    let (hi_dur, hi_step) = TIME_STEPS[idx];
    if target / (lo_dur as f64) < (hi_dur as f64) / target {
        lo_step
    } else {
        hi_step
    }
}

fn time_tick_values(domain_min_us: i64, domain_max_us: i64, step: TimeStep) -> Vec<i64> {
    let mut values = Vec::new();
    match step {
        TimeStep::Fixed(step) => {
            let step_128 = i128::from(step);
            let min_128 = i128::from(domain_min_us);
            let max_128 = i128::from(domain_max_us);
            let rem = min_128.rem_euclid(step_128);
            let mut v = if rem == 0 {
                min_128
            } else {
                min_128 + (step_128 - rem)
            };
            while v <= max_128 {
                if let Ok(us) = i64::try_from(v) {
                    values.push(us);
                }
                v += step_128;
            }
        }
        TimeStep::Weeks(n) => {
            let step_128 = i128::from(n) * i128::from(US_PER_WEEK);
            let anchor = i128::from(SUNDAY_EPOCH_US);
            let min_128 = i128::from(domain_min_us);
            let max_128 = i128::from(domain_max_us);
            let rem = (min_128 - anchor).rem_euclid(step_128);
            let mut v = if rem == 0 {
                min_128
            } else {
                min_128 + (step_128 - rem)
            };
            while v <= max_128 {
                if let Ok(us) = i64::try_from(v) {
                    values.push(us);
                }
                v += step_128;
            }
        }
        TimeStep::Months(step) => {
            let (y0, m0, _) = civil_from_days(domain_min_us.div_euclid(DAY_US));
            let start_month = y0 * 12 + (m0 - 1);
            let rem = start_month.rem_euclid(step);
            let mut m = if rem == 0 {
                start_month
            } else {
                start_month + (step - rem)
            };
            loop {
                let year = m.div_euclid(12);
                let month = m.rem_euclid(12) + 1;
                let Some(us) = days_from_civil(year, month, 1).checked_mul(DAY_US) else {
                    break;
                };
                if us > domain_max_us {
                    break;
                }
                if us >= domain_min_us {
                    values.push(us);
                }
                let Some(next) = m.checked_add(step) else {
                    break;
                };
                m = next;
            }
        }
        TimeStep::Years(step) => {
            let (y0, _, _) = civil_from_days(domain_min_us.div_euclid(DAY_US));
            let rem = y0.rem_euclid(step);
            let mut y = if rem == 0 { y0 } else { y0 + (step - rem) };
            while let Some(us) = days_from_civil(y, 1, 1).checked_mul(DAY_US) {
                if us > domain_max_us {
                    break;
                }
                if us >= domain_min_us {
                    values.push(us);
                }
                let Some(next) = y.checked_add(step) else {
                    break;
                };
                y = next;
            }
        }
    }
    values
}

fn default_time_format(step: TimeStep, domain_min_us: i64, domain_max_us: i64) -> &'static str {
    match step {
        TimeStep::Years(_) => "%Y",
        TimeStep::Months(_) => "%b %Y",
        TimeStep::Weeks(_) => "%Y-%m-%d",
        TimeStep::Fixed(s) if s >= DAY_US => "%Y-%m-%d",
        TimeStep::Fixed(s) if s >= US_PER_MIN => {
            if domain_min_us.div_euclid(DAY_US) == domain_max_us.div_euclid(DAY_US) {
                "%H:%M"
            } else {
                "%b %-d %H:%M"
            }
        }
        TimeStep::Fixed(s) if s >= US_PER_SEC => "%H:%M:%S",
        TimeStep::Fixed(_) => "%H:%M:%S.%L",
    }
}

/// Format a single microsecond timestamp using the same default time format
/// [`compute_time_ticks`] chooses for `[domain_min_us, domain_max_us]`.
pub(crate) fn format_default_time_tick(
    value_us: i64,
    domain_min_us: i64,
    domain_max_us: i64,
    target_count: usize,
) -> String {
    let span_us = (i128::from(domain_max_us) - i128::from(domain_min_us)).max(1) as f64;
    let step = choose_time_step(span_us, target_count.max(1));
    DateFormat::parse(default_time_format(step, domain_min_us, domain_max_us))
        .expect("built-in default time format parses")
        .format(value_us)
}

fn compute_time_ticks(
    scale: &Scale,
    domain_min_us: i64,
    domain_max_us: i64,
    target_count: usize,
    date: Option<&DateFormat>,
) -> Vec<Tick> {
    if domain_max_us <= domain_min_us || target_count == 0 {
        return vec![];
    }
    let span_us = (i128::from(domain_max_us) - i128::from(domain_min_us)) as f64;
    let step = choose_time_step(span_us, target_count);
    let values = time_tick_values(domain_min_us, domain_max_us, step);
    let fallback = (date.is_none()).then(|| {
        DateFormat::parse(default_time_format(step, domain_min_us, domain_max_us))
            .expect("built-in default time format parses")
    });
    let formatter = date.or(fallback.as_ref()).expect("a time formatter");

    values
        .into_iter()
        .map(|value_us| Tick {
            value: value_us as f64,
            label: formatter.format(value_us),
            position: scale.map_f64(value_us as f64),
        })
        .collect()
}

/// Compute a "nice" step size for tick spacing.
pub(crate) fn nice_step(span: f64, target_count: usize) -> f64 {
    let raw_step = span / target_count as f64;
    let magnitude = 10_f64.powf(raw_step.log10().floor());
    let residual = raw_step / magnitude;

    let nice = if residual <= 1.5 {
        1.0
    } else if residual <= 3.5 {
        2.0
    } else if residual <= 7.5 {
        5.0
    } else {
        10.0
    };

    nice * magnitude
}

/// The most times [`nice_linear_domain`] widens a domain before it stops.
/// A domain settles when widening it no longer changes the step; the cap bounds
/// the loop if a pair of ends never does, and is the cap d3's `scale.nice` puts
/// on its own.
const MAX_NICE_PASSES: usize = 10;

/// Round `x` outward to a multiple of `step`: up when `up`, else down.
///
/// A step is 1, 2 or 5 times a power of ten, so one below 1 is the reciprocal of
/// a whole number and its multiples are divided out of an integer rather than
/// built by repeated addition. A value already on a multiple is left there: the
/// quotient can land a few ulps off the whole number it should be, and rounding
/// that outward would move the end a whole step.
fn snap_to_step(x: f64, step: f64, up: bool) -> f64 {
    let inverse = (step < 1.0).then(|| (1.0 / step).round());
    let scaled = match inverse {
        Some(inverse) => x * inverse,
        None => x / step,
    };
    let nearest = scaled.round();
    let whole = if (scaled - nearest).abs() <= 1e-9 * nearest.abs().max(1.0) {
        nearest
    } else if up {
        scaled.ceil()
    } else {
        scaled.floor()
    };
    // `+ 0.0` turns a negative zero into zero, so an axis that starts at 0 does
    // not carry a sign.
    let snapped = match inverse {
        Some(inverse) => whole / inverse,
        None => whole * step,
    };
    snapped + 0.0
}

/// The linear domain `[min, max]` widened outward to round ends, as a plot's
/// `xNice` / `yNice` asks.
///
/// The ends are multiples of the step [`compute_linear_ticks`] draws its ticks
/// at for `target_count`, so each end of the axis is a tick the analyst can read
/// off: the top one is a number they can say aloud. Observable Plot rounds to
/// d3's default of ten ticks whatever the axis draws, and that step can differ
/// from the one the axis ticks at, which would leave an end between two ticks.
///
/// Widened until the step settles, so the result is a fixed point: asking again
/// of a domain this returned gives it back. That is what lets a domain a plot
/// pinned after rounding be rounded again on every later composition without
/// moving.
///
/// A span with no width, a count of zero and an end that is not a finite number
/// are returned as they came, for the reason [`compute_linear_ticks`] draws no
/// ticks on them.
pub(crate) fn nice_linear_domain(min: f64, max: f64, target_count: usize) -> (f64, f64) {
    if !min.is_finite() || !max.is_finite() || (max - min).abs() < f64::EPSILON || target_count == 0
    {
        return (min, max);
    }
    let (mut lo, mut hi) = (min, max);
    for _ in 0..MAX_NICE_PASSES {
        let step = nice_step(hi - lo, target_count);
        let (next_lo, next_hi) = (snap_to_step(lo, step, false), snap_to_step(hi, step, true));
        if next_lo == lo && next_hi == hi {
            break;
        }
        (lo, hi) = (next_lo, next_hi);
    }
    (lo, hi)
}

/// Format a number for tick labels: the text a number axis with no format
/// prints.
pub fn format_number(value: f64) -> String {
    let spec = if (value - value.round()).abs() < 1e-9 {
        ","
    } else {
        ",.1f"
    };
    let format = NumberFormat::parse(spec).expect("a grouping specifier parses");
    format.format(if spec == "," { value.round() } else { value })
}

/// Horizontal clearance a drawn tick label must keep from its neighbour's, in
/// pixels — [`labels_clear_horizontally`]'s threshold. Small on purpose: it is
/// not a design gap, it is the minimum that keeps two adjacent digits from
/// reading as one run of glyphs.
const LABEL_CLEARANCE: f64 = 4.0;

/// The vertical gap between a tick mark and a rotated label's near end, in
/// pixels — the rotation fallback in `render_x_axis` anchors the label's last
/// character here rather than at the horizontal band's baseline, since a
/// rotated run's own length is what needs the room a fixed baseline assumes a
/// horizontal one has.
const ROTATED_LABEL_GAP: f64 = 3.0;

/// The vertical room, in pixels, a rotated label's run has below the tick line
/// before it reaches whichever floor this axis actually reserves: the x-title
/// text's own top edge when `titled`, the tile's bottom edge otherwise.
///
/// Read off `layout` rather than assumed, because the floor is not a fixed
/// distance from the tile's bottom: `x_title_baseline` sits a FIXED offset
/// below `plot_y_end()` regardless of how large the margin is, so a titled
/// axis's room does not grow with the margin the way an untitled one's does —
/// see `the_axis_degrades_to_one_label_rather_than_clip_a_rotated_band_past_a_title`
/// (this module), which measures that floor rather than restating it.
fn rotated_label_room(layout: &ChartLayout, titled: bool) -> f64 {
    let near_end = layout.plot_y_end() + TICK_LENGTH + ROTATED_LABEL_GAP;
    let floor = if titled {
        x_title_baseline(layout) - f64::from(TITLE_SIZE) - TITLE_GAP
    } else {
        layout.height
    };
    (floor - near_end).max(0.0)
}

/// The horizontal centre a `width`-wide label drawn with `TextAnchor::Middle`
/// at `position` is nudged to so both its drawn edges stay inside the tile's
/// own `[0, tile_width]` span — [`ChartLayout::width`], the tile's full
/// extent, not the inset-adjusted x-range a mark's own scale places its ticks
/// in. A label draws in the tile's margin band below the plot area, so the
/// plot's inner range is the wrong bound to clamp against: a label near the
/// plot's own edge can already read as inside THAT narrower bound while its
/// glyphs still run past the tile the frame actually clips to — a real date
/// sliced at the tile's right edge at a real window width is what this
/// closes.
///
/// `None` when `width` on its own exceeds `tile_width`: no centre keeps both
/// edges inside a span narrower than the label itself, so the caller drops
/// the label rather than draw one that overflows regardless of where it is
/// placed — a single date wider than the whole tile, at the narrowest
/// widths the live layout still resolves a column tile to, is reachable and
/// is exactly this case. A dropped tick still draws its tick MARK
/// (`render_x_axis` draws marks independently of labels); only the text is
/// withheld.
///
/// A rotated label's footprint is [`LABEL_SIZE`] wide regardless of its text
/// length (its own glyph-height run turns crosswise on rotation), so
/// `render_x_axis`'s rotated branch calls this with that constant rather than
/// with a measured text width — same function, a different `width`.
fn contained_centre(position: f64, width: f64, tile_width: f64) -> Option<f64> {
    if width > tile_width {
        return None;
    }
    let half = width / 2.0;
    Some(position.clamp(half, tile_width - half))
}

/// Whether the labels in `ticks` — each centred (`TextAnchor::Middle`) at its
/// own tick's `position` at `size`, nudged by [`contained_centre`] to
/// `tile_width` the way `render_x_axis` actually draws them — clear
/// [`LABEL_CLEARANCE`] of their drawn neighbour's. A label that
/// [`contained_centre`] drops draws no pixel, so it clears trivially — it
/// cannot collide with a neighbour it shares no pixel with.
///
/// Sorted by drawn span start rather than read pairwise off `ticks`' own
/// order: the clamp can pull an end label in far enough that its nearest
/// drawn neighbour is no longer the tick next to it in `ticks`.
fn labels_clear_horizontally(ticks: &[&Tick], size: f32, tile_width: f64) -> bool {
    let mut spans: Vec<(f64, f64)> = ticks
        .iter()
        .filter_map(|t| {
            let width = measure_width(&t.label, size);
            let centre = contained_centre(t.position, width, tile_width)?;
            Some((centre - width / 2.0, centre + width / 2.0))
        })
        .collect();
    if spans.len() < 2 {
        return true;
    }
    spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    spans
        .windows(2)
        .all(|pair| pair[1].0 - pair[0].1 >= LABEL_CLEARANCE)
}

/// The widest evenly-strided subset of `ticks` whose labels clear each other
/// horizontally ([`labels_clear_horizontally`], itself bounded to
/// `tile_width`) at `size` — Observable Plot's own answer to a crowded axis:
/// try drawing each label, then try dropping alternating ones, then try a
/// wider stride still, and so on until a stride clears or the search has
/// narrowed to the two end ticks. `render_x_axis` rotates the full set
/// instead of drawing this candidate when even that pair collides AND there
/// is room to rotate into; it degrades past this candidate instead when there
/// is not — see [`rotated_label_room`].
pub(crate) fn thinned_x_ticks(ticks: &[Tick], size: f32, tile_width: f64) -> Vec<&Tick> {
    if ticks.len() < 2 {
        return ticks.iter().collect();
    }
    for stride in 1..ticks.len() {
        let subset: Vec<&Tick> = ticks.iter().step_by(stride).collect();
        if labels_clear_horizontally(&subset, size, tile_width) {
            return subset;
        }
    }
    vec![&ticks[0], &ticks[ticks.len() - 1]]
}

/// Horizontal axis tick label plan produced by [`plan_x_axis_labels`], shared
/// between built-in plot axes and explicit `axisX`/`axisFx` marks.
pub(crate) enum XTickLayout<'a> {
    /// Thinned horizontal labels, each paired with its clamped centre x.
    Horizontal(Vec<(&'a Tick, f64)>),
    /// Full tick set rotated a quarter turn, each paired with its clamped pivot x.
    Rotated(Vec<(&'a Tick, f64)>),
    /// Single degraded horizontal label (when rotation would not fit).
    Solo { tick: &'a Tick, centre: f64 },
    /// No label fits inside the tile width.
    Empty,
}

/// Choose horizontal thinning, rotated fallback, or single-label degradation for
/// x-axis tick labels inside `tile_width` with `rotation_room` pixels available.
pub(crate) fn plan_x_axis_labels<'a>(
    ticks: &'a [Tick],
    size: f32,
    tile_width: f64,
    rotation_room: f64,
) -> XTickLayout<'a> {
    if ticks.is_empty() {
        return XTickLayout::Empty;
    }
    let thinned = thinned_x_ticks(ticks, size, tile_width);
    if labels_clear_horizontally(&thinned, size, tile_width) {
        let placed = thinned
            .into_iter()
            .filter_map(|tick| {
                let width = measure_width(&tick.label, size);
                let centre = contained_centre(tick.position, width, tile_width)?;
                Some((tick, centre))
            })
            .collect();
        return XTickLayout::Horizontal(placed);
    }
    let widest = ticks
        .iter()
        .map(|t| measure_width(&t.label, size))
        .fold(0.0_f64, f64::max);
    if widest <= rotation_room {
        let placed = ticks
            .iter()
            .filter_map(|tick| {
                let pivot = contained_centre(tick.position, f64::from(size), tile_width)?;
                Some((tick, pivot))
            })
            .collect();
        return XTickLayout::Rotated(placed);
    }
    let solo = &ticks[0];
    let width = measure_width(&solo.label, size);
    match contained_centre(solo.position, width, tile_width) {
        Some(centre) => XTickLayout::Solo { tick: solo, centre },
        None => XTickLayout::Empty,
    }
}

/// Stroke an axis domain line and its tick marks through caller-supplied
/// callbacks so built-in axes and explicit `axis*` marks share one geometry path.
pub(crate) fn stroke_axis_and_ticks(
    scene: &mut Scene,
    axis_line: Line,
    tick_lines: impl IntoIterator<Item = Line>,
    mut draw_axis: impl FnMut(&mut Scene, &Line),
    mut draw_tick: impl FnMut(&mut Scene, &Line),
) {
    draw_axis(scene, &axis_line);
    for tick_line in tick_lines {
        draw_tick(scene, &tick_line);
    }
}

/// Render the x-axis into the scene. `title`, when `Some`, is drawn centred
/// below the tick-label band (the bottom margin has grown to make room).
///
/// A tick mark draws for each tick regardless of what its label does —
/// dropping one would misstate which values the axis carries. A tick label
/// draws thinned first (`thinned_x_ticks`, private to this module); when even
/// the sparsest horizontal set still collides, it rotates a quarter turn
/// ([`draw_text_rotated`]) IF `rotated_label_room` (private to this module)
/// says the run fits below the tick line, and degrades past the two end
/// labels to a single one
/// otherwise — a rotated run that does not fit reads as clipped digits under
/// the title rather than as an axis, which is worse than one label. This
/// module's tests pin these branches:
/// `thinning_keeps_labels_from_touching_at_various_widths`,
/// `rotation_is_the_fallback_when_thinning_cannot_clear_the_labels_and_there_is_room_to_rotate`
/// and
/// `the_axis_degrades_to_one_label_rather_than_clip_a_rotated_band_past_a_title`.
///
/// `contained_centre` (private to this module) additionally nudges a label
/// whose own drawn footprint would run past the tile's `[0, layout.width]`
/// span back inside it, or drops it when even nudging cannot fit it — applied
/// to the thinned candidate, the rotated band and the degraded single label
/// alike, so a branch above cannot hand back a rect the tile does not hold. A
/// real composed tile's own width is exercised one crate up, in the
/// brightfield-shell crate's dashboard_baseline.rs test suite, since this
/// crate carries no dependency on that composition;
/// `label_clearance_rejects_a_gap_narrower_than_the_minimum` (this module)
/// pins the neighbour-clearance floor the same nudge must not erase.
///
/// Returns the axis's [`AxisTargets`]: the title's text box, the strip the
/// labels drawn cover and the axis line's strip, each read off what this call
/// drew.
pub fn render_x_axis(
    scene: &mut Scene,
    layout: &ChartLayout,
    ticks: &[Tick],
    title: Option<&str>,
    ink: ChartInk,
) -> AxisTargets {
    render_x_axis_with_reserves(scene, layout, ticks, title, (0.0, 0.0), ink)
}

/// [`render_x_axis`] with `(left_reserve, right_reserve)` pixels kept clear at
/// the ends of the title row for out-of-range counts.
pub(crate) fn render_x_axis_with_reserves(
    scene: &mut Scene,
    layout: &ChartLayout,
    ticks: &[Tick],
    title: Option<&str>,
    title_reserves: (f64, f64),
    ink: ChartInk,
) -> AxisTargets {
    let drawn = render_x_axis_line(scene, layout, ticks, title.is_some(), ink);
    AxisTargets {
        title: render_x_title(scene, layout, title, title_reserves, ink),
        ..drawn
    }
}

/// The x axis's line, tick marks and tick labels, with no title: `titled` says
/// whether the caller draws one below them, which bounds how far a rotated
/// label may reach.
pub(crate) fn render_x_axis_line(
    scene: &mut Scene,
    layout: &ChartLayout,
    ticks: &[Tick],
    titled: bool,
    ink: ChartInk,
) -> AxisTargets {
    let y = layout.plot_y_end();
    let tile_width = layout.width;
    let stroke = kurbo::Stroke::new(1.0);
    let mut labels: Option<Rect> = None;
    // A horizontal run of tick text, centred on `centre`, that hangs from the
    // band's top edge (the tick marks' end).
    let horizontal = |labels: &mut Option<Rect>, centre: f64, width: f64| {
        cover(
            labels,
            Rect::new(
                centre - width / 2.0,
                y + TICK_LENGTH,
                centre + width / 2.0,
                y + TICK_LENGTH + f64::from(LABEL_SIZE) * (1.0 + DESCENT),
            ),
        );
    };

    // Axis line and tick marks, independent of which labels draw.
    let axis_line = Line::new(
        Point::new(layout.plot_x_start(), y),
        Point::new(layout.plot_x_end(), y),
    );
    let tick_lines = ticks.iter().map(|tick| {
        Line::new(
            Point::new(tick.position, y),
            Point::new(tick.position, y + TICK_LENGTH),
        )
    });
    stroke_axis_and_ticks(
        scene,
        axis_line,
        tick_lines,
        |s, line| s.stroke(&stroke, Affine::IDENTITY, ink.axis, None, line),
        |s, line| s.stroke(&stroke, Affine::IDENTITY, ink.tick, None, line),
    );

    // Tick labels: thin before rotating.
    match plan_x_axis_labels(
        ticks,
        LABEL_SIZE,
        tile_width,
        rotated_label_room(layout, titled),
    ) {
        XTickLayout::Horizontal(placed) => {
            for (tick, centre) in placed {
                let width = measure_width(&tick.label, LABEL_SIZE);
                draw_text(
                    scene,
                    &tick.label,
                    centre,
                    y + TICK_LENGTH + f64::from(LABEL_SIZE),
                    LABEL_SIZE,
                    ink.label,
                    TextAnchor::Middle,
                );
                if !tick.label.is_empty() {
                    horizontal(&mut labels, centre, width);
                }
            }
        }
        XTickLayout::Rotated(placed) => {
            for (tick, pivot) in placed {
                draw_text_rotated(
                    scene,
                    &tick.label,
                    pivot,
                    y + TICK_LENGTH + ROTATED_LABEL_GAP,
                    LABEL_SIZE,
                    ink.label,
                    TextAnchor::End,
                );
                if !tick.label.is_empty() {
                    // The run reads upward from its pivot, ascent to the
                    // pivot's left and descent to its right.
                    let near = y + TICK_LENGTH + ROTATED_LABEL_GAP;
                    cover(
                        &mut labels,
                        Rect::new(
                            pivot - f64::from(LABEL_SIZE),
                            near,
                            pivot + f64::from(LABEL_SIZE) * DESCENT,
                            near + measure_width(&tick.label, LABEL_SIZE),
                        ),
                    );
                }
            }
        }
        XTickLayout::Solo { tick: solo, centre } => {
            let width = measure_width(&solo.label, LABEL_SIZE);
            draw_text(
                scene,
                &solo.label,
                centre,
                y + TICK_LENGTH + f64::from(LABEL_SIZE),
                LABEL_SIZE,
                ink.label,
                TextAnchor::Middle,
            );
            if !solo.label.is_empty() {
                horizontal(&mut labels, centre, width);
            }
        }
        XTickLayout::Empty => {}
    }

    AxisTargets {
        title: None,
        labels,
        line: Rect::new(
            layout.plot_x_start(),
            y - LINE_REACH,
            layout.plot_x_end(),
            y + TICK_LENGTH,
        ),
    }
}

/// The x axis's title, centred below the tick-label band of `layout`'s plot
/// area and bounded away from any out-of-range counts sharing its baseline.
/// Returns the box it was drawn in.
pub(crate) fn render_x_title(
    scene: &mut Scene,
    layout: &ChartLayout,
    title: Option<&str>,
    reserves: (f64, f64),
    ink: ChartInk,
) -> Option<Rect> {
    let (drawn_title, centre, width) = fit_axis_title(
        title?,
        layout.plot_x_start(),
        layout.plot_x_end(),
        (0.0, layout.width),
        reserves,
    )?;
    let baseline = x_title_baseline(layout);
    draw_text(
        scene,
        &drawn_title,
        centre,
        baseline,
        TITLE_SIZE,
        ink.title,
        TextAnchor::Middle,
    );
    let half = width / 2.0;
    Some(Rect::new(
        centre - half,
        baseline - f64::from(TITLE_SIZE),
        centre + half,
        baseline + f64::from(TITLE_SIZE) * DESCENT,
    ))
}

/// Render the y-axis into the scene. `title`, when `Some`, is drawn rotated a
/// quarter-turn up the (grown) left margin, left of the tick labels.
///
/// Returns the axis's [`AxisTargets`], read off what this call drew.
pub fn render_y_axis(
    scene: &mut Scene,
    layout: &ChartLayout,
    ticks: &[Tick],
    title: Option<&str>,
    ink: ChartInk,
) -> AxisTargets {
    render_y_axis_with_reserves(scene, layout, ticks, title, (0.0, 0.0), false, ink)
}

/// One y-axis tick label planned for drawing, with its exact font size and
/// plot-local bounding box.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawnYTickLabel {
    /// Text drawn (possibly ellipsized on category band axes).
    pub label: String,
    /// Right-aligned anchor x coordinate.
    pub right: f64,
    /// Text baseline y coordinate.
    pub baseline: f64,
    /// Font size used for this axis's labels.
    pub size: f32,
    /// Plot-local bounding box covering ascent and descent.
    pub rect: Rect,
}

/// Plan the y-axis tick labels for `ticks`, scaling the font size down smoothly
/// (to `MIN_Y_LABEL_SIZE`) when adjacent tick bands are tighter than the
/// default [`LABEL_SIZE`] height, and skipping any label that would still
/// intersect a previously placed label vertically.
///
/// Shared by [`render_y_axis`] and layout-inspection callers so reported
/// bounding boxes match the rendered glyphs.
#[must_use]
pub fn plan_y_axis_labels(
    layout: &ChartLayout,
    ticks: &[Tick],
    has_title: bool,
    ellipsize_labels: bool,
) -> Vec<DrawnYTickLabel> {
    let right = layout.plot_x_start() - TICK_LENGTH - 3.0;
    let label_left_bound = if has_title { y_title_right_edge() } else { 2.0 };
    plan_y_axis_labels_at(ticks, right, label_left_bound, LABEL_SIZE, ellipsize_labels)
}

/// Parameterised vertical tick-label planner shared by [`plan_y_axis_labels`]
/// and explicit `axisY`/`axisFy` marks.
pub(crate) fn plan_y_axis_labels_at(
    ticks: &[Tick],
    anchor_x: f64,
    label_left_bound: f64,
    base_size: f32,
    ellipsize_labels: bool,
) -> Vec<DrawnYTickLabel> {
    let mut positions: Vec<f64> = ticks.iter().map(|t| t.position).collect();
    positions.sort_by(f64::total_cmp);
    let min_step = positions
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .filter(|&d| d.is_finite() && d > 0.0)
        .fold(f64::INFINITY, f64::min);

    let full_height = f64::from(base_size) * (1.0 + DESCENT);
    let label_size = if min_step >= full_height {
        base_size
    } else {
        (((min_step - 0.5).max(0.0)) / (1.0 + DESCENT)).clamp(
            f64::from(MIN_Y_LABEL_SIZE.min(base_size)),
            f64::from(base_size),
        ) as f32
    };

    let mut placed: Vec<DrawnYTickLabel> = Vec::with_capacity(ticks.len());
    for tick in ticks {
        let baseline = tick.position + f64::from(label_size) / 3.0;
        let Some((drawn_label, label_width)) = (if ellipsize_labels {
            ellipsize(&tick.label, (anchor_x - label_left_bound).max(0.0), |s| {
                measure_width(s, label_size)
            })
        } else if tick.label.is_empty() {
            None
        } else {
            Some((tick.label.clone(), measure_width(&tick.label, label_size)))
        }) else {
            continue;
        };
        let rect = Rect::new(
            anchor_x - label_width,
            baseline - f64::from(label_size),
            anchor_x,
            baseline + f64::from(label_size) * DESCENT,
        );
        let overlaps = placed
            .iter()
            .any(|other| other.rect.y0 < rect.y1 && rect.y0 < other.rect.y1);
        if overlaps {
            continue;
        }
        placed.push(DrawnYTickLabel {
            label: drawn_label,
            right: anchor_x,
            baseline,
            size: label_size,
            rect,
        });
    }
    placed
}

/// Title and tick-label options for [`render_y_axis_with_options`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct YAxisOptions<'a> {
    pub title: Option<&'a str>,
    pub title_reserves: (f64, f64),
    pub title_bounds: (f64, f64),
    pub ellipsize_labels: bool,
}

/// [`render_y_axis`] with `(top_reserve, bottom_reserve)` pixels kept clear at
/// the ends of the title column for out-of-range counts. When
/// `ellipsize_labels` is true (category band axes), tick labels that would
/// overflow the left margin or collide with the y-axis title are cut short with
/// an ellipsis; continuous and formatted numeric/date axes pass `false` so
/// values never lose magnitude or units.
pub(crate) fn render_y_axis_with_reserves(
    scene: &mut Scene,
    layout: &ChartLayout,
    ticks: &[Tick],
    title: Option<&str>,
    title_reserves: (f64, f64),
    ellipsize_labels: bool,
    ink: ChartInk,
) -> AxisTargets {
    render_y_axis_with_options(
        scene,
        layout,
        ticks,
        YAxisOptions {
            title,
            title_reserves,
            title_bounds: (0.0, layout.height),
            ellipsize_labels,
        },
        ink,
    )
}

/// Render the y-axis with explicit outer title bounds so the rotated y-axis
/// title clears any plot heading above and any colliding x-axis title or
/// sampling notice below.
pub(crate) fn render_y_axis_with_options(
    scene: &mut Scene,
    layout: &ChartLayout,
    ticks: &[Tick],
    opts: YAxisOptions<'_>,
    ink: ChartInk,
) -> AxisTargets {
    let titled = opts.title.is_some();
    let drawn = render_y_axis_line(scene, layout, ticks, titled, opts.ellipsize_labels, ink);
    AxisTargets {
        title: render_y_title(
            scene,
            layout,
            opts.title,
            opts.title_reserves,
            opts.title_bounds,
            ink,
        ),
        ..drawn
    }
}

/// The y axis's line, tick marks and tick labels, with no title: `titled` says
/// whether the caller draws one at their left, which bounds how far left a
/// label may reach.
pub(crate) fn render_y_axis_line(
    scene: &mut Scene,
    layout: &ChartLayout,
    ticks: &[Tick],
    titled: bool,
    ellipsize_labels: bool,
    ink: ChartInk,
) -> AxisTargets {
    let x = layout.plot_x_start();
    let stroke = kurbo::Stroke::new(1.0);
    let mut labels: Option<Rect> = None;

    // Axis line and tick marks for every tick.
    let axis_line = Line::new(
        Point::new(x, layout.plot_y_start()),
        Point::new(x, layout.plot_y_end()),
    );
    let tick_lines = ticks.iter().map(|tick| {
        Line::new(
            Point::new(x - TICK_LENGTH, tick.position),
            Point::new(x, tick.position),
        )
    });
    stroke_axis_and_ticks(
        scene,
        axis_line,
        tick_lines,
        |s, line| s.stroke(&stroke, Affine::IDENTITY, ink.axis, None, line),
        |s, line| s.stroke(&stroke, Affine::IDENTITY, ink.tick, None, line),
    );

    // Tick labels, right-aligned in the left margin, vertically scaled/thinned
    // so adjacent category labels never stack onto one another.
    for drawn in plan_y_axis_labels(layout, ticks, titled, ellipsize_labels) {
        draw_text(
            scene,
            &drawn.label,
            drawn.right,
            drawn.baseline,
            drawn.size,
            ink.label,
            TextAnchor::End,
        );
        cover(&mut labels, drawn.rect);
    }

    AxisTargets {
        title: None,
        labels,
        line: Rect::new(
            x - TICK_LENGTH - 3.0,
            layout.plot_y_start(),
            x + LINE_REACH,
            layout.plot_y_end(),
        ),
    }
}

/// The y axis's title, rotated bottom-to-top and centred on `layout`'s plot
/// height, inside `bounds` and clear of `reserves`: plot headings, x-axis
/// chrome and out-of-range counts. Returns the box it was drawn in.
pub(crate) fn render_y_title(
    scene: &mut Scene,
    layout: &ChartLayout,
    title: Option<&str>,
    reserves: (f64, f64),
    bounds: (f64, f64),
    ink: ChartInk,
) -> Option<Rect> {
    let (drawn_title, centre, width) = fit_axis_title(
        title?,
        layout.plot_y_start(),
        layout.plot_y_end(),
        bounds,
        reserves,
    )?;
    draw_text_rotated(
        scene,
        &drawn_title,
        Y_TITLE_X,
        centre,
        TITLE_SIZE,
        ink.title,
        TextAnchor::Middle,
    );
    // The run reads upward from its pivot: ascent to the pivot's left,
    // descent to its right, the run centred on the plot's height.
    let half = width / 2.0;
    Some(Rect::new(
        Y_TITLE_X - f64::from(TITLE_SIZE),
        centre - half,
        Y_TITLE_X + f64::from(TITLE_SIZE) * DESCENT,
        centre + half,
    ))
}

/// Fit an axis title into `[plot_start + start_reserve, plot_end - end_reserve]`
/// (clamped within `outer_bounds = (outer_min, outer_max)`), or into
/// `outer_bounds` when both reserves are zero and the centred title would
/// otherwise cross either outer bound.
///
/// With both reserves zero and the title fitting inside `[outer_min, outer_max]`,
/// returns the full title centred on the plot so axes clear of headings and
/// counts draw byte-identically to before. When either end reserves space for
/// an out-of-range count, or when the title would cross `outer_min` (e.g. a
/// plot headline) or `outer_max` (tile edge or bottom chrome), the title keeps
/// the plot's centre whenever it clears both bounds, shifts inside the clear
/// span when one end crowds it, truncates with an ellipsis when the full string
/// exceeds the clear span, or returns `None` when not even an ellipsis fits.
pub(crate) fn fit_axis_title(
    title: &str,
    plot_start: f64,
    plot_end: f64,
    (outer_min, outer_max): (f64, f64),
    (start_reserve, end_reserve): (f64, f64),
) -> Option<(String, f64, f64)> {
    if title.is_empty() {
        return None;
    }
    let plot_centre = (plot_start + plot_end) / 2.0;
    let full = measure_width(title, TITLE_SIZE);
    let (lo, hi) = if start_reserve == 0.0 && end_reserve == 0.0 {
        let half = full / 2.0;
        if !outer_min.is_finite()
            || !outer_max.is_finite()
            || (outer_min == 0.0 && outer_max <= 0.0)
        {
            return Some((title.to_string(), plot_centre, full));
        }
        if outer_max <= outer_min {
            return None;
        }
        if plot_centre - half >= outer_min && plot_centre + half <= outer_max {
            return Some((title.to_string(), plot_centre, full));
        }
        let lo = if outer_min > 0.0 {
            outer_min
        } else {
            2.0_f64.min(outer_max / 2.0)
        };
        let hi = (outer_max - 2.0).max(lo);
        (lo, hi)
    } else {
        let mut lo = plot_start + start_reserve;
        let mut hi = plot_end - end_reserve;
        if outer_min.is_finite() && outer_min > 0.0 {
            lo = lo.max(outer_min);
        }
        if outer_max.is_finite() && outer_max > 0.0 {
            hi = hi.min(outer_max);
        }
        (lo, hi)
    };
    let avail = (hi - lo).max(0.0);
    if full <= avail {
        let half = full / 2.0;
        let centre = if plot_centre - half >= lo && plot_centre + half <= hi {
            plot_centre
        } else {
            plot_centre.clamp(lo + half, hi - half)
        };
        return Some((title.to_string(), centre, full));
    }
    let (candidate, width) = ellipsize(title, avail, |s| measure_width(s, TITLE_SIZE))?;
    Some((candidate, (lo + hi) / 2.0, width))
}

/// Draw a map's graticule labels where a cartesian plot's tick labels sit: the
/// `meridians` below the plot area on the x-axis labels' baseline, the
/// `parallels` right-aligned in the left margin on the y-axis labels' — the
/// same size, the same offsets and [`ChartInk::label`], so a projected plot
/// reads its coordinates the way the axes it replaced did. Each tick's
/// `position` is where its line meets that edge
/// ([`crate::mark::PlotGraticule::edge_ticks`]).
///
/// No axis line and no tick marks: the lines themselves reach the edge, so a
/// tick mark would restate one and an axis line would frame two sides of four.
///
/// A label that would crowd the one drawn before it — within
/// [`LABEL_CLEARANCE`] along the edge — is skipped, and a meridian label is
/// nudged inside the tile by `contained_centre`, as a tick label is.
pub(crate) fn render_graticule_labels(
    scene: &mut Scene,
    layout: &ChartLayout,
    meridians: &[Tick],
    parallels: &[Tick],
    ink: ChartInk,
) {
    fn by_position(ticks: &[Tick]) -> Vec<&Tick> {
        let mut sorted: Vec<&Tick> = ticks.iter().collect();
        sorted.sort_by(|a, b| a.position.total_cmp(&b.position));
        sorted
    }

    let baseline = layout.plot_y_end() + TICK_LENGTH + f64::from(LABEL_SIZE);
    let mut drawn_to = f64::NEG_INFINITY;
    for tick in by_position(meridians) {
        let width = measure_width(&tick.label, LABEL_SIZE);
        let Some(centre) = contained_centre(tick.position, width, layout.width) else {
            continue;
        };
        if centre - width / 2.0 < drawn_to + LABEL_CLEARANCE {
            continue;
        }
        drawn_to = centre + width / 2.0;
        draw_text(
            scene,
            &tick.label,
            centre,
            baseline,
            LABEL_SIZE,
            ink.label,
            TextAnchor::Middle,
        );
    }

    let x = layout.plot_x_start() - TICK_LENGTH - 3.0;
    let mut drawn_to = f64::NEG_INFINITY;
    for tick in by_position(parallels) {
        if tick.position < drawn_to + LABEL_CLEARANCE {
            continue;
        }
        drawn_to = tick.position + f64::from(LABEL_SIZE);
        draw_text(
            scene,
            &tick.label,
            x,
            tick.position + f64::from(LABEL_SIZE) / 3.0,
            LABEL_SIZE,
            ink.label,
            TextAnchor::End,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no format the axis groups thousands as Plot's default does, so a
    /// chart that puts a year on a number axis names `d` to keep it whole.
    #[test]
    fn default_numbers_group_thousands() {
        assert_eq!(format_number(2024.0), "2,024");
        assert_eq!(format_number(12000.0), "12,000");
        assert_eq!(format_number(1234.5), "1,234.5");
        assert_eq!(format_number(-1500.0), "\u{2212}1,500");
        assert_eq!(format_number(999.0), "999");
    }

    /// A title that fits is set at the heading size on one line; a wider one
    /// wraps to two lines at the heading size, and only one too wide for two
    /// lines is set smaller, never below an axis title.
    #[test]
    fn a_long_heading_wraps_to_two_lines_at_the_heading_size() {
        let title = "Per-capita CO2 since 1990, G7 countries vs China and India";
        let short = heading_lines("Fruit", 400.0);
        assert_eq!(short.lines, ["Fruit"]);
        assert_eq!(short.size, HEADING_SIZE);

        let wide = measure_heading_width(title, HEADING_SIZE);
        let wrapped = heading_lines(title, wide * 0.7);
        assert_eq!(wrapped.size, HEADING_SIZE, "{wrapped:?}");
        assert_eq!(wrapped.lines.len(), 2, "{wrapped:?}");
        assert_eq!(wrapped.lines.join(" "), title);
        for line in &wrapped.lines {
            assert!(
                measure_heading_width(line, HEADING_SIZE) <= wide * 0.7,
                "{line}"
            );
        }

        let short_box = plot_title_box("Fruit", 400.0);
        let wrapped_box = plot_title_box(title, wide * 0.7);
        assert!(
            wrapped_box.y1 > short_box.y1 + HEADING_LINE_HEIGHT - 1.0,
            "wrapped box ({wrapped_box:?}) should grow by one line height over single-line ({short_box:?})"
        );
        assert!(
            wrapped_box.x1 > short_box.x1 && wrapped_box.x1 <= wide * 0.7,
            "wrapped box width ({}) should fit within wrap width {}",
            wrapped_box.x1,
            wide * 0.7
        );

        // Too narrow for two lines at the heading size: set smaller.
        let squeezed = heading_lines(title, wide * 0.3);
        assert!(squeezed.size < HEADING_SIZE, "{squeezed:?}");
        assert!(squeezed.size >= TITLE_SIZE);
    }
    use crate::layout::{ChartLayout, Insets, Margins};
    use crate::scale::Scale;

    #[test]
    fn linear_scale_ticks_stay_within_range_and_are_labelled() {
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        let ticks = compute_ticks(&scale, 5);
        assert!(!ticks.is_empty(), "should produce ticks");
        // All tick positions should be within the range.
        for tick in &ticks {
            assert!(
                tick.position >= 40.0 - 0.1,
                "tick at {:.1} below range start",
                tick.position
            );
            assert!(
                tick.position <= 600.0 + 0.1,
                "tick at {:.1} above range end",
                tick.position
            );
        }
        // Labels should be numeric strings.
        for tick in &ticks {
            assert!(!tick.label.is_empty(), "tick should have a label");
        }
    }

    #[test]
    fn band_scale_yields_one_ordered_tick_per_category() {
        let scale = Scale::Band {
            categories: vec!["a".to_string(), "b".to_string(), "c".to_string()],
            range_start: 40.0,
            range_end: 600.0,
            padding: 0.1,
            spacing: None,
        };
        let ticks = compute_ticks(&scale, 3);
        assert_eq!(ticks.len(), 3, "should produce one tick per category");
        assert_eq!(ticks[0].label, "a");
        assert_eq!(ticks[1].label, "b");
        assert_eq!(ticks[2].label, "c");
        // Positions should be in order.
        assert!(ticks[0].position < ticks[1].position);
        assert!(ticks[1].position < ticks[2].position);
    }

    /// **A log axis spanning less than two decades is still labelled**, at
    /// 1, 2 and 5 of each decade it touches.
    ///
    /// Two domains, because the short case has two shapes: `[2, 50]` holds one
    /// power of ten (10), and `[3, 8]` holds none. Read as decades alone the
    /// first is one label and the second is an empty axis — a tile whose
    /// column spans a narrow positive range, thrown to log, would draw no
    /// numbers at all.
    #[test]
    fn a_log_axis_under_two_decades_is_labelled_at_one_two_and_five() {
        let log = |min, max| Scale::Log {
            domain_min: min,
            domain_max: max,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        let labels = |scale: &Scale| -> Vec<String> {
            compute_ticks(scale, 10)
                .into_iter()
                .map(|tick| tick.label)
                .collect()
        };
        assert_eq!(
            labels(&log(2.0, 50.0)),
            ["2", "5", "10", "20", "50"],
            "[2, 50] is one decade and a half: 2, 5, 10, 20 and 50 lie inside it"
        );
        assert_eq!(
            labels(&log(3.0, 8.0)),
            ["5"],
            "[3, 8] holds no power of ten, and 5 is the one 1-2-5 step inside it"
        );
    }

    /// A number axis's tick text under a plot's format, from the step its ticks
    /// are drawn at: the same two axes d3-scale's `tickFormat` is given in its
    /// own tests of the rule.
    fn labels_under(scale: &Scale, spec: Option<&str>) -> Vec<String> {
        let format =
            spec.map(|s| AxisFormat::Number(NumberFormat::parse(s).expect("a number format")));
        compute_ticks_formatted(scale, 5, format.as_ref())
            .into_iter()
            .map(|tick| tick.label)
            .collect()
    }

    fn linear(min: f64, max: f64) -> Scale {
        Scale::Linear {
            domain_min: min,
            domain_max: max,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        }
    }

    /// **The top tick's text is the text of the largest tick the axis draws, not
    /// of the domain's end**: a domain to 5,565 stops its ticks at 5,000, and the
    /// sample reads that tick under the format, with no format, and reads nothing
    /// for a format of the wrong kind or an axis of names.
    #[test]
    fn the_top_tick_text_is_the_largest_drawn_tick_under_the_format() {
        let scale = linear(0.0, 5565.0);
        let number = |s: &str| AxisFormat::Number(NumberFormat::parse(s).expect("a number format"));
        let drawn = labels_under(&scale, Some("%"));
        assert_eq!(
            top_tick_text(&scale, 5, Some(&number("%"))).as_deref(),
            drawn.last().map(String::as_str),
            "the sample is the last tick the axis draws under percent"
        );
        assert_eq!(
            top_tick_text(&scale, 5, Some(&number(",f"))).as_deref(),
            Some("5,000"),
            "the top tick is 5,000, below the domain's end of 5,565"
        );
        assert_eq!(
            top_tick_text(&scale, 5, None).as_deref(),
            compute_ticks_formatted(&scale, 5, None)
                .last()
                .map(|t| t.label.as_str()),
            "with no format the sample is the axis's own text"
        );
        let date = AxisFormat::Date(DateFormat::parse("%b").expect("a date format"));
        assert_eq!(
            top_tick_text(&scale, 5, Some(&date)),
            None,
            "a date format on a number axis is dropped"
        );
        let names = Scale::Band {
            categories: vec!["a".into(), "b".into()],
            range_start: 0.0,
            range_end: 100.0,
            padding: 0.1,
            spacing: None,
        };
        assert_eq!(
            top_tick_text(&names, 5, Some(&number(",f"))),
            None,
            "names carry no number text"
        );
    }

    /// With no precision named, the precision follows the tick step. An
    /// SI axis shares the one prefix its larger end takes, so its zero reads
    /// `0.0k` and not `0`.
    #[test]
    fn a_format_with_no_precision_follows_the_ticks_own_step() {
        assert_eq!(
            labels_under(&linear(0.0, 2000.0), Some("s")),
            ["0.0k", "0.5k", "1.0k", "1.5k", "2.0k"]
        );
        assert_eq!(
            labels_under(&linear(0.0, 1.0), Some("%")),
            ["0%", "20%", "40%", "60%", "80%", "100%"]
        );
        // The same format over a wider step reads fewer decimals.
        assert_eq!(
            labels_under(&linear(0.0, 100.0), Some("+f")),
            ["+0", "+20", "+40", "+60", "+80", "+100"]
        );
    }

    /// A format that names its precision prints each value as d3-format
    /// does, whatever the step. The one exception is an SI axis, which keeps
    /// the analyst's decimals and still shares the prefix of its largest tick.
    #[test]
    fn a_format_with_a_precision_prints_each_tick_as_written() {
        assert_eq!(
            labels_under(&linear(0.0, 2_000_000.0), Some(".2s")),
            ["0.00M", "0.50M", "1.00M", "1.50M", "2.00M"]
        );
        assert_eq!(
            labels_under(&linear(0.0, 2_000_000.0), Some(",d")),
            ["0", "500,000", "1,000,000", "1,500,000", "2,000,000"]
        );
        assert_eq!(
            labels_under(&linear(0.0, 1.0), Some(".0%")),
            ["0%", "20%", "40%", "60%", "80%", "100%"]
        );
    }

    /// A whole-number format over a range narrow enough to step by fractions
    /// carries the decimals the step needs, so no two ticks read alike, and a
    /// tick on a whole number still prints as one.
    #[test]
    fn a_whole_number_format_over_a_narrow_range_repeats_no_label() {
        assert_eq!(
            labels_under(&linear(1000.0, 1002.0), Some(",d")),
            ["1,000", "1,000.5", "1,001", "1,001.5", "1,002"]
        );
        assert_eq!(
            labels_under(&linear(2020.0, 2021.0), Some("d")),
            ["2020", "2020.2", "2020.4", "2020.6", "2020.8", "2021"]
        );
        // d3-format ignores a precision on `d`, so one does not bring the
        // repeats back.
        assert_eq!(
            labels_under(&linear(0.0, 2.0), Some(".0d")),
            ["0", "0.5", "1", "1.5", "2"]
        );
        // A step of one or more leaves the format as written.
        assert_eq!(
            labels_under(&linear(1000.0, 1005.0), Some(",d")),
            ["1,000", "1,001", "1,002", "1,003", "1,004", "1,005"]
        );
    }

    /// With no format a tick groups thousands and carries as many decimals as
    /// the step needs, trimming trailing zeros: for coarse steps (`>= 0.1`) that
    /// agrees with `format_number`, and for fine steps below `0.1` adjacent
    /// ticks keep distinct labels instead of rounding to one decimal place.
    #[test]
    fn no_format_draws_the_text_format_number_prints() {
        for scale in [linear(0.0, 2000.0), linear(0.0, 1.0), linear(-3.0, 4.0)] {
            for tick in compute_ticks_formatted(&scale, 5, None) {
                assert_eq!(
                    tick.label,
                    format_number(tick.value),
                    "for steps >= 0.1 an unformatted tick agrees with `format_number`"
                );
            }
        }
        assert_eq!(
            labels_under(&linear(0.0, 1.0), None),
            ["0", "0.2", "0.4", "0.6", "0.8", "1"]
        );
    }

    /// Fine linear steps below `0.1` keep enough decimals that no two ticks
    /// share a label, trimming trailing zeros so multiples of `0.1` stay short.
    #[test]
    fn fine_steps_below_a_tenth_keep_distinct_tick_labels() {
        assert_eq!(
            labels_under(&linear(0.0, 0.25), None),
            ["0", "0.05", "0.1", "0.15", "0.2", "0.25"]
        );
        assert_eq!(
            labels_under(&linear(0.0, 0.08), None),
            ["0", "0.02", "0.04", "0.06", "0.08"]
        );
        assert_eq!(
            labels_under(&linear(0.0, 0.005), None),
            ["0", "0.001", "0.002", "0.003", "0.004", "0.005"]
        );
        assert_eq!(
            labels_under(&linear(-0.06, 0.06), None),
            [
                "\u{2212}0.06",
                "\u{2212}0.04",
                "\u{2212}0.02",
                "0",
                "0.02",
                "0.04",
                "0.06"
            ]
        );
        let fine_log = Scale::Log {
            domain_min: 0.001,
            domain_max: 1.0,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        assert_eq!(labels_under(&fine_log, None), ["0.001", "0.01", "0.1", "1"]);
    }

    /// A log or symlog axis sits on decades, not on a step, so each decade
    /// prints as the format says with its zeros trimmed, and a negative decade
    /// leads with the minus sign d3-format prints.
    #[test]
    fn a_log_or_symlog_axis_prints_each_decade_under_the_format() {
        let log = Scale::Log {
            domain_min: 1.0,
            domain_max: 10_000.0,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        assert_eq!(
            labels_under(&log, Some("s")),
            ["1", "10", "100", "1k", "10k"]
        );
        assert_eq!(
            labels_under(&log, Some(".1f")),
            ["1.0", "10.0", "100.0", "1000.0", "10000.0"]
        );
        let symlog = Scale::Symlog {
            domain_min: -100.0,
            domain_max: 100.0,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        assert_eq!(
            labels_under(&symlog, Some("d")),
            [
                "\u{2212}100",
                "\u{2212}10",
                "\u{2212}1",
                "0",
                "1",
                "10",
                "100"
            ]
        );
        let utc_symlog = Scale::Symlog {
            domain_min: -12.0,
            domain_max: 14.0,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        for spec in [
            None,
            Some(",~f"),
            Some(",d"),
            Some("d"),
            Some("~f"),
            Some("~s"),
        ] {
            assert_eq!(
                labels_under(&utc_symlog, spec),
                ["\u{2212}10", "\u{2212}1", "0", "1", "10"],
                "symlog over [-12, 14] with {spec:?}"
            );
        }
        for spec in [
            None,
            Some(",~f"),
            Some(",d"),
            Some("d"),
            Some("~f"),
            Some("~s"),
        ] {
            assert_eq!(
                labels_under(&linear(-12.0, 14.0), spec),
                ["\u{2212}10", "\u{2212}5", "0", "5", "10"],
                "linear over [-12, 14] with {spec:?}"
            );
        }
    }

    /// A band axis prints its categories and a time axis its seconds, whatever
    /// number format the plot names: neither is a number axis. (The plot is told
    /// so: [`tick_format_crosses_axis`] names a number format on a time axis, and
    /// [`tick_format_applies`] a format of either kind on a band of names.)
    #[test]
    fn a_band_or_time_axis_ignores_a_number_format() {
        let band = Scale::Band {
            categories: vec!["a".to_string(), "b".to_string()],
            range_start: 40.0,
            range_end: 600.0,
            padding: 0.1,
            spacing: None,
        };
        assert_eq!(labels_under(&band, Some("s")), ["a", "b"]);
        let time = Scale::Time {
            domain_min_us: 1_000_000,
            domain_max_us: 4_000_000,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        assert_eq!(labels_under(&time, Some("s")), labels_under(&time, None));
    }

    fn band(categories: &[&str]) -> Scale {
        Scale::Band {
            categories: categories.iter().map(|c| (*c).to_string()).collect(),
            range_start: 40.0,
            range_end: 600.0,
            padding: 0.1,
            spacing: None,
        }
    }

    fn date(spec: &str) -> AxisFormat {
        AxisFormat::Date(DateFormat::parse(spec).expect("a date format"))
    }

    /// A date format prints a time axis's instants and a band of days, in UTC, at
    /// the ticks the axis already had; a band of names, or of days with one name
    /// among them, prints its categories as it did.
    #[test]
    fn a_date_format_prints_a_time_axis_and_a_band_of_days_and_leaves_names_alone() {
        // 2024-03-01T14:00:00Z to 14:10:00Z, in microseconds.
        let start = 1_709_301_600_000_000_i64;
        let time = Scale::Time {
            domain_min_us: start,
            domain_max_us: start + 600_000_000,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        let format = date("%H:%M");
        let drawn = compute_ticks_formatted(&time, 5, Some(&format));
        let bare = compute_ticks_formatted(&time, 5, None);
        assert_eq!(
            drawn.iter().map(|t| t.position).collect::<Vec<_>>(),
            bare.iter().map(|t| t.position).collect::<Vec<_>>(),
            "a format changes the text and never the place"
        );
        assert!(
            drawn.iter().any(|t| t.label == "14:05"),
            "{:?}",
            drawn.iter().map(|t| &t.label).collect::<Vec<_>>()
        );

        let days = band(&["2024-03-01", "2024-04-01"]);
        let month = date("%b");
        let labels = |scale: &Scale, format: Option<&AxisFormat>| -> Vec<String> {
            compute_ticks_formatted(scale, 5, format)
                .into_iter()
                .map(|t| t.label)
                .collect()
        };
        assert_eq!(labels(&days, Some(&month)), ["Mar", "Apr"]);
        assert_eq!(labels(&days, None), ["2024-03-01", "2024-04-01"]);

        let names = band(&["north", "south"]);
        assert_eq!(labels(&names, Some(&month)), ["north", "south"]);
        let mixed = band(&["2024-03-01", "south"]);
        assert_eq!(
            labels(&mixed, Some(&month)),
            ["2024-03-01", "south"],
            "one name among the days makes it a band of names, not a half-formatted one"
        );
    }

    /// A band whose categories are all whole numbers is a number axis for its
    /// text: `d` prints a year without the thousands separator an unformatted
    /// number axis would group, and the ticks stay where they were. With no
    /// format its categories print as spelled (`2024`, not `2,024`).
    #[test]
    fn whole_number_band_is_a_number_axis() {
        let years = band(&["2019", "2020", "2024"]);
        assert_eq!(axis_kind(&years), Some(AxisKind::Number));
        assert!(tick_format_applies(&years));
        assert_eq!(labels_under(&years, Some("d")), ["2019", "2020", "2024"]);
        assert_eq!(
            labels_under(&years, Some(",d")),
            ["2,019", "2,020", "2,024"]
        );
        assert_eq!(
            labels_under(&years, Some(".1f")),
            ["2019.0", "2020.0", "2024.0"]
        );
        assert_eq!(labels_under(&years, None), ["2019", "2020", "2024"]);
        assert_eq!(
            compute_ticks_formatted(&years, 5, None)
                .iter()
                .map(|t| t.position)
                .collect::<Vec<_>>(),
            compute_ticks_formatted(&years, 5, Some(&number_format(",d")))
                .iter()
                .map(|t| t.position)
                .collect::<Vec<_>>(),
            "a format changes the text and never the place"
        );
        assert!(tick_format_crosses_axis(&years, &date("%b")));
        assert!(!tick_format_crosses_axis(&years, &number_format("d")));

        let negative = band(&["-5", "0", "12"]);
        assert_eq!(axis_kind(&negative), Some(AxisKind::Number));
    }

    fn number_format(spec: &str) -> AxisFormat {
        AxisFormat::Number(NumberFormat::parse(spec).expect("a number format"))
    }

    /// One name among the numbers makes it a band of names, as one among days
    /// does, and text that only parses as a number is a name: an identifier with
    /// a leading zero, a signed spelling and an empty string are not rewritten.
    #[test]
    fn mixed_band_is_still_names() {
        for categories in [
            &["2019", "n/a"][..],
            &["02134", "10001"],
            &["007", "8"],
            &["+7", "8"],
            &["1.5", "2"],
            &["", "2"],
            &["-0", "1"],
            &[],
        ] {
            let scale = band(categories);
            assert_eq!(
                axis_kind(&scale),
                Some(AxisKind::Category),
                "{categories:?}"
            );
            assert!(!tick_format_applies(&scale), "{categories:?}");
            assert_eq!(
                labels_under(&scale, Some("d")),
                categories
                    .iter()
                    .map(|c| (*c).to_string())
                    .collect::<Vec<_>>(),
                "{categories:?}"
            );
        }
    }

    /// The judge the axis draws through and the composition warns through: a
    /// number format crosses a date axis and a date format crosses a number
    /// axis, and nothing else crosses: not a format on its own kind of axis, not
    /// an axis of names, not a colour ramp.
    #[test]
    fn a_format_crosses_an_axis_of_the_other_kind_and_no_other() {
        let number = AxisFormat::Number(NumberFormat::parse("s").expect("number"));
        let month = date("%b");
        let time = Scale::Time {
            domain_min_us: 0,
            domain_max_us: 1_000_000,
            range_start: 0.0,
            range_end: 1.0,
            tuning: Default::default(),
        };
        let days = band(&["2024-03-01"]);
        let names = band(&["a"]);
        let linear = Scale::Linear {
            domain_min: 0.0,
            domain_max: 1.0,
            range_start: 0.0,
            range_end: 1.0,
            tuning: Default::default(),
        };

        assert!(tick_format_crosses_axis(&time, &number));
        assert!(tick_format_crosses_axis(&days, &number));
        assert!(tick_format_crosses_axis(&linear, &month));

        assert!(!tick_format_crosses_axis(&time, &month));
        assert!(!tick_format_crosses_axis(&days, &month));
        assert!(!tick_format_crosses_axis(&linear, &number));
        assert!(!tick_format_crosses_axis(&names, &number));
        assert!(!tick_format_crosses_axis(&names, &month));

        assert_eq!(axis_kind(&time), Some(AxisKind::Date));
        assert_eq!(axis_kind(&days), Some(AxisKind::Date));
        assert_eq!(axis_kind(&names), Some(AxisKind::Category));
        assert_eq!(axis_kind(&linear), Some(AxisKind::Number));
    }

    /// The banner's word for an axis tells a log axis from a linear one, which
    /// `axis_kind` does not: both are a number axis there.
    #[test]
    fn the_word_for_an_axis_tells_a_log_axis_from_a_linear_one() {
        let span = |make: fn(f64, f64, f64, f64) -> Scale| make(1.0, 100.0, 0.0, 1.0);
        let linear = span(
            |domain_min, domain_max, range_start, range_end| Scale::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
                tuning: Default::default(),
            },
        );
        let log = span(
            |domain_min, domain_max, range_start, range_end| Scale::Log {
                domain_min,
                domain_max,
                range_start,
                range_end,
                tuning: Default::default(),
            },
        );
        let symlog = span(
            |domain_min, domain_max, range_start, range_end| Scale::Symlog {
                domain_min,
                domain_max,
                range_start,
                range_end,
                tuning: Default::default(),
            },
        );
        let time = Scale::Time {
            domain_min_us: 0,
            domain_max_us: 1_000_000,
            range_start: 0.0,
            range_end: 1.0,
            tuning: Default::default(),
        };
        assert_eq!(axis_scale_word(&linear), Some("linear"));
        assert_eq!(axis_scale_word(&log), Some("log"));
        assert_eq!(axis_scale_word(&symlog), Some("symlog"));
        assert_eq!(axis_scale_word(&time), Some("date"));
        assert_eq!(axis_scale_word(&band(&["2024-03-01"])), Some("date"));
        assert_eq!(axis_scale_word(&band(&["north"])), Some("category"));
        assert_eq!(
            axis_scale_word(&band(&["2019", "2024"])),
            Some("category"),
            "a band of whole numbers takes a number format and is still a band"
        );
    }

    /// The judge the composition warns through is the axis's own behaviour: a
    /// scale takes the count exactly when drawing it at a count of two and at a
    /// count of twenty puts its ticks in different places or words. Each kind of
    /// positional scale is drawn both ways, so a scale that learns to follow the
    /// count, or stops, fails here rather than drifting from the warning.
    #[test]
    fn tick_count_applies_where_the_ticks_follow_the_count() {
        let scales = [
            (
                "linear",
                Scale::Linear {
                    domain_min: 0.0,
                    domain_max: 1000.0,
                    range_start: 40.0,
                    range_end: 600.0,
                    tuning: Default::default(),
                },
            ),
            (
                "time",
                Scale::Time {
                    domain_min_us: 0,
                    domain_max_us: 86_400_000_000,
                    range_start: 40.0,
                    range_end: 600.0,
                    tuning: Default::default(),
                },
            ),
            (
                "log",
                Scale::Log {
                    domain_min: 1.0,
                    domain_max: 1_000_000.0,
                    range_start: 40.0,
                    range_end: 600.0,
                    tuning: Default::default(),
                },
            ),
            (
                "symlog",
                Scale::Symlog {
                    domain_min: -1000.0,
                    domain_max: 1000.0,
                    range_start: 40.0,
                    range_end: 600.0,
                    tuning: Default::default(),
                },
            ),
            ("band of names", band(&["north", "south", "east", "west"])),
            (
                "band of days",
                band(&["2024-03-01", "2024-04-01", "2024-05-01"]),
            ),
        ];
        for (name, scale) in &scales {
            let drawn = |count: usize| -> Vec<(u64, String, u64)> {
                compute_ticks(scale, count)
                    .iter()
                    .map(|t| (t.value.to_bits(), t.label.clone(), t.position.to_bits()))
                    .collect()
            };
            let follows_the_count = drawn(2) != drawn(20);
            assert_eq!(
                tick_count_applies(scale),
                follows_the_count,
                "{name}: the judge says the count applies = {}, the ticks say {follows_the_count}",
                tick_count_applies(scale)
            );
        }
        assert!(
            scales
                .iter()
                .filter(|(_, scale)| tick_count_applies(scale))
                .count()
                == 2,
            "the linear and the time axis take the count"
        );
    }

    /// The judge the composition warns through is the axis's own behaviour: a
    /// scale takes a tick format exactly when drawing it under a number format
    /// or a date format puts different words on its ticks than drawing it under
    /// none. Each kind of positional scale is drawn all three ways, and a band of
    /// names is one whose labels read as numbers as well as one whose do not, so
    /// a scale that learns to take a format, or stops, fails here rather than
    /// drifting from the warning.
    #[test]
    fn tick_format_applies_where_the_ticks_follow_a_format() {
        let scales = [
            ("linear", linear(0.0, 1000.0)),
            (
                "time",
                Scale::Time {
                    domain_min_us: 1_709_301_600_000_000,
                    domain_max_us: 1_709_301_600_000_000 + 600_000_000,
                    range_start: 40.0,
                    range_end: 600.0,
                    tuning: Default::default(),
                },
            ),
            (
                "log",
                Scale::Log {
                    domain_min: 1.0,
                    domain_max: 1_000_000.0,
                    range_start: 40.0,
                    range_end: 600.0,
                    tuning: Default::default(),
                },
            ),
            (
                "symlog",
                Scale::Symlog {
                    domain_min: -1000.0,
                    domain_max: 1000.0,
                    range_start: 40.0,
                    range_end: 600.0,
                    tuning: Default::default(),
                },
            ),
            ("band of names", band(&["north", "south", "east", "west"])),
            (
                "band of names that read as numbers",
                band(&["01", "02", "03", "04"]),
            ),
            ("band of whole numbers", band(&["1", "2", "3", "4"])),
            (
                "band of days",
                band(&["2024-03-01", "2024-04-01", "2024-05-01"]),
            ),
        ];
        let number = AxisFormat::Number(NumberFormat::parse(".2f").expect("number"));
        let month = date("%b");
        for (name, scale) in &scales {
            let words = |format: Option<&AxisFormat>| -> Vec<String> {
                compute_ticks_formatted(scale, 5, format)
                    .into_iter()
                    .map(|tick| tick.label)
                    .collect()
            };
            let plain = words(None);
            let follows_a_format = words(Some(&number)) != plain || words(Some(&month)) != plain;
            assert_eq!(
                tick_format_applies(scale),
                follows_a_format,
                "{name}: the judge says a format applies = {}, the ticks say {follows_a_format}",
                tick_format_applies(scale)
            );
        }
        assert_eq!(
            scales
                .iter()
                .filter(|(_, scale)| !tick_format_applies(scale))
                .map(|(name, _)| *name)
                .collect::<Vec<_>>(),
            ["band of names", "band of names that read as numbers"],
            "only a band of names takes no format"
        );
    }

    #[test]
    fn time_scale_ticks_stay_within_range() {
        let scale = Scale::Time {
            domain_min_us: 1_000_000,
            domain_max_us: 4_000_000,
            range_start: 40.0,
            range_end: 600.0,
            tuning: Default::default(),
        };
        let ticks = compute_ticks(&scale, 5);
        assert!(!ticks.is_empty(), "should produce time ticks");
        for tick in &ticks {
            assert!(tick.position >= 40.0 - 0.1);
            assert!(tick.position <= 600.0 + 0.1);
            assert!(
                tick.label.starts_with("00:00:0"),
                "sub-second time tick label should format as UTC clock: {}",
                tick.label
            );
        }
    }

    #[test]
    fn time_scale_ticks_align_to_calendar_days_months_and_years() {
        let day = |y: i64, m: i64, d: i64| days_from_civil(y, m, d) * DAY_US;

        // 5-day weekday range: ticks land on every calendar day including weekend.
        let daily = Scale::Time {
            domain_min_us: day(2024, 1, 4),
            domain_max_us: day(2024, 1, 9),
            range_start: 0.0,
            range_end: 500.0,
            tuning: Default::default(),
        };
        let labels: Vec<String> = compute_ticks(&daily, 5)
            .into_iter()
            .map(|t| t.label)
            .collect();
        assert_eq!(
            labels,
            vec![
                "2024-01-04",
                "2024-01-05",
                "2024-01-06",
                "2024-01-07",
                "2024-01-08",
                "2024-01-09"
            ]
        );

        // 1-year range: quarterly 1st-of-month ticks formatted as `%b %Y`.
        let yearly_quarters = Scale::Time {
            domain_min_us: day(2024, 1, 1),
            domain_max_us: day(2024, 12, 31),
            range_start: 0.0,
            range_end: 500.0,
            tuning: Default::default(),
        };
        let labels: Vec<String> = compute_ticks(&yearly_quarters, 5)
            .into_iter()
            .map(|t| t.label)
            .collect();
        assert_eq!(labels, vec!["Jan 2024", "Apr 2024", "Jul 2024", "Oct 2024"]);

        // 5-year range: annual Jan-1 ticks formatted as `%Y`.
        let multi_year = Scale::Time {
            domain_min_us: day(2020, 1, 1),
            domain_max_us: day(2025, 1, 1),
            range_start: 0.0,
            range_end: 500.0,
            tuning: Default::default(),
        };
        let labels: Vec<String> = compute_ticks(&multi_year, 5)
            .into_iter()
            .map(|t| t.label)
            .collect();
        assert_eq!(labels, vec!["2020", "2021", "2022", "2023", "2024", "2025"]);
    }

    /// True if any glyph run in the scene carries a quarter-turn (±90°) rotation
    /// — a rotation has a ~zero diagonal and ~±1 off-diagonal, whereas
    /// horizontal text (tick labels, x-title, plot title) uses an
    /// identity/translate run transform ([1,0,0,1]). Reads the public
    /// `vello_encoding` glyph-run transform matrices, no GPU.
    fn scene_has_quarter_turn(scene: &Scene) -> bool {
        scene.encoding().resources.glyph_runs.iter().any(|r| {
            let m = r.transform.matrix;
            m[0].abs() < 1e-3 && m[3].abs() < 1e-3 && m[1].abs() > 0.5 && m[2].abs() > 0.5
        })
    }

    #[test]
    fn render_y_axis_rotates_its_title_but_x_does_not() {
        // Pinned AT THE RENDER SITE: render_y_axis must draw its title
        // rotated (a draw_text_rotated → draw_text refactor would ship a
        // horizontal, tick-colliding y-title otherwise). render_x_axis's title
        // is horizontal; neither axis rotates without a title.
        let layout = ChartLayout::new(400.0, 300.0);
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: layout.plot_y_end(),
            range_end: layout.plot_y_start(),
            tuning: Default::default(),
        };
        let ticks = compute_ticks(&scale, 5);

        let mut y_titled = Scene::new();
        render_y_axis(
            &mut y_titled,
            &layout,
            &ticks,
            Some("Travelers"),
            ChartInk::LIGHT,
        );
        assert!(
            scene_has_quarter_turn(&y_titled),
            "render_y_axis must rotate its title (bottom-to-top)"
        );

        let mut y_plain = Scene::new();
        render_y_axis(&mut y_plain, &layout, &ticks, None, ChartInk::LIGHT);
        assert!(
            !scene_has_quarter_turn(&y_plain),
            "no rotation without a y-title"
        );

        let mut x_titled = Scene::new();
        render_x_axis(
            &mut x_titled,
            &layout,
            &ticks,
            Some("weight"),
            ChartInk::LIGHT,
        );
        assert!(
            !scene_has_quarter_turn(&x_titled),
            "the x-axis title is horizontal, not rotated"
        );
    }

    #[test]
    fn axis_titles_render_and_clear_tick_labels() {
        use crate::text::measure_width;

        // Grown margins (left +band for a y-title, bottom +band for an x-title).
        let margins = Margins {
            left: 60.0,
            right: 20.0,
            bottom: 50.0,
            top: 20.0,
        };
        let layout = ChartLayout::with_margins_and_insets(400.0, 300.0, margins, Insets::default());
        let ticks = vec![
            Tick {
                value: 10.0,
                label: "10".into(),
                position: layout.plot_y_end(),
            },
            Tick {
                value: 20.0,
                label: "20".into(),
                position: layout.plot_y_start(),
            },
        ];

        // Drawing WITH a title adds ink over drawing without.
        let mut with_t = Scene::new();
        render_x_axis(
            &mut with_t,
            &layout,
            &ticks,
            Some("Arrival Delay"),
            ChartInk::LIGHT,
        );
        let mut no_t = Scene::new();
        render_x_axis(&mut no_t, &layout, &ticks, None, ChartInk::LIGHT);
        assert!(
            with_t.encoding().draw_tags.len() > no_t.encoding().draw_tags.len(),
            "an x-axis title adds ink"
        );

        // x-title top edge sits BELOW the x tick-label baseline (no overlap).
        let tick_label_baseline = layout.plot_y_end() + TICK_LENGTH + f64::from(LABEL_SIZE);
        assert!(
            x_title_baseline(&layout) - f64::from(TITLE_SIZE) > tick_label_baseline,
            "x-title top edge is below the tick labels"
        );

        // y-title right edge sits LEFT of the widest y tick label's left edge.
        let widest = ticks
            .iter()
            .map(|t| measure_width(&t.label, LABEL_SIZE))
            .fold(0.0_f64, f64::max);
        let label_left = layout.plot_x_start() - TICK_LENGTH - 3.0 - widest;
        assert!(
            Y_TITLE_X + f64::from(TITLE_SIZE) < label_left,
            "y-title right edge {} must be left of the widest y label at {label_left}",
            Y_TITLE_X + f64::from(TITLE_SIZE),
        );

        let mut yt = Scene::new();
        render_y_axis(&mut yt, &layout, &ticks, Some("Travelers"), ChartInk::LIGHT);
        let mut yn = Scene::new();
        render_y_axis(&mut yn, &layout, &ticks, None, ChartInk::LIGHT);
        assert!(
            yt.encoding().draw_tags.len() > yn.encoding().draw_tags.len(),
            "a y-axis title adds ink"
        );
    }

    #[test]
    fn render_x_axis_produces_scene_content() {
        let layout = ChartLayout::new(640.0, 480.0);
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: layout.plot_x_start(),
            range_end: layout.plot_x_end(),
            tuning: Default::default(),
        };
        let ticks = compute_ticks(&scale, 5);

        let mut scene = Scene::new();
        render_x_axis(&mut scene, &layout, &ticks, None, ChartInk::LIGHT);

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "x-axis should produce scene content"
        );
    }

    #[test]
    fn render_y_axis_produces_scene_content() {
        let layout = ChartLayout::new(640.0, 480.0);
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: layout.plot_y_end(),
            range_end: layout.plot_y_start(),
            tuning: Default::default(),
        };
        let ticks = compute_ticks(&scale, 5);

        let mut scene = Scene::new();
        render_y_axis(&mut scene, &layout, &ticks, None, ChartInk::LIGHT);

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "y-axis should produce scene content"
        );
    }

    #[test]
    fn nice_step_produces_human_readable_intervals() {
        // 0-100 with ~5 ticks should give step=20
        let step = nice_step(100.0, 5);
        assert!(
            (step - 20.0).abs() < f64::EPSILON,
            "expected step 20, got {step}"
        );

        // 0-1000 with ~5 ticks should give step=200
        let step = nice_step(1000.0, 5);
        assert!(
            (step - 200.0).abs() < f64::EPSILON,
            "expected step 200, got {step}"
        );
    }

    // -----------------------------------------------------------------
    // Round ends — `nice_linear_domain`
    // -----------------------------------------------------------------

    /// Domains the rounding is asked about: whole and fractional, negative and
    /// straddling zero, narrow beside their offset, and wide. The fractional
    /// ones are where a quotient lands a few ulps off the whole number it should
    /// be, so a rounding that used a bare `floor` or `ceil` would move an end a
    /// whole step.
    const NICE_DOMAINS: [(f64, f64); 14] = [
        (3.0, 97.0),
        (7.0, 43.0),
        (40.0, 90.0),
        (0.3, 0.9),
        (0.12, 0.87),
        (0.07, 0.43),
        (-3.7, 12.2),
        (-97.0, -3.0),
        (-0.4, 0.4),
        (1234.5, 1299.5),
        (0.000_31, 0.000_77),
        (1.0e6, 1.0e6 + 4321.0),
        (0.0, 47.0),
        (14.0, 26.0),
    ];

    /// **A rounded domain contains the data, and asking again moves nothing.**
    /// The second is what lets a domain a plot pinned after rounding be rounded
    /// again on every later composition without drifting a step each time.
    #[test]
    fn a_rounded_domain_holds_the_data_and_is_a_fixed_point() {
        for (min, max) in NICE_DOMAINS {
            for target in [2, 3, 5, 10] {
                let (lo, hi) = nice_linear_domain(min, max, target);
                assert!(
                    lo <= min && hi >= max,
                    "({min}, {max}) at {target} ticks rounds to ({lo}, {hi}), which cuts the data"
                );
                assert_eq!(
                    nice_linear_domain(lo, hi, target),
                    (lo, hi),
                    "({min}, {max}) at {target} ticks rounds to ({lo}, {hi}), and rounding that \
                     again moves it"
                );
            }
        }
    }

    /// **A rounded end is a tick.** The axis draws a tick at each end of the
    /// domain `nice_linear_domain` returns, at the count it rounded for, so the
    /// top of the axis is a labelled number and the bottom is too.
    #[test]
    fn each_end_of_a_rounded_domain_is_a_tick() {
        for (min, max) in NICE_DOMAINS {
            for target in [2, 3, 5, 10] {
                let (lo, hi) = nice_linear_domain(min, max, target);
                let scale = Scale::Linear {
                    domain_min: lo,
                    domain_max: hi,
                    range_start: 0.0,
                    range_end: 100.0,
                    tuning: Tuning::PLAIN,
                };
                let ticks = compute_linear_ticks(&scale, target, None);
                let (first, last) = (
                    ticks.first().expect("the domain has ticks").value,
                    ticks.last().expect("the domain has ticks").value,
                );
                let tolerance = (hi - lo) * 1e-9;
                assert!(
                    (first - lo).abs() <= tolerance && (last - hi).abs() <= tolerance,
                    "({min}, {max}) at {target} ticks rounds to ({lo}, {hi}) but its ticks run \
                     from {first} to {last}"
                );
            }
        }
    }

    /// **A value already on a step is not moved a whole step.** `1.12 * 50` is
    /// `56.00000000000001`, so a bare `ceil` of it would carry the top of 0.8 to
    /// 1.12 out to 1.14 at ten ticks, and a sum like `0.1 + 0.2` would add a step
    /// at five. The ends are left on the multiple they were a few ulps from.
    #[test]
    fn a_value_already_on_a_step_is_not_moved_a_whole_step() {
        assert_eq!(nice_linear_domain(0.8, 1.12, 10), (0.8, 1.12));
        assert_eq!(nice_linear_domain(0.1, 0.1 + 0.2, 5), (0.1, 0.3));
        assert_eq!(
            nice_linear_domain(0.34, 1.400_000_000_000_000_1, 5),
            (0.2, 1.4)
        );
    }

    /// The domains rounding leaves as it found them: a span with no width, a
    /// count of zero, and an end that is not a finite number.
    #[test]
    fn rounding_leaves_a_domain_it_cannot_step_as_it_found_it() {
        assert_eq!(nice_linear_domain(5.0, 5.0, 5), (5.0, 5.0));
        assert_eq!(nice_linear_domain(3.0, 97.0, 0), (3.0, 97.0));
        let (lo, hi) = nice_linear_domain(f64::NEG_INFINITY, 97.0, 5);
        assert!(lo.is_infinite() && hi == 97.0);
        let (lo, hi) = nice_linear_domain(3.0, f64::NAN, 5);
        assert!(lo == 3.0 && hi.is_nan());
    }

    /// An axis that ends at zero ends at zero with no sign on it: rounding a
    /// small negative top up lands on `ceil(-0.02)`, which is a negative zero,
    /// and a negative zero would print as `-0` on a label that reads the sign.
    #[test]
    fn a_rounded_end_at_zero_carries_no_sign() {
        let (lo, hi) = nice_linear_domain(-47.0, -0.2, 5);
        assert!(
            lo < 0.0,
            "fixture check: the domain is below zero, got {lo:?}"
        );
        assert!(hi == 0.0 && hi.is_sign_positive(), "got {hi:?}");
        let (lo, _) = nice_linear_domain(0.2, 47.0, 5);
        assert!(lo == 0.0 && lo.is_sign_positive(), "got {lo:?}");
    }

    // -----------------------------------------------------------------
    // Thin before you rotate — a time axis at a dashboard tile's width
    // -----------------------------------------------------------------

    /// The six real dates `crates/brightfield-shell/tests/data/dashboard_baseline.csv`'s
    /// `day` column carries, in file order. Restated rather than read off the
    /// CSV, because this crate carries no CSV reader and no dependency on
    /// `brightfield-shell`; the six strings are what ties the test below to
    /// that fixture rather than to an invented one.
    const FIXTURE_DAYS: &[&str] = &[
        "2026-01-05",
        "2026-01-06",
        "2026-01-07",
        "2026-01-08",
        "2026-01-09",
        "2026-01-10",
    ];

    /// A [`Scale::Band`] over [`FIXTURE_DAYS`], ranged across `layout`'s own
    /// (inset-adjusted) x range — the same range [`crate::scale::infer_scales_in`]
    /// would resolve a `day` column's scale against.
    fn fixture_day_scale(layout: &ChartLayout) -> Scale {
        let (range_start, range_end) = layout.x_range();
        Scale::Band {
            categories: FIXTURE_DAYS.iter().map(|s| (*s).to_string()).collect(),
            range_start,
            range_end,
            padding: 0.1,
            spacing: None,
        }
    }

    /// Matches each horizontal glyph run in `scene` back to whichever `ticks`
    /// entry its draw position ([`TextAnchor::Middle`], `render_x_axis`'s own
    /// anchor) is nearest, then asserts no two runs' `[x, x + width]`
    /// intervals intersect — the width read with [`measure_width`], the same
    /// shaping `render_x_axis` measured it with, rather than estimated from
    /// the run's raw glyph count. A rotated run (its transform carries a
    /// quarter turn) is skipped: this checks the horizontal branch.
    fn assert_no_tick_label_overlap(scene: &Scene, ticks: &[Tick], size: f32) {
        let candidates: Vec<(f64, &str)> = ticks
            .iter()
            .map(|t| {
                (
                    t.position - measure_width(&t.label, size) / 2.0,
                    t.label.as_str(),
                )
            })
            .collect();
        let mut spans: Vec<(f64, f64)> = Vec::new();
        for run in &scene.encoding().resources.glyph_runs {
            let m = run.transform.matrix;
            let rotated = m[0].abs() < 1e-3 && m[3].abs() < 1e-3;
            if rotated {
                continue;
            }
            let x0 = f64::from(run.transform.translation[0]);
            let (_, label) = candidates
                .iter()
                .min_by(|a, b| (a.0 - x0).abs().partial_cmp(&(b.0 - x0).abs()).unwrap())
                .expect("fixture check: at least one candidate tick");
            spans.push((x0, x0 + measure_width(label, size)));
        }
        spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        for pair in spans.windows(2) {
            assert!(
                pair[0].1 <= pair[1].0,
                "two drawn tick labels overlap: {pair:?} (all spans: {spans:?})"
            );
        }
    }

    /// The counts_over_time tile's real dates stay legible at a narrow tile
    /// (240 points) and a wide one (720), so the thinning rule is a rule
    /// rather than a constant tuned to one width. At both, `thinned_x_ticks`
    /// finds a stride that clears, so the labels stay horizontal — see
    /// `rotation_is_the_fallback_when_thinning_cannot_clear_the_labels_and_there_is_room_to_rotate`
    /// and `the_axis_degrades_to_one_label_rather_than_clip_a_rotated_band_past_a_title`
    /// for widths where it cannot.
    #[test]
    fn thinning_keeps_labels_from_touching_at_various_widths() {
        for width in [240.0_f64, 720.0_f64] {
            let layout = ChartLayout::new(width, 300.0);
            let scale = fixture_day_scale(&layout);
            let ticks = compute_ticks(&scale, 5);
            assert_eq!(
                ticks.len(),
                FIXTURE_DAYS.len(),
                "fixture check: one tick per date"
            );

            let mut scene = Scene::new();
            render_x_axis(&mut scene, &layout, &ticks, None, ChartInk::LIGHT);
            assert!(
                !scene_has_quarter_turn(&scene),
                "at {width} points wide thinning should have kept the labels \
                 horizontal rather than rotating them"
            );
            assert_no_tick_label_overlap(&scene, &ticks, LABEL_SIZE);
        }
    }

    /// The rotation fallback, isolated, over a margin with room to rotate
    /// into — the same six real dates crowded past what dropping labels can
    /// fix, at a width picked to force it (132 points: even the two end
    /// dates' labels do not clear each other there), with a bottom margin
    /// grown past [`rotated_label_room`]'s floor for one date's own width.
    /// `render_x_axis` should still fall back to `draw_text_rotated` and draw
    /// a label for each tick rather than a thinned subset, and the rotated
    /// labels themselves should not collide either — 132 was chosen so the
    /// band between ticks still clears one rotated label's own width even
    /// though it cannot clear the unrotated text. See
    /// `the_axis_degrades_to_one_label_rather_than_clip_a_rotated_band_past_a_title`
    /// for the same crowding with no such room.
    #[test]
    fn rotation_is_the_fallback_when_thinning_cannot_clear_the_labels_and_there_is_room_to_rotate()
    {
        let margins = Margins {
            bottom: 100.0,
            ..Margins::default()
        };
        let layout = ChartLayout::with_margins_and_insets(132.0, 300.0, margins, Insets::default());
        let scale = fixture_day_scale(&layout);
        let ticks = compute_ticks(&scale, 5);
        let widest = ticks
            .iter()
            .map(|t| measure_width(&t.label, LABEL_SIZE))
            .fold(0.0_f64, f64::max);
        assert!(
            widest <= rotated_label_room(&layout, false),
            "fixture check: the margin this test grew ({margins:?}) is meant \
             to leave room to rotate a real date ({widest} points wide) into"
        );

        let mut scene = Scene::new();
        render_x_axis(&mut scene, &layout, &ticks, None, ChartInk::LIGHT);

        assert!(
            scene_has_quarter_turn(&scene),
            "thinning cannot clear real dates at 132 points wide and there is \
             room to rotate into, so the axis should have rotated its labels \
             instead of drawing them horizontal"
        );
        let glyph_runs = scene.encoding().resources.glyph_runs.len();
        assert_eq!(
            glyph_runs,
            ticks.len(),
            "a rotated axis draws a label for each tick ({} ticks) rather than \
             the thinned subset a horizontal axis would ({glyph_runs} runs drawn)",
            ticks.len(),
        );

        // The rotated labels themselves must not collide: consecutive runs'
        // pivots (`TextAnchor::End`, so translation is each label's END, the
        // point nearest its tick) sit at least `LABEL_SIZE` apart along the x
        // axis, which is a rotated label's own footprint.
        let mut xs: Vec<f64> = scene
            .encoding()
            .resources
            .glyph_runs
            .iter()
            .map(|r| f64::from(r.transform.translation[0]))
            .collect();
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        for pair in xs.windows(2) {
            assert!(
                pair[1] - pair[0] >= f64::from(LABEL_SIZE) - 0.01,
                "two rotated tick labels sit closer than one label's own \
                 width apart: {pair:?}"
            );
        }
    }

    /// **When there is no room to rotate a real date past a title, the axis
    /// degrades to a single label rather than clip one under it.**
    /// [`FIXTURE_DAYS`] crowded at 130 points — narrow enough that
    /// `thinned_x_ticks` cannot clear even its two end ticks — with an
    /// x title present. [`rotated_label_room`] measures the floor a title
    /// leaves as a small, FIXED distance below the tick line regardless of
    /// how large the margin is (`x_title_baseline` is a constant offset from
    /// `ChartLayout::plot_y_end`, not from the margin's own size), so growing
    /// the margin further would not have bought a 65-point date any more
    /// room here — unlike
    /// `rotation_is_the_fallback_when_thinning_cannot_clear_the_labels_and_there_is_room_to_rotate`,
    /// which has no title and grows past its floor instead.
    #[test]
    fn the_axis_degrades_to_one_label_rather_than_clip_a_rotated_band_past_a_title() {
        let unfitted = ChartLayout::new(130.0, 300.0);
        let scale = fixture_day_scale(&unfitted);
        let ticks = compute_ticks(&scale, 5);
        let thinned = thinned_x_ticks(&ticks, LABEL_SIZE, unfitted.width);
        assert!(
            !labels_clear_horizontally(&thinned, LABEL_SIZE, unfitted.width),
            "fixture check: 130 points is meant to be a width where even the \
             two end dates collide, which is what forces the choice this \
             test is about"
        );

        // A bottom margin generous enough that an UNTITLED axis at this same
        // width would have room to rotate a real date into — grown by hand
        // rather than through `grow_margins`, because the point of what
        // follows is to hold the width and the margin FIXED and change just
        // whether a title is present. Finding: a ten-character date used to
        // overrun BOTH floors at once at the margin `grow_margins` actually
        // produces for a titled axis here (bottom 50), which left the titled
        // and untitled floors indistinguishable — this margin (bottom 100)
        // is chosen so the fixture check below can tell them apart.
        let margins = Margins {
            bottom: 100.0,
            ..Margins::default()
        };
        let layout = ChartLayout::with_margins(130.0, 300.0, margins);
        let scale = fixture_day_scale(&layout);
        let ticks = compute_ticks(&scale, 5);
        let widest = ticks
            .iter()
            .map(|t| measure_width(&t.label, LABEL_SIZE))
            .fold(0.0_f64, f64::max);
        assert!(
            widest <= rotated_label_room(&layout, false),
            "fixture check: at this margin an UNTITLED axis is meant to have \
             room to rotate a real date ({widest} points wide) into — the \
             control this test needs so the degrade below reads as the \
             title's doing rather than the layout being too narrow outright"
        );
        assert!(
            widest > rotated_label_room(&layout, true),
            "fixture check: a real date ({widest} points wide) is meant to \
             overrun the room a title leaves, at the SAME margin the line \
             above just proved has room without one"
        );

        let mut scene = Scene::new();
        render_x_axis(&mut scene, &layout, &ticks, Some("day"), ChartInk::LIGHT);

        assert!(
            !scene_has_quarter_turn(&scene),
            "there is no room below the title to rotate a real date into, so \
             the axis should have degraded to a single label rather than \
             clip a rotated one past the title"
        );
        let glyph_runs = &scene.encoding().resources.glyph_runs;
        assert_eq!(
            glyph_runs.len(),
            2,
            "a degraded titled axis draws one tick label plus the title, not \
             {} runs",
            glyph_runs.len(),
        );

        // The one label drawn sits at the ordinary horizontal tick-label
        // baseline (`axis_titles_render_and_clear_tick_labels` pins that row
        // clear of the title already) and the other run is the title itself
        // — nothing draws anywhere else, in particular not past either.
        let label_y = layout.plot_y_end() + TICK_LENGTH + f64::from(LABEL_SIZE);
        let title_y = x_title_baseline(&layout);
        let mut saw_label_row = false;
        for run in glyph_runs {
            let y = f64::from(run.transform.translation[1]);
            assert!(
                (y - label_y).abs() < 0.5 || (y - title_y).abs() < 0.5,
                "a glyph run drew at y={y}, neither the tick-label baseline \
                 {label_y} nor the title baseline {title_y} — it drew \
                 somewhere a rotated run would have, clipped or not"
            );
            if (y - label_y).abs() < 0.5 {
                saw_label_row = true;
            }
        }
        assert!(
            saw_label_row,
            "no run drew at the ordinary tick-label baseline {label_y}"
        );

        // The control the fixture checks above set up: the SAME width and
        // margin, with no title, rotates. If this degraded too, the title
        // would not be what forced the degrade above, and the two fixture
        // checks at the top of this test would not actually have
        // distinguished a titled floor from an untitled one.
        let mut untitled_scene = Scene::new();
        render_x_axis(&mut untitled_scene, &layout, &ticks, None, ChartInk::LIGHT);
        assert!(
            scene_has_quarter_turn(&untitled_scene),
            "the same width and margin, with no title, should have rotated \
             — a degrade here would mean the title above was not what forced \
             the degrade, and this test would be pinning sheer narrowness \
             rather than the claim its name makes"
        );
    }

    /// **A gap inside [`LABEL_CLEARANCE`] reads as NOT clear, even though the
    /// two labels do not yet overlap.** Containment alone cannot pin this —
    /// a tile wide enough leaves both labels contained whatever the gap
    /// between them — so this reads [`labels_clear_horizontally`] directly,
    /// on two synthetic ticks placed so their reach (half of each label's
    /// width) leaves exactly half of [`LABEL_CLEARANCE`] between them:
    /// comfortably short of overlapping, and just as comfortably short of
    /// the minimum. A mutation that zeroed `LABEL_CLEARANCE` would read this
    /// pair as clear, which is the gap this test closes.
    #[test]
    fn label_clearance_rejects_a_gap_narrower_than_the_minimum() {
        let label = "22";
        let width = measure_width(label, LABEL_SIZE);
        let reach = width; // two equal-width labels: half + half = the full width
        let tile_width = 1000.0; // wide enough that containment moves neither label

        let inside_minimum = LABEL_CLEARANCE / 2.0;
        let too_close = [
            Tick {
                value: 0.0,
                label: label.to_string(),
                position: 100.0,
            },
            Tick {
                value: 1.0,
                label: label.to_string(),
                position: 100.0 + reach + inside_minimum,
            },
        ];
        let refs: Vec<&Tick> = too_close.iter().collect();
        assert!(
            !labels_clear_horizontally(&refs, LABEL_SIZE, tile_width),
            "a {inside_minimum}px gap is half of LABEL_CLEARANCE and should \
             not read as clear — a mutation that zeroed LABEL_CLEARANCE \
             would accept this pair, which is what this test pins"
        );

        let at_minimum = [
            Tick {
                value: 0.0,
                label: label.to_string(),
                position: 100.0,
            },
            Tick {
                value: 1.0,
                label: label.to_string(),
                position: 100.0 + reach + LABEL_CLEARANCE,
            },
        ];
        let refs_ok: Vec<&Tick> = at_minimum.iter().collect();
        assert!(
            labels_clear_horizontally(&refs_ok, LABEL_SIZE, tile_width),
            "a gap exactly at LABEL_CLEARANCE should read as clear"
        );
    }

    // ------------------------------------------------------------------
    // Where each axis part is — the extents the draw reports.
    // ------------------------------------------------------------------

    /// The point each glyph run was drawn from, as the scene encodes it: a run's
    /// translation is where its first glyph's baseline starts (a rotated run,
    /// its pivot).
    fn drawn_run_origins(scene: &Scene) -> Vec<Point> {
        scene
            .encoding()
            .resources
            .glyph_runs
            .iter()
            .map(|run| {
                Point::new(
                    f64::from(run.transform.translation[0]),
                    f64::from(run.transform.translation[1]),
                )
            })
            .collect()
    }

    fn linear_x(layout: &ChartLayout) -> Scale {
        Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: layout.plot_x_start(),
            range_end: layout.plot_x_end(),
            tuning: Default::default(),
        }
    }

    /// The x axis reports its line reaching `LINE_REACH` into the data area and
    /// ending where its labels begin, its labels in the strip under the tick
    /// marks and its title under them, centred and as wide as it was drawn; and
    /// every run the scene holds was drawn from inside one of the rects.
    #[test]
    fn the_x_axis_reports_where_it_drew_its_line_labels_and_title() {
        let layout = ChartLayout::new(640.0, 480.0);
        let ticks = compute_ticks(&linear_x(&layout), 5);
        let mut scene = Scene::new();
        let axis = render_x_axis(
            &mut scene,
            &layout,
            &ticks,
            Some("Arrival Delay"),
            ChartInk::LIGHT,
        );

        let y = layout.plot_y_end();
        assert_eq!(
            axis.line,
            Rect::new(
                layout.plot_x_start(),
                y - 8.0,
                layout.plot_x_end(),
                y + TICK_LENGTH
            ),
            "the line's strip reaches 8 px up into the data area and down to the labels"
        );
        let labels = axis.labels.expect("the ticks were labelled");
        let title = axis.title.expect("the axis was titled");
        assert_eq!(
            labels.y0, axis.line.y1,
            "the labels begin where the line's strip ends"
        );
        assert!(
            title.y0 >= labels.y1,
            "the title ({title:?}) is under the labels ({labels:?})"
        );
        let centre = (layout.plot_x_start() + layout.plot_x_end()) / 2.0;
        assert!((title.center().x - centre).abs() < 1e-9, "centred");
        assert!(
            (title.width() - measure_width("Arrival Delay", TITLE_SIZE)).abs() < 1e-9,
            "as wide as the text drew"
        );

        let origins = drawn_run_origins(&scene);
        assert_eq!(
            origins.len(),
            ticks.len() + 1,
            "a run per label and the title"
        );
        for at in &origins {
            assert!(
                labels.contains(*at) || title.contains(*at),
                "a run drawn from {at:?} lies in neither the labels {labels:?} nor the title {title:?}"
            );
        }
        assert_eq!(
            origins.iter().filter(|at| labels.contains(**at)).count(),
            ticks.len(),
            "every label was drawn inside the strip reported for them"
        );
    }

    /// The y axis reports its line reaching `LINE_REACH` into the data area on
    /// one side and ending at its labels on the other, its labels to the left of
    /// the tick marks and its rotated title left of them.
    #[test]
    fn the_y_axis_reports_where_it_drew_its_line_labels_and_title() {
        // The left margin a titled plot grows, so the title has its own band.
        let margins = Margins {
            left: 64.0,
            ..Margins::default()
        };
        let layout = ChartLayout::with_margins_and_insets(640.0, 480.0, margins, Insets::default());
        let scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 100.0,
            range_start: layout.plot_y_end(),
            range_end: layout.plot_y_start(),
            tuning: Default::default(),
        };
        let ticks = compute_ticks(&scale, 5);
        let mut scene = Scene::new();
        let axis = render_y_axis(
            &mut scene,
            &layout,
            &ticks,
            Some("Travelers"),
            ChartInk::LIGHT,
        );

        let x = layout.plot_x_start();
        assert_eq!(
            axis.line,
            Rect::new(
                x - TICK_LENGTH - 3.0,
                layout.plot_y_start(),
                x + 8.0,
                layout.plot_y_end()
            ),
            "the line's strip reaches 8 px right into the data area and left to the labels"
        );
        let labels = axis.labels.expect("the ticks were labelled");
        let title = axis.title.expect("the axis was titled");
        assert_eq!(
            labels.x1, axis.line.x0,
            "the labels end where the line's strip begins"
        );
        assert!(
            title.x1 <= labels.x0,
            "the title ({title:?}) is left of the labels ({labels:?})"
        );
        let widest = ticks
            .iter()
            .map(|t| measure_width(&t.label, LABEL_SIZE))
            .fold(0.0_f64, f64::max);
        assert!(
            (labels.width() - widest).abs() < 1e-9,
            "the strip is as wide as the widest label"
        );
        assert!(
            (title.height() - measure_width("Travelers", TITLE_SIZE)).abs() < 1e-9,
            "a rotated title runs as long as the text is wide"
        );

        let origins = drawn_run_origins(&scene);
        assert_eq!(
            origins.len(),
            ticks.len() + 1,
            "a run per label and the title"
        );
        for at in &origins {
            assert!(
                labels.contains(*at) || title.contains(*at),
                "a run drawn from {at:?} lies in neither the labels {labels:?} nor the title {title:?}"
            );
        }
    }

    /// An axis that drew no title or no labels reports none, and an empty title
    /// is none: there is no text to click on.
    #[test]
    fn an_axis_reports_no_part_it_did_not_draw() {
        let layout = ChartLayout::new(640.0, 480.0);
        let mut scene = Scene::new();
        let bare = render_x_axis(&mut scene, &layout, &[], None, ChartInk::LIGHT);
        assert_eq!((bare.title, bare.labels), (None, None));
        let empty_x = render_x_axis(&mut scene, &layout, &[], Some(""), ChartInk::LIGHT);
        assert_eq!((empty_x.title, empty_x.labels), (None, None));
        let empty = render_y_axis(&mut scene, &layout, &[], Some(""), ChartInk::LIGHT);
        assert_eq!((empty.title, empty.labels), (None, None));
        assert!(
            bare.line.area() > 0.0 && empty_x.line.area() > 0.0 && empty.line.area() > 0.0,
            "the line is there to click even with nothing else drawn"
        );
    }

    /// Labels the axis thinned away are not in the strip it reports: the strip
    /// is the union of the labels drawn, which `thinned_x_ticks` picks.
    #[test]
    fn a_thinned_x_axis_reports_only_the_labels_it_kept() {
        let layout = ChartLayout::new(400.0, 300.0);
        let ticks: Vec<Tick> = (0..10)
            .map(|i| Tick {
                value: f64::from(i),
                label: "1,000,000".into(),
                position: layout.plot_x_start() + 30.0 * f64::from(i),
            })
            .collect();
        let kept = thinned_x_ticks(&ticks, LABEL_SIZE, layout.width);
        assert!(
            kept.len() < ticks.len(),
            "fixture check: this crowding thins the axis"
        );

        let mut scene = Scene::new();
        let axis = render_x_axis(&mut scene, &layout, &ticks, None, ChartInk::LIGHT);
        let labels = axis.labels.expect("labels drawn");
        let width = measure_width("1,000,000", LABEL_SIZE);
        let first = kept.first().expect("kept").position;
        let last = kept.last().expect("kept").position;
        assert!((labels.x0 - (first - width / 2.0)).abs() < 1e-9);
        assert!((labels.x1 - (last + width / 2.0)).abs() < 1e-9);
        assert_eq!(drawn_run_origins(&scene).len(), kept.len());
    }

    /// An axis that rotates its labels reports the rotated runs' extent: as tall
    /// as the longest label is wide, not one line of text.
    #[test]
    fn a_rotated_x_axis_reports_the_height_of_its_rotated_labels() {
        let margins = Margins {
            bottom: 100.0,
            ..Margins::default()
        };
        let layout = ChartLayout::with_margins_and_insets(132.0, 300.0, margins, Insets::default());
        let ticks = compute_ticks(&fixture_day_scale(&layout), 5);
        let mut scene = Scene::new();
        let axis = render_x_axis(&mut scene, &layout, &ticks, None, ChartInk::LIGHT);
        assert!(scene_has_quarter_turn(&scene), "fixture check: rotated");

        let labels = axis.labels.expect("labels drawn");
        let widest = ticks
            .iter()
            .map(|t| measure_width(&t.label, LABEL_SIZE))
            .fold(0.0_f64, f64::max);
        assert!(
            (labels.height() - widest).abs() < 1e-9,
            "{labels:?} is not as tall as the widest label, {widest}"
        );
        for at in drawn_run_origins(&scene) {
            assert!(labels.contains(at), "{at:?} is outside {labels:?}");
        }
    }

    #[test]
    fn y_axis_tick_labels_truncate_within_left_margin_and_clear_title() {
        let margins = Margins {
            left: 80.0,
            right: 12.0,
            top: 20.0,
            bottom: 30.0,
        };
        let layout = ChartLayout::with_margins(170.0, 160.0, margins);
        let ticks = vec![
            Tick {
                value: 0.0,
                position: 60.0,
                label: "government or collective".to_string(),
            },
            Tick {
                value: 1.0,
                position: 100.0,
                label: "industry and academia".to_string(),
            },
        ];
        let mut scene = Scene::new();
        let category_scale = Scale::Band {
            categories: vec![
                "government or collective".to_string(),
                "industry and academia".to_string(),
            ],
            range_start: 20.0,
            range_end: 130.0,
            padding: 0.1,
            spacing: None,
        };
        assert_eq!(axis_kind(&category_scale), Some(AxisKind::Category));
        let axis = render_y_axis_with_reserves(
            &mut scene,
            &layout,
            &ticks,
            Some("organisation"),
            (0.0, 0.0),
            axis_kind(&category_scale) == Some(AxisKind::Category),
            ChartInk::LIGHT,
        );
        let labels = axis.labels.expect("truncated labels drew");
        let title = axis.title.expect("y-axis title drew");
        assert!(
            labels.x0 >= title.x1,
            "y-axis tick labels {labels:?} collided with y-axis title {title:?}"
        );
        assert!(
            labels.x0 >= 0.0,
            "y-axis tick labels overflowed left of the plot: {labels:?}"
        );
    }

    #[test]
    fn formatted_numeric_y_axis_tick_labels_are_never_truncated() {
        let margins = Margins {
            left: 60.0,
            right: 20.0,
            top: 20.0,
            bottom: 30.0,
        };
        let layout = ChartLayout::with_margins(240.0, 160.0, margins);
        let numeric_scale = Scale::Linear {
            domain_min: 0.0,
            domain_max: 140_000.0,
            range_start: 130.0,
            range_end: 20.0,
            tuning: Default::default(),
        };
        assert_ne!(axis_kind(&numeric_scale), Some(AxisKind::Category));
        for sample in ["$140,000", "1.4M", "1e+24", "140,000"] {
            let ticks = vec![Tick {
                value: 140_000.0,
                position: 40.0,
                label: sample.to_string(),
            }];
            let mut scene = Scene::new();
            let axis = render_y_axis_with_reserves(
                &mut scene,
                &layout,
                &ticks,
                Some("value"),
                (0.0, 0.0),
                axis_kind(&numeric_scale) == Some(AxisKind::Category),
                ChartInk::LIGHT,
            );
            let labels = axis.labels.expect("formatted numeric tick drew");
            let full = measure_width(sample, LABEL_SIZE);
            assert!(
                (labels.width() - full).abs() < 1e-6,
                "formatted numeric label {sample:?} was truncated (width {:.1} vs full {:.1})",
                labels.width(),
                full
            );
        }
    }

    #[test]
    fn axis_titles_stay_within_plot_bounds_when_narrow() {
        let margins = Margins {
            top: 20.0,
            right: 20.0,
            bottom: 50.0,
            left: 60.0,
        };
        let layout = ChartLayout::with_margins(220.0, 140.0, margins);
        let mut scene = Scene::new();
        let x_axis = render_x_axis(
            &mut scene,
            &layout,
            &[],
            Some("hour of pickup (January 2026 has five Thursdays, Fridays and Saturdays)"),
            ChartInk::LIGHT,
        );
        let x_title = x_axis.title.expect("x-axis title drew");
        assert!(
            x_title.x0 >= 0.0 && x_title.x1 <= layout.width,
            "x-axis title {x_title:?} overflowed [0, {}]",
            layout.width
        );

        let y_axis = render_y_axis(
            &mut scene,
            &layout,
            &[],
            Some("training compute, log10 FLOP (24 means 10^24)"),
            ChartInk::LIGHT,
        );
        let y_title = y_axis.title.expect("y-axis title drew");
        assert!(
            y_title.y0 >= 0.0 && y_title.y1 <= layout.height,
            "y-axis title {y_title:?} overflowed [0, {}]",
            layout.height
        );
    }

    #[test]
    fn heading_lines_truncates_when_squeezed_below_minimum_size() {
        let title = "The regulars carry this shop: in every full month of 2011, returning customers placed 77% to 87% of orders";
        let width = 160.0;
        let squeezed = heading_lines(title, width);
        assert_eq!(squeezed.size, TITLE_SIZE);
        for line in &squeezed.lines {
            let measured = measure_heading_width(line, squeezed.size);
            assert!(
                measured <= width + 0.5,
                "heading line {line:?} ({measured:.1}px) overflowed {width}px"
            );
        }
    }

    #[test]
    fn y_axis_title_clears_plot_heading_and_never_intersects() {
        let heading = "Training compute bends upward around 2010: since then it doubles in months, not years. Data: Epoch AI, CC BY 4.0";
        let tile_width = 520.0;
        let tile_height = 240.0;
        let title_box = plot_title_box(heading, tile_width);
        let margins = Margins {
            top: 70.0,
            right: 20.0,
            bottom: 50.0,
            left: 60.0,
        };
        let layout = ChartLayout::with_margins(tile_width, tile_height, margins);
        let mut scene = Scene::new();
        let y_axis = render_y_axis_with_options(
            &mut scene,
            &layout,
            &[],
            YAxisOptions {
                title: Some("training compute, log10 FLOP (24 means 10^24)"),
                title_reserves: (0.0, 0.0),
                title_bounds: (y_title_top_bound(heading, tile_width), layout.height),
                ellipsize_labels: false,
            },
            ChartInk::LIGHT,
        );
        let y_title = y_axis.title.expect("y-axis title drew");
        assert!(
            y_title.y0 >= title_box.y1 + Y_TITLE_HEADING_GAP - 1e-6,
            "y-axis title {y_title:?} intersected heading {title_box:?}"
        );
        assert!(
            y_title.y1 <= layout.height,
            "y-axis title {y_title:?} overflowed bottom {}",
            layout.height
        );
    }

    #[test]
    fn plot_title_box_leaves_trailing_gutter_between_adjacent_tiles() {
        let left_title = "Notable models published, in five-year bars, compute recorded or not";
        let tile_width = 280.0;
        let box_ = plot_title_box(left_title, tile_width);
        assert!(
            box_.x1 <= tile_width - PLOT_TITLE_RIGHT_GUTTER + 0.5,
            "heading right edge {:.1} encroached on trailing gutter inside {tile_width}",
            box_.x1
        );
    }

    #[test]
    fn tightly_packed_eight_row_y_ticks_do_not_overlap_vertically() {
        let categories: Vec<String> = (1..=8).map(|i| format!("Category {i}")).collect();
        let layout = ChartLayout::with_margins(
            260.0,
            180.0,
            Margins {
                top: 44.0,
                right: 20.0,
                bottom: 37.0,
                left: 110.0,
            },
        );
        let scale = Scale::Band {
            categories,
            range_start: layout.plot_y_end(),
            range_end: layout.plot_y_start(),
            padding: 0.2,
            spacing: None,
        };
        let ticks = compute_ticks(&scale, 8);
        let planned = plan_y_axis_labels(&layout, &ticks, true, true);
        assert_eq!(planned.len(), 8, "all 8 category labels should fit");
        for i in 0..planned.len() {
            for j in (i + 1)..planned.len() {
                let a = planned[i].rect;
                let b = planned[j].rect;
                assert!(
                    !(a.y0 < b.y1 && b.y0 < a.y1),
                    "y tick labels {} ({a:?}) and {} ({b:?}) overlapped vertically",
                    planned[i].label,
                    planned[j].label
                );
            }
        }
    }

    /// A number axis keeps its drawn labels clear of each other from a grid
    /// row's height up to a full chart's, over even steps and a log axis's
    /// uneven ones. Read off the scene's glyph runs rather than
    /// [`plan_y_axis_labels`]'s own boxes, so a label drawn away from its plan
    /// fails too.
    #[test]
    fn a_number_y_axis_keeps_its_labels_apart_at_various_heights() {
        let mut thinned = [0; 2];
        for plot_height in [24.0_f64, 40.0, 55.0, 70.0, 90.0, 120.0, 200.0, 400.0] {
            let margins = Margins::default();
            let layout = ChartLayout::with_margins(
                240.0,
                plot_height + margins.top + margins.bottom,
                margins,
            );
            let (range_start, range_end) = (layout.plot_y_end(), layout.plot_y_start());
            let scales = [
                Scale::Linear {
                    domain_min: 0.0,
                    domain_max: 1_700.0,
                    range_start,
                    range_end,
                    tuning: Default::default(),
                },
                Scale::Log {
                    domain_min: 2.0,
                    domain_max: 60.0,
                    range_start,
                    range_end,
                    tuning: Default::default(),
                },
            ];
            for (scale, thinned) in scales.iter().zip(&mut thinned) {
                let ticks = compute_ticks(scale, 5);
                assert!(
                    ticks.len() > 2,
                    "fixture check: {scale:?} has ticks to thin"
                );
                let mut scene = Scene::new();
                render_y_axis(&mut scene, &layout, &ticks, None, ChartInk::LIGHT);

                // Each label's em box, top to bottom: `(top, bottom)`.
                let mut spans: Vec<(f64, f64)> = scene
                    .encoding()
                    .resources
                    .glyph_runs
                    .iter()
                    .map(|run| {
                        let baseline = f64::from(run.transform.translation[1]);
                        let size = f64::from(run.font_size);
                        (baseline - size, baseline + size * DESCENT)
                    })
                    .collect();
                spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                assert!(
                    spans.len() >= 2,
                    "a {plot_height}-point axis reads as a scale only with two labels, drew {spans:?}"
                );
                for pair in spans.windows(2) {
                    assert!(
                        pair[0].1 <= pair[1].0,
                        "at {plot_height} points two drawn labels overlap: {pair:?} ({scale:?})"
                    );
                }
                if spans.len() < ticks.len() {
                    *thinned += 1;
                }
                if plot_height >= 400.0 {
                    assert_eq!(spans.len(), ticks.len(), "a tall axis labels every tick");
                }
            }
        }
        assert!(
            thinned.iter().all(|&heights| heights > 0),
            "fixture check: some height crowds each scale's labels, got {thinned:?}"
        );
    }

    /// **A tile narrower than its horizontal margins keeps its axis line,
    /// tick marks, target rect, and any drawn labels inside `[0, width]` and
    /// never draws the axis line right to left.**
    #[test]
    fn a_tile_narrower_than_its_horizontal_margins_keeps_axis_and_ticks_inside_itself() {
        let cases = [
            (
                "60+20 margins in 44.84pt tile",
                ChartLayout::with_margins(
                    44.84,
                    300.0,
                    Margins {
                        left: 60.0,
                        right: 20.0,
                        ..Margins::default()
                    },
                ),
            ),
            (
                "default 40+20 margins in 45pt tile",
                ChartLayout::new(45.0, 300.0),
            ),
            (
                "insets wider than plot width in 64pt tile",
                ChartLayout::with_margins_and_insets(
                    64.0,
                    300.0,
                    Margins::default(),
                    Insets {
                        left: 10.0,
                        right: 10.0,
                        top: 0.0,
                        bottom: 0.0,
                    },
                ),
            ),
        ];

        for (label, layout) in cases {
            let (rx0, rx1) = layout.x_range();
            assert!(
                0.0 <= rx0 && rx0 <= rx1 && rx1 <= layout.width,
                "{label}: x_range ({rx0}, {rx1}) inverted or outside [0, {}]",
                layout.width
            );

            let scale = fixture_day_scale(&layout);
            let ticks = compute_ticks(&scale, 5);
            assert_eq!(ticks.len(), FIXTURE_DAYS.len(), "{label}: six day ticks");
            for tick in &ticks {
                assert!(
                    0.0 <= tick.position && tick.position <= layout.width,
                    "{label}: tick {:?} at {} fell outside [0, {}]",
                    tick.label,
                    tick.position,
                    layout.width
                );
            }

            let mut scene = Scene::new();
            let targets = render_x_axis(&mut scene, &layout, &ticks, None, ChartInk::LIGHT);

            assert!(
                0.0 <= targets.line.x0
                    && targets.line.x0 <= targets.line.x1
                    && targets.line.x1 <= layout.width,
                "{label}: AxisTargets::line {:?} inverted or outside [0, {}]",
                targets.line,
                layout.width
            );
            if let Some(labels_rect) = targets.labels {
                assert!(
                    labels_rect.x0 >= -0.01 && labels_rect.x1 <= layout.width + 0.01,
                    "{label}: drawn tick labels {labels_rect:?} left [0, {}]",
                    layout.width
                );
            }

            // Decode every encoded stroked path point from vello's path stream.
            // Measure how many points vello spends on a single stroked line
            // rather than assuming 2 (vello emits 4 points per stroked segment
            // and elides zero-length lines).
            let mut probe = Scene::new();
            probe.stroke(
                &kurbo::Stroke::new(1.0),
                Affine::IDENTITY,
                ChartInk::LIGHT.axis,
                None,
                &Line::new(Point::new(0.0, 0.0), Point::new(10.0, 0.0)),
            );
            let points_per_line = probe.encoding().path_data.len() / 2;
            assert!(points_per_line >= 2, "fixture check: stroked line points");

            let points: Vec<(f64, f64)> = scene
                .encoding()
                .path_data
                .chunks_exact(2)
                .map(|pair| {
                    (
                        f64::from(f32::from_bits(pair[0])),
                        f64::from(f32::from_bits(pair[1])),
                    )
                })
                .collect();
            let expected_lines = usize::from(layout.plot_width() > 0.0) + ticks.len();
            assert_eq!(
                points.len(),
                expected_lines * points_per_line,
                "{label}: expected {expected_lines} stroked line(s) ({} points), got {} points",
                expected_lines * points_per_line,
                points.len()
            );

            if layout.plot_width() > 0.0 {
                let axis_pts = &points[..points_per_line];
                assert!(
                    axis_pts[0].0 <= axis_pts[1].0 + 1e-4,
                    "{label}: axis line ran right to left ({:?} -> {:?})",
                    axis_pts[0],
                    axis_pts[1]
                );
            }
            for &(x, _) in &points {
                assert!(
                    x >= -1e-4 && x <= layout.width + 1e-4,
                    "{label}: axis or tick mark drew at x={x}, outside [0, {}]",
                    layout.width
                );
            }
        }
    }
}

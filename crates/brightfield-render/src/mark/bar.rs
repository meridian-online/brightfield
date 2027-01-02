//! Bar mark renderer (`barY` and `barX`) and in-bar labels.

use std::collections::HashMap;

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::MarkStackOffset;
use kurbo::Rect;
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap, LabelForm};
use crate::paint::Paint;
use crate::scale::ScaleSet;
use crate::text::{draw_text, TextAnchor};

use super::outline::{is_filled, outline_stroke, Outline};
use super::series::series_column;
use super::stack::{
    column_is_temporal, compute_stacks, offset_is_active, plot_series_rank, snap_interval,
    OrderKeys, StackBucketKey, StackItem,
};
use super::{
    apply_highlight, column_as_f64, column_as_labels, draw_rect_inked, draw_rect_shape,
    inset_rect_sides, mark_side_insets, position_keys, rect_radii, remainder_ink, selected_counts,
    selected_fraction_of, selected_tip, FillColour, HighlightState, MarkOpacity, MarkRenderer,
};

/// Which axis a bar mark is oriented along.
#[derive(Clone, Copy)]
pub enum BarAxis {
    /// `barY`: categorical band on x, value on y, baselined at `y = 0`.
    Y,
    /// `barX`: categorical band on y, value on x, baselined at `x = 0`.
    X,
}

/// Renders bar marks as rectangles spanning a categorical band on one axis and
/// running from a zero baseline to the value on the other.
///
/// The `axis` discriminator is load-bearing in three places, all reading it
/// through [`MarkRenderer::zero_baseline_channel`] or the match below, and all
/// three were wrong for `barX` while this struct was a bare unit: the bars
/// (band read off the wrong scale, so `band_width()` returned `None` and this
/// returned before a single fill), the value axis (never extended to zero), and
/// the baseline inset (never exempted, so the value axis got a 5 px gap at the
/// end the bars are supposed to sit flush against).
///
/// # The part-of-whole reading, and why the axis holds still
///
/// A band-aggregating bar under a live `highlight` gets its per-group selected
/// part projected beside its own additive aggregate (`count` or `sum`): one
/// grouped query, with the predicate inside the aggregate rather than in a
/// `WHERE`. The bar then draws twice: **the whole**, deemphasised, standing for
/// the unfiltered total, and **the selected part** overdrawn on it at full ink
/// from the same baseline. Non-additive aggregates (`avg`, `min`, `max`) carry
/// no selected-part column and draw at rest.
///
/// The consequence worth naming is about the CATEGORY AXIS, not about the ink.
/// Because the selection never reaches the `GROUP BY`, the rows, the grouping,
/// the ranking and any `limit:` above them are all computed from the unfiltered
/// table — so the bands, their order and their pixel positions do not depend on
/// what is selected. A category cannot drop off the axis by being selected
/// against, and a bar cannot change length under a gesture that did not change
/// the data. That property is a consequence of where the predicate sits; it is
/// not enforced anywhere, and moving the predicate into a filter would lose it
/// silently while every test that only reads ink stayed green.
///
/// [`super::RectRenderer`] draws the same device over binned continuous groups; the
/// two share `remainder_ink`, `selected_fraction_of` and `selected_tip` so the
/// categorical and continuous forms cannot drift apart.
pub struct BarRenderer {
    /// Orientation — `Y` for barY, `X` for barX.
    pub axis: BarAxis,
}

/// Where one row of a bar's batch is drawn along the value axis, in the value's
/// own units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BarSpan {
    /// The end nearer the baseline: zero for a row that is not stacked.
    pub(super) from: f64,
    /// The end away from it.
    pub(super) to: f64,
    /// Whether this is the outermost row of its stack, which is where the
    /// stack's label goes.
    outermost: bool,
}

/// Each row's span, `None` for a row with no category or no finite value.
///
/// With `stacked`, the rows that share a category are laid end to end in the
/// order the batch holds them, those below zero downwards from the baseline and
/// the rest upwards, as Observable Plot's `stackY` lays them. Without it each
/// row runs from zero.
pub(super) fn bar_spans(
    bands: &[Option<String>],
    values: &[Option<f64>],
    stacked: bool,
) -> Vec<Option<BarSpan>> {
    // The far end of each stack so far and the row that reached it.
    let mut ends: HashMap<(&str, bool), (f64, usize)> = HashMap::new();
    let mut spans: Vec<Option<BarSpan>> = Vec::with_capacity(values.len());
    for (i, (band, value)) in bands.iter().zip(values).enumerate() {
        let (Some(band), Some(value)) = (band, value.filter(|v| v.is_finite())) else {
            spans.push(None);
            continue;
        };
        let mut from = 0.0;
        if stacked {
            if let Some((end, below)) = ends.get(&(band.as_str(), value < 0.0)).copied() {
                from = end;
                if let Some(below) = &mut spans[below] {
                    below.outermost = false;
                }
            }
            ends.insert((band, value < 0.0), (from + value, i));
        }
        spans.push(Some(BarSpan {
            from,
            to: from + value,
            outermost: true,
        }));
    }
    spans
}

/// Resolve per-row bar spans: explicit `[lo, hi]` interval spans when
/// `interval:` is set, otherwise stacked or zero-baselined spans.
pub(super) fn bar_spans_or_interval(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    bands: &[Option<String>],
    value_col: &str,
    values: &[Option<f64>],
    stacked: bool,
) -> Vec<Option<BarSpan>> {
    if let Some(interval) = &channel_map.style().interval {
        let is_time = column_is_temporal(batch, value_col);
        return bands
            .iter()
            .zip(values)
            .map(|(band, value)| {
                band.as_ref()?;
                let (lo, hi) = snap_interval((*value)?, is_time, interval)?;
                Some(BarSpan {
                    from: lo,
                    to: hi,
                    outermost: true,
                })
            })
            .collect();
    }
    bar_spans_for_mark(batch, channel_map, bands, values, stacked)
}

/// Compute per-row bar spans honouring `z`, `order`, `offset`, and `reverse`.
/// Falls back to [`bar_spans`] when no ordering/offset option is set.
pub(super) fn bar_spans_for_mark(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    bands: &[Option<String>],
    values: &[Option<f64>],
    stacked: bool,
) -> Vec<Option<BarSpan>> {
    let style = channel_map.style();
    let uses_custom_stack = stacked
        && (style.order.is_some()
            || style.reverse
            || offset_is_active(style)
            || !matches!(style.series, brightfield_spec::layout::Series::ByColour));
    if !uses_custom_stack {
        return bar_spans(bands, values, stacked);
    }
    let series_col = series_column(channel_map, Channel::Fill);
    let series_labels = series_col.and_then(|col| column_as_labels(batch, col));
    let order_keys = OrderKeys::of(batch, style, series_col);
    let panels = (!channel_map.facets().is_empty())
        .then(|| crate::facet::row_panels(batch, channel_map.facets()));

    let mut band_ids: HashMap<&str, (u64, f64)> = HashMap::new();
    let mut next_id: u64 = 0;
    let items: Vec<StackItem<'_>> = (0..values.len())
        .filter_map(|row| {
            let band = bands[row].as_deref()?;
            let value = values[row].filter(|v| v.is_finite())?;
            let panel = panels.as_ref().map_or(0, |p| p[row]);
            let (band_id, pos) = *band_ids.entry(band).or_insert_with(|| {
                let id = next_id;
                next_id += 1;
                (id, id as f64)
            });
            Some(StackItem {
                row,
                panel,
                bucket: StackBucketKey::Band(band_id),
                pos,
                series: series_labels
                    .as_ref()
                    .and_then(|labels| labels[row].as_deref()),
                order_key: order_keys.as_ref().and_then(|k| k.get(row)),
                value,
            })
        })
        .collect();
    compute_stacks(
        values.len(),
        items,
        style.order.as_ref(),
        style.reverse,
        style.offset.unwrap_or(MarkStackOffset::None),
        channel_map.stack_series_rank(),
    )
    .into_iter()
    .map(|sp| {
        sp.map(|sp| BarSpan {
            from: sp.from,
            to: sp.to,
            outermost: sp.outermost,
        })
    })
    .collect()
}

/// The lowest and highest ends of the stacks `channel_map`'s bar draws from
/// `batch`, or `None` for a mark that does not stack or a band axis that is not
/// a band. A waffle with no categories is one stack. On a plot split into small multiples a stack starts again in each
/// panel, and the ends are over every panel's stacks.
pub(crate) fn stacked_extent(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<(f64, f64)> {
    let stack = channel_map.bar_stack()?;
    let mut bands = match channel_map.get(stack.band) {
        Some(column) => {
            let band_scale = scales.get(stack.band)?;
            band_scale.band_width()?;
            position_keys(batch, column, band_scale)?
        }
        None if stack.whole => vec![Some(String::new()); batch.num_rows()],
        None => return None,
    };
    if !channel_map.facets().is_empty() {
        let panels = crate::facet::row_panels(batch, channel_map.facets());
        for (band, panel) in bands.iter_mut().zip(panels) {
            if let Some(band) = band {
                *band = format!("{panel} {band}");
            }
        }
    }
    let value_col = channel_map.get(stack.value)?;
    let values = column_as_f64(batch, value_col)?;
    let spans = if stack.whole {
        bar_spans(&bands, &values, true)
    } else {
        // The bands are named by panel here, so the order of the series is asked
        // for over the plain ones, as the small charts are drawn in it.
        let axis = match stack.band {
            Channel::Y => BarAxis::X,
            _ => BarAxis::Y,
        };
        let rank = (!channel_map.facets().is_empty())
            .then(|| BarRenderer { axis }.plot_stack_series_rank(batch, channel_map))
            .flatten();
        let held = rank.map(|rank| {
            let mut held = channel_map.clone();
            held.set_stack_series_rank(rank);
            held
        });
        let channel_map = held.as_ref().unwrap_or(channel_map);
        bar_spans_or_interval(batch, channel_map, &bands, value_col, &values, true)
    };
    spans
        .into_iter()
        .flatten()
        .map(|span| (span.from.min(span.to), span.from.max(span.to)))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// A stretch of one bar in one colour: neighbouring rows of a stack that are
/// drawn alike, as one rectangle. Drawn row by row, a stack of a thousand rows
/// would be a thousand slivers thinner than a pixel, whose soft edges let the
/// surface through.
struct BarRun {
    centre: f64,
    from: f64,
    to: f64,
    /// The fill, or `None` for a bar drawn as an outline.
    colour: Option<Color>,
    /// The outline and its width.
    line: Option<(Color, f64)>,
}

/// Padding between an in-bar label and the bar's tip, in logical pixels.
const BAR_LABEL_PAD: f64 = 6.0;

/// Font size for an in-bar label. One step below the private `TEXT_MARK_SIZE`
/// a `text` mark draws at — named rather than linked, since a doc link does not
/// get to widen an API: the label annotates a mark rather than being one, and
/// it has to fit inside a band.
///
/// `pub` because a test that reads a label back off a raster has to draw the
/// same string at the same size to compare against, and a second copy of this
/// number in the test would be free to drift from this one — which is the
/// drift that would make such a test go red for a reason that is not a defect.
pub const BAR_LABEL_SIZE: f32 = 10.0;

/// Minimum font size (px) a horizontal bar's in-bar or tip label scales down to
/// when the y-axis bands are tighter than [`BAR_LABEL_SIZE`] + descent.
const MIN_BAR_LABEL_SIZE: f32 = 7.5;

/// Descent fraction matching `axis::DESCENT` for conservative label bounding boxes.
const BAR_LABEL_DESCENT: f64 = 0.25;

/// One horizontal (`barX`) count/percentage label planned for drawing, with
/// its exact font size and plot-local bounding box.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedBarXLabel {
    /// Formatted count, percentage, or `part / whole` fraction text.
    pub text: String,
    /// Horizontal anchor coordinate.
    pub x: f64,
    /// Baseline y coordinate.
    pub y: f64,
    /// Font size drawn for this plot's horizontal bar labels.
    pub size: f32,
    /// Horizontal text anchor relative to `x`.
    pub anchor: TextAnchor,
    /// Resolved fill colour (knockout inside bar, mark ink outside).
    pub colour: Color,
    /// Plot-local bounding box covering ascent and descent.
    pub rect: Rect,
}

/// Choose the font size for horizontal (`barX`) labels given the distance
/// `band_step` between adjacent bar centres.
fn bar_x_label_size(band_step: f64) -> f32 {
    let full_height = f64::from(BAR_LABEL_SIZE) * (1.0 + BAR_LABEL_DESCENT);
    if !band_step.is_finite() || band_step >= full_height {
        BAR_LABEL_SIZE
    } else {
        (((band_step - 0.5).max(0.0)) / (1.0 + BAR_LABEL_DESCENT))
            .clamp(f64::from(MIN_BAR_LABEL_SIZE), f64::from(BAR_LABEL_SIZE)) as f32
    }
}

/// Plan the labels for a horizontal (`barX`) mark layer: adapts font size to
/// `band_step` when rows are tightly packed and skips any label whose bounding
/// box would intersect an already-placed label.
///
/// Shared by [`BarRenderer::render`] and layout-inspection callers so reported
/// bounding boxes match the rendered glyphs.
#[must_use]
pub fn plan_bar_x_labels(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
    highlight: Option<&HighlightState>,
) -> Vec<PlacedBarXLabel> {
    let Some(label_form) = channel_map.label() else {
        return Vec::new();
    };
    let (filtered_batch, held_cm, remapped_highlight);
    let (batch, channel_map, highlight) = match super::filter_rows_for_mark(batch, channel_map) {
        super::MarkFilterRows::Unfiltered => (batch, channel_map, highlight),
        super::MarkFilterRows::MissingColumn(_) => return Vec::new(),
        super::MarkFilterRows::Filtered { batch: kept, rows } => {
            if rows.is_empty() {
                return Vec::new();
            }
            let base = super::hold_opacity_ranges(channel_map, batch);
            held_cm = base.with_rows(&rows).unwrap_or(base);
            filtered_batch = kept;
            remapped_highlight = highlight.map(|held| {
                let lit: Vec<bool> = rows.iter().map(|&row| (held.predicate)(row)).collect();
                HighlightState {
                    predicate: Box::new(move |i| lit.get(i).copied().unwrap_or(true)),
                    otherwise: held.otherwise.clone(),
                }
            });
            (&filtered_batch, &held_cm, remapped_highlight.as_ref())
        }
    };
    let (Some(band_col), Some(value_col)) =
        (channel_map.get(Channel::Y), channel_map.get(Channel::X))
    else {
        return Vec::new();
    };
    let (Some(band_scale), Some(value_scale)) = (scales.get(Channel::Y), scales.get(Channel::X))
    else {
        return Vec::new();
    };
    let Some(band_step) = band_scale.band_step() else {
        return Vec::new();
    };
    let (Some(band_str), Some(value_f64)) = (
        position_keys(batch, band_col, band_scale),
        column_as_f64(batch, value_col),
    ) else {
        return Vec::new();
    };

    let baseline = value_scale.map_f64(0.0);
    let counts = selected_counts(batch);
    let drawn_total = (label_form == LabelForm::Percent)
        .then(|| value_f64.iter().filter_map(|v| *v).sum::<f64>());
    let opacity = MarkOpacity::of(channel_map, batch);
    let fill_colour = FillColour::of(scales, channel_map, batch);
    let size = bar_x_label_size(band_step);
    let centre_offset = label_baseline_offset(size);

    let spans = bar_spans_or_interval(
        batch,
        channel_map,
        &band_str,
        value_col,
        &value_f64,
        channel_map.bar_stack().is_some(),
    );
    let mut placed_labels: Vec<PlacedBarXLabel> = Vec::with_capacity(batch.num_rows());
    for i in 0..batch.num_rows() {
        let Some(cat) = band_str[i].as_deref() else {
            continue;
        };
        // A stack is labelled once, with its total, at its outer end.
        let Some(BarSpan {
            to: value,
            outermost: true,
            ..
        }) = spans[i]
        else {
            continue;
        };
        let Some(centre) = band_scale.map_category(cat) else {
            continue;
        };
        let tip = value_scale.map_f64(value);
        let selected = counts.as_ref().and_then(|c| *c.get(i)?);
        let selected_edge = selected_fraction_of(counts.as_ref(), i, value)
            .map(|fraction| selected_tip(baseline, tip, fraction));
        let Some(text) = bar_label(label_form, value, selected, drawn_total) else {
            continue;
        };
        let width = crate::text::measure_width(&text, size);
        let ink = fill_colour.resolve(i);
        let row_deemphasised = highlight.is_some_and(|hs| !(hs.predicate)(i));
        let knockout = if label_sits_on_deemphasised_fill(
            BarAxis::X,
            baseline,
            tip,
            width,
            counts.is_some(),
            selected_edge,
            row_deemphasised,
        ) {
            scales.ink().on_deemphasised
        } else {
            scales.ink().on_solid
        };
        let placed = place_bar_label(width, baseline, tip, ink, knockout);
        let x = placed.at + channel_map.style().dx;
        let y = centre + centre_offset + channel_map.style().dy;
        let (x0, x1) = match placed.anchor {
            TextAnchor::Start => (x, x + width),
            TextAnchor::Middle => (x - width / 2.0, x + width / 2.0),
            TextAnchor::End => (x - width, x),
        };
        let rect = Rect::new(
            x0,
            y - f64::from(size),
            x1,
            y + f64::from(size) * BAR_LABEL_DESCENT,
        );
        let overlaps = placed_labels.iter().any(|other| {
            other.rect.x0 < rect.x1
                && rect.x0 < other.rect.x1
                && other.rect.y0 < rect.y1
                && rect.y0 < other.rect.y1
        });
        if overlaps {
            continue;
        }
        placed_labels.push(PlacedBarXLabel {
            text,
            x,
            y,
            size,
            anchor: placed.anchor,
            colour: opacity.apply(placed.colour, i),
            rect,
        });
    }
    placed_labels
}

/// Format one number for an in-bar label.
///
/// Integral values print without a decimal point — a count of rows is the
/// common case and `1234.0` reads as a measurement rather than a tally.
fn label_number(v: f64) -> String {
    if (v.fract()).abs() < f64::EPSILON {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// The text of one bar's label: the whole at rest, and `part / whole` once the
/// batch carries a selected count for this group.
///
/// `share` is the denominator [`LabelForm::Percent`] takes its percentages
/// against — the sum of the values this mark drew. `None` (or a non-positive
/// sum) drops back to the count form rather than dividing by nothing, so a
/// percentage is never printed against a denominator that does not exist.
fn bar_label(
    form: LabelForm,
    value: f64,
    selected: Option<f64>,
    share: Option<f64>,
) -> Option<String> {
    let (whole, part) = match form {
        LabelForm::Count => (label_number(value), selected.map(label_number)),
        LabelForm::Percent => {
            let total = share.filter(|t| *t > 0.0)?;
            let pct = |v: f64| format!("{:.0}%", 100.0 * v / total);
            (pct(value), selected.map(pct))
        }
    };
    Some(match part {
        Some(part) => format!("{part} / {whole}"),
        None => whole,
    })
}

/// Where an in-bar label goes, and in what ink.
///
/// Inside the bar against its tip when the bar is long enough to hold the text
/// and the padding, knocked out in the caller-supplied knockout ink
/// ([`crate::ink::ChartInk::on_solid`] on a solid bar, [`crate::ink::ChartInk::on_deemphasised`] on a
/// ghosted bar); just past the tip otherwise, in the bar's own colour so it
/// reads against the plot surface.
///
/// The fallback is what makes the label honest on a ranked chart: the whole
/// point of ranking is that the last bars are short, and a label that silently
/// vanished on them would leave exactly the rows a reader most needs a number
/// for unlabelled.
struct LabelPlacement {
    /// The anchor position along the VALUE axis.
    at: f64,
    anchor: TextAnchor,
    colour: Color,
}

/// Whether an in-bar label at the tip end of a bar sits over the deemphasised
/// (ghosted) fill rather than the solid mark fill.
///
/// For a part-of-whole bar (`has_selected_counts`), the whole bar is drawn
/// deemphasised and any selected subset is overdrawn solid from `baseline` to
/// `selected_edge`. The label sits over deemphasised fill whenever the solid
/// overdraw stops short of the label's midpoint along the value axis, covering
/// both fully deemphasised bars (`selected_edge = None`) and partially selected
/// bars whose tip end stays ghosted. For a regular bar, it follows the
/// row-level highlight predicate (`row_deemphasised`).
fn label_sits_on_deemphasised_fill(
    axis: BarAxis,
    baseline: f64,
    tip: f64,
    needed: f64,
    has_selected_counts: bool,
    selected_edge: Option<f64>,
    row_deemphasised: bool,
) -> bool {
    if has_selected_counts {
        let span_abs = (tip - baseline).abs();
        let label_mid_from_base = match axis {
            BarAxis::X => span_abs - BAR_LABEL_PAD - needed / 2.0,
            BarAxis::Y => span_abs - BAR_LABEL_PAD,
        };
        let solid_extent = selected_edge.map_or(0.0, |edge| (edge - baseline).abs());
        solid_extent < label_mid_from_base
    } else {
        row_deemphasised
    }
}

/// Place a label on a bar running from `base` to `tip` in pixels.
///
/// `needed` is the extent the text occupies **along the bar's own axis**: its
/// width for a horizontal bar, its cap height for a vertical one. The caller
/// knows which because the caller knows the orientation; passing the wrong one
/// puts every short bar's label on the wrong side of its tip.
///
/// `knockout` is the mode-resolved ink for a label that fits inside the bar
/// ([`crate::ink::ChartInk::on_solid`] over solid fill, [`crate::ink::ChartInk::on_deemphasised`] over
/// a deemphasised fill). `ink` is used when the label falls outside the bar.
fn place_bar_label(
    needed: f64,
    base: f64,
    tip: f64,
    ink: Color,
    knockout: Color,
) -> LabelPlacement {
    let width = needed;
    let span = tip - base;
    let direction = if span < 0.0 { -1.0 } else { 1.0 };
    if span.abs() >= width + 2.0 * BAR_LABEL_PAD {
        LabelPlacement {
            at: tip - direction * BAR_LABEL_PAD,
            anchor: if direction > 0.0 {
                TextAnchor::End
            } else {
                TextAnchor::Start
            },
            colour: knockout,
        }
    } else {
        LabelPlacement {
            at: tip + direction * BAR_LABEL_PAD,
            anchor: if direction > 0.0 {
                TextAnchor::Start
            } else {
                TextAnchor::End
            },
            colour: ink,
        }
    }
}

/// Vertical offset from a band's centre to the text baseline of a label
/// centred in it, for a font of `size`.
///
/// Half the cap height, near enough: [`draw_text`] positions by BASELINE, so
/// centring means dropping the baseline by half the height of the digits.
fn label_baseline_offset(size: f32) -> f64 {
    f64::from(size) * 0.35
}

impl MarkRenderer for BarRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let (band_channel, value_channel) = match self.axis {
            BarAxis::Y => (Channel::X, Channel::Y),
            BarAxis::X => (Channel::Y, Channel::X),
        };

        let band_col = match channel_map.get(band_channel) {
            Some(c) => c,
            None => return,
        };
        let value_col = match channel_map.get(value_channel) {
            Some(c) => c,
            None => return,
        };
        let band_scale = match scales.get(band_channel) {
            Some(s) => s,
            None => return,
        };
        let value_scale = match scales.get(value_channel) {
            Some(s) => s,
            None => return,
        };

        let band_width = match band_scale.band_width() {
            Some(bw) => bw,
            None => return,
        };

        let band_str = match position_keys(batch, band_col, band_scale) {
            Some(v) => v,
            None => return,
        };
        let value_f64 = match column_as_f64(batch, value_col) {
            Some(v) => v,
            None => return,
        };

        // Baseline: 0 mapped through the value scale.
        let baseline = value_scale.map_f64(0.0);

        // The per-group counts of selected rows, when a live highlight put them
        // in the batch. Their presence is what turns each bar into a
        // denominator with a part drawn inside it.
        let counts = selected_counts(batch);
        // The denominator a percentage label is a percentage OF: the values
        // this mark drew, summed. Computed once, and only when a label asked
        // for it.
        let label_form = channel_map.label();
        let drawn_total = (label_form == Some(LabelForm::Percent))
            .then(|| value_f64.iter().filter_map(|v| *v).sum::<f64>());
        let insets = mark_side_insets(channel_map);
        let radii = rect_radii(channel_map);
        let paint = Paint::of(channel_map, batch, outline_stroke());
        let filled = is_filled(channel_map, scales);
        let outline = Outline::of(scales, channel_map, batch);
        let fill_colour = FillColour::of(scales, channel_map, batch);

        let spans = bar_spans_or_interval(
            batch,
            channel_map,
            &band_str,
            value_col,
            &value_f64,
            channel_map.bar_stack().is_some(),
        );
        let mut runs: Vec<BarRun> = Vec::new();
        // The run each stack is still growing, by category and side of zero.
        let mut growing: HashMap<(&str, bool), usize> = HashMap::new();
        // The labels of vertical bars, drawn over every bar.
        let mut labels: Vec<(String, f64, f64, Color)> = Vec::new();
        // `inset_rect_sides` orders both axes, so a bar below zero draws from
        // its tip to where it starts.
        let bar_rect = |centre: f64, from: f64, to: f64| {
            let (band_lo, band_hi) = (centre - band_width / 2.0, centre + band_width / 2.0);
            let (a, b) = (value_scale.map_f64(from), value_scale.map_f64(to));
            let (val_lo, val_hi) = (a.min(b), a.max(b));
            match self.axis {
                BarAxis::Y => inset_rect_sides(band_lo, val_lo, band_hi, val_hi, insets),
                BarAxis::X => inset_rect_sides(val_lo, band_lo, val_hi, band_hi, insets),
            }
        };

        let n = batch.num_rows();
        for i in 0..n {
            let cat = match band_str[i].as_deref() {
                Some(c) => c,
                None => continue,
            };
            let Some(span) = spans[i] else {
                continue;
            };
            let value = span.to;

            let centre = match band_scale.map_category(cat) {
                Some(p) => p,
                None => continue,
            };
            let tip = value_scale.map_f64(value);

            let ink = fill_colour.resolve(i);
            // The whole bar. Deemphasised when this mark carries per-group
            // selected counts — it is about to become the denominator behind a
            // part — and otherwise exactly as before. Identical to
            // `RectRenderer`'s choice, through the same two helpers.
            let muted = |ink| {
                if counts.is_some() {
                    remainder_ink(ink, i, highlight)
                } else {
                    apply_highlight(ink, i, highlight)
                }
            };
            let line = outline.as_ref().map(|stroke| stroke.colour(i));
            // A bar with a selected part has it drawn over the whole straight
            // away. Any other row joins the run its stack is growing when it
            // is drawn alike, and the runs are drawn below.
            let whole = if counts.is_some() {
                let whole = bar_rect(centre, span.from, span.to);
                if let Some(rect) = whole {
                    draw_rect_shape(
                        &paint,
                        scene,
                        i,
                        rect,
                        radii,
                        (filled.then(|| muted(ink)), line.map(muted)),
                    );
                }
                whole
            } else {
                let colour = filled.then(|| paint.fill_colour(muted(ink), i));
                let line = line.map(|line| (paint.stroke_colour(muted(line), i), paint.width(i)));
                let side = (cat, value < 0.0);
                match growing.get(&side).map(|&run| &mut runs[run]) {
                    // An outlined row keeps an outline of its own.
                    Some(run) if run.to == span.from && run.colour == colour && line.is_none() => {
                        run.to = span.to;
                    }
                    _ => {
                        growing.insert(side, runs.len());
                        runs.push(BarRun {
                            centre,
                            from: span.from,
                            to: span.to,
                            colour,
                            line,
                        });
                    }
                }
                None
            };

            // The selected part, overdrawn on the whole from the same baseline.
            // The bar itself did not move, so the part reads as a fraction of a
            // total still on the page.
            let selected = counts.as_ref().and_then(|c| *c.get(i)?);
            let selected_edge = selected_fraction_of(counts.as_ref(), i, value).map(|fraction| {
                let edge = selected_tip(baseline, tip, fraction);
                if let Some(whole_rect) = whole {
                    let (lo, hi) = (baseline.min(edge), baseline.max(edge));
                    let part = match self.axis {
                        BarAxis::Y => {
                            let y0 = lo.clamp(whole_rect.y0, whole_rect.y1);
                            let y1 = hi.clamp(whole_rect.y0, whole_rect.y1);
                            (y1 - y0 >= f64::EPSILON)
                                .then(|| Rect::new(whole_rect.x0, y0, whole_rect.x1, y1))
                        }
                        BarAxis::X => {
                            let x0 = lo.clamp(whole_rect.x0, whole_rect.x1);
                            let x1 = hi.clamp(whole_rect.x0, whole_rect.x1);
                            (x1 - x0 >= f64::EPSILON)
                                .then(|| Rect::new(x0, whole_rect.y0, x1, whole_rect.y1))
                        }
                    };
                    if let Some(part) = part {
                        draw_rect_shape(
                            &paint,
                            scene,
                            i,
                            part,
                            radii,
                            (filled.then_some(ink), line),
                        );
                    }
                }
                edge
            });

            // The number, printed on the bar it belongs to. Horizontal bars
            // (`BarAxis::X`) plan and draw their labels together below so tight
            // row bands scale cleanly without colliding vertically
            // (`eight_row_barx_count_and_fraction_labels_do_not_overlap`).
            if matches!(self.axis, BarAxis::Y) && span.outermost {
                if let Some(text) =
                    label_form.and_then(|form| bar_label(form, value, selected, drawn_total))
                {
                    let centre_offset = label_baseline_offset(BAR_LABEL_SIZE);
                    let needed = f64::from(BAR_LABEL_SIZE);
                    let row_deemphasised = highlight.is_some_and(|hs| !(hs.predicate)(i));
                    let knockout = if label_sits_on_deemphasised_fill(
                        self.axis,
                        baseline,
                        tip,
                        needed,
                        counts.is_some(),
                        selected_edge,
                        row_deemphasised,
                    ) {
                        scales.ink().on_deemphasised
                    } else {
                        scales.ink().on_solid
                    };
                    let placed = place_bar_label(needed, baseline, tip, ink, knockout);
                    labels.push((
                        text,
                        centre + channel_map.style().dx,
                        placed.at + centre_offset + channel_map.style().dy,
                        paint.marker_colour(placed.colour, i),
                    ));
                }
            }
        }

        for run in &runs {
            if let Some(rect) = bar_rect(run.centre, run.from, run.to) {
                draw_rect_inked(&paint, scene, rect, radii, run.colour, run.line);
            }
        }
        for (text, x, y, colour) in &labels {
            // A vertical bar's label is centred across the band and sits at the
            // tip; the anchor that runs along the value axis has no horizontal
            // meaning there.
            draw_text(
                scene,
                text,
                *x,
                *y,
                BAR_LABEL_SIZE,
                *colour,
                TextAnchor::Middle,
            );
        }

        if matches!(self.axis, BarAxis::X) && label_form.is_some() {
            for label in plan_bar_x_labels(batch, channel_map, scales, highlight) {
                draw_text(
                    scene,
                    &label.text,
                    label.x,
                    label.y,
                    label.size,
                    label.colour,
                    label.anchor,
                );
            }
        }
    }

    fn zero_baseline_channel(&self) -> Option<Channel> {
        // Bars baseline at zero on the VALUE axis, so that axis's domain has to
        // include 0. Answering Y unconditionally is what left barX's value axis
        // starting at the data minimum and its baseline end inset off the frame.
        match self.axis {
            BarAxis::Y => Some(Channel::Y),
            BarAxis::X => Some(Channel::X),
        }
    }

    fn zero_baseline_channel_for_map(&self, channel_map: &ChannelMap) -> Option<Channel> {
        if channel_map.style().interval.is_some() {
            return None;
        }
        self.zero_baseline_channel()
    }

    fn plot_stack_series_rank(
        &self,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
    ) -> Option<HashMap<Option<String>, usize>> {
        let style = channel_map.style();
        if style.interval.is_some() || channel_map.bar_stack().is_none() {
            return None;
        }
        let uses_custom_stack = style.order.is_some()
            || style.reverse
            || offset_is_active(style)
            || !matches!(style.series, brightfield_spec::layout::Series::ByColour);
        if !uses_custom_stack {
            return None;
        }
        let (band_channel, value_channel) = match self.axis {
            BarAxis::Y => (Channel::X, Channel::Y),
            BarAxis::X => (Channel::Y, Channel::X),
        };
        let bands = column_as_labels(batch, channel_map.get(band_channel)?)?;
        let values = column_as_f64(batch, channel_map.get(value_channel)?)?;
        let series_col = series_column(channel_map, Channel::Fill);
        let series_labels = series_col.and_then(|col| column_as_labels(batch, col));
        let mut band_ids: HashMap<&str, (u64, f64)> = HashMap::new();
        let mut next_id: u64 = 0;
        let items: Vec<StackItem<'_>> = (0..values.len())
            .filter_map(|row| {
                let band = bands[row].as_deref()?;
                let value = values[row].filter(|v| v.is_finite())?;
                let (band_id, pos) = *band_ids.entry(band).or_insert_with(|| {
                    let id = next_id;
                    next_id += 1;
                    (id, id as f64)
                });
                Some(StackItem {
                    row,
                    panel: 0,
                    bucket: StackBucketKey::Band(band_id),
                    pos,
                    series: series_labels
                        .as_ref()
                        .and_then(|labels| labels[row].as_deref()),
                    order_key: None,
                    value,
                })
            })
            .collect();
        plot_series_rank(&items, style)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use peniko::Color;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap, LabelForm};
    use crate::ink::ChartInk;
    use crate::scale::{infer_scales, Scale, ScaleSet};
    use crate::text::TextAnchor;

    use super::super::{
        deemphasise, HighlightState, HighlightStyle, Interpolation, SELECTED_COUNT_COLUMN,
    };
    use super::{
        bar_label, label_sits_on_deemphasised_fill, place_bar_label, BarAxis, BarRenderer,
        MarkRenderer,
    };

    /// The axis of a bar split into small charts is fitted to the stacks the small
    /// charts draw, with one order of the series in all of them. The peak of `C` is
    /// in the second small chart, over the category `B` peaks past in the first.
    #[test]
    fn a_split_stream_of_bars_is_fitted_in_the_order_it_is_drawn_in() {
        use crate::facet::{FacetGrid, FacetValues, MeasuredFacets};
        use crate::layout::ChartLayout;
        use crate::mark::{default_renderers, find_renderer};
        use brightfield_spec::vocab::MarkKind;

        let words = |values: Vec<&str>| Arc::new(StringArray::from(values)) as _;
        let batch = RecordBatch::try_from_iter([
            (
                "panel",
                words([["P1"; 6], ["P2"; 6]].concat()) as arrow::array::ArrayRef,
            ),
            ("cat", words([["K1"; 3], ["K2"; 3]].concat().repeat(2))),
            ("s", words(["A", "B", "C"].repeat(4))),
            (
                "v",
                Arc::new(Float64Array::from(vec![
                    20.0, 1.0, 1.0, 1.0, 10.0, 1.0, 1.0, 1.0, 12.0, 1.0, 1.0, 1.0,
                ])),
            ),
        ])
        .expect("the rows");
        let registry = default_renderers();
        for (kind, band, value) in [
            (MarkKind::BarY, Channel::X, Channel::Y),
            (MarkKind::BarX, Channel::Y, Channel::X),
        ] {
            for options in ["offset: wiggle", "offset: wiggle, order: appearance"] {
                let text = format!(
                    "plot:\n- {{ mark: {kind}, data: {{ from: t }}, {}: cat, {}: v, fill: s, fx: panel, {options} }}\n",
                    band.wire_name(),
                    value.wire_name(),
                );
                let spec = brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
                    .expect("parses")
                    .spec;
                let Some(brightfield_spec::ast::Component::Plot(plot)) = &spec.root else {
                    panic!("a plot");
                };
                let brightfield_spec::ast::Component::Mark(mark) = &plot.items[0] else {
                    panic!("a mark");
                };
                let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
                let scales = infer_scales(&batch, &map, (0.0, 100.0), (100.0, 0.0));
                let fitted = super::stacked_extent(&batch, &map, &scales).expect("the axis");

                let mut held = map.clone();
                let rank = find_renderer(&registry, kind)
                    .expect("a renderer")
                    .plot_stack_series_rank(&batch, &map)
                    .expect("an order");
                held.set_stack_series_rank(rank);
                let values = FacetValues::of([(&batch, map.facets())], &MeasuredFacets::default())
                    .expect("split");
                let grid = FacetGrid::new(values, ChartLayout::new(640.0, 320.0));
                let panels = grid.split(&batch, map.facets());
                assert_eq!(panels.len(), 2);
                let drawn = panels
                    .iter()
                    .flat_map(|panel| {
                        let bands = super::column_as_labels(&panel.batch, "cat").expect("bands");
                        let sizes = super::column_as_f64(&panel.batch, "v").expect("sizes");
                        super::bar_spans_for_mark(&panel.batch, &held, &bands, &sizes, true)
                    })
                    .flatten()
                    .map(|span| (span.from.min(span.to), span.from.max(span.to)))
                    .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
                    .expect("bars");
                assert!(
                    (fitted.0 - drawn.0).abs() < 1e-9 && (fitted.1 - drawn.1).abs() < 1e-9,
                    "{kind} {options}: fitted {fitted:?}, drawn {drawn:?}"
                );
            }
        }
    }

    #[test]
    fn bar_renderer_rects() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "category".to_string());
        cm.insert(Channel::Y, "value".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        let renderer = BarRenderer { axis: BarAxis::Y };
        renderer.render(&mut scene, &batch, &cm, &scales, None);

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "scene should have path tags after rendering 2 bar rects"
        );
    }

    #[test]
    fn bar_renderer_band_width_proportional() {
        // Verify that band widths are proportional to the category count.
        let scale = Scale::Band {
            categories: vec!["a".to_string(), "b".to_string()],
            range_start: 0.0,
            range_end: 200.0,
            padding: 0.1,
            spacing: None,
        };
        let bw = scale.band_width().expect("should compute band width");
        // 2 categories in 200px: each band is 100px, with 10% padding = 90px
        assert!(
            (bw - 90.0).abs() < f64::EPSILON,
            "band width should be 90.0, got {bw}"
        );
    }

    // --- the in-bar label ---

    /// **What a label SAYS**, for both forms and both states. This is the
    /// content pin the raster gate cites: that gate measures where the label is
    /// drawn and how much of it there is, which cannot tell `6` from `9`.
    ///
    /// The `part / whole` form is what makes the label the in-bar reading of
    /// the geometry rather than a restatement of the axis: it is the same two
    /// numbers the deemphasised whole and the solid part are drawn from.
    #[test]
    fn a_label_reads_the_whole_at_rest_and_part_of_whole_under_a_selection() {
        let count = |v, s, share| bar_label(LabelForm::Count, v, s, share);
        assert_eq!(count(1234.0, None, None).as_deref(), Some("1234"));
        assert_eq!(
            count(1234.0, Some(567.0), None).as_deref(),
            Some("567 / 1234")
        );
        // A group with nothing selected says so. Zero and "not selected at all"
        // are different answers, and only the first has a numerator to print.
        assert_eq!(count(12.0, Some(0.0), None).as_deref(), Some("0 / 12"));
        // A count is integral; a mean is not, and neither is printed as the
        // other.
        assert_eq!(count(12.5, None, None).as_deref(), Some("12.5"));

        let pct = |v, s, share| bar_label(LabelForm::Percent, v, s, share);
        assert_eq!(pct(25.0, None, Some(100.0)).as_deref(), Some("25%"));
        assert_eq!(
            pct(25.0, Some(5.0), Some(100.0)).as_deref(),
            Some("5% / 25%")
        );
        // Both percentages are of the SAME denominator — the values the mark
        // drew — so the pair reads as a part of a whole on one base rather than
        // as two unrelated fractions.
        assert_eq!(
            pct(50.0, Some(25.0), Some(200.0)).as_deref(),
            Some("12% / 25%")
        );
    }

    /// A percentage of nothing is not printed as `NaN%` or as `0%`: with no
    /// denominator there is no percentage, and the label is dropped.
    #[test]
    fn a_percentage_with_no_denominator_is_not_printed() {
        assert_eq!(bar_label(LabelForm::Percent, 1.0, None, None), None);
        assert_eq!(bar_label(LabelForm::Percent, 1.0, None, Some(0.0)), None);
        // The count form has no denominator to want, so it survives.
        assert!(bar_label(LabelForm::Count, 1.0, None, None).is_some());
    }

    /// **A label too long for its bar goes outside it, in the bar's own ink.**
    ///
    /// The fallback is what keeps a ranked chart honest: ranking is what makes
    /// the last bars short, so a label that vanished when it did not fit would
    /// leave unlabelled exactly the rows a reader most needs a number for.
    ///
    /// The extents are literals rather than read off [`BAR_LABEL_PAD`], for the
    /// reason the sub-pixel selection test gives: a test taking its expectation
    /// from the constant it checks passes at every value of that constant.
    #[test]
    fn a_label_that_does_not_fit_is_drawn_past_the_tip_instead_of_inside_it() {
        let ink = Color::new([0.0, 0.5, 0.8, 1.0]);
        let knockout = ChartInk::LIGHT.on_solid;
        // A 200px bar and a 40px label: it fits, so the label is knocked out of
        // the fill and anchored at the tip end.
        let inside = place_bar_label(40.0, 100.0, 300.0, ink, knockout);
        assert!(
            inside.at < 300.0 && inside.at > 260.0,
            "an inside label sits at the tip, inset: {}",
            inside.at
        );
        assert!(matches!(inside.anchor, TextAnchor::End));
        assert_eq!(
            inside.colour.components, knockout.components,
            "a label on the fill takes the caller-supplied knockout ink"
        );

        // The same label on a 20px bar does not fit, so it goes past the tip in
        // the bar's own ink — which reads against the plot surface.
        let outside = place_bar_label(40.0, 100.0, 120.0, ink, knockout);
        assert!(
            outside.at > 120.0,
            "an outside label is past the tip: {}",
            outside.at
        );
        assert!(matches!(outside.anchor, TextAnchor::Start));
        assert_eq!(outside.colour.components, ink.components);

        // A bar growing the other way takes the same treatment mirrored — a
        // `barY` runs up the frame, where pixel y DECREASES.
        let down = place_bar_label(40.0, 300.0, 280.0, ink, knockout);
        assert!(
            down.at < 280.0,
            "the fallback follows the bar's direction: {}",
            down.at
        );
        assert!(matches!(down.anchor, TextAnchor::End));
    }

    /// `label_sits_on_deemphasised_fill` classifies fully ghosted, partially
    /// selected, fully selected, and row-highlighted bars in both orientations
    /// and directions.
    #[test]
    fn label_sits_on_deemphasised_fill_covers_ghosted_partial_and_solid_bars() {
        // Horizontal bar from 100 to 300 (span 200), 40px label at tip end:
        // label midpoint sits at 200 - 6 - 20 = 174px from baseline (x = 274).
        assert!(label_sits_on_deemphasised_fill(
            BarAxis::X,
            100.0,
            300.0,
            40.0,
            true,
            None,
            false
        ));
        // Half selected (solid ends at 200, well short of label midpoint 274).
        assert!(label_sits_on_deemphasised_fill(
            BarAxis::X,
            100.0,
            300.0,
            40.0,
            true,
            Some(200.0),
            false
        ));
        // Nearly fully selected (solid ends at 285, past label midpoint 274).
        assert!(!label_sits_on_deemphasised_fill(
            BarAxis::X,
            100.0,
            300.0,
            40.0,
            true,
            Some(285.0),
            false
        ));
        // Fully selected (solid reaches the tip).
        assert!(!label_sits_on_deemphasised_fill(
            BarAxis::X,
            100.0,
            300.0,
            40.0,
            true,
            Some(300.0),
            false
        ));
        // Negative horizontal bar from 300 down to 100 (span 200), half selected
        // (solid ends at 200, distance 100 from baseline < 174).
        assert!(label_sits_on_deemphasised_fill(
            BarAxis::X,
            300.0,
            100.0,
            40.0,
            true,
            Some(200.0),
            false
        ));
        // Vertical bar growing upward from y=300 to y=100 (span 200), label
        // midpoint sits at 200 - 6 = 194px from baseline (y = 106).
        assert!(label_sits_on_deemphasised_fill(
            BarAxis::Y,
            300.0,
            100.0,
            10.0,
            true,
            Some(150.0),
            false
        ));
        assert!(!label_sits_on_deemphasised_fill(
            BarAxis::Y,
            300.0,
            100.0,
            10.0,
            true,
            Some(100.0),
            false
        ));
        // Row-level highlight without selected counts follows row_deemphasised.
        assert!(label_sits_on_deemphasised_fill(
            BarAxis::X,
            100.0,
            300.0,
            40.0,
            false,
            None,
            true
        ));
        assert!(!label_sits_on_deemphasised_fill(
            BarAxis::X,
            100.0,
            300.0,
            40.0,
            false,
            None,
            false
        ));
    }

    /// **An in-bar label on a ghosted bar uses `on_deemphasised` and clears
    /// 3:1 contrast against the ghosted fill in both light and dark themes.**
    ///
    /// Inspects the brush colours Vello actually encodes into `draw_data` for
    /// both `BarAxis::X` and `BarAxis::Y`, across:
    /// 1. a fully deemphasised part-of-whole bar (`selected_count = 0`);
    /// 2. a partially selected bar whose tip end under the label stays ghosted;
    /// 3. a fully selected bar (uses `on_solid`, not `on_deemphasised`);
    /// 4. a row-level deemphasised bar under `HighlightState`;
    /// 5. a bar at rest (uses `on_solid`, not `on_deemphasised`).
    #[test]
    fn ghosted_bar_label_uses_on_deemphasised_and_clears_3_to_1_in_both_themes() {
        use crate::ink::contrast_ratio;
        use std::collections::HashSet;

        let pack = |c: Color| c.premultiply().to_rgba8().to_u32();
        let composite_over = |fg: Color, bg: Color| {
            let [fr, fg_, fb, fa] = fg.components;
            let [br, bg_, bb, _] = bg.components;
            let mix = |f: f32, b: f32| fa * f + (1.0 - fa) * b;
            Color::new([mix(fr, br), mix(fg_, bg_), mix(fb, bb), 1.0])
        };

        let render_bar = |axis: BarAxis,
                          ink: ChartInk,
                          selected_count: Option<f64>,
                          highlight: Option<&HighlightState>|
         -> HashSet<u32> {
            let batch = if let Some(sel) = selected_count {
                let schema = Arc::new(Schema::new(vec![
                    Field::new("category", DataType::Utf8, false),
                    Field::new("value", DataType::Float64, false),
                    Field::new(SELECTED_COUNT_COLUMN, DataType::Float64, true),
                ]));
                RecordBatch::try_new(
                    schema,
                    vec![
                        Arc::new(StringArray::from(vec!["alpha"])),
                        Arc::new(Float64Array::from(vec![100.0])),
                        Arc::new(Float64Array::from(vec![Some(sel)])),
                    ],
                )
                .unwrap()
            } else {
                let schema = Arc::new(Schema::new(vec![
                    Field::new("category", DataType::Utf8, false),
                    Field::new("value", DataType::Float64, false),
                ]));
                RecordBatch::try_new(
                    schema,
                    vec![
                        Arc::new(StringArray::from(vec!["alpha"])),
                        Arc::new(Float64Array::from(vec![100.0])),
                    ],
                )
                .unwrap()
            };
            let mut cm = ChannelMap::new();
            let mut scales = ScaleSet::in_ink(ink);
            match axis {
                BarAxis::X => {
                    cm.insert(Channel::Y, "category".to_string());
                    cm.insert(Channel::X, "value".to_string());
                    scales.insert(
                        Channel::X,
                        Scale::Linear {
                            domain_min: 0.0,
                            domain_max: 100.0,
                            range_start: 40.0,
                            range_end: 540.0,
                            tuning: Default::default(),
                        },
                    );
                    scales.insert(
                        Channel::Y,
                        Scale::Band {
                            categories: vec!["alpha".to_string()],
                            range_start: 440.0,
                            range_end: 40.0,
                            padding: 0.1,
                            spacing: None,
                        },
                    );
                }
                BarAxis::Y => {
                    cm.insert(Channel::X, "category".to_string());
                    cm.insert(Channel::Y, "value".to_string());
                    scales.insert(
                        Channel::X,
                        Scale::Band {
                            categories: vec!["alpha".to_string()],
                            range_start: 40.0,
                            range_end: 540.0,
                            padding: 0.1,
                            spacing: None,
                        },
                    );
                    scales.insert(
                        Channel::Y,
                        Scale::Linear {
                            domain_min: 0.0,
                            domain_max: 100.0,
                            range_start: 440.0,
                            range_end: 40.0,
                            tuning: Default::default(),
                        },
                    );
                }
            }
            cm.set_label(LabelForm::Count);

            let mut scene = Scene::new();
            BarRenderer { axis }.render(&mut scene, &batch, &cm, &scales, highlight);
            scene.encoding().draw_data.iter().copied().collect()
        };

        for dark in [false, true] {
            let mode = if dark { "dark" } else { "light" };
            let ink = ChartInk::for_mode(dark);
            let ghosted_fill = deemphasise(ink.mark_default, &HighlightStyle::default());
            let ghosted_visible = composite_over(ghosted_fill, ink.background);

            for axis in [BarAxis::X, BarAxis::Y] {
                let axis_name = match axis {
                    BarAxis::X => "barX",
                    BarAxis::Y => "barY",
                };

                // 1. Fully deemphasised bar (0 selected): label uses on_deemphasised.
                let ghosted_drawn = render_bar(axis, ink, Some(0.0), None);
                assert!(
                    ghosted_drawn.contains(&pack(ink.on_deemphasised)),
                    "{mode} {axis_name} fully ghosted bar must draw label in on_deemphasised"
                );
                assert!(
                    !ghosted_drawn.contains(&pack(ink.on_solid)),
                    "{mode} {axis_name} fully ghosted bar must not draw label in on_solid"
                );
                assert!(
                    ghosted_drawn.contains(&pack(ghosted_fill)),
                    "{mode} {axis_name} fully ghosted bar must draw the deemphasised fill"
                );
                let ratio = contrast_ratio(ink.on_deemphasised, ghosted_visible);
                assert!(
                    ratio >= 3.0,
                    "{mode} {axis_name} ghosted bar label contrast is {ratio:.2}:1 (want >= 3:1)"
                );

                // 2. Partially selected bar (30 / 100): label at tip sits on
                // deemphasised remainder, so it also uses on_deemphasised.
                let partial_drawn = render_bar(axis, ink, Some(30.0), None);
                assert!(
                    partial_drawn.contains(&pack(ink.on_deemphasised)),
                    "{mode} {axis_name} partially selected bar with ghosted tip must use on_deemphasised"
                );
                assert!(
                    !partial_drawn.contains(&pack(ink.on_solid)),
                    "{mode} {axis_name} partially selected bar with ghosted tip must not use on_solid"
                );

                // 3. Fully selected bar (100 / 100): solid fill covers the label,
                // so it uses on_solid.
                let selected_drawn = render_bar(axis, ink, Some(100.0), None);
                assert!(
                    selected_drawn.contains(&pack(ink.on_solid)),
                    "{mode} {axis_name} fully selected bar must draw label in on_solid"
                );
                assert!(
                    !selected_drawn.contains(&pack(ink.on_deemphasised)),
                    "{mode} {axis_name} fully selected bar must not draw label in on_deemphasised"
                );

                // 4. Row-level deemphasised bar (highlight predicate false): uses
                // on_deemphasised.
                let hs = HighlightState {
                    predicate: Box::new(|_| false),
                    otherwise: HighlightStyle::default(),
                };
                let row_ghosted = render_bar(axis, ink, None, Some(&hs));
                assert!(
                    row_ghosted.contains(&pack(ink.on_deemphasised)),
                    "{mode} {axis_name} row-deemphasised bar must draw label in on_deemphasised"
                );
                assert!(
                    !row_ghosted.contains(&pack(ink.on_solid)),
                    "{mode} {axis_name} row-deemphasised bar must not draw label in on_solid"
                );

                // 5. Resting bar (no highlight, no selection): uses on_solid.
                let resting_drawn = render_bar(axis, ink, None, None);
                assert!(
                    resting_drawn.contains(&pack(ink.on_solid)),
                    "{mode} {axis_name} resting bar must draw label in on_solid"
                );
                assert!(
                    !resting_drawn.contains(&pack(ink.on_deemphasised)),
                    "{mode} {axis_name} resting bar must not draw label in on_deemphasised"
                );
            }
        }
    }

    /// **A bar under a live selection draws twice.**
    ///
    /// Two rects per row where an unselected chart draws one: the deemphasised
    /// whole, and the selected part over it. Counted through the scene's path
    /// tags, so what is asserted is that the second fill was emitted rather
    /// than that some code ran.
    #[test]
    fn a_bar_carrying_selected_counts_draws_the_part_over_the_whole() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
            Field::new(SELECTED_COUNT_COLUMN, DataType::Float64, true),
        ]));
        let rows = |selected: Vec<Option<f64>>| {
            RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(StringArray::from(vec!["a", "b"])),
                    Arc::new(Float64Array::from(vec![10.0, 20.0])),
                    Arc::new(Float64Array::from(selected)),
                ],
            )
            .unwrap()
        };
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Y, "category".to_string());
        cm.insert(Channel::X, "value".to_string());

        let renderer = BarRenderer { axis: BarAxis::X };
        let tags = |batch: &RecordBatch| {
            let scales = infer_scales(batch, &cm, (40.0, 600.0), (450.0, 20.0));
            let mut scene = Scene::new();
            renderer.render(&mut scene, batch, &cm, &scales, None);
            scene.encoding().path_tags.len()
        };

        // Both groups partly selected: two wholes and two parts.
        let both = tags(&rows(vec![Some(4.0), Some(9.0)]));
        // Neither selected: two wholes and no part at all — a zero count is a
        // group the selection did not reach, and there is nothing to overdraw.
        let neither = tags(&rows(vec![Some(0.0), Some(0.0)]));
        assert!(
            both > neither,
            "a selected part is a second fill per bar: {both} path tags against \
             {neither} with nothing selected"
        );
        // And a group with no count at all is the same as one with a zero.
        let null = tags(&rows(vec![None, None]));
        assert_eq!(
            null, neither,
            "a NULL selected count draws no part, exactly as a zero does"
        );
    }

    #[test]
    fn bar_renderer_with_highlight() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "category".to_string());
        cm.insert(Channel::Y, "value".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let hs = HighlightState {
            predicate: Box::new(|row| row == 0),
            otherwise: HighlightStyle::default(),
        };

        let mut scene = Scene::new();
        let renderer = BarRenderer { axis: BarAxis::Y };
        renderer.render(&mut scene, &batch, &cm, &scales, Some(&hs));

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "bar scene with highlight should have content"
        );
    }

    #[test]
    fn bar_default_render_interpolated_produces_content() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "category".to_string());
        cm.insert(Channel::Y, "value".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let prev_positions = vec![(100.0, 100.0), (200.0, 200.0)];

        let mut scene = Scene::new();
        let renderer = BarRenderer { axis: BarAxis::Y };
        // Default impl should forward to render()
        renderer.render_interpolated(
            &mut scene,
            &batch,
            &cm,
            &scales,
            Interpolation {
                prev_positions: &prev_positions,
                t: 0.5,
            },
            None,
        );

        let encoding = scene.encoding();
        assert!(
            !encoding.path_tags.is_empty(),
            "bar default render_interpolated should forward to render"
        );
    }

    #[test]
    fn eight_row_barx_count_and_fraction_labels_do_not_overlap() {
        let cats: Vec<&str> = vec![
            "United Kingdom",
            "Germany",
            "EIRE",
            "France",
            "Netherlands",
            "Spain",
            "Belgium",
            "Sweden",
        ];
        let vals = vec![36578.0, 763.0, 728.0, 560.0, 410.0, 390.0, 355.0, 325.0];
        let sel = vec![12000.0, 210.0, 190.0, 140.0, 95.0, 88.0, 74.0, 62.0];
        let schema = Arc::new(Schema::new(vec![
            Field::new("country", DataType::Utf8, false),
            Field::new("count", DataType::Float64, false),
            Field::new(SELECTED_COUNT_COLUMN, DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(cats)),
                Arc::new(Float64Array::from(vals)),
                Arc::new(Float64Array::from(sel)),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::Y, "country".to_string());
        cm.insert(Channel::X, "count".to_string());
        cm.set_label(LabelForm::Count);

        let scales = infer_scales(&batch, &cm, (110.0, 240.0), (140.0, 44.0));
        let labels = super::plan_bar_x_labels(&batch, &cm, &scales, None);
        assert_eq!(labels.len(), 8, "all 8 fraction labels should fit");
        assert!(
            labels.iter().all(|l| l.text.contains(" / ")),
            "expected crossfilter X / Y fractions, got {:?}",
            labels.iter().map(|l| &l.text).collect::<Vec<_>>()
        );
        for i in 0..labels.len() {
            for j in (i + 1)..labels.len() {
                let a = labels[i].rect;
                let b = labels[j].rect;
                assert!(
                    !(a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1),
                    "bar labels {} ({a:?}) and {} ({b:?}) overlapped",
                    labels[i].text,
                    labels[j].text
                );
            }
        }
    }

    /// A horizontal bar's label moves with the bar, and stays solid when only
    /// the bar's fill is faded.
    #[test]
    fn a_label_moves_with_its_bar_and_is_not_faded_with_its_fill() {
        use brightfield_spec::layout::{MarkStyle, NumberOrColumn};
        let (mut cm, batch) = stacked_bar("barX", &[("a", Some(4.0)), ("b", Some(9.0))]);
        cm.set_label(LabelForm::Count);
        let scales = infer_scales(&batch, &cm, (110.0, 240.0), (140.0, 44.0));
        let before = super::plan_bar_x_labels(&batch, &cm, &scales, None);
        cm.set_style(MarkStyle {
            dx: 5.0,
            dy: -3.0,
            fill_opacity: Some(NumberOrColumn::Number(0.2)),
            ..MarkStyle::default()
        });
        let after = super::plan_bar_x_labels(&batch, &cm, &scales, None);
        assert_eq!(before.len(), 2);
        for (a, b) in before.iter().zip(&after) {
            assert_eq!((b.x - a.x, b.y - a.y), (5.0, -3.0));
            assert_eq!(b.colour, a.colour);
        }
    }

    // --- rows that share a category ---

    /// A `mark` over category `k` and value `v`, as a spec file writes it, and
    /// a batch of `rows` for it.
    fn stacked_bar(mark: &str, rows: &[(&str, Option<f64>)]) -> (ChannelMap, RecordBatch) {
        use brightfield_spec::parse::{parse_spec, Format};
        let (band, value) = if mark == "barY" {
            ("x", "y")
        } else {
            ("y", "x")
        };
        let spec = parse_spec(
            &format!("plot:\n- mark: {mark}\n  data: {{ from: t }}\n  {band}: k\n  {value}: v\n"),
            Format::Yaml,
        )
        .expect("the spec parses")
        .spec;
        let marks = brightfield_sql::emit::collect_marks(&spec);
        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("k", DataType::Utf8, false),
                Field::new("v", DataType::Float64, true),
            ])),
            vec![
                Arc::new(StringArray::from(
                    rows.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
                )),
                Arc::new(Float64Array::from(
                    rows.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
                )),
            ],
        )
        .expect("a batch");
        (ChannelMap::from_mark(marks[0]), batch)
    }

    /// The value axis reaches each category's total, not its largest row, and
    /// rows below zero stack downwards apart from the ones above it. A row with
    /// no value, or one that is not a number, adds nothing and breaks nothing.
    #[test]
    fn the_value_axis_of_a_bar_reaches_the_total_of_the_rows_that_share_a_category() {
        let rows = [
            ("a", Some(4.0)),
            ("b", Some(5.0)),
            ("a", Some(-1.0)),
            ("a", None),
            ("a", Some(f64::NAN)),
            ("a", Some(3.0)),
            ("a", Some(-2.0)),
        ];
        for (mark, value) in [("barY", Channel::Y), ("barX", Channel::X)] {
            let (cm, batch) = stacked_bar(mark, &rows);
            let scales = infer_scales(&batch, &cm, (0.0, 100.0), (100.0, 0.0));
            let scale = scales.get(value).expect("a value scale");
            assert_eq!(
                (scale.domain_min(), scale.domain_max()),
                (Some(-3.0), Some(7.0)),
                "{mark}"
            );
        }
    }

    /// Rows drawn alike are one rectangle a category, so a tall stack is solid
    /// ink rather than a pile of slivers thinner than a pixel.
    #[test]
    fn neighbouring_rows_of_one_colour_are_drawn_as_one_rectangle() {
        let rows: Vec<(&str, Option<f64>)> =
            (0..1_000).map(|i| (["a", "b"][i % 2], Some(1.0))).collect();
        let (cm, batch) = stacked_bar("barY", &rows);
        let scales = infer_scales(&batch, &cm, (0.0, 100.0), (100.0, 0.0));
        let mut scene = Scene::new();
        BarRenderer { axis: BarAxis::Y }.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(super::super::count_scene_paths(&scene), 2);
    }

    /// A stack carries one label, its total, rather than one for each row.
    #[test]
    fn a_stack_is_labelled_once_with_its_total() {
        let (mut cm, batch) = stacked_bar(
            "barX",
            &[("a", Some(4.0)), ("b", Some(5.0)), ("a", Some(3.0))],
        );
        cm.set_label(LabelForm::Count);
        let scales = infer_scales(&batch, &cm, (0.0, 400.0), (400.0, 0.0));
        let mut texts: Vec<String> = super::plan_bar_x_labels(&batch, &cm, &scales, None)
            .into_iter()
            .map(|label| label.text)
            .collect();
        texts.sort();
        assert_eq!(texts, ["5", "7"]);
    }

    #[test]
    fn bar_x_labels_exclude_filtered_out_rows() {
        use arrow::array::{BooleanArray, Float64Array, StringArray};
        let schema = Arc::new(Schema::new(vec![
            Field::new("cat", DataType::Utf8, false),
            Field::new("val", DataType::Float64, false),
            Field::new("keep", DataType::Boolean, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b", "c"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
                Arc::new(BooleanArray::from(vec![true, false, true])),
            ],
        )
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Y, "cat".to_string());
        cm.insert(Channel::X, "val".to_string());
        cm.set_wants_band(Channel::Y);
        cm.set_label(LabelForm::Count);
        cm.set_filter_column("keep".to_string());
        let scales = infer_scales(&batch, &cm, (0.0, 400.0), (400.0, 0.0));
        let mut texts: Vec<String> = super::plan_bar_x_labels(&batch, &cm, &scales, None)
            .into_iter()
            .map(|label| label.text)
            .collect();
        texts.sort();
        assert_eq!(texts, ["10", "30"]);
    }

    #[test]
    fn bar_stack_honours_order_offset_reverse_and_interval() {
        use arrow::array::ArrayRef;
        use brightfield_spec::layout::{Interval, MarkStackOffset, MarkStyle, StackOrder};

        let batch = RecordBatch::try_from_iter([
            (
                "cat",
                Arc::new(StringArray::from(vec!["a", "a"])) as ArrayRef,
            ),
            ("v", Arc::new(Float64Array::from(vec![3.0, 7.0]))),
            ("grp", Arc::new(StringArray::from(vec!["x", "y"]))),
        ])
        .expect("batch");
        let bands = [Some("a".to_string()), Some("a".to_string())];
        let vals = [Some(3.0), Some(7.0)];
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "cat".into());
        cm.insert(Channel::Y, "v".into());
        cm.insert(Channel::Fill, "grp".into());

        cm.set_style(MarkStyle {
            order: Some(StackOrder::Value),
            reverse: true,
            ..MarkStyle::default()
        });
        let spans = super::bar_spans_for_mark(&batch, &cm, &bands, &vals, true);
        assert_eq!(spans[1].map(|s| (s.from, s.to)), Some((0.0, 7.0)));
        assert_eq!(spans[0].map(|s| (s.from, s.to)), Some((7.0, 10.0)));

        cm.set_style(MarkStyle {
            offset: Some(MarkStackOffset::Normalize),
            ..MarkStyle::default()
        });
        let norm = super::bar_spans_for_mark(&batch, &cm, &bands, &vals, true);
        assert_eq!(norm[0].map(|s| (s.from, s.to)), Some((0.0, 0.3)));
        assert_eq!(norm[1].map(|s| (s.from, s.to)), Some((0.3, 1.0)));

        cm.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        let spans = super::bar_spans_or_interval(&batch, &cm, &bands, "v", &vals, true);
        assert_eq!(spans[0].map(|s| (s.from, s.to)), Some((2.0, 4.0)));
        assert_eq!(spans[1].map(|s| (s.from, s.to)), Some((6.0, 8.0)));
        assert_eq!(
            BarRenderer { axis: BarAxis::Y }.zero_baseline_channel_for_map(&cm),
            None
        );
    }
}

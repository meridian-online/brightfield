//! Text label mark renderer (`text`, `textX`, `textY`).

use arrow::array::{Array, Float64Array};
use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{FrameAnchor, LineAnchor, NumberOrColumn, TextAnchorWord};
use kurbo::Stroke;
use vello::Scene;

use crate::channel::{Channel, ChannelMap, AGGREGATE_LABEL_COL};
use crate::layout::Insets;
use crate::paint::Paint;
use crate::scale::ScaleSet;
use crate::text::{
    draw_text_styled, layout_lines, measure_width_styled, FontSpec, StyledText, TextAnchor,
};

use super::outline::{is_filled, outline_stroke, Outline};
use super::stack::{column_is_temporal, snap_interval};
use super::{
    apply_highlight, column_as_f64, column_as_string, position_keys, resolve_position, FillColour,
    HighlightState, MarkRenderer,
};

/// Font size for text-mark labels, in logical pixels.
pub(super) const TEXT_MARK_SIZE: f32 = 11.0;

/// How far a line of text rises above its baseline, as a share of its size:
/// Inter's capitals and figures are 0.73 of it.
const RISE: f64 = 0.75;

/// How far a line of text falls below its baseline, as a share of its size.
const FALL: f64 = 0.25;

/// Observable Plot's vertical baseline offsets (in ems) for `lineAnchor`.
const PLOT_TOP_EM: f64 = 0.71;
const PLOT_MIDDLE_EM: f64 = 0.32;

/// The step a label's room beside its place is rounded up to, in pixels, so a
/// digit more or less as a brush moves seldom moves the axis.
const REACH_STEP: f64 = 8.0;

/// The most room a label takes from one side of a plot, in pixels. A longer one
/// is cut at the frame rather than leaving the bars no width.
const REACH_MOST: f64 = 64.0;

/// Orientation mode of a text mark renderer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextAxis {
    /// Both `x` and `y` positional (`text`).
    #[default]
    Xy,
    /// `x` primary; `y` defaults to `frameAnchor` (or `middle`) (`textX`).
    X,
    /// `y` primary; `x` defaults to `frameAnchor` (or `middle`) (`textY`).
    Y,
}

/// One placed text label, shared by [`TextRenderer`], [`TextAxisRenderer`],
/// and `drawn::labels` so rendering and pointer hit-testing agree on every
/// row's position, lines, anchor, font, and rotation.
pub(super) struct PlacedLabel {
    pub row: usize,
    pub lines: Vec<String>,
    pub line_offsets: Vec<f64>,
    pub x: f64,
    pub pivot_y: f64,
    #[cfg(test)]
    pub baseline: f64,
    pub anchor: TextAnchor,
    pub rotate_deg: f64,
    pub font_size: f32,
    pub font: FontSpec,
}

impl PlacedLabel {
    /// Axis-aligned bounding box of all lines relative to `(x, pivot_y)` before
    /// rotation.
    pub(super) fn local_box(&self) -> kurbo::Rect {
        let size = f64::from(self.font_size);
        let width = self
            .lines
            .iter()
            .map(|l| measure_width_styled(l, self.font_size, self.font))
            .fold(0.0_f64, f64::max);
        let (x0, x1) = match self.anchor {
            TextAnchor::Start => (0.0, width),
            TextAnchor::Middle => (-width / 2.0, width / 2.0),
            TextAnchor::End => (-width, 0.0),
        };
        let first_base = self.line_offsets.first().copied().unwrap_or(0.0);
        let last_base = self.line_offsets.last().copied().unwrap_or(0.0);
        kurbo::Rect::new(x0, first_base - size, x1, last_base)
    }

    /// Axis-aligned plot-space bounding box when unrotated.
    pub(super) fn bounds(&self) -> kurbo::Rect {
        let r = self.local_box();
        kurbo::Rect::new(
            self.x + r.x0,
            self.pivot_y + r.y0,
            self.x + r.x1,
            self.pivot_y + r.y1,
        )
    }
}

/// Resolve each row's label text from inline literal `text: [...]` (repeating a
/// single-element array across all rows) or from the bound `text` column.
pub(super) fn labels_of(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<Vec<Option<String>>> {
    if let Some(literals) = channel_map.literal_texts() {
        let n = batch.num_rows();
        return Some(if literals.len() == 1 {
            vec![literals[0].clone(); n]
        } else {
            (0..n).map(|i| literals.get(i).cloned().flatten()).collect()
        });
    }
    let text_col = channel_map.get(Channel::Text)?;
    printed(batch, text_col)
}

/// Compute per-line baseline offsets relative to the pivot y.
pub(super) fn line_offsets(
    line_count: usize,
    size: f64,
    line_height_px: f64,
    explicit: Option<LineAnchor>,
    legacy_frame_anchor: Option<FrameAnchor>,
    plot_middle_default: bool,
) -> Vec<f64> {
    if line_count == 0 {
        return Vec::new();
    }
    let n = line_count as f64;
    match explicit {
        Some(LineAnchor::Top) => (0..line_count)
            .map(|i| size * PLOT_TOP_EM + i as f64 * line_height_px)
            .collect(),
        Some(LineAnchor::Middle) => (0..line_count)
            .map(|i| size * PLOT_MIDDLE_EM + (i as f64 - (n - 1.0) / 2.0) * line_height_px)
            .collect(),
        Some(LineAnchor::Bottom) => (0..line_count)
            .map(|i| (i as f64 - (n - 1.0)) * line_height_px)
            .collect(),
        None if plot_middle_default => (0..line_count)
            .map(|i| size * PLOT_MIDDLE_EM + (i as f64 - (n - 1.0) / 2.0) * line_height_px)
            .collect(),
        None => match legacy_frame_anchor {
            Some(FrameAnchor::Top | FrameAnchor::TopLeft | FrameAnchor::TopRight) => (0
                ..line_count)
                .map(|i| size * RISE + i as f64 * line_height_px)
                .collect(),
            Some(FrameAnchor::Bottom | FrameAnchor::BottomLeft | FrameAnchor::BottomRight) => (0
                ..line_count)
                .map(|i| -size * FALL + (i as f64 - (n - 1.0)) * line_height_px)
                .collect(),
            Some(FrameAnchor::Middle | FrameAnchor::Left | FrameAnchor::Right) => (0..line_count)
                .map(|i| size * (RISE - FALL) / 2.0 + (i as f64 - (n - 1.0) / 2.0) * line_height_px)
                .collect(),
            None => (0..line_count).map(|i| i as f64 * line_height_px).collect(),
        },
    }
}

/// Font face specification read from `MarkStyle`.
pub(super) fn font_spec(channel_map: &ChannelMap) -> FontSpec {
    let style = channel_map.style();
    FontSpec {
        monospace: style.monospace,
        weight: style.font_weight.unwrap_or_default(),
        style: style.font_style.unwrap_or_default(),
    }
}

/// Resolve every drawable label in `batch` for a standard `text` mark.
#[cfg(test)]
pub(super) fn placed_labels(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<PlacedLabel>> {
    placed_labels_for(TextAxis::Xy, batch, channel_map, scales)
}

/// Resolve every drawable label in `batch` to its plot-local pixel position,
/// pivot, wrapped lines, baseline offsets, font, rotation, and horizontal text
/// anchor.
pub(super) fn placed_labels_for(
    axis: TextAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<PlacedLabel>> {
    enum AxisSource<'a> {
        Column {
            scale: &'a crate::scale::Scale,
            nums: Option<Vec<Option<f64>>>,
            keys: Option<Vec<Option<String>>>,
            is_time: bool,
        },
        Literal(f64),
        Frame(f64),
    }

    let labels = labels_of(batch, channel_map)?;
    let style = channel_map.style();
    let dx = channel_map.dx().unwrap_or(0.0);
    let dy = channel_map.dy().unwrap_or(0.0);
    let size = channel_map.font_size().unwrap_or(TEXT_MARK_SIZE);
    let size_f64 = f64::from(size);
    let font = font_spec(channel_map);
    let line_height_px = style.line_height.unwrap_or(1.0) * size_f64;
    let interval = style.interval.as_ref();
    let frame_anchor = channel_map.frame_anchor();
    let frame = scales.plot_frame().or_else(|| {
        let xs = scales.get(Channel::X)?;
        let ys = scales.get(Channel::Y)?;
        Some((
            xs.range_start().min(xs.range_end()),
            xs.range_start().max(xs.range_end()),
            ys.range_start().min(ys.range_end()),
            ys.range_start().max(ys.range_end()),
        ))
    });

    let (x_source, default_text_anchor) = if let Some(col) = channel_map.get(Channel::X) {
        let scale = scales.get(Channel::X)?;
        (
            AxisSource::Column {
                scale,
                nums: column_as_f64(batch, col),
                keys: position_keys(batch, col, scale),
                is_time: column_is_temporal(batch, col),
            },
            TextAnchor::Middle,
        )
    } else if let Some(lit) = channel_map.literal(Channel::X) {
        let scale = scales.get(Channel::X)?;
        let snapped = if axis == TextAxis::Y {
            interval.map_or(Some(lit), |iv| {
                snap_interval(lit, false, iv).map(|(lo, hi)| f64::midpoint(lo, hi))
            })?
        } else {
            lit
        };
        (
            AxisSource::Literal(scale.map_f64(snapped)),
            TextAnchor::Middle,
        )
    } else {
        let anchor = frame_anchor.or((axis == TextAxis::Y).then_some(FrameAnchor::Middle))?;
        let (left, right, _, _) = frame?;
        match anchor {
            FrameAnchor::Left | FrameAnchor::TopLeft | FrameAnchor::BottomLeft => {
                (AxisSource::Frame(left), TextAnchor::Start)
            }
            FrameAnchor::Right | FrameAnchor::TopRight | FrameAnchor::BottomRight => {
                (AxisSource::Frame(right), TextAnchor::End)
            }
            FrameAnchor::Middle | FrameAnchor::Top | FrameAnchor::Bottom => (
                AxisSource::Frame(f64::midpoint(left, right)),
                TextAnchor::Middle,
            ),
        }
    };
    let text_anchor = match style.text_anchor {
        Some(TextAnchorWord::Start) => TextAnchor::Start,
        Some(TextAnchorWord::Middle) => TextAnchor::Middle,
        Some(TextAnchorWord::End) => TextAnchor::End,
        None => default_text_anchor,
    };

    let mut legacy_frame_anchor = None;
    let mut plot_middle_default = false;
    let y_source = if let Some(col) = channel_map.get(Channel::Y) {
        let scale = scales.get(Channel::Y)?;
        AxisSource::Column {
            scale,
            nums: column_as_f64(batch, col),
            keys: position_keys(batch, col, scale),
            is_time: column_is_temporal(batch, col),
        }
    } else if let Some(lit) = channel_map.literal(Channel::Y) {
        let scale = scales.get(Channel::Y)?;
        let snapped = if axis == TextAxis::X {
            interval.map_or(Some(lit), |iv| {
                snap_interval(lit, false, iv).map(|(lo, hi)| f64::midpoint(lo, hi))
            })?
        } else {
            lit
        };
        AxisSource::Literal(scale.map_f64(snapped))
    } else {
        let anchor = frame_anchor.or((axis == TextAxis::X).then_some(FrameAnchor::Middle))?;
        let (_, _, top, bottom) = frame?;
        if style.line_anchor.is_none() {
            if axis == TextAxis::X && frame_anchor.is_none() {
                plot_middle_default = true;
            } else {
                legacy_frame_anchor = Some(anchor);
            }
        }
        let raw_y = match anchor {
            FrameAnchor::Top | FrameAnchor::TopLeft | FrameAnchor::TopRight => top,
            FrameAnchor::Bottom | FrameAnchor::BottomLeft | FrameAnchor::BottomRight => bottom,
            FrameAnchor::Middle | FrameAnchor::Left | FrameAnchor::Right => {
                f64::midpoint(top, bottom)
            }
        };
        AxisSource::Frame(raw_y)
    };

    let rotate_col = match &style.rotate {
        Some(NumberOrColumn::Column(col)) => column_as_f64(batch, col),
        _ => None,
    };
    let rotate_const = match &style.rotate {
        Some(NumberOrColumn::Number(deg)) if deg.is_finite() => *deg,
        _ => 0.0,
    };

    let mut out = Vec::with_capacity(batch.num_rows());
    for (row, text) in labels.into_iter().enumerate() {
        let Some(text) = text else {
            continue;
        };
        let px = match &x_source {
            AxisSource::Column {
                scale,
                nums,
                keys,
                is_time,
            } => {
                let mut xf = nums.as_ref().and_then(|v| v[row]);
                if axis == TextAxis::Y {
                    if let (Some(iv), Some(v)) = (interval, xf) {
                        xf = snap_interval(v, *is_time, iv).map(|(lo, hi)| f64::midpoint(lo, hi));
                    }
                }
                match resolve_position(scale, xf, keys.as_ref().and_then(|v| v[row].as_deref())) {
                    Some(p) => p,
                    None => continue,
                }
            }
            AxisSource::Literal(p) | AxisSource::Frame(p) => *p,
        };
        let py = match &y_source {
            AxisSource::Column {
                scale,
                nums,
                keys,
                is_time,
            } => {
                let mut yf = nums.as_ref().and_then(|v| v[row]);
                if axis == TextAxis::X {
                    if let (Some(iv), Some(v)) = (interval, yf) {
                        yf = snap_interval(v, *is_time, iv).map(|(lo, hi)| f64::midpoint(lo, hi));
                    }
                }
                match resolve_position(scale, yf, keys.as_ref().and_then(|v| v[row].as_deref())) {
                    Some(p) => p,
                    None => continue,
                }
            }
            AxisSource::Literal(p) | AxisSource::Frame(p) => *p,
        };
        if !(px.is_finite() && py.is_finite()) {
            continue;
        }
        let lines = layout_lines(&text, size, font, style.line_width, style.text_overflow);
        let offsets = line_offsets(
            lines.len(),
            size_f64,
            line_height_px,
            style.line_anchor,
            legacy_frame_anchor,
            plot_middle_default,
        );
        let rotate_deg = rotate_col
            .as_ref()
            .and_then(|v| v[row])
            .filter(|d| d.is_finite())
            .unwrap_or(rotate_const);
        let pivot_y = py + dy;
        #[cfg(test)]
        let baseline = pivot_y + offsets.first().copied().unwrap_or(0.0);
        out.push(PlacedLabel {
            row,
            lines,
            line_offsets: offsets,
            x: px + dx,
            pivot_y,
            #[cfg(test)]
            baseline,
            anchor: text_anchor,
            rotate_deg,
            font_size: size,
            font,
        });
    }
    Some(out)
}

/// Renders a `text` mark (with both `x` and `y` positional).
pub struct TextRenderer;

/// Renders an oriented text mark (`text`, `textX`, or `textY`).
#[derive(Debug, Clone, Copy, Default)]
pub struct TextAxisRenderer {
    /// Axis orientation (`Xy`, `X`, or `Y`).
    pub axis: TextAxis,
}

impl MarkRenderer for TextRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        TextAxisRenderer { axis: TextAxis::Xy }.render(
            scene,
            batch,
            channel_map,
            scales,
            highlight,
        );
    }

    fn reach(&self, batch: &RecordBatch, channel_map: &ChannelMap) -> Insets {
        TextAxisRenderer { axis: TextAxis::Xy }.reach(batch, channel_map)
    }
}

impl MarkRenderer for TextAxisRenderer {
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        match self.axis {
            TextAxis::X => {
                super::stack::widen_interval_axis(scales, batch, channel_map, Channel::Y, y_range);
            }
            TextAxis::Y => {
                super::stack::widen_interval_axis(scales, batch, channel_map, Channel::X, x_range);
            }
            TextAxis::Xy => {}
        }
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let Some(placed) = placed_labels_for(self.axis, batch, channel_map, scales) else {
            return;
        };
        let fill_colour = FillColour::of(scales, channel_map, batch);
        let filled = is_filled(channel_map, scales);
        let outline = Outline::of(scales, channel_map, batch);
        let paint = Paint::of(channel_map, batch, outline_stroke());
        let base_stroke = paint.stroke_style();
        let blend = paint.blend();
        let stroke_first = paint.stroke_first();

        for item in placed {
            let fill = filled.then(|| {
                paint.fill_colour(
                    apply_highlight(fill_colour.resolve(item.row), item.row, highlight),
                    item.row,
                )
            });
            let row_stroke = outline.as_ref().map(|stroke| {
                let colour = paint.stroke_colour(
                    apply_highlight(stroke.colour(item.row), item.row, highlight),
                    item.row,
                );
                let width = paint.width(item.row);
                (
                    colour,
                    Stroke {
                        width,
                        ..base_stroke.clone()
                    },
                )
            });
            draw_text_styled(
                scene,
                &StyledText {
                    lines: &item.lines,
                    line_offsets: &item.line_offsets,
                    x: item.x,
                    y: item.pivot_y,
                    size: item.font_size,
                    anchor: item.anchor,
                    font: item.font,
                    rotate_deg: item.rotate_deg,
                    fill,
                    stroke: row_stroke.as_ref().map(|(c, s)| (*c, s)),
                    stroke_first,
                    blend,
                },
            );
        }
    }

    /// The room a label moved off its place by `dx` or `dy` needs on the side it
    /// was moved towards: the move, and the label's own extent beyond it.
    /// An axis anchored to the frame itself (`frameAnchor`, no `x` or `y`) sits
    /// against the frame rather than a data scale, so it reserves no scale inset.
    fn reach(&self, batch: &RecordBatch, channel_map: &ChannelMap) -> Insets {
        let dx = channel_map.dx().unwrap_or(0.0);
        let dy = channel_map.dy().unwrap_or(0.0);
        let size = channel_map.font_size().unwrap_or(TEXT_MARK_SIZE);
        let font = font_spec(channel_map);
        let style = channel_map.style();
        let mut reach = Insets::default();
        let has_y =
            channel_map.get(Channel::Y).is_some() || channel_map.literal(Channel::Y).is_some();
        let has_x =
            channel_map.get(Channel::X).is_some() || channel_map.literal(Channel::X).is_some();
        if has_y {
            if dy < 0.0 {
                reach.top = (f64::from(size).mul_add(RISE, -dy)).min(REACH_MOST);
            } else if dy > 0.0 {
                reach.bottom = (f64::from(size).mul_add(FALL, dy)).min(REACH_MOST);
            }
        }
        if has_x && dx != 0.0 {
            let widest = labels_of(batch, channel_map)
                .into_iter()
                .flatten()
                .flatten()
                .flat_map(|label| {
                    layout_lines(&label, size, font, style.line_width, style.text_overflow)
                })
                .map(|line| measure_width_styled(&line, size, font))
                .fold(0.0, f64::max);
            let beside = ((dx.abs() + widest / 2.0) / REACH_STEP).ceil() * REACH_STEP;
            let beside = beside.min(REACH_MOST);
            if dx > 0.0 {
                reach.right = beside;
            } else {
                reach.left = beside;
            }
        }
        reach
    }
}

/// What a text mark prints for each row of `batch` from its label's column: a
/// summary's figure rounded by [`summary_label`], or the column as
/// [`column_as_labels`] writes it. A summary that is a date or a word, the
/// largest or smallest of its column, is written as the column's own are.
pub(super) fn printed(batch: &RecordBatch, column: &str) -> Option<Vec<Option<String>>> {
    let written = column_as_labels(batch, column)?;
    if column != AGGREGATE_LABEL_COL || column_as_string(batch, column).is_some() {
        return Some(written);
    }
    let figures = column_as_f64(batch, column)?;
    Some(
        figures
            .into_iter()
            .map(|v| v.and_then(summary_label))
            .collect(),
    )
}

/// A figure worked out over a group, as a label prints it: to three significant
/// digits, with no digit left of the point rounded away and no trailing zeros,
/// so an average of 3.6692667706708 reads `3.67` and a count of 641 reads
/// `641`. A column's own values are printed as the table holds them
/// ([`column_as_labels`]); a figure worked out has no digits of its own to keep.
/// A NaN or infinite figure gets no label.
fn summary_label(v: f64) -> Option<String> {
    if !v.is_finite() {
        return None;
    }
    if v == 0.0 {
        return Some("0".to_string());
    }
    let magnitude = v.abs().log10().floor() as i32;
    let decimals = usize::try_from(2 - magnitude).unwrap_or(0).min(12);
    let written = format!("{v:.decimals$}");
    let trimmed = if written.contains('.') {
        written.trim_end_matches('0').trim_end_matches('.')
    } else {
        written.as_str()
    };
    Some(if trimmed == "-0" { "0" } else { trimmed }.to_string())
}

/// One column's values as a text mark's labels: [`column_as_string`]'s
/// strings, or, for a number column, each number written out from the type
/// the table holds it in.
///
/// An integer is written exactly; a float as the shortest decimal that reads
/// back as the same value of its own width, so a `FLOAT` 67.85 is `67.85`
/// and not the digits of its widening to a double, and a whole one without a
/// fractional part (`2024`, and `0` for a negative zero); a `DECIMAL` as
/// arrow writes it, with exactly its scale's digits (`12.10`). No grouping
/// separator and no rounding. A NaN or infinite value gets no label, and
/// neither does a timestamp column, which is not a number to a reader.
pub(crate) fn column_as_labels(batch: &RecordBatch, col_name: &str) -> Option<Vec<Option<String>>> {
    if let Some(strings) = column_as_string(batch, col_name) {
        return Some(strings);
    }
    number_labels(
        batch
            .column(batch.schema().index_of(col_name).ok()?)
            .as_ref(),
    )
}

/// A number column's values written out as [`column_as_labels`] writes them,
/// or `None` for a column that holds no numbers. The words a band over a
/// number column names its categories by, so a bar finds its band by the same
/// spelling the axis prints.
pub(crate) fn number_labels(col: &dyn Array) -> Option<Vec<Option<String>>> {
    use arrow::array::{
        Decimal128Array, Float32Array, Int16Array, Int32Array, Int64Array, Int8Array, UInt16Array,
        UInt32Array, UInt64Array, UInt8Array,
    };

    macro_rules! labels {
        ($arr_ty:ty, $label:expr) => {{
            let arr = col.as_any().downcast_ref::<$arr_ty>()?;
            Some(
                (0..arr.len())
                    .map(|i| {
                        if arr.is_null(i) {
                            None
                        } else {
                            $label(arr.value(i))
                        }
                    })
                    .collect(),
            )
        }};
    }
    fn whole<T: ToString>(v: T) -> Option<String> {
        Some(v.to_string())
    }

    match col.data_type() {
        DataType::Int8 => labels!(Int8Array, whole),
        DataType::Int16 => labels!(Int16Array, whole),
        DataType::Int32 => labels!(Int32Array, whole),
        DataType::Int64 => labels!(Int64Array, whole),
        DataType::UInt8 => labels!(UInt8Array, whole),
        DataType::UInt16 => labels!(UInt16Array, whole),
        DataType::UInt32 => labels!(UInt32Array, whole),
        DataType::UInt64 => labels!(UInt64Array, whole),
        DataType::Float64 => labels!(Float64Array, |v: f64| {
            v.is_finite().then(|| {
                if v == 0.0 {
                    "0".to_string()
                } else {
                    v.to_string()
                }
            })
        }),
        DataType::Float32 => labels!(Float32Array, |v: f32| {
            v.is_finite().then(|| {
                if v == 0.0 {
                    "0".to_string()
                } else {
                    v.to_string()
                }
            })
        }),
        DataType::Decimal128(..) => {
            let arr = col.as_any().downcast_ref::<Decimal128Array>()?;
            Some(
                (0..arr.len())
                    .map(|i| (!arr.is_null(i)).then(|| arr.value_as_string(i)))
                    .collect(),
            )
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, StringArray, TimestampMicrosecondArray};
    use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap, AGGREGATE_LABEL_COL};
    use crate::scale::infer_scales;

    use super::super::count_scene_glyphs;
    use super::{column_as_labels, printed, summary_label, MarkRenderer, TextRenderer};

    // --- mark breadth: text labels ---

    #[test]
    fn text_renderer_draws_a_glyph_per_character() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("label", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0])),
                Arc::new(StringArray::from(vec!["AB", "CDE"])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Text, "label".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        TextRenderer.render(&mut scene, &batch, &cm, &scales, None);
        // "AB" + "CDE" = 5 glyphs. Glyphs encode into resources, not n_paths.
        assert_eq!(
            count_scene_glyphs(&scene),
            5,
            "one glyph per label character"
        );
    }

    #[test]
    fn a_figure_worked_out_is_rounded_to_what_a_reader_can_use() {
        for (figure, said) in [
            (3.669_266_770_670_8, "3.67"),
            (641.0, "641"),
            (2352.449, "2352"),
            (1_234_567.8, "1234568"),
            (12.0, "12"),
            (-0.001_234_5, "-0.00123"),
            (0.0, "0"),
            (-0.0, "0"),
        ] {
            assert_eq!(summary_label(figure).as_deref(), Some(said), "{figure}");
        }
        assert_eq!(summary_label(f64::NAN), None);
        assert_eq!(summary_label(f64::INFINITY), None);
    }

    #[test]
    fn a_summary_that_is_a_date_or_a_word_is_printed_as_it_is() {
        use arrow::array::{Date32Array, Decimal128Array};
        let label_of = |values: Arc<dyn arrow::array::Array>| {
            let field = Field::new(AGGREGATE_LABEL_COL, values.data_type().clone(), false);
            let batch = RecordBatch::try_new(Arc::new(Schema::new(vec![field])), vec![values]);
            printed(&batch.unwrap(), AGGREGATE_LABEL_COL).map(|mut all| all.remove(0))
        };
        let said = |s: &str| Some(Some(s.to_string()));
        assert_eq!(
            label_of(Arc::new(Date32Array::from(vec![19_723]))),
            said("2024-01-01")
        );
        assert_eq!(
            label_of(Arc::new(StringArray::from(vec!["Oslo"]))),
            said("Oslo")
        );
        assert_eq!(
            label_of(Arc::new(Float64Array::from(vec![3.669_266]))),
            said("3.67")
        );
        let price = Decimal128Array::from(vec![1_210]).with_precision_and_scale(10, 2);
        assert_eq!(label_of(Arc::new(price.unwrap())), said("12.1"));
        // A timestamp is not a number to a reader, summarised or not.
        let at = TimestampMicrosecondArray::from(vec![1_000_000]);
        assert_eq!(label_of(Arc::new(at)), None);
    }

    #[test]
    fn a_text_mark_labels_each_row_with_its_number_as_written() {
        use arrow::array::Int64Array;
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("year", DataType::Int64, false),
            Field::new("paid", DataType::Float64, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
                Arc::new(Int64Array::from(vec![2024, 7, -3])),
                Arc::new(Float64Array::from(vec![Some(67.85), Some(12.0), None])),
            ],
        )
        .unwrap();
        assert_eq!(
            column_as_labels(&batch, "year"),
            Some(vec![
                Some("2024".to_string()),
                Some("7".to_string()),
                Some("-3".to_string())
            ])
        );
        assert_eq!(
            column_as_labels(&batch, "paid"),
            Some(vec![
                Some("67.85".to_string()),
                Some("12".to_string()),
                None
            ])
        );

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Text, "year".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let mut scene = Scene::new();
        TextRenderer.render(&mut scene, &batch, &cm, &scales, None);
        // "2024" + "7" + "-3": a number column draws as the strings above.
        assert_eq!(count_scene_glyphs(&scene), 7, "one glyph per character");
    }

    #[test]
    fn a_number_label_is_written_from_the_type_the_table_holds_it_in() {
        use arrow::array::{Decimal128Array, Float32Array, Int64Array};
        let schema = Arc::new(Schema::new(vec![
            Field::new("f32", DataType::Float32, false),
            Field::new("big", DataType::Int64, false),
            Field::new("f64", DataType::Float64, false),
            Field::new("dec", DataType::Decimal128(10, 2), false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float32Array::from(vec![67.85_f32, -0.0, f32::NAN])),
                Arc::new(Int64Array::from(vec![9_007_199_254_740_993, i64::MIN, 0])),
                Arc::new(Float64Array::from(vec![-0.0, 0.1 + 0.2, f64::INFINITY])),
                Arc::new(
                    Decimal128Array::from(vec![1210, -5, 0])
                        .with_precision_and_scale(10, 2)
                        .unwrap(),
                ),
            ],
        )
        .unwrap();
        let labels = |col| column_as_labels(&batch, col).expect("labels");
        let some = |v: &[&str]| v.iter().map(|s| Some((*s).to_string())).collect::<Vec<_>>();
        assert_eq!(
            labels("f32"),
            [Some("67.85".into()), Some("0".into()), None]
        );
        assert_eq!(
            labels("big"),
            some(&["9007199254740993", "-9223372036854775808", "0"])
        );
        assert_eq!(
            labels("f64"),
            [Some("0".into()), Some("0.30000000000000004".into()), None]
        );
        assert_eq!(labels("dec"), some(&["12.10", "-0.05", "0.00"]));

        // A scale of zero or below, and the widest value a DECIMAL holds.
        let wide = RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("whole", DataType::Decimal128(38, 0), false),
                Field::new("hundreds", DataType::Decimal128(10, -2), false),
            ])),
            vec![
                Arc::new(
                    Decimal128Array::from(vec![42, -(10_i128.pow(38) - 1)])
                        .with_precision_and_scale(38, 0)
                        .unwrap(),
                ),
                Arc::new(
                    Decimal128Array::from(vec![42, 10_i128.pow(9)])
                        .with_precision_and_scale(10, -2)
                        .unwrap(),
                ),
            ],
        )
        .unwrap();
        let wide_labels = |col| column_as_labels(&wide, col).expect("labels");
        assert_eq!(
            wide_labels("whole"),
            some(&["42", "-99999999999999999999999999999999999999"])
        );
        assert_eq!(wide_labels("hundreds"), some(&["4200", "100000000000"]));
    }

    #[test]
    fn a_text_mark_does_not_label_a_timestamp_with_its_microseconds() {
        let schema = Arc::new(Schema::new(vec![Field::new(
            "at",
            DataType::Timestamp(TimeUnit::Microsecond, None),
            false,
        )]));
        let batch = RecordBatch::try_new(
            schema,
            vec![Arc::new(TimestampMicrosecondArray::from(vec![1_000_000]))],
        )
        .unwrap();
        assert_eq!(column_as_labels(&batch, "at"), None);
    }

    #[test]
    fn frame_anchor_places_text_without_x_or_y_and_matches_hit_boxes() {
        use brightfield_spec::layout::FrameAnchor;
        use brightfield_spec::vocab::MarkKind;

        let schema = Arc::new(Schema::new(vec![Field::new(
            "label",
            DataType::Utf8,
            false,
        )]));
        let batch = RecordBatch::try_new(
            schema,
            vec![Arc::new(StringArray::from(vec!["Taxi Pickups"]))],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::Text, "label".to_string());
        cm.set_frame_anchor(FrameAnchor::TopLeft);
        cm.set_dx(10.0);
        cm.set_dy(10.0);
        cm.set_font_size(13.2);

        let scales = infer_scales(&batch, &cm, (0.0, 335.0), (550.0, 0.0));
        assert_eq!(scales.plot_frame(), Some((0.0, 335.0, 0.0, 550.0)));

        let placed = super::placed_labels(&batch, &cm, &scales).expect("placed");
        assert_eq!(placed.len(), 1);
        assert_eq!(placed[0].x, 10.0);
        assert!((placed[0].baseline - (10.0 + 13.2 * super::RISE)).abs() < 1e-6);
        assert_eq!(placed[0].anchor, crate::text::TextAnchor::Start);

        let mut scene = Scene::new();
        TextRenderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_glyphs(&scene),
            "Taxi Pickups".chars().count(),
            "one glyph per character"
        );

        // Hit-testing (`drawn::elements`) aligns its box with Start anchor.
        let elems = crate::mark::elements(MarkKind::Text, &batch, &cm, &scales);
        assert_eq!(elems.len(), 1);
        match elems[0].outline {
            crate::pick::Outline::Box(rect) => {
                assert!((rect.x0 - 10.0).abs() < 1e-6);
                assert!(rect.x1 > rect.x0);
            }
            ref other => panic!("expected Box outline, got {other:?}"),
        }

        // Frame-anchored axes reserve no scale inset.
        let reach = TextRenderer.reach(&batch, &cm);
        assert_eq!(reach, crate::layout::Insets::default());
    }

    #[test]
    fn frame_anchor_right_combines_with_bound_y_axis() {
        use brightfield_spec::layout::FrameAnchor;

        let schema = Arc::new(Schema::new(vec![
            Field::new("sport", DataType::Utf8, false),
            Field::new("n", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["rowing", "cycling"])),
                Arc::new(StringArray::from(vec!["42", "19"])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::Y, "sport".to_string());
        cm.insert(Channel::Text, "n".to_string());
        cm.set_frame_anchor(FrameAnchor::Right);
        cm.set_dx(25.0);

        let scales = infer_scales(&batch, &cm, (105.0, 500.0), (400.0, 20.0));
        let placed = super::placed_labels(&batch, &cm, &scales).expect("placed");
        assert_eq!(placed.len(), 2);
        assert_eq!(placed[0].x, 525.0);
        assert_eq!(placed[0].anchor, crate::text::TextAnchor::End);
        assert!(
            (placed[0].baseline - placed[1].baseline).abs() > 1.0,
            "y positions come from the sport band scale"
        );
    }

    #[test]
    fn frame_anchor_yields_to_numeric_literal_on_that_axis() {
        use crate::{Scale, ScaleSet};
        use brightfield_spec::layout::FrameAnchor;

        let schema = Arc::new(Schema::new(vec![Field::new("t", DataType::Utf8, false)]));
        let batch =
            RecordBatch::try_new(schema, vec![Arc::new(StringArray::from(vec!["Threshold"]))])
                .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::Text, "t".to_string());
        cm.insert_literal(Channel::X, 20.0);
        cm.set_frame_anchor(FrameAnchor::Top);

        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 0.0,
                range_end: 200.0,
                tuning: Default::default(),
            },
        );
        scales.set_plot_frame((0.0, 200.0, 10.0, 110.0));

        let placed = super::placed_labels(&batch, &cm, &scales).expect("placed");
        assert_eq!(placed.len(), 1);
        assert!(
            (placed[0].x - 40.0).abs() < 1e-6,
            "numeric literal x=20 must map via x scale (40 px), not frameAnchor centre (100 px): got {}",
            placed[0].x
        );
        assert!(
            (placed[0].baseline - (10.0 + f64::from(super::TEXT_MARK_SIZE) * super::RISE)).abs()
                < 1e-6,
            "unbound y still comes from frameAnchor: top"
        );
    }

    #[test]
    fn literal_text_arrays_wrapping_overflow_and_styling_options_work() {
        use brightfield_spec::layout::{
            BlendMode, FontStyle, FontWeight, FrameAnchor, LineAnchor, MarkStyle, NumberOrColumn,
            TextAnchorWord, TextOverflow,
        };

        let batch = RecordBatch::try_from_iter([
            ("x", Arc::new(Float64Array::from(vec![5.0])) as _),
            ("y", Arc::new(Float64Array::from(vec![5.0])) as _),
            (
                "long",
                Arc::new(StringArray::from(vec!["alpha beta gamma delta"])) as _,
            ),
        ])
        .unwrap();

        // Inline literal `text: ['2019']`.
        let mut lit_cm = ChannelMap::new();
        lit_cm.insert(Channel::X, "x".into());
        lit_cm.insert(Channel::Y, "y".into());
        lit_cm.set_literal_texts(vec![Some("2019".into())]);
        let scales = infer_scales(&batch, &lit_cm, (0.0, 200.0), (100.0, 0.0));
        let mut lit_scene = Scene::new();
        TextRenderer.render(&mut lit_scene, &batch, &lit_cm, &scales, None);
        assert_eq!(count_scene_glyphs(&lit_scene), 4);

        // `frameAnchor: top` with explicit `lineAnchor: bottom, dy: -7` (as in normalize.yaml).
        let mut norm_cm = ChannelMap::new();
        norm_cm.insert(Channel::X, "x".into());
        norm_cm.set_literal_texts(vec![Some("2013-05-13".into())]);
        norm_cm.set_frame_anchor(FrameAnchor::Top);
        norm_cm.set_dy(-7.0);
        norm_cm.set_style(MarkStyle {
            line_anchor: Some(LineAnchor::Bottom),
            text_anchor: Some(TextAnchorWord::Start),
            ..MarkStyle::default()
        });
        let mut norm_scales = scales.clone();
        norm_scales.set_plot_frame((0.0, 200.0, 20.0, 120.0));
        let placed = super::placed_labels_for(super::TextAxis::X, &batch, &norm_cm, &norm_scales)
            .expect("placed");
        assert!((placed[0].baseline - 13.0).abs() < 1e-6);
        assert_eq!(placed[0].anchor, crate::text::TextAnchor::Start);

        // `lineWidth` wraps and `lineHeight` changes vertical spacing.
        let mut wrap_cm = ChannelMap::new();
        wrap_cm.insert(Channel::X, "x".into());
        wrap_cm.insert(Channel::Y, "y".into());
        wrap_cm.insert(Channel::Text, "long".into());
        wrap_cm.set_style(MarkStyle {
            line_width: Some(5.0),
            line_height: Some(1.0),
            ..MarkStyle::default()
        });
        let wrapped = super::placed_labels(&batch, &wrap_cm, &scales).expect("wrapped");
        assert!(
            wrapped[0].lines.len() >= 2,
            "should wrap: {:?}",
            wrapped[0].lines
        );
        let gap1 = wrapped[0].line_offsets[1] - wrapped[0].line_offsets[0];
        wrap_cm.set_style(MarkStyle {
            line_width: Some(5.0),
            line_height: Some(2.0),
            ..MarkStyle::default()
        });
        let spaced = super::placed_labels(&batch, &wrap_cm, &scales).expect("spaced");
        let gap2 = spaced[0].line_offsets[1] - spaced[0].line_offsets[0];
        assert!((gap2 - gap1 * 2.0).abs() < 1e-6);

        // `textOverflow` modes truncate to `lineWidth`.
        let font = crate::text::FontSpec::default();
        for mode in [
            TextOverflow::ClipStart,
            TextOverflow::ClipEnd,
            TextOverflow::EllipsisStart,
            TextOverflow::EllipsisMiddle,
            TextOverflow::EllipsisEnd,
        ] {
            let lines =
                crate::text::layout_lines("abcdefghijklmno", 11.0, font, Some(4.0), Some(mode));
            assert_eq!(lines.len(), 1);
            assert!(
                lines[0].len() < "abcdefghijklmno".len(),
                "{mode:?}: {:?}",
                lines[0]
            );
            if matches!(
                mode,
                TextOverflow::EllipsisStart
                    | TextOverflow::EllipsisMiddle
                    | TextOverflow::EllipsisEnd
            ) {
                assert!(lines[0].contains('…'), "{mode:?}: {:?}", lines[0]);
            }
        }

        // `monospace`, `fontWeight`, `fontStyle`, `rotate`, `stroke`, `paintOrder`, `mixBlendMode`.
        let mut plain_cm = ChannelMap::new();
        plain_cm.insert(Channel::X, "x".into());
        plain_cm.insert(Channel::Y, "y".into());
        plain_cm.insert(Channel::Text, "long".into());
        let mut styled_cm = plain_cm.clone();
        styled_cm.insert_colour(Channel::Fill, peniko::Color::from_rgb8(0x46, 0x82, 0xb4));
        styled_cm.insert_colour(Channel::Stroke, peniko::Color::BLACK);
        styled_cm.set_style(MarkStyle {
            monospace: true,
            font_weight: Some(FontWeight::Bold),
            font_style: Some(FontStyle::Italic),
            rotate: Some(NumberOrColumn::Number(25.0)),
            fill_opacity: Some(NumberOrColumn::Number(0.6)),
            stroke_width: Some(NumberOrColumn::Number(2.0)),
            stroke_opacity: Some(NumberOrColumn::Number(0.8)),
            dashes: Some(vec![3.0, 2.0]),
            dash_offset: 1.0,
            blend: Some(BlendMode::Multiply),
            stroke_first: Some(true),
            ..MarkStyle::default()
        });
        let mut plain_scene = Scene::new();
        let mut styled_scene = Scene::new();
        TextRenderer.render(&mut plain_scene, &batch, &plain_cm, &scales, None);
        TextRenderer.render(&mut styled_scene, &batch, &styled_cm, &scales, None);
        assert!(
            !styled_scene.encoding().path_data.is_empty(),
            "stroked text emits glyph paths"
        );
        assert_ne!(
            plain_scene.encoding().resources.glyph_runs[0].transform,
            styled_scene.encoding().resources.glyph_runs[0].transform
        );
    }

    #[test]
    fn text_x_interval_widens_axis_domain_and_leaves_xy_untouched() {
        use brightfield_spec::layout::{Interval, MarkStyle};

        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.5, 3.8])) as arrow::array::ArrayRef,
            ),
            (
                "y",
                Arc::new(Float64Array::from(vec![1.5, 3.8])) as arrow::array::ArrayRef,
            ),
            ("label", Arc::new(StringArray::from(vec!["a", "b"]))),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".into());
        cm.insert(Channel::Y, "y".into());
        cm.insert(Channel::Text, "label".into());
        cm.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        let mut scales_x = infer_scales(&batch, &cm, (10.0, 110.0), (80.0, 20.0));
        scales_x.set_plot_frame((10.0, 110.0, 20.0, 80.0));
        super::TextAxisRenderer {
            axis: super::TextAxis::X,
        }
        .augment_scales(&mut scales_x, &batch, &cm, (10.0, 110.0), (80.0, 20.0));
        assert_eq!(scales_x.get(Channel::X).unwrap().domain_min(), Some(1.5));
        assert_eq!(scales_x.get(Channel::X).unwrap().domain_max(), Some(3.8));
        assert_eq!(scales_x.get(Channel::Y).unwrap().domain_min(), Some(0.0));
        assert_eq!(scales_x.get(Channel::Y).unwrap().domain_max(), Some(4.0));
        let placed = super::placed_labels_for(super::TextAxis::X, &batch, &cm, &scales_x)
            .expect("textX placed");
        assert!(placed
            .iter()
            .all(|item| (20.0..=80.0).contains(&item.pivot_y)));
        // y = 1.5 snaps to midpoint 1.0 (1/4 up [0, 4] -> 65 px); y = 3.8 snaps to 3.0 (3/4 up -> 35 px).
        assert!((placed[0].x - 10.0).abs() < 1e-6);
        assert!((placed[1].x - 110.0).abs() < 1e-6);
        assert!((placed[0].pivot_y - 65.0).abs() < 1e-6);
        assert!((placed[1].pivot_y - 35.0).abs() < 1e-6);

        let mut scales_y = infer_scales(&batch, &cm, (10.0, 110.0), (80.0, 20.0));
        scales_y.set_plot_frame((10.0, 110.0, 20.0, 80.0));
        super::TextAxisRenderer {
            axis: super::TextAxis::Y,
        }
        .augment_scales(&mut scales_y, &batch, &cm, (10.0, 110.0), (80.0, 20.0));
        assert_eq!(scales_y.get(Channel::X).unwrap().domain_min(), Some(0.0));
        assert_eq!(scales_y.get(Channel::X).unwrap().domain_max(), Some(4.0));
        assert_eq!(scales_y.get(Channel::Y).unwrap().domain_min(), Some(1.5));
        assert_eq!(scales_y.get(Channel::Y).unwrap().domain_max(), Some(3.8));
        let placed_y = super::placed_labels_for(super::TextAxis::Y, &batch, &cm, &scales_y)
            .expect("textY placed");
        assert!((placed_y[0].x - 35.0).abs() < 1e-6);
        assert!((placed_y[1].x - 85.0).abs() < 1e-6);
        assert!((placed_y[0].pivot_y - 80.0).abs() < 1e-6);
        assert!((placed_y[1].pivot_y - 20.0).abs() < 1e-6);

        let mut scales_xy = infer_scales(&batch, &cm, (10.0, 110.0), (80.0, 20.0));
        super::TextAxisRenderer {
            axis: super::TextAxis::Xy,
        }
        .augment_scales(&mut scales_xy, &batch, &cm, (10.0, 110.0), (80.0, 20.0));
        assert_eq!(scales_xy.get(Channel::X).unwrap().domain_min(), Some(1.5));
        assert_eq!(scales_xy.get(Channel::X).unwrap().domain_max(), Some(3.8));
        assert_eq!(scales_xy.get(Channel::Y).unwrap().domain_min(), Some(1.5));
        assert_eq!(scales_xy.get(Channel::Y).unwrap().domain_max(), Some(3.8));
    }
}

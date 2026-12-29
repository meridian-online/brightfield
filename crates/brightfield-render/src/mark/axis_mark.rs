//! Explicit axis and grid mark renderers (`axisX`, `axisY`, `axisFx`, `axisFy`,
//! `gridX`, `gridY`, `gridFx`, `gridFy`).
//!
//! Shares tick computation (`crate::axis::compute_ticks_formatted`), thinning
//! (`crate::axis::thinned_x_ticks`), `Paint`, and `StyledText` drawing with the
//! plot's built-in axes and text marks so explicit and implicit chrome stay
//! consistent.

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{
    FrameAnchor, FrameEdge, LabelAnchor, LabelArrow, LineAnchor, TextAnchorWord, DEFAULT_TICK_COUNT,
};
use kurbo::{Line, Stroke};
use vello::Scene;

use crate::axis::{
    compute_ticks_formatted, format_number, thinned_x_ticks, Tick, DESCENT, TICK_LENGTH, TITLE_GAP,
};
use crate::channel::{AxisMarkKind, AxisMarkOptions, Channel, ChannelMap, TickValue};
use crate::facet::FacetGrid;
use crate::ink::ChartInk;
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet};
use crate::text::{
    draw_text_styled, layout_lines, measure_width_styled, FontSpec, StyledText, TextAnchor,
    LABEL_SIZE, TITLE_SIZE,
};

use super::{column_as_f64, mark_side_insets, scale_alpha, HighlightState, MarkRenderer};

/// Default tick padding between tick marks and tick labels (in pixels).
const DEFAULT_TICK_PADDING: f64 = 3.0;

/// Default stroke width for explicit gridlines (matches `grid.rs`).
const GRID_STROKE_WIDTH: f64 = 0.5;

/// Default stroke width for explicit axis lines and tick marks (matches `axis.rs`).
const AXIS_STROKE_WIDTH: f64 = 1.0;

/// Default halo stroke width when `textStroke` is set without `textStrokeWidth`.
const DEFAULT_TEXT_STROKE_WIDTH: f64 = 4.0;

/// Default spacing (px) used when `tickSpacing` is unset and no `ticks` count is given.
const PLOT_TOP_EM: f64 = 0.71;
const PLOT_MIDDLE_EM: f64 = 0.32;

/// Re-exported alias for clarity in `mark.rs`.
pub use crate::channel::AxisMarkKind as ExplicitAxisKind;

/// Renders one of the eight explicit axis or grid mark kinds.
#[derive(Debug, Clone, Copy)]
pub struct AxisMarkRenderer {
    /// Which axis or grid mark this renderer draws.
    pub kind: AxisMarkKind,
}

impl MarkRenderer for AxisMarkRenderer {
    fn clips_to_plot(&self) -> bool {
        !self.kind.is_axis()
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let default_opts = AxisMarkOptions::default();
        let opts = channel_map
            .axis_mark()
            .map_or(&default_opts, |config| &config.options);
        let frame = plot_frame(scales);
        if self.kind.is_axis() {
            let pos_channel = if self.kind.is_horizontal() {
                Channel::X
            } else {
                Channel::Y
            };
            let Some(scale) = scales.get(pos_channel) else {
                return;
            };
            let Some(frame) = frame else {
                return;
            };
            let axis_len = (scale.range_end() - scale.range_start()).abs();
            let ticks = resolve_ticks(scale, axis_len, opts);
            let default_tick_size = if self.kind.is_facet() {
                0.0
            } else {
                TICK_LENGTH
            };
            let anchor = resolve_axis_anchor(self.kind, channel_map);
            let ctx = AxisDrawCtx {
                kind: self.kind,
                frame,
                anchor,
                scale: Some(scale),
                ticks: &ticks,
                default_tick_size,
                opts,
                channel_map,
                batch,
                ink: scales.ink(),
            };
            render_axis_geometry(scene, &ctx);
        } else {
            let Some(frame) = frame else {
                return;
            };
            render_grid_geometry(scene, self.kind, frame, scales, channel_map, batch, opts);
        }
    }
}

/// Draw an explicit `axisFx` or `axisFy` mark along a [`FacetGrid`]'s columns or rows.
pub(crate) fn render_facet_axis_mark(
    scene: &mut Scene,
    grid: &FacetGrid,
    channel_map: &ChannelMap,
    batch: &RecordBatch,
    kind: AxisMarkKind,
    ink: ChartInk,
) {
    let Some(config) = channel_map.axis_mark() else {
        return;
    };
    let (columns, rows) = grid.drawn();
    if columns == 0 || rows == 0 {
        return;
    }
    let first = grid.panel_rect(0, 0);
    let last = grid.panel_rect(columns - 1, rows - 1);
    let frame = (first.x0, last.x1, first.y0, last.y1);
    let ticks: Vec<Tick> = if kind == AxisMarkKind::AxisFx {
        grid.column_names()
            .into_iter()
            .enumerate()
            .map(|(col, name)| Tick {
                value: col as f64,
                label: name.to_string(),
                position: grid.panel_rect(col, 0).center().x,
            })
            .collect()
    } else {
        grid.row_names()
            .into_iter()
            .enumerate()
            .map(|(row, name)| Tick {
                value: row as f64,
                label: name.to_string(),
                position: grid.panel_rect(0, row).center().y,
            })
            .collect()
    };
    if ticks.is_empty() {
        return;
    }
    let anchor = resolve_axis_anchor(kind, channel_map);
    let ctx = AxisDrawCtx {
        kind,
        frame,
        anchor,
        scale: None,
        ticks: &ticks,
        default_tick_size: 0.0,
        opts: &config.options,
        channel_map,
        batch,
        ink,
    };
    render_axis_geometry(scene, &ctx);
}

/// Draw an explicit `gridFx` or `gridFy` mark across a [`FacetGrid`].
pub(crate) fn render_facet_grid_mark(
    scene: &mut Scene,
    grid: &FacetGrid,
    channel_map: &ChannelMap,
    batch: &RecordBatch,
    kind: AxisMarkKind,
    ink: ChartInk,
) {
    let Some(config) = channel_map.axis_mark() else {
        return;
    };
    let (columns, rows) = grid.drawn();
    if columns == 0 || rows == 0 {
        return;
    }
    let first = grid.panel_rect(0, 0);
    let last = grid.panel_rect(columns - 1, rows - 1);
    let (il, it, ir, ib) = mark_side_insets(channel_map);
    let stroke_colour = channel_map
        .colour_in(Channel::Stroke, ink)
        .or_else(|| config.options.color_in(ink))
        .unwrap_or(ink.grid);
    let paint = Paint::of(channel_map, batch, Stroke::new(GRID_STROKE_WIDTH));
    if kind == AxisMarkKind::GridFx {
        let y0 = first.y0 + it;
        let y1 = last.y1 - ib;
        if y1 < y0 {
            return;
        }
        for col in 0..columns {
            let x = grid.panel_rect(col, 0).center().x;
            paint.stroke(scene, 0, &Line::new((x, y0), (x, y1)), stroke_colour);
        }
    } else {
        let x0 = first.x0 + il;
        let x1 = last.x1 - ir;
        if x1 < x0 {
            return;
        }
        for row in 0..rows {
            let y = grid.panel_rect(0, row).center().y;
            paint.stroke(scene, 0, &Line::new((x0, y), (x1, y)), stroke_colour);
        }
    }
}

/// Bundled drawing inputs for one explicit axis mark.
struct AxisDrawCtx<'a> {
    kind: AxisMarkKind,
    frame: (f64, f64, f64, f64),
    anchor: FrameEdge,
    scale: Option<&'a Scale>,
    ticks: &'a [Tick],
    default_tick_size: f64,
    opts: &'a AxisMarkOptions,
    channel_map: &'a ChannelMap,
    batch: &'a RecordBatch,
    ink: ChartInk,
}

fn plot_frame(scales: &ScaleSet) -> Option<(f64, f64, f64, f64)> {
    scales.plot_frame().or_else(|| {
        let xs = scales.get(Channel::X)?;
        let ys = scales.get(Channel::Y)?;
        Some((
            xs.range_start().min(xs.range_end()),
            xs.range_start().max(xs.range_end()),
            ys.range_start().min(ys.range_end()),
            ys.range_start().max(ys.range_end()),
        ))
    })
}

fn resolve_axis_anchor(kind: AxisMarkKind, channel_map: &ChannelMap) -> FrameEdge {
    let style_anchor = channel_map.style().anchor;
    let frame_anchor = channel_map.frame_anchor();
    if kind.is_horizontal() {
        match style_anchor {
            Some(FrameEdge::Top) => FrameEdge::Top,
            Some(FrameEdge::Bottom) => FrameEdge::Bottom,
            _ => match frame_anchor {
                Some(FrameAnchor::Top | FrameAnchor::TopLeft | FrameAnchor::TopRight) => {
                    FrameEdge::Top
                }
                Some(FrameAnchor::Bottom | FrameAnchor::BottomLeft | FrameAnchor::BottomRight) => {
                    FrameEdge::Bottom
                }
                _ if kind == AxisMarkKind::AxisFx => FrameEdge::Top,
                _ => FrameEdge::Bottom,
            },
        }
    } else {
        match style_anchor {
            Some(FrameEdge::Left) => FrameEdge::Left,
            Some(FrameEdge::Right) => FrameEdge::Right,
            _ => match frame_anchor {
                Some(FrameAnchor::Left | FrameAnchor::TopLeft | FrameAnchor::BottomLeft) => {
                    FrameEdge::Left
                }
                Some(FrameAnchor::Right | FrameAnchor::TopRight | FrameAnchor::BottomRight) => {
                    FrameEdge::Right
                }
                _ if kind == AxisMarkKind::AxisFy => FrameEdge::Right,
                _ => FrameEdge::Left,
            },
        }
    }
}

fn resolve_ticks(scale: &Scale, axis_len_px: f64, opts: &AxisMarkOptions) -> Vec<Tick> {
    if let Some(values) = &opts.ticks_values {
        let mut out = Vec::with_capacity(values.len());
        for value in values {
            match value {
                TickValue::Number(v) if v.is_finite() => {
                    let position = scale.map_f64(*v);
                    if !position.is_finite() {
                        continue;
                    }
                    let label = match &opts.tick_format {
                        Some(brightfield_spec::layout::AxisFormat::Number(fmt)) => fmt.format(*v),
                        Some(brightfield_spec::layout::AxisFormat::Date(fmt)) => {
                            fmt.format(*v as i64)
                        }
                        None => format_number(*v),
                    };
                    out.push(Tick {
                        value: *v,
                        label,
                        position,
                    });
                }
                TickValue::Text(s) => {
                    if let Some(position) = scale.map_category(s) {
                        out.push(Tick {
                            value: out.len() as f64,
                            label: s.clone(),
                            position,
                        });
                    }
                }
                TickValue::Number(_) => {}
            }
        }
        return out;
    }
    let target = if let Some(count) = opts.ticks_count {
        count
    } else if let Some(spacing) = opts.tick_spacing {
        (axis_len_px / spacing).round().max(1.0) as usize
    } else {
        DEFAULT_TICK_COUNT
    };
    if target == 0 {
        return Vec::new();
    }
    compute_ticks_formatted(scale, target, opts.tick_format.as_ref())
}

fn render_grid_geometry(
    scene: &mut Scene,
    kind: AxisMarkKind,
    (fx0, fx1, fy0, fy1): (f64, f64, f64, f64),
    scales: &ScaleSet,
    channel_map: &ChannelMap,
    batch: &RecordBatch,
    opts: &AxisMarkOptions,
) {
    let pos_channel = if kind.is_horizontal() {
        Channel::X
    } else {
        Channel::Y
    };
    let Some(scale) = scales.get(pos_channel) else {
        return;
    };
    let axis_len = (scale.range_end() - scale.range_start()).abs();
    let ticks = resolve_ticks(scale, axis_len, opts);
    if ticks.is_empty() {
        return;
    }
    let ink = scales.ink();
    let stroke_colour = channel_map
        .colour_in(Channel::Stroke, ink)
        .or_else(|| opts.color_in(ink))
        .unwrap_or(ink.grid);
    let paint = Paint::of(channel_map, batch, Stroke::new(GRID_STROKE_WIDTH));
    let (il, it, ir, ib) = mark_side_insets(channel_map);
    let style = channel_map.style();

    if kind.is_horizontal() {
        let (mut y0, mut y1) = (fy0 + it, fy1 - ib);
        if let Some(y_scale) = scales.get(Channel::Y) {
            let y1_bound = grid_bound(batch, channel_map, Channel::Y1, y_scale);
            let y2_bound = grid_bound(batch, channel_map, Channel::Y2, y_scale);
            if y1_bound.is_some() || y2_bound.is_some() {
                let a = y1_bound.unwrap_or_else(|| y_scale.range_start().clamp(y0, y1));
                let b = y2_bound.unwrap_or_else(|| y_scale.range_end().clamp(y0, y1));
                let (lo, hi) = (a.min(b), a.max(b));
                y0 = lo.max(fy0 + it);
                y1 = hi.min(fy1 - ib);
            } else if let Some(b) = grid_bound(batch, channel_map, Channel::Y, y_scale) {
                match style.anchor {
                    Some(FrameEdge::Top) => y1 = b.min(y1).max(y0),
                    Some(FrameEdge::Bottom) => y0 = b.max(y0).min(y1),
                    _ => {}
                }
            }
        }
        if y1 < y0 {
            return;
        }
        for tick in ticks {
            paint.stroke(
                scene,
                0,
                &Line::new((tick.position, y0), (tick.position, y1)),
                stroke_colour,
            );
        }
    } else {
        let (mut x0, mut x1) = (fx0 + il, fx1 - ir);
        if let Some(x_scale) = scales.get(Channel::X) {
            let x1_bound = grid_bound(batch, channel_map, Channel::X1, x_scale);
            let x2_bound = grid_bound(batch, channel_map, Channel::X2, x_scale);
            if x1_bound.is_some() || x2_bound.is_some() {
                let a = x1_bound.unwrap_or(x0);
                let b = x2_bound.unwrap_or(x1);
                let (lo, hi) = (a.min(b), a.max(b));
                x0 = lo.max(fx0 + il);
                x1 = hi.min(fx1 - ir);
            } else if let Some(b) = grid_bound(batch, channel_map, Channel::X, x_scale) {
                match style.anchor {
                    Some(FrameEdge::Left) => x1 = b.min(x1).max(x0),
                    Some(FrameEdge::Right) => x0 = b.max(x0).min(x1),
                    _ => {}
                }
            }
        }
        if x1 < x0 {
            return;
        }
        for tick in ticks {
            paint.stroke(
                scene,
                0,
                &Line::new((x0, tick.position), (x1, tick.position)),
                stroke_colour,
            );
        }
    }
}

fn grid_bound(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    ch: Channel,
    scale: &Scale,
) -> Option<f64> {
    channel_map
        .literal(ch)
        .map(|v| scale.map_f64(v))
        .or_else(|| {
            let col = channel_map.get(ch)?;
            let vals = column_as_f64(batch, col)?;
            let v = vals.into_iter().flatten().find(|v| v.is_finite())?;
            Some(scale.map_f64(v))
        })
        .filter(|v| v.is_finite())
}

fn line_anchor_offset(
    size: f64,
    line_count: usize,
    line_height_px: f64,
    anchor: LineAnchor,
) -> Vec<f64> {
    let n = line_count as f64;
    match anchor {
        LineAnchor::Top => (0..line_count)
            .map(|i| size * PLOT_TOP_EM + i as f64 * line_height_px)
            .collect(),
        LineAnchor::Middle => (0..line_count)
            .map(|i| size * PLOT_MIDDLE_EM + (i as f64 - (n - 1.0) / 2.0) * line_height_px)
            .collect(),
        LineAnchor::Bottom => (0..line_count)
            .map(|i| (i as f64 - (n - 1.0)) * line_height_px)
            .collect(),
    }
}

fn font_spec(channel_map: &ChannelMap) -> FontSpec {
    let style = channel_map.style();
    FontSpec {
        monospace: style.monospace,
        weight: style.font_weight.unwrap_or_default(),
        style: style.font_style.unwrap_or_default(),
    }
}

fn arrow_suffix(ctx: &AxisDrawCtx<'_>) -> Option<&'static str> {
    let arrow = ctx.opts.label_arrow?;
    match arrow {
        LabelArrow::None => None,
        LabelArrow::Up => Some(" ↑"),
        LabelArrow::Right => Some(" →"),
        LabelArrow::Down => Some(" ↓"),
        LabelArrow::Left => Some(" ←"),
        LabelArrow::Auto => {
            let scale = ctx.scale?;
            if matches!(scale, Scale::Band { .. }) {
                return None;
            }
            let reversed = scale.range_start() > scale.range_end();
            if ctx.kind.is_horizontal() {
                Some(if reversed { " ←" } else { " →" })
            } else {
                Some(if reversed { " ↓" } else { " ↑" })
            }
        }
    }
}

fn render_axis_geometry(scene: &mut Scene, ctx: &AxisDrawCtx<'_>) {
    let (fx0, fx1, fy0, fy1) = ctx.frame;
    let (il, it, ir, ib) = mark_side_insets(ctx.channel_map);
    let style = ctx.channel_map.style();
    let dx = style.dx;
    let dy = style.dy;
    let tick_size = ctx.opts.tick_size.unwrap_or(ctx.default_tick_size);
    let tick_padding = ctx.opts.tick_padding.unwrap_or(DEFAULT_TICK_PADDING);
    let size = ctx.channel_map.font_size().unwrap_or(LABEL_SIZE);
    let size_f64 = f64::from(size);
    let font = font_spec(ctx.channel_map);
    let line_height_px = style.line_height.unwrap_or(1.0) * size_f64;
    let const_rotate = match &style.rotate {
        Some(brightfield_spec::layout::NumberOrColumn::Number(deg)) if deg.is_finite() => *deg,
        _ => 0.0,
    };
    let rotate_deg = ctx.opts.tick_rotate.unwrap_or(0.0) + const_rotate;

    let paint = Paint::of(ctx.channel_map, ctx.batch, Stroke::new(AXIS_STROKE_WIDTH));
    let axis_stroke = ctx
        .channel_map
        .colour_in(Channel::Stroke, ctx.ink)
        .or_else(|| ctx.opts.color_in(ctx.ink))
        .unwrap_or(ctx.ink.axis);
    let tick_stroke = ctx
        .channel_map
        .colour_in(Channel::Stroke, ctx.ink)
        .or_else(|| ctx.opts.color_in(ctx.ink))
        .unwrap_or(ctx.ink.tick);
    let label_fill = paint.fill_colour(
        ctx.channel_map
            .colour_in(Channel::Fill, ctx.ink)
            .or_else(|| ctx.opts.color_in(ctx.ink))
            .unwrap_or(ctx.ink.label),
        0,
    );
    let title_fill = paint.fill_colour(
        ctx.channel_map
            .colour_in(Channel::Fill, ctx.ink)
            .or_else(|| ctx.opts.color_in(ctx.ink))
            .unwrap_or(ctx.ink.title),
        0,
    );
    let text_stroke_style = Stroke::new(
        ctx.opts
            .text_stroke_width
            .unwrap_or(DEFAULT_TEXT_STROKE_WIDTH),
    );
    let text_stroke = ctx.opts.text_stroke_in(ctx.ink).map(|c| {
        let opacity = ctx.opts.text_stroke_opacity.unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        (scale_alpha(c, opacity), &text_stroke_style)
    });
    let stroke_first = style.stroke_first.unwrap_or(text_stroke.is_some());

    if ctx.kind.is_horizontal() {
        let y = match ctx.anchor {
            FrameEdge::Top => fy0 + it,
            _ => fy1 - ib,
        };
        let sign = if ctx.anchor == FrameEdge::Top {
            -1.0
        } else {
            1.0
        };
        if tick_size != 0.0 {
            paint.stroke(scene, 0, &Line::new((fx0, y), (fx1, y)), axis_stroke);
            for tick in ctx.ticks {
                paint.stroke(
                    scene,
                    0,
                    &Line::new((tick.position, y), (tick.position, y + sign * tick_size)),
                    tick_stroke,
                );
            }
        }

        let default_text_anchor = TextAnchor::Middle;
        let text_anchor = match style.text_anchor {
            Some(TextAnchorWord::Start) => TextAnchor::Start,
            Some(TextAnchorWord::Middle) => TextAnchor::Middle,
            Some(TextAnchorWord::End) => TextAnchor::End,
            None => default_text_anchor,
        };
        let line_anchor = style
            .line_anchor
            .unwrap_or(if ctx.anchor == FrameEdge::Top {
                LineAnchor::Bottom
            } else {
                LineAnchor::Top
            });
        let label_y = y + sign * (tick_size.max(0.0) + tick_padding) + dy;
        let use_thinning = ctx.opts.ticks_values.is_none()
            && !ctx.kind.is_facet()
            && rotate_deg == 0.0
            && style.line_width.is_none()
            && style.text_anchor.is_none()
            && style.line_anchor.is_none()
            && font == FontSpec::default()
            && (size - LABEL_SIZE).abs() < f32::EPSILON
            && dx == 0.0;
        let chosen: Vec<&Tick> = if use_thinning {
            let max_w = (fx1 - fx0).max(0.0) + 120.0;
            thinned_x_ticks(ctx.ticks, size, max_w)
        } else {
            ctx.ticks.iter().collect()
        };
        for tick in chosen {
            if tick.label.is_empty() {
                continue;
            }
            let lines = layout_lines(
                &tick.label,
                size,
                font,
                style.line_width,
                style.text_overflow,
            );
            let offsets = line_anchor_offset(size_f64, lines.len(), line_height_px, line_anchor);
            draw_text_styled(
                scene,
                &StyledText {
                    lines: &lines,
                    line_offsets: &offsets,
                    x: tick.position + dx,
                    y: label_y,
                    size,
                    anchor: text_anchor,
                    font,
                    rotate_deg,
                    fill: Some(label_fill),
                    stroke: text_stroke,
                    stroke_first,
                    blend: paint.blend(),
                },
            );
        }

        if let Some(Some(raw_label)) = &ctx.opts.label {
            if !raw_label.is_empty() {
                let text = match arrow_suffix(ctx) {
                    Some(arrow) => format!("{raw_label}{arrow}"),
                    None => raw_label.clone(),
                };
                let default_offset = tick_size.max(0.0)
                    + tick_padding
                    + size_f64
                    + TITLE_GAP
                    + f64::from(TITLE_SIZE);
                let offset = ctx.opts.label_offset.unwrap_or(default_offset);
                let title_y = y + sign * offset + dy;
                let (title_x, anchor) = match ctx.opts.label_anchor.unwrap_or(LabelAnchor::Center) {
                    LabelAnchor::Left => (fx0 + dx, TextAnchor::Start),
                    LabelAnchor::Right => (fx1 + dx, TextAnchor::End),
                    _ => (f64::midpoint(fx0, fx1) + dx, TextAnchor::Middle),
                };
                let lines = [text];
                let offsets = [0.0];
                draw_text_styled(
                    scene,
                    &StyledText {
                        lines: &lines,
                        line_offsets: &offsets,
                        x: title_x,
                        y: title_y,
                        size: TITLE_SIZE,
                        anchor,
                        font,
                        rotate_deg: 0.0,
                        fill: Some(title_fill),
                        stroke: None,
                        stroke_first: false,
                        blend: paint.blend(),
                    },
                );
            }
        }
    } else {
        let x = match ctx.anchor {
            FrameEdge::Right => fx1 - ir,
            _ => fx0 + il,
        };
        let sign = if ctx.anchor == FrameEdge::Right {
            1.0
        } else {
            -1.0
        };
        if tick_size != 0.0 {
            paint.stroke(scene, 0, &Line::new((x, fy0), (x, fy1)), axis_stroke);
            for tick in ctx.ticks {
                paint.stroke(
                    scene,
                    0,
                    &Line::new((x, tick.position), (x + sign * tick_size, tick.position)),
                    tick_stroke,
                );
            }
        }

        let default_text_anchor = if ctx.anchor == FrameEdge::Right {
            TextAnchor::Start
        } else {
            TextAnchor::End
        };
        let text_anchor = match style.text_anchor {
            Some(TextAnchorWord::Start) => TextAnchor::Start,
            Some(TextAnchorWord::Middle) => TextAnchor::Middle,
            Some(TextAnchorWord::End) => TextAnchor::End,
            None => default_text_anchor,
        };
        let line_anchor = style.line_anchor.unwrap_or(LineAnchor::Middle);
        let label_x = x + sign * (tick_size.max(0.0) + tick_padding) + dx;
        for tick in ctx.ticks {
            if tick.label.is_empty() {
                continue;
            }
            let lines = layout_lines(
                &tick.label,
                size,
                font,
                style.line_width,
                style.text_overflow,
            );
            let offsets = line_anchor_offset(size_f64, lines.len(), line_height_px, line_anchor);
            draw_text_styled(
                scene,
                &StyledText {
                    lines: &lines,
                    line_offsets: &offsets,
                    x: label_x,
                    y: tick.position + dy,
                    size,
                    anchor: text_anchor,
                    font,
                    rotate_deg,
                    fill: Some(label_fill),
                    stroke: text_stroke,
                    stroke_first,
                    blend: paint.blend(),
                },
            );
        }

        if let Some(Some(raw_label)) = &ctx.opts.label {
            if !raw_label.is_empty() {
                let text = match arrow_suffix(ctx) {
                    Some(arrow) => format!("{raw_label}{arrow}"),
                    None => raw_label.clone(),
                };
                let max_tick_w = ctx
                    .ticks
                    .iter()
                    .map(|t| measure_width_styled(&t.label, size, font))
                    .fold(0.0_f64, f64::max);
                let default_offset = tick_size.max(0.0)
                    + tick_padding
                    + max_tick_w
                    + TITLE_GAP
                    + f64::from(TITLE_SIZE) * (1.0 - DESCENT);
                let offset = ctx.opts.label_offset.unwrap_or(default_offset);
                let title_x = x + sign * offset + dx;
                let (title_y, anchor, rot) =
                    match ctx.opts.label_anchor.unwrap_or(LabelAnchor::Center) {
                        LabelAnchor::Top => (fy0 + dy, TextAnchor::End, -90.0),
                        LabelAnchor::Bottom => (fy1 + dy, TextAnchor::Start, -90.0),
                        _ => (
                            f64::midpoint(fy0, fy1) + dy,
                            TextAnchor::Middle,
                            if ctx.anchor == FrameEdge::Right {
                                90.0
                            } else {
                                -90.0
                            },
                        ),
                    };
                let lines = [text];
                let offsets = [0.0];
                draw_text_styled(
                    scene,
                    &StyledText {
                        lines: &lines,
                        line_offsets: &offsets,
                        x: title_x,
                        y: title_y,
                        size: TITLE_SIZE,
                        anchor,
                        font,
                        rotate_deg: rot,
                        fill: Some(title_fill),
                        stroke: None,
                        stroke_first: false,
                        blend: paint.blend(),
                    },
                );
            }
        }
    }
}

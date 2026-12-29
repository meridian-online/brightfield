//! Explicit axis and grid mark renderers (`axisX`, `axisY`, `axisFx`, `axisFy`,
//! `gridX`, `gridY`, `gridFx`, `gridFy`).
//!
//! Delegates tick computation (`crate::axis::compute_ticks_formatted`), label
//! thinning and vertical collision layout (`crate::axis::plan_x_axis_labels`,
//! `crate::axis::plan_y_axis_labels_at`), axis/tick stroking
//! (`crate::axis::stroke_axis_and_ticks`), gridline spans
//! (`crate::grid::render_x_grid_span`, `crate::grid::render_y_grid_span`), and
//! text styling (`crate::mark::text::{font_spec, line_offsets}`, `StyledText`)
//! to the shared chart helpers so explicit and implicit chrome stay consistent.

use std::collections::BTreeSet;

use arrow::record_batch::RecordBatch;
use brightfield_spec::date_format::iso_date_micros;
use brightfield_spec::layout::{
    AxisFormat, FrameAnchor, FrameEdge, LabelAnchor, LabelArrow, LineAnchor, TextAnchorWord,
    DEFAULT_TICK_COUNT, MAX_TICK_COUNT,
};
use kurbo::{Line, Stroke};
use vello::Scene;

use crate::axis::{
    compute_ticks_formatted, format_default_time_tick, format_number, plan_x_axis_labels,
    plan_y_axis_labels_at, stroke_axis_and_ticks, Tick, XTickLayout, DESCENT, TICK_LENGTH,
    TITLE_GAP,
};
use crate::channel::{
    AxisMarkKind, AxisMarkOptions, Channel, ChannelMap, TickValue, RULE_VALUE_COL,
};
use crate::facet::FacetGrid;
use crate::grid::{render_x_grid_span, render_y_grid_span};
use crate::ink::ChartInk;
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet};
use crate::text::{
    draw_text_styled, layout_lines, measure_width_styled, FontSpec, StyledText, TextAnchor,
    LABEL_SIZE, TITLE_SIZE,
};

use super::text::{font_spec, line_offsets};
use super::{
    column_as_f64, column_as_labels, mark_side_insets, scale_alpha, HighlightState, MarkRenderer,
};

/// Default tick padding between tick marks and tick labels (in pixels).
const DEFAULT_TICK_PADDING: f64 = 3.0;

/// Default stroke width for explicit gridlines (matches `grid.rs`).
const GRID_STROKE_WIDTH: f64 = 0.5;

/// Default stroke width for explicit axis lines and tick marks (matches `axis.rs`).
const AXIS_STROKE_WIDTH: f64 = 1.0;

/// Default halo stroke width when `textStroke` is set without `textStrokeWidth`.
const DEFAULT_TEXT_STROKE_WIDTH: f64 = 4.0;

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
        // Facet axis and grid marks (`axisFx`, `axisFy`, `gridFx`, `gridFy`)
        // belong to a faceted grid and are rendered by `scene::facet::draw_grid`
        // via `render_facet_axis_mark` / `render_facet_grid_mark`. On an
        // unsplit plot (including projected maps that do not split), they have
        // no facet scale and must draw nothing.
        if self.kind.is_facet() {
            return;
        }
        if self.kind.is_axis() {
            render_axis_mark_on_panel(scene, batch, channel_map, scales, self.kind, true, None);
        } else {
            let default_opts = AxisMarkOptions::default();
            let opts = channel_map
                .axis_mark()
                .map_or(&default_opts, |config| &config.options);
            let Some(frame) = plot_frame(scales) else {
                return;
            };
            render_grid_geometry(scene, self.kind, frame, scales, channel_map, batch, opts);
        }
    }
}

/// Draw an explicit `axisX` or `axisY` mark against a single panel's `scales`,
/// optionally suppressing the axis title so faceted plots can draw one
/// grid-wide title across the facet grid. When `opts.label` is unspecified
/// (`None`), falls back to `fallback_title`.
pub(crate) fn render_axis_mark_on_panel(
    scene: &mut Scene,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
    kind: AxisMarkKind,
    draw_title: bool,
    fallback_title: Option<&str>,
) {
    let default_opts = AxisMarkOptions::default();
    let opts = channel_map
        .axis_mark()
        .map_or(&default_opts, |config| &config.options);
    let pos_channel = if kind.is_horizontal() {
        Channel::X
    } else {
        Channel::Y
    };
    let Some(scale) = scales.get(pos_channel) else {
        return;
    };
    let Some(frame) = plot_frame(scales) else {
        return;
    };
    let axis_len = (scale.range_end() - scale.range_start()).abs();
    let ticks = resolve_ticks(scale, axis_len, opts, batch, channel_map, pos_channel);
    let default_tick_size = if kind.is_facet() { 0.0 } else { TICK_LENGTH };
    let anchor = resolve_axis_anchor(kind, channel_map);
    let ctx = AxisDrawCtx {
        kind,
        frame,
        tile_width: effective_tile_width(scales.tile_width(), frame.1),
        anchor,
        scale: Some(scale),
        ticks: &ticks,
        default_tick_size,
        opts,
        channel_map,
        batch,
        ink: scales.ink(),
        draw_ticks_and_labels: true,
        draw_title,
        fallback_title,
    };
    render_axis_geometry(scene, &ctx);
}

/// Draw the axis title (`label:`, or `fallback_title` when `label:` is
/// unspecified) of an explicit `axisX` or `axisY` mark once across the full
/// [`FacetGrid`] outer span, without ticks or tick labels.
pub(crate) fn render_axis_mark_title_only(
    scene: &mut Scene,
    grid: &FacetGrid,
    channel_map: &ChannelMap,
    batch: &RecordBatch,
    kind: AxisMarkKind,
    scales: &ScaleSet,
    fallback_title: Option<&str>,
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
    let pos_channel = if kind.is_horizontal() {
        Channel::X
    } else {
        Channel::Y
    };
    let scale = scales.get(pos_channel);
    let ticks = scale
        .map(|s| {
            let axis_len = (s.range_end() - s.range_start()).abs();
            resolve_ticks(
                s,
                axis_len,
                &config.options,
                batch,
                channel_map,
                pos_channel,
            )
        })
        .unwrap_or_default();
    let anchor = resolve_axis_anchor(kind, channel_map);
    let ctx = AxisDrawCtx {
        kind,
        frame,
        tile_width: effective_tile_width(scales.tile_width(), frame.1),
        anchor,
        scale,
        ticks: &ticks,
        default_tick_size: TICK_LENGTH,
        opts: &config.options,
        channel_map,
        batch,
        ink: scales.ink(),
        draw_ticks_and_labels: false,
        draw_title: true,
        fallback_title,
    };
    render_axis_geometry(scene, &ctx);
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
    let default_opts = AxisMarkOptions::default();
    let opts = channel_map
        .axis_mark()
        .map_or(&default_opts, |config| &config.options);
    let (columns, rows) = grid.drawn();
    if columns == 0 || rows == 0 {
        return;
    }
    let first = grid.panel_rect(0, 0);
    let last = grid.panel_rect(columns - 1, rows - 1);
    let frame = (first.x0, last.x1, first.y0, last.y1);
    let (raw_names, positions, axis_len): (Vec<&str>, Vec<f64>, f64) =
        if kind == AxisMarkKind::AxisFx {
            let names = grid.column_names();
            let pos: Vec<f64> = (0..names.len())
                .map(|col| grid.panel_rect(col, 0).center().x)
                .collect();
            (names, pos, (last.x1 - first.x0).abs())
        } else {
            let names = grid.row_names();
            let pos: Vec<f64> = (0..names.len())
                .map(|row| grid.panel_rect(0, row).center().y)
                .collect();
            (names, pos, (last.y1 - first.y0).abs())
        };
    let ticks = filter_and_format_facet_ticks(&raw_names, &positions, axis_len, batch, opts);
    if ticks.is_empty() && opts.label.is_none() {
        return;
    }
    let anchor = resolve_axis_anchor(kind, channel_map);
    let ctx = AxisDrawCtx {
        kind,
        frame,
        tile_width: effective_tile_width(Some(grid.outer().width), frame.1),
        anchor,
        scale: None,
        ticks: &ticks,
        default_tick_size: 0.0,
        opts,
        channel_map,
        batch,
        ink,
        draw_ticks_and_labels: !ticks.is_empty(),
        draw_title: true,
        fallback_title: None,
    };
    render_axis_geometry(scene, &ctx);
}

/// Draw an explicit `gridFx` or `gridFy` mark across a [`FacetGrid`], honouring
/// `ticks`, `tickSpacing`, `inset*`, `x1`/`x2`/`y1`/`y2`, and `anchor`.
pub(crate) fn render_facet_grid_mark(
    scene: &mut Scene,
    grid: &FacetGrid,
    channel_map: &ChannelMap,
    batch: &RecordBatch,
    scales: &ScaleSet,
    kind: AxisMarkKind,
    ink: ChartInk,
) {
    let default_opts = AxisMarkOptions::default();
    let opts = channel_map
        .axis_mark()
        .map_or(&default_opts, |config| &config.options);
    let (columns, rows) = grid.drawn();
    if columns == 0 || rows == 0 {
        return;
    }
    let first = grid.panel_rect(0, 0);
    let last = grid.panel_rect(columns - 1, rows - 1);
    let (il, it, ir, ib) = mark_side_insets(channel_map);
    let stroke_colour = channel_map
        .colour_in(Channel::Stroke, ink)
        .or_else(|| opts.color_in(ink))
        .unwrap_or(ink.grid);
    let paint = Paint::of(channel_map, batch, Stroke::new(GRID_STROKE_WIDTH));
    let style = channel_map.style();

    if kind == AxisMarkKind::GridFx {
        let names = grid.column_names();
        let positions: Vec<f64> = (0..columns)
            .map(|col| grid.panel_rect(col, 0).center().x)
            .collect();
        let ticks = filter_and_format_facet_ticks(
            &names,
            &positions,
            (last.x1 - first.x0).abs(),
            batch,
            opts,
        );
        if ticks.is_empty() {
            return;
        }
        let y_scale = scales.get(Channel::Y);
        if rows > 1
            && has_opposite_grid_bound(
                batch,
                channel_map,
                y_scale,
                (Channel::Y1, Channel::Y2, Channel::Y),
                (FrameEdge::Top, FrameEdge::Bottom),
                style.anchor,
            )
        {
            let Some((y0, y1)) = clamped_grid_span(
                (first.y0 + it, first.y1 - ib),
                y_scale,
                (Channel::Y1, Channel::Y2, Channel::Y),
                (FrameEdge::Top, FrameEdge::Bottom),
                batch,
                channel_map,
                style.anchor,
            ) else {
                return;
            };
            for row in 0..rows {
                let dy = grid.offset(0, row).y;
                render_x_grid_span(scene, &ticks, (y0 + dy, y1 + dy), |s, line| {
                    paint.stroke(s, 0, line, stroke_colour);
                });
            }
        } else {
            let Some((y0, y1)) = clamped_grid_span(
                (first.y0 + it, last.y1 - ib),
                y_scale,
                (Channel::Y1, Channel::Y2, Channel::Y),
                (FrameEdge::Top, FrameEdge::Bottom),
                batch,
                channel_map,
                style.anchor,
            ) else {
                return;
            };
            render_x_grid_span(scene, &ticks, (y0, y1), |s, line| {
                paint.stroke(s, 0, line, stroke_colour);
            });
        }
    } else {
        let names = grid.row_names();
        let positions: Vec<f64> = (0..rows)
            .map(|row| grid.panel_rect(0, row).center().y)
            .collect();
        let ticks = filter_and_format_facet_ticks(
            &names,
            &positions,
            (last.y1 - first.y0).abs(),
            batch,
            opts,
        );
        if ticks.is_empty() {
            return;
        }
        let x_scale = scales.get(Channel::X);
        if columns > 1
            && has_opposite_grid_bound(
                batch,
                channel_map,
                x_scale,
                (Channel::X1, Channel::X2, Channel::X),
                (FrameEdge::Left, FrameEdge::Right),
                style.anchor,
            )
        {
            let Some((x0, x1)) = clamped_grid_span(
                (first.x0 + il, first.x1 - ir),
                x_scale,
                (Channel::X1, Channel::X2, Channel::X),
                (FrameEdge::Left, FrameEdge::Right),
                batch,
                channel_map,
                style.anchor,
            ) else {
                return;
            };
            for col in 0..columns {
                let dx = grid.offset(col, 0).x;
                render_y_grid_span(scene, &ticks, (x0 + dx, x1 + dx), |s, line| {
                    paint.stroke(s, 0, line, stroke_colour);
                });
            }
        } else {
            let Some((x0, x1)) = clamped_grid_span(
                (first.x0 + il, last.x1 - ir),
                x_scale,
                (Channel::X1, Channel::X2, Channel::X),
                (FrameEdge::Left, FrameEdge::Right),
                batch,
                channel_map,
                style.anchor,
            ) else {
                return;
            };
            render_y_grid_span(scene, &ticks, (x0, x1), |s, line| {
                paint.stroke(s, 0, line, stroke_colour);
            });
        }
    }
}

/// Filter and format facet panel ticks according to `ticks`, inline `data:`,
/// `tickSpacing`, and `tickFormat`, matching the band formatter used by
/// `compute_band_ticks`.
fn filter_and_format_facet_ticks(
    raw_names: &[&str],
    positions: &[f64],
    axis_len_px: f64,
    batch: &RecordBatch,
    opts: &AxisMarkOptions,
) -> Vec<Tick> {
    let format_label = |raw: &str| match &opts.tick_format {
        Some(AxisFormat::Number(fmt)) => raw
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map_or_else(|| raw.to_string(), |v| fmt.format(v)),
        Some(AxisFormat::Date(fmt)) => {
            iso_date_micros(raw).map_or_else(|| raw.to_string(), |us| fmt.format(us))
        }
        None => raw.to_string(),
    };
    let all: Vec<(&str, Tick)> = raw_names
        .iter()
        .zip(positions)
        .enumerate()
        .map(|(i, (&raw, &position))| {
            (
                raw,
                Tick {
                    value: i as f64,
                    label: format_label(raw),
                    position,
                },
            )
        })
        .collect();
    let data_values: Option<Vec<TickValue>> = if opts.ticks_values.is_some() {
        None
    } else {
        batch.column_by_name(RULE_VALUE_COL).and_then(|col| {
            if matches!(
                col.data_type(),
                arrow::datatypes::DataType::Float64 | arrow::datatypes::DataType::Float32
            ) {
                column_as_f64(batch, RULE_VALUE_COL).map(|vals| {
                    vals.into_iter()
                        .flatten()
                        .filter(|v| v.is_finite())
                        .map(TickValue::Number)
                        .collect()
                })
            } else {
                column_as_labels(batch, RULE_VALUE_COL)
                    .map(|vals| vals.into_iter().flatten().map(TickValue::Text).collect())
            }
        })
    };
    if let Some(values) = opts.ticks_values.as_deref().or(data_values.as_deref()) {
        return all
            .into_iter()
            .filter_map(|(raw, tick)| {
                let raw_num = raw.parse::<f64>().ok().filter(|v| v.is_finite());
                let matched = values.iter().any(|wanted| match wanted {
                    TickValue::Text(s) => s == raw || s == &tick.label,
                    TickValue::Number(n) => {
                        raw_num.is_some_and(|v| (v - n).abs() <= f64::EPSILON * n.abs().max(1.0))
                            || n.to_string() == raw
                    }
                });
                matched.then_some(tick)
            })
            .collect();
    }
    let target = capped_tick_target(axis_len_px, opts);
    if target == Some(0) {
        return Vec::new();
    }
    let mut ticks: Vec<Tick> = all.into_iter().map(|(_, tick)| tick).collect();
    if let Some(limit) = target {
        if ticks.len() > limit {
            let step = ticks.len().div_ceil(limit);
            ticks = ticks.into_iter().step_by(step).collect();
        }
    }
    ticks
}

/// Cap a tick target count at `MAX_TICK_COUNT` (preserving `0` to hide ticks).
fn capped_tick_target(axis_len_px: f64, opts: &AxisMarkOptions) -> Option<usize> {
    if let Some(count) = opts.ticks_count {
        Some(count.min(MAX_TICK_COUNT))
    } else if let Some(spacing) = opts.tick_spacing {
        let raw = axis_len_px / spacing;
        Some(if raw.is_finite() {
            raw.round().clamp(1.0, MAX_TICK_COUNT as f64) as usize
        } else {
            MAX_TICK_COUNT
        })
    } else {
        None
    }
}

/// Bundled drawing inputs for one explicit axis mark.
struct AxisDrawCtx<'a> {
    kind: AxisMarkKind,
    frame: (f64, f64, f64, f64),
    tile_width: f64,
    anchor: FrameEdge,
    scale: Option<&'a Scale>,
    ticks: &'a [Tick],
    default_tick_size: f64,
    opts: &'a AxisMarkOptions,
    channel_map: &'a ChannelMap,
    batch: &'a RecordBatch,
    ink: ChartInk,
    draw_ticks_and_labels: bool,
    draw_title: bool,
    fallback_title: Option<&'a str>,
}

/// Resolve the tile width in the same coordinate space as `tick.position` so
/// `plan_x_axis_labels` clamps against the tile's true right edge rather than
/// against plot width plus a constant margin guess.
fn effective_tile_width(tile_width: Option<f64>, fx1: f64) -> f64 {
    tile_width
        .filter(|w| w.is_finite() && *w >= fx1)
        .unwrap_or(fx1 + 40.0)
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

/// Resolve the frame edge an explicit axis mark attaches to from `anchor:`,
/// `frameAnchor:`, or the kind's default side.
pub(crate) fn resolve_axis_anchor(kind: AxisMarkKind, channel_map: &ChannelMap) -> FrameEdge {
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

fn format_numeric_tick(scale: &Scale, value: f64, opts: &AxisMarkOptions) -> String {
    match &opts.tick_format {
        Some(AxisFormat::Number(fmt)) => fmt.format(value),
        Some(AxisFormat::Date(fmt)) => fmt.format(value as i64),
        None => match scale {
            Scale::Time {
                domain_min_us,
                domain_max_us,
                ..
            } => format_default_time_tick(
                value as i64,
                *domain_min_us,
                *domain_max_us,
                DEFAULT_TICK_COUNT,
            ),
            _ => format_number(value),
        },
    }
}

fn tick_for_number(scale: &Scale, value: f64, opts: &AxisMarkOptions) -> Option<Tick> {
    if !value.is_finite() {
        return None;
    }
    if matches!(scale, Scale::Band { .. }) {
        let cat = value.to_string();
        let position = scale.map_category(&cat)?;
        let label = match &opts.tick_format {
            Some(AxisFormat::Number(fmt)) => fmt.format(value),
            _ => cat,
        };
        return Some(Tick {
            value,
            label,
            position,
        });
    }
    let position = scale.map_f64(value);
    position.is_finite().then(|| Tick {
        value,
        label: format_numeric_tick(scale, value, opts),
        position,
    })
}

fn ticks_from_column(
    batch: &RecordBatch,
    column: &str,
    scale: &Scale,
    opts: &AxisMarkOptions,
) -> Vec<Tick> {
    if matches!(scale, Scale::Band { .. }) {
        if let Some(labels) = column_as_labels(batch, column) {
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            for raw in labels.into_iter().flatten() {
                if !seen.insert(raw.clone()) {
                    continue;
                }
                if let Some(position) = scale.map_category(&raw) {
                    let label = match &opts.tick_format {
                        Some(AxisFormat::Number(fmt)) => raw
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite())
                            .map_or_else(|| raw.clone(), |v| fmt.format(v)),
                        Some(AxisFormat::Date(fmt)) => {
                            iso_date_micros(&raw).map_or_else(|| raw.clone(), |us| fmt.format(us))
                        }
                        None => raw.clone(),
                    };
                    out.push(Tick {
                        value: out.len() as f64,
                        label,
                        position,
                    });
                    if out.len() >= MAX_TICK_COUNT {
                        break;
                    }
                }
            }
            return out;
        }
    }
    if let Some(vals) = column_as_f64(batch, column) {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for v in vals.into_iter().flatten() {
            if !v.is_finite() {
                continue;
            }
            let bits = (if v == 0.0 { 0.0 } else { v }).to_bits();
            if !seen.insert(bits) {
                continue;
            }
            if let Some(tick) = tick_for_number(scale, v, opts) {
                out.push(tick);
                if out.len() >= MAX_TICK_COUNT {
                    break;
                }
            }
        }
        return out;
    }
    Vec::new()
}

fn resolve_ticks(
    scale: &Scale,
    axis_len_px: f64,
    opts: &AxisMarkOptions,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    pos_channel: Channel,
) -> Vec<Tick> {
    if let Some(values) = &opts.ticks_values {
        let mut out = Vec::with_capacity(values.len().min(MAX_TICK_COUNT));
        for value in values {
            match value {
                TickValue::Number(v) => {
                    if let Some(tick) = tick_for_number(scale, *v, opts) {
                        out.push(tick);
                    }
                }
                TickValue::Text(s) => {
                    if matches!(scale, Scale::Time { .. }) {
                        if let Some(micros) = iso_date_micros(s).or_else(|| {
                            arrow::compute::kernels::cast_utils::string_to_timestamp_nanos(s)
                                .ok()
                                .map(|ns| ns.div_euclid(1_000))
                        }) {
                            if let Some(tick) = tick_for_number(scale, micros as f64, opts) {
                                out.push(tick);
                            }
                        }
                    } else if let Some(position) = scale.map_category(s) {
                        out.push(Tick {
                            value: out.len() as f64,
                            label: s.clone(),
                            position,
                        });
                    }
                }
            }
            if out.len() >= MAX_TICK_COUNT {
                break;
            }
        }
        return out;
    }
    // Inline scalar `data: [10, 50, 90]` explicitly names tick positions.
    if channel_map.get(pos_channel) == Some(RULE_VALUE_COL) {
        return ticks_from_column(batch, RULE_VALUE_COL, scale, opts);
    }
    if let Some(target) = capped_tick_target(axis_len_px, opts) {
        if target == 0 {
            return Vec::new();
        }
        return compute_ticks_formatted(scale, target, opts.tick_format.as_ref());
    }
    if let Some(col) = channel_map.get(pos_channel) {
        let from_data = ticks_from_column(batch, col, scale, opts);
        if !from_data.is_empty() {
            return from_data;
        }
    }
    compute_ticks_formatted(scale, DEFAULT_TICK_COUNT, opts.tick_format.as_ref())
}

fn clamped_grid_span(
    (raw_lo, raw_hi): (f64, f64),
    opp_scale: Option<&Scale>,
    (lo_ch, hi_ch, single_ch): (Channel, Channel, Channel),
    (lo_edge, hi_edge): (FrameEdge, FrameEdge),
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    anchor: Option<FrameEdge>,
) -> Option<(f64, f64)> {
    if !raw_lo.is_finite() || !raw_hi.is_finite() || raw_hi < raw_lo {
        return None;
    }
    let (mut lo, mut hi) = (raw_lo, raw_hi);
    if let Some(scale) = opp_scale {
        let b_lo = grid_bound(batch, channel_map, lo_ch, scale);
        let b_hi = grid_bound(batch, channel_map, hi_ch, scale);
        if b_lo.is_some() || b_hi.is_some() {
            let a = b_lo.unwrap_or_else(|| scale.range_start().clamp(lo, hi));
            let b = b_hi.unwrap_or_else(|| scale.range_end().clamp(lo, hi));
            let (min_end, max_end) = (a.min(b), a.max(b));
            lo = min_end.max(raw_lo);
            hi = max_end.min(raw_hi);
        } else if let Some(b) = grid_bound(batch, channel_map, single_ch, scale) {
            if anchor == Some(lo_edge) {
                hi = b.min(hi).max(lo);
            } else if anchor == Some(hi_edge) {
                lo = b.max(lo).min(hi);
            }
        }
    }
    (lo.is_finite() && hi.is_finite() && hi >= lo).then_some((lo, hi))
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
    let ticks = resolve_ticks(scale, axis_len, opts, batch, channel_map, pos_channel);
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
        let Some((y0, y1)) = clamped_grid_span(
            (fy0 + it, fy1 - ib),
            scales.get(Channel::Y),
            (Channel::Y1, Channel::Y2, Channel::Y),
            (FrameEdge::Top, FrameEdge::Bottom),
            batch,
            channel_map,
            style.anchor,
        ) else {
            return;
        };
        render_x_grid_span(scene, &ticks, (y0, y1), |s, line| {
            paint.stroke(s, 0, line, stroke_colour);
        });
    } else {
        let Some((x0, x1)) = clamped_grid_span(
            (fx0 + il, fx1 - ir),
            scales.get(Channel::X),
            (Channel::X1, Channel::X2, Channel::X),
            (FrameEdge::Left, FrameEdge::Right),
            batch,
            channel_map,
            style.anchor,
        ) else {
            return;
        };
        render_y_grid_span(scene, &ticks, (x0, x1), |s, line| {
            paint.stroke(s, 0, line, stroke_colour);
        });
    }
}

fn has_opposite_grid_bound(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scale: Option<&Scale>,
    (lo_ch, hi_ch, single_ch): (Channel, Channel, Channel),
    (lo_edge, hi_edge): (FrameEdge, FrameEdge),
    anchor: Option<FrameEdge>,
) -> bool {
    let Some(scale) = scale else {
        return false;
    };
    grid_bound(batch, channel_map, lo_ch, scale).is_some()
        || grid_bound(batch, channel_map, hi_ch, scale).is_some()
        || (matches!(anchor, Some(e) if e == lo_edge || e == hi_edge)
            && grid_bound(batch, channel_map, single_ch, scale).is_some())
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
            let start_gt_end = scale.range_start() > scale.range_end();
            if ctx.kind.is_horizontal() {
                Some(if start_gt_end { " ←" } else { " →" })
            } else {
                // Screen Y grows downward, so `range_start > range_end` is
                // normal (increasing upward) and `<` is reversed (downward).
                Some(if start_gt_end { " ↑" } else { " ↓" })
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
        if ctx.draw_ticks_and_labels {
            if tick_size != 0.0 {
                let tick_lines = ctx.ticks.iter().map(|tick| {
                    Line::new((tick.position, y), (tick.position, y + sign * tick_size))
                });
                stroke_axis_and_ticks(
                    scene,
                    Line::new((fx0, y), (fx1, y)),
                    tick_lines,
                    |s, line| paint.stroke(s, 0, line, axis_stroke),
                    |s, line| paint.stroke(s, 0, line, tick_stroke),
                );
            }

            let text_anchor = match style.text_anchor {
                Some(TextAnchorWord::Start) => TextAnchor::Start,
                Some(TextAnchorWord::Middle) => TextAnchor::Middle,
                Some(TextAnchorWord::End) => TextAnchor::End,
                None => TextAnchor::Middle,
            };
            let line_anchor = style
                .line_anchor
                .unwrap_or(if ctx.anchor == FrameEdge::Top {
                    LineAnchor::Bottom
                } else {
                    LineAnchor::Top
                });
            let label_y = y + sign * (tick_size.max(0.0) + tick_padding) + dy;
            let use_planner = ctx.opts.ticks_values.is_none()
                && !ctx.kind.is_facet()
                && rotate_deg == 0.0
                && style.line_width.is_none()
                && style.text_anchor.is_none()
                && style.line_anchor.is_none()
                && font == FontSpec::default()
                && (size - LABEL_SIZE).abs() < f32::EPSILON
                && dx == 0.0;
            let draw_label = |scene: &mut Scene, tick: &Tick, x: f64, rot: f64, anchor| {
                if tick.label.is_empty() {
                    return;
                }
                let lines = layout_lines(
                    &tick.label,
                    size,
                    font,
                    style.line_width,
                    style.text_overflow,
                );
                let offsets = line_offsets(
                    lines.len(),
                    size_f64,
                    line_height_px,
                    Some(line_anchor),
                    None,
                    false,
                );
                draw_text_styled(
                    scene,
                    &StyledText {
                        lines: &lines,
                        line_offsets: &offsets,
                        x,
                        y: label_y,
                        size,
                        anchor,
                        font,
                        rotate_deg: rot,
                        fill: Some(label_fill),
                        stroke: text_stroke,
                        stroke_first,
                        blend: paint.blend(),
                    },
                );
            };
            if use_planner {
                match plan_x_axis_labels(ctx.ticks, size, ctx.tile_width, 0.0) {
                    XTickLayout::Horizontal(placed) => {
                        for (tick, centre) in placed {
                            draw_label(scene, tick, centre, 0.0, text_anchor);
                        }
                    }
                    XTickLayout::Rotated(placed) => {
                        for (tick, pivot) in placed {
                            draw_label(scene, tick, pivot, -90.0, TextAnchor::End);
                        }
                    }
                    XTickLayout::Solo { tick, centre } => {
                        draw_label(scene, tick, centre, 0.0, text_anchor);
                    }
                    XTickLayout::Empty => {}
                }
            } else {
                for tick in ctx.ticks {
                    draw_label(scene, tick, tick.position + dx, rotate_deg, text_anchor);
                }
            }
        }

        if ctx.draw_title {
            let resolved_label = match &ctx.opts.label {
                Some(Some(raw)) => Some(raw.as_str()),
                Some(None) => None,
                None => ctx.fallback_title,
            };
            if let Some(raw_label) = resolved_label {
                if !raw_label.is_empty() {
                    let text = match arrow_suffix(ctx) {
                        Some(arrow) => format!("{raw_label}{arrow}"),
                        None => raw_label.to_string(),
                    };
                    let default_offset = tick_size.max(0.0)
                        + tick_padding
                        + size_f64
                        + TITLE_GAP
                        + f64::from(TITLE_SIZE);
                    let offset = ctx.opts.label_offset.unwrap_or(default_offset);
                    let title_y = y + sign * offset + dy;
                    let (title_x, anchor) =
                        match ctx.opts.label_anchor.unwrap_or(LabelAnchor::Center) {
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
        if ctx.draw_ticks_and_labels {
            if tick_size != 0.0 {
                let tick_lines = ctx.ticks.iter().map(|tick| {
                    Line::new((x, tick.position), (x + sign * tick_size, tick.position))
                });
                stroke_axis_and_ticks(
                    scene,
                    Line::new((x, fy0), (x, fy1)),
                    tick_lines,
                    |s, line| paint.stroke(s, 0, line, axis_stroke),
                    |s, line| paint.stroke(s, 0, line, tick_stroke),
                );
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
            let use_planner = ctx.opts.ticks_values.is_none()
                && !ctx.kind.is_facet()
                && rotate_deg == 0.0
                && style.line_width.is_none()
                && style.line_anchor.is_none()
                && font == FontSpec::default();
            if use_planner {
                for drawn in plan_y_axis_labels_at(ctx.ticks, label_x, 2.0, size, false) {
                    let lines = [drawn.label];
                    let offsets = [0.0];
                    draw_text_styled(
                        scene,
                        &StyledText {
                            lines: &lines,
                            line_offsets: &offsets,
                            x: label_x,
                            y: drawn.baseline + dy,
                            size: drawn.size,
                            anchor: text_anchor,
                            font,
                            rotate_deg: 0.0,
                            fill: Some(label_fill),
                            stroke: text_stroke,
                            stroke_first,
                            blend: paint.blend(),
                        },
                    );
                }
            } else {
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
                    let offsets = line_offsets(
                        lines.len(),
                        size_f64,
                        line_height_px,
                        Some(line_anchor),
                        None,
                        false,
                    );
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
            }
        }

        if ctx.draw_title {
            let resolved_label = match &ctx.opts.label {
                Some(Some(raw)) => Some(raw.as_str()),
                Some(None) => None,
                None => ctx.fallback_title,
            };
            if let Some(raw_label) = resolved_label {
                if !raw_label.is_empty() {
                    let text = match arrow_suffix(ctx) {
                        Some(arrow) => format!("{raw_label}{arrow}"),
                        None => raw_label.to_string(),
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
}

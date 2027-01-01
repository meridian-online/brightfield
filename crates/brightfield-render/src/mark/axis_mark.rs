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

mod geometry;
mod placed;
mod ticks;

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{
    AxisSettings, AxisTitle, FrameAnchor, FrameEdge, DEFAULT_TICK_SIZE,
};
use kurbo::{Line, Rect, Stroke};
use peniko::Color;
use vello::Scene;

use crate::axis::Tick;
use crate::channel::{AxisMarkKind, AxisMarkOptions, Channel, ChannelMap};
use crate::facet::FacetGrid;
use crate::grid::{render_x_grid_span, render_y_grid_span};
use crate::ink::ChartInk;
use crate::marker::Markers;
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet};

use super::rule::draw_line_markers;
use super::{
    column_as_f64, filter_rows_for_mark, mark_side_insets, HighlightState, MarkFilterRows,
    MarkRenderer,
};
use ticks::{filter_and_format_facet_ticks, resolve_ticks};

pub(crate) use geometry::{render_axis_geometry, AxisDrawing, AxisLook, AxisOwner, LabelBoxes};
pub(crate) use placed::{titled_with_arrow, AxisPlace};
pub(crate) use ticks::{format_band_tick_label, plot_axis_ticks};
pub use ticks::{interval_cuts_axis, interval_cuts_names};

/// Default stroke width for explicit gridlines (matches `grid.rs`).
const GRID_STROKE_WIDTH: f64 = 0.5;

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
            let title = MarkTitle::Whole { fallback: None };
            render_axis_mark_on_panel(scene, batch, channel_map, scales, self.kind, title);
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

/// What an `axisX` or `axisY` mark does with its title.
#[derive(Clone, Copy)]
pub(crate) enum MarkTitle<'a> {
    /// Drawn with the axis: its own `label:`, or `fallback` where it writes none.
    Whole { fallback: Option<&'a str> },
    /// Left to [`render_axis_mark_title_only`], which draws one for a whole grid.
    Apart,
}

/// The title a mark draws: its own `label:`, none for a `null`, or `fallback`.
fn mark_title<'a>(options: &'a AxisMarkOptions, fallback: Option<&'a str>) -> Option<&'a str> {
    match &options.axis.label {
        AxisTitle::Override(text) => Some(text.as_str()),
        AxisTitle::Suppress => None,
        AxisTitle::Derive => fallback,
    }
}

/// `frame` with the edge the axis stands on moved in by the mark's inset there.
fn inset_frame(frame: Rect, edge: FrameEdge, channel_map: &ChannelMap) -> Rect {
    let (left, top, right, bottom) = mark_side_insets(channel_map);
    match edge {
        FrameEdge::Top => Rect {
            y0: frame.y0 + top,
            ..frame
        },
        FrameEdge::Right => Rect {
            x1: frame.x1 - right,
            ..frame
        },
        FrameEdge::Bottom => Rect {
            y1: frame.y1 - bottom,
            ..frame
        },
        FrameEdge::Left => Rect {
            x0: frame.x0 + left,
            ..frame
        },
    }
}

/// The whole tile, which a mark's title stands inside.
fn outer_of(scales: &ScaleSet, frame: Rect) -> Rect {
    let (width, height) = scales.tile().unwrap_or((frame.x1, frame.y1));
    Rect::new(0.0, 0.0, width.max(frame.x1), height.max(frame.y1))
}

/// An `axisX` or `axisY` mark along one frame.
struct PositionalMark<'a> {
    batch: &'a RecordBatch,
    channel_map: &'a ChannelMap,
    scales: &'a ScaleSet,
    kind: AxisMarkKind,
    frame: Rect,
    draws_ticks: bool,
    title: MarkTitle<'a>,
}

impl PositionalMark<'_> {
    fn render(&self, scene: &mut Scene) {
        let channel = if self.kind.is_horizontal() {
            Channel::X
        } else {
            Channel::Y
        };
        let Some(scale) = self.scales.get(channel) else {
            return;
        };
        let unset = AxisMarkOptions::default();
        let options = self
            .channel_map
            .axis_mark()
            .map_or(&unset, |config| &config.options);
        let length = (scale.range_end() - scale.range_start()).abs();
        let ticks = resolve_ticks(
            scale,
            length,
            &options.axis,
            self.batch,
            self.channel_map,
            channel,
        );
        let edge = resolve_axis_anchor(self.kind, self.channel_map);
        render_axis_geometry(
            scene,
            &AxisDrawing {
                place: AxisPlace {
                    edge,
                    frame: inset_frame(self.frame, edge, self.channel_map),
                    outer: outer_of(self.scales, self.frame),
                    settings: &options.axis,
                    default_tick_size: DEFAULT_TICK_SIZE,
                },
                look: AxisLook {
                    options,
                    channel_map: self.channel_map,
                    batch: self.batch,
                    ink: self.scales.ink(),
                },
                owner: AxisOwner::Mark,
                scale: Some(scale),
                ticks: &ticks,
                draws_ticks: self.draws_ticks,
                title: match self.title {
                    MarkTitle::Whole { fallback } => mark_title(options, fallback),
                    MarkTitle::Apart => None,
                },
                titled: false,
                title_reserves: (0.0, 0.0),
                tile_width: effective_tile_width(self.scales.tile_width(), self.frame.x1),
                label_boxes: None,
            },
        );
    }
}

/// The rows of an axis mark that its `filter:` and `select:` keep, with the texts
/// of its ticks beside them. `None` when it has no rows left.
fn kept_rows(batch: &RecordBatch, channel_map: &ChannelMap) -> Option<(RecordBatch, ChannelMap)> {
    match filter_rows_for_mark(batch, channel_map) {
        MarkFilterRows::Unfiltered => Some((batch.clone(), channel_map.clone())),
        MarkFilterRows::Filtered { batch, rows } if !rows.is_empty() => {
            let remapped = channel_map.with_rows(&rows);
            Some((batch, remapped.unwrap_or_else(|| channel_map.clone())))
        }
        MarkFilterRows::Filtered { .. } | MarkFilterRows::MissingColumn(_) => None,
    }
}

/// Draw an explicit `axisX` or `axisY` mark against a single panel's `scales`.
pub(crate) fn render_axis_mark_on_panel(
    scene: &mut Scene,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
    kind: AxisMarkKind,
    title: MarkTitle<'_>,
) {
    let Some((x0, x1, y0, y1)) = plot_frame(scales) else {
        return;
    };
    let kept = kept_rows(batch, channel_map);
    let (batch, channel_map) = kept
        .as_ref()
        .map_or((batch, channel_map), |(batch, map)| (batch, map));
    PositionalMark {
        batch,
        channel_map,
        scales,
        kind,
        frame: Rect::new(x0, y0, x1, y1),
        draws_ticks: kept.is_some(),
        title,
    }
    .render(scene);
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
    let (columns, rows) = grid.drawn();
    if columns == 0 || rows == 0 {
        return;
    }
    let frame = grid
        .panel_rect(0, 0)
        .union(grid.panel_rect(columns - 1, rows - 1));
    let title = MarkTitle::Whole {
        fallback: fallback_title,
    };
    PositionalMark {
        batch,
        channel_map,
        scales,
        kind,
        frame,
        draws_ticks: false,
        title,
    }
    .render(scene);
}

/// The names of `grid`'s panels as the ticks of the axis or grid mark `kind`:
/// each at the middle of its column or row, the ones `axis`, `batch` and `mark`
/// ask for, in the format `axis` writes. A tick's `value` is its column or row.
/// `mark` is `None` for the names a plot draws itself.
pub(crate) fn facet_ticks(
    grid: &FacetGrid,
    kind: AxisMarkKind,
    batch: &RecordBatch,
    axis: &AxisSettings,
    mark: Option<&ChannelMap>,
) -> Vec<Tick> {
    let kept = mark.map(|map| kept_rows(batch, map));
    let (batch, mark) = match &kept {
        Some(Some((batch, map))) => (batch, Some(map)),
        Some(None) => return Vec::new(),
        None => (batch, None),
    };
    let across = matches!(kind, AxisMarkKind::AxisFx | AxisMarkKind::GridFx);
    let facets = mark.map(ChannelMap::facets);
    let column = facets.and_then(|f| if across { &f.fx } else { &f.fy }.as_deref());
    let (columns, rows) = grid.drawn();
    let (first, last) = (
        grid.panel_rect(0, 0),
        grid.panel_rect(columns - 1, rows - 1),
    );
    let (names, positions, length): (Vec<&str>, Vec<f64>, f64) = if across {
        let middles = (0..columns).map(|col| grid.panel_rect(col, 0).center().x);
        (grid.column_names(), middles.collect(), last.x1 - first.x0)
    } else {
        let middles = (0..rows).map(|row| grid.panel_rect(0, row).center().y);
        (grid.row_names(), middles.collect(), last.y1 - first.y0)
    };
    filter_and_format_facet_ticks(&names, &positions, length.abs(), batch, axis, mark, column)
}

/// Whether a mark is drawn in the panel at a column and a row, or `None` for a
/// mark that runs along the whole grid.
pub(crate) type PanelChoice<'a> = Option<&'a dyn Fn(usize, usize) -> bool>;

/// The ticks of `ticks`, one a column or one a row, whose panel in the `at`th row
/// or column `panels` takes.
fn ticks_in(ticks: &[Tick], across: bool, at: usize, panels: PanelChoice<'_>) -> Vec<Tick> {
    let takes = |tick: &&Tick| {
        let along = tick.value as usize;
        let (column, row) = if across { (along, at) } else { (at, along) };
        panels.is_none_or(|panels| panels(column, row))
    };
    ticks.iter().filter(takes).cloned().collect()
}

/// Draw an explicit `axisFx` or `axisFy` mark along a [`FacetGrid`]'s columns or
/// rows, or beside each panel `panels` takes. Its title is drawn once.
pub(crate) fn render_facet_axis_mark(
    scene: &mut Scene,
    grid: &FacetGrid,
    channel_map: &ChannelMap,
    batch: &RecordBatch,
    kind: AxisMarkKind,
    ink: ChartInk,
    panels: PanelChoice<'_>,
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
    let whole = first.union(grid.panel_rect(columns - 1, rows - 1));
    let ticks = facet_ticks(grid, kind, batch, &opts.axis, Some(channel_map));
    if ticks.is_empty() && opts.axis.label == AxisTitle::Derive {
        return;
    }
    let edge = resolve_axis_anchor(kind, channel_map);
    let (width, height) = (grid.outer().width, grid.outer().height);
    // A title drawn alone is placed outside the labels it is handed and does not
    // draw.
    let mut draw = |frame: Rect, ticks: &[Tick], draws_ticks: bool, title: Option<&str>| {
        render_axis_geometry(
            scene,
            &AxisDrawing {
                place: AxisPlace {
                    edge,
                    frame: inset_frame(frame, edge, channel_map),
                    outer: Rect::new(0.0, 0.0, width, height),
                    settings: &opts.axis,
                    default_tick_size: 0.0,
                },
                look: AxisLook {
                    options: opts,
                    channel_map,
                    batch,
                    ink,
                },
                owner: AxisOwner::FacetMark,
                scale: None,
                ticks,
                draws_ticks,
                title,
                titled: false,
                title_reserves: (0.0, 0.0),
                tile_width: effective_tile_width(Some(width), frame.x1),
                label_boxes: None,
            },
        );
    };
    let title = mark_title(opts, None);
    if panels.is_none() {
        draw(whole, &ticks, !ticks.is_empty(), title);
        return;
    }
    let across = kind == AxisMarkKind::AxisFx;
    for at in 0..if across { rows } else { columns } {
        let ticks = ticks_in(&ticks, across, at, panels);
        if ticks.is_empty() {
            continue;
        }
        let ends = if across {
            [(0, at), (columns - 1, at)]
        } else {
            [(at, 0), (at, rows - 1)]
        };
        let [start, end] = ends.map(|(column, row)| grid.panel_rect(column, row));
        draw(start.union(end), &ticks, true, None);
    }
    if title.is_some() {
        draw(whole, &ticks, false, title);
    }
}

/// Draw an explicit `gridFx` or `gridFy` mark across a [`FacetGrid`], honouring
/// `ticks`, `tickSpacing`, `inset*`, `x1`/`x2`/`y1`/`y2`, and `anchor`: one line
/// along a whole column or row, or one in each panel that `panels` takes.
pub(crate) fn render_facet_grid_mark(
    scene: &mut Scene,
    grid: &FacetGrid,
    channel_map: &ChannelMap,
    batch: &RecordBatch,
    scales: &ScaleSet,
    kind: AxisMarkKind,
    panels: PanelChoice<'_>,
) {
    let default_opts = AxisMarkOptions::default();
    let opts = channel_map
        .axis_mark()
        .map_or(&default_opts, |config| &config.options);
    let (columns, rows) = grid.drawn();
    if columns == 0 || rows == 0 {
        return;
    }
    let ticks = facet_ticks(grid, kind, batch, &opts.axis, Some(channel_map));
    if ticks.is_empty() {
        return;
    }
    let first = grid.panel_rect(0, 0);
    let last = grid.panel_rect(columns - 1, rows - 1);
    let (il, it, ir, ib) = mark_side_insets(channel_map);
    let anchor = channel_map.style().anchor;
    let line = GridStroke::of(channel_map, batch, opts, scales.ink());

    let across = kind == AxisMarkKind::GridFx;
    let (along, scale, channels, edges) = if across {
        (
            rows,
            scales.get(Channel::Y),
            (Channel::Y1, Channel::Y2, Channel::Y),
            (FrameEdge::Top, FrameEdge::Bottom),
        )
    } else {
        (
            columns,
            scales.get(Channel::X),
            (Channel::X1, Channel::X2, Channel::X),
            (FrameEdge::Left, FrameEdge::Right),
        )
    };
    // A bound is a place in a panel, so a bounded line stops in each of them.
    let bounded = has_opposite_grid_bound(batch, channel_map, scale, channels, edges, anchor);
    let by_panel = panels.is_some() || (along > 1 && bounded);
    let end = if by_panel { first } else { last };
    let raw = if across {
        (first.y0 + it, end.y1 - ib)
    } else {
        (first.x0 + il, end.x1 - ir)
    };
    let Some((lo, hi)) = clamped_grid_span(raw, scale, channels, edges, batch, channel_map, anchor)
    else {
        return;
    };
    let mut draw = |ticks: &[Tick], span: (f64, f64)| {
        if across {
            render_x_grid_span(scene, ticks, span, |s, at| line.draw(s, at));
        } else {
            render_y_grid_span(scene, ticks, span, |s, at| line.draw(s, at));
        }
    };
    if !by_panel {
        draw(&ticks, (lo, hi));
        return;
    }
    for at in 0..along {
        let by = if across {
            grid.offset(0, at).y
        } else {
            grid.offset(at, 0).x
        };
        draw(&ticks_in(&ticks, across, at, panels), (lo + by, hi + by));
    }
}

/// The stroke of a grid mark's lines, and the markers at their ends.
struct GridStroke {
    paint: Paint,
    markers: Markers,
    colour: Color,
    page: Color,
}

impl GridStroke {
    fn of(
        channel_map: &ChannelMap,
        batch: &RecordBatch,
        options: &AxisMarkOptions,
        ink: ChartInk,
    ) -> Self {
        let style = channel_map.style();
        Self {
            paint: Paint::of(channel_map, batch, Stroke::new(GRID_STROKE_WIDTH)),
            markers: Markers {
                start: style.marker_start,
                mid: style.marker_mid,
                end: style.marker_end,
            },
            colour: channel_map
                .colour_in(Channel::Stroke, ink)
                .or_else(|| options.color_in(ink))
                .unwrap_or(ink.grid),
            page: ink.background,
        }
    }

    fn draw(&self, scene: &mut Scene, line: &Line) {
        self.paint.stroke(scene, 0, line, self.colour);
        let colours = (self.colour, self.page);
        draw_line_markers(scene, &self.paint, &self.markers, line, 0, colours);
    }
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
    let ticks = resolve_ticks(scale, axis_len, &opts.axis, batch, channel_map, pos_channel);
    if ticks.is_empty() {
        return;
    }
    let stroke = GridStroke::of(channel_map, batch, opts, scales.ink());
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
        render_x_grid_span(scene, &ticks, (y0, y1), |s, line| stroke.draw(s, line));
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
        render_y_grid_span(scene, &ticks, (x0, x1), |s, line| stroke.draw(s, line));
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

//! Draws a plot split into small multiples: `crate::facet` says where the
//! panels are and which rows each holds, and this lays the ink down.
//!
//! Every layer is drawn against the first panel's scales into a scene of its
//! own and placed by moving it, so nothing here re-reads a scale.

use brightfield_spec::layout::FrameEdge;
use kurbo::{Affine, Point, Rect, Stroke};
use peniko::Fill;
use vello::Scene;

use super::{
    draw_overlays, implicit_chrome, plot_area_rect, render_background, render_entry, ChartData,
    FrameOptions, ImplicitChrome, Scale,
};
use crate::axis::{
    axis_kind, compute_ticks_formatted, ellipsize, render_x_axis_line, render_x_title,
    render_y_axis_line, render_y_title, AxisKind, AxisTargets, PlotAxes, Tick,
};
use crate::channel::{AxisMarkKind, Channel};
use crate::facet::{FacetGrid, PanelRows, NAME_GAP};
use crate::grid::{render_x_grid, render_y_grid};
use crate::ink::ChartInk;
use crate::mark::{
    hold_opacity_ranges, render_axis_mark_on_panel, render_axis_mark_title_only,
    render_facet_axis_mark, render_facet_grid_mark, resolve_axis_anchor, HighlightState,
};
use crate::past_ends::axis_count_reserves;
use crate::scale::ScaleSet;
use crate::text::{draw_text, measure_width, TextAnchor, LABEL_SIZE};

/// What a split plot drew: its scene, the layers that laid down no ink in any
/// panel, and where its axes are.
pub(super) struct DrawnGrid {
    pub scene: Scene,
    pub blank: Vec<usize>,
    pub axes: PlotAxes,
}

/// Draw `entries` as `grid`'s panels against `scales`, which place the first
/// panel. Callers guarantee `entries` is non-empty.
pub(super) fn draw_grid(
    entries: &[&ChartData<'_>],
    frame: &FrameOptions<'_>,
    scales: &ScaleSet,
    grid: &FacetGrid,
) -> DrawnGrid {
    let ink = scales.ink();
    let mut scene = Scene::new();
    render_background(&mut scene, grid.outer(), ink);

    let implicit = implicit_chrome(entries, frame.grid);
    let x_ticks = ticks(scales, Channel::X, frame);
    let y_ticks = ticks(scales, Channel::Y, frame);
    let backdrop =
        (!frame.strip_chrome).then(|| panel_backdrop(implicit, grid, &x_ticks, &y_ticks, ink));
    let is_outer_mark = |entry: &ChartData<'_>| {
        entry
            .channel_map
            .axis_mark()
            .is_some_and(|am| am.kind.is_facet() || am.kind.is_axis())
    };
    let layers: Vec<Layer> = entries
        .iter()
        .map(|e| {
            if is_outer_mark(e) {
                Layer::Whole(Box::new(Scene::new()))
            } else {
                Layer::draw(e, scales, grid)
            }
        })
        .collect();

    let mut drawn_outside = vec![false; entries.len()];
    let first = grid.panel_layout(0, 0);
    let (columns, rows) = grid.drawn();
    let mut backdrop_drawn = false;
    let flush_panels =
        |scene: &mut Scene, backdrop_drawn: &mut bool, range: std::ops::Range<usize>| {
            if range.is_empty() && *backdrop_drawn {
                return;
            }
            for row in 0..rows {
                for column in 0..columns {
                    let place = Affine::translate(grid.offset(column, row));
                    if !*backdrop_drawn {
                        if let Some(backdrop) = &backdrop {
                            scene.append(backdrop, Some(place));
                        }
                    }
                    let mut clipped = false;
                    for idx in range.clone() {
                        let entry = entries[idx];
                        let layer = &layers[idx];
                        let needs_clip = entry.renderer.clips_to_plot();
                        if needs_clip && !clipped {
                            scene.push_clip_layer(Fill::NonZero, place, &plot_area_rect(&first));
                            clipped = true;
                        } else if !needs_clip && clipped {
                            scene.pop_layer();
                            clipped = false;
                        }
                        for panel in layer.at(column, row) {
                            scene.append(panel, Some(place));
                        }
                    }
                    if clipped {
                        scene.pop_layer();
                    }
                }
            }
            *backdrop_drawn = true;
        };

    let mut run_start = 0;
    for (i, entry) in entries.iter().enumerate() {
        let Some(am) = entry.channel_map.axis_mark() else {
            continue;
        };
        if !am.kind.is_facet() && !am.kind.is_axis() {
            continue;
        }
        flush_panels(&mut scene, &mut backdrop_drawn, run_start..i);
        let before = scene.encoding().draw_tags.len();
        match am.kind {
            AxisMarkKind::AxisFx | AxisMarkKind::AxisFy => {
                render_facet_axis_mark(
                    &mut scene,
                    grid,
                    entry.channel_map,
                    entry.batch,
                    am.kind,
                    ink,
                );
            }
            AxisMarkKind::GridFx | AxisMarkKind::GridFy => {
                render_facet_grid_mark(
                    &mut scene,
                    grid,
                    entry.channel_map,
                    entry.batch,
                    scales,
                    am.kind,
                    ink,
                );
            }
            AxisMarkKind::AxisX => {
                let target_row = if resolve_axis_anchor(AxisMarkKind::AxisX, entry.channel_map)
                    == FrameEdge::Top
                {
                    0
                } else {
                    rows - 1
                };
                for column in 0..columns {
                    let place = Affine::translate(grid.offset(column, target_row));
                    let mut part = Scene::new();
                    render_axis_mark_on_panel(
                        &mut part,
                        entry.batch,
                        entry.channel_map,
                        scales,
                        AxisMarkKind::AxisX,
                        false,
                        None,
                    );
                    scene.append(&part, Some(place));
                }
                let fallback = (!frame.strip_chrome && !implicit.x_axis)
                    .then_some(frame.titles.x.as_deref())
                    .flatten();
                render_axis_mark_title_only(
                    &mut scene,
                    grid,
                    entry.channel_map,
                    entry.batch,
                    AxisMarkKind::AxisX,
                    scales,
                    fallback,
                );
            }
            AxisMarkKind::AxisY => {
                let target_col = if resolve_axis_anchor(AxisMarkKind::AxisY, entry.channel_map)
                    == FrameEdge::Right
                {
                    columns - 1
                } else {
                    0
                };
                for row in 0..rows {
                    let place = Affine::translate(grid.offset(target_col, row));
                    let mut part = Scene::new();
                    render_axis_mark_on_panel(
                        &mut part,
                        entry.batch,
                        entry.channel_map,
                        scales,
                        AxisMarkKind::AxisY,
                        false,
                        None,
                    );
                    scene.append(&part, Some(place));
                }
                let fallback = (!frame.strip_chrome && !implicit.y_axis)
                    .then_some(frame.titles.y.as_deref())
                    .flatten();
                render_axis_mark_title_only(
                    &mut scene,
                    grid,
                    entry.channel_map,
                    entry.batch,
                    AxisMarkKind::AxisY,
                    scales,
                    fallback,
                );
            }
            AxisMarkKind::GridX | AxisMarkKind::GridY => {}
        }
        if scene.encoding().draw_tags.len() > before {
            drawn_outside[i] = true;
        }
        run_start = i + 1;
    }
    flush_panels(&mut scene, &mut backdrop_drawn, run_start..entries.len());

    let axes = if frame.strip_chrome {
        PlotAxes::default()
    } else {
        draw_names(&mut scene, grid, implicit, ink);
        draw_axes(
            &mut scene,
            scales,
            frame,
            grid,
            implicit,
            (&x_ticks, &y_ticks),
        )
    };
    draw_overlays(&mut scene, grid.outer(), entries, frame, scales);

    let blank = layers
        .iter()
        .enumerate()
        .filter(|(i, layer)| {
            !drawn_outside[*i]
                && layer.is_blank()
                && !entries[*i].channel_map.mark_projection().is_undrawable()
        })
        .map(|(i, _)| i)
        .collect();
    DrawnGrid { scene, blank, axes }
}

/// One mark layer's ink, in the first panel's pixels.
enum Layer {
    /// Drawn whole in every panel: the mark names neither side of the split.
    Whole(Box<Scene>),
    /// A scene for each panel that has rows.
    Split(Vec<(PanelRows, Scene)>),
}

impl Layer {
    fn draw(entry: &ChartData<'_>, scales: &ScaleSet, grid: &FacetGrid) -> Self {
        let facets = entry.channel_map.facets();
        if facets.is_empty() {
            let mut scene = Scene::new();
            render_entry(&mut scene, entry, scales);
            return Self::Whole(Box::new(scene));
        }
        let mut channel_map = hold_opacity_ranges(entry.channel_map, entry.batch);
        if let Some(rank) = entry
            .renderer
            .plot_stack_series_rank(entry.batch, &channel_map)
        {
            channel_map.set_stack_series_rank(rank);
        }
        Self::Split(
            grid.split(entry.batch, facets)
                .into_iter()
                .map(|panel| {
                    // A highlight answers for a row by its place in the layer's
                    // batch, and the panel's rows have places of their own.
                    let highlight = entry.highlight.map(|held| {
                        let lit: Vec<bool> = panel
                            .rows
                            .iter()
                            .map(|&row| (held.predicate)(row))
                            .collect();
                        HighlightState {
                            predicate: Box::new(move |i| lit.get(i).copied().unwrap_or(true)),
                            otherwise: held.otherwise.clone(),
                        }
                    });
                    let panel_cm = channel_map.with_rows(&panel.rows);
                    let mut scene = Scene::new();
                    let part = ChartData {
                        batch: &panel.batch,
                        channel_map: panel_cm.as_ref().unwrap_or(&channel_map),
                        highlight: highlight.as_ref(),
                        ..*entry
                    };
                    render_entry(&mut scene, &part, scales);
                    (panel, scene)
                })
                .collect(),
        )
    }

    /// The scenes drawn in the panel at `column`, `row`.
    fn at(&self, column: usize, row: usize) -> Vec<&Scene> {
        match self {
            Self::Whole(scene) => vec![scene],
            Self::Split(panels) => panels
                .iter()
                .filter(|(rows, _)| rows.drawn_at(column, row))
                .map(|(_, scene)| scene)
                .collect(),
        }
    }

    fn is_blank(&self) -> bool {
        let empty = |scene: &Scene| scene.encoding().draw_tags.is_empty();
        match self {
            Self::Whole(scene) => empty(scene),
            Self::Split(panels) => panels.iter().all(|(_, scene)| empty(scene)),
        }
    }
}

/// `channel`'s ticks along the first panel.
fn ticks(scales: &ScaleSet, channel: Channel, frame: &FrameOptions<'_>) -> Vec<Tick> {
    let (count, format) = match channel {
        Channel::X => (frame.tick_counts.x_target(), frame.tick_formats.x.as_ref()),
        _ => (frame.tick_counts.y_target(), frame.tick_formats.y.as_ref()),
    };
    scales
        .get(channel)
        .map(|scale| compute_ticks_formatted(scale, count, format))
        .unwrap_or_default()
}

/// What sits behind the first panel's marks: its gridlines, and an outline
/// that shows where a panel is when it has no rows or no gridlines.
fn panel_backdrop(
    implicit: ImplicitChrome,
    grid: &FacetGrid,
    x_ticks: &[Tick],
    y_ticks: &[Tick],
    ink: ChartInk,
) -> Scene {
    let mut scene = Scene::new();
    let layout = grid.panel_layout(0, 0);
    scene.stroke(
        &Stroke::new(1.0),
        Affine::IDENTITY,
        ink.grid,
        None,
        &plot_area_rect(&layout),
    );
    if implicit.x_grid {
        render_x_grid(&mut scene, &layout, x_ticks, ink);
    }
    if implicit.y_grid {
        render_y_grid(&mut scene, &layout, y_ticks, ink);
    }
    scene
}

/// Each column's name above it and each row's at its right.
fn draw_names(scene: &mut Scene, grid: &FacetGrid, implicit: ImplicitChrome, ink: ChartInk) {
    let fit = |name: &str, room: f64| ellipsize(name, room, |s| measure_width(s, LABEL_SIZE));
    if implicit.fx_axis {
        for (column, name) in grid.column_names().into_iter().enumerate() {
            let panel = grid.panel_rect(column, 0);
            if let Some((name, _)) = fit(name, panel.width() + grid.gap().0 - 4.0) {
                draw_text(
                    scene,
                    &name,
                    panel.center().x,
                    panel.y0 - NAME_GAP,
                    LABEL_SIZE,
                    ink.title,
                    TextAnchor::Middle,
                );
            }
        }
    }
    if implicit.fy_axis {
        let last = grid.drawn().0 - 1;
        for (row, name) in grid.row_names().into_iter().enumerate() {
            let panel = grid.panel_rect(last, row);
            let left = panel.x1 + NAME_GAP;
            if let Some((name, _)) = fit(name, grid.outer().width - left - 2.0) {
                draw_text(
                    scene,
                    &name,
                    left,
                    panel.center().y + f64::from(LABEL_SIZE) / 3.0,
                    LABEL_SIZE,
                    ink.title,
                    TextAnchor::Start,
                );
            }
        }
    }
}

/// The x axis under each column's lowest panel and the y axis at each row's
/// left, with one title for each over the whole grid.
fn draw_axes(
    scene: &mut Scene,
    scales: &ScaleSet,
    frame: &FrameOptions<'_>,
    grid: &FacetGrid,
    implicit: ImplicitChrome,
    (x_ticks, y_ticks): (&[Tick], &[Tick]),
) -> PlotAxes {
    let ink = scales.ink();
    let outer = grid.outer();
    let (columns, rows) = grid.drawn();

    let x = scales
        .get(Channel::X)
        .filter(|_| implicit.x_axis)
        .map(|scale| {
            let mut drawn: Option<AxisTargets> = None;
            for column in 0..columns {
                let layout = grid.panel_layout(column, rows - 1);
                let ticks = column_ticks(x_ticks, scale, grid, column);
                let part =
                    render_x_axis_line(scene, &layout, &ticks, frame.titles.x.is_some(), ink);
                join(&mut drawn, part);
            }
            let reserves = axis_count_reserves(scale, frame.rows_past.x, true);
            let title = render_x_title(scene, outer, frame.titles.x.as_deref(), reserves, ink);
            titled(drawn, title)
        });
    let y = scales
        .get(Channel::Y)
        .filter(|_| implicit.y_axis)
        .map(|scale| {
            let mut drawn: Option<AxisTargets> = None;
            for row in 0..rows {
                let layout = grid.panel_layout(0, row);
                let by = grid.offset(0, row).y;
                let ticks: Vec<Tick> = y_ticks.iter().map(|t| moved(t, by)).collect();
                let names = axis_kind(scale) == Some(AxisKind::Category);
                let part = render_y_axis_line(
                    scene,
                    &layout,
                    &ticks,
                    frame.titles.y.is_some(),
                    names,
                    ink,
                );
                join(&mut drawn, part);
            }
            let bounds =
                super::y_title_bounds(outer, frame, x.as_ref().and_then(|axis| axis.title));
            let reserves = axis_count_reserves(scale, frame.rows_past.y, false);
            let title = render_y_title(
                scene,
                outer,
                frame.titles.y.as_deref(),
                reserves,
                bounds,
                ink,
            );
            titled(drawn, title)
        });
    PlotAxes { x, y }
}

fn moved(tick: &Tick, by: f64) -> Tick {
    Tick {
        position: tick.position + by,
        ..tick.clone()
    }
}

/// The first panel's ticks moved under `column`, with any label that would run
/// into the next column's labels cut short (a name) or left off (a number or a
/// date, which cut short would read as another value). Its tick mark stays.
fn column_ticks(ticks: &[Tick], scale: &Scale, grid: &FacetGrid, column: usize) -> Vec<Tick> {
    let panel: Rect = grid.panel_rect(column, 0);
    let reach = grid.gap().0 / 2.0 - 2.0;
    let left = if column == 0 {
        f64::NEG_INFINITY
    } else {
        panel.x0 - reach
    };
    let right = if column + 1 == grid.drawn().0 {
        f64::INFINITY
    } else {
        panel.x1 + reach
    };
    let by = grid.offset(column, 0).x;
    ticks
        .iter()
        .map(|tick| {
            let mut tick = moved(tick, by);
            let half = (tick.position - left).min(right - tick.position);
            if measure_width(&tick.label, LABEL_SIZE) > half * 2.0 {
                tick.label = if matches!(scale, Scale::Band { .. }) {
                    ellipsize(&tick.label, half * 2.0, |s| measure_width(s, LABEL_SIZE))
                        .map_or_else(String::new, |(text, _)| text)
                } else {
                    String::new()
                };
            }
            tick
        })
        .collect()
}

/// `part` joined to the axis drawn so far.
fn join(drawn: &mut Option<AxisTargets>, part: AxisTargets) {
    *drawn = Some(match *drawn {
        None => part,
        Some(held) => AxisTargets {
            title: None,
            labels: match (held.labels, part.labels) {
                (Some(a), Some(b)) => Some(a.union(b)),
                (a, b) => a.or(b),
            },
            line: held.line.union(part.line),
        },
    });
}

fn titled(drawn: Option<AxisTargets>, title: Option<Rect>) -> AxisTargets {
    AxisTargets {
        title,
        ..drawn.unwrap_or(AxisTargets {
            title: None,
            labels: None,
            line: Rect::from_points(Point::ZERO, Point::ZERO),
        })
    }
}

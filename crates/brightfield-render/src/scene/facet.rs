//! Draws a plot split into small multiples: `crate::facet` says where the
//! panels are and which rows each holds, and this lays the ink down.
//!
//! Every layer is drawn against the first panel's scales into a scene of its
//! own and placed by moving it, so nothing here re-reads a scale.

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{FacetAnchor, FrameEdge, PlotClip};
use kurbo::{Affine, Rect, Stroke};
use peniko::Fill;
use vello::Scene;

use super::axes::{draw_axes, implicit_chrome, FrameOptions, ImplicitChrome};
use super::facet_names::{draw_facet_grids, draw_names};
use super::{draw_overlays, plot_area_rect, render_background, render_entry, ChartData, Scale};
use crate::axis::{ellipsize, PlotAxes, Tick};
use crate::channel::{AxisMarkKind, Channel, ChannelMap};
use crate::facet::{missing_split_column, FacetGrid, PanelRows};
use crate::grid::{render_x_grid, render_y_grid};
use crate::ink::ChartInk;
use crate::layout::ChartLayout;
use crate::mark::{
    hold_opacity_ranges, render_axis_mark_on_panel, render_axis_mark_title_only,
    render_facet_axis_mark, render_facet_grid_mark, resolve_axis_anchor, HighlightState, MarkTitle,
    PanelChoice,
};
use crate::scale::ScaleSet;
use crate::text::{measure_width, LABEL_SIZE};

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

    let implicit = implicit_chrome(entries, frame.axes, Some(grid.settings()));
    let x_ticks = frame.ticks(scales, Channel::X);
    let y_ticks = frame.ticks(scales, Channel::Y);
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
                Layer::undrawn(e, grid)
            } else {
                Layer::draw(e, scales, grid)
            }
        })
        .collect();

    let panels = Panels::of(&layers, grid.drawn());
    let anchor = |entry: &ChartData<'_>| entry.channel_map.style().facet_anchor;

    let mut drawn_outside = vec![false; entries.len()];
    let first = grid.panel_layout(0, 0);
    let (columns, rows) = grid.drawn();
    let mut backdrop_drawn = false;
    let flush_panels = |scene: &mut Scene,
                        backdrop_drawn: &mut bool,
                        range: std::ops::Range<usize>| {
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
                    if !anchor(entry).is_none_or(|a| panels.anchored(a, column, row)) {
                        continue;
                    }
                    let needs_clip = match entry.channel_map.style().clip {
                        Some(own) => own != PlotClip::Off,
                        None => entry.renderer.clips_to_plot() && frame.clip != Some(PlotClip::Off),
                    };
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

    if !frame.strip_chrome {
        draw_facet_grids(&mut scene, grid, scales);
    }
    let mut run_start = 0;
    for (i, entry) in entries.iter().enumerate() {
        let Some(am) = entry.channel_map.axis_mark() else {
            continue;
        };
        if !am.kind.is_facet() && !am.kind.is_axis() {
            continue;
        }
        flush_panels(&mut scene, &mut backdrop_drawn, run_start..i);
        run_start = i + 1;
        if missing_split_column(entry.batch, entry.channel_map.facets()).is_some() {
            continue;
        }
        let layer = &layers[i];
        // A mark that names no panel runs along the grid's edge as a plot's own
        // axis does. One split by its own rows, or anchored, is drawn by the
        // panel, on Observable Plot's own terms.
        let by_panel = anchor(entry).is_some() || matches!(layer, Layer::Split(_));
        let edge = resolve_axis_anchor(am.kind, entry.channel_map);
        let anchored = anchor(entry).or(match am.kind {
            AxisMarkKind::AxisFx | AxisMarkKind::AxisFy => Some(FacetAnchor::Along(edge, None)),
            AxisMarkKind::AxisX | AxisMarkKind::AxisY => Some(FacetAnchor::Facing(edge)),
            _ => None,
        });
        let takes = |column: usize, row: usize| {
            layer.has_rows_at(column, row)
                && panels.anchored(anchored.unwrap_or(FacetAnchor::Filled), column, row)
        };
        let choice: PanelChoice<'_> = if by_panel { Some(&takes) } else { None };
        // An axis stands outside the frame, so one that asks to be held inside it
        // keeps only what it draws over the panels.
        let held = entry.channel_map.style().clip == Some(PlotClip::Frame);
        if held {
            let inside = plot_area_rect(grid.outer());
            scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &inside);
        }
        // The clip's own tags are not the axis's.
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
                    choice,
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
                    choice,
                );
            }
            AxisMarkKind::AxisX | AxisMarkKind::AxisY => {
                let beside = |column: usize, row: usize| match edge {
                    FrameEdge::Top => row == 0,
                    FrameEdge::Bottom => row + 1 == rows,
                    FrameEdge::Left => column == 0,
                    FrameEdge::Right => column + 1 == columns,
                };
                for row in 0..rows {
                    for column in 0..columns {
                        let drawn = if by_panel {
                            takes(column, row)
                        } else {
                            beside(column, row)
                        };
                        if !drawn {
                            continue;
                        }
                        let mut part = Scene::new();
                        layer.each_batch_at(entry, (column, row), |batch, channel_map| {
                            render_axis_mark_on_panel(
                                &mut part,
                                batch,
                                channel_map,
                                scales,
                                am.kind,
                                MarkTitle::Apart,
                            );
                        });
                        let place = Affine::translate(grid.offset(column, row));
                        scene.append(&part, Some(place));
                    }
                }
                let (own, title) = if am.kind == AxisMarkKind::AxisX {
                    (implicit.x_axis, frame.titles.x.as_deref())
                } else {
                    (implicit.y_axis, frame.titles.y.as_deref())
                };
                let fallback = (!frame.strip_chrome && !own).then_some(title).flatten();
                render_axis_mark_title_only(
                    &mut scene,
                    grid,
                    entry.channel_map,
                    entry.batch,
                    am.kind,
                    scales,
                    fallback,
                );
            }
            AxisMarkKind::GridX | AxisMarkKind::GridY => {}
        }
        drawn_outside[i] |= scene.encoding().draw_tags.len() > before;
        if held {
            scene.pop_layer();
        }
    }
    flush_panels(&mut scene, &mut backdrop_drawn, run_start..entries.len());

    let axes = if frame.strip_chrome {
        PlotAxes::default()
    } else {
        let shown = (implicit.fx_axis, implicit.fy_axis);
        let bounds = frame.between_heading_and_notice(grid.outer());
        draw_names(&mut scene, grid, shown, bounds, ink);
        let frames = |edge| panels_along(grid, scales, edge, (&x_ticks, &y_ticks));
        let outer = grid.outer();
        draw_axes(&mut scene, outer, scales, frame, implicit, &frames, None)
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

/// Which panels of a grid hold the rows of a mark split between them. As in
/// Observable Plot, an axis or grid mark with rows of its own is such a mark, and
/// one split only across fills its whole column.
struct Panels {
    size: (usize, usize),
    filled: Vec<bool>,
}

impl Panels {
    fn of(layers: &[Layer], size: (usize, usize)) -> Self {
        let (columns, rows) = size;
        let holds = |at: usize| {
            let (column, row) = (at % columns, at / columns);
            let split = |layer: &&Layer| matches!(layer, Layer::Split(_));
            layers
                .iter()
                .filter(split)
                .any(|layer| layer.has_rows_at(column, row))
        };
        let mut filled: Vec<bool> = (0..columns * rows).map(holds).collect();
        // Observable Plot counts a plot with no row in any panel as one with no
        // empty panel.
        if !filled.contains(&true) {
            filled.fill(true);
        }
        Self { size, filled }
    }

    /// Whether a mark anchored at `anchor` is drawn in the panel there.
    fn anchored(&self, anchor: FacetAnchor, column: usize, row: usize) -> bool {
        let filled = |column, row| self.filled[row * self.size.0 + column];
        anchor.takes((column, row), self.size, filled)
    }
}

impl Layer {
    /// The layer of a mark drawn along the grid's edges and not in its panels:
    /// the rows it has in each, and no ink.
    fn undrawn(entry: &ChartData<'_>, grid: &FacetGrid) -> Self {
        let facets = entry.channel_map.facets();
        if facets.is_empty() {
            return Self::Whole(Box::new(Scene::new()));
        }
        let panels = grid.split(entry.batch, facets).into_iter();
        Self::Split(panels.map(|panel| (panel, Scene::new())).collect())
    }

    /// Whether the mark has something to draw in the panel at `column`, `row`:
    /// rows there, or no split of its own.
    fn has_rows_at(&self, column: usize, row: usize) -> bool {
        match self {
            Self::Whole(_) => true,
            Self::Split(panels) => panels.iter().any(|(rows, _)| rows.drawn_at(column, row)),
        }
    }

    /// Hand `draw` the rows `entry` has in the panel at `at`, a column and a row.
    fn each_batch_at(
        &self,
        entry: &ChartData<'_>,
        at: (usize, usize),
        mut draw: impl FnMut(&RecordBatch, &ChannelMap),
    ) {
        match self {
            Self::Whole(_) => draw(entry.batch, entry.channel_map),
            Self::Split(panels) => {
                for (panel, _) in panels.iter().filter(|(rows, _)| rows.drawn_at(at.0, at.1)) {
                    let own = entry.channel_map.with_rows(&panel.rows);
                    draw(&panel.batch, own.as_ref().unwrap_or(entry.channel_map));
                }
            }
        }
    }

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

/// The panels along `edge` of the grid, each with the ticks of the axis there:
/// the highest or lowest panel of each column, or the first or last of each row.
fn panels_along(
    grid: &FacetGrid,
    scales: &ScaleSet,
    edge: FrameEdge,
    (x_ticks, y_ticks): (&[Tick], &[Tick]),
) -> Vec<(ChartLayout, Vec<Tick>)> {
    let (columns, rows) = grid.drawn();
    match edge {
        FrameEdge::Top | FrameEdge::Bottom => {
            let row = if edge == FrameEdge::Top { 0 } else { rows - 1 };
            let Some(scale) = scales.get(Channel::X) else {
                return Vec::new();
            };
            (0..columns)
                .map(|column| {
                    let ticks = column_ticks(x_ticks, scale, grid, column);
                    (grid.panel_layout(column, row), ticks)
                })
                .collect()
        }
        FrameEdge::Left | FrameEdge::Right => {
            let column = if edge == FrameEdge::Left {
                0
            } else {
                columns - 1
            };
            (0..rows)
                .map(|row| {
                    let by = grid.offset(0, row).y;
                    let ticks = y_ticks.iter().map(|t| moved(t, by)).collect();
                    (grid.panel_layout(column, row), ticks)
                })
                .collect()
        }
    }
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

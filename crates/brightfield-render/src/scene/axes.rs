//! A plot's own axes: which of them it draws beside any `axis*` and `grid*`
//! marks, on which side of the frame, and where their parts came out.
//!
//! An axis left where it stands by its settings is drawn by
//! `crate::axis`, as it was before they were read. A moved one is drawn by the
//! routine an `axisX` or `axisY` mark is drawn by.

use arrow::datatypes::Schema;
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{
    AxesSettings, AxisSettings, AxisSide, FacetSettings, FrameEdge, LabelAnchor, PlotClip,
    TickCounts, DEFAULT_TICK_SIZE, PLOT_TITLE_BAND,
};
use kurbo::Rect;
use std::sync::Arc;
use vello::Scene;

use super::{axis_field, plot_area_rect, ChartData};
use crate::axis::{
    axis_kind, heading_lines, plan_y_axis_labels, plot_title_width, render_x_axis_line,
    render_x_title, render_y_axis_line, render_y_title, y_title_right_edge, y_title_top_bound,
    AxisKind, AxisTargets, PlotAxes, Tick, HEADING_LINE_HEIGHT,
};
use crate::channel::{AxisMarkKind, AxisMarkOptions, Channel, ChannelMap};
use crate::facet::{FacetValues, HeldPanels, MeasuredFacets};
use crate::layout::ChartLayout;
use crate::mark::{
    plot_axis_ticks, render_axis_geometry, titled_with_arrow, AxisDrawing, AxisLook, AxisOwner,
    AxisPlace, LabelBoxes,
};
use crate::past_ends::{axis_count_reserves, PastEnds};
use crate::scale::{Scale, ScaleSet};
use crate::title::ResolvedTitles;

/// Which implicit axes and grids a plot draws after applying explicit `axis*`
/// and `grid*` mark suppression rules.
#[derive(Clone, Copy, Debug)]
pub(super) struct ImplicitChrome {
    pub x_axis: bool,
    pub y_axis: bool,
    pub fx_axis: bool,
    pub fy_axis: bool,
    pub x_grid: bool,
    pub y_grid: bool,
}

/// Whether the plot draws the axis `settings` are of, a mark drawing it too or
/// not: a mark takes its place unless the plot writes a side, and a plot that
/// asks for none has none of its own.
fn draws_own_axis(settings: &AxisSettings, marked: bool) -> bool {
    match settings.side {
        None => !marked,
        Some(side) => side != AxisSide::Hidden,
    }
}

fn has_axis_mark(entries: &[&ChartData<'_>], kind: AxisMarkKind) -> bool {
    entries
        .iter()
        .any(|e| e.channel_map.axis_mark().is_some_and(|am| am.kind == kind))
}

/// Whether anything draws the plot's x axis, and its y: the plot itself or a
/// mark. An axis nothing draws has no title and takes no room for one.
#[must_use]
pub fn axes_drawn(entries: &[&ChartData<'_>], axes: &AxesSettings) -> (bool, bool) {
    let drawn = |settings: &AxisSettings, kind| {
        settings.side != Some(AxisSide::Hidden) || has_axis_mark(entries, kind)
    };
    (
        drawn(&axes.x, AxisMarkKind::AxisX),
        drawn(&axes.y, AxisMarkKind::AxisY),
    )
}

/// Whether the x axis `entries` draw is one of numbers, and the y: not one with
/// bands, and not one whose first column holds names or dates.
#[must_use]
pub fn axes_of_numbers(entries: &[&ChartData<'_>]) -> (bool, bool) {
    let numbers = |channel| {
        let banded = entries.iter().any(|e| e.channel_map.wants_band(channel));
        let field = entries.iter().find_map(|e| {
            let column = e.channel_map.get(channel)?;
            axis_field(&e.batch.schema(), channel, column).cloned()
        });
        !banded && field.is_none_or(|field| field.data_type().is_numeric())
    };
    (numbers(Channel::X), numbers(Channel::Y))
}

/// The panels `entries` are split into, as the plot's `settings` order them, with
/// their names beside the axes `entries` and `axes` draw. `held` is what a fixed
/// domain holds since the plot was first drawn. `None` for a plot no layer
/// splits.
#[must_use]
pub fn small_charts(
    entries: &[&ChartData<'_>],
    measured: &MeasuredFacets,
    settings: FacetSettings,
    held: &HeldPanels,
    axes: &AxesSettings,
) -> Option<FacetValues> {
    let layers = entries.iter().map(|d| (d.batch, d.channel_map.facets()));
    let marked = |kind| has_axis_mark(entries, kind);
    let marked = (marked(AxisMarkKind::AxisFx), marked(AxisMarkKind::AxisFy));
    FacetValues::settled(layers, measured, settings, held).map(|values| {
        values
            .beside_marks(marked)
            .beside_axes(axes, axes_drawn(entries, axes))
    })
}

/// Which axes and gridlines the plot draws itself. `facets` is what it writes
/// for its small charts, `None` where it has none and so no names to draw.
pub(super) fn implicit_chrome(
    entries: &[&ChartData<'_>],
    axes: &AxesSettings,
    facets: Option<&FacetSettings>,
) -> ImplicitChrome {
    let has_mark = |kind| has_axis_mark(entries, kind);
    let show_grid = |settings: &AxisSettings, kind| {
        settings.draws_grid() && (settings.grid.is_some() || !has_mark(kind))
    };
    ImplicitChrome {
        x_axis: draws_own_axis(&axes.x, has_mark(AxisMarkKind::AxisX)),
        y_axis: draws_own_axis(&axes.y, has_mark(AxisMarkKind::AxisY)),
        fx_axis: facets.is_some_and(|f| draws_own_axis(&f.x.axis, has_mark(AxisMarkKind::AxisFx))),
        fy_axis: facets.is_some_and(|f| draws_own_axis(&f.y.axis, has_mark(AxisMarkKind::AxisFy))),
        x_grid: show_grid(&axes.x, AxisMarkKind::GridX),
        y_grid: show_grid(&axes.y, AxisMarkKind::GridY),
    }
}

/// Frame-drawing options shared across axis layout, gridlines, and multi-mark
/// scene composition.
#[derive(Clone, Copy, Debug)]
pub(super) struct FrameOptions<'a> {
    pub draw_inline_legend: bool,
    pub titles: &'a ResolvedTitles,
    pub axes: &'a AxesSettings,
    /// The number of ticks each axis aims for, held to what a panel has room for.
    pub tick_counts: TickCounts,
    pub clip: Option<PlotClip>,
    pub rows_past: PastEnds,
    pub has_sample_notice: bool,
    pub strip_chrome: bool,
}

impl FrameOptions<'_> {
    /// `channel`'s ticks, which its axis draws and its gridlines stand at.
    pub fn ticks(&self, scales: &ScaleSet, channel: Channel) -> Vec<Tick> {
        let (settings, count) = match channel {
            Channel::X => (&self.axes.x, self.tick_counts.x_target()),
            _ => (&self.axes.y, self.tick_counts.y_target()),
        };
        scales
            .get(channel)
            .map(|scale| plot_axis_ticks(scale, settings, count))
            .unwrap_or_default()
    }

    fn foot(&self, layout: &ChartLayout) -> f64 {
        if self.has_sample_notice {
            (layout.height - crate::sample_notice::NOTICE_BAND).max(0.0)
        } else {
            layout.height
        }
    }

    /// What an x title stands inside: the chart between its heading and the
    /// sampling notice.
    pub(super) fn between_heading_and_notice(&self, layout: &ChartLayout) -> Rect {
        let heading = self.titles.plot.as_deref().map_or(0.0, |title| {
            let lines = heading_lines(title, plot_title_width(layout.heading_width))
                .lines
                .len();
            PLOT_TITLE_BAND + HEADING_LINE_HEIGHT * lines.saturating_sub(1) as f64
        });
        Rect::new(
            0.0,
            heading.min(layout.plot_y_start()),
            layout.width,
            self.foot(layout).max(layout.plot_y_end()),
        )
    }
}

/// The top and bottom a y title is held between: below the plot's heading,
/// and above the sampling notice and any x title drawn under it.
fn y_title_bounds(
    layout: &ChartLayout,
    frame: &FrameOptions<'_>,
    x_title: Option<Rect>,
) -> (f64, f64) {
    let top = frame
        .titles
        .plot
        .as_deref()
        .map_or(0.0, |title| y_title_top_bound(title, layout.heading_width));
    let mut bottom = frame.foot(layout);
    let below = |title: &Rect| title.y0 >= layout.plot_y_end();
    if let Some(x_title) = x_title.filter(|t| below(t) && t.x0 <= y_title_right_edge() + 4.0) {
        bottom = bottom.min((x_title.y0 - 4.0).max(0.0));
    }
    (top, bottom)
}

/// One of the plot's own axes, over the frames it is drawn along.
struct OwnAxis<'a> {
    settings: &'a AxisSettings,
    scale: &'a Scale,
    scales: &'a ScaleSet,
    /// The whole plot's layout, whose plot area the title stands beside.
    outer: &'a ChartLayout,
    /// What the title stands inside.
    bounds: Rect,
    title: Option<&'a str>,
    reserves: (f64, f64),
    across: bool,
    label_boxes: Option<&'a LabelBoxes>,
}

impl OwnAxis<'_> {
    fn usual(&self) -> FrameEdge {
        if self.across {
            FrameEdge::Bottom
        } else {
            FrameEdge::Left
        }
    }

    /// Draw the axis along each edge it stands on. `frames` gives the frames
    /// along an edge, each with its ticks.
    fn draw(
        &self,
        scene: &mut Scene,
        frames: &dyn Fn(FrameEdge) -> Vec<(ChartLayout, Vec<Tick>)>,
    ) -> Option<AxisTargets> {
        let (options, channel_map) = (AxisMarkOptions::default(), ChannelMap::new());
        let batch = RecordBatch::new_empty(Arc::new(Schema::empty()));
        let look = AxisLook {
            options: &options,
            channel_map: &channel_map,
            batch: &batch,
            ink: self.scales.ink(),
        };
        let mut drawn: Option<AxisTargets> = None;
        for (i, edge) in self.settings.edges(self.usual()).into_iter().enumerate() {
            // The label stands on the first edge alone, and so do the parts a
            // pointer is told of.
            let title = self.title.filter(|_| i == 0);
            let part = self.draw_edge(scene, edge, &frames(edge), title, look);
            drawn = drawn.or(Some(part));
        }
        drawn
    }

    fn draw_edge(
        &self,
        scene: &mut Scene,
        edge: FrameEdge,
        frames: &[(ChartLayout, Vec<Tick>)],
        title: Option<&str>,
        look: AxisLook<'_>,
    ) -> AxisTargets {
        let settings = self.settings;
        let usual = edge == self.usual();
        let across_the_top = matches!(
            settings.label_anchor,
            Some(LabelAnchor::Top | LabelAnchor::Bottom)
        );
        let titled = title.is_some() && !across_the_top;
        let place = |frame: Rect, bounds: Rect| AxisDrawing {
            place: AxisPlace {
                edge,
                frame,
                outer: bounds,
                settings,
                default_tick_size: DEFAULT_TICK_SIZE,
            },
            look,
            owner: AxisOwner::Plot,
            scale: Some(self.scale),
            ticks: &[],
            draws_ticks: false,
            title: None,
            titled,
            title_reserves: if usual { self.reserves } else { (0.0, 0.0) },
            tile_width: self.outer.width,
            label_boxes: self.label_boxes,
        };

        let mut drawn: Option<AxisTargets> = None;
        for (layout, ticks) in frames {
            let part = if usual && !settings.moves_ticks() {
                self.draw_as_before(scene, layout, ticks, titled)
            } else {
                let axis = AxisDrawing {
                    ticks,
                    draws_ticks: true,
                    ..place(plot_area_rect(layout), self.bounds)
                };
                render_axis_geometry(scene, &axis)
            };
            join(&mut drawn, part);
        }

        let keeps_its_title = usual && !settings.moves_label() && settings.tick_rotate.is_none();
        let title = if keeps_its_title && settings.reach() == 0.0 {
            let text = title.map(|text| titled_with_arrow(text, settings, Some(self.scale), edge));
            let (text, ink) = (text.as_deref(), look.ink);
            if self.across {
                render_x_title(scene, self.outer, text, self.reserves, ink)
            } else {
                let bounds = (self.bounds.y0, self.bounds.y1);
                render_y_title(scene, self.outer, text, self.reserves, bounds, ink)
            }
        } else {
            let axis = AxisDrawing {
                title,
                ..place(plot_area_rect(self.outer), self.bounds)
            };
            render_axis_geometry(scene, &axis).title
        };
        AxisTargets {
            title,
            ..drawn.unwrap_or(AxisTargets {
                title: None,
                labels: None,
                line: Rect::ZERO,
            })
        }
    }

    /// The line, tick marks and labels of an axis that moves none of them.
    fn draw_as_before(
        &self,
        scene: &mut Scene,
        layout: &ChartLayout,
        ticks: &[Tick],
        titled: bool,
    ) -> AxisTargets {
        let ink = self.scales.ink();
        if self.across {
            render_x_axis_line(scene, layout, ticks, titled, ink)
        } else {
            let names = axis_kind(self.scale) == Some(AxisKind::Category);
            if let Some(boxes) = self.label_boxes {
                let planned = plan_y_axis_labels(layout, ticks, titled, names);
                let planned = planned.into_iter().map(|label| (label.label, label.rect));
                boxes.borrow_mut().extend(planned);
            }
            render_y_axis_line(scene, layout, ticks, titled, names, ink)
        }
    }
}

/// Draw a plot's two positional axes into `scene` and say where their parts
/// are: the one routine the drawn scene and [`plot_axis_targets`] both run, so
/// what a pointer is told is an axis's title, labels and line is what was drawn.
///
/// `outer` is the whole plot's layout, and `frames` gives the frames along each
/// edge of it with their ticks: one for a plot drawn whole, and a row or a
/// column of panels for one split into small multiples. `y_labels` keeps the box
/// of each y tick label.
pub(super) fn draw_axes(
    scene: &mut Scene,
    outer: &ChartLayout,
    scales: &ScaleSet,
    frame: &FrameOptions<'_>,
    implicit: ImplicitChrome,
    frames: &dyn Fn(FrameEdge) -> Vec<(ChartLayout, Vec<Tick>)>,
    y_labels: Option<&LabelBoxes>,
) -> PlotAxes {
    let x = scales
        .get(Channel::X)
        .filter(|_| implicit.x_axis)
        .and_then(|scale| {
            OwnAxis {
                settings: &frame.axes.x,
                scale,
                scales,
                outer,
                bounds: frame.between_heading_and_notice(outer),
                title: frame.titles.x.as_deref(),
                reserves: axis_count_reserves(scale, frame.rows_past.x, true),
                across: true,
                label_boxes: None,
            }
            .draw(scene, frames)
        });
    let y = scales
        .get(Channel::Y)
        .filter(|_| implicit.y_axis)
        .and_then(|scale| {
            let (top, foot) = y_title_bounds(outer, frame, x.as_ref().and_then(|a| a.title));
            OwnAxis {
                settings: &frame.axes.y,
                scale,
                scales,
                outer,
                bounds: Rect::new(0.0, top, outer.width, foot),
                title: frame.titles.y.as_deref(),
                reserves: axis_count_reserves(scale, frame.rows_past.y, false),
                across: false,
                label_boxes: y_labels,
            }
            .draw(scene, frames)
        });
    PlotAxes { x, y }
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

/// The frame of a plot drawn whole, with the ticks of the axis along `edge`.
pub(super) fn whole_frame(
    layout: &ChartLayout,
    scales: &ScaleSet,
    frame: &FrameOptions<'_>,
    edge: FrameEdge,
) -> Vec<(ChartLayout, Vec<Tick>)> {
    let channel = match edge {
        FrameEdge::Top | FrameEdge::Bottom => Channel::X,
        FrameEdge::Left | FrameEdge::Right => Channel::Y,
    };
    vec![(*layout, frame.ticks(scales, channel))]
}

/// **Where each part of a plot's axes is**, for the shell to aim a pointer at.
///
/// The extents are those of the axes [`build_multi_mark_scene_pinned`](super::build_multi_mark_scene_pinned)
/// draws from the same `entries`, `titles`, `axes` and `scales`: this runs the
/// routine that draws them into a scene it throws away, so a label the draw
/// thins, nudges, rotates or drops is reported as drawn. A plot that draws no
/// frame (a geo mark) draws no axis and reports none, and so does a plot with no
/// scale on a channel. An axis on both sides reports the one with its title.
///
/// The rects are in the plot's own scene, the tile's top-left corner at the
/// origin.
#[must_use]
pub fn plot_axis_targets(
    entries: &[&ChartData<'_>],
    titles: &ResolvedTitles,
    axes: &AxesSettings,
    scales: &ScaleSet,
) -> PlotAxes {
    plot_axis_parts_with_rows_past(entries, titles, axes, scales, PastEnds::default()).axes
}

/// Where a plot's axes put their parts, down to each tick label of its y axis.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AxisParts {
    /// The parts of each axis a pointer can land on.
    pub axes: PlotAxes,
    /// The text and the box of each y tick label drawn, on both sides of a plot
    /// whose y axis is on both.
    pub y_labels: Vec<(String, Rect)>,
}

/// [`plot_axis_targets`] with the plot's out-of-range row counts, so an axis
/// title truncated or shifted to share its row with counts reports the rect it
/// was actually drawn in, and with the boxes of the y tick labels.
#[must_use]
pub fn plot_axis_parts_with_rows_past(
    entries: &[&ChartData<'_>],
    titles: &ResolvedTitles,
    axes: &AxesSettings,
    scales: &ScaleSet,
    rows_past: PastEnds,
) -> AxisParts {
    let Some(first) = entries.first() else {
        return AxisParts::default();
    };
    if entries
        .iter()
        .any(|e| e.renderer.suppresses_frame(e.channel_map))
    {
        return AxisParts::default();
    }
    let frame = FrameOptions {
        draw_inline_legend: false,
        titles,
        axes,
        tick_counts: axes.tick_counts(),
        clip: None,
        rows_past,
        has_sample_notice: entries.iter().any(|e| e.sample.is_some()),
        strip_chrome: false,
    };
    let y_labels = LabelBoxes::default();
    let axes = draw_axes(
        &mut Scene::new(),
        &first.layout,
        scales,
        &frame,
        implicit_chrome(entries, axes, None),
        &|edge| whole_frame(&first.layout, scales, &frame, edge),
        Some(&y_labels),
    );
    AxisParts {
        axes,
        y_labels: y_labels.into_inner(),
    }
}

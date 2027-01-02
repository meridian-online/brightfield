//! Draws the names beside a plot's small charts, their title and the lines at
//! their middles, as the plot's `fx` and `fy` settings ask.
//!
//! Names whose ticks, padding and turn are left alone are drawn as they were
//! before those settings were read. Moved ones are drawn by the routine an
//! `axisFx` or `axisFy` mark is drawn by.

use std::sync::Arc;

use arrow::datatypes::Schema;
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{FacetSideSettings, FrameEdge};
use kurbo::Rect;
use vello::Scene;

use crate::axis::{ellipsize, Tick};
use crate::channel::{AxisMarkConfig, AxisMarkKind, AxisMarkOptions, ChannelMap};
use crate::facet::{as_drawn, name_room, FacetGrid, NameLine, NAME_GAP};
use crate::ink::ChartInk;
use crate::mark::{
    facet_ticks, render_axis_geometry, render_facet_grid_mark, AxisDrawing, AxisLook, AxisOwner,
    AxisPlace,
};
use crate::scale::ScaleSet;
use crate::text::{draw_text, measure_width, TextAnchor, LABEL_SIZE};

/// Draw the lines `fxGrid` and `fyGrid` ask for, one through the middle of each
/// column and row of panels.
pub(super) fn draw_facet_grids(scene: &mut Scene, grid: &FacetGrid, scales: &ScaleSet) {
    let batch = RecordBatch::new_empty(Arc::new(Schema::empty()));
    for (settings, kind) in [
        (&grid.settings().x, AxisMarkKind::GridFx),
        (&grid.settings().y, AxisMarkKind::GridFy),
    ] {
        if !settings.draws_grid() {
            continue;
        }
        let mut channel_map = ChannelMap::new();
        channel_map.set_axis_mark(AxisMarkConfig {
            kind,
            options: AxisMarkOptions {
                axis: settings.axis.clone(),
                ..AxisMarkOptions::default()
            },
        });
        render_facet_grid_mark(scene, grid, &channel_map, &batch, scales, kind, None);
    }
}

/// Draw each column's name and each row's, on the sides they stand, where
/// `shown` says the plot draws them. `bounds` is what a title stands inside: the
/// chart, less its heading and any note at its foot.
pub(super) fn draw_names(
    scene: &mut Scene,
    grid: &FacetGrid,
    shown: (bool, bool),
    bounds: Rect,
    ink: ChartInk,
) {
    let batch = RecordBatch::new_empty(Arc::new(Schema::empty()));
    let places = grid.name_places();
    let sides = [
        (shown.0, &grid.settings().x, &places.across, true),
        (shown.1, &grid.settings().y, &places.down, false),
    ];
    for (shown, settings, lines, across) in sides {
        let names = if across {
            grid.column_names()
        } else {
            grid.row_names()
        };
        // `facetLabel` titles the side the plot is split along, and no other.
        if !shown || names.is_empty() {
            continue;
        }
        let kind = if across {
            AxisMarkKind::AxisFx
        } else {
            AxisMarkKind::AxisFy
        };
        let ticks = facet_ticks(grid, kind, &batch, &settings.axis, None);
        for line in lines {
            let side = Side {
                grid,
                settings,
                line,
                ticks: &ticks,
                bounds,
                ink,
            };
            if settings.axis.moves_ticks() {
                side.draw_moved(scene, &batch);
            } else {
                side.draw_plain(scene);
            }
            if line.titled {
                side.draw_title(scene, &batch);
            }
        }
    }
}

/// The names along one edge of the panels.
struct Side<'a> {
    grid: &'a FacetGrid,
    settings: &'a FacetSideSettings,
    line: &'a NameLine,
    ticks: &'a [Tick],
    bounds: Rect,
    ink: ChartInk,
}

impl Side<'_> {
    fn across(&self) -> bool {
        matches!(self.line.edge, FrameEdge::Top | FrameEdge::Bottom)
    }

    /// The frame round every panel, moved out past the axis drawn at this edge.
    fn frame(&self) -> Rect {
        let (columns, rows) = self.grid.drawn();
        let frame = self
            .grid
            .panel_rect(0, 0)
            .union(self.grid.panel_rect(columns - 1, rows - 1));
        let clear = self.line.clear;
        match self.line.edge {
            FrameEdge::Top => Rect {
                y0: frame.y0 - clear,
                ..frame
            },
            FrameEdge::Bottom => Rect {
                y1: frame.y1 + clear,
                ..frame
            },
            FrameEdge::Left => Rect {
                x0: frame.x0 - clear,
                ..frame
            },
            FrameEdge::Right => Rect {
                x1: frame.x1 + clear,
                ..frame
            },
        }
    }

    /// The room along the panels one name has.
    fn along(&self) -> f64 {
        let (panel, gap) = (self.grid.panel_rect(0, 0), self.grid.gap());
        if self.across() {
            panel.width() + gap.0 - 4.0
        } else {
            panel.height() + gap.1 - 4.0
        }
    }

    /// Each name at the middle of its panels, cut short where it does not fit.
    fn draw_plain(&self, scene: &mut Scene) {
        let frame = self.frame();
        let outer = self.grid.outer();
        for tick in self.ticks {
            let middle = tick.position + f64::from(LABEL_SIZE) / 3.0;
            let (x, y, room, anchor) = match self.line.edge {
                FrameEdge::Top => (
                    tick.position,
                    frame.y0 - NAME_GAP,
                    self.along(),
                    TextAnchor::Middle,
                ),
                FrameEdge::Bottom => (
                    tick.position,
                    frame.y1 + f64::from(LABEL_SIZE) + 4.0,
                    self.along(),
                    TextAnchor::Middle,
                ),
                FrameEdge::Left => {
                    let right = frame.x0 - NAME_GAP;
                    (right, middle, right - 2.0, TextAnchor::End)
                }
                FrameEdge::Right => {
                    let left = frame.x1 + NAME_GAP;
                    (left, middle, outer.width - left - 2.0, TextAnchor::Start)
                }
            };
            if let Some((name, _)) = ellipsize(&tick.label, room, |s| measure_width(s, LABEL_SIZE))
            {
                draw_text(scene, &name, x, y, LABEL_SIZE, self.ink.title, anchor);
            }
        }
    }

    /// The names, their tick marks and their turn as an axis draws them.
    fn draw_moved(&self, scene: &mut Scene, batch: &RecordBatch) {
        // The share a turned name is cut to is of the height the margins were
        // worked out for.
        let extent = if self.across() {
            self.grid.settings().declared.1
        } else {
            self.grid.outer().width
        };
        let room = name_room(self.settings, self.across(), extent, self.along());
        let ticks: Vec<Tick> = self
            .ticks
            .iter()
            .map(|tick| Tick {
                label: ellipsize(&tick.label, room, |s| measure_width(s, LABEL_SIZE))
                    .map_or_else(String::new, |(name, _)| name),
                ..tick.clone()
            })
            .collect();
        self.draw(scene, batch, AxisOwner::FacetMark, &ticks, None);
    }

    fn draw_title(&self, scene: &mut Scene, batch: &RecordBatch) {
        // Placed as the title of a plot's own axis is, in the band the margins
        // keep for it outside the names.
        self.draw(scene, batch, AxisOwner::Plot, &[], self.settings.title());
    }

    fn draw(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        owner: AxisOwner,
        ticks: &[Tick],
        title: Option<&str>,
    ) {
        let options = AxisMarkOptions {
            axis: as_drawn(&self.settings.axis),
            ..AxisMarkOptions::default()
        };
        // The band outside the names is the plot's own axis's title's.
        let beyond = self.line.beyond;
        let mut outer = self.bounds;
        match self.line.edge {
            FrameEdge::Top => outer.y0 += beyond,
            FrameEdge::Bottom => outer.y1 -= beyond,
            FrameEdge::Left => outer.x0 += beyond,
            FrameEdge::Right => outer.x1 -= beyond,
        }
        render_axis_geometry(
            scene,
            &AxisDrawing {
                place: AxisPlace {
                    edge: self.line.edge,
                    frame: self.frame(),
                    outer,
                    settings: &options.axis,
                    default_tick_size: 0.0,
                },
                look: AxisLook {
                    options: &options,
                    channel_map: &ChannelMap::new(),
                    batch,
                    ink: self.ink,
                },
                owner,
                scale: None,
                ticks,
                draws_ticks: !ticks.is_empty(),
                title,
                titled: false,
                title_reserves: (0.0, 0.0),
                tile_width: self.grid.outer().width,
                label_boxes: None,
            },
        );
    }
}

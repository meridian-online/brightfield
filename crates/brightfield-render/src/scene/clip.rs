//! What each layer of a plot is held inside: the frame, the whole tile or the
//! outline of a globe.

use brightfield_spec::layout::PlotClip;
use kurbo::{Affine, BezPath, Rect, Shape};
use peniko::Fill;
use vello::Scene;

use super::{plot_area_rect, ChartData};
use crate::layout::ChartLayout;
use crate::mark::sphere_path;
use crate::scale::ScaleSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HeldIn {
    Tile,
    Frame,
    Globe,
}

/// The clip a plot's layers are drawn through, one layer after another. Two
/// layers held alike share one clip.
pub(super) struct Clips {
    tile: Rect,
    frame: Rect,
    globe: Option<BezPath>,
    asked: Option<PlotClip>,
    active: Option<HeldIn>,
}

/// Whether `clip: sphere` has a globe to hold the marks inside: the plot draws a
/// map whose projection has an outline.
#[must_use]
pub fn sphere_clip_applies(scales: &ScaleSet) -> bool {
    sphere_path(scales).is_some()
}

impl Clips {
    pub fn new(
        layout: &ChartLayout,
        scales: &ScaleSet,
        asked: Option<PlotClip>,
        entries: &[&ChartData<'_>],
    ) -> Self {
        let sphere = |clip| clip == Some(PlotClip::Sphere);
        let round = sphere(asked) || entries.iter().any(|e| sphere(e.channel_map.style().clip));
        Self {
            tile: Rect::new(0.0, 0.0, layout.width, layout.height),
            frame: plot_area_rect(layout),
            globe: round.then(|| sphere_path(scales)).flatten(),
            asked,
            active: None,
        }
    }

    /// What `entry` is held inside: what its own `clip` says, or else the plot's.
    /// Without either, an axis and a frame are drawn on the edge and
    /// are held by the tile alone. A plot that says nothing holds its marks
    /// inside its frame, all but the ones placed from the frame, which may be
    /// moved out into the margin.
    pub fn of(&self, entry: &ChartData<'_>) -> HeldIn {
        match entry.channel_map.style().clip {
            Some(PlotClip::Off) => return HeldIn::Tile,
            Some(PlotClip::Frame) => return HeldIn::Frame,
            Some(PlotClip::Sphere) if self.globe.is_some() => return HeldIn::Globe,
            _ => {}
        }
        if !entry.renderer.clips_to_plot() {
            return HeldIn::Tile;
        }
        match self.asked {
            Some(PlotClip::Off) => HeldIn::Tile,
            Some(PlotClip::Frame) => HeldIn::Frame,
            Some(PlotClip::Sphere) if self.globe.is_some() => HeldIn::Globe,
            _ if entry.channel_map.frame_anchor().is_some() => HeldIn::Tile,
            _ => HeldIn::Frame,
        }
    }

    /// Draw what follows inside `held`.
    pub fn hold(&mut self, scene: &mut Scene, held: HeldIn) {
        if self.active == Some(held) {
            return;
        }
        self.end(scene);
        match (held, &self.globe) {
            (HeldIn::Globe, Some(globe)) => push(scene, globe),
            (HeldIn::Tile, _) => push(scene, &self.tile),
            _ => push(scene, &self.frame),
        }
        self.active = Some(held);
    }

    /// Close the clip last held to.
    pub fn end(&mut self, scene: &mut Scene) {
        if self.active.take().is_some() {
            scene.pop_layer();
        }
    }
}

fn push(scene: &mut Scene, shape: &impl Shape) {
    scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, shape);
}

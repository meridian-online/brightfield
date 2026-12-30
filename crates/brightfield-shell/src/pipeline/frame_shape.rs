//! The frame a plot's own settings give it: the axis titles it keeps, the
//! margins it starts from and the shape an aspect ratio asks for.

use brightfield_render::axis::x_axis_bottom_floor;
use brightfield_render::facet::FacetGrid;
use brightfield_render::layout::{ChartLayout, Margins};
use brightfield_render::scale::ScaleSet;
use brightfield_render::scene::{axes_drawn, shaped_to_aspect, ChartData};
use brightfield_render::title::ResolvedTitles;
use brightfield_spec::ast::PlotNode;
use brightfield_spec::layout::{
    margins_beside, read_axes_settings, resolve_aspect_ratio_in, resolve_plot_clip_in,
    resolve_plot_margins_in, AxesSettings, FrameEdge, PlotClip, SideMargins,
};
use brightfield_spec::Spec;

/// The settings of a plot's frame, read from the spec being composed so a param
/// that holds one is read as it stands now.
#[derive(Default)]
pub(super) struct FrameShape {
    pub axes: AxesSettings,
    pub clip: Option<PlotClip>,
    aspect: Option<f64>,
    declared: SideMargins,
}

impl FrameShape {
    /// The settings `node` writes for the plot `layers` draw. A map has no axis,
    /// so nothing its axis settings ask for moves its frame.
    pub fn of(node: Option<&PlotNode>, spec: &Spec, layers: &[ChartData<'_>]) -> Self {
        let map = layers.iter().any(|d| d.channel_map.projection().is_some());
        node.map(|node| Self {
            axes: if map {
                AxesSettings::default()
            } else {
                read_axes_settings(node, &spec.params)
            },
            clip: resolve_plot_clip_in(node, &spec.params),
            aspect: resolve_aspect_ratio_in(node, &spec.params),
            declared: resolve_plot_margins_in(node, &spec.params),
        })
        .unwrap_or_default()
    }

    /// `titles` without that of an axis that is not drawn.
    pub fn titles(&self, titles: ResolvedTitles, layers: &[&ChartData<'_>]) -> ResolvedTitles {
        let (x, y) = axes_drawn(layers, &self.axes);
        ResolvedTitles {
            x: titles.x.filter(|_| x),
            y: titles.y.filter(|_| y),
            plot: titles.plot,
        }
    }

    /// The margins before any title or notice takes its band: the room each axis
    /// needs on the side it stands, with what the file declared over it.
    pub fn margins(&self) -> Margins {
        Margins::from(margins_beside(&self.axes)).with_declared(self.declared)
    }

    /// The height an x axis above the plot needs, its title's band with it: 0
    /// for a plot whose x axis stands below it alone.
    pub fn axis_above(&self, titled: bool) -> f64 {
        let edges = self.axes.x.edges(FrameEdge::Bottom);
        if !edges.contains(&FrameEdge::Top) {
            return 0.0;
        }
        x_axis_bottom_floor(titled && edges.len() == 1, false) + self.axes.x.reach()
    }

    /// `layout` in the shape the plot's `aspectRatio` asks for over `scales`, or
    /// `None` where it is not written or its scales cannot be compared. `grid` is
    /// the plot's small charts, the first of which `scales` place.
    pub fn shaped(
        &self,
        layout: &ChartLayout,
        grid: Option<&FacetGrid>,
        scales: &ScaleSet,
    ) -> Option<ChartLayout> {
        let panel = grid.map_or(*layout, |grid| grid.panel_layout(0, 0));
        shaped_to_aspect(layout, &panel, scales, self.aspect?)
    }

    pub fn has_aspect(&self) -> bool {
        self.aspect.is_some()
    }
}

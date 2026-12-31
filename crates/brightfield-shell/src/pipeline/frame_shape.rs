//! The frame a plot's own settings give it: the axis titles it keeps, the
//! margins it starts from and the shape an aspect ratio asks for.

use brightfield_render::axis::x_axis_bottom_floor;
use brightfield_render::channel::AxisMarkKind;
use brightfield_render::facet::FacetGrid;
use brightfield_render::layout::{ChartLayout, Margins};
use brightfield_render::sample_notice::NOTICE_BAND;
use brightfield_render::scale::ScaleSet;
use brightfield_render::scene::{axes_drawn, shaped_to_aspect, ChartData};
use brightfield_render::title::ResolvedTitles;
use brightfield_spec::ast::PlotNode;
use brightfield_spec::layout::{
    margins_beside, read_axes_settings, resolve_aspect_ratio_in, resolve_plot_clip_in,
    resolve_plot_margins_in, AxesSettings, AxisSettings, FrameEdge, PlotClip, SideMargins,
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
    /// Whether an `axisX` mark draws an x axis.
    x_marked: bool,
}

/// `axis` without what places its parts, where a mark draws it in the plot's
/// stead with options of its own: the frame keeps no room for a part not drawn.
/// Its ticks, their format and its gridlines are still the plot's.
fn left_to_a_mark(axis: AxisSettings, marked: bool) -> AxisSettings {
    if !marked || axis.side.is_some() {
        return axis;
    }
    AxisSettings {
        tick_size: None,
        tick_padding: None,
        tick_rotate: None,
        line: None,
        label_anchor: None,
        label_arrow: None,
        label_offset: None,
        ..axis
    }
}

impl FrameShape {
    /// The settings `node` writes for the plot `layers` draw. A map has no axis,
    /// so nothing its axis settings ask for moves its frame.
    pub fn of(node: Option<&PlotNode>, spec: &Spec, layers: &[ChartData<'_>]) -> Self {
        let map = layers.iter().any(|d| d.channel_map.projection().is_some());
        let marked = |kind: AxisMarkKind| {
            let is_kind =
                |d: &ChartData<'_>| d.channel_map.axis_mark().map(|m| m.kind) == Some(kind);
            layers.iter().any(is_kind)
        };
        let (x_marked, y_marked) = (marked(AxisMarkKind::AxisX), marked(AxisMarkKind::AxisY));
        node.map(|node| Self {
            axes: if map {
                AxesSettings::default()
            } else {
                let axes = read_axes_settings(node, &spec.params);
                AxesSettings {
                    x: left_to_a_mark(axes.x, x_marked),
                    y: left_to_a_mark(axes.y, y_marked),
                }
            },
            clip: resolve_plot_clip_in(node, &spec.params),
            aspect: resolve_aspect_ratio_in(node, &spec.params),
            declared: resolve_plot_margins_in(node, &spec.params),
            x_marked,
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

    /// The height needed above the plot under any heading: by an x axis there
    /// with its title's band, and by the `names` of small charts, whose height
    /// has the axis between them and the panels in it.
    pub fn above(&self, titled: bool, names: f64) -> f64 {
        let edges = self.axes.x.edges(FrameEdge::Bottom);
        if !edges.contains(&FrameEdge::Top) {
            return names;
        }
        let axis = x_axis_bottom_floor(titled && edges.len() == 1, false) + self.axes.x.reach();
        names.max(axis)
    }

    /// The height needed below the plot: by an x axis there, by the row its
    /// title and the counts of rows past its ends share when `row` says one is
    /// drawn, by the `names` of small charts and by the sampling notice.
    pub fn below(&self, row: bool, names: f64, sampled: bool) -> f64 {
        let edges = self.axes.x.edges(FrameEdge::Bottom);
        let axis = if edges.contains(&FrameEdge::Bottom) {
            x_axis_bottom_floor(row, false) + self.axes.x.reach()
        } else if row || self.x_marked {
            x_axis_bottom_floor(row, false)
        } else {
            0.0
        };
        axis.max(names) + if sampled { NOTICE_BAND } else { 0.0 }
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

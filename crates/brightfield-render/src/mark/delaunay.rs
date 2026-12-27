//! The marks drawn from a triangulation of their points: `voronoi`,
//! `voronoiMesh`, `delaunayMesh`, `delaunayLink` and `hull`.

use arrow::record_batch::RecordBatch;
use kurbo::{Affine, BezPath};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::delaunay::{Delaunay, Voronoi};
use crate::scale::ScaleSet;

use super::specialist::{frame, groups, places, Colouring, Defaults, Ink, RowShape};
use super::{HighlightState, MarkRenderer};

/// Which shape is drawn from the triangulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelaunayKind {
    /// Each point's cell.
    Voronoi,
    /// The lines between the cells.
    VoronoiMesh,
    /// The triangles' edges as one path.
    DelaunayMesh,
    /// Each edge of the triangles on its own.
    DelaunayLink,
    /// The convex hull.
    Hull,
}

/// Draws one diagram for each `z` group of the points.
///
/// A mesh and a hull are one path for each group, painted in the ink of the
/// group's first row; a link is painted in that of the point it ends at.
pub struct DelaunayRenderer {
    /// The shape drawn.
    pub kind: DelaunayKind,
    /// The plot's colours.
    pub colouring: Colouring,
}

impl DelaunayRenderer {
    fn defaults(&self) -> Defaults {
        let mesh = matches!(
            self.kind,
            DelaunayKind::VoronoiMesh | DelaunayKind::DelaunayMesh
        );
        Defaults {
            fill: (!mesh).then_some(false),
            stroke: true,
            round: false,
            stroke_width: if self.kind == DelaunayKind::Hull {
                1.5
            } else {
                1.0
            },
            fill_opacity: 1.0,
            stroke_opacity: if mesh { 0.2 } else { 1.0 },
        }
    }
}

impl MarkRenderer for DelaunayRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        Colouring::RAMPS
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        self.colouring
            .augment(scales, batch, channel_map, x_range, y_range);
    }

    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        channel_map.projection().is_some()
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let ink = Ink::of(batch, channel_map, scales, highlight, &self.defaults());
        for shape in net_shapes(self.kind, batch, channel_map, scales) {
            ink.paint(scene, &shape.path, shape.at, shape.row);
        }
    }
}

/// What a mark of `kind` draws: a cell or a link for each row, and for a mesh or
/// a hull one shape for each group, which carries the group's first row.
pub(super) fn net_shapes(
    kind: DelaunayKind,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<RowShape> {
    let Some(frame) = frame(scales) else {
        return Vec::new();
    };
    let z = channel_map.specialist().text("z").or_else(|| {
        // Only a hull groups by its colour when no `z` is written.
        (kind == DelaunayKind::Hull)
            .then(|| {
                channel_map
                    .get(Channel::Fill)
                    .or_else(|| channel_map.get(Channel::Stroke))
            })
            .flatten()
    });
    let places = places(batch, channel_map, scales);
    let mut drawn = Vec::new();
    for rows in groups(batch, z, &places) {
        let points: Vec<(f64, f64)> = rows.iter().filter_map(|&i| places[i]).collect();
        let delaunay = Delaunay::new(points.clone());
        let mut add = |path: BezPath, row: usize| {
            drawn.push(RowShape {
                row,
                path,
                at: Affine::IDENTITY,
            });
        };
        match kind {
            DelaunayKind::Voronoi => {
                let voronoi = Voronoi::new(&delaunay, frame);
                for (i, &row) in rows.iter().enumerate() {
                    if let Some(cell) = voronoi.cell(i) {
                        add(cell, row);
                    }
                }
            }
            DelaunayKind::VoronoiMesh => add(Voronoi::new(&delaunay, frame).mesh(), rows[0]),
            DelaunayKind::DelaunayMesh => add(delaunay.mesh(), rows[0]),
            DelaunayKind::Hull => add(delaunay.hull_path(), rows[0]),
            DelaunayKind::DelaunayLink => {
                for (from, to) in delaunay.links() {
                    let mut link = BezPath::new();
                    link.move_to(points[from]);
                    link.line_to(points[to]);
                    add(link, rows[to]);
                }
            }
        }
    }
    drawn
}

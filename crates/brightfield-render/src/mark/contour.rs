//! Contour mark renderer (`contour` iso-lines over the shared KDE grid).

use arrow::record_batch::RecordBatch;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{ScaleSet, SequentialScheme};

use super::density::KdeGrid;
use super::density::{build_kde_grid_with_steps, grid_cells, kde_cell_steps};
use super::grid_field::{
    by_density, draw_levels, fit_level_ramp, frame_size, levels_of, pixel_fields, pixel_grids,
    Field,
};
use super::grid_order::shown_groups;
use super::pixel_grid::{fit_axes, fit_group_ramp, is_grid};
use super::tip_rows::TipCell;
use super::{HighlightState, MarkRenderer, LINE_STROKE_WIDTH};

/// Default iso-level count when the mark declares no `thresholds` (Mosaic's
/// d3-contour-backed fixtures default to ~10 levels).
const DEFAULT_CONTOUR_LEVELS: usize = 10;

/// Renders density iso-lines: marching squares over the same
/// `build_kde_grid` field the heatmap shades, at N evenly-spaced levels
/// (density marks).
///
/// `thresholds` here is the ISO-LEVEL COUNT (Mosaic semantics) — the lowerer
/// registration shields it from the density lowerer's bin-count read, so it
/// never changes the SQL; `bins` still sizes the grid. `bandwidth` overrides
/// Silverman like the heatmap.
///
/// A `fill` or a `stroke` of `density` colours each level along the plot's ramp,
/// and one that names a column draws the levels of each of its groups. A file
/// that sizes its cells in pixels is drawn from the grid Mosaic counts, at
/// Mosaic's levels.
#[derive(Debug, Clone, Copy, Default)]
pub struct ContourRenderer {
    /// Number of iso-levels (`thresholds:` attr); `DEFAULT_CONTOUR_LEVELS`
    /// when absent.
    pub thresholds: Option<usize>,
    /// Explicit KDE bandwidth in data units (both axes); Silverman per axis
    /// when absent.
    pub bandwidth: Option<f64>,
    /// The colours of the levels, for a contour coloured by its density.
    pub scheme: SequentialScheme,
}

impl ContourRenderer {
    /// The hundred-cell field of a contour that sizes no cells, and its levels.
    fn smoothed(
        &self,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
    ) -> Option<(KdeGrid, Vec<f64>)> {
        let (x_col, y_col) = (channel_map.get(Channel::X)?, channel_map.get(Channel::Y)?);
        let cell_steps = kde_cell_steps(channel_map, scales);
        let grid = build_kde_grid_with_steps(batch, x_col, y_col, self.bandwidth, cell_steps)?;
        let written = channel_map.style().thresholds.map(|count| count as usize);
        let levels = crate::contour::iso_levels(
            grid.max_density,
            written
                .or(self.thresholds)
                .unwrap_or(DEFAULT_CONTOUR_LEVELS),
        );
        Some((grid, levels))
    }
}

/// The cells inside the lowest line of a contour, for a readout.
pub(super) fn contour_cells(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<TipCell>> {
    let bandwidth = channel_map.specialist().number("bandwidth");
    let cells = grid_cells(batch, channel_map, scales, 0.0, bandwidth)?;
    let most = cells.iter().map(|cell| cell.density).fold(0.0, f64::max);
    let lines = channel_map
        .style()
        .thresholds
        .unwrap_or(DEFAULT_CONTOUR_LEVELS as f64);
    let shown = shown_groups(batch, channel_map);
    let inside = |cell: &TipCell| {
        cell.density > 0.0
            && cell.density >= most / lines
            && shown.as_ref().is_none_or(|shown| shown[cell.row])
    };
    Some(cells.into_iter().filter(inside).collect())
}

impl MarkRenderer for ContourRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        &[Channel::Fill, Channel::Stroke]
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let paint = Paint::of(channel_map, batch, kurbo::Stroke::new(LINE_STROKE_WIDTH));
        if is_grid(batch) {
            let Some(frame) = frame_size(scales) else {
                return;
            };
            let grids = pixel_grids(batch, channel_map, frame);
            let levels = levels_of(&grids, channel_map);
            let fields = pixel_fields(&grids, batch, scales, 0.0, 0.5);
            draw_levels(scene, &paint, batch, channel_map, scales, &fields, &levels);
            return;
        }
        let (Some(x_scale), Some(y_scale)) = (scales.get(Channel::X), scales.get(Channel::Y))
        else {
            return;
        };
        let Some((grid, levels)) = self.smoothed(batch, channel_map, scales) else {
            return;
        };
        let ends = |centres: &[f64], step: f64| {
            let (lo, hi) = (centres[0], centres[centres.len() - 1]);
            [lo - step / 2.0, hi + step / 2.0]
        };
        let ([left, right], [low, high]) = (
            ends(&grid.x_centres, grid.dx),
            ends(&grid.y_centres, grid.dy),
        );
        let field = Field {
            row: 0,
            values: &grid.density,
            xs: grid.x_centres,
            ys: grid.y_centres,
            edges: [left, right, low, high],
            scales: Some((x_scale, y_scale)),
        };
        draw_levels(scene, &paint, batch, channel_map, scales, &[field], &levels);
    }

    /// Run the axes over a grid of pixel-sized cells, and the ramp of a contour
    /// coloured by its density over its levels.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        let channels = self.ramp_channels();
        fit_group_ramp(scales, batch, channel_map, channels, self.scheme);
        let on_grid = is_grid(batch);
        if on_grid {
            fit_axes(scales, batch, channel_map, x_range, y_range);
        }
        if !by_density(channel_map, Channel::Fill) && !by_density(channel_map, Channel::Stroke) {
            return;
        }
        let levels = if on_grid {
            let frame = ((x_range.1 - x_range.0).abs(), (y_range.1 - y_range.0).abs());
            let grids = pixel_grids(batch, channel_map, frame);
            let levels = levels_of(&grids, channel_map);
            channel_map.specialist().held().keep(batch, frame, grids);
            levels
        } else {
            self.smoothed(batch, channel_map, scales)
                .map(|(_, levels)| levels)
                .unwrap_or_default()
        };
        fit_level_ramp(scales, channel_map, &levels, self.scheme);
    }
}

#[cfg(test)]
mod tests {
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::infer_scales;

    use super::super::count_scene_paths;
    use super::super::density::build_kde_grid;
    use super::super::heatmap::tests::heatmap_batch;
    use super::{ContourRenderer, MarkRenderer};

    // the renderer strokes one path per chained iso-line, and the
    // `thresholds` attr drives the LEVEL count — 5 levels stroke strictly more
    // iso-lines than 2 over the same grid, and the stroked path count equals a
    // replay of contour_polylines over the same shared KDE grid at the same
    // levels (the SQL-side half of the shield lives in brightfield-sql's
    // regression test).
    #[test]
    fn contour_iso_line_count_follows_thresholds() {
        let batch = heatmap_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let paths_at = |thresholds: usize| {
            let renderer = ContourRenderer {
                thresholds: Some(thresholds),
                ..ContourRenderer::default()
            };
            let mut scene = Scene::new();
            renderer.render(&mut scene, &batch, &cm, &scales, None);
            count_scene_paths(&scene)
        };

        // Expected per-level line counts, replayed over the same grid.
        let grid = build_kde_grid(&batch, "x_bin", "y_bin", None).expect("grid builds");
        let expected_at = |thresholds: usize| -> usize {
            crate::contour::iso_levels(grid.max_density, thresholds)
                .iter()
                .map(|level| {
                    crate::contour::contour_polylines(
                        &grid.density,
                        grid.rows(),
                        grid.cols(),
                        &grid.x_centres,
                        &grid.y_centres,
                        *level,
                    )
                    .len()
                })
                .sum()
        };

        let (two, five) = (paths_at(2), paths_at(5));
        assert_eq!(two, expected_at(2), "one stroked path per chained iso-line");
        assert_eq!(
            five,
            expected_at(5),
            "one stroked path per chained iso-line"
        );
        assert!(
            five > two && two >= 2,
            "thresholds drives the iso-line count ({two} at 2 vs {five} at 5)"
        );
    }
}

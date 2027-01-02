//! 1D and 2D density mark renderers and shared KDE grid.

use arrow::record_batch::RecordBatch;
use kurbo::{BezPath, Circle, Rect};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::ink::ChartInk;
use crate::kde::{kde_1d_weighted, kde_2d, silverman_1d_weighted, silverman_2d_per_axis_weighted};
use crate::paint::Paint;
use crate::scale::{density_radius_scale, merge_cell_extent, Scale, ScaleSet, SequentialScheme};

use super::density_curve::{curves, fit_height, in_pixels};
use super::grid_field::{by_density, draw_points, frame_size, pixel_fields, pixel_grids, Field};
use super::grid_order::{arranged, GridCell};
use super::outline::outline_stroke;
use super::pixel_grid::{fit_axes, fit_group_ramp, is_grid};
use super::raster::bin_step;
use super::tip_rows::TipCell;
use super::{column_as_f64, HighlightState, MarkRenderer, DENSITY_COUNT_COL, DOT_RADIUS};

/// The colours a density is filled and outlined with. One that names a stroke
/// and no fill is an outline, and a column names no colour here: the rows a
/// density draws are counts, and no longer carry it.
fn inks(channel_map: &ChannelMap, ink: ChartInk) -> (Option<Color>, Option<Color>) {
    let shown = |colour: &Color| colour.components[3] > 0.0;
    let stroke = channel_map.colour_in(Channel::Stroke, ink).filter(shown);
    let fill = match channel_map.colour_in(Channel::Fill, ink) {
        Some(colour) => Some(colour).filter(shown),
        None => stroke.is_none().then_some(ink.mark_default),
    };
    (fill, stroke)
}

/// Which axis the values of a 1D density are measured along. The curve rises
/// along the other, which is the one the mark is named for: `densityY` measures
/// x, and `densityX` measures y.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DensityAxis {
    /// Values along x, the curve rising along y.
    X,
    /// Values along y, the curve rising along x.
    Y,
}

/// Renders a 1D density curve from a pre-binned (centre, count) batch.
///
/// The lowerer produces a RecordBatch with two columns:
///   - the binned axis column, aliased to the channel column name — Float64 bin
///     centres in data units (only OCCUPIED buckets; a GROUP BY omits empties)
///   - a `count` column — Float64
///
/// At render time the (centre, count) pairs are treated as weighted samples; a
/// Gaussian KDE is evaluated over a fixed grid via `kde_1d_weighted` (robust to
/// the gapped, non-uniform centres a GROUP BY leaves behind), then drawn as a
/// filled path against a synthesised normalised density axis.
///
/// A file that writes `bandwidth`, `normalize`, `stack`, `offset` or `type`, or
/// that splits the mark by a column, is drawn Mosaic's curve instead: see
/// `density_curve`.
#[derive(Debug, Clone, Copy)]
pub struct Density1DRenderer {
    pub axis: DensityAxis,
    /// The colours of curves split by a number.
    pub scheme: SequentialScheme,
}

/// Read a 1D density mark's occupied `(centre, count)` pairs from `batch`,
/// sorted by centre — the weighted samples both `render` and `augment_scales`
/// build the KDE (and its extent) from. Counts come from the reserved
/// [`DENSITY_COUNT_COL`]. `None` when fewer than two distinct bins survive (too
/// few to form a curve).
fn density_1d_weighted_pairs(batch: &RecordBatch, bin_col: &str) -> Option<Vec<(f64, f64)>> {
    let bin_vals = column_as_f64(batch, bin_col)?;
    let count_vals = column_as_f64(batch, DENSITY_COUNT_COL)?;
    let mut pairs: Vec<(f64, f64)> = Vec::with_capacity(bin_vals.len());
    for (b, c) in bin_vals.into_iter().zip(count_vals) {
        if let (Some(b), Some(c)) = (b, c) {
            pairs.push((b, c.max(0.0)));
        }
    }
    pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if pairs.len() < 2 {
        None
    } else {
        Some(pairs)
    }
}

/// The curve of a 1D density that writes none of Mosaic's options: the places it
/// is worked out at, and its height at each as a share of its highest. `None`
/// for rows that make no curve.
fn plain_curve(pairs: &[(f64, f64)]) -> Option<(Vec<f64>, Vec<f64>)> {
    let bandwidth = silverman_1d_weighted(pairs);
    if bandwidth <= 0.0 {
        return None;
    }
    let lo = pairs.first().unwrap().0;
    let hi = pairs.last().unwrap().0;
    if hi <= lo {
        return None;
    }

    // Evaluate the KDE on a fixed uniform grid. A GROUP BY density query
    // returns only the OCCUPIED buckets, so the bin centres are gapped /
    // non-uniform whenever the data has gaps; summing the weighted kernel
    // directly (rather than convolving a histogram, which assumes a dense
    // uniform grid) is robust to that: see `kde_1d_weighted`. The grid
    // extends ±3σ past the data (matching the bin axis widened in
    // `augment_scales`) so the curve tapers to ~0 at the tails.
    let pad = DENSITY_TAIL_SIGMAS * bandwidth;
    let g_lo = lo - pad;
    let g_hi = hi + pad;
    const GRID: usize = 192;
    let grid: Vec<f64> = (0..GRID)
        .map(|i| g_lo + (g_hi - g_lo) * (i as f64) / ((GRID - 1) as f64))
        .collect();
    let density = kde_1d_weighted(pairs, bandwidth, &grid);

    let max_density = density.iter().cloned().fold(0.0_f64, f64::max);
    if max_density <= 0.0 {
        return None;
    }
    let heights = density.iter().map(|d| d / max_density).collect();
    Some((grid, heights))
}

/// The rows of a plain curve for a readout: its value and its height at each
/// place it is drawn at.
pub(super) fn plain_curve_rows(
    axis: DensityAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<(Vec<f64>, Vec<f64>)> {
    let channel = match axis {
        DensityAxis::X => Channel::X,
        DensityAxis::Y => Channel::Y,
    };
    plain_curve(&density_1d_weighted_pairs(
        batch,
        channel_map.get(channel)?,
    )?)
}

/// The cells a 2D density draws a point on, for a readout.
pub(super) fn density_cells(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<TipCell>> {
    let options = channel_map.specialist();
    let pad = options
        .number("pad")
        .unwrap_or_else(|| options.grid().map_or(0.0, |grid| grid.pad));
    let cells = grid_cells(batch, channel_map, scales, pad, None)?;
    let most = cells.iter().map(|cell| cell.density).fold(0.0, f64::max);
    let drawn = |(_, cell): &(usize, &TipCell)| cell.density / most > 0.01;
    // The place in `cells` stands for the grid, which the order does not ask for.
    let held = cells.iter().enumerate().filter(drawn);
    let held = held.map(|(field, cell)| GridCell {
        field,
        row: cell.row,
        place: cell.place,
        density: cell.density,
    });
    let shown = arranged(held.collect(), batch, channel_map);
    Some(shown.iter().map(|cell| cells[cell.field]).collect())
}

/// The cells of a 2D density's grids that hold anything, in pixels, whether it is counted into
/// cells sized in pixels, `pad` of them past the axis, or into a hundred each way.
pub(super) fn grid_cells(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
    pad: f64,
    bandwidth: Option<f64>,
) -> Option<Vec<TipCell>> {
    let mut found = Vec::new();
    let mut take = |row: usize, xs: &[f64], ys: &[f64], values: &[f64]| {
        let pitch = |places: &[f64]| match places {
            [first, second, ..] => (second - first).abs(),
            _ => 2.0 * DOT_RADIUS,
        };
        let size = (pitch(xs), pitch(ys));
        // Neither readout reads a cell with nothing in it, and most of the cells
        // of a split density are that.
        let held = values.iter().enumerate().filter(|(_, v)| **v > 0.0);
        for (at, density) in held {
            let centre = (xs[at % xs.len()], ys[at / xs.len()]);
            found.push(TipCell {
                row,
                place: (at % xs.len(), at / xs.len()),
                area: Rect::from_center_size(centre, size),
                density: *density,
            });
        }
    };
    if is_grid(batch) {
        let offset = if pad == 0.0 { 0.5 } else { 0.0 };
        let grids = pixel_grids(batch, channel_map, frame_size(scales)?);
        for field in pixel_fields(&grids, batch, scales, pad, offset) {
            take(field.row, &field.xs, &field.ys, field.values);
        }
        return Some(found);
    }
    let (x_col, y_col) = (channel_map.get(Channel::X)?, channel_map.get(Channel::Y)?);
    let steps = kde_cell_steps(channel_map, scales);
    let grid = build_kde_grid_with_steps(batch, x_col, y_col, bandwidth, steps)?;
    let place = |channel, centres: &[f64]| -> Option<Vec<f64>> {
        let scale = scales.get(channel)?;
        Some(centres.iter().map(|v| scale.map_f64(*v)).collect())
    };
    let xs = place(Channel::X, &grid.x_centres)?;
    let ys = place(Channel::Y, &grid.y_centres)?;
    take(0, &xs, &ys, &grid.density);
    Some(found)
}

/// KDE evaluation extends this many bandwidths past the data extremes — the
/// kernel's ±3σ truncation support — so the density curve tapers to ~0 at the
/// tails rather than dropping in a vertical cliff at the data min/max. `render`
/// pads the grid by this and `augment_scales` widens the bin axis to match.
const DENSITY_TAIL_SIGMAS: f64 = 3.0;

impl MarkRenderer for Density1DRenderer {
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
        if in_pixels(self.axis, batch, channel_map) {
            if let Some(made) = curves(self.axis, batch, channel_map, scales) {
                let scales = made.scales.as_ref().unwrap_or(scales);
                made.renderer
                    .render(scene, &made.rows, &made.channels, scales, None);
            }
            return;
        }
        // Bin column is the axis specified by the renderer; count is the
        // density-mapped channel.
        let (bin_channel, density_channel) = match self.axis {
            DensityAxis::X => (Channel::X, Channel::Y),
            DensityAxis::Y => (Channel::Y, Channel::X),
        };

        let bin_col = match channel_map.get(bin_channel) {
            Some(c) => c,
            None => return,
        };
        let bin_scale = match scales.get(bin_channel) {
            Some(s) => s,
            None => return,
        };
        let density_scale = match scales.get(density_channel) {
            Some(s) => s,
            None => return,
        };

        // (centre, count) pairs, sorted by centre, as WEIGHTED samples — never
        // un-bin to the full row count (a single bucket's count can be in the
        // millions, and render() runs on every scene build / reactive rebuild).
        let pairs = match density_1d_weighted_pairs(batch, bin_col) {
            Some(p) => p,
            None => return,
        };
        let Some((grid, heights)) = plain_curve(&pairs) else {
            return;
        };
        let (g_lo, g_hi) = (grid[0], grid[grid.len() - 1]);

        // Density 0 renders at the density-axis baseline; density max near the
        // far end of the axis range.
        let baseline_pixel = density_scale.range_start();
        let peak_pixel = density_scale.range_end();
        let pixel_height = peak_pixel - baseline_pixel;

        let mut path = BezPath::new();
        for (i, &centre) in grid.iter().enumerate() {
            let bin_pixel = bin_scale.map_f64(centre);
            let dens_pixel = baseline_pixel + heights[i] * pixel_height;
            let (px, py) = match self.axis {
                DensityAxis::X => (bin_pixel, dens_pixel),
                DensityAxis::Y => (dens_pixel, bin_pixel),
            };
            if i == 0 {
                path.move_to((px, py));
            } else {
                path.line_to((px, py));
            }
        }
        // Close back to the baseline at the padded ends (density ~0 there).
        let last_bin = bin_scale.map_f64(g_hi);
        let first_bin = bin_scale.map_f64(g_lo);
        match self.axis {
            DensityAxis::X => {
                path.line_to((last_bin, baseline_pixel));
                path.line_to((first_bin, baseline_pixel));
            }
            DensityAxis::Y => {
                path.line_to((baseline_pixel, last_bin));
                path.line_to((baseline_pixel, first_bin));
            }
        }
        path.close_path();

        let paint = Paint::of(channel_map, batch, outline_stroke());
        let (fill, stroke) = inks(channel_map, scales.ink());
        paint.draw(scene, 0, &path, fill, stroke);
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        let (bin_channel, bin_range, density_channel, density_range) = match self.axis {
            DensityAxis::X => (Channel::X, x_range, Channel::Y, y_range),
            DensityAxis::Y => (Channel::Y, y_range, Channel::X, x_range),
        };
        if in_pixels(self.axis, batch, channel_map) {
            let channels = self.ramp_channels();
            fit_group_ramp(scales, batch, channel_map, channels, self.scheme);
            fit_height(self.axis, scales, batch, channel_map, density_range);
            return;
        }

        // Widen the bin axis to the padded KDE domain (±3σ past the data,
        // matching `render`'s grid) so the tapered tails are on-plot rather than
        // clipped. Unions with the inferred [lo, hi] via merge_cell_extent, since
        // the bins may be times.
        if let Some(bin_col) = channel_map.get(bin_channel) {
            if let Some(pairs) = density_1d_weighted_pairs(batch, bin_col) {
                let bandwidth = silverman_1d_weighted(&pairs);
                let lo = pairs.first().unwrap().0;
                let hi = pairs.last().unwrap().0;
                if bandwidth > 0.0 && hi > lo {
                    let pad = DENSITY_TAIL_SIGMAS * bandwidth;
                    merge_cell_extent(scales, bin_channel, lo - pad, hi + pad, bin_range);
                }
            }
        }

        // The perpendicular "density" axis has no data column — synthesise a
        // normalised [0, 1] scale over its pixel range unless a sibling mark
        // already provided that axis.
        if scales.get(density_channel).is_none() {
            scales.insert(
                density_channel,
                Scale::Linear {
                    domain_min: 0.0,
                    domain_max: 1.0,
                    range_start: density_range.0,
                    range_end: density_range.1,
                    tuning: crate::scale::Tuning::PLAIN,
                },
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Shared KDE grid (density / heatmap / contour)
// ---------------------------------------------------------------------------

/// A reconstructed, KDE-smoothed 2D grid — the shared substrate of the
/// `density`, `heatmap`, and `contour` renderers (density marks).
///
/// The density lowerer emits one `(x centre, y centre, __bf_count)` row per
/// OCCUPIED bin; [`build_kde_grid_with_steps`] reconstructs the dense rectangular
/// histogram from those rows, picks bandwidths, and runs [`kde_2d`]. Each
/// consumer then draws the smoothed field its own way: density as
/// alpha-encoded circles, heatmap as ramp-filled cells, contour as iso-lines.
///
/// The lattice is DENSE: the centres run `first..last` at the recovered bin
/// pitch (the GCD of the occupied-centre gaps, via [`bin_step`]), so unoccupied
/// interior bins are materialised with zero mass. kde_2d then smooths over the
/// true geometry — a sparse axis is not collapsed to adjacency.
pub(crate) struct KdeGrid {
    /// Dense x bin centres (grid columns), `first..last` at pitch `dx`.
    pub x_centres: Vec<f64>,
    /// Dense y bin centres (grid rows), `first..last` at pitch `dy`.
    pub y_centres: Vec<f64>,
    /// Column pitch — the recovered bin step, uniform across `x_centres` (> 0).
    pub dx: f64,
    /// Row pitch — the recovered bin step, uniform across `y_centres` (> 0).
    pub dy: f64,
    /// Row-major smoothed density: cell `(row, col)` — row indexing
    /// `y_centres`, col indexing `x_centres` — is `density[row * cols + col]`.
    pub density: Vec<f64>,
    /// Maximum density value over the grid (> 0).
    pub max_density: f64,
}

impl KdeGrid {
    /// Number of grid rows (y bin centres).
    pub fn rows(&self) -> usize {
        self.y_centres.len()
    }

    /// Number of grid columns (x bin centres).
    pub fn cols(&self) -> usize {
        self.x_centres.len()
    }
}

/// Reconstruct the smoothed 2D KDE grid without declared cell-step hints.
#[cfg(test)]
pub(crate) fn build_kde_grid(
    batch: &RecordBatch,
    x_col: &str,
    y_col: &str,
    bandwidth: Option<f64>,
) -> Option<KdeGrid> {
    build_kde_grid_with_steps(batch, x_col, y_col, bandwidth, (None, None))
}

/// Declared grid cell pitches `(dx, dy)` for KDE-backed marks (`density`,
/// `heatmap`, `contour`), dropping axes that are navigated or `Scale::Time`
/// so temporal microsecond lattices fall back to `bin_step`.
pub(super) fn kde_cell_steps(
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> (Option<f64>, Option<f64>) {
    let (dx, dy) = channel_map.grid_cell_size();
    let numeric = |ch: Channel, step: Option<f64>| {
        if scales.axis_navigated(ch) || matches!(scales.get(ch), Some(Scale::Time { .. })) {
            None
        } else {
            step
        }
    };
    (numeric(Channel::X, dx), numeric(Channel::Y, dy))
}

/// Reconstruct the 2D histogram from a density-lowerer batch and smooth it
/// with [`kde_2d`] — extracted verbatim from `Density2DRenderer::render` so
/// heatmap and contour ride the identical grid (behaviour-identity is pinned
/// by the byte-identical density example PNGs).
///
/// Uses known SQL bin pitches `cell_steps` `(dx, dy)` when the plot fixed
/// numeric domains on either axis instead of inferring spacing solely from
/// occupied centres. `bandwidth`, when present (the mark's `bandwidth:`
/// attribute, in data units), is applied to both axes; otherwise Silverman's
/// rule runs per axis over the reconstructed samples. Returns `None` whenever
/// the inline path would have early-returned: a missing/non-numeric column,
/// fewer than two distinct centres on either axis, a non-positive pitch or
/// bandwidth, or an all-zero smoothed field.
pub(crate) fn build_kde_grid_with_steps(
    batch: &RecordBatch,
    x_col: &str,
    y_col: &str,
    bandwidth: Option<f64>,
    cell_steps: (Option<f64>, Option<f64>),
) -> Option<KdeGrid> {
    let x_vals = column_as_f64(batch, x_col)?;
    let y_vals = column_as_f64(batch, y_col)?;
    let count_vals = column_as_f64(batch, DENSITY_COUNT_COL)?;

    // Collect the OCCUPIED bin centres on each axis (sorted) + the (x, y, count)
    // tuples the lowerer emitted (only occupied bins survive its GROUP BY).
    let mut x_occ: Vec<f64> = Vec::new();
    let mut y_occ: Vec<f64> = Vec::new();
    let mut tuples: Vec<(f64, f64, u32)> = Vec::new();
    for i in 0..batch.num_rows() {
        if let (Some(xv), Some(yv), Some(c)) = (x_vals[i], y_vals[i], count_vals[i]) {
            tuples.push((xv, yv, c.max(0.0).round() as u32));
            if !x_occ.iter().any(|v| (*v - xv).abs() < 1e-9) {
                x_occ.push(xv);
            }
            if !y_occ.iter().any(|v| (*v - yv).abs() < 1e-9) {
                y_occ.push(yv);
            }
        }
    }
    x_occ.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    y_occ.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    if x_occ.len() < 2 || y_occ.len() < 2 {
        return None;
    }
    // Recover the TRUE bin pitch (GCD of the occupied-centre gaps, not the first
    // adjacent gap), then build a DENSE first..last lattice at that pitch —
    // unoccupied interior bins are materialised with zero mass. This makes
    // kde_2d smooth over the real geometry (gaps are gaps, not collapsed to
    // adjacency) and gives contour true gap geometry. Before this fix the grid
    // held only the occupied centres, so a sparse axis read as densely packed
    // (the deliberate density-family re-baseline).
    let is_temporal = |col: &str| {
        batch.schema().field_with_name(col).is_ok_and(|f| {
            matches!(
                f.data_type(),
                arrow::datatypes::DataType::Date32
                    | arrow::datatypes::DataType::Date64
                    | arrow::datatypes::DataType::Timestamp(_, _)
            )
        })
    };
    let resolve_step = |col: &str, occ: &[f64], hint: Option<f64>| -> Option<f64> {
        let observed = bin_step(occ);
        if is_temporal(col) {
            return observed;
        }
        let valid_hint = hint.filter(|s| s.is_finite() && *s > 0.0).filter(|&s| {
            // Reject a hint that is coarser than the batch's own bin
            // spacing (would collapse bins) or would explode the lattice.
            let finer_batch = observed.is_some_and(|obs| obs < s * (1.0 - 1e-6));
            let span_cells = (occ[occ.len() - 1] - occ[0]) / s;
            !finer_batch && span_cells.is_finite() && span_cells <= 2000.0
        });
        valid_hint.or(observed)
    };
    let dx = resolve_step(x_col, &x_occ, cell_steps.0)?;
    let dy = resolve_step(y_col, &y_occ, cell_steps.1)?;
    if dx <= 0.0 || dy <= 0.0 {
        return None;
    }
    let dense_lattice = |occ: &[f64], step: f64| -> Vec<f64> {
        let (lo, hi) = (occ[0], occ[occ.len() - 1]);
        let n = ((hi - lo) / step).round() as usize + 1;
        (0..n).map(|i| lo + (i as f64) * step).collect()
    };
    let x_centres = dense_lattice(&x_occ, dx);
    let y_centres = dense_lattice(&y_occ, dy);

    let cols = x_centres.len();
    let rows = y_centres.len();

    // Build the flat row-major histogram over the DENSE lattice: each occupied
    // bin maps to its lattice index (round the offset by the pitch); every other
    // dense cell keeps zero.
    let mut bins = vec![0u32; rows * cols];
    for (xv, yv, c) in &tuples {
        let cx = ((xv - x_centres[0]) / dx).round() as usize;
        let cy = ((yv - y_centres[0]) / dy).round() as usize;
        if cx < cols && cy < rows {
            bins[cy * cols + cx] = *c;
        }
    }

    // Bandwidth: the mark's explicit attribute on both axes, else Silverman
    // from the bin counts, weighted rather than expanded to one sample per row.
    let (h_x, h_y) = match bandwidth {
        Some(h) => (h, h),
        None => {
            let mut xs_w: Vec<(f64, f64)> = Vec::new();
            let mut ys_w: Vec<(f64, f64)> = Vec::new();
            for r in 0..rows {
                for c in 0..cols {
                    let count = bins[r * cols + c];
                    if count > 0 {
                        xs_w.push((x_centres[c], count as f64));
                        ys_w.push((y_centres[r], count as f64));
                    }
                }
            }
            silverman_2d_per_axis_weighted(&xs_w, &ys_w)
        }
    };
    if h_x <= 0.0 || h_y <= 0.0 {
        return None;
    }

    let density = kde_2d(&bins, (rows, cols), (h_x, h_y), (dx, dy));
    let max_density = density.iter().cloned().fold(0.0_f64, f64::max);
    if max_density <= 0.0 {
        return None;
    }

    Some(KdeGrid {
        x_centres,
        y_centres,
        dx,
        dy,
        density,
        max_density,
    })
}

// ---------------------------------------------------------------------------
// Density2DRenderer (density with both x and y bins)
// ---------------------------------------------------------------------------

/// Renders 2D density as a grid of circles whose alpha encodes density value.
///
/// The lowerer emits `(x_bin, y_bin, count)`; this renderer reconstructs the
/// rectangular histogram via the shared crate-private `build_kde_grid` helper
/// and draws a circle per cell with alpha proportional to normalised density.
///
/// A file that sizes its cells in pixels is drawn from the grid Mosaic counts,
/// with a set of points for each group its `fill` or `stroke` names. `type:`
/// says what each point is: a circle, a hexagon or the whole cell.
#[derive(Debug, Clone, Copy, Default)]
pub struct Density2DRenderer {
    /// The colours of groups split by a number.
    pub scheme: SequentialScheme,
}

impl MarkRenderer for Density2DRenderer {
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
        let options = channel_map.specialist();
        if is_grid(batch) {
            let Some(frame) = frame_size(scales) else {
                return;
            };
            let pad = options
                .number("pad")
                .unwrap_or_else(|| options.grid().map_or(0.0, |grid| grid.pad));
            let offset = if pad == 0.0 { 0.5 } else { 0.0 };
            let grids = pixel_grids(batch, channel_map, frame);
            let fields = pixel_fields(&grids, batch, scales, pad, offset);
            draw_points(scene, batch, channel_map, scales, &fields);
            return;
        }
        let x_col = match channel_map.get(Channel::X) {
            Some(c) => c,
            None => return,
        };
        let y_col = match channel_map.get(Channel::Y) {
            Some(c) => c,
            None => return,
        };
        let x_scale = match scales.get(Channel::X) {
            Some(s) => s,
            None => return,
        };
        let y_scale = match scales.get(Channel::Y) {
            Some(s) => s,
            None => return,
        };

        let cell_steps = kde_cell_steps(channel_map, scales);
        let grid = match build_kde_grid_with_steps(batch, x_col, y_col, None, cell_steps) {
            Some(g) => g,
            None => return,
        };

        let shaped = ["r", "rotate", "symbol", "sort", "reverse", "select"]
            .iter()
            .any(|key| options.wrote(key));
        if shaped || matches!(options.text("type"), Some("hexagon" | "cell")) {
            let place = |scale: &Scale, centres: &[f64]| -> Vec<f64> {
                centres.iter().map(|v| scale.map_f64(*v)).collect()
            };
            let field = Field {
                row: 0,
                values: &grid.density,
                xs: place(x_scale, &grid.x_centres),
                ys: place(y_scale, &grid.y_centres),
                edges: [0.0; 4],
                scales: None,
            };
            draw_points(scene, batch, channel_map, scales, &[field]);
            return;
        }
        let (rows, cols) = (grid.rows(), grid.cols());
        let paint = Paint::of(channel_map, batch, outline_stroke());
        let radius = DOT_RADIUS.max(2.0);
        let (fill, stroke) = inks(channel_map, scales.ink());
        for r in 0..rows {
            for c in 0..cols {
                let normalised = grid.density[r * cols + c] / grid.max_density;
                if normalised <= 0.01 {
                    continue;
                }
                let px = x_scale.map_f64(grid.x_centres[c]);
                let py = y_scale.map_f64(grid.y_centres[r]);
                let thinned = |ink: Option<Color>| {
                    ink.map(|colour| {
                        let [cr, cg, cb, _ca] = colour.components;
                        Color::new([cr, cg, cb, normalised as f32])
                    })
                };
                let circle = Circle::new((px, py), radius);
                paint.draw(scene, 0, &circle, thinned(fill), thinned(stroke));
            }
        }
    }
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        if is_grid(batch) {
            fit_axes(scales, batch, channel_map, x_range, y_range);
        }
        let channels = self.ramp_channels();
        fit_group_ramp(scales, batch, channel_map, channels, self.scheme);
        if !by_density(channel_map, Channel::R) {
            return;
        }
        let values: Vec<f64> = if is_grid(batch) {
            let frame = ((x_range.1 - x_range.0).abs(), (y_range.1 - y_range.0).abs());
            let grids = pixel_grids(batch, channel_map, frame);
            let values = grids.iter().flat_map(|grid| grid.cells.clone()).collect();
            channel_map.specialist().held().keep(batch, frame, grids);
            values
        } else {
            let (Some(x), Some(y)) = (channel_map.get(Channel::X), channel_map.get(Channel::Y))
            else {
                return;
            };
            let steps = kde_cell_steps(channel_map, scales);
            build_kde_grid_with_steps(batch, x, y, None, steps)
                .map(|grid| grid.density)
                .unwrap_or_default()
        };
        if let Some(scale) = density_radius_scale(values, channel_map) {
            scales.insert(Channel::R, scale);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, TimestampMicrosecondArray};
    use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
    use arrow::record_batch::RecordBatch;
    use peniko::Color;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::ink::ChartInk;
    use crate::kde::kde_2d;
    use crate::scale::{infer_scales, Scale, SequentialScheme};

    use super::super::{count_scene_paths, DENSITY_COUNT_COL};
    use super::{
        build_kde_grid, inks, Density1DRenderer, Density2DRenderer, DensityAxis, MarkRenderer,
    };

    fn density_1d_batch() -> RecordBatch {
        // 8 bins centred at 0..7; counts form a roughly Gaussian shape.
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![
                    0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0,
                ])),
                Arc::new(Float64Array::from(vec![
                    1.0, 4.0, 10.0, 20.0, 20.0, 10.0, 4.0, 1.0,
                ])),
            ],
        )
        .unwrap()
    }

    #[test]
    fn density1d_over_x_renders_filled_path() {
        let batch = density_1d_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        // Perpendicular density axis + padded bin axis come from augment_scales,
        // mirroring the real pipeline (the batch has no perpendicular column).
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let renderer = Density1DRenderer {
            axis: DensityAxis::X,
            scheme: SequentialScheme::default(),
        };
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        // The spec requires at least one fill (the density curve).
        // count_scene_paths reads vello's n_paths counter — incremented
        // once per fill or stroke.
        assert!(
            count_scene_paths(&scene) >= 1,
            "Density1DRenderer (X) must emit at least one filled path"
        );
    }

    /// The curve runs three bandwidths past the outer bins, so an axis of time
    /// has to reach as far as an axis of numbers does.
    #[test]
    fn density1d_over_time_widens_the_axis_for_its_tails() {
        let hour = 3_600_000_000_i64;
        let schema = Arc::new(Schema::new(vec![
            Field::new(
                "t_bin",
                DataType::Timestamp(TimeUnit::Microsecond, None),
                false,
            ),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let bins: Vec<i64> = (100..108).map(|h| h * hour).collect();
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(TimestampMicrosecondArray::from(bins)),
                Arc::new(Float64Array::from(vec![
                    1.0, 4.0, 10.0, 20.0, 20.0, 10.0, 4.0, 1.0,
                ])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "t_bin".to_string());
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let renderer = Density1DRenderer {
            axis: DensityAxis::X,
            scheme: SequentialScheme::default(),
        };
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let Some(Scale::Time {
            domain_min_us,
            domain_max_us,
            ..
        }) = scales.get(Channel::X)
        else {
            panic!("a time column keeps a time axis");
        };
        assert!(*domain_min_us < 100 * hour, "{domain_min_us}");
        assert!(*domain_max_us > 107 * hour, "{domain_max_us}");
    }

    #[test]
    fn density1d_over_y_renders_filled_path() {
        // y is the binned axis; x is density magnitude.
        let schema = Arc::new(Schema::new(vec![
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 1.0, 2.0, 3.0, 4.0])),
                Arc::new(Float64Array::from(vec![1.0, 5.0, 12.0, 5.0, 1.0])),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::Y, "y_bin".to_string());
        // Perpendicular density axis (x) synthesised by augment_scales.
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let renderer = Density1DRenderer {
            axis: DensityAxis::Y,
            scheme: SequentialScheme::default(),
        };
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert!(
            count_scene_paths(&scene) >= 1,
            "Density1DRenderer (Y) must emit at least one filled path"
        );
    }

    /// A density names its fill and its outline apart, and a stroke alone is
    /// an outline.
    #[test]
    fn a_density_is_filled_and_outlined_in_the_colours_it_names() {
        let ink = ChartInk::default();
        let [red, blue] = [[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]].map(Color::new);
        let mut cm = ChannelMap::new();
        assert_eq!(inks(&cm, ink), (Some(ink.mark_default), None));
        cm.insert_colour(Channel::Stroke, red);
        assert_eq!(inks(&cm, ink), (None, Some(red)));
        cm.insert_colour(Channel::Fill, blue);
        assert_eq!(inks(&cm, ink), (Some(blue), Some(red)));
    }

    #[test]
    fn density2d_renders_circle_grid() {
        // 3x3 bin grid with peak in centre.
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let xs = vec![0.0, 1.0, 2.0, 0.0, 1.0, 2.0, 0.0, 1.0, 2.0];
        let ys = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0];
        let counts = vec![1.0, 4.0, 1.0, 4.0, 16.0, 4.0, 1.0, 4.0, 1.0];
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(xs)),
                Arc::new(Float64Array::from(ys)),
                Arc::new(Float64Array::from(counts)),
            ],
        )
        .unwrap();

        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());
        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut scene = Scene::new();
        let renderer = Density2DRenderer::default();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        // The spec requires one circle per non-empty cell. With a 3×3 grid
        // of all-positive counts, the renderer must produce at least 9 fills.
        // count_scene_paths gives a real count via vello's n_paths counter.
        assert!(
            count_scene_paths(&scene) >= 9,
            "Density2DRenderer on 3×3 grid must emit ≥9 path operations, got {}",
            count_scene_paths(&scene)
        );
    }

    // Density marks: the shared KDE-grid helper reproduces the values the
    // inline Density2D path produced: the same histogram reconstruction (row
    // order and gaps included) and kde_2d call, with a bandwidth that now comes
    // from the weighted Silverman form. Replaying the inline formula over the
    // fixture, the grid matches to floating-point rounding, not bit for bit.
    // The snapshot tests are what pin the drawn pixels.
    #[test]
    fn kde_grid_helper_matches_inline_path() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        // 3×3 grid with a hot centre, deliberately in SCRAMBLED row order so the
        // helper's centre-sorting + position mapping is exercised, with one cell
        // (2, 0) omitted so an unoccupied bin stays zero in the histogram.
        let xs = vec![1.0, 0.0, 2.0, 0.0, 1.0, 2.0, 1.0, 0.0];
        let ys = vec![1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 2.0, 2.0];
        let counts = vec![16.0, 1.0, 1.0, 4.0, 4.0, 4.0, 4.0, 1.0];
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(xs)),
                Arc::new(Float64Array::from(ys)),
                Arc::new(Float64Array::from(counts)),
            ],
        )
        .unwrap();

        let grid = build_kde_grid(&batch, "x_bin", "y_bin", None).expect("grid builds");
        assert_eq!(grid.x_centres, vec![0.0, 1.0, 2.0], "x centres sorted");
        assert_eq!(grid.y_centres, vec![0.0, 1.0, 2.0], "y centres sorted");
        assert_eq!(grid.dx, 1.0);
        assert_eq!(grid.dy, 1.0);
        assert_eq!((grid.rows(), grid.cols()), (3, 3));

        // Replay the inline path's formula: dense row-major histogram (row = y),
        // Silverman per-axis over the expanded samples (the helper uses the weighted
        // form), kde_2d.
        #[rustfmt::skip]
        let bins: Vec<u32> = vec![
            1, 4, 1,  // y = 0
            4, 16, 4, // y = 1
            1, 4, 0,  // y = 2 — (2, 2) unoccupied
        ];
        let mut xs_samples: Vec<f64> = Vec::new();
        let mut ys_samples: Vec<f64> = Vec::new();
        for r in 0..3 {
            for c in 0..3 {
                for _ in 0..bins[r * 3 + c] {
                    xs_samples.push(c as f64);
                    ys_samples.push(r as f64);
                }
            }
        }
        let (h_x, h_y) = crate::kde::silverman_2d_per_axis(&xs_samples, &ys_samples);
        let expected = kde_2d(&bins, (3, 3), (h_x, h_y), (1.0, 1.0));
        // The helper's bandwidth comes from the weighted form, which matches the
        // expanded samples to floating-point rounding rather than bit for bit.
        assert_eq!(grid.density.len(), expected.len());
        for (got, want) in grid.density.iter().zip(&expected) {
            assert!(
                (got - want).abs() <= 1e-12 * want.abs().max(1e-300),
                "helper grid must match the inline path's kde_2d output: {got} vs {want}"
            );
        }
        let expected_max = expected.iter().cloned().fold(0.0_f64, f64::max);
        assert!((grid.max_density - expected_max).abs() <= 1e-12 * expected_max);

        // An explicit bandwidth overrides Silverman on both axes.
        let with_bw = build_kde_grid(&batch, "x_bin", "y_bin", Some(0.5)).expect("grid builds");
        assert_eq!(
            with_bw.density,
            kde_2d(&bins, (3, 3), (0.5, 0.5), (1.0, 1.0)),
            "explicit bandwidth reaches kde_2d on both axes"
        );
        assert!(
            with_bw.density != grid.density,
            "the explicit bandwidth actually changes the field"
        );

        // Degenerate inputs return None exactly where the inline path returned.
        assert!(build_kde_grid(&batch, "missing", "y_bin", None).is_none());
        assert!(build_kde_grid(&batch, "x_bin", "y_bin", Some(0.0)).is_none());
    }

    // build_kde_grid materialises a DENSE first..last lattice at the
    // recovered pitch, so unoccupied INTERIOR bins are present (zero mass) and
    // kde_2d smooths over the true geometry. A contiguous grid is unchanged
    // (the byte-identity guard for the shipped heatmap/contour examples); a
    // gapped axis densifies to fill the interior.
    #[test]
    fn build_kde_grid_dense_lattice_fills_interior_gaps() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let make = |xs: Vec<f64>, ys: Vec<f64>, cs: Vec<f64>| {
            RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(Float64Array::from(xs)) as _,
                    Arc::new(Float64Array::from(ys)) as _,
                    Arc::new(Float64Array::from(cs)) as _,
                ],
            )
            .unwrap()
        };

        // Contiguous 2×2 grid — the dense lattice equals the occupied lattice, so
        // nothing moves (this is why cell-dense examples stay byte-identical).
        let dense = make(
            vec![0.0, 1.0, 0.0, 1.0],
            vec![0.0, 0.0, 1.0, 1.0],
            vec![1.0, 2.0, 3.0, 4.0],
        );
        let g = build_kde_grid(&dense, "x_bin", "y_bin", None).expect("grid builds");
        assert_eq!(
            g.x_centres,
            vec![0.0, 1.0],
            "contiguous x lattice unchanged"
        );
        assert_eq!(
            g.y_centres,
            vec![0.0, 1.0],
            "contiguous y lattice unchanged"
        );

        // Gapped x axis: bins occupied at 0, 1, 4 (interior 2 and 3 empty). The
        // pitch recovers to 1 and the lattice fills 0..4 — five columns, the two
        // interior gap bins materialised with zero raw mass.
        let gapped = make(
            vec![0.0, 1.0, 4.0, 0.0, 1.0, 4.0],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        );
        let g = build_kde_grid(&gapped, "x_bin", "y_bin", None).expect("grid builds");
        assert_eq!(g.dx, 1.0, "recovered pitch is the GCD of the gaps 1 and 3");
        assert_eq!(
            g.x_centres,
            vec![0.0, 1.0, 2.0, 3.0, 4.0],
            "dense first..last lattice materialises the interior gap bins"
        );
        assert_eq!(g.cols(), 5, "five columns span the gapped axis");
        assert_eq!(g.rows(), 2, "the ungapped y axis is untouched");
    }

    #[test]
    fn kde_grid_ignores_numeric_cell_step_on_timestamp_column() {
        use arrow::array::TimestampMicrosecondArray;
        use arrow::datatypes::TimeUnit;

        let step_us = 3_600_000_000_i64; // 1 hour in microseconds
        let base_us = 1_706_227_200_000_000_i64;
        let schema = Arc::new(Schema::new(vec![
            Field::new(
                "ts",
                DataType::Timestamp(TimeUnit::Microsecond, None),
                false,
            ),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(TimestampMicrosecondArray::from(vec![
                    base_us,
                    base_us + step_us,
                    base_us,
                    base_us + step_us,
                ])) as _,
                Arc::new(Float64Array::from(vec![10.0, 10.0, 20.0, 20.0])) as _,
                Arc::new(Float64Array::from(vec![2.0, 3.0, 4.0, 5.0])) as _,
            ],
        )
        .unwrap();

        // A numeric xDomain hint (e.g. step=1.0 from xDomain: [0, 100]) must
        // be ignored on a Timestamp column rather than exploding the lattice.
        let grid =
            super::build_kde_grid_with_steps(&batch, "ts", "y_bin", None, (Some(1.0), Some(10.0)))
                .expect("grid builds using microsecond bin_step");
        assert_eq!(grid.cols(), 2);
        assert_eq!(grid.dx, step_us as f64);
        assert_eq!(grid.rows(), 2);
        assert_eq!(grid.dy, 10.0);
    }
}

//! `denseLine` and `rasterTile`: a grid of pixel-sized cells over the plot,
//! drawn as one picture for each group.

use std::sync::Arc;

use arrow::array::{Array, ArrayRef, Float64Array};
use arrow::datatypes::{Field, Schema};
use arrow::record_batch::RecordBatch;
use kurbo::{Affine, Rect, Stroke};
use peniko::{Blob, Color, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::scale::{anchor_scale, infer_scales_in, Scale, ScaleSet};

use super::dot::DotRenderer;
use super::specialist::{frame, Colouring, SpecialistOptions};
use super::{
    column_as_f64, column_as_labels, CategoryColumn, HighlightState, MarkRenderer,
    DENSITY_COUNT_COL,
};

/// The columns the grid's query names its cells and its ends by. Held to the
/// query's own names by `brightfield-engine`'s `pixel_grid` tests, which draw
/// what it returns.
const X_ENDS: [&str; 2] = ["__bf_grid_x0", "__bf_grid_x1"];
const Y_ENDS: [&str; 2] = ["__bf_grid_y0", "__bf_grid_y1"];
const SIZE: [&str; 2] = ["__bf_grid_nx", "__bf_grid_ny"];
const CELL: [&str; 2] = ["__bf_grid_i", "__bf_grid_j"];

/// The field that holds an end of `channel`'s axis, where `schema` is a grid's.
pub(crate) fn grid_end_field(schema: &Schema, channel: Channel) -> Option<&Field> {
    let name = match channel {
        Channel::X => X_ENDS[0],
        Channel::Y => Y_ENDS[0],
        _ => return None,
    };
    schema.field_with_name(name).ok()
}

/// The word that asks for a cell's density where a column's name would go.
const DENSITY: &str = "density";

/// A grid of densities, the bottom row first.
#[derive(Debug, Clone, PartialEq)]
pub struct DensityGrid {
    /// Cells across.
    pub nx: usize,
    /// Cells up.
    pub ny: usize,
    /// The first row of the batch it came from, whose group it is.
    pub row: usize,
    /// `nx` × `ny` densities.
    pub cells: Vec<f64>,
}

/// The grids `batch` holds, one for each value of `group`, smoothed by a
/// Gaussian of `bandwidth` pixels over a plot `frame` pixels across and up.
#[must_use]
pub fn density_grids(
    batch: &RecordBatch,
    group: Option<&str>,
    bandwidth: f64,
    frame: (f64, f64),
) -> Vec<DensityGrid> {
    let numbers = |name| column_as_f64(batch, name);
    let (Some(nx), Some(ny), Some(across), Some(up), Some(density)) = (
        numbers(SIZE[0]),
        numbers(SIZE[1]),
        numbers(CELL[0]),
        numbers(CELL[1]),
        numbers(DENSITY_COUNT_COL),
    ) else {
        return Vec::new();
    };
    let whole = |v: Option<f64>| {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        v.filter(|v| *v >= 0.0).map(|v| v as usize)
    };
    let (Some(nx), Some(ny)) = (
        nx.first().copied().and_then(whole),
        ny.first().copied().and_then(whole),
    ) else {
        return Vec::new();
    };
    let labels = group.and_then(|column| column_as_labels(batch, column));
    let mut names: Vec<Option<&str>> = Vec::new();
    let mut grids: Vec<DensityGrid> = Vec::new();
    for row in 0..batch.num_rows() {
        let (Some(i), Some(j), Some(value)) = (whole(across[row]), whole(up[row]), density[row])
        else {
            continue;
        };
        if i >= nx || j >= ny {
            continue;
        }
        let name = labels.as_ref().and_then(|l| l[row].as_deref());
        let at = names.iter().position(|n| *n == name).unwrap_or_else(|| {
            names.push(name);
            grids.push(DensityGrid {
                nx,
                ny,
                row,
                cells: vec![0.0; nx * ny],
            });
            grids.len() - 1
        });
        grids[at].cells[j * nx + i] = value;
    }
    if bandwidth > 0.0 {
        #[allow(clippy::cast_precision_loss)]
        let sigma = |n: usize, pixels: f64| bandwidth * (n.max(1) - 1) as f64 / pixels.max(1.0);
        for grid in &mut grids {
            smooth(grid, sigma(nx, frame.0), sigma(ny, frame.1));
        }
    }
    grids
}

/// Smooth `grid` by a Gaussian of `across` and `up` cells, with nothing beyond
/// its edges.
fn smooth(grid: &mut DensityGrid, across: f64, up: f64) {
    let (nx, ny) = (grid.nx, grid.ny);
    let mut line = Vec::new();
    if let Some(kernel) = kernel(across, nx) {
        for row in grid.cells.chunks_mut(nx) {
            line.clear();
            line.extend_from_slice(row);
            for (i, cell) in row.iter_mut().enumerate() {
                *cell = weigh(&line, &kernel, i);
            }
        }
    }
    if let Some(kernel) = kernel(up, ny) {
        for i in 0..nx {
            line.clear();
            line.extend((0..ny).map(|j| grid.cells[j * nx + i]));
            for j in 0..ny {
                grid.cells[j * nx + i] = weigh(&line, &kernel, j);
            }
        }
    }
}

/// The widest Gaussian worked out, in cells: over the widest grid it is flat to
/// a thousandth.
const FLAT: f64 = 100_000.0;

/// One side of a Gaussian of `sigma` cells, its middle first, the whole of it
/// adding up to 1 and as much of it as a line of `cells` reaches. `None` for no
/// smoothing.
fn kernel(sigma: f64, cells: usize) -> Option<Vec<f64>> {
    if sigma.is_nan() || sigma <= 0.0 {
        return None;
    }
    let sigma = sigma.min(FLAT);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let reach = (sigma * 4.0).ceil() as usize;
    #[allow(clippy::cast_precision_loss)]
    let weight = |d: usize| (-0.5 * (d as f64 / sigma).powi(2)).exp();
    let whole = weight(0) + 2.0 * (1..=reach).map(weight).sum::<f64>();
    Some((0..=reach).take(cells).map(|d| weight(d) / whole).collect())
}

fn weigh(line: &[f64], kernel: &[f64], at: usize) -> f64 {
    let mut sum = line[at] * kernel[0];
    for (d, weight) in kernel.iter().enumerate().skip(1) {
        if let Some(v) = at.checked_sub(d).and_then(|i| line.get(i)) {
            sum += v * weight;
        }
        if let Some(v) = line.get(at + d) {
            sum += v * weight;
        }
    }
    sum
}

/// How the cells are coloured.
enum Paint {
    /// By their density, along the plot's ramp.
    Ramp,
    /// In one colour for the grid, as solid as they are dense.
    Solid,
}

/// Draws a grid of pixel-sized cells.
pub struct PixelGridRenderer {
    /// The plot's colours.
    pub colouring: Colouring,
}

impl PixelGridRenderer {
    /// As Mosaic chooses: the density is the colour where the file asks for it,
    /// or where it names no colour and the plot has a scheme, and otherwise how
    /// solid the colour is.
    fn paint(channel_map: &ChannelMap, options: &SpecialistOptions) -> Paint {
        let coloured = channel_map.colour(Channel::Fill).is_some();
        match channel_map.get(Channel::Fill) {
            Some(DENSITY) => Paint::Ramp,
            None if !coloured && options.plot_has_scheme() => Paint::Ramp,
            _ => Paint::Solid,
        }
    }

    fn group(channel_map: &ChannelMap) -> Option<&str> {
        channel_map
            .get(Channel::Fill)
            .filter(|column| *column != DENSITY)
    }

    fn grids(batch: &RecordBatch, channel_map: &ChannelMap, frame: (f64, f64)) -> Vec<DensityGrid> {
        let bandwidth = channel_map.specialist().number("bandwidth").unwrap_or(0.0);
        density_grids(batch, Self::group(channel_map), bandwidth, frame)
    }
}

/// The greatest density of `grids`, at least 0.
fn greatest(grids: &[DensityGrid]) -> f64 {
    grids
        .iter()
        .flat_map(|g| &g.cells)
        .copied()
        .fold(0.0, f64::max)
}

/// The two ends of an axis of the grid, in the column's own type.
fn ends(batch: &RecordBatch, names: [&str; 2]) -> Option<ArrayRef> {
    if batch.num_rows() == 0 {
        return None;
    }
    let first = |name: &str| Some(batch.column_by_name(name)?.slice(0, 1));
    let (lo, hi) = (first(names[0])?, first(names[1])?);
    arrow::compute::concat(&[lo.as_ref(), hi.as_ref()]).ok()
}

impl MarkRenderer for PixelGridRenderer {
    /// The axes run over the grid's ends, which the query returns in the
    /// columns' own types, and the ramp from nothing to the densest cell.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        if !scales.navigated() {
            for (channel, names) in [(Channel::X, X_ENDS), (Channel::Y, Y_ENDS)] {
                let Some(ends) = ends(batch, names) else {
                    continue;
                };
                let schema = Schema::new(vec![Field::new("v", ends.data_type().clone(), true)]);
                let Ok(two) = RecordBatch::try_new(Arc::new(schema), vec![ends]) else {
                    continue;
                };
                let mut own = ChannelMap::new();
                own.insert(channel, "v".to_string());
                own.set_scale_types(channel_map.scale_types());
                let own = infer_scales_in(&two, &own, x_range, y_range, scales.ink());
                let Some(fresh) = own.get(channel) else {
                    continue;
                };
                let merged = match scales.get(channel) {
                    Some(held) => anchor_scale(held, fresh),
                    None => fresh.clone(),
                };
                scales.insert(channel, merged);
            }
        }
        if !matches!(
            Self::paint(channel_map, channel_map.specialist()),
            Paint::Ramp
        ) {
            return;
        }
        let frame = ((x_range.1 - x_range.0).abs(), (y_range.1 - y_range.0).abs());
        let grids = Self::grids(batch, channel_map, frame);
        let values: Vec<f64> = grids.into_iter().flat_map(|g| g.cells).collect();
        if values.is_empty() {
            return;
        }
        let schema = Schema::new(vec![Field::new(
            DENSITY,
            arrow::datatypes::DataType::Float64,
            false,
        )]);
        let Ok(densities) = RecordBatch::try_new(
            Arc::new(schema),
            vec![Arc::new(Float64Array::from(values)) as ArrayRef],
        ) else {
            return;
        };
        let mut by_density = ChannelMap::new();
        by_density.insert(Channel::Fill, DENSITY.to_string());
        DotRenderer::augment_fill_ramp(
            self.colouring.scheme,
            self.colouring.colour_scale,
            scales,
            &densities,
            &by_density,
        );
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let (Some(frame), Some(x), Some(y)) = (
            frame(scales),
            scales.get(Channel::X),
            scales.get(Channel::Y),
        ) else {
            return;
        };
        let grids = Self::grids(batch, channel_map, (frame.width(), frame.height()));
        let most = greatest(&grids);
        if most <= 0.0 {
            return;
        }
        // The picture covers the grid's ends, or the frame where an axis has
        // one value and so no width.
        let span = |names: [&str; 2], scale: &Scale, whole: (f64, f64)| -> Option<(f64, f64)> {
            let ends = names.map(|n| column_as_f64(batch, n).and_then(|v| *v.first()?));
            let (lo, hi) = (scale.map_f64(ends[0]?), scale.map_f64(ends[1]?));
            if !(lo.is_finite() && hi.is_finite()) {
                return None;
            }
            Some(if (hi - lo).abs() < 1e-9 {
                whole
            } else {
                (lo, hi)
            })
        };
        let (Some((left, right)), Some((bottom, top))) = (
            span(X_ENDS, x, (frame.x0, frame.x1)),
            span(Y_ENDS, y, (frame.y1, frame.y0)),
        ) else {
            return;
        };
        let options = channel_map.specialist();
        let paint = Self::paint(channel_map, options);
        let ramp = scales
            .get(Channel::Fill)
            .filter(|_| matches!(paint, Paint::Ramp));
        let painter = crate::paint::Paint::of(channel_map, batch, Stroke::default());
        let quality = match options.text("imageRendering") {
            Some("pixelated" | "crisp-edges" | "-moz-crisp-edges") => ImageQuality::Low,
            _ => ImageQuality::Medium,
        };
        for grid in &grids {
            let ink = self.solid_ink(batch, channel_map, scales, grid.row);
            let mut pixels = Vec::with_capacity(grid.cells.len() * 4);
            for j in (0..grid.ny).rev() {
                for value in &grid.cells[j * grid.nx..(j + 1) * grid.nx] {
                    let colour = match ramp {
                        Some(ramp) => Color::new(ramp.map_continuous(*value)),
                        None =>
                        {
                            #[allow(clippy::cast_possible_truncation)]
                            ink.multiply_alpha((value / most) as f32)
                        }
                    };
                    let rgba = colour.to_rgba8();
                    pixels.extend_from_slice(&[rgba.r, rgba.g, rgba.b, rgba.a]);
                }
            }
            #[allow(clippy::cast_possible_truncation)]
            let (width, height) = (grid.nx as u32, grid.ny as u32);
            let image = ImageData {
                data: Blob::from(pixels),
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::Alpha,
                width,
                height,
            };
            let alpha = painter.fill_colour(Color::BLACK, grid.row).components[3];
            #[allow(clippy::cast_possible_truncation)]
            let brush = ImageBrush::new(image)
                .with_quality(quality)
                .with_alpha(alpha);
            let at = Affine::new([
                (right - left) / f64::from(width),
                0.0,
                0.0,
                (bottom - top) / f64::from(height),
                left,
                top,
            ]);
            let whole = Rect::from_points((left, top), (right, bottom));
            let layer = painter.begin_layer(scene, whole);
            scene.draw_image(&brush, painter.place() * at);
            crate::paint::Paint::end_picture(scene, layer);
        }
    }
}

impl PixelGridRenderer {
    /// The colour of a grid whose first row is `row`: its group's, the one the
    /// file writes, or the marks' own.
    fn solid_ink(
        &self,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        row: usize,
    ) -> Color {
        let ink = scales.ink();
        if let Some(colour) = channel_map.colour_in(Channel::Fill, ink) {
            return colour;
        }
        Self::group(channel_map)
            .and_then(|column| {
                let column = batch.column_by_name(column)?;
                CategoryColumn::of(scales.get(Channel::Fill)?, column.as_ref())?.colour(row)
            })
            .unwrap_or(ink.mark_default)
    }
}

#[cfg(test)]
mod tests {
    use super::kernel;

    /// A mistyped bandwidth costs no more than a line's own length, and an
    /// ordinary one is the Gaussian it asks for.
    #[test]
    fn a_kernel_is_no_longer_than_the_line_it_smooths() {
        let huge = kernel(1e9, 200).expect("a kernel");
        assert_eq!(huge.len(), 200);
        assert!(huge[0] > 0.0 && huge[199] / huge[0] > 0.999);
        let plain = kernel(2.0, 200).expect("a kernel");
        assert_eq!(plain.len(), 9);
        let whole = plain[0] + 2.0 * plain[1..].iter().sum::<f64>();
        assert!((whole - 1.0).abs() < 1e-12);
        let cut = kernel(2.0, 4).expect("a kernel");
        assert_eq!(cut, plain[..4], "the rest of it is still counted");
        assert!(kernel(0.0, 200).is_none() && kernel(f64::NAN, 200).is_none());
    }
}

//! A grid of pixel-sized cells over the plot, drawn as one picture for each
//! group: `denseLine`, `rasterTile`, and a `raster` or `heatmap` whose file sizes
//! or groups its cells. `grid_field` draws the same grid as contours and points.

use std::sync::Arc;

use arrow::array::{Array, ArrayRef, Float64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::DENSITY_WORD;
use kurbo::{Affine, Rect, Stroke};
use peniko::{Blob, Color, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::scale::{anchor_scale, infer_scales_in, Scale, ScaleSet, SequentialScheme};

use super::dot::DotRenderer;
use super::grid_interpolate::{filled, Interpolate, Sample};
use super::raster::merge_ramp;
use super::specialist::{frame, Colouring};
use super::{
    array_as_f64, column_as_f64, column_as_labels, CategoryColumn, HighlightState, MarkRenderer,
    DENSITY_COUNT_COL,
};

/// The columns the grid's query names its cells and its ends by. Held to the
/// query's own names by `brightfield-engine`'s `pixel_grid` tests, which draw
/// what it returns.
const X_ENDS: [&str; 2] = ["__bf_grid_x0", "__bf_grid_x1"];
const Y_ENDS: [&str; 2] = ["__bf_grid_y0", "__bf_grid_y1"];
const SIZE: [&str; 2] = ["__bf_grid_nx", "__bf_grid_ny"];
const CELL: [&str; 2] = ["__bf_grid_i", "__bf_grid_j"];
const VALUE: &str = "__bf_grid_value";

/// The field that holds an end of `channel`'s axis, where `schema` is a grid's.
pub(crate) fn grid_end_field(schema: &Schema, channel: Channel) -> Option<&Field> {
    let name = match channel {
        Channel::X => X_ENDS[0],
        Channel::Y => Y_ENDS[0],
        _ => return None,
    };
    schema.field_with_name(name).ok()
}

/// Whether `batch` holds a grid of pixel-sized cells.
pub(super) fn is_grid(batch: &RecordBatch) -> bool {
    batch.schema().index_of(SIZE[0]).is_ok()
}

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
    /// Which cells hold anything. One whose rows sum to 0 does.
    pub held: Vec<bool>,
}

/// The most groups a mark is split into. A column with more values than this is
/// one of measurements, and not of kinds: its later values share the last group,
/// so no row is lost and the grids stay within memory.
pub(super) const MOST_GROUPS: usize = 100;

/// What each row of `batch` is called in `column`, for telling the groups it
/// splits a mark into apart. A time is written out as DuckDB's type prints it.
pub(super) fn group_labels(batch: &RecordBatch, column: &str) -> Option<Vec<Option<String>>> {
    column_as_labels(batch, column).or_else(|| {
        let values = batch.column_by_name(column)?;
        let text = arrow::compute::cast(values, &DataType::Utf8).ok()?;
        let text = text.as_any().downcast_ref::<arrow::array::StringArray>()?;
        Some(text.iter().map(|v| v.map(str::to_string)).collect())
    })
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
    grids_of(batch, group.as_slice(), None, bandwidth, frame)
}

/// [`density_grids`], one for each set of values of `groups`, with the cells that
/// hold no rows filled as `interpolate` says before any smoothing.
pub(super) fn grids_of(
    batch: &RecordBatch,
    groups: &[&str],
    interpolate: Option<Interpolate>,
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
    let labels: Vec<_> = groups
        .iter()
        .filter_map(|column| group_labels(batch, column))
        .collect();
    let mut names: Vec<Vec<Option<&str>>> = Vec::new();
    let mut grids: Vec<DensityGrid> = Vec::new();
    for row in 0..batch.num_rows() {
        let (Some(i), Some(j), Some(value)) = (whole(across[row]), whole(up[row]), density[row])
        else {
            continue;
        };
        if i >= nx || j >= ny {
            continue;
        }
        let name: Vec<_> = labels.iter().map(|l| l[row].as_deref()).collect();
        let known = names.iter().position(|n| *n == name);
        let full = (names.len() == MOST_GROUPS).then(|| names.len() - 1);
        let at = known.or(full).unwrap_or_else(|| {
            names.push(name);
            grids.push(DensityGrid {
                nx,
                ny,
                row,
                cells: vec![0.0; nx * ny],
                held: vec![false; nx * ny],
            });
            grids.len() - 1
        });
        grids[at].cells[j * nx + i] += value;
        grids[at].held[j * nx + i] = true;
    }
    if let Some(how) = interpolate {
        for grid in &mut grids {
            let cells = grid.cells.iter().zip(&grid.held).enumerate();
            let samples: Vec<Sample> = cells
                .filter(|(_, (_, held))| **held)
                .map(|(at, (value, _))| (at % nx, at / nx, *value))
                .collect();
            grid.cells = filled(how, &samples, nx, ny);
            grid.held.fill(true);
        }
    }
    if bandwidth > 0.0 {
        #[allow(clippy::cast_precision_loss)]
        let sigma = |n: usize, pixels: f64| bandwidth * (n.max(1) - 1) as f64 / pixels.max(1.0);
        for grid in &mut grids {
            smooth(grid, sigma(nx, frame.0), sigma(ny, frame.1));
            for (held, value) in grid.held.iter_mut().zip(&grid.cells) {
                *held |= *value != 0.0;
            }
        }
    }
    grids
}

/// Smooth `grid` by a Gaussian of `across` and `up` cells, with nothing beyond
/// its edges.
pub(super) fn smooth(grid: &mut DensityGrid, across: f64, up: f64) {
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
    /// Whether the ramp leaves a cell with nothing in it clear, as a `raster`
    /// does, where a surface over the whole plot paints it in the low colour.
    pub gaps: bool,
}

impl PixelGridRenderer {
    /// As Mosaic chooses: the density is the colour where the file asks for it,
    /// or where it names no colour and the plot has a scheme, and otherwise how
    /// solid the colour is. A `raster` or a `heatmap` that names no colour, or
    /// that colours its cells by a summary of their rows, is drawn along the
    /// ramp whatever the size of its cells.
    fn paint(batch: &RecordBatch, channel_map: &ChannelMap) -> Paint {
        let options = channel_map.specialist();
        let density = options.grid().is_some();
        match channel_map.get(Channel::Fill).filter(|column| {
            // A count of the cell's rows is its density.
            !(density && *column == DENSITY_COUNT_COL)
        }) {
            _ if channel_map.colour(Channel::Fill).is_some() => Paint::Solid,
            Some(DENSITY_WORD) => Paint::Ramp,
            Some(column) if density && batch.schema().index_of(column).is_err() => Paint::Ramp,
            None if density || options.plot_has_scheme() => Paint::Ramp,
            _ => Paint::Solid,
        }
    }

    fn group(channel_map: &ChannelMap) -> Option<&str> {
        channel_map.get(Channel::Fill).filter(|column| {
            *column != DENSITY_WORD
                && !(channel_map.specialist().grid().is_some() && *column == DENSITY_COUNT_COL)
        })
    }

    fn grids(batch: &RecordBatch, channel_map: &ChannelMap, frame: (f64, f64)) -> Vec<DensityGrid> {
        let options = channel_map.specialist();
        let interpolate = options
            .grid()
            .and_then(|_| Interpolate::from_wire(options.text("interpolate")?));
        let group = Self::group(channel_map);
        grids_of(
            batch,
            group.as_slice(),
            interpolate,
            options.bandwidth(),
            frame,
        )
    }
}

/// The greatest density of `grids`, at least 0.
pub(super) fn greatest(grids: &[DensityGrid]) -> f64 {
    grids
        .iter()
        .flat_map(|g| &g.cells)
        .copied()
        .fold(0.0, f64::max)
}

/// Where a grid stands in the plot, in pixels.
pub(super) struct Placed {
    pub(super) left: f64,
    pub(super) right: f64,
    pub(super) bottom: f64,
    pub(super) top: f64,
}

/// The pixels the grid of `batch` covers: between its ends, or the whole frame
/// where an axis has one value and so no width.
pub(super) fn placed(batch: &RecordBatch, scales: &ScaleSet) -> Option<Placed> {
    let frame = frame(scales)?;
    let span = |names: [&str; 2], channel: Channel, whole: (f64, f64)| {
        let scale = scales.get(channel)?;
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
    let (left, right) = span(X_ENDS, Channel::X, (frame.x0, frame.x1))?;
    let (bottom, top) = span(Y_ENDS, Channel::Y, (frame.y1, frame.y0))?;
    Some(Placed {
        left,
        right,
        bottom,
        top,
    })
}

/// The colour `channel` gives the group whose first row is `row`: the one the
/// file writes, or the one its column's value has: a category's own, or a
/// number's place along the ramp [`fit_group_ramp`] makes. `None` without any.
pub(super) fn group_colour(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
    channel: Channel,
    row: usize,
) -> Option<Color> {
    channel_map.colour_in(channel, scales.ink()).or_else(|| {
        let name = channel_map
            .get(channel)
            .filter(|n| *n != DENSITY_COUNT_COL)?;
        let (column, scale) = (batch.column_by_name(name)?, scales.get(channel)?);
        let category = CategoryColumn::of(scale, column.as_ref());
        match category {
            Some(categories) => categories.colour(row),
            // A `denseLine` or a `rasterTile` colours no group by a number.
            None => channel_map
                .specialist()
                .grid()
                .and_then(|_| number_colour(column.as_ref(), scale, row)),
        }
    })
}

/// Where the number in `row` of `column` stands along the ramp `scale`.
pub(super) fn number_colour(column: &dyn Array, scale: &Scale, row: usize) -> Option<Color> {
    if matches!(scale, Scale::Colour { .. }) {
        return None;
    }
    let value = array_as_f64(column.slice(row, 1).as_ref())?;
    Some(Color::new(scale.map_continuous((*value.first()?)?)))
}

/// Give each of `channels` that splits the mark by a number a ramp over that
/// column's values, so each group has a colour of its own.
pub(super) fn fit_group_ramp(
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    channels: &[Channel],
    scheme: SequentialScheme,
) {
    for &channel in channels {
        let Some(name) = channel_map.get(channel).filter(|name| {
            channel_map.colour(channel).is_none()
                && ![DENSITY_WORD, DENSITY_COUNT_COL].contains(name)
        }) else {
            continue;
        };
        let Some(values) = column_as_f64(batch, name) else {
            continue;
        };
        let ends = values.into_iter().flatten().filter(|v| v.is_finite()).fold(
            None,
            |ends: Option<(f64, f64)>, v| {
                Some(ends.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))))
            },
        );
        if let Some((lo, hi)) = ends {
            merge_ramp(scales, channel, lo, hi, scheme);
        }
    }
}

/// The two ends of an axis of the grid, in the column's own type.
fn ends(batch: &RecordBatch, names: [&str; 2]) -> Option<ArrayRef> {
    if batch.num_rows() == 0 {
        return None;
    }
    let first = |name: &str| Some(batch.column_by_name(name)?.slice(0, 1));
    let (lo, hi) = (first(names[0])?, first(names[1])?);
    let two = arrow::compute::concat(&[lo.as_ref(), hi.as_ref()]).ok()?;
    // An axis is made over a number of double precision, and over no other float.
    match two.data_type() {
        DataType::Float16 | DataType::Float32 => {
            arrow::compute::cast(&two, &DataType::Float64).ok()
        }
        _ => Some(two),
    }
}

/// Run the axes over the grid's ends, which the query returns in the columns'
/// own types.
pub(super) fn fit_axes(
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    if scales.navigated() {
        return;
    }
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

/// What each cell of `batch` is named, where its rows are summed up by a name and
/// not by a number: `fill: { mode: kind }`.
fn names_of_cells(batch: &RecordBatch) -> Option<&ArrayRef> {
    batch.column_by_name(VALUE).filter(|column| {
        matches!(
            column.data_type(),
            DataType::Utf8 | DataType::Boolean | DataType::Date32
        )
    })
}

/// Draw `pixels`, `size` across and up with the top row first, over `at`, as the
/// mark's row `row` is painted.
fn draw_picture(
    scene: &mut Scene,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    at: &Placed,
    row: usize,
    size: (usize, usize),
    pixels: Vec<u8>,
) {
    #[allow(clippy::cast_possible_truncation)]
    let (width, height) = (size.0 as u32, size.1 as u32);
    let image = ImageData {
        data: Blob::from(pixels),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::Alpha,
        width,
        height,
    };
    let quality = match channel_map.specialist().text("imageRendering") {
        Some("pixelated" | "crisp-edges" | "-moz-crisp-edges") => ImageQuality::Low,
        _ => ImageQuality::Medium,
    };
    let painter = crate::paint::Paint::of(channel_map, batch, Stroke::default());
    let alpha = painter.fill_colour(Color::BLACK, row).components[3];
    let brush = ImageBrush::new(image)
        .with_quality(quality)
        .with_alpha(alpha);
    let over = Affine::new([
        (at.right - at.left) / f64::from(width),
        0.0,
        0.0,
        (at.bottom - at.top) / f64::from(height),
        at.left,
        at.top,
    ]);
    let whole = Rect::from_points((at.left, at.top), (at.right, at.bottom));
    let layer = painter.begin_layer(scene, whole);
    scene.draw_image(&brush, painter.place() * over);
    crate::paint::Paint::end_picture(scene, layer);
}

impl PixelGridRenderer {
    /// Paint each cell in the colour of its name. A name cannot be smoothed, or
    /// worked out between two others, so each cell is as the query returns it.
    fn draw_names(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        names: &ArrayRef,
    ) {
        let (Some(at), Some(colours)) = (
            placed(batch, scales),
            scales
                .get(Channel::Fill)
                .and_then(|scale| CategoryColumn::of(scale, names.as_ref())),
        ) else {
            return;
        };
        let numbers = |name| column_as_f64(batch, name);
        let (Some(nx), Some(ny), Some(across), Some(up)) = (
            numbers(SIZE[0]),
            numbers(SIZE[1]),
            numbers(CELL[0]),
            numbers(CELL[1]),
        ) else {
            return;
        };
        let whole = |v: Option<f64>| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            v.filter(|v| *v >= 0.0).map(|v| v as usize)
        };
        let (Some(nx), Some(ny)) = (
            nx.first().copied().and_then(whole),
            ny.first().copied().and_then(whole),
        ) else {
            return;
        };
        let mut pixels = vec![0; nx * ny * 4];
        for row in 0..batch.num_rows() {
            let (Some(i), Some(j)) = (whole(across[row]), whole(up[row])) else {
                continue;
            };
            if i >= nx || j >= ny || names.is_null(row) {
                continue;
            }
            let Some(colour) = colours.colour(row) else {
                continue;
            };
            let rgba = colour.to_rgba8();
            let from = ((ny - 1 - j) * nx + i) * 4;
            pixels[from..from + 4].copy_from_slice(&[rgba.r, rgba.g, rgba.b, rgba.a]);
        }
        draw_picture(scene, batch, channel_map, &at, 0, (nx, ny), pixels);
    }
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
        fit_axes(scales, batch, channel_map, x_range, y_range);
        if names_of_cells(batch).is_some() {
            let mut own = ChannelMap::new();
            own.insert(Channel::Fill, VALUE.to_string());
            let own = infer_scales_in(batch, &own, x_range, y_range, scales.ink());
            if let (None, Some(names)) = (scales.get(Channel::Fill), own.get(Channel::Fill)) {
                scales.insert(Channel::Fill, names.clone());
            }
            return;
        }
        if !matches!(Self::paint(batch, channel_map), Paint::Ramp) {
            if channel_map.specialist().grid().is_some() {
                let fill = [Channel::Fill];
                fit_group_ramp(scales, batch, channel_map, &fill, self.colouring.scheme);
            }
            return;
        }
        let frame = ((x_range.1 - x_range.0).abs(), (y_range.1 - y_range.0).abs());
        let grids = Self::grids(batch, channel_map, frame);
        let values: Vec<f64> = grids
            .into_iter()
            .flat_map(|g| g.cells.into_iter().zip(g.held))
            .filter(|(_, held)| !self.gaps || *held)
            .map(|(value, _)| value)
            .collect();
        if values.is_empty() {
            return;
        }
        let schema = Schema::new(vec![Field::new(DENSITY_WORD, DataType::Float64, false)]);
        let Ok(densities) = RecordBatch::try_new(
            Arc::new(schema),
            vec![Arc::new(Float64Array::from(values)) as ArrayRef],
        ) else {
            return;
        };
        let mut by_density = ChannelMap::new();
        by_density.insert(Channel::Fill, DENSITY_WORD.to_string());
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
        let Some(frame) = frame(scales) else {
            return;
        };
        if let Some(names) = names_of_cells(batch) {
            self.draw_names(scene, batch, channel_map, scales, names);
            return;
        }
        let grids = Self::grids(batch, channel_map, (frame.width(), frame.height()));
        let most = greatest(&grids);
        let paint = Self::paint(batch, channel_map);
        if grids.is_empty() || (most <= 0.0 && matches!(paint, Paint::Solid)) {
            return;
        }
        let Some(at) = placed(batch, scales) else {
            return;
        };
        let ramp = scales
            .get(Channel::Fill)
            .filter(|scale| matches!(paint, Paint::Ramp) && !matches!(scale, Scale::Colour { .. }));
        for grid in &grids {
            let ink = group_colour(batch, channel_map, scales, Channel::Fill, grid.row)
                .unwrap_or(scales.ink().mark_default);
            let mut pixels = Vec::with_capacity(grid.cells.len() * 4);
            for j in (0..grid.ny).rev() {
                let row = j * grid.nx..(j + 1) * grid.nx;
                for (value, held) in grid.cells[row.clone()].iter().zip(&grid.held[row]) {
                    let colour = match ramp {
                        Some(_) if self.gaps && !held => Color::TRANSPARENT,
                        Some(ramp) => Color::new(ramp.map_continuous(*value)),
                        None =>
                        {
                            #[allow(clippy::cast_possible_truncation)]
                            ink.multiply_alpha(
                                (value / most.max(f64::MIN_POSITIVE)).clamp(0.0, 1.0) as f32,
                            )
                        }
                    };
                    let rgba = colour.to_rgba8();
                    pixels.extend_from_slice(&[rgba.r, rgba.g, rgba.b, rgba.a]);
                }
            }
            draw_picture(
                scene,
                batch,
                channel_map,
                &at,
                grid.row,
                (grid.nx, grid.ny),
                pixels,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::Float32Array;

    /// A column of single-precision numbers has an axis over its grid, as one of
    /// whole numbers does.
    #[test]
    fn single_precision_ends_make_an_axis() {
        let names = [X_ENDS[0], X_ENDS[1], Y_ENDS[0], Y_ENDS[1]];
        let fields: Vec<_> = names
            .iter()
            .map(|name| Field::new(*name, DataType::Float32, true))
            .collect();
        let columns = [0.5_f32, 24.0, -3.0, 9.0]
            .map(|end| Arc::new(Float32Array::from(vec![end])) as ArrayRef);
        let batch = RecordBatch::try_new(Arc::new(Schema::new(fields)), columns.to_vec())
            .expect("the ends");
        let mut scales = ScaleSet::default();
        fit_axes(
            &mut scales,
            &batch,
            &ChannelMap::new(),
            (0.0, 100.0),
            (100.0, 0.0),
        );
        let x = scales.get(Channel::X).expect("an x axis");
        assert_eq!((x.domain_min(), x.domain_max()), (Some(0.5), Some(24.0)));
        assert!(scales.get(Channel::Y).is_some());
    }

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

    /// A grid of one row of two cells, with `groups` as each row's group: the
    /// first row in the first cell, and one more row in the second for the rest.
    fn split_by(groups: ArrayRef) -> RecordBatch {
        let rows = groups.len();
        let same = |value: f64| Arc::new(Float64Array::from(vec![value; rows])) as ArrayRef;
        let across = (0..rows).map(|row| f64::from(u8::from(row > 0)));
        let columns = vec![
            (SIZE[0], same(2.0)),
            (SIZE[1], same(1.0)),
            (
                CELL[0],
                Arc::new(Float64Array::from_iter_values(across)) as _,
            ),
            (CELL[1], same(0.0)),
            (DENSITY_COUNT_COL, same(1.0)),
            ("g", groups),
        ];
        RecordBatch::try_from_iter(columns).expect("the cells")
    }

    /// Times split a mark as names do, and a column of measurements stops at
    /// [`MOST_GROUPS`] grids without losing a row.
    #[test]
    fn each_value_has_its_own_grid_up_to_a_limit() {
        let held = |batch: &RecordBatch| {
            let grids = grids_of(batch, &["g"], None, 0.0, (100.0, 100.0));
            let rows: f64 = grids.iter().flat_map(|g| &g.cells).sum();
            (grids.len(), rows)
        };
        let times = arrow::array::TimestampMicrosecondArray::from(vec![0, 1_000_000, 0]);
        assert_eq!(held(&split_by(Arc::new(times))), (2, 3.0));
        let many = Float64Array::from_iter_values((0..250).map(f64::from));
        let many = split_by(Arc::new(many));
        assert_eq!(held(&many), (MOST_GROUPS, 250.0));
        // Filling the cells between keeps what the last grid's own cell holds.
        let filled = grids_of(
            &many,
            &["g"],
            Some(Interpolate::Nearest),
            0.0,
            (100.0, 100.0),
        );
        assert_eq!(filled[MOST_GROUPS - 1].cells, [151.0, 151.0]);
    }
}

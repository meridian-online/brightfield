//! A grid of pixel-sized cells over the plot, drawn as one picture for each
//! group: `denseLine`, `rasterTile`, and a `raster` or `heatmap` whose file sizes
//! or groups its cells. `grid_field` draws the same grid as contours and points.

use std::sync::{Arc, Mutex};

use arrow::array::{Array, ArrayRef, Float64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::DENSITY_WORD;
use brightfield_spec::vocab::MarkKind;
use kurbo::{Affine, Rect, Stroke};
use peniko::{Blob, Color, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::scale::{anchor_scale, infer_scales_in, ColourScale, Scale, ScaleSet, SequentialScheme};

use super::dot::DotRenderer;
use super::grid_field::split_columns;
use super::grid_groups::{as_words, group_labels, most_grids, note_work, Division, Groups};
use super::grid_interpolate::{filled, Interpolate, Sample};
use super::grid_smooth::smooth;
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

/// How a mark's rows are split into grids.
#[derive(Clone, Copy)]
pub(super) struct Split<'a> {
    /// The columns whose values each have a grid.
    pub(super) columns: &'a [&'a str],
    /// Whether the mark is one of the densities. A `denseLine` and a `rasterTile`
    /// keep to the rules they were first drawn by, which no option of theirs
    /// asks to change.
    pub(super) density: bool,
}

impl Split<'_> {
    /// What each row is called in each of the columns.
    ///
    /// A `denseLine` or a `rasterTile` does not split by a column of times, which
    /// has no names there.
    fn labels(&self, batch: &RecordBatch) -> Vec<Vec<Option<String>>> {
        let names = |column: &&str| {
            if self.density {
                group_labels(batch, column)
            } else {
                column_as_labels(batch, column)
            }
        };
        self.columns.iter().filter_map(names).collect()
    }
}

/// Where the rows of a grid's batch stand: the size of the grid, and the cell of
/// each row that is in it.
struct Cells {
    nx: usize,
    ny: usize,
    /// Each row, with the place of its cell among the grid's.
    rows: Vec<(usize, usize)>,
}

fn cells_of(batch: &RecordBatch) -> Option<Cells> {
    let numbers = |name| column_as_f64(batch, name);
    let whole = |v: Option<f64>| {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        v.filter(|v| *v >= 0.0).map(|v| v as usize)
    };
    let side = |name| whole(numbers(name)?.first().copied()?);
    let (nx, ny) = (side(SIZE[0])?, side(SIZE[1])?);
    let (across, up) = (numbers(CELL[0])?, numbers(CELL[1])?);
    let rows = (0..batch.num_rows())
        .filter_map(|row| {
            let (i, j) = (whole(across[row])?, whole(up[row])?);
            (i < nx && j < ny).then_some((row, j * nx + i))
        })
        .collect();
    Some(Cells { nx, ny, rows })
}

/// The rows of a grid's batch that are split between its groups, what each row is
/// called, and how many groups have a grid. `None` for a batch that is no grid,
/// or whose cells are coloured by a name.
pub(super) fn split(
    kind: MarkKind,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
) -> Option<Division> {
    if !is_grid(batch) || names_of_cells(batch).is_some() {
        return None;
    }
    let columns = match kind {
        MarkKind::Contour | MarkKind::Density => split_columns(batch, channel_map),
        _ => PixelGridRenderer::group(channel_map).into_iter().collect(),
    };
    let split = Split {
        columns: &columns,
        density: channel_map.specialist().grid().is_some(),
    };
    let cells = cells_of(batch)?;
    let most = most_grids(cells.nx * cells.ny, split.density);
    let rows = cells.rows.into_iter().map(|(row, _)| row).collect();
    Some(Division {
        rows,
        labels: split.labels(batch),
        most,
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
    let split = Split {
        columns: group.as_slice(),
        density: false,
    };
    grids_of(batch, split, None, bandwidth, frame)
}

/// [`density_grids`], one for each set of values of `split`, with the cells that
/// hold no rows filled as `interpolate` says before any smoothing.
///
/// A mark has no more grids than [`most_grids`] says, and the values past the
/// last share it.
pub(super) fn grids_of(
    batch: &RecordBatch,
    split: Split<'_>,
    interpolate: Option<Interpolate>,
    bandwidth: f64,
    frame: (f64, f64),
) -> Vec<DensityGrid> {
    let (Some(Cells { nx, ny, rows }), Some(density)) =
        (cells_of(batch), column_as_f64(batch, DENSITY_COUNT_COL))
    else {
        return Vec::new();
    };
    note_work();
    let labels = split.labels(batch);
    // Rows of a group that has no name are one to a cell only by chance, and the
    // last of them is the one these marks draw.
    let last = !split.density && labels.len() < split.columns.len();
    let mut groups = Groups::new(&labels, most_grids(nx * ny, split.density));
    let mut grids: Vec<DensityGrid> = Vec::new();
    for (row, cell) in rows {
        let Some(value) = density[row] else {
            continue;
        };
        let at = groups.place(row);
        if at == grids.len() {
            grids.push(DensityGrid {
                nx,
                ny,
                row,
                cells: vec![0.0; nx * ny],
                held: vec![false; nx * ny],
            });
        }
        let grid = &mut grids[at];
        if last {
            grid.cells[cell] = value;
        } else {
            grid.cells[cell] += value;
        }
        grid.held[cell] = true;
    }
    #[allow(clippy::cast_precision_loss)]
    let sigma = |n: usize, pixels: f64| bandwidth * (n.max(1) - 1) as f64 / pixels.max(1.0);
    for grid in &mut grids {
        if let Some(how) = interpolate {
            let cells = grid.cells.iter().zip(&grid.held).enumerate();
            let samples: Vec<Sample> = cells
                .filter(|(_, (_, held))| **held)
                .map(|(at, (value, _))| (at % nx, at / nx, *value))
                .collect();
            grid.cells = filled(how, &samples, nx, ny);
            grid.held.fill(true);
        }
        if bandwidth > 0.0 {
            let (across, up) = (sigma(nx, frame.0), sigma(ny, frame.1));
            smooth(&mut grid.cells, nx, across, up, !split.density);
            for (held, value) in grid.held.iter_mut().zip(&grid.cells) {
                *held |= *value != 0.0;
            }
        }
    }
    grids
}

/// The grids worked out as a plot's scales were fitted, kept until the mark is
/// drawn on them so they are not worked out twice.
#[derive(Clone, Default)]
pub(super) struct HeldGrids(Arc<Mutex<Option<Held>>>);

struct Held {
    /// A column of the rows the grids are of, which tells them from any others.
    of: ArrayRef,
    frame: (f64, f64),
    grids: Vec<DensityGrid>,
}

impl std::fmt::Debug for HeldGrids {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeldGrids")
    }
}

impl HeldGrids {
    /// Keep `grids`, worked out from `batch` over a plot `frame` pixels across
    /// and up, in place of any kept before.
    pub(super) fn keep(&self, batch: &RecordBatch, frame: (f64, f64), grids: Vec<DensityGrid>) {
        if let (Some(of), Ok(mut held)) = (batch.column_by_name(CELL[0]), self.0.lock()) {
            let of = Arc::clone(of);
            *held = Some(Held { of, frame, grids });
        }
    }

    /// The grids kept for `batch` over `frame`, which are kept no longer, or what
    /// `work_out` gives.
    pub(super) fn take_or(
        &self,
        batch: &RecordBatch,
        frame: (f64, f64),
        work_out: impl FnOnce() -> Vec<DensityGrid>,
    ) -> Vec<DensityGrid> {
        let held = self.0.lock().ok().and_then(|mut held| held.take());
        let same = |held: &Held| {
            held.frame == frame
                && batch
                    .column_by_name(CELL[0])
                    .is_some_and(|of| Arc::ptr_eq(of, &held.of))
        };
        held.filter(same).map_or_else(work_out, |held| held.grids)
    }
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
        let split = Split {
            columns: group.as_slice(),
            density: options.grid().is_some(),
        };
        grids_of(batch, split, interpolate, options.bandwidth(), frame)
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
/// number's place along the ramp [`fit_group_ramp`] makes. The group with no value
/// has the colour of none (`a_group_with_no_value_has_the_colour_of_none`), except
/// on the two tiled marks, which keep the one they always had
/// (`the_tiled_marks_colour_no_value_as_they_always_did`). `None` without any.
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
        let column = batch.column_by_name(name)?;
        // A `denseLine` and a `rasterTile` have no grid of their own.
        let density = channel_map.specialist().grid().is_some();
        if density && column.is_null(row) {
            return Some(scales.ink().null);
        }
        let scale = scales.get(channel)?;
        match CategoryColumn::of(scale, column.as_ref()) {
            Some(categories) => categories.colour(row),
            // A `denseLine` or a `rasterTile` colours no group by a number.
            None if density => number_colour(column.as_ref(), scale, row),
            None => None,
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
///
/// A category of an enum and a time are named as text, which is how the marks'
/// colours know them.
fn names_of_cells(batch: &RecordBatch) -> Option<ArrayRef> {
    let column = batch.column_by_name(VALUE)?;
    match column.data_type() {
        DataType::Utf8 | DataType::Boolean | DataType::Date32 => Some(Arc::clone(column)),
        DataType::Dictionary(..)
        | DataType::LargeUtf8
        | DataType::Utf8View
        | DataType::Date64
        | DataType::Time32(_)
        | DataType::Time64(_)
        | DataType::Timestamp(..) => as_words(column),
        _ => None,
    }
}

/// Whether the cells of `batch` are coloured by a name, which cannot be smoothed
/// or worked out between two others.
#[must_use]
pub fn cells_are_named(batch: &RecordBatch) -> bool {
    names_of_cells(batch).is_some()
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
        if let Some(names) = names_of_cells(batch) {
            let Ok(names) = RecordBatch::try_from_iter([(VALUE, names)]) else {
                return;
            };
            let mut own = ChannelMap::new();
            own.insert(Channel::Fill, VALUE.to_string());
            let own = infer_scales_in(&names, &own, x_range, y_range, scales.ink());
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
        let drawn = grids
            .iter()
            .flat_map(|g| g.cells.iter().zip(&g.held))
            .filter(|(_, held)| !self.gaps || **held)
            .map(|(value, _)| *value);
        // An even ramp is made from its two ends, and any other from all of them.
        let values: Vec<f64> = if self.colouring.colour_scale == ColourScale::Linear {
            let ends = drawn.fold(None, |ends: Option<(f64, f64)>, v| {
                Some(ends.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))))
            });
            ends.map(|(lo, hi)| vec![lo, hi]).unwrap_or_default()
        } else {
            drawn.collect()
        };
        channel_map.specialist().held().keep(batch, frame, grids);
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
            self.draw_names(scene, batch, channel_map, scales, &names);
            return;
        }
        let frame = (frame.width(), frame.height());
        let options = channel_map.specialist();
        let grids = options
            .held()
            .take_or(batch, frame, || Self::grids(batch, channel_map, frame));
        let most = greatest(&grids);
        let paint = Self::paint(batch, channel_map);
        let solid = matches!(paint, Paint::Solid) || options.grid().is_none();
        if grids.is_empty() || (most <= 0.0 && solid) {
            return;
        }
        let Some(at) = placed(batch, scales) else {
            return;
        };
        let ramp = scales
            .get(Channel::Fill)
            .filter(|scale| matches!(paint, Paint::Ramp) && !matches!(scale, Scale::Colour { .. }));
        for grid in grids {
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
    use super::super::MOST_GROUPS;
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

    /// A density split by `g`.
    const G: Split<'static> = Split {
        columns: &["g"],
        density: true,
    };

    /// Times split a mark as names do, and a column of measurements stops at
    /// [`MOST_GROUPS`] grids without losing a row.
    #[test]
    fn each_value_has_its_own_grid_up_to_a_limit() {
        let held = |batch: &RecordBatch| {
            let grids = grids_of(batch, G, None, 0.0, (100.0, 100.0));
            let rows: f64 = grids.iter().flat_map(|g| &g.cells).sum();
            (grids.len(), rows)
        };
        let times = arrow::array::TimestampMicrosecondArray::from(vec![0, 1_000_000, 0]);
        assert_eq!(held(&split_by(Arc::new(times))), (2, 3.0));
        let many = Float64Array::from_iter_values((0..250).map(f64::from));
        let many = split_by(Arc::new(many));
        assert_eq!(held(&many), (MOST_GROUPS, 250.0));
        // Filling the cells between keeps what the last grid's own cell holds.
        let filled = grids_of(&many, G, Some(Interpolate::Nearest), 0.0, (100.0, 100.0));
        assert_eq!(filled[MOST_GROUPS - 1].cells, [151.0, 151.0]);
    }

    /// A `denseLine` and a `rasterTile` have a grid for each name past the
    /// hundredth, and one grid for a column of times, as they had before the
    /// densities were drawn on the same grid.
    #[test]
    fn the_tiled_marks_split_as_they_always_did() {
        let grids =
            |groups: ArrayRef| density_grids(&split_by(groups), Some("g"), 0.0, (100.0, 100.0));
        let names = (0..250).map(|i| Some(format!("n{i}")));
        let names = arrow::array::StringArray::from_iter(names);
        assert_eq!(grids(Arc::new(names)).len(), 250);
        let times = arrow::array::TimestampMicrosecondArray::from(vec![0, 1_000_000, 0]);
        let one = grids(Arc::new(times));
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].cells, [1.0, 1.0]);
    }

    /// The colour each row of `groups` has on `channel` of a `mark` split by it.
    fn colours(mark: &str, channel: Channel, groups: &ArrayRef) -> Vec<Option<Color>> {
        let name = channel.wire_name();
        let text = format!(
            "plot:\n- {{ mark: {mark}, data: {{ from: t }}, x: a, y: b, width: 2, {name}: g }}\n"
        );
        let spec = brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
            .expect("parses")
            .spec;
        let Some(brightfield_spec::ast::Component::Plot(plot)) = &spec.root else {
            panic!("a plot");
        };
        let brightfield_spec::ast::Component::Mark(mark) = &plot.items[0] else {
            panic!("a mark");
        };
        let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
        let batch = split_by(Arc::clone(groups));
        let scales = infer_scales_in(
            &batch,
            &map,
            (0.0, 100.0),
            (100.0, 0.0),
            crate::ink::ChartInk::LIGHT,
        );
        (0..batch.num_rows())
            .map(|row| group_colour(&batch, &map, &scales, channel, row))
            .collect()
    }

    /// Columns whose last row has no value, and whose first has the one an empty
    /// slot reads as.
    fn with_a_null() -> [ArrayRef; 3] {
        [
            Arc::new(arrow::array::BooleanArray::from(vec![
                Some(false),
                Some(true),
                None,
            ])),
            Arc::new(arrow::array::StringArray::from(vec![
                Some(""),
                Some("b"),
                None,
            ])),
            Arc::new(arrow::array::Date32Array::from(vec![
                Some(0),
                Some(20_000),
                None,
            ])),
        ]
    }

    /// The group of the rows with no value is in the colour of no value, whatever
    /// the type of the column.
    #[test]
    fn a_group_with_no_value_has_the_colour_of_none() {
        let null = Some(crate::ink::ChartInk::LIGHT.null);
        let numbers = Arc::new(Float64Array::from(vec![Some(0.0), Some(5.0), None])) as ArrayRef;
        let nothing = Arc::new(arrow::array::StringArray::from(vec![None::<&str>; 2])) as ArrayRef;
        for (mark, channel) in [
            ("raster", Channel::Fill),
            ("heatmap", Channel::Fill),
            ("contour", Channel::Fill),
            ("contour", Channel::Stroke),
            ("density", Channel::Fill),
            ("density", Channel::Stroke),
        ] {
            for groups in with_a_null().iter().chain([&numbers]) {
                let found = colours(mark, channel, groups);
                let kind = groups.data_type();
                assert_eq!(found[2], null, "{mark} {channel:?} {kind}");
                assert!(!found[..2].contains(&null), "{mark} {channel:?} {kind}");
            }
            assert_eq!(colours(mark, channel, &nothing), [null, null], "{mark}");
        }
    }

    /// A `denseLine` and a `rasterTile` give the rows with no value the colour of
    /// what the empty slot reads as, as they did before the densities were drawn
    /// on the same grid. Where no row holds that, and for dates and numbers, it is
    /// the marks' own colour, which is no colour of the group's.
    #[test]
    fn the_tiled_marks_colour_no_value_as_they_always_did() {
        for mark in ["denseLine", "rasterTile"] {
            let [flags, words, dates] = with_a_null();
            for groups in [flags, words] {
                let found = colours(mark, Channel::Fill, &groups);
                assert!(found[0].is_some(), "{mark} {}", groups.data_type());
                assert_eq!(found[2], found[0], "{mark} {}", groups.data_type());
            }
            let named = arrow::array::StringArray::from(vec![Some("a"), Some("b"), None]);
            let numbers = Float64Array::from(vec![Some(0.0), Some(5.0), None]);
            for groups in [dates, Arc::new(named), Arc::new(numbers)] {
                let found = colours(mark, Channel::Fill, &groups);
                assert_eq!(found[2], None, "{mark} {}", groups.data_type());
            }
        }
    }

    /// The grids made for the scales are the ones drawn, once, and grids of other
    /// rows or of a plot of another size are not.
    #[test]
    fn grids_are_kept_from_the_scales_to_the_drawing() {
        let rows = |n: i64| split_by(Arc::new(arrow::array::Int64Array::from(vec![1, n])));
        let (batch, other) = (rows(2), rows(2));
        let size = (100.0, 50.0);
        let made = || grids_of(&batch, G, None, 0.0, size);
        let held = HeldGrids::default();
        held.keep(&batch, size, made());
        let kept = held.take_or(&batch.clone(), size, || panic!("they are kept"));
        assert_eq!(kept, made());
        assert!(held.take_or(&batch, size, Vec::new).is_empty());
        held.keep(&batch, size, made());
        assert!(held.take_or(&other, size, Vec::new).is_empty());
        held.keep(&batch, size, made());
        assert!(held.take_or(&batch, (100.0, 51.0), Vec::new).is_empty());
    }
}

//! What a `contour` and a `density` draw of a smoothed field: lines and bands at
//! its levels, or a point on each of its cells.
//!
//! The field is either the hundred-cell one a mark takes when its file leaves
//! its cells alone, or the grid of pixel-sized cells Mosaic counts
//! ([`super::pixel_grid`]), and both are drawn here.

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::DENSITY_WORD;
use kurbo::{Affine, BezPath, Rect, Shape as _};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::contour::{contour_area, contour_polylines};
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet, SequentialScheme};
use crate::symbol::{symbol_path, Symbol};

use super::grid_interpolate::Interpolate;
use super::outline::outline_stroke;
use super::pixel_grid::{greatest, grids_of, group_colour, placed, DensityGrid, Placed, Split};
use super::raster::merge_measured_ramp;
use super::specialist::frame;
use super::{constant_ink, DENSITY_COUNT_COL, DOT_RADIUS};

/// A field of densities over the plot.
pub(super) struct Field<'a> {
    /// The row whose group it is.
    pub(super) row: usize,
    /// The densities, the first row of cells first.
    pub(super) values: &'a [f64],
    /// Where the middle of each column of cells is.
    pub(super) xs: Vec<f64>,
    /// Where the middle of each row of cells is.
    pub(super) ys: Vec<f64>,
    /// The ends of the field on x, then on y.
    pub(super) edges: [f64; 4],
    /// The scales that place the field, for one in the columns' own units.
    /// `None` for one in pixels already.
    pub(super) scales: Option<(&'a Scale, &'a Scale)>,
}

impl Field<'_> {
    /// `points` as one line over the plot, closed or left open.
    fn path(&self, line: &[(f64, f64)], closed: bool, path: &mut BezPath) {
        let mut points = line
            .iter()
            .map(|&(x, y)| match self.scales {
                Some((across, up)) => (across.map_f64(x), up.map_f64(y)),
                None => (x, y),
            })
            .filter(|(x, y)| x.is_finite() && y.is_finite());
        let Some(first) = points.next() else {
            return;
        };
        path.move_to(first);
        for point in points {
            path.line_to(point);
        }
        if closed {
            path.close_path();
        }
    }
}

/// What a channel of a contour is coloured by.
#[derive(Clone, Copy, PartialEq)]
enum Ink {
    /// The density at the level, along the plot's ramp.
    Level,
    /// One colour for the group.
    Group(Color),
    /// Nothing is drawn.
    None,
}

/// Whether `channel` asks for the density itself.
pub(super) fn by_density(channel_map: &ChannelMap, channel: Channel) -> bool {
    channel_map.colour(channel).is_none() && channel_map.get(channel) == Some(DENSITY_WORD)
}

/// Put the levels of a contour that is coloured by them on the fill ramp, from
/// nothing to the highest, so a band and the ramp's legend agree.
pub(super) fn fit_level_ramp(
    scales: &mut ScaleSet,
    channel_map: &ChannelMap,
    levels: &[f64],
    scheme: SequentialScheme,
) {
    let coloured = [Channel::Fill, Channel::Stroke]
        .iter()
        .any(|channel| by_density(channel_map, *channel));
    if let Some(top) = levels.last().filter(|_| coloured) {
        merge_measured_ramp(scales, 0.0, *top, scheme);
    }
}

/// Draw `fields` at `levels`. A contour that colours its `fill` by the density
/// or by a group is bands, each drawn over the one below it; any other is lines.
pub(super) fn draw_levels(
    scene: &mut Scene,
    paint: &Paint,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
    fields: &[Field<'_>],
    levels: &[f64],
) {
    let ramp = scales
        .get(Channel::Fill)
        .filter(|scale| !matches!(scale, Scale::Colour { .. }));
    for field in fields {
        let ink = |channel| {
            if by_density(channel_map, channel) {
                return Ink::Level;
            }
            group_colour(batch, channel_map, scales, channel, field.row)
                .map_or(Ink::None, Ink::Group)
        };
        let constant = channel_map.colour(Channel::Fill).is_some();
        let fill = if constant {
            // One colour is the lines', as it is for a mark with no bands.
            Ink::None
        } else {
            ink(Channel::Fill)
        };
        let stroke = match ink(Channel::Stroke) {
            Ink::None if fill == Ink::None => Ink::Group(constant_ink(channel_map, scales.ink())),
            written => written,
        };
        let colour = |ink: Ink, level: f64| match ink {
            Ink::Level => Some(ramp.map_or(scales.ink().mark_default, |ramp| {
                Color::new(ramp.map_continuous(level))
            })),
            Ink::Group(colour) => Some(colour),
            Ink::None => None,
        };
        for &level in levels {
            if let Some(colour) = colour(fill, level) {
                let mut area = BezPath::new();
                for ring in contour_area(field.values, &field.xs, &field.ys, field.edges, level) {
                    field.path(&ring, true, &mut area);
                }
                paint.fill(scene, field.row, &area, colour);
            }
            let Some(colour) = colour(stroke, level) else {
                continue;
            };
            let (rows, cols) = (field.ys.len(), field.xs.len());
            for line in contour_polylines(field.values, rows, cols, &field.xs, &field.ys, level) {
                let mut path = BezPath::new();
                field.path(&line, false, &mut path);
                if !path.is_empty() {
                    paint.stroke(scene, field.row, &path, colour);
                }
            }
        }
    }
}

/// The levels Mosaic draws a field whose greatest density is `most` at, for a
/// written `thresholds`: that many steps from nothing to the greatest, with no
/// line at either end.
#[allow(clippy::cast_precision_loss)]
pub(super) fn pixel_levels(most: f64, thresholds: usize) -> Vec<f64> {
    if most <= 0.0 {
        return Vec::new();
    }
    (1..thresholds)
        .map(|i| most * i as f64 / thresholds as f64)
        .collect()
}

/// The columns that split a `contour` or a `density`: what its `fill` and its
/// `stroke` name.
pub(super) fn split_columns(channel_map: &ChannelMap) -> Vec<&str> {
    let mut groups: Vec<&str> = Vec::new();
    for channel in [Channel::Fill, Channel::Stroke] {
        let named = channel_map.get(channel).filter(|column| {
            channel_map.colour(channel).is_none()
                && ![DENSITY_WORD, DENSITY_COUNT_COL].contains(column)
                && !groups.contains(column)
        });
        groups.extend(named);
    }
    groups
}

/// The grids of a `contour` or a `density` whose cells are sized in pixels,
/// smoothed over a plot `frame` pixels across and up.
pub(super) fn pixel_grids(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    frame: (f64, f64),
) -> Vec<DensityGrid> {
    let options = channel_map.specialist();
    options.held().take_or(batch, frame, || {
        let columns = split_columns(channel_map);
        let split = Split {
            columns: &columns,
            density: true,
        };
        grids_of(
            batch,
            split,
            options.text("interpolate").and_then(Interpolate::from_wire),
            options.bandwidth(),
            frame,
        )
    })
}

/// The size of the plot the grid is smoothed over, in pixels.
pub(super) fn frame_size(scales: &ScaleSet) -> Option<(f64, f64)> {
    let frame = frame(scales)?;
    Some((frame.width(), frame.height()))
}

/// `grids` as fields over the pixels `batch` covers: the middle of each cell is
/// `offset` cells past its start, in an axis of `n - pad` cells.
pub(super) fn pixel_fields<'a>(
    grids: &'a [DensityGrid],
    batch: &RecordBatch,
    scales: &ScaleSet,
    pad: f64,
    offset: f64,
) -> Vec<Field<'a>> {
    let Some(Placed {
        left,
        right,
        bottom,
        top,
    }) = placed(batch, scales)
    else {
        return Vec::new();
    };
    #[allow(clippy::cast_precision_loss)]
    let places = |n: usize, lo: f64, hi: f64| -> Vec<f64> {
        let step = (hi - lo) / (n as f64 - pad).max(1.0);
        (0..n).map(|i| lo + (i as f64 + offset) * step).collect()
    };
    grids
        .iter()
        .map(|grid| Field {
            row: grid.row,
            values: &grid.cells,
            xs: places(grid.nx, left, right),
            ys: places(grid.ny, bottom, top),
            edges: [left, right, bottom, top],
            scales: None,
        })
        .collect()
}

/// What a `density` draws on each cell.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Point {
    Circle,
    Hexagon,
    Cell,
}

impl Point {
    fn of(channel_map: &ChannelMap) -> Self {
        match channel_map.specialist().text("type") {
            Some("hexagon") => Self::Hexagon,
            Some("cell") => Self::Cell,
            _ => Self::Circle,
        }
    }
}

/// Draw a point on each cell of `fields`, as solid as the cell is dense. One
/// that holds less than a hundredth of the greatest density is left out.
pub(super) fn draw_points(
    scene: &mut Scene,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
    fields: &[Field<'_>],
) {
    let most = fields
        .iter()
        .flat_map(|field| field.values)
        .copied()
        .fold(0.0, f64::max);
    let paint = Paint::of(channel_map, batch, outline_stroke());
    let shape = Point::of(channel_map);
    let radius = DOT_RADIUS.max(2.0);
    let shown = |colour: &Color| colour.components[3] > 0.0;
    for field in fields {
        let named = |channel| group_colour(batch, channel_map, scales, channel, field.row);
        let stroke = named(Channel::Stroke).filter(shown);
        let fill = match named(Channel::Fill) {
            Some(colour) => Some(colour).filter(shown),
            None => stroke.is_none().then_some(scales.ink().mark_default),
        };
        let pitch = |places: &[f64]| match places {
            [first, second, ..] => (second - first).abs(),
            _ => 2.0 * radius,
        };
        let outline = match shape {
            Point::Circle => symbol_path(Symbol::Circle, radius),
            Point::Hexagon => symbol_path(Symbol::Hexagon, radius),
            Point::Cell => {
                let (w, h) = (pitch(&field.xs), pitch(&field.ys));
                Rect::new(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0).to_path(0.1)
            }
        };
        for (at, value) in field.values.iter().enumerate() {
            let share = value / most;
            if share.is_nan() || share <= 0.01 {
                continue;
            }
            let thinned = |ink: Option<Color>| {
                ink.map(|colour| {
                    let [r, g, b, _] = colour.components;
                    #[allow(clippy::cast_possible_truncation)]
                    Color::new([r, g, b, share as f32])
                })
            };
            let (x, y) = (field.xs[at % field.xs.len()], field.ys[at / field.xs.len()]);
            let path = Affine::translate((x, y)) * outline.clone();
            paint.draw(scene, field.row, &path, thinned(fill), thinned(stroke));
        }
    }
}

/// The greatest density of a contour's grids, for its levels.
pub(super) fn levels_of(grids: &[DensityGrid], channel_map: &ChannelMap) -> Vec<f64> {
    let written = channel_map.style().thresholds.map(|count| count as usize);
    pixel_levels(greatest(grids), written.unwrap_or(10))
}

#[cfg(test)]
mod tests {
    use super::pixel_levels;

    #[test]
    fn a_contours_levels_are_even_steps_with_none_at_either_end() {
        assert_eq!(pixel_levels(8.0, 4), [2.0, 4.0, 6.0]);
        assert!(pixel_levels(8.0, 1).is_empty());
        assert!(pixel_levels(0.0, 10).is_empty());
    }
}

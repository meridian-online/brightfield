//! What a `contour` and a `density` draw of a smoothed field: lines and bands at
//! its levels, or a point on each of its cells.
//!
//! The field is either the hundred-cell one a mark takes when its file leaves
//! its cells alone, or the grid of pixel-sized cells Mosaic counts
//! ([`super::pixel_grid`]), and both are drawn here.

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{NumberOrColumn, RowSelect, Series, SymbolOrColumn, DENSITY_WORD};
use kurbo::{Affine, BezPath, Rect, Shape as _};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::contour::{contour_area, contour_polylines};
use crate::paint::Paint;
use crate::scale::{Scale, ScaleSet, SequentialScheme};
use crate::symbol::Symbol;

use super::dot::{placed_symbol_path, DotRadius, DotRotate, DotSymbol};
use super::grid_interpolate::Interpolate;
use super::grid_order::{arranged, put_in_order, series_names, shown_groups, GridCell};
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
    let paints: Vec<(Ink, Ink)> = fields
        .iter()
        .map(|field| {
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
                Ink::None if fill == Ink::None => {
                    Ink::Group(constant_ink(channel_map, scales.ink()))
                }
                written => written,
            };
            (fill, stroke)
        })
        .collect();
    let colour = |ink: Ink, level: f64| match ink {
        Ink::Level => Some(ramp.map_or(scales.ink().mark_default, |ramp| {
            Color::new(ramp.map_continuous(level))
        })),
        Ink::Group(colour) => Some(colour),
        Ink::None => None,
    };
    for GridCell {
        field: at,
        density: level,
        ..
    } in lines_drawn(batch, channel_map, fields, levels)
    {
        let (field, (fill, stroke)) = (&fields[at], paints[at]);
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

/// The lines of a contour in the order they are drawn, each a level of a field:
/// the groups its `filter` keeps, sorted, reversed and picked from as the mark
/// asks. A contour has one place for its whole line and not one on x or y, so a
/// `select` by either picks nothing out.
fn lines_drawn(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    fields: &[Field<'_>],
    levels: &[f64],
) -> Vec<GridCell> {
    let shown = shown_groups(batch, channel_map);
    let mut lines: Vec<GridCell> = fields
        .iter()
        .enumerate()
        .filter(|(_, field)| shown.as_ref().is_none_or(|shown| shown[field.row]))
        .flat_map(|(at, field)| {
            levels.iter().map(move |&density| GridCell {
                field: at,
                row: field.row,
                place: (0, 0),
                density,
            })
        })
        .collect();
    put_in_order(&mut lines, batch, channel_map);
    // Lines coloured by their own level are each a series of one.
    let by_level = match (&channel_map.style().series, channel_map.get(Channel::Fill)) {
        (Series::ByColour, Some(_)) => by_density(channel_map, Channel::Fill),
        (Series::ByColour, None) => by_density(channel_map, Channel::Stroke),
        _ => false,
    };
    let last = match channel_map.style().select {
        Some(RowSelect::First) => false,
        Some(RowSelect::Last) => true,
        _ => return lines,
    };
    if by_level {
        return lines;
    }
    let mut seen = std::collections::HashSet::new();
    if last {
        lines.reverse();
    }
    let names = series_names(batch, channel_map);
    let series = |row: usize| names.as_ref().and_then(|names| names[row].clone());
    lines.retain(|line| seen.insert(series(line.row)));
    if last {
        lines.reverse();
    }
    lines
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

/// The columns that split a `contour` or a `density`, as
/// [`brightfield_spec::layout::density_groups`] names them for the query: those
/// of them `batch` holds.
pub(super) fn split_columns<'a>(batch: &RecordBatch, channel_map: &'a ChannelMap) -> Vec<&'a str> {
    let style = channel_map.style();
    let coloured = [Channel::Fill, Channel::Stroke]
        .into_iter()
        .filter(|channel| channel_map.colour(*channel).is_none())
        .filter_map(|channel| channel_map.get(channel));
    let series = match &style.series {
        Series::Column(name) => Some(name.as_str()),
        _ => None,
    };
    let turned = match &style.rotate {
        Some(NumberOrColumn::Column(name)) => Some(name.as_str()),
        _ => None,
    };
    let shaped = match &style.symbol {
        Some(SymbolOrColumn::Constant(_)) => None,
        _ => channel_map.get(Channel::Symbol),
    };
    let named = coloured
        .chain(series)
        .chain(channel_map.get(Channel::R))
        .chain(turned)
        .chain(shaped)
        .chain(channel_map.group_filter());
    let mut groups: Vec<&str> = Vec::new();
    for column in named {
        let word = [DENSITY_WORD, DENSITY_COUNT_COL].contains(&column);
        if !word && !groups.contains(&column) && batch.column_by_name(column).is_some() {
            groups.push(column);
        }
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
        let columns = split_columns(batch, channel_map);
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
    let dots = Dots::of(batch, channel_map, scales);
    let shown = |colour: &Color| colour.components[3] > 0.0;
    let inks: Vec<(Option<Color>, Option<Color>)> = fields
        .iter()
        .map(|field| {
            let named = |channel| group_colour(batch, channel_map, scales, channel, field.row);
            let stroke = named(Channel::Stroke).filter(shown);
            let fill = match named(Channel::Fill) {
                Some(colour) => Some(colour).filter(shown),
                None => stroke.is_none().then_some(scales.ink().mark_default),
            };
            (fill, stroke)
        })
        .collect();
    let outlines: Vec<Option<BezPath>> = fields.iter().map(|field| dots.outline(field)).collect();
    let cells = fields
        .iter()
        .enumerate()
        .flat_map(|(at, field)| {
            let held = field.values.iter().enumerate();
            held.map(move |(cell, &density)| GridCell {
                field: at,
                row: field.row,
                place: (cell % field.xs.len(), cell / field.xs.len()),
                density,
            })
        })
        .filter(|cell| cell.density / most > 0.01)
        .collect();
    let mut cells = arranged(cells, batch, channel_map);
    dots.largest_first(&mut cells, channel_map);
    for cell in cells {
        let field = &fields[cell.field];
        let (fill, stroke) = inks[cell.field];
        let thinned = |ink: Option<Color>| {
            ink.map(|colour| {
                let [r, g, b, _] = colour.components;
                #[allow(clippy::cast_possible_truncation)]
                Color::new([r, g, b, (cell.density / most) as f32])
            })
        };
        let outline = if dots.by_density {
            dots.symbol(cell.row, dots.scaled(cell.density))
        } else {
            outlines[cell.field].clone()
        };
        let Some(outline) = outline else { continue };
        let at = (field.xs[cell.place.0], field.ys[cell.place.1]);
        let path = Affine::translate(at) * outline;
        paint.draw(scene, cell.row, &path, thinned(fill), thinned(stroke));
    }
}

/// What a `density` draws on each cell: the whole cell, or a dot as its `r`,
/// `rotate` and `symbol` ask.
struct Dots<'a> {
    cell: bool,
    /// The shape `type` names, which a `symbol` does not change.
    shape: Option<Symbol>,
    radius: DotRadius<'a>,
    symbols: DotSymbol<'a>,
    rotate: DotRotate,
    /// Whether a dot is as large as its own cell is dense.
    by_density: bool,
    ramp: Option<&'a Scale>,
}

impl<'a> Dots<'a> {
    fn of(batch: &RecordBatch, channel_map: &ChannelMap, scales: &'a ScaleSet) -> Self {
        let drawn_as = channel_map.specialist().text("type");
        let by_density = by_density(channel_map, Channel::R);
        let radius = if channel_map.get(Channel::R).is_some() && !by_density
            || channel_map.literal(Channel::R).is_some()
        {
            DotRadius::of(scales, channel_map, batch)
        } else {
            DotRadius::Constant(DOT_RADIUS.max(2.0))
        };
        Self {
            cell: drawn_as == Some("cell"),
            shape: match drawn_as {
                Some("hexagon") => Some(Symbol::Hexagon),
                Some("circle") => Some(Symbol::Circle),
                _ => None,
            },
            radius,
            symbols: DotSymbol::of(scales, channel_map, batch, false),
            rotate: DotRotate::of(channel_map, batch),
            by_density: by_density && drawn_as != Some("cell"),
            ramp: scales.get(Channel::R),
        }
    }

    fn scaled(&self, density: f64) -> Option<f64> {
        let radius = self.ramp?.map_f64(density);
        (radius.is_finite() && radius > 0.0).then_some(radius)
    }

    /// The dot of the group `row` is of, about the origin.
    fn symbol(&self, row: usize, radius: Option<f64>) -> Option<BezPath> {
        let symbol = match self.shape {
            Some(shape) => shape,
            None => self.symbols.at(row)?,
        };
        Some(placed_symbol_path(
            symbol,
            radius?,
            0.0,
            0.0,
            self.rotate.at(row),
        ))
    }

    /// The shape on each cell of `field`, about the origin.
    fn outline(&self, field: &Field<'_>) -> Option<BezPath> {
        if !self.cell {
            return self.symbol(field.row, self.radius.radius(field.row));
        }
        let pitch = |places: &[f64]| match places {
            [first, second, ..] => (second - first).abs(),
            _ => 2.0 * DOT_RADIUS,
        };
        let (w, h) = (pitch(&field.xs), pitch(&field.ys));
        Some(Rect::new(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0).to_path(0.1))
    }

    /// Dots of different sizes are drawn the largest first, as Observable Plot
    /// draws them, unless the mark writes an order of its own.
    fn largest_first(&self, cells: &mut [GridCell], channel_map: &ChannelMap) {
        let style = channel_map.style();
        if self.cell || style.sort.is_some() || style.reverse {
            return;
        }
        if self.by_density {
            cells.sort_by(|a, b| b.density.total_cmp(&a.density));
        } else if self.radius.is_channel() {
            let radius = |cell: &GridCell| self.radius.radius(cell.row).unwrap_or(0.0);
            cells.sort_by(|a, b| radius(b).total_cmp(&radius(a)));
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

//! What a mark's readout is read from: a row for each thing the pointer can be
//! near, where it is, and the shape the pointer is over.
//!
//! A mark that draws its rows is read from them. One that draws a summary is
//! read from rows worked out here: a curve's own points, a grid's cells, a fitted
//! line's values. Each carries the columns of the group it is of.

use std::borrow::Cow;
use std::sync::Arc;

use arrow::array::{ArrayRef, Float64Array, UInt64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::FrameEdge;
use brightfield_spec::vocab::MarkKind;
use kurbo::{BezPath, Point, Rect, Shape};

use crate::channel::{AxisMarkKind, Channel, ChannelMap};
use crate::facet::FacetGrid;
use crate::pick::{self, Along, Element, Outline};
use crate::scale::{Scale, ScaleSet};
use crate::text::{measure_width, LABEL_SIZE};

use super::area::{area_points, AreaAxis};
use super::axis_mark::{facet_ticks, resolve_axis_anchor};
use super::contour::contour_cells;
use super::density::{density_cells, DensityAxis};
use super::density_curve::{curve_rows, HEIGHT};
use super::drawn::{elements, row_points_for};
use super::hexbin::{HexDots, HEX_DX_COL, HEX_DY_COL};
use super::regression::fit_points;
use super::specialist::frame;
use super::{column_as_f64, DENSITY_COUNT_COL, LINE_STROKE_WIDTH};

/// How far past the plot's edge the labels of an axis's ticks are looked for,
/// and how far to each side of a tick.
const TICK_REACH: (f64, f64) = (20.0, 12.0);

/// The rows a mark's readout is read from, and where each one is drawn.
#[derive(Clone, Debug)]
pub struct TipRows {
    /// The rows, which are the mark's own where it draws them.
    pub rows: RecordBatch,
    /// The column of `rows` each channel is read from.
    pub channels: ChannelMap,
    /// What the columns worked out here are called, as `(column, name)`.
    pub names: Vec<(&'static str, &'static str)>,
    elements: Vec<Element>,
    points: Vec<Option<Point>>,
    /// The part of the plot the mark is cut off at, where it is.
    shown: Option<Rect>,
}

impl TipRows {
    /// What a mark of `kind` drew from `batch`. `None` for a mark that
    /// drew no row.
    #[must_use]
    pub fn of(
        kind: MarkKind,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
    ) -> Option<Self> {
        let own = |elements, points| Self {
            rows: batch.clone(),
            channels: channel_map.clone(),
            names: vec![(DENSITY_COUNT_COL, "count")],
            elements,
            points,
            shown: None,
        };
        Some(match kind {
            MarkKind::DensityX => curve(DensityAxis::Y, batch, channel_map, scales)?,
            MarkKind::DensityY => curve(DensityAxis::X, batch, channel_map, scales)?,
            MarkKind::Density => cells(
                density_cells(batch, channel_map, scales)?,
                batch,
                channel_map,
                scales,
            )?,
            MarkKind::Contour => cells(
                contour_cells(batch, channel_map, scales)?,
                batch,
                channel_map,
                scales,
            )?,
            MarkKind::RegressionX | MarkKind::RegressionY => fit(batch, channel_map, scales)?,
            MarkKind::Hexbin => {
                let found = kept(hexagons(batch, channel_map, scales)?, batch, channel_map);
                let points = centres(&found, batch.num_rows());
                own(found, points)
            }
            MarkKind::Frame => {
                let found = vec![boxed(0, frame(scales)?)];
                let points = centres(&found, batch.num_rows());
                own(found, points)
            }
            MarkKind::AxisX | MarkKind::AxisY => {
                let found = labels(kind, batch, channel_map, scales)?;
                let points = centres(&found, batch.num_rows());
                own(found, points)
            }
            MarkKind::GridX | MarkKind::GridY => {
                let rule = if kind == MarkKind::GridX {
                    MarkKind::RuleX
                } else {
                    MarkKind::RuleY
                };
                let found = elements(rule, batch, channel_map, scales);
                let points = centres(&found, batch.num_rows());
                own(found, points)
            }
            _ => {
                let found = elements(kind, batch, channel_map, scales);
                let points = points(kind, &found, batch, channel_map, scales);
                own(found, points)
            }
        })
    }

    /// What an `axisFx`, `axisFy`, `gridFx` or `gridFy` drew from `batch` along the
    /// panels of `grid`: the last row of each panel it names, where the name is or
    /// along the line. `None` for a mark of another kind, and for one whose rows
    /// name no panel.
    #[must_use]
    pub fn of_panel_names(
        kind: MarkKind,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        grid: &FacetGrid,
    ) -> Option<Self> {
        let drawn_as = match kind {
            MarkKind::AxisFx => AxisMarkKind::AxisFx,
            MarkKind::AxisFy => AxisMarkKind::AxisFy,
            MarkKind::GridFx => AxisMarkKind::GridFx,
            MarkKind::GridFy => AxisMarkKind::GridFy,
            _ => return None,
        };
        let across = matches!(kind, MarkKind::AxisFx | MarkKind::GridFx);
        let axis = channel_map.axis_mark().map(|config| &config.options.axis)?;
        let ticks = facet_ticks(grid, drawn_as, batch, axis, Some(channel_map));
        let (kept, places) = match super::filter_rows_for_mark(batch, channel_map) {
            super::MarkFilterRows::Unfiltered => (Cow::Borrowed(batch), None),
            super::MarkFilterRows::MissingColumn(_) => return None,
            super::MarkFilterRows::Filtered { batch, rows } => (Cow::Owned(batch), Some(rows)),
        };
        let panels = grid.split(&kept, channel_map.facets());
        let row_of = |at: usize| {
            let held = panels.iter().filter(|panel| {
                let place = if across { panel.column } else { panel.row };
                place.is_none_or(|place| place == at)
            });
            let last = held.filter_map(|panel| panel.rows.last()).max()?;
            Some(places.as_ref().map_or(*last, |places| places[*last]))
        };
        let (columns, rows) = grid.drawn();
        let whole = grid
            .panel_rect(0, 0)
            .union(grid.panel_rect(columns.checked_sub(1)?, rows.checked_sub(1)?));
        let edge = resolve_axis_anchor(drawn_as, channel_map);
        let (out, side) = TICK_REACH;
        let elements: Vec<Element> = ticks
            .iter()
            .filter_map(|tick| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let row = row_of(tick.value as usize)?;
                let at = tick.position;
                if matches!(kind, MarkKind::GridFx | MarkKind::GridFy) {
                    let mut path = BezPath::new();
                    let (from, to) = if across {
                        ((at, whole.y0), (at, whole.y1))
                    } else {
                        ((whole.x0, at), (whole.x1, at))
                    };
                    path.move_to(from);
                    path.line_to(to);
                    let width = LINE_STROKE_WIDTH;
                    return Some(Element {
                        row,
                        outline: Outline::Stroke { path, width },
                    });
                }
                let wide = measure_width(&tick.label, LABEL_SIZE).max(2.0 * side);
                let name = match edge {
                    FrameEdge::Top => {
                        Rect::new(at - wide / 2.0, whole.y0 - out, at + wide / 2.0, whole.y0)
                    }
                    FrameEdge::Bottom => {
                        Rect::new(at - wide / 2.0, whole.y1, at + wide / 2.0, whole.y1 + out)
                    }
                    FrameEdge::Left => {
                        Rect::new(whole.x0 - wide - side, at - side, whole.x0, at + side)
                    }
                    FrameEdge::Right => {
                        Rect::new(whole.x1, at - side, whole.x1 + wide + side, at + side)
                    }
                };
                Some(boxed(row, name))
            })
            .collect();
        (!elements.is_empty()).then(|| Self {
            points: centres(&elements, batch.num_rows()),
            elements,
            rows: batch.clone(),
            channels: channel_map.clone(),
            names: Vec::new(),
            shown: None,
        })
    }

    /// The same rows where the mark is cut off at the plot's frame: a row outside it
    /// is not there to be near, and a shape across its edge is measured to the
    /// part that shows.
    #[must_use]
    pub fn cut_off(mut self, kind: MarkKind, scales: &ScaleSet) -> Self {
        let Some(shown) = frame(scales).map(|edges| edges.inflate(0.5, 0.5)) else {
            return self;
        };
        let inside =
            |p: Point| Point::new(p.x.clamp(shown.x0, shown.x1), p.y.clamp(shown.y0, shown.y1));
        // A line is one shape for many rows, and so is an area, whose middle may be
        // above or below the part that shows.
        let across: Option<fn(Point) -> f64> = match kind {
            MarkKind::AreaY | MarkKind::DensityY => Some(|p| p.x),
            MarkKind::AreaX | MarkKind::DensityX => Some(|p| p.y),
            _ => None,
        };
        let one = matches!(
            kind,
            MarkKind::Line
                | MarkKind::LineX
                | MarkKind::LineY
                | MarkKind::Area
                | MarkKind::RegressionX
                | MarkKind::RegressionY
        );
        let seen: std::collections::HashSet<usize> = self
            .elements
            .iter()
            .filter(|element| !one && bounds(element).overlaps(shown))
            .map(|element| element.row)
            .collect();
        for (row, held) in self.points.iter_mut().enumerate() {
            *held = held.filter(|point| match across {
                Some(along) => along(inside(*point)) == along(*point),
                None => shown.contains(*point) || seen.contains(&row),
            });
            *held = held.map(inside);
        }
        self.shown = Some(shown);
        self
    }

    /// The row of the topmost shape under `p`, a point in the plot's pixels. A
    /// line or an area is one shape, and answers with its first row.
    #[must_use]
    pub fn at(&self, p: Point) -> Option<usize> {
        if self.shown.is_some_and(|shown| !shown.contains(p)) {
            return None;
        }
        pick::at(&self.elements, p)
    }

    /// The row nearest `p` along `along` and within `reach` pixels of it, and how
    /// far away it is.
    #[must_use]
    pub fn nearest(&self, p: Point, along: Along, reach: f64) -> Option<(usize, f64)> {
        let row = pick::nearest(&self.points, p, along, reach)?;
        Some((row, pick::distance(self.points[row]?, p, along)))
    }
}

/// Where each row is measured to: its own place for a mark drawn at one, the
/// middle of its band for an area, and the middle of its shape for the rest.
fn points(
    kind: MarkKind,
    found: &[Element],
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<Option<Point>> {
    let axis = match kind {
        MarkKind::Dot
        | MarkKind::DotX
        | MarkKind::DotY
        | MarkKind::Circle
        | MarkKind::Line
        | MarkKind::LineX
        | MarkKind::LineY
        | MarkKind::Text
        | MarkKind::TextX
        | MarkKind::TextY => return row_points_for(kind, batch, map, scales),
        MarkKind::Area => AreaAxis::Both,
        MarkKind::AreaX => AreaAxis::X,
        MarkKind::AreaY => AreaAxis::Y,
        _ => return centres(found, batch.num_rows()),
    };
    let mut points = area_points(axis, batch, map, scales).unwrap_or_default();
    if let super::MarkFilterRows::Filtered { rows, .. } = super::filter_rows_for_mark(batch, map) {
        let rows: std::collections::HashSet<usize> = rows.into_iter().collect();
        for (row, point) in points.iter_mut().enumerate() {
            if !rows.contains(&row) {
                *point = None;
            }
        }
    }
    points
}

fn centres(found: &[Element], rows: usize) -> Vec<Option<Point>> {
    let mut points = vec![None; rows];
    for element in found {
        if let Some(point) = points.get_mut(element.row) {
            *point = Some(bounds(element).center());
        }
    }
    points
}

fn bounds(element: &Element) -> Rect {
    match &element.outline {
        Outline::Circle(circle) => circle.bounding_box(),
        Outline::Box(rect) => *rect,
        Outline::Stroke { path, .. } | Outline::Filled(path) => path.bounding_box(),
    }
}

fn boxed(row: usize, rect: Rect) -> Element {
    Element {
        row,
        outline: Outline::Box(rect),
    }
}

/// The shapes of `found` the mark draws, in the order it draws them: those of the
/// rows its `filter` and its `select` keep.
fn kept(found: Vec<Element>, batch: &RecordBatch, map: &ChannelMap) -> Vec<Element> {
    match super::filter_rows_for_mark(batch, map) {
        super::MarkFilterRows::Unfiltered => found,
        super::MarkFilterRows::MissingColumn(_) => Vec::new(),
        super::MarkFilterRows::Filtered { rows, .. } => {
            let mut by_row: std::collections::HashMap<usize, Element> = found
                .into_iter()
                .map(|element| (element.row, element))
                .collect();
            rows.iter().filter_map(|row| by_row.remove(row)).collect()
        }
    }
}

fn hexagons(batch: &RecordBatch, map: &ChannelMap, scales: &ScaleSet) -> Option<Vec<Element>> {
    let ends = |channel, half: &str| {
        let scale = scales.get(channel)?;
        let at = column_as_f64(batch, map.get(channel)?)?;
        let half = column_as_f64(batch, half)?;
        Some(
            at.into_iter()
                .zip(half)
                .map(|(at, half)| {
                    let (at, half) = (at?, half?);
                    Some((scale.map_f64(at - half), scale.map_f64(at + half)))
                })
                .collect::<Vec<_>>(),
        )
    };
    let dots = HexDots::of(batch, map, scales);
    let (across, up) = (ends(Channel::X, HEX_DX_COL)?, ends(Channel::Y, HEX_DY_COL)?);
    Some(
        across
            .into_iter()
            .zip(up)
            .enumerate()
            .filter_map(|(row, (x, y))| {
                let (x, y) = (x?, y?);
                let whole = Rect::from_points((x.0, y.0), (x.1, y.1));
                let Some(dots) = &dots else {
                    return Some(boxed(row, whole));
                };
                let middle = whole.center();
                let path = dots.path(row, (middle.x, middle.y), whole.width() / 2.0)?;
                Some(Element {
                    row,
                    outline: Outline::Filled(path),
                })
            })
            .collect(),
    )
}

/// The labels of the ticks an axis mark's rows place, each as the strip of the
/// margin beside its tick.
fn labels(
    kind: MarkKind,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let edges = frame(scales)?;
    let (out, side) = TICK_REACH;
    let (rule, axis) = if kind == MarkKind::AxisX {
        (MarkKind::RuleX, AxisMarkKind::AxisX)
    } else {
        (MarkKind::RuleY, AxisMarkKind::AxisY)
    };
    let edge = resolve_axis_anchor(axis, map);
    let found = elements(rule, batch, map, scales);
    Some(
        centres(&found, batch.num_rows())
            .into_iter()
            .enumerate()
            .filter_map(|(row, at)| {
                let Point { x, y } = at?;
                let strip = match edge {
                    FrameEdge::Top => Rect::new(x - side, edges.y0 - out, x + side, edges.y0),
                    FrameEdge::Bottom => Rect::new(x - side, edges.y1, x + side, edges.y1 + out),
                    FrameEdge::Left => {
                        Rect::new(edges.x0 - 2.0 * out, y - side, edges.x0, y + side)
                    }
                    FrameEdge::Right => {
                        Rect::new(edges.x1, y - side, edges.x1 + 2.0 * out, y + side)
                    }
                };
                Some(boxed(row, strip))
            })
            .collect(),
    )
}

fn curve(
    axis: DensityAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<TipRows> {
    let (kind, rows, channels, own) = curve_rows(axis, batch, map, scales)?;
    let scales = own.as_ref().unwrap_or(scales);
    let found = elements(kind, &rows, &channels, scales);
    let points = points(kind, &found, &rows, &channels, scales);
    Some(TipRows {
        rows,
        channels,
        names: vec![(HEIGHT, "density")],
        elements: found,
        points,
        shown: None,
    })
}

/// A cell of a grid: the row whose group it is of, its box and its density.
#[derive(Clone, Copy)]
pub(super) struct TipCell {
    pub row: usize,
    /// How many cells it is from the low end of x, and of y.
    pub place: (usize, usize),
    pub area: Rect,
    pub density: f64,
}

fn cells(
    found: Vec<TipCell>,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<TipRows> {
    let at: Vec<(usize, Point)> = found.iter().map(|c| (c.row, c.area.center())).collect();
    let density = found.iter().map(|cell| cell.density).collect();
    let rows = worked_out(&at, Some(density), batch, map, scales)?;
    Some(TipRows {
        points: at.iter().map(|(_, point)| Some(*point)).collect(),
        shown: None,
        elements: found
            .iter()
            .enumerate()
            .map(|(row, cell)| boxed(row, cell.area))
            .collect(),
        names: vec![(HEIGHT, "density")],
        channels: held(map, &rows),
        rows,
    })
}

fn fit(batch: &RecordBatch, map: &ChannelMap, scales: &ScaleSet) -> Option<TipRows> {
    let at = fit_points(batch, scales)?;
    let rows = worked_out(&at, None, batch, map, scales)?;
    let mut lines: Vec<(usize, usize, BezPath)> = Vec::new();
    for (row, (group, point)) in at.iter().enumerate() {
        match lines.last_mut() {
            Some((of, _, path)) if of == group => path.line_to(*point),
            _ => {
                let mut path = BezPath::new();
                path.move_to(*point);
                lines.push((*group, row, path));
            }
        }
    }
    Some(TipRows {
        points: at.iter().map(|(_, point)| Some(*point)).collect(),
        shown: None,
        elements: lines
            .into_iter()
            .map(|(_, row, path)| Element {
                row,
                outline: Outline::Stroke {
                    path,
                    width: LINE_STROKE_WIDTH,
                },
            })
            .collect(),
        names: Vec::new(),
        channels: held(map, &rows),
        rows,
    })
}

/// The channels of `map` whose column `rows` hold.
fn held(map: &ChannelMap, rows: &RecordBatch) -> ChannelMap {
    let mut kept = ChannelMap::new();
    for (channel, column) in map.iter() {
        if rows.column_by_name(column).is_some() {
            kept.insert(*channel, column.to_string());
        }
    }
    kept
}

/// Rows for the places `at`, each the group of `batch` it is of and a point in
/// the plot's pixels: where it is in the units of x and y, its `density`, and the
/// columns of its group.
fn worked_out(
    at: &[(usize, Point)],
    density: Option<Vec<f64>>,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<RecordBatch> {
    let (x, y) = (map.get(Channel::X)?, map.get(Channel::Y)?);
    let placed = |channel, pixel: fn(&Point) -> f64| -> Option<ArrayRef> {
        let scale = scales.get(channel)?;
        let values: Float64Array = at
            .iter()
            .map(|(_, point)| scale.inverse_f64(pixel(point)))
            .collect();
        let values: ArrayRef = Arc::new(values);
        if !matches!(scale, Scale::Time { .. }) {
            return Some(values);
        }
        let whole = arrow::compute::cast(&values, &DataType::Int64).ok()?;
        let micros = DataType::Timestamp(arrow::datatypes::TimeUnit::Microsecond, None);
        arrow::compute::cast(&whole, &micros).ok()
    };
    let mut columns = vec![
        (x.to_string(), placed(Channel::X, |p| p.x)?),
        (y.to_string(), placed(Channel::Y, |p| p.y)?),
    ];
    if let Some(density) = density {
        columns.push((HEIGHT.to_string(), Arc::new(Float64Array::from(density))));
    }
    let of: UInt64Array = at.iter().map(|(row, _)| Some(*row as u64)).collect();
    for (field, values) in batch.schema().fields().iter().zip(batch.columns()) {
        let reserved = field.name() == DENSITY_COUNT_COL;
        if !reserved && !columns.iter().any(|(name, _)| name == field.name()) {
            let held = arrow::compute::take(values, &of, None).ok()?;
            columns.push((field.name().clone(), held));
        }
    }
    let schema = Schema::new(
        columns
            .iter()
            .map(|(name, values)| Field::new(name, values.data_type().clone(), true))
            .collect::<Vec<_>>(),
    );
    let values = columns.into_iter().map(|(_, values)| values).collect();
    RecordBatch::try_new(Arc::new(schema), values).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::ast::Component;
    use brightfield_spec::{parse_spec, Format};

    /// A density drawn as circles is read out by its circles, whatever its
    /// `symbol` says: a star has gaps between its points that a circle has not.
    #[test]
    fn a_density_of_circles_is_over_its_circles() {
        let batch = RecordBatch::try_from_iter([
            (
                "a",
                Arc::new(Float64Array::from(vec![2.0, 5.0])) as ArrayRef,
            ),
            (
                DENSITY_COUNT_COL,
                Arc::new(Float64Array::from(vec![1.0, 3.0])) as ArrayRef,
            ),
        ])
        .expect("rows");
        // How much of a ring just inside the outline is over the last dot drawn.
        let over = |shape: &str| {
            let text = format!(
                "plot:\n- {{ mark: densityY, data: {{ from: t }}, x: a, bins: 3, \
                 r: 20, symbol: star, type: {shape} }}\n"
            );
            let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
            let Some(Component::Plot(plot)) = &spec.root else {
                panic!("a plot")
            };
            let Some(Component::Mark(mark)) = plot.items.first() else {
                panic!("a mark")
            };
            let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
            let mut scales = ScaleSet::new();
            let across = Scale::Linear {
                domain_min: 0.0,
                domain_max: 10.0,
                range_start: 0.0,
                range_end: 400.0,
                tuning: crate::scale::Tuning::default(),
            };
            let up = Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 300.0,
                range_end: 0.0,
                tuning: crate::scale::Tuning::default(),
            };
            scales.insert(Channel::X, across);
            scales.insert(Channel::Y, up);
            let rows = TipRows::of(MarkKind::DensityY, &batch, &map, &scales).expect("rows");
            let middle = rows.points[1].expect("a dot in the middle");
            (0..36)
                .filter(|step| {
                    let angle = f64::from(*step) * std::f64::consts::TAU / 36.0;
                    let at = middle + 18.0 * kurbo::Vec2::from_angle(angle);
                    rows.at(at).is_some()
                })
                .count()
        };
        assert_eq!(over("circle"), 36);
        assert!(over("dot") < 30, "{}", over("dot"));
    }
}

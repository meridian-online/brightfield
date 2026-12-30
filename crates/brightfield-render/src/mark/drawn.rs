//! What a mark drew, as shapes a pointer can be tested against.
//!
//! Each arm places its rows with the helpers its renderer places them with, and
//! `each_list_is_the_paths_the_mark_drew` holds the two to the same paths, so a
//! click lands on what is on screen.

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::Symbol;
use brightfield_spec::vocab::{ImplStatus, MarkKind};
use kurbo::{Affine, BezPath, Circle, Point, Rect, Shape, Stroke, Vec2};

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::pick::{Element, Outline};
use crate::scale::{Scale, ScaleSet};

use super::area::{area_shapes, AreaAxis};
use super::arrow_mark::arrow_shapes;
use super::bar::bar_spans_or_interval;
use super::cell::{cell_rects, CellAxis};
use super::delaunay::{net_shapes, DelaunayKind};
use super::dot::{dot_position, placed_dots, placed_symbol_path, DotAxis};
use super::errorbar::{errorbar_segments, ErrorbarAxis};
use super::image::picture_shapes;
use super::line::line_series;
use super::link::{link_paths, LINK_STROKE_WIDTH};
use super::outline::ring_stroke;
use super::rule::rule_segments;
use super::series::LinePainter;
use super::specialist::RowShape;
use super::text::placed_labels_for;
use super::text::TextAxis;
use super::tick::{tick_segments, TickAxis, TICK_STROKE_WIDTH};
use super::vector::{hexagons, vectors, VectorShape};
use super::waffle::waffle_shapes;
use super::{
    column_as_f64, inset_rect_sides, mark_side_insets, position_keys, rect_radii, resolve_position,
    rounded_rect_outline, BarAxis, GeoFeatures, LineAxis, RectKind, RectRenderer, RuleAxis,
    LINE_STROKE_WIDTH,
};

/// The elements a mark of `kind` drew from `batch`, in drawing order and in the
/// plot's pixels.
///
/// A mark that draws a summary of its rows rather than its rows (a density, a
/// raster, a contour, a regression) has no element that stands for one, so the
/// list is empty.
#[must_use]
pub fn elements(
    kind: MarkKind,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<Element> {
    let (filtered_storage, remapped_cm, remap): (
        Option<RecordBatch>,
        Option<ChannelMap>,
        Option<Vec<usize>>,
    ) = match super::filter_rows_for_mark(batch, channel_map) {
        super::MarkFilterRows::Unfiltered => (None, None, None),
        super::MarkFilterRows::MissingColumn(_) => return Vec::new(),
        super::MarkFilterRows::Filtered { batch, rows } => {
            if rows.is_empty() {
                return Vec::new();
            }
            let remapped_cm = channel_map.with_rows(&rows);
            (Some(batch), remapped_cm, Some(rows))
        }
    };
    let batch = filtered_storage.as_ref().unwrap_or(batch);
    let channel_map = remapped_cm.as_ref().unwrap_or(channel_map);
    let net = |net| net_shapes(net, batch, channel_map, scales);
    let found = match kind {
        MarkKind::Dot => dots(DotAxis::Xy, false, batch, channel_map, scales),
        MarkKind::DotX => dots(DotAxis::X, false, batch, channel_map, scales),
        MarkKind::DotY => dots(DotAxis::Y, false, batch, channel_map, scales),
        MarkKind::Circle => dots(DotAxis::Xy, true, batch, channel_map, scales),
        MarkKind::BarX => bars(BarAxis::X, batch, channel_map, scales),
        MarkKind::BarY => bars(BarAxis::Y, batch, channel_map, scales),
        MarkKind::Rect => rects(RectKind::Xy, batch, channel_map, scales),
        MarkKind::RectX => rects(RectKind::X, batch, channel_map, scales),
        MarkKind::RectY => rects(RectKind::Y, batch, channel_map, scales),
        MarkKind::Cell => cells(CellAxis::Both, batch, channel_map, scales),
        MarkKind::CellX => cells(CellAxis::X, batch, channel_map, scales),
        MarkKind::CellY => cells(CellAxis::Y, batch, channel_map, scales),
        MarkKind::Line | MarkKind::LineY => lines(LineAxis::Y, batch, channel_map, scales),
        MarkKind::LineX => lines(LineAxis::X, batch, channel_map, scales),
        MarkKind::Area => areas(AreaAxis::Both, batch, channel_map, scales),
        MarkKind::AreaY => areas(AreaAxis::Y, batch, channel_map, scales),
        MarkKind::AreaX => areas(AreaAxis::X, batch, channel_map, scales),
        MarkKind::RuleX => rules(RuleAxis::X, batch, channel_map, scales),
        MarkKind::RuleY => rules(RuleAxis::Y, batch, channel_map, scales),
        MarkKind::TickX => ticks(TickAxis::X, batch, channel_map, scales),
        MarkKind::TickY => ticks(TickAxis::Y, batch, channel_map, scales),
        MarkKind::ErrorbarX => errorbars(ErrorbarAxis::X, batch, channel_map, scales),
        MarkKind::ErrorbarY => errorbars(ErrorbarAxis::Y, batch, channel_map, scales),
        MarkKind::Link => links(batch, channel_map, scales),
        MarkKind::Arrow => arrows(batch, channel_map, scales),
        MarkKind::Text => labels(TextAxis::Xy, batch, channel_map, scales),
        MarkKind::TextX => labels(TextAxis::X, batch, channel_map, scales),
        MarkKind::TextY => labels(TextAxis::Y, batch, channel_map, scales),
        MarkKind::Geo => Some(GeoFeatures::of(batch, channel_map, scales).into_elements()),
        MarkKind::WaffleX => waffle_shapes(BarAxis::X, batch, channel_map, scales).map(filled),
        MarkKind::WaffleY => waffle_shapes(BarAxis::Y, batch, channel_map, scales).map(filled),
        MarkKind::Hexagon => Some(filled(hexagons(batch, channel_map, scales))),
        MarkKind::Image => picture_shapes(batch, channel_map, scales).map(filled),
        MarkKind::Vector | MarkKind::VectorX | MarkKind::VectorY | MarkKind::Spike => {
            match vectors(kind == MarkKind::Spike, batch, channel_map, scales) {
                (VectorShape::Spike, shapes) => Some(filled(shapes)),
                (VectorShape::Arrow, shapes) => {
                    Some(lined(shapes, stroke_width(batch, channel_map)))
                }
            }
        }
        MarkKind::Voronoi => Some(filled(net(DelaunayKind::Voronoi))),
        MarkKind::Hull => Some(filled(net(DelaunayKind::Hull))),
        MarkKind::VoronoiMesh => Some(lined(
            net(DelaunayKind::VoronoiMesh),
            stroke_width(batch, channel_map),
        )),
        MarkKind::DelaunayMesh => Some(lined(
            net(DelaunayKind::DelaunayMesh),
            stroke_width(batch, channel_map),
        )),
        MarkKind::DelaunayLink => Some(lined(
            net(DelaunayKind::DelaunayLink),
            stroke_width(batch, channel_map),
        )),
        _ => {
            debug_assert!(
                kind.draws_a_summary() || kind.status() == ImplStatus::Unimplemented,
                "{kind} draws its rows, so a click has to find them"
            );
            None
        }
    };
    let mut found = found.unwrap_or_default();
    // A label's box and a country's shape are worked out where `dx` and `dy`
    // have moved them to.
    let moved = Vec2::new(channel_map.style().dx, channel_map.style().dy);
    if !matches!(
        kind,
        MarkKind::Text | MarkKind::TextX | MarkKind::TextY | MarkKind::Geo
    ) && moved != Vec2::ZERO
    {
        for element in &mut found {
            element.outline.shift(moved);
        }
    }
    if let Some(rows) = remap {
        for element in &mut found {
            element.row = rows[element.row];
        }
    }
    found
}

/// Shapes picked anywhere inside them, whether or not they are filled in.
fn filled(shapes: Vec<RowShape>) -> Vec<Element> {
    shapes
        .into_iter()
        .map(|shape| Element {
            row: shape.row,
            outline: Outline::Filled(shape.placed()),
        })
        .collect()
}

/// Shapes with no inside, picked along their lines.
fn lined(shapes: Vec<RowShape>, width: impl Fn(usize) -> f64) -> Vec<Element> {
    shapes
        .into_iter()
        .map(|shape| Element {
            row: shape.row,
            outline: Outline::Stroke {
                path: shape.placed(),
                width: width(shape.row),
            },
        })
        .collect()
}

/// Where each row of `batch` sits, from its `x` and `y`: the points a nearest
/// pick measures to. A mark that places a row by one axis alone has the plot's
/// own middle on the other, so a pick along the placed axis still finds it.
/// A point is where the scales put the row, whatever `dx` and `dy` move the
/// mark by, as Mosaic's nearest interactors measure it. A label placed by
/// `frameAnchor` or at a written number is measured to the middle of what is
/// printed instead, `dx` and `dy` included
/// (`frame_anchored_text_row_points_use_placed_label_positions`).
/// [`row_points_for`] for a plain `text` mark (or non-text mark).
#[must_use]
pub fn row_points(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<Option<Point>> {
    row_points_for(MarkKind::Text, batch, channel_map, scales)
}

/// Where each row of `batch` sits for a mark of `kind`, threading `TextAxis`
/// so oriented `textX`/`textY` marks default their omitted axis to `middle`
/// and apply `interval` snapping during nearest-pick.
#[must_use]
pub fn row_points_for(
    kind: MarkKind,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<Option<Point>> {
    let mut filter_mask = match channel_map.filter_column() {
        Some(col) => match super::row_filter_mask(batch, col) {
            Some(mask) => Some(mask),
            None => return vec![None; batch.num_rows()],
        },
        None => None,
    };
    if let Some(select) = channel_map.row_select() {
        let candidates: Vec<usize> = match &filter_mask {
            Some(mask) => mask
                .iter()
                .enumerate()
                .filter_map(|(i, &keep)| keep.then_some(i))
                .collect(),
            None => (0..batch.num_rows()).collect(),
        };
        let chosen = super::select_row_indices(batch, channel_map, &candidates, select);
        let mut mask = vec![false; batch.num_rows()];
        for row in chosen {
            mask[row] = true;
        }
        filter_mask = Some(mask);
    }
    let dot_axis = match kind {
        MarkKind::DotX => Some((DotAxis::X, false)),
        MarkKind::DotY => Some((DotAxis::Y, false)),
        MarkKind::Dot => Some((DotAxis::Xy, false)),
        MarkKind::Circle => Some((DotAxis::Xy, true)),
        _ => None,
    };
    if let Some((axis, circle_only)) = dot_axis {
        // Oriented (`dotX`/`dotY`), frame-anchored, literal-positioned, or
        // interval-snapped dots go through `placed_dots`; plain two-axis
        // `dot`/`circle` marks without `interval` stay on unshifted scale
        // positions so `dx`/`dy` do not shift nearest-pick distance on scatter plots.
        let needs_placed = matches!(axis, DotAxis::X | DotAxis::Y)
            || channel_map.frame_anchor().is_some()
            || channel_map.literal(Channel::X).is_some()
            || channel_map.literal(Channel::Y).is_some()
            || channel_map.style().interval.is_some();
        if needs_placed {
            let mut points = vec![None; batch.num_rows()];
            if let Some(dots) = placed_dots(axis, circle_only, batch, channel_map, scales) {
                for dot in dots {
                    if filter_mask.as_ref().is_some_and(|m| !m[dot.row]) {
                        continue;
                    }
                    if dot.x.is_finite() && dot.y.is_finite() {
                        points[dot.row] = Some(Point::new(dot.x, dot.y));
                    }
                }
            }
            return points;
        }
    }
    let text_axis = match kind {
        MarkKind::TextX => TextAxis::X,
        MarkKind::TextY => TextAxis::Y,
        _ => TextAxis::Xy,
    };
    // Frame-anchored, literal-positioned, or oriented (`textX`/`textY`) text
    // marks place each row through `placed_labels_for`, so nearest-pick
    // measures to each drawn label's centre (with `interval` snapping).
    if (channel_map.get(Channel::Text).is_some() || channel_map.literal_texts().is_some())
        && (channel_map.frame_anchor().is_some()
            || channel_map.literal(Channel::X).is_some()
            || channel_map.literal(Channel::Y).is_some()
            || matches!(text_axis, TextAxis::X | TextAxis::Y))
    {
        let mut points = vec![None; batch.num_rows()];
        if let Some(placed) = placed_labels_for(text_axis, batch, channel_map, scales) {
            for item in placed {
                if filter_mask.as_ref().is_some_and(|m| !m[item.row]) {
                    continue;
                }
                let local = item.local_box();
                let center = Affine::translate((item.x, item.pivot_y))
                    * Affine::rotate(item.rotate_deg.to_radians())
                    * local.center();
                if center.x.is_finite() && center.y.is_finite() {
                    points[item.row] = Some(center);
                }
            }
        }
        return points;
    }
    let axis = |channel: Channel| {
        let scale = scales.get(channel)?;
        Some((scale, Place::of(batch, channel_map.get(channel)?, scale)))
    };
    let middle = |channel: Channel| {
        scales
            .axis_run(channel)
            .map_or(0.0, |(a, b)| f64::midpoint(a, b))
    };
    let (x, y) = (axis(Channel::X), axis(Channel::Y));
    let projection = channel_map.projection();
    (0..batch.num_rows())
        .map(|i| {
            if filter_mask.as_ref().is_some_and(|m| !m[i]) {
                return None;
            }
            match (&x, &y) {
                (Some((xs, x)), Some((ys, y))) => {
                    let (px, py) = dot_position(
                        projection,
                        xs,
                        ys,
                        x.number(i),
                        x.key(i),
                        y.number(i),
                        y.key(i),
                    )?;
                    Some(Point::new(px, py))
                }
                (Some((xs, x)), None) => Some(Point::new(x.at(xs, i)?, middle(Channel::Y))),
                (None, Some((ys, y))) => Some(Point::new(middle(Channel::X), y.at(ys, i)?)),
                (None, None) => None,
            }
        })
        .map(|point| point.filter(|p| p.x.is_finite() && p.y.is_finite()))
        .collect()
}

/// The category each row of `column` is drawn under on `scale`, as the marks
/// find their band by it.
#[must_use]
pub fn band_keys(batch: &RecordBatch, column: &str, scale: &Scale) -> Option<Vec<Option<String>>> {
    position_keys(batch, column, scale)
}

/// One position column, read as numbers and as categories, since which of the
/// two places it is the scale's to say.
struct Place {
    numbers: Option<Vec<Option<f64>>>,
    keys: Option<Vec<Option<String>>>,
}

impl Place {
    fn of(batch: &RecordBatch, column: &str, scale: &Scale) -> Self {
        Self {
            numbers: column_as_f64(batch, column),
            keys: position_keys(batch, column, scale),
        }
    }

    fn number(&self, row: usize) -> Option<f64> {
        self.numbers.as_ref()?[row]
    }

    fn key(&self, row: usize) -> Option<&str> {
        self.keys.as_ref()?[row].as_deref()
    }

    fn at(&self, scale: &Scale, row: usize) -> Option<f64> {
        resolve_position(scale, self.number(row), self.key(row))
    }
}

fn dots(
    axis: DotAxis,
    circle_only: bool,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let paint = Paint::of(map, batch, ring_stroke());
    let placed = placed_dots(axis, circle_only, batch, map, scales)?;
    Some(
        placed
            .into_iter()
            .map(|dot| {
                let outline = if dot.symbol == Symbol::Circle {
                    Outline::Circle(Circle::new((dot.x, dot.y), dot.r))
                } else {
                    let path = placed_symbol_path(dot.symbol, dot.r, dot.x, dot.y, dot.rotate_deg);
                    if dot.symbol.is_lines() {
                        Outline::Stroke {
                            path,
                            width: paint.width(dot.row),
                        }
                    } else {
                        Outline::Filled(path)
                    }
                };
                Element {
                    row: dot.row,
                    outline,
                }
            })
            .collect(),
    )
}

fn bars(
    axis: BarAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let (band, value) = match axis {
        BarAxis::Y => (Channel::X, Channel::Y),
        BarAxis::X => (Channel::Y, Channel::X),
    };
    let (band_scale, value_scale) = (scales.get(band)?, scales.get(value)?);
    let half = band_scale.band_width()? / 2.0;
    let keys = position_keys(batch, map.get(band)?, band_scale)?;
    let value_col = map.get(value)?;
    let values = column_as_f64(batch, value_col)?;
    let spans = bar_spans_or_interval(
        batch,
        map,
        &keys,
        value_col,
        &values,
        map.bar_stack().is_some(),
    );
    let insets = mark_side_insets(map);
    let radii = rect_radii(map);
    Some(
        keys.iter()
            .zip(spans)
            .enumerate()
            .filter_map(|(row, (key, span))| {
                let (span, centre) = (span?, band_scale.map_category(key.as_deref()?)?);
                let (from, to) = (value_scale.map_f64(span.from), value_scale.map_f64(span.to));
                let (lo, hi) = (from.min(to), from.max(to));
                let rect = match axis {
                    BarAxis::Y => inset_rect_sides(centre - half, lo, centre + half, hi, insets),
                    BarAxis::X => inset_rect_sides(lo, centre - half, hi, centre + half, insets),
                }?;
                Some(Element {
                    row,
                    outline: rounded_rect_outline(rect, radii),
                })
            })
            .collect(),
    )
}

fn rects(
    kind: RectKind,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let (xs, ys) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
    let ((xa, xb), (ya, yb)) = RectRenderer { kind }.edges(batch, map)?;
    let insets = mark_side_insets(map);
    let radii = rect_radii(map);
    Some(
        (0..batch.num_rows())
            .filter_map(|i| {
                let (x0, x1) = (xs.map_f64(xa[i]?), xs.map_f64(xb[i]?));
                let (y0, y1) = (ys.map_f64(ya[i]?), ys.map_f64(yb[i]?));
                // As the mark drops them: one edge that is no number collapses
                // onto the other, and two leave nothing finite.
                let (left, right) = (x0.min(x1), x0.max(x1));
                let (top, bottom) = (y0.min(y1), y0.max(y1));
                [left, right, top, bottom]
                    .iter()
                    .all(|edge| edge.is_finite())
                    .then(|| inset_rect_sides(left, top, right, bottom, insets))?
                    .map(|rect| Element {
                        row: i,
                        outline: rounded_rect_outline(rect, radii),
                    })
            })
            .collect(),
    )
}

fn cells(
    axis: CellAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let radii = rect_radii(map);
    Some(
        cell_rects(axis, batch, map, scales)?
            .into_iter()
            .map(|(row, rect)| Element {
                row,
                outline: rounded_rect_outline(rect, radii),
            })
            .collect(),
    )
}

fn ticks(
    axis: TickAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let paint = Paint::of(map, batch, Stroke::new(TICK_STROKE_WIDTH));
    Some(
        tick_segments(axis, batch, map, scales)?
            .into_iter()
            .map(|seg| Element {
                row: seg.row,
                outline: Outline::Stroke {
                    path: seg.path,
                    width: paint.width(seg.row),
                },
            })
            .collect(),
    )
}

fn errorbars(
    axis: ErrorbarAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let width = stroke_width(batch, map);
    Some(
        errorbar_segments(axis, batch, map, scales)?
            .into_iter()
            .map(|seg| {
                let mut path = BezPath::new();
                path.move_to(seg.line.p0);
                path.line_to(seg.line.p1);
                Element {
                    row: seg.row,
                    outline: Outline::Stroke {
                        path,
                        width: width(seg.row),
                    },
                }
            })
            .collect(),
    )
}

fn links(batch: &RecordBatch, map: &ChannelMap, scales: &ScaleSet) -> Option<Vec<Element>> {
    let paint = Paint::of(map, batch, Stroke::new(LINK_STROKE_WIDTH));
    Some(
        link_paths(batch, map, scales)?
            .into_iter()
            .map(|(row, path)| Element {
                row,
                outline: Outline::Stroke {
                    path,
                    width: paint.width(row),
                },
            })
            .collect(),
    )
}

fn arrows(batch: &RecordBatch, map: &ChannelMap, scales: &ScaleSet) -> Option<Vec<Element>> {
    Some(
        arrow_shapes(batch, map, scales)?
            .into_iter()
            .map(|(row, path, width)| Element {
                row,
                outline: Outline::Stroke { path, width },
            })
            .collect(),
    )
}

/// One element for each series, which carries the first row the series holds.
/// A line that changes its look along the way has one for each stretch of it.
fn lines(
    axis: LineAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let painter = LinePainter::of(batch, map, scales, LINE_STROKE_WIDTH);
    Some(
        line_series(axis, batch, map, scales)?
            .iter()
            .flat_map(|points| painter.shapes(points))
            .map(|line| Element {
                row: line.row,
                outline: Outline::Stroke {
                    path: line.path,
                    width: line.width,
                },
            })
            .collect(),
    )
}

/// How wide a rule is drawn at each row.
fn stroke_width(batch: &RecordBatch, map: &ChannelMap) -> impl Fn(usize) -> f64 {
    let paint = Paint::of(map, batch, Stroke::new(LINE_STROKE_WIDTH));
    move |row| paint.width(row)
}

/// One element for each band, which carries the first row the band holds.
fn areas(
    axis: AreaAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    Some(
        area_shapes(axis, batch, map, scales)?
            .into_iter()
            .map(|shape| Element {
                row: shape.first,
                outline: Outline::Filled(shape.path),
            })
            .collect(),
    )
}

fn rules(
    axis: RuleAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let width = stroke_width(batch, map);
    Some(
        rule_segments(axis, batch, map, scales)?
            .into_iter()
            .map(|seg| {
                let mut path = BezPath::new();
                path.move_to(seg.line.p0);
                path.line_to(seg.line.p1);
                Element {
                    row: seg.row,
                    outline: Outline::Stroke {
                        path,
                        width: width(seg.row),
                    },
                }
            })
            .collect(),
    )
}

/// A label is picked by the box of its text lines, rotated about its anchor
/// pivot when `rotate` is non-zero.
fn labels(
    axis: TextAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let placed = placed_labels_for(axis, batch, map, scales)?;
    Some(
        placed
            .into_iter()
            .map(|item| {
                if item.rotate_deg != 0.0 {
                    let mut path = item.local_box().to_path(0.01);
                    path.apply_affine(
                        Affine::translate((item.x, item.pivot_y))
                            * Affine::rotate(item.rotate_deg.to_radians()),
                    );
                    Element {
                        row: item.row,
                        outline: Outline::Filled(path),
                    }
                } else {
                    boxed(item.row, item.bounds())
                }
            })
            .collect(),
    )
}

fn boxed(row: usize, rect: Rect) -> Element {
    Element {
        row,
        outline: Outline::Box(rect),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Float64Array, StringArray};
    use brightfield_spec::layout::{Curve, MarkStyle, NumberOrColumn, Series};
    use kurbo::{Affine, Shape};
    use peniko::{Color, Fill};
    use vello::Scene;

    use super::super::text::TEXT_MARK_SIZE;
    use super::super::{default_renderers, find_renderer};
    use super::*;
    use crate::scale::infer_scales;
    use crate::text::measure_width;

    const X: (f64, f64) = (40.0, 600.0);
    const Y: (f64, f64) = (450.0, 20.0);

    fn numbers(values: &[Option<f64>]) -> ArrayRef {
        Arc::new(Float64Array::from(values.to_vec()))
    }

    /// A label worked out over a group is picked by the box of the rounded
    /// figure it prints.
    #[test]
    fn a_summarised_label_is_picked_where_it_is_printed() {
        let label = crate::channel::AGGREGATE_LABEL_COL;
        let batch = RecordBatch::try_from_iter([
            ("x", numbers(&[Some(1.0)])),
            ("y", numbers(&[Some(2.0)])),
            (label, numbers(&[Some(3.669_266_770_670_8)])),
        ])
        .expect("one row");
        let mut map = ChannelMap::new();
        for (channel, column) in [(Channel::X, "x"), (Channel::Y, "y"), (Channel::Text, label)] {
            map.insert(channel, column.to_string());
        }
        let scales = infer_scales(&batch, &map, X, Y);
        let drawn = elements(MarkKind::Text, &batch, &map, &scales);
        let [Element {
            outline: Outline::Box(rect),
            ..
        }] = drawn.as_slice()
        else {
            panic!("one label, one box");
        };
        assert!((rect.width() - measure_width("3.67", TEXT_MARK_SIZE)).abs() < 1e-6);
    }

    /// A mark, its columns, the channels they are on, and the rows it draws.
    type Case<'a> = (
        MarkKind,
        Vec<(&'a str, ArrayRef)>,
        &'a [(Channel, &'a str)],
        &'a [usize],
    );

    fn words(values: &[&str]) -> ArrayRef {
        Arc::new(StringArray::from(values.to_vec()))
    }

    /// A kind this build draws has an arm in [`elements`] or draws a summary,
    /// which `elements` itself asserts of the kind it is given.
    #[test]
    fn every_drawn_kind_has_elements_or_draws_a_summary() {
        let batch = RecordBatch::try_from_iter([("a", numbers(&[Some(1.0)]))]).expect("a row");
        for kind in MarkKind::all() {
            let found = elements(*kind, &batch, &ChannelMap::new(), &ScaleSet::new());
            assert!(found.is_empty(), "{kind} has no channel to be placed by");
        }
    }

    /// The paths `kind` draws, and the paths of its elements drawn the same way,
    /// each as the words the renderer hands the rasteriser.
    fn paths(
        kind: MarkKind,
        columns: Vec<(&str, ArrayRef)>,
        channels: &[(Channel, &str)],
        style: MarkStyle,
    ) -> (Vec<Element>, Vec<u32>, Vec<u32>) {
        let batch = RecordBatch::try_from_iter_with_nullable(
            columns
                .into_iter()
                .map(|(name, values)| (name, values, true)),
        )
        .expect("the columns are one length");
        let mut map = ChannelMap::new();
        for (channel, column) in channels {
            map.insert(*channel, (*column).to_string());
        }
        map.set_style(style);
        let registry = default_renderers();
        let renderer = find_renderer(&registry, kind).expect("the mark is drawn");
        let mut scales = infer_scales(&batch, &map, X, Y);
        renderer.augment_scales(&mut scales, &batch, &map, X, Y);
        let mut mark = Scene::new();
        renderer.render(&mut mark, &batch, &map, &scales, None);

        let found = elements(kind, &batch, &map, &scales);
        let mut again = Scene::new();
        let ink = Color::BLACK;
        let mut fill = |shape: &dyn Fn(&mut Scene)| shape(&mut again);
        for element in &found {
            match &element.outline {
                Outline::Circle(c) => {
                    fill(&|s| s.fill(Fill::NonZero, Affine::IDENTITY, ink, None, c));
                }
                Outline::Box(r) => {
                    fill(&|s| s.fill(Fill::NonZero, Affine::IDENTITY, ink, None, r));
                }
                Outline::Filled(p) => {
                    fill(&|s| s.fill(Fill::NonZero, Affine::IDENTITY, ink, None, p));
                }
                Outline::Stroke { path, width } => {
                    fill(&|s| s.stroke(&Stroke::new(*width), Affine::IDENTITY, ink, None, path));
                }
            }
        }
        (
            found,
            mark.encoding().path_data.clone(),
            again.encoding().path_data.clone(),
        )
    }

    #[test]
    fn each_list_is_the_paths_the_mark_drew() {
        let xy = [(Channel::X, "x"), (Channel::Y, "y")];
        let gap = || numbers(&[Some(1.0), None, Some(3.0), Some(2.0)]);
        let full = || numbers(&[Some(10.0), Some(20.0), Some(30.0), Some(-5.0)]);
        let names = || words(&["a", "b", "c", "d"]);
        let turn = || words(&["p", "q", "p", "q"]);
        let edges = [
            (Channel::X1, "x"),
            (Channel::X2, "x2"),
            (Channel::Y1, "y"),
            (Channel::Y2, "y2"),
        ];
        let ends = || numbers(&[Some(2.0), Some(2.0), Some(5.0), Some(4.0)]);
        let tops = || numbers(&[Some(20.0), Some(25.0), Some(45.0), Some(5.0)]);
        // The rows each mark has an element for, in the order it draws them.
        let cases: Vec<Case> = vec![
            (
                MarkKind::Dot,
                vec![("x", gap()), ("y", full())],
                &xy,
                &[0, 2, 3],
            ),
            // Larger dots first, so a small one is on top.
            (
                MarkKind::Dot,
                vec![("x", full()), ("y", full()), ("r", ends())],
                &[(Channel::X, "x"), (Channel::Y, "y"), (Channel::R, "r")],
                &[2, 3, 0, 1],
            ),
            (
                MarkKind::BarY,
                vec![("x", names()), ("y", gap())],
                &xy,
                &[0, 2, 3],
            ),
            (
                MarkKind::BarX,
                vec![("x", full()), ("y", names())],
                &xy,
                &[0, 1, 2, 3],
            ),
            (
                MarkKind::Cell,
                vec![("x", names()), ("y", turn())],
                &xy,
                &[0, 1, 2, 3],
            ),
            (
                MarkKind::CellX,
                vec![("x", names())],
                &[(Channel::X, "x")],
                &[0, 1, 2, 3],
            ),
            (
                MarkKind::CellY,
                vec![("y", turn())],
                &[(Channel::Y, "y")],
                &[0, 1, 2, 3],
            ),
            (
                MarkKind::TickX,
                vec![("x", gap()), ("y", names())],
                &xy,
                &[0, 2, 3],
            ),
            (
                MarkKind::TickY,
                vec![("x", names()), ("y", gap())],
                &xy,
                &[0, 2, 3],
            ),
            (
                MarkKind::Link,
                vec![("x", gap()), ("x2", ends()), ("y", full()), ("y2", tops())],
                &edges,
                &[0, 2, 3],
            ),
            (
                MarkKind::Arrow,
                vec![("x", gap()), ("x2", ends()), ("y", full()), ("y2", tops())],
                &edges,
                &[0, 2, 3],
            ),
            (
                MarkKind::Rect,
                vec![("x", gap()), ("x2", ends()), ("y", full()), ("y2", tops())],
                &edges,
                &[0, 2, 3],
            ),
            (
                MarkKind::RectY,
                vec![("x", gap()), ("x2", ends()), ("y", full())],
                &[(Channel::X1, "x"), (Channel::X2, "x2"), (Channel::Y, "y")],
                &[0, 2, 3],
            ),
            (
                MarkKind::Line,
                vec![("x", full()), ("y", full()), ("s", turn())],
                &[(Channel::X, "x"), (Channel::Y, "y"), (Channel::Stroke, "s")],
                &[0, 1],
            ),
            (
                MarkKind::LineX,
                vec![("x", gap()), ("y", full())],
                &xy,
                &[0],
            ),
            (
                MarkKind::AreaY,
                vec![("x", gap()), ("y", full())],
                &xy,
                &[0],
            ),
            (
                MarkKind::AreaX,
                vec![("x", full()), ("y", full())],
                &xy,
                &[0],
            ),
            (
                MarkKind::RuleX,
                vec![("x", gap()), ("y", full())],
                &xy,
                &[0, 2, 3],
            ),
            (
                MarkKind::RuleY,
                vec![("x", full()), ("y", gap())],
                &xy,
                &[0, 2, 3],
            ),
            (
                MarkKind::ErrorbarX,
                vec![
                    (crate::channel::ERRORBAR_AVG_COL, gap()),
                    (crate::channel::ERRORBAR_SE_COL, ends()),
                    ("y", names()),
                ],
                &[
                    (Channel::X, crate::channel::ERRORBAR_AVG_COL),
                    (Channel::Y, "y"),
                ],
                &[0, 2, 3],
            ),
            (
                MarkKind::ErrorbarY,
                vec![
                    ("x", names()),
                    (crate::channel::ERRORBAR_AVG_COL, gap()),
                    (crate::channel::ERRORBAR_SE_COL, ends()),
                ],
                &[
                    (Channel::X, "x"),
                    (Channel::Y, crate::channel::ERRORBAR_AVG_COL),
                ],
                &[0, 2, 3],
            ),
        ];
        for (kind, columns, channels, rows) in cases {
            let (found, drawn, again) = paths(kind, columns, channels, MarkStyle::default());
            let found: Vec<usize> = found.iter().map(|e| e.row).collect();
            assert_eq!(found, rows, "{kind:?}");
            assert!(!drawn.is_empty(), "{kind:?} drew nothing");
            assert_eq!(drawn, again, "{kind:?}");
        }
    }

    /// A specialist mark paints the shapes it lists, so what is held here is that
    /// a click at a row's own place finds that row.
    #[test]
    fn a_specialist_mark_is_picked_at_each_rows_place() {
        let columns = || {
            vec![
                ("x", numbers(&[Some(1.0), Some(2.0), Some(3.0), Some(4.0)])),
                (
                    "y",
                    numbers(&[Some(10.0), Some(30.0), Some(20.0), Some(5.0)]),
                ),
            ]
        };
        let xy = [(Channel::X, "x"), (Channel::Y, "y")];
        let batch = RecordBatch::try_from_iter(columns()).expect("rows");
        let mut map = ChannelMap::new();
        for (channel, column) in xy {
            map.insert(channel, column.to_string());
        }
        let scales = infer_scales(&batch, &map, X, Y);
        let places = row_points(&batch, &map, &scales);
        for kind in [
            MarkKind::Hexagon,
            MarkKind::Vector,
            MarkKind::VectorX,
            MarkKind::VectorY,
            MarkKind::Spike,
            MarkKind::Voronoi,
        ] {
            let (found, ..) = paths(kind, columns(), &xy, MarkStyle::default());
            assert_eq!(found.len(), 4, "{kind}");
            for (row, place) in places.iter().enumerate() {
                let place = place.expect("placed");
                let place = match kind {
                    // A spike stands on its place, so it is clicked just above.
                    MarkKind::Spike => place - kurbo::Vec2::new(0.0, 2.0),
                    // These points lie on the frame, where their cells are cut.
                    MarkKind::Voronoi => place.lerp(Point::new(320.0, 235.0), 0.01),
                    _ => place,
                };
                assert_eq!(crate::pick::at(&found, place), Some(row), "{kind}");
            }
        }
        for kind in [
            MarkKind::Hull,
            MarkKind::VoronoiMesh,
            MarkKind::DelaunayMesh,
        ] {
            let (found, ..) = paths(kind, columns(), &xy, MarkStyle::default());
            let rows: Vec<usize> = found.iter().map(|e| e.row).collect();
            assert_eq!(rows, [0], "{kind} is one shape");
        }
        let (links, ..) = paths(MarkKind::DelaunayLink, columns(), &xy, MarkStyle::default());
        assert!(links.len() >= 5, "four points have five edges or more");
    }

    /// A picture is picked by its box, and one that has not been read by nothing.
    #[test]
    fn a_picture_is_picked_once_it_is_drawn() {
        let batch = RecordBatch::try_from_iter([
            ("x", numbers(&[Some(1.0), Some(2.0)])),
            ("y", numbers(&[Some(1.0), Some(2.0)])),
        ])
        .expect("rows");
        let spec = "plot:\n  - { mark: image, data: { from: t }, x: x, y: y, src: ./a.png }\n";
        let spec = brightfield_spec::parse_spec(spec, brightfield_spec::Format::Yaml)
            .expect("parses")
            .spec;
        let Some(brightfield_spec::Component::Plot(plot)) = &spec.root else {
            panic!("a plot");
        };
        let brightfield_spec::Component::Mark(mark) = &plot.items[0] else {
            panic!("a mark");
        };
        let mut map = ChannelMap::from_mark(mark);
        let scales = infer_scales(&batch, &map, X, Y);
        let places = row_points(&batch, &map, &scales);
        for read in [false, true] {
            let mut pictures = crate::mark::Pictures::default();
            let picture = crate::mark::Picture::new(1, 1, vec![255; 4]).filter(|_| read);
            pictures.insert("./a.png", picture);
            map.specialist_mut().set_pictures(Arc::new(pictures));
            let found = elements(MarkKind::Image, &batch, &map, &scales);
            for (row, place) in places.iter().enumerate() {
                let picked = crate::pick::at(&found, place.expect("placed"));
                assert_eq!(picked, read.then_some(row));
            }
        }
    }

    /// A line's curve and series and an area's stacked bands are what a click is
    /// tested against, and each is reached at the width it is drawn.
    #[test]
    fn a_styled_line_or_area_is_picked_by_the_paths_it_drew() {
        let style = || MarkStyle {
            curve: Curve::MonotoneX,
            series: Series::Column("s".to_string()),
            stroke_width: Some(NumberOrColumn::Number(9.0)),
            ..MarkStyle::default()
        };
        let columns = || {
            vec![
                (
                    "x",
                    numbers(&[Some(2.0), Some(1.0), Some(3.0), Some(1.0), Some(2.0)]),
                ),
                (
                    "y",
                    numbers(&[Some(4.0), Some(2.0), Some(7.0), Some(5.0), Some(6.0)]),
                ),
                ("s", words(&["p", "p", "p", "q", "q"])),
            ]
        };
        let xy = [(Channel::X, "x"), (Channel::Y, "y")];
        for kind in [MarkKind::LineY, MarkKind::AreaY] {
            let (found, drawn, again) = paths(kind, columns(), &xy, style());
            let rows: Vec<usize> = found.iter().map(|e| e.row).collect();
            assert_eq!(rows, [0, 3], "{kind:?}");
            assert_eq!(drawn, again, "{kind:?}");
            if let Outline::Stroke { width, .. } = found[0].outline {
                assert_eq!(width, 9.0);
            }
        }
    }

    /// A click on a waffle's cells finds its row, standing or lying.
    #[test]
    fn a_waffle_is_picked_by_its_cells() {
        let names = || words(&["a", "b", "c"]);
        let counts = || numbers(&[Some(30.0), Some(55.0), Some(12.0)]);
        for (kind, x, y) in [
            (MarkKind::WaffleY, names(), counts()),
            (MarkKind::WaffleX, counts(), names()),
        ] {
            let columns = vec![("x", x), ("y", y)];
            let xy = [(Channel::X, "x"), (Channel::Y, "y")];
            let (found, ..) = paths(kind, columns, &xy, MarkStyle::default());
            assert_eq!(found.len(), 3, "{kind}");
            for element in &found {
                let Outline::Filled(path) = &element.outline else {
                    panic!("{kind} is filled");
                };
                let middle = path.bounding_box().center();
                assert_eq!(crate::pick::at(&found, middle), Some(element.row), "{kind}");
            }
        }
    }

    /// A line that changes width along the way is picked stretch by stretch, each
    /// at its own width and standing for the rows drawn that way.
    #[test]
    fn a_line_that_changes_its_look_is_picked_by_each_stretch_it_drew() {
        let style = MarkStyle {
            curve: Curve::Basis,
            series: Series::Column("s".to_string()),
            stroke_width: Some(NumberOrColumn::Column("w".to_string())),
            ..MarkStyle::default()
        };
        let columns = vec![
            (
                "x",
                numbers(&[Some(5.0), Some(1.0), Some(2.0), Some(3.0), Some(4.0)]),
            ),
            (
                "y",
                numbers(&[Some(4.0), Some(2.0), Some(7.0), Some(5.0), Some(6.0)]),
            ),
            (
                "w",
                numbers(&[Some(20.0), Some(1.0), Some(1.0), Some(20.0), Some(20.0)]),
            ),
            ("s", words(&["p"; 5])),
        ];
        let (found, drawn, again) = paths(
            MarkKind::LineY,
            columns,
            &[(Channel::X, "x"), (Channel::Y, "y")],
            style,
        );
        let stretches: Vec<(usize, f64)> = found
            .iter()
            .map(|e| match e.outline {
                Outline::Stroke { width, .. } => (e.row, width),
                _ => panic!("a line is a stroke"),
            })
            .collect();
        // The thin points are rows 1 and 2. The thick ones are 3, 4 and 0.
        assert_eq!(stretches, [(1, 1.0), (0, 20.0)]);
        assert_eq!(drawn, again);
    }

    /// A value that is not a number has no place on an axis, so its row is left out
    /// of the line and the rest are joined as if it were not there.
    #[test]
    fn a_line_leaves_out_a_row_whose_place_is_not_a_number() {
        let outlines = |rows: &[(f64, f64)]| {
            let xs: Vec<_> = rows.iter().map(|(x, _)| Some(*x)).collect();
            let ys: Vec<_> = rows.iter().map(|(_, y)| Some(*y)).collect();
            let (found, drawn, again) = paths(
                MarkKind::LineY,
                vec![("x", numbers(&xs)), ("y", numbers(&ys))],
                &[(Channel::X, "x"), (Channel::Y, "y")],
                MarkStyle::default(),
            );
            assert_eq!(drawn, again);
            found.into_iter().map(|e| e.outline).collect::<Vec<_>>()
        };
        // Out of order, and enough of them that sorting is more than a few swaps.
        let kept: Vec<(f64, f64)> = (0..40)
            .map(|i| (f64::from(i * 17 % 40), f64::from(i * 7 % 11)))
            .collect();
        let mut with_gaps = kept.clone();
        for at in [30, 19, 8, 3] {
            with_gaps.insert(at, (f64::NAN, 5.0));
        }
        with_gaps.insert(12, (6.5, f64::NAN));
        assert_eq!(outlines(&with_gaps), outlines(&kept));
    }

    /// `dx` and `dy` move what is drawn, so they move what a click lands on.
    #[test]
    fn a_mark_moved_by_dx_and_dy_is_picked_where_it_is_drawn() {
        let at = |style| {
            let (found, ..) = paths(
                MarkKind::Dot,
                vec![
                    ("x", numbers(&[Some(1.0), Some(2.0)])),
                    ("y", numbers(&[Some(1.0), Some(2.0)])),
                ],
                &[(Channel::X, "x"), (Channel::Y, "y")],
                style,
            );
            match found[0].outline {
                Outline::Circle(circle) => circle.center,
                _ => panic!("a dot is a circle"),
            }
        };
        let moved = MarkStyle {
            dx: 30.0,
            dy: -12.0,
            ..MarkStyle::default()
        };
        assert_eq!(at(moved) - at(MarkStyle::default()), Vec2::new(30.0, -12.0));
    }

    #[test]
    fn a_label_is_picked_by_the_line_of_text_it_draws() {
        let (found, ..) = paths(
            MarkKind::Text,
            vec![
                ("x", numbers(&[Some(1.0), Some(2.0)])),
                ("y", numbers(&[Some(1.0), Some(2.0)])),
                ("t", words(&["i", "a long label"])),
            ],
            &[(Channel::X, "x"), (Channel::Y, "y"), (Channel::Text, "t")],
            MarkStyle::default(),
        );
        let boxes: Vec<Rect> = found
            .iter()
            .map(|e| match e.outline {
                Outline::Box(rect) => rect,
                _ => panic!("a label is a box"),
            })
            .collect();
        assert!(boxes[1].width() > 5.0 * boxes[0].width());
        assert!(boxes[0].bounding_box().area() > 0.0);
    }

    #[test]
    fn a_mark_that_draws_a_summary_has_no_elements() {
        let (found, ..) = paths(
            MarkKind::RegressionY,
            vec![("x", numbers(&[Some(1.0)])), ("y", numbers(&[Some(1.0)]))],
            &[(Channel::X, "x"), (Channel::Y, "y")],
            MarkStyle::default(),
        );
        assert_eq!(found, []);
    }

    #[test]
    fn a_row_placed_on_one_axis_sits_midway_on_the_other() {
        let batch = RecordBatch::try_from_iter_with_nullable([(
            "x",
            numbers(&[Some(0.0), None, Some(10.0)]),
            true,
        )])
        .expect("one column");
        let mut map = ChannelMap::new();
        map.insert(Channel::X, "x".to_string());
        let mut scales = infer_scales(&batch, &map, X, Y);
        let (lo, hi) = (scales.get(Channel::X).expect("x").map_f64(0.0), X.1);
        assert!(lo < hi);
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: Y.0,
                range_end: Y.1,
                tuning: Default::default(),
            },
        );
        let points = row_points(&batch, &map, &scales);
        assert_eq!(points[0], Some(Point::new(lo, 235.0)));
        assert_eq!(points[1], None);
        assert_eq!(points[2].expect("placed").y, 235.0);
    }

    #[test]
    fn frame_anchored_text_row_points_use_placed_label_positions() {
        use brightfield_spec::layout::FrameAnchor;

        let batch = RecordBatch::try_from_iter_with_nullable([
            ("label", words(&["Pickups", "Dropoffs"]), false),
            (
                "keep",
                Arc::new(arrow::array::BooleanArray::from(vec![true, false])) as ArrayRef,
                false,
            ),
        ])
        .expect("two columns");
        let mut map = ChannelMap::new();
        map.insert(Channel::Text, "label".to_string());
        map.set_filter_column("keep".to_string());
        map.set_frame_anchor(FrameAnchor::TopLeft);
        map.set_dx(10.0);
        map.set_dy(12.0);
        let mut scales = ScaleSet::new();
        scales.set_plot_frame((20.0, 320.0, 15.0, 215.0));

        let points = row_points(&batch, &map, &scales);
        assert_eq!(points.len(), 2);
        let p0 = points[0].expect("row 0 placed");
        let expected_cx = 30.0 + measure_width("Pickups", TEXT_MARK_SIZE) / 2.0;
        assert!((p0.x - expected_cx).abs() < 1e-6);
        assert!(p0.y > 27.0);
        assert_eq!(points[1], None, "filtered-out row returns None");
    }

    #[test]
    fn literal_x_text_without_frame_anchor_uses_placed_label_in_row_points() {
        let batch = RecordBatch::try_from_iter_with_nullable([
            ("y", numbers(&[Some(50.0)]), false),
            ("label", words(&["Note"]), false),
        ])
        .expect("two columns");
        let mut map = ChannelMap::new();
        map.insert_literal(Channel::X, 20.0);
        map.insert(Channel::Y, "y".to_string());
        map.insert(Channel::Text, "label".to_string());

        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 0.0,
                range_end: 200.0,
                tuning: Default::default(),
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 200.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        let points = row_points(&batch, &map, &scales);
        let p0 = points[0].expect("row 0 placed");
        assert!(
            (p0.x - 40.0).abs() < 1e-6,
            "literal x=20 maps to 40 px, not plot midpoint 100 px: got {}",
            p0.x
        );
    }

    #[test]
    fn row_points_for_text_x_defaults_y_to_middle_and_snaps_interval() {
        use brightfield_spec::layout::{Interval, MarkStyle};

        let batch = RecordBatch::try_from_iter_with_nullable([
            ("x", numbers(&[Some(15.0), Some(35.0)]), false),
            ("y", numbers(&[Some(15.0), Some(35.0)]), false),
            ("label", words(&["A", "B"]), false),
        ])
        .expect("batch");
        let mut scales = ScaleSet::new();
        scales.set_plot_frame((0.0, 200.0, 20.0, 120.0));
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 0.0,
                range_end: 200.0,
                tuning: Default::default(),
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 120.0,
                range_end: 20.0,
                tuning: Default::default(),
            },
        );

        // Literal `x` on `textX` with no `frameAnchor` defaults `y` to frame middle (70).
        let mut lit_map = ChannelMap::new();
        lit_map.insert_literal(Channel::X, 20.0);
        lit_map.insert(Channel::Text, "label".to_string());
        let lit_points = row_points_for(MarkKind::TextX, &batch, &lit_map, &scales);
        let p0 = lit_points[0].expect("textX row 0 placed without explicit frameAnchor");
        assert!((p0.x - 40.0).abs() < 1e-6, "got {}", p0.x);
        assert!(
            p0.y.is_finite() && p0.y > 50.0 && p0.y < 90.0,
            "got {}",
            p0.y
        );

        // `textX` with `y` bound and `interval: 10` leaves `x` alone and snaps
        // `y` to the interval midpoint (12 -> 15, 38 -> 35).
        let batch_iv = RecordBatch::try_from_iter_with_nullable([
            ("x", numbers(&[Some(12.0), Some(38.0)]), false),
            ("y", numbers(&[Some(12.0), Some(38.0)]), false),
            ("label", words(&["A", "B"]), false),
        ])
        .expect("batch");
        let mut iv_map = ChannelMap::new();
        iv_map.insert(Channel::X, "x".to_string());
        iv_map.insert(Channel::Y, "y".to_string());
        iv_map.insert(Channel::Text, "label".to_string());
        iv_map.set_style(MarkStyle {
            interval: Some(Interval::Number(10.0)),
            ..MarkStyle::default()
        });
        let iv_points = row_points_for(MarkKind::TextX, &batch_iv, &iv_map, &scales);
        assert!((iv_points[0].expect("p0").x - 24.0).abs() < 1e-6);
        assert!((iv_points[1].expect("p1").x - 76.0).abs() < 1e-6);
        let half_em = f64::from(super::super::text::TEXT_MARK_SIZE) / 2.0;
        let expected_y0 = 120.0 - 15.0 - half_em;
        let expected_y1 = 120.0 - 35.0 - half_em;
        assert!((iv_points[0].expect("p0").y - expected_y0).abs() < 1e-6);
        assert!((iv_points[1].expect("p1").y - expected_y1).abs() < 1e-6);
    }

    #[test]
    fn row_points_for_dot_x_uses_placed_dots_while_plain_dot_keeps_unshifted_xy() {
        use brightfield_spec::layout::{Interval, MarkStyle};

        let batch = RecordBatch::try_from_iter_with_nullable([
            ("x", numbers(&[Some(12.0), Some(38.0)]), false),
            ("y", numbers(&[Some(12.0), Some(38.0)]), false),
        ])
        .expect("batch");
        let mut scales = ScaleSet::new();
        scales.set_plot_frame((0.0, 200.0, 20.0, 120.0));
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 0.0,
                range_end: 200.0,
                tuning: Default::default(),
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 120.0,
                range_end: 20.0,
                tuning: Default::default(),
            },
        );

        // `dotX` without `y` defaults `y` to frame middle (70).
        let mut dot_x = ChannelMap::new();
        dot_x.insert(Channel::X, "x".to_string());
        let plain_x = row_points_for(MarkKind::DotX, &batch, &dot_x, &scales);
        assert!((plain_x[0].expect("p0").x - 24.0).abs() < 1e-6);
        assert!((plain_x[0].expect("p0").y - 70.0).abs() < 1e-6);

        // `dotX` with `y` bound and `interval: 10` leaves `x` alone and snaps
        // `y` to the interval midpoint (12 -> 15 => 105 px, 38 -> 35 => 85 px).
        let mut dot_x_iv = dot_x;
        dot_x_iv.insert(Channel::Y, "y".to_string());
        dot_x_iv.set_style(MarkStyle {
            interval: Some(Interval::Number(10.0)),
            ..MarkStyle::default()
        });
        let snapped = row_points_for(MarkKind::DotX, &batch, &dot_x_iv, &scales);
        assert!((snapped[0].expect("p0").x - 24.0).abs() < 1e-6);
        assert!((snapped[1].expect("p1").x - 76.0).abs() < 1e-6);
        assert!((snapped[0].expect("p0").y - 105.0).abs() < 1e-6);
        assert!((snapped[1].expect("p1").y - 85.0).abs() < 1e-6);

        // Ordinary two-axis `dot` without `interval` ignores `dx` in `row_points_for`.
        let mut scatter = ChannelMap::new();
        scatter.insert(Channel::X, "x".to_string());
        scatter.insert(Channel::Y, "y".to_string());
        scatter.set_style(MarkStyle {
            dx: 20.0,
            ..MarkStyle::default()
        });
        let scatter_pts = row_points_for(MarkKind::Dot, &batch, &scatter, &scales);
        assert!((scatter_pts[0].expect("p0").x - 24.0).abs() < 1e-6);
    }
}

//! What a mark drew, as shapes a pointer can be tested against.
//!
//! Each arm places its rows with the helpers its renderer places them with, and
//! `each_list_is_the_paths_the_mark_drew` holds the two to the same paths, so a
//! click lands on what is on screen.

use std::collections::HashMap;

use arrow::record_batch::RecordBatch;
use brightfield_spec::vocab::{ImplStatus, MarkKind};
use kurbo::{BezPath, Circle, Point, Rect};

use crate::channel::{Channel, ChannelMap};
use crate::pick::{Element, Outline};
use crate::scale::{Scale, ScaleSet};
use crate::text::{measure_width, TextAnchor};

use super::bar::bar_spans;
use super::delaunay::{net_shapes, DelaunayKind};
use super::dot::{dot_position, DotRadius};
use super::image::picture_shapes;
use super::specialist::RowShape;
use super::text::{column_as_labels, placed_labels, TEXT_MARK_SIZE};
use super::vector::{hexagons, vectors, VectorShape};
use super::waffle::waffle_shapes;
use super::{
    column_as_f64, inset_rect, position_keys, resolve_position, BarAxis, GeoFeatures, LineAxis,
    RectKind, RectRenderer, RuleAxis, LINE_STROKE_WIDTH,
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
    let (filtered_storage, remap): (Option<RecordBatch>, Option<Vec<usize>>) =
        match super::filter_rows_for_mark(batch, channel_map) {
            super::MarkFilterRows::Unfiltered => (None, None),
            super::MarkFilterRows::MissingColumn(_) => return Vec::new(),
            super::MarkFilterRows::Filtered { batch, rows } => {
                if rows.is_empty() {
                    return Vec::new();
                }
                (Some(batch), Some(rows))
            }
        };
    let batch = filtered_storage.as_ref().unwrap_or(batch);
    let net = |net| net_shapes(net, batch, channel_map, scales);
    let found = match kind {
        MarkKind::Dot | MarkKind::DotX | MarkKind::DotY | MarkKind::Circle => {
            dots(batch, channel_map, scales)
        }
        MarkKind::BarX => bars(BarAxis::X, batch, channel_map, scales),
        MarkKind::BarY => bars(BarAxis::Y, batch, channel_map, scales),
        MarkKind::Rect => rects(RectKind::Xy, batch, channel_map, scales),
        MarkKind::RectX => rects(RectKind::X, batch, channel_map, scales),
        MarkKind::RectY => rects(RectKind::Y, batch, channel_map, scales),
        MarkKind::Cell => cells(batch, channel_map, scales),
        MarkKind::Line | MarkKind::LineY => lines(LineAxis::Y, batch, channel_map, scales),
        MarkKind::LineX => lines(LineAxis::X, batch, channel_map, scales),
        MarkKind::AreaY => area(LineAxis::Y, batch, channel_map, scales),
        MarkKind::AreaX => area(LineAxis::X, batch, channel_map, scales),
        MarkKind::RuleX => rules(RuleAxis::X, batch, channel_map, scales),
        MarkKind::RuleY => rules(RuleAxis::Y, batch, channel_map, scales),
        MarkKind::Text => labels(batch, channel_map, scales),
        MarkKind::Geo => Some(GeoFeatures::of(batch, channel_map, scales).into_elements()),
        MarkKind::WaffleX => waffle_shapes(BarAxis::X, batch, channel_map, scales).map(filled),
        MarkKind::WaffleY => waffle_shapes(BarAxis::Y, batch, channel_map, scales).map(filled),
        MarkKind::Hexagon => Some(filled(hexagons(batch, channel_map, scales))),
        MarkKind::Image => picture_shapes(batch, channel_map, scales).map(filled),
        MarkKind::Vector | MarkKind::VectorX | MarkKind::VectorY | MarkKind::Spike => {
            match vectors(kind == MarkKind::Spike, batch, channel_map, scales) {
                (VectorShape::Spike, shapes) => Some(filled(shapes)),
                (VectorShape::Arrow, shapes) => Some(lined(shapes)),
            }
        }
        MarkKind::Voronoi => Some(filled(net(DelaunayKind::Voronoi))),
        MarkKind::Hull => Some(filled(net(DelaunayKind::Hull))),
        MarkKind::VoronoiMesh => Some(lined(net(DelaunayKind::VoronoiMesh))),
        MarkKind::DelaunayMesh => Some(lined(net(DelaunayKind::DelaunayMesh))),
        MarkKind::DelaunayLink => Some(lined(net(DelaunayKind::DelaunayLink))),
        _ => {
            debug_assert!(
                kind.draws_a_summary() || kind.status() == ImplStatus::Unimplemented,
                "{kind} draws its rows, so a click has to find them"
            );
            None
        }
    };
    let mut elems = found.unwrap_or_default();
    if let Some(rows) = remap {
        for elem in &mut elems {
            elem.row = rows[elem.row];
        }
    }
    elems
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
fn lined(shapes: Vec<RowShape>) -> Vec<Element> {
    shapes
        .into_iter()
        .map(|shape| Element {
            row: shape.row,
            outline: Outline::Stroke {
                path: shape.placed(),
                width: LINE_STROKE_WIDTH,
            },
        })
        .collect()
}

/// Where each row of `batch` sits, from its `x` and `y`: the points a nearest
/// pick measures to. A mark that places a row by one axis alone has the plot's
/// own middle on the other, so a pick along the placed axis still finds it.
#[must_use]
pub fn row_points(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Vec<Option<Point>> {
    let filter_mask = match channel_map.filter_column() {
        Some(col) => match super::row_filter_mask(batch, col) {
            Some(mask) => Some(mask),
            None => return vec![None; batch.num_rows()],
        },
        None => None,
    };
    // Frame-anchored or literal-positioned text marks place each row through
    // `placed_labels`, so nearest-pick measures to each drawn label's centre
    // rather than the plot midpoint or `None`.
    if channel_map.get(Channel::Text).is_some()
        && (channel_map.frame_anchor().is_some()
            || channel_map.literal(Channel::X).is_some()
            || channel_map.literal(Channel::Y).is_some())
    {
        let mut points = vec![None; batch.num_rows()];
        if let Some(placed) = placed_labels(batch, channel_map, scales) {
            let size = channel_map.font_size().unwrap_or(TEXT_MARK_SIZE);
            for item in placed {
                if filter_mask.as_ref().is_some_and(|m| !m[item.row]) {
                    continue;
                }
                let width = measure_width(&item.text, size);
                let cx = match item.anchor {
                    TextAnchor::Start => item.x + width / 2.0,
                    TextAnchor::Middle => item.x,
                    TextAnchor::End => item.x - width / 2.0,
                };
                let cy = item.baseline - f64::from(size) / 2.0;
                if cx.is_finite() && cy.is_finite() {
                    points[item.row] = Some(Point::new(cx, cy));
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
            .get(channel)
            .map_or(0.0, |s| f64::midpoint(s.range_start(), s.range_end()))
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

/// A position scale and the column placed on it.
type Placed<'a> = (&'a Scale, Place);

/// The two position scales and the columns placed on them.
fn placed<'a>(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &'a ScaleSet,
) -> Option<(Placed<'a>, Placed<'a>)> {
    let axis = |channel: Channel| {
        let scale = scales.get(channel)?;
        Some((scale, Place::of(batch, channel_map.get(channel)?, scale)))
    };
    Some((axis(Channel::X)?, axis(Channel::Y)?))
}

fn dots(batch: &RecordBatch, map: &ChannelMap, scales: &ScaleSet) -> Option<Vec<Element>> {
    let ((xs, x), (ys, y)) = placed(batch, map, scales)?;
    let radius = DotRadius::of(scales, map, batch);
    let mut order: Vec<(usize, f64)> = (0..batch.num_rows())
        .filter_map(|i| Some((i, radius.radius(i)?)))
        .collect();
    if radius.is_channel() {
        order.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    Some(
        order
            .into_iter()
            .filter_map(|(row, r)| {
                let at = dot_position(
                    map.projection(),
                    xs,
                    ys,
                    x.number(row),
                    x.key(row),
                    y.number(row),
                    y.key(row),
                )?;
                Some(Element {
                    row,
                    outline: Outline::Circle(Circle::new(at, r)),
                })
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
    let values = column_as_f64(batch, map.get(value)?)?;
    let spans = bar_spans(&keys, &values, map.bar_stack().is_some());
    let inset = map.inset().unwrap_or(0.0);
    Some(
        keys.iter()
            .zip(spans)
            .enumerate()
            .filter_map(|(row, (key, span))| {
                let (span, centre) = (span?, band_scale.map_category(key.as_deref()?)?);
                let (from, to) = (value_scale.map_f64(span.from), value_scale.map_f64(span.to));
                let (lo, hi) = (from.min(to), from.max(to));
                let rect = match axis {
                    BarAxis::Y => inset_rect(centre - half, lo, centre + half, hi, inset),
                    BarAxis::X => inset_rect(lo, centre - half, hi, centre + half, inset),
                }?;
                Some(boxed(row, rect))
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
    let inset = map.inset().unwrap_or(0.0);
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
                    .then(|| inset_rect(left, top, right, bottom, inset))?
                    .map(|rect| boxed(i, rect))
            })
            .collect(),
    )
}

fn cells(batch: &RecordBatch, map: &ChannelMap, scales: &ScaleSet) -> Option<Vec<Element>> {
    let ((xs, x), (ys, y)) = placed(batch, map, scales)?;
    let (half_w, half_h) = (xs.band_width()? / 2.0, ys.band_width()? / 2.0);
    let inset = map.inset().unwrap_or(0.0);
    Some(
        (0..batch.num_rows())
            .filter_map(|i| {
                let (cx, cy) = (xs.map_category(x.key(i)?)?, ys.map_category(y.key(i)?)?);
                let rect = inset_rect(cx - half_w, cy - half_h, cx + half_w, cy + half_h, inset)?;
                Some(boxed(i, rect))
            })
            .collect(),
    )
}

/// One element for each series, which carries the first row the series holds.
fn lines(
    axis: LineAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let ((xs, x), (ys, y)) = placed(batch, map, scales)?;
    let groups = map
        .get(Channel::Stroke)
        .filter(|_| map.colour(Channel::Stroke).is_none())
        .and_then(|column| column_as_labels(batch, column));
    let mut series: Vec<(usize, Vec<Point>)> = Vec::new();
    let mut seen: HashMap<Option<&str>, usize> = HashMap::new();
    for row in 0..batch.num_rows() {
        let (Some(px), Some(py)) = (x.at(xs, row), y.at(ys, row)) else {
            continue;
        };
        let key = groups.as_ref().and_then(|g| g[row].as_deref());
        let slot = *seen.entry(key).or_insert_with(|| {
            series.push((row, Vec::new()));
            series.len() - 1
        });
        series[slot].1.push(Point::new(px, py));
    }
    Some(
        series
            .into_iter()
            .filter_map(|(row, points)| {
                Some(Element {
                    row,
                    outline: Outline::Stroke {
                        path: BezPath::from_vec(
                            along(axis, points)?
                                .enumerate()
                                .map(|(i, p)| match i {
                                    0 => kurbo::PathEl::MoveTo(p),
                                    _ => kurbo::PathEl::LineTo(p),
                                })
                                .collect(),
                        ),
                        width: LINE_STROKE_WIDTH,
                    },
                })
            })
            .collect(),
    )
}

/// `points` in order along the axis the mark is drawn over, or `None` for fewer
/// than the two a line needs.
fn along(axis: LineAxis, mut points: Vec<Point>) -> Option<impl Iterator<Item = Point>> {
    points.sort_by(|a, b| {
        match axis {
            LineAxis::Y => a.x.partial_cmp(&b.x),
            LineAxis::X => a.y.partial_cmp(&b.y),
        }
        .unwrap_or(std::cmp::Ordering::Equal)
    });
    (points.len() >= 2).then(|| points.into_iter())
}

fn area(
    axis: LineAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let ((xs, x), (ys, y)) = placed(batch, map, scales)?;
    if [xs, ys].iter().any(|s| matches!(s, Scale::Band { .. })) {
        return None;
    }
    let mut first = None;
    let mut points = Vec::new();
    for row in 0..batch.num_rows() {
        if let (Some(xv), Some(yv)) = (x.number(row), y.number(row)) {
            first.get_or_insert(row);
            points.push(Point::new(xs.map_f64(xv), ys.map_f64(yv)));
        }
    }
    let points: Vec<Point> = along(axis, points)?.collect();
    let foot = |p: Point| match axis {
        LineAxis::Y => Point::new(p.x, ys.map_f64(0.0)),
        LineAxis::X => Point::new(xs.map_f64(0.0), p.y),
    };
    let mut path = BezPath::new();
    path.move_to(foot(points[0]));
    for &p in &points {
        path.line_to(p);
    }
    path.line_to(foot(points[points.len() - 1]));
    path.close_path();
    Some(vec![Element {
        row: first?,
        outline: Outline::Filled(path),
    }])
}

fn rules(
    axis: RuleAxis,
    batch: &RecordBatch,
    map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Vec<Element>> {
    let (position, span) = match axis {
        RuleAxis::X => (Channel::X, Channel::Y),
        RuleAxis::Y => (Channel::Y, Channel::X),
    };
    let (scale, across) = (scales.get(position)?, scales.get(span)?);
    let values = match map.literal(position) {
        Some(value) => vec![Some(value)],
        None => column_as_f64(batch, map.get(position)?)?,
    };
    let (from, to) = (across.range_start(), across.range_end());
    Some(
        values
            .into_iter()
            .enumerate()
            .filter_map(|(row, value)| {
                let at = scale.map_f64(value?);
                let mut path = BezPath::new();
                match axis {
                    RuleAxis::X => {
                        path.move_to((at, from));
                        path.line_to((at, to));
                    }
                    RuleAxis::Y => {
                        path.move_to((from, at));
                        path.line_to((to, at));
                    }
                }
                Some(Element {
                    row,
                    outline: Outline::Stroke {
                        path,
                        width: LINE_STROKE_WIDTH,
                    },
                })
            })
            .collect(),
    )
}

/// A label is picked by the box of its line of text, which stands on the
/// baseline the label is drawn at.
fn labels(batch: &RecordBatch, map: &ChannelMap, scales: &ScaleSet) -> Option<Vec<Element>> {
    let placed = placed_labels(batch, map, scales)?;
    let size = map.font_size().unwrap_or(TEXT_MARK_SIZE);
    Some(
        placed
            .into_iter()
            .map(|item| {
                let width = measure_width(&item.text, size);
                let (left, right) = match item.anchor {
                    TextAnchor::Start => (item.x, item.x + width),
                    TextAnchor::Middle => (item.x - width / 2.0, item.x + width / 2.0),
                    TextAnchor::End => (item.x - width, item.x),
                };
                boxed(
                    item.row,
                    Rect::new(left, item.baseline - f64::from(size), right, item.baseline),
                )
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
    use kurbo::{Affine, Shape, Stroke};
    use peniko::{Color, Fill};
    use vello::Scene;

    use super::super::{default_renderers, find_renderer};
    use super::*;
    use crate::scale::infer_scales;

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
                    for piece in path.segments() {
                        let piece = piece.to_path(0.1);
                        fill(&|s| {
                            s.stroke(&Stroke::new(*width), Affine::IDENTITY, ink, None, &piece);
                        });
                    }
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
        ];
        for (kind, columns, channels, rows) in cases {
            let (found, drawn, again) = paths(kind, columns, channels);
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
            let (found, ..) = paths(kind, columns(), &xy);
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
            let (found, ..) = paths(kind, columns(), &xy);
            let rows: Vec<usize> = found.iter().map(|e| e.row).collect();
            assert_eq!(rows, [0], "{kind} is one shape");
        }
        let (links, ..) = paths(MarkKind::DelaunayLink, columns(), &xy);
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
            let (found, ..) = paths(kind, columns, &xy);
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
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 200.0,
                range_end: 0.0,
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
}

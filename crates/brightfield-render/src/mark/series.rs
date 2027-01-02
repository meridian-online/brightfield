//! Splits a mark's rows into the lines or areas they make, and draws a line
//! whose colour or width may change along it.

use std::collections::HashMap;
use std::ops::Range;

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::Series;
use kurbo::{BezPath, Point, Stroke};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::curve::{line_path, CurveStyle};
use crate::marker::{MarkerInk, Markers};
use crate::paint::Paint;
use crate::scale::ScaleSet;

use super::outline::{fills_its_shape, strokes_its_line, Outline, ShapeFill};
use super::{column_as_labels, constant_ink};

/// The column whose values split the mark's rows into series: the one `z`
/// names, or the one its `colour` channel is read from.
pub(super) fn series_column(channel_map: &ChannelMap, colour: Channel) -> Option<&str> {
    match &channel_map.style().series {
        Series::ByColour => channel_map
            .get(colour)
            .filter(|_| channel_map.colour(colour).is_none()),
        Series::One => None,
        Series::Column(column) => Some(column),
    }
}

/// The colour channel that splits a line into series where no `z` does: the
/// `fill` of one that fills its shape and reads it from a column, or the `stroke`.
pub(super) fn line_colour(channel_map: &ChannelMap, scales: &ScaleSet) -> Channel {
    let filled = fills_its_shape(channel_map, scales.ink())
        && channel_map.has(Channel::Fill)
        && channel_map.colour(Channel::Fill).is_none();
    if filled {
        Channel::Fill
    } else {
        Channel::Stroke
    }
}

/// `rows` split into one list for each series, in the order the series first
/// appear.
///
/// A number column is keyed by its values written out, so `stroke: year` makes
/// a line for each year.
pub(super) fn split_into_series<T>(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    colour: Channel,
    rows: impl Iterator<Item = (usize, T)>,
) -> Vec<Vec<(usize, T)>> {
    let keys =
        series_column(channel_map, colour).and_then(|column| column_as_labels(batch, column));
    let mut series: Vec<Vec<(usize, T)>> = Vec::new();
    let mut seen: HashMap<Option<String>, usize> = HashMap::new();
    for (row, item) in rows {
        let key = keys.as_ref().and_then(|keys| keys[row].clone());
        let slot = *seen.entry(key).or_insert_with(|| {
            series.push(Vec::new());
            series.len() - 1
        });
        series[slot].push((row, item));
    }
    series
}

/// The curve a mark's options ask for.
pub(super) fn curve_of(channel_map: &ChannelMap) -> CurveStyle {
    let style = channel_map.style();
    CurveStyle {
        curve: style.curve,
        tension: style.tension,
    }
}

/// How one part of a line is drawn.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    stroke: Color,
    width: f64,
    /// The colour of the shape it makes, for a line that fills its shape.
    fill: Option<Color>,
}

/// A part of a line drawn in one colour and width.
struct Stretch {
    /// The place in the line's points of the stretch's first point.
    start: usize,
    /// The place of its last point.
    end: usize,
    look: Look,
    /// The places of the points whose own look it is.
    alike: Range<usize>,
}

/// One line as it is stroked.
pub(super) struct LineShape {
    pub(super) row: usize,
    pub(super) path: BezPath,
    pub(super) width: f64,
}

/// Draws a mark's lines.
pub(super) struct LinePainter<'a> {
    paint: Paint,
    by_row: Option<Outline<'a>>,
    fill: Option<ShapeFill<'a>>,
    /// Whether the line itself is drawn.
    strokes: bool,
    constant: Color,
    page: Color,
    curve: CurveStyle,
    markers: Markers,
    /// Whether a column says which rows make a line.
    in_series: bool,
}

/// The markers one stretch of a line wears, where the line changes its look
/// part way along. `start` is the stretch's first point, `end` its last, and
/// `count` how many the line has.
///
/// These are Observable Plot 0.6.17's rules. A line that is one of a series
/// starts at its first stretch of two points or more and ends at its last, and
/// the point a later stretch begins at wears the middle marker. With no series
/// each stretch is a line of its own.
fn stretch_markers(
    markers: Markers,
    in_series: bool,
    start: usize,
    end: usize,
    count: usize,
) -> Markers {
    if !in_series {
        return markers;
    }
    let is_line = end > start;
    Markers {
        start: if is_line && start == 0 {
            markers.start
        } else {
            markers.mid
        },
        mid: markers.mid,
        end: markers.end.filter(|_| is_line && end + 1 == count),
    }
}

impl<'a> LinePainter<'a> {
    /// The painter for `channel_map`'s lines, `width` wide unless they set their own.
    pub(super) fn of(
        batch: &'a RecordBatch,
        channel_map: &ChannelMap,
        scales: &'a ScaleSet,
        width: f64,
    ) -> Self {
        let style = channel_map.style();
        Self {
            paint: Paint::of(channel_map, batch, Stroke::new(width)),
            by_row: channel_map
                .has(Channel::Stroke)
                .then(|| Outline::or_fill(scales, channel_map, batch)),
            fill: ShapeFill::of(scales, channel_map, batch),
            strokes: strokes_its_line(channel_map, scales.ink()),
            constant: constant_ink(channel_map, scales.ink()),
            page: scales.ink().background,
            curve: curve_of(channel_map),
            markers: Markers {
                start: style.marker_start,
                mid: style.marker_mid,
                end: style.marker_end,
            },
            in_series: series_column(channel_map, line_colour(channel_map, scales)).is_some(),
        }
    }

    fn colour(&self, row: usize) -> Color {
        self.by_row
            .as_ref()
            .map_or(self.constant, |stroke| stroke.colour(row))
    }

    /// Draw the line through `points`, each with the row it came from. Where
    /// the rows change colour, opacity or width the line does too, from the
    /// point that changes it, as Observable Plot's does.
    pub(super) fn draw(&self, scene: &mut Scene, points: &[(usize, Point)]) {
        // One point makes no line, and shows only as a marker.
        if points.len() < 2 && self.markers.is_empty() {
            return;
        }
        for stretch in self.stretches(points) {
            let Stretch {
                start, end, look, ..
            } = stretch;
            let along: Vec<Point> = points[start..=end].iter().map(|(_, p)| *p).collect();
            if along.len() > 1 || !self.markers.is_empty() {
                let markers =
                    stretch_markers(self.markers, self.in_series, start, end, points.len());
                self.draw_stretch(scene, points[start].0, &along, look, markers);
            }
        }
    }

    /// The stretches `draw` cuts the line through `points` into: one for a line
    /// of one look.
    fn stretches(&self, points: &[(usize, Point)]) -> Vec<Stretch> {
        let ink = |row: usize| Look {
            stroke: self.paint.stroke_colour(self.colour(row), row),
            width: self.paint.width(row),
            fill: self
                .fill
                .as_ref()
                .map(|fill| self.paint.fill_colour(fill.colour(row), row)),
        };
        let mut stretches = Vec::new();
        let mut start = 0;
        while start < points.len() {
            let look = ink(points[start].0);
            // The point that changes the look is this stretch's last and the
            // next one's first, so the line has no gap.
            let changes = (start + 1..points.len()).find(|&i| ink(points[i].0) != look);
            let end = changes.unwrap_or(points.len() - 1);
            stretches.push(Stretch {
                start,
                end,
                look,
                alike: start..changes.unwrap_or(points.len()),
            });
            start = changes.unwrap_or(points.len());
        }
        stretches
    }

    /// The lines `draw` strokes through `points`, for a pointer to be tested
    /// against. Each carries the first row of those that share its look.
    pub(super) fn shapes(&self, points: &[(usize, Point)]) -> Vec<LineShape> {
        self.stretches(points)
            .into_iter()
            .filter(|stretch| stretch.end > stretch.start && stretch.look.width > 0.0)
            .filter_map(|stretch| {
                let along: Vec<Point> = points[stretch.start..=stretch.end]
                    .iter()
                    .map(|(_, p)| *p)
                    .collect();
                Some(LineShape {
                    row: points[stretch.alike].iter().map(|(row, _)| *row).min()?,
                    path: line_path(&along, self.curve),
                    width: stretch.look.width,
                })
            })
            .collect()
    }

    fn draw_stretch(
        &self,
        scene: &mut Scene,
        row: usize,
        points: &[Point],
        look: Look,
        markers: Markers,
    ) {
        let path = line_path(points, self.curve);
        let line = self.strokes.then_some((look.stroke, look.width));
        self.paint.draw_inked(scene, &path, look.fill, line);
        let line = self.paint.marker_colour(self.colour(row), row);
        let page = self.paint.marker_colour(self.page, row);
        let of = |ink| match ink {
            MarkerInk::Line => line,
            MarkerInk::Page => page,
        };
        for marker in markers.shapes(&path, look.width) {
            self.paint.draw_marker(
                scene,
                &marker,
                marker.fill.map(of),
                marker.stroke.map(|(ink, _)| of(ink)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use brightfield_spec::layout::Marker;

    use super::*;

    const WORN: Markers = Markers {
        start: Some(Marker::Dot),
        mid: Some(Marker::Tick),
        end: Some(Marker::Arrow),
    };

    /// Three points whose last changes colour are a stretch of three and one of
    /// a single point. Observable Plot 0.6.17 ends the line on the first, and
    /// puts the middle marker on the second.
    #[test]
    fn a_line_that_changes_at_its_last_point_ends_on_its_last_segment() {
        assert_eq!(stretch_markers(WORN, true, 0, 2, 3), WORN);
        let after = Markers {
            start: WORN.mid,
            mid: WORN.mid,
            end: None,
        };
        assert_eq!(stretch_markers(WORN, true, 2, 2, 3), after);
        // A series of one point wears the middle marker there too.
        assert_eq!(stretch_markers(WORN, true, 0, 0, 1), after);
    }

    /// Without a series, Plot marks both ends of each stretch.
    #[test]
    fn each_stretch_of_a_line_in_no_series_wears_every_marker() {
        assert_eq!(stretch_markers(WORN, false, 0, 1, 3), WORN);
        assert_eq!(stretch_markers(WORN, false, 1, 2, 3), WORN);
    }
}

//! Splits a mark's rows into the lines or areas they make, and draws a line
//! whose colour or width may change along it.

use std::collections::HashMap;

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::Series;
use kurbo::{Point, Stroke};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::curve::{line_path, CurveStyle};
use crate::marker::{MarkerInk, Markers};
use crate::paint::Paint;
use crate::scale::ScaleSet;

use super::outline::Outline;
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

/// Draws a mark's lines.
pub(super) struct LinePainter<'a> {
    paint: Paint,
    by_row: Option<Outline<'a>>,
    constant: Color,
    page: Color,
    curve: CurveStyle,
    markers: Markers,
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
            constant: constant_ink(channel_map, scales.ink()),
            page: scales.ink().background,
            curve: curve_of(channel_map),
            markers: Markers {
                start: style.marker_start,
                mid: style.marker_mid,
                end: style.marker_end,
            },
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
        let ink = |row: usize| {
            (
                self.paint.stroke_colour(self.colour(row), row),
                self.paint.width(row),
            )
        };
        let mut start = 0;
        while start < points.len() {
            let look = ink(points[start].0);
            // The point that changes the look is this stretch's last and the
            // next one's first, so the line has no gap.
            let end = (start + 1..points.len())
                .find(|&i| ink(points[i].0) != look)
                .unwrap_or(points.len() - 1);
            let last = end == points.len() - 1 && ink(points[end].0) == look;
            let stretch: Vec<Point> = points[start..=end].iter().map(|(_, p)| *p).collect();
            if stretch.len() > 1 || !self.markers.is_empty() {
                self.draw_stretch(scene, points[start].0, &stretch, look, start == 0, last);
            }
            if last {
                break;
            }
            start = end;
        }
    }

    fn draw_stretch(
        &self,
        scene: &mut Scene,
        row: usize,
        points: &[Point],
        look: (Color, f64),
        first: bool,
        last: bool,
    ) {
        let path = line_path(points, self.curve);
        self.paint.draw_inked(scene, &path, None, Some(look));
        let markers = Markers {
            start: if first {
                self.markers.start
            } else {
                self.markers.mid
            },
            mid: self.markers.mid,
            end: self.markers.end.filter(|_| last),
        };
        let line = self.paint.marker_colour(self.colour(row), row);
        let page = self.paint.marker_colour(self.page, row);
        let of = |ink| match ink {
            MarkerInk::Line => line,
            MarkerInk::Page => page,
        };
        for marker in markers.shapes(&path, look.1) {
            self.paint.draw_inked(
                scene,
                &marker.path,
                marker.fill.map(of),
                marker.stroke.map(|(ink, width)| (of(ink), width)),
            );
        }
    }
}

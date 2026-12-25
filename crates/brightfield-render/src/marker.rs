//! The marks drawn on a line's points: Mosaic's `marker:`, `markerStart:`,
//! `markerMid:` and `markerEnd:`.
//!
//! The shapes and sizes are Observable Plot's, which are SVG markers: each
//! grows with the width of the line it sits on.

use std::f64::consts::FRAC_PI_2;

pub use brightfield_spec::layout::Marker;
use kurbo::{Affine, BezPath, Circle, PathEl, Point, Shape, Vec2};

/// How far a flattened circle may lie from the true one, in pixels.
const TOLERANCE: f64 = 0.01;

/// `marker` on `vertex` of a line `stroke_width` wide.
#[must_use]
pub fn marker_shape(marker: Marker, vertex: &Vertex, stroke_width: f64) -> MarkerShape {
    // An SVG marker's units are the line's width; all but the ticks are
    // drawn on a 10 by 10 grid shown at 6.67.
    let grid = match marker {
        Marker::Tick | Marker::TickX | Marker::TickY => 1.0,
        _ => 0.667,
    };
    let scale = grid * stroke_width;
    let turn = match marker {
        Marker::Arrow | Marker::Tick => vertex.angle,
        Marker::ArrowReverse if vertex.position == Position::Start => {
            vertex.angle + std::f64::consts::PI
        }
        Marker::ArrowReverse => vertex.angle,
        Marker::TickX => FRAC_PI_2,
        Marker::Dot | Marker::CircleFill | Marker::CircleStroke | Marker::TickY => 0.0,
    };
    let (path, fill, stroke) = match marker {
        Marker::Arrow | Marker::ArrowReverse => {
            let mut head = BezPath::new();
            head.move_to((-1.5, -3.0));
            head.line_to((1.5, 0.0));
            head.line_to((-1.5, 3.0));
            (head, None, Some((MarkerInk::Line, 1.5)))
        }
        Marker::Dot => (circle(2.5), Some(MarkerInk::Line), None),
        Marker::CircleFill => (
            circle(3.0),
            Some(MarkerInk::Line),
            Some((MarkerInk::Page, 1.5)),
        ),
        Marker::CircleStroke => (
            circle(3.0),
            Some(MarkerInk::Page),
            Some((MarkerInk::Line, 1.5)),
        ),
        Marker::Tick | Marker::TickX | Marker::TickY => {
            let mut tick = BezPath::new();
            tick.move_to((0.0, -3.0));
            tick.line_to((0.0, 3.0));
            (tick, None, Some((MarkerInk::Line, 1.0)))
        }
    };
    let place =
        Affine::translate(vertex.at.to_vec2()) * Affine::rotate(turn) * Affine::scale(scale);
    MarkerShape {
        marker,
        scale,
        path: place * path,
        fill,
        stroke: stroke.map(|(ink, width)| (ink, width * scale)),
    }
}

/// Which markers a line wears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Markers {
    /// On the first point.
    pub start: Option<Marker>,
    /// On the points between.
    pub mid: Option<Marker>,
    /// On the last point.
    pub end: Option<Marker>,
}

impl Markers {
    /// Whether the line wears none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.start.is_none() && self.mid.is_none() && self.end.is_none()
    }

    /// The markers of a line `stroke_width` wide drawn along `path`, in the
    /// order they are painted.
    #[must_use]
    pub fn shapes(&self, path: &BezPath, stroke_width: f64) -> Vec<MarkerShape> {
        if self.is_empty() {
            return Vec::new();
        }
        vertices(path)
            .iter()
            .filter_map(|vertex| {
                let marker = match vertex.position {
                    Position::Start => self.start,
                    Position::Middle => self.mid,
                    Position::End => self.end,
                }?;
                Some(marker_shape(marker, vertex, stroke_width))
            })
            .collect()
    }
}

/// Which colour a part of a marker is painted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerInk {
    /// The colour of the line it sits on.
    Line,
    /// The colour of the page behind the plot.
    Page,
}

/// One marker, placed.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkerShape {
    /// Which marker it is.
    pub marker: Marker,
    /// How many pixels one of its own units is.
    pub scale: f64,
    /// Its outline, in the plot's pixels.
    pub path: BezPath,
    /// What it is filled with.
    pub fill: Option<MarkerInk>,
    /// What it is outlined with, and how wide.
    pub stroke: Option<(MarkerInk, f64)>,
}

/// Where a point is on its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// The first point.
    Start,
    /// A point between.
    Middle,
    /// The last point.
    End,
}

/// A point of a line, and which way the line runs through it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    /// The point.
    pub at: Point,
    /// The line's direction there in radians: halfway between the way in and
    /// the way out.
    pub angle: f64,
    /// Where on the line it is.
    pub position: Position,
}

/// The points of `path` and its direction at each, as SVG reads them.
#[must_use]
pub fn vertices(path: &BezPath) -> Vec<Vertex> {
    // Each point, with the direction the line arrives and leaves in.
    let mut points: Vec<(Point, Option<Vec2>, Option<Vec2>)> = Vec::new();
    let mut start = Point::ZERO;
    for element in path.elements() {
        let last = points.last().map_or(Point::ZERO, |(p, _, _)| *p);
        let (to, controls) = match *element {
            PathEl::MoveTo(p) => {
                start = p;
                points.push((p, None, None));
                continue;
            }
            PathEl::LineTo(p) => (p, vec![]),
            PathEl::QuadTo(a, p) => (p, vec![a]),
            PathEl::CurveTo(a, b, p) => (p, vec![a, b]),
            PathEl::ClosePath => (start, vec![]),
        };
        // A control point on top of an end gives no direction, so the next one
        // along is used.
        let leaves = controls
            .iter()
            .chain([&to])
            .map(|c| *c - last)
            .find(|d| d.hypot2() > 0.0);
        let arrives = controls
            .iter()
            .rev()
            .chain([&last])
            .map(|c| to - *c)
            .find(|d| d.hypot2() > 0.0);
        if let Some((_, _, out)) = points.last_mut() {
            *out = leaves;
        }
        points.push((to, arrives, None));
    }
    let count = points.len();
    points
        .into_iter()
        .enumerate()
        .flat_map(|(i, (at, arrives, leaves))| {
            let angle = match (arrives, leaves) {
                (Some(a), Some(b)) => {
                    let middle = a / a.hypot() + b / b.hypot();
                    if middle.hypot2() > 1e-12 {
                        middle.atan2()
                    } else {
                        a.atan2() + FRAC_PI_2
                    }
                }
                (Some(d), None) | (None, Some(d)) => d.atan2(),
                (None, None) => 0.0,
            };
            let vertex = |position| Vertex {
                at,
                angle,
                position,
            };
            // A line of one point has a start and an end there.
            match (i == 0, i + 1 == count) {
                (true, true) => vec![vertex(Position::Start), vertex(Position::End)],
                (true, false) => vec![vertex(Position::Start)],
                (false, true) => vec![vertex(Position::End)],
                (false, false) => vec![vertex(Position::Middle)],
            }
        })
        .collect()
}

fn circle(r: f64) -> BezPath {
    Circle::new(Point::ZERO, r).to_path(TOLERANCE)
}

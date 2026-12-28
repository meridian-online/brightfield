//! The path of an arrow between two points: Mosaic's `arrow` mark and its
//! `bend`, `sweep`, `headAngle`, `headLength` and inset options.
//!
//! The geometry is Observable Plot's: the shaft is a straight line or an arc
//! of a circle, and the head is two wings that meet at its end.

use kurbo::{Arc, BezPath, Point, Vec2};

/// The radius past which an arc is drawn as a straight line.
const STRAIGHT_RADIUS: f64 = 1e5;

/// Which way an arrow's bend turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sweep {
    /// Clockwise for a positive bend, whichever way the arrow points.
    #[default]
    Bend,
    /// The other way.
    Against,
    /// No bend.
    Never,
    /// Clockwise for an arrow that points left, the other way for right.
    PlusX,
    /// Clockwise for an arrow that points right.
    MinusX,
    /// Clockwise for an arrow that points up the screen, the other way for
    /// down.
    PlusY,
    /// Clockwise for an arrow that points down the screen.
    MinusY,
}

impl Sweep {
    /// The sweep a spec names in words.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "+x" => Self::PlusX,
            "-x" => Self::MinusX,
            "+y" => Self::PlusY,
            "-y" => Self::MinusY,
            _ => return None,
        })
    }

    /// The sweep a spec gives as a number, of which only the sign counts.
    #[must_use]
    pub fn from_number(value: f64) -> Self {
        if value > 0.0 {
            Self::Bend
        } else if value < 0.0 {
            Self::Against
        } else {
            Self::Never
        }
    }
}

impl From<brightfield_spec::layout::ArrowSweep> for Sweep {
    fn from(sweep: brightfield_spec::layout::ArrowSweep) -> Self {
        match sweep {
            brightfield_spec::layout::ArrowSweep::Bend => Self::Bend,
            brightfield_spec::layout::ArrowSweep::Against => Self::Against,
            brightfield_spec::layout::ArrowSweep::Never => Self::Never,
            brightfield_spec::layout::ArrowSweep::PlusX => Self::PlusX,
            brightfield_spec::layout::ArrowSweep::MinusX => Self::MinusX,
            brightfield_spec::layout::ArrowSweep::PlusY => Self::PlusY,
            brightfield_spec::layout::ArrowSweep::MinusY => Self::MinusY,
        }
    }
}

impl Sweep {
    fn sign(self, from: Point, to: Point) -> f64 {
        let order = |a: f64, b: f64| {
            if a < b {
                -1.0
            } else if a > b {
                1.0
            } else {
                0.0
            }
        };
        match self {
            Self::Bend => 1.0,
            Self::Against => -1.0,
            Self::Never => 0.0,
            Self::PlusX => order(from.x, to.x),
            Self::MinusX => order(to.x, from.x),
            Self::PlusY => order(from.y, to.y),
            Self::MinusY => order(to.y, from.y),
        }
    }
}

/// How an arrow is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrowStyle {
    /// Degrees between the straight line and the shaft where it leaves.
    pub bend: f64,
    /// Degrees between the head's two wings.
    pub head_angle: f64,
    /// The length of a wing, for a line 1.5 pixels wide.
    pub head_length: f64,
    /// Pixels left clear at the start.
    pub inset_start: f64,
    /// Pixels left clear at the end.
    pub inset_end: f64,
    /// Which way the bend turns.
    pub sweep: Sweep,
}

impl ArrowStyle {
    /// The bend `bend: true` asks for, in degrees.
    pub const DEFAULT_BEND: f64 = 22.5;
}

impl Default for ArrowStyle {
    fn default() -> Self {
        Self {
            bend: 0.0,
            head_angle: 60.0,
            head_length: 8.0,
            inset_start: 0.0,
            inset_end: 0.0,
            sweep: Sweep::Bend,
        }
    }
}

/// An arrow's drawn parts.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrowPath {
    /// The shaft and the head, stroked as one path.
    pub path: BezPath,
    /// Where the shaft starts and ends once its insets are taken off.
    pub ends: (Point, Point),
}

/// The arrow from `from` to `to`, in pixels, for a line `stroke_width` wide.
/// `None` when the insets leave no room for one.
#[must_use]
pub fn arrow_path(
    from: Point,
    to: Point,
    style: &ArrowStyle,
    stroke_width: f64,
) -> Option<ArrowPath> {
    let (mut start, mut end) = (from, to);
    let length = (to - from).hypot();
    if !length.is_finite() || length <= style.inset_start + style.inset_end {
        return None;
    }
    let mut angle = (to - from).atan2();
    let wing = (style.head_length / 1.5 * stroke_width).min(length / 3.0);
    let bend = style.sweep.sign(from, to) * style.bend.to_radians();
    let radius = (length / bend.tan()).hypot(length) / 2.0;
    let curved = radius < STRAIGHT_RADIUS;
    let centre = curved.then(|| centre_through(from, to, radius, bend.signum()));
    if let Some(centre) = centre {
        let sign = bend.signum();
        if style.inset_start != 0.0 {
            start = circles_meet(
                (centre, radius),
                (start, style.inset_start),
                -sign * style.inset_start.signum(),
            );
        }
        if style.inset_end != 0.0 {
            let inset = circles_meet(
                (centre, radius),
                (end, style.inset_end),
                sign * style.inset_end.signum(),
            );
            angle += (inset - centre).atan2() - (end - centre).atan2();
            end = inset;
        }
    } else {
        let along = (to - from) / length;
        start += along * style.inset_start;
        end -= along * style.inset_end;
    }

    let mut path = BezPath::new();
    path.move_to(start);
    match centre {
        Some(centre) => {
            let from_angle = (start - centre).atan2();
            let mut turn = (end - centre).atan2() - from_angle;
            // The short way round, in the direction the bend turns.
            if bend > 0.0 && turn < 0.0 {
                turn += std::f64::consts::TAU;
            } else if bend < 0.0 && turn > 0.0 {
                turn -= std::f64::consts::TAU;
            }
            let arc = Arc::new(centre, Vec2::new(radius, radius), from_angle, turn, 0.0);
            arc.to_cubic_beziers(0.01, |a, b, p| path.curve_to(a, b, p));
        }
        None => path.line_to(end),
    }
    if wing != 0.0 {
        let half = style.head_angle.to_radians() / 2.0;
        let at = |angle: f64| end - Vec2::from_angle(angle) * wing;
        path.move_to(at(angle + bend + half));
        path.line_to(end);
        path.line_to(at(angle + bend - half));
    }
    Some(ArrowPath {
        path,
        ends: (start, end),
    })
}

/// The centre of the circle of radius `r` through `a` and `b`, on the side
/// `sign` picks.
fn centre_through(a: Point, b: Point, r: f64, sign: f64) -> Point {
    let d = b - a;
    let length = d.hypot();
    let k = sign * (r * r - length * length / 4.0).max(0.0).sqrt() / length;
    a.midpoint(b) + Vec2::new(-d.y * k, d.x * k)
}

/// Where two circles, each a centre and a radius, cross, on the side `sign`
/// picks.
fn circles_meet((a, ar): (Point, f64), (b, br): (Point, f64), sign: f64) -> Point {
    let d = b - a;
    let length = d.hypot();
    let x = (length * length - br * br + ar * ar) / (2.0 * length);
    let y = sign * (ar * ar - x * x).max(0.0).sqrt();
    a + Vec2::new(d.x * x + d.y * y, d.y * x - d.x * y) / length
}

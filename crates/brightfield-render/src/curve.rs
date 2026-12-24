//! The curves a line, an area or a link joins its points with: Mosaic's
//! `curve:` and `tension:`.
//!
//! These are d3-shape's curves, which Observable Plot draws with, taken point
//! by point in the same order so that the control points agree. The tests in
//! `tests/plot_reference.rs` compare each one with the path Plot made.

pub use brightfield_spec::layout::Curve;
use kurbo::{BezPath, Point};

/// The smallest distance the Catmull-Rom curves divide by.
const EPSILON: f64 = 1e-12;

/// A curve and how tight it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CurveStyle {
    /// The curve.
    pub curve: Curve,
    /// `tension:`, or `None` for the curve's own default: 0 on a cardinal
    /// spline, 0.5 on a Catmull-Rom one and 0.85 on a bundle. The other curves
    /// have none.
    pub tension: Option<f64>,
}

/// The line through `points`, or an empty path for no points.
///
/// A single point is a line of no length that is closed, which a round cap
/// draws as a dot.
#[must_use]
pub fn line_path(points: &[Point], style: CurveStyle) -> BezPath {
    let mut pen = Pen::new(style, Side::Line);
    pen.run(points.iter().copied());
    pen.path
}

/// The area between `top` and `base`, which hold a point each for the same
/// rows in the same order.
#[must_use]
pub fn area_path(top: &[Point], base: &[Point], style: CurveStyle) -> BezPath {
    let mut pen = Pen::new(style, Side::Top);
    pen.run(top.iter().copied());
    pen.side = Side::Base;
    // The base is walked backwards, so a step that changes at the later point
    // changes at the earlier one there.
    pen.step = 1.0 - pen.step;
    pen.run(base.iter().rev().copied());
    pen.path
}

/// Which line of a shape is being drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    /// A line on its own.
    Line,
    /// An area's first line, left open for its base.
    Top,
    /// An area's base, joined to the end of its first line and closed.
    Base,
}

/// One curve being drawn, holding the last few points as d3's curves do.
struct Pen {
    path: BezPath,
    side: Side,
    curve: Curve,
    /// Where in a segment a step changes, from 0 at its start to 1 at its end.
    step: f64,
    /// A cardinal spline's tangent scale.
    k: f64,
    alpha: f64,
    beta: f64,
    /// How many points have been taken, up to the number the curve tells
    /// apart.
    seen: u8,
    p0: Point,
    p1: Point,
    p2: Point,
    /// The first three points, which a closed curve takes again at its end.
    first: [Point; 3],
    /// Powers of the distances between the last points: the distance to the
    /// power alpha, and to twice alpha.
    l01: (f64, f64),
    l12: (f64, f64),
    l23: (f64, f64),
    slope: f64,
}

impl Pen {
    fn new(style: CurveStyle, side: Side) -> Self {
        let mut curve = style.curve;
        let tension = style.tension;
        let alpha = tension.unwrap_or(0.5);
        // A Catmull-Rom spline with no parameterisation is a cardinal one.
        if alpha == 0.0 {
            curve = match curve {
                Curve::CatmullRom => Curve::Cardinal,
                Curve::CatmullRomClosed => Curve::CardinalClosed,
                Curve::CatmullRomOpen => Curve::CardinalOpen,
                other => other,
            };
        }
        let cardinal = matches!(
            style.curve,
            Curve::Cardinal | Curve::CardinalClosed | Curve::CardinalOpen
        );
        Self {
            path: BezPath::new(),
            side,
            curve,
            step: match curve {
                Curve::StepBefore => 0.0,
                Curve::StepAfter => 1.0,
                _ => 0.5,
            },
            k: (1.0 - tension.filter(|_| cardinal).unwrap_or(0.0)) / 6.0,
            alpha,
            beta: tension.unwrap_or(0.85),
            seen: 0,
            p0: Point::ZERO,
            p1: Point::ZERO,
            p2: Point::ZERO,
            first: [Point::ZERO; 3],
            l01: (0.0, 0.0),
            l12: (0.0, 0.0),
            l23: (0.0, 0.0),
            slope: 0.0,
        }
    }

    /// Draw one line through `points`.
    fn run(&mut self, points: impl Iterator<Item = Point>) {
        self.seen = 0;
        self.l01 = (0.0, 0.0);
        self.l12 = (0.0, 0.0);
        self.l23 = (0.0, 0.0);
        self.slope = 0.0;
        match self.curve {
            Curve::Natural => self.natural(&points.collect::<Vec<_>>()),
            Curve::Bundle => self.bundle(&points.collect::<Vec<_>>()),
            _ => {
                let mut any = false;
                for point in points {
                    any = true;
                    self.point(point);
                }
                if any {
                    self.end();
                }
            }
        }
    }

    /// Start the line at `p`, joined to an area's first line when this is its
    /// base.
    fn begin(&mut self, p: Point) {
        if self.side == Side::Base && !self.path.elements().is_empty() {
            self.path.line_to(p);
        } else {
            self.path.move_to(p);
        }
    }

    /// Close the shape when this is an area's base, or a line of the one
    /// `lone` point.
    fn close_if_done(&mut self, lone: bool) {
        let done = self.side == Side::Base || (self.side == Side::Line && lone);
        if done && !self.path.elements().is_empty() {
            self.path.close_path();
        }
    }

    fn shift(&mut self, p: Point) {
        self.p0 = self.p1;
        self.p1 = self.p2;
        self.p2 = p;
    }

    fn point(&mut self, p: Point) {
        match self.curve {
            Curve::Auto | Curve::Linear => {
                if self.seen == 0 {
                    self.begin(p);
                } else {
                    self.path.line_to(p);
                }
                self.seen = (self.seen + 1).min(2);
            }
            Curve::LinearClosed => {
                if self.seen == 0 {
                    self.path.move_to(p);
                } else {
                    self.path.line_to(p);
                }
                self.seen = (self.seen + 1).min(2);
            }
            Curve::Step | Curve::StepBefore | Curve::StepAfter => {
                if self.seen == 0 {
                    self.begin(p);
                } else if self.step <= 0.0 {
                    self.path.line_to((self.p2.x, p.y));
                    self.path.line_to(p);
                } else {
                    let x = self.p2.x * (1.0 - self.step) + p.x * self.step;
                    self.path.line_to((x, self.p2.y));
                    self.path.line_to((x, p.y));
                }
                self.seen = (self.seen + 1).min(2);
                self.p2 = p;
            }
            Curve::BumpX | Curve::BumpY => {
                let from = self.p2;
                if self.seen == 0 {
                    self.begin(p);
                } else if self.curve == Curve::BumpX {
                    let x = (from.x + p.x) / 2.0;
                    self.path
                        .curve_to(Point::new(x, from.y), Point::new(x, p.y), p);
                } else {
                    let y = (from.y + p.y) / 2.0;
                    self.path
                        .curve_to(Point::new(from.x, y), Point::new(p.x, y), p);
                }
                self.seen = (self.seen + 1).min(2);
                self.p2 = p;
            }
            Curve::Basis | Curve::Bundle => self.basis_point(p),
            Curve::BasisOpen => {
                match self.seen {
                    0 | 1 => self.seen += 1,
                    2 => {
                        self.seen = 3;
                        let start = basis_knot(self.p1, self.p2, p);
                        self.begin(start);
                    }
                    _ => {
                        self.seen = 4;
                        self.basis_segment(p);
                    }
                }
                self.p1 = self.p2;
                self.p2 = p;
            }
            Curve::BasisClosed => {
                match self.seen {
                    0 | 1 => {
                        self.first[usize::from(self.seen)] = p;
                        self.seen += 1;
                    }
                    2 => {
                        self.seen = 3;
                        self.first[2] = p;
                        self.path.move_to(basis_knot(self.p1, self.p2, p));
                    }
                    _ => self.basis_segment(p),
                }
                self.p1 = self.p2;
                self.p2 = p;
            }
            Curve::Cardinal | Curve::CatmullRom => {
                self.measure(p);
                match self.seen {
                    0 => {
                        self.seen = 1;
                        self.begin(p);
                    }
                    1 => {
                        self.seen = 2;
                        if self.curve == Curve::Cardinal {
                            self.p1 = p;
                        }
                    }
                    _ => {
                        self.seen = 3;
                        self.spline_segment(p);
                    }
                }
                self.advance(p);
            }
            Curve::CardinalOpen | Curve::CatmullRomOpen => {
                self.measure(p);
                match self.seen {
                    0 | 1 => self.seen += 1,
                    2 => {
                        self.seen = 3;
                        self.begin(self.p2);
                    }
                    _ => {
                        self.seen = 4;
                        self.spline_segment(p);
                    }
                }
                self.advance(p);
            }
            Curve::CardinalClosed | Curve::CatmullRomClosed => {
                self.measure(p);
                match self.seen {
                    0 => {
                        self.seen = 1;
                        self.first[0] = p;
                    }
                    1 => {
                        self.seen = 2;
                        self.first[1] = p;
                        self.path.move_to(p);
                    }
                    2 => {
                        self.seen = 3;
                        self.first[2] = p;
                    }
                    _ => self.spline_segment(p),
                }
                self.advance(p);
            }
            Curve::MonotoneX | Curve::MonotoneY => self.monotone_point(p),
            // Both are drawn from the whole list of points, in `run`.
            Curve::Natural => {}
        }
    }

    /// Finish the line after its last point.
    fn end(&mut self) {
        match self.curve {
            Curve::Auto | Curve::Linear | Curve::BumpX | Curve::BumpY => {
                self.close_if_done(self.seen == 1);
            }
            Curve::LinearClosed => self.path.close_path(),
            Curve::Step | Curve::StepBefore | Curve::StepAfter => {
                if self.step > 0.0 && self.step < 1.0 && self.seen == 2 {
                    self.path.line_to(self.p2);
                }
                self.close_if_done(self.seen == 1);
            }
            Curve::Basis | Curve::Bundle => {
                if self.seen == 3 {
                    self.basis_segment(self.p2);
                }
                if self.seen >= 2 {
                    self.path.line_to(self.p2);
                }
                self.close_if_done(self.seen == 1);
            }
            Curve::BasisOpen | Curve::CardinalOpen | Curve::CatmullRomOpen => {
                self.close_if_done(self.seen == 3);
            }
            Curve::BasisClosed => {
                let [a, b, c] = self.first;
                match self.seen {
                    1 => {
                        self.path.move_to(a);
                        self.path.close_path();
                    }
                    2 => {
                        self.path.move_to(third(a, b));
                        self.path.line_to(third(b, a));
                        self.path.close_path();
                    }
                    3 => {
                        self.point(a);
                        self.point(b);
                        self.point(c);
                    }
                    _ => {}
                }
            }
            Curve::Cardinal | Curve::CatmullRom => {
                match (self.seen, self.curve) {
                    (2, _) => self.path.line_to(self.p2),
                    (3, Curve::Cardinal) => self.spline_segment(self.p1),
                    (3, _) => self.point(self.p2),
                    _ => {}
                }
                self.close_if_done(self.seen == 1);
            }
            Curve::CardinalClosed | Curve::CatmullRomClosed => {
                let [a, b, c] = self.first;
                match self.seen {
                    1 => {
                        self.path.move_to(a);
                        self.path.close_path();
                    }
                    2 => {
                        self.path.line_to(a);
                        self.path.close_path();
                    }
                    3 => {
                        self.point(a);
                        self.point(b);
                        self.point(c);
                    }
                    _ => {}
                }
            }
            Curve::MonotoneX | Curve::MonotoneY => {
                match self.seen {
                    2 => self.path.line_to(self.unturned(self.p2)),
                    3 => self.monotone_segment(self.slope, self.end_slope(self.slope)),
                    _ => {}
                }
                self.close_if_done(self.seen == 1);
            }
            Curve::Natural => {}
        }
    }

    /// One point of a basis spline. `p1` and `p2` are the last two points.
    fn basis_point(&mut self, p: Point) {
        match self.seen {
            0 => {
                self.seen = 1;
                self.begin(p);
            }
            1 => self.seen = 2,
            _ => {
                if self.seen == 2 {
                    self.seen = 3;
                    let (a, b) = (self.p1, self.p2);
                    self.path
                        .line_to(((5.0 * a.x + b.x) / 6.0, (5.0 * a.y + b.y) / 6.0));
                }
                self.basis_segment(p);
            }
        }
        self.p1 = self.p2;
        self.p2 = p;
    }

    fn basis_segment(&mut self, p: Point) {
        let (a, b) = (self.p1, self.p2);
        self.path
            .curve_to(third(b, a), third(a, b), basis_knot(a, b, p));
    }

    /// Measure the distance from the last point to `p`, for a Catmull-Rom
    /// spline.
    fn measure(&mut self, p: Point) {
        if self.seen > 0 {
            let squared = (self.p2 - p).hypot2().powf(self.alpha);
            self.l23 = (squared.sqrt(), squared);
        }
    }

    fn advance(&mut self, p: Point) {
        self.l01 = self.l12;
        self.l12 = self.l23;
        self.shift(p);
    }

    fn is_cardinal(&self) -> bool {
        matches!(
            self.curve,
            Curve::Cardinal | Curve::CardinalClosed | Curve::CardinalOpen
        )
    }

    /// The segment from `p1` to `p2`, with `p0` before it and `p` after it.
    fn spline_segment(&mut self, p: Point) {
        let (p0, p1, p2) = (self.p0, self.p1, self.p2);
        if self.is_cardinal() {
            let k = self.k;
            self.path
                .curve_to(p1 + (p2 - p0) * k, p2 + (p1 - p) * k, p2);
            return;
        }
        let ((l01, l01_2), (l12, l12_2), (l23, l23_2)) = (self.l01, self.l12, self.l23);
        let (mut c1, mut c2) = (p1, p2);
        if l01 > EPSILON {
            let a = 2.0 * l01_2 + 3.0 * l01 * l12 + l12_2;
            let n = 3.0 * l01 * (l01 + l12);
            c1 = Point::new(
                (p1.x * a - p0.x * l12_2 + p2.x * l01_2) / n,
                (p1.y * a - p0.y * l12_2 + p2.y * l01_2) / n,
            );
        }
        if l23 > EPSILON {
            let b = 2.0 * l23_2 + 3.0 * l23 * l12 + l12_2;
            let m = 3.0 * l23 * (l23 + l12);
            c2 = Point::new(
                (p2.x * b + p1.x * l23_2 - p.x * l12_2) / m,
                (p2.y * b + p1.y * l23_2 - p.y * l12_2) / m,
            );
        }
        self.path.curve_to(c1, c2, p2);
    }

    /// `p` with its axes swapped for the curve that is monotone in y, which is
    /// the one monotone in x laid on its side.
    fn turned(&self, p: Point) -> Point {
        if self.curve == Curve::MonotoneY {
            Point::new(p.y, p.x)
        } else {
            p
        }
    }

    fn unturned(&self, p: Point) -> Point {
        self.turned(p)
    }

    /// One point of a monotone spline. `p1` and `p2` are the last two points,
    /// turned.
    fn monotone_point(&mut self, p: Point) {
        let t = self.turned(p);
        if self.seen > 0 && t == self.p2 {
            return;
        }
        let mut slope = f64::NAN;
        match self.seen {
            0 => {
                self.seen = 1;
                self.begin(p);
            }
            1 => self.seen = 2,
            2 => {
                self.seen = 3;
                slope = self.middle_slope(t);
                self.monotone_segment(self.end_slope(slope), slope);
            }
            _ => {
                slope = self.middle_slope(t);
                self.monotone_segment(self.slope, slope);
            }
        }
        self.p1 = self.p2;
        self.p2 = t;
        self.slope = slope;
    }

    /// The slope at `p2`, between `p1` before it and `next` after it, kept
    /// small enough that the curve does not overshoot.
    fn middle_slope(&self, next: Point) -> f64 {
        let (h0, h1) = (self.p2.x - self.p1.x, next.x - self.p2.x);
        let over = |rise: f64, run: f64, other: f64| {
            if run != 0.0 {
                rise / run
            } else {
                rise / if other < 0.0 { -0.0 } else { 0.0 }
            }
        };
        let s0 = over(self.p2.y - self.p1.y, h0, h1);
        let s1 = over(next.y - self.p2.y, h1, h0);
        let p = (s0 * h1 + s1 * h0) / (h0 + h1);
        let sign = |v: f64| if v < 0.0 { -1.0 } else { 1.0 };
        // Not `f64::min`, which drops a NaN that has to make the slope 0.
        if s0.is_nan() || s1.is_nan() || p.is_nan() {
            return 0.0;
        }
        (sign(s0) + sign(s1)) * s0.abs().min(s1.abs()).min(0.5 * p.abs())
    }

    /// The slope at the end of the segment `p1` to `p2` whose other end has
    /// the slope `t`.
    fn end_slope(&self, t: f64) -> f64 {
        let h = self.p2.x - self.p1.x;
        if h == 0.0 {
            t
        } else {
            (3.0 * (self.p2.y - self.p1.y) / h - t) / 2.0
        }
    }

    fn monotone_segment(&mut self, t0: f64, t1: f64) {
        let (a, b) = (self.p1, self.p2);
        let dx = (b.x - a.x) / 3.0;
        let c1 = self.unturned(Point::new(a.x + dx, a.y + dx * t0));
        let c2 = self.unturned(Point::new(b.x - dx, b.y - dx * t1));
        let end = self.unturned(b);
        self.path.curve_to(c1, c2, end);
    }

    fn natural(&mut self, points: &[Point]) {
        let Some(first) = points.first() else {
            return;
        };
        self.begin(*first);
        if let [_, second] = points {
            self.path.line_to(*second);
        } else if points.len() > 2 {
            let (ax, bx) = natural_controls(&points.iter().map(|p| p.x).collect::<Vec<_>>());
            let (ay, by) = natural_controls(&points.iter().map(|p| p.y).collect::<Vec<_>>());
            for i in 0..points.len() - 1 {
                self.path.curve_to(
                    Point::new(ax[i], ay[i]),
                    Point::new(bx[i], by[i]),
                    points[i + 1],
                );
            }
        }
        self.close_if_done(points.len() == 1);
    }

    /// A basis spline through points moved towards the straight line between
    /// the first and the last.
    fn bundle(&mut self, points: &[Point]) {
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return;
        };
        let n = points.len() - 1;
        for (i, p) in points.iter().enumerate() {
            let t = if n == 0 { 0.0 } else { i as f64 / n as f64 };
            let straight = *first + (*last - *first) * t;
            self.basis_point(straight + (*p - straight) * self.beta);
        }
        self.end();
    }
}

/// The point two thirds of the way from `far` to `near`.
fn third(far: Point, near: Point) -> Point {
    Point::new((2.0 * near.x + far.x) / 3.0, (2.0 * near.y + far.y) / 3.0)
}

/// The point a basis spline passes through at `b`.
fn basis_knot(a: Point, b: Point, c: Point) -> Point {
    Point::new((a.x + 4.0 * b.x + c.x) / 6.0, (a.y + 4.0 * b.y + c.y) / 6.0)
}

/// The control points of a natural spline along one axis, for three or more
/// values.
fn natural_controls(x: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let n = x.len() - 1;
    let mut a = vec![1.0; n];
    let mut b = vec![4.0; n];
    let mut r: Vec<f64> = (0..n).map(|i| 4.0 * x[i] + 2.0 * x[i + 1]).collect();
    (a[0], b[0], r[0]) = (0.0, 2.0, x[0] + 2.0 * x[1]);
    (a[n - 1], b[n - 1], r[n - 1]) = (2.0, 7.0, 8.0 * x[n - 1] + x[n]);
    for i in 1..n {
        let m = a[i] / b[i - 1];
        b[i] -= m;
        r[i] -= m * r[i - 1];
    }
    a[n - 1] = r[n - 1] / b[n - 1];
    for i in (0..n - 1).rev() {
        a[i] = (r[i] - a[i + 1]) / b[i];
    }
    b[n - 1] = (x[n] + a[n - 1]) / 2.0;
    for i in 0..n - 1 {
        b[i] = 2.0 * x[i + 1] - a[i + 1];
    }
    (a, b)
}

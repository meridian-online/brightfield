//! Which drawn elements a pointer or a rectangle picks, by their shape in the
//! plot's pixels.
//!
//! An element is one thing a mark draws: a dot, a bar, a line. It carries the row
//! of the mark's batch it stands for, which for an area or a line of one look is
//! the first row of its series. A line that changes its colour, opacity or width
//! along the way is one element for each look, carrying the first row drawn in
//! it. A caller lists a mark's elements in drawing order, and these functions ask
//! three questions of the list: what is under a point ([`at`]), what a rectangle
//! touches ([`touching`]), and which row lies nearest a pointer ([`nearest`]).

pub use brightfield_spec::analysis::Along;
use kurbo::{Affine, BezPath, Circle, Line, ParamCurveNearest, PathSeg, Point, Rect, Shape, Vec2};

/// The outline of one drawn element.
#[derive(Clone, Debug, PartialEq)]
pub enum Outline {
    /// A dot.
    Circle(Circle),
    /// A bar, a cell or a label's box. Anything reaching its box touches it.
    Box(Rect),
    /// A stroke with no inside, `width` pixels wide: a line, a rule or a tick.
    Stroke { path: BezPath, width: f64 },
    /// A filled shape: an area or a country.
    Filled(BezPath),
}

/// One drawn element and the row of the batch it stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub row: usize,
    pub outline: Outline,
}

/// The least distance from a stroke's centre that still counts as on it, so a
/// hairline can be clicked.
const STROKE_REACH: f64 = 2.0;

/// How finely a curve is cut into straight lines before it is measured.
const FLATTEN: f64 = 0.25;

impl Outline {
    /// Move the shape by `by` pixels.
    pub(crate) fn shift(&mut self, by: Vec2) {
        match self {
            Self::Circle(circle) => circle.center += by,
            Self::Box(rect) => *rect = *rect + by,
            Self::Stroke { path, .. } | Self::Filled(path) => {
                path.apply_affine(Affine::translate(by));
            }
        }
    }

    fn contains(&self, p: Point) -> bool {
        match self {
            Self::Circle(circle) => circle.contains(p),
            Self::Box(rect) => p.x >= rect.x0 && p.x <= rect.x1 && p.y >= rect.y0 && p.y <= rect.y1,
            Self::Stroke { path, width } => {
                let reach = (width / 2.0).max(STROKE_REACH);
                path.segments()
                    .any(|segment| segment.nearest(p, FLATTEN).distance_sq <= reach * reach)
            }
            Self::Filled(path) => path.winding(p) != 0,
        }
    }

    fn touches(&self, area: Rect) -> bool {
        match self {
            Self::Circle(circle) => {
                let near = Point::new(
                    circle.center.x.clamp(area.x0, area.x1),
                    circle.center.y.clamp(area.y0, area.y1),
                );
                (near - circle.center).hypot2() <= circle.radius * circle.radius
            }
            Self::Box(rect) => {
                rect.x0 <= area.x1 && rect.x1 >= area.x0 && rect.y0 <= area.y1 && rect.y1 >= area.y0
            }
            Self::Stroke { path, .. } => crosses(path, area),
            // A rectangle wholly inside a shape crosses none of its edges.
            Self::Filled(path) => {
                crosses(path, area) || path.winding(Point::new(area.x0, area.y0)) != 0
            }
        }
    }
}

/// Whether any part of `path` lies in `area`.
fn crosses(path: &BezPath, area: Rect) -> bool {
    let mut flat = BezPath::new();
    kurbo::flatten(path, FLATTEN, |piece| flat.push(piece));
    let hit = flat.segments().any(|segment| match segment {
        PathSeg::Line(line) => line_crosses(line, area),
        _ => false,
    });
    hit
}

/// Whether the part of `line` inside `area` is not empty, by cutting the line at
/// each of the rectangle's four sides in turn.
fn line_crosses(line: Line, area: Rect) -> bool {
    let (dx, dy) = (line.p1.x - line.p0.x, line.p1.y - line.p0.y);
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for (step, room) in [
        (-dx, line.p0.x - area.x0),
        (dx, area.x1 - line.p0.x),
        (-dy, line.p0.y - area.y0),
        (dy, area.y1 - line.p0.y),
    ] {
        if step == 0.0 {
            if room < 0.0 {
                return false;
            }
        } else if step < 0.0 {
            from = from.max(room / step);
        } else {
            to = to.min(room / step);
        }
    }
    from <= to
}

/// The row of the element under `p`. Where several overlap it is the one drawn
/// last, which is the one on top.
#[must_use]
pub fn at(elements: &[Element], p: Point) -> Option<usize> {
    elements
        .iter()
        .rev()
        .find(|element| element.outline.contains(p))
        .map(|element| element.row)
}

/// The rows of the elements `area` touches, in drawing order.
#[must_use]
pub fn touching(elements: &[Element], area: Rect) -> Vec<usize> {
    elements
        .iter()
        .filter(|element| element.outline.touches(area))
        .map(|element| element.row)
        .collect()
}

/// How much the other axis counts when a pick reads along one: enough to choose
/// between two points at the same place on it, and too little to beat a nearer
/// one.
const OFF_AXIS: f64 = 0.01;

fn distance_squared(point: Point, p: Point, along: Along) -> f64 {
    let (sx, sy) = match along {
        Along::X => (1.0, OFF_AXIS),
        Along::Y => (OFF_AXIS, 1.0),
        Along::Both => (1.0, 1.0),
    };
    let (dx, dy) = (sx * (point.x - p.x), sy * (point.y - p.y));
    dx * dx + dy * dy
}

/// How far `point` is from `p` as [`nearest`] measures it along `along`.
#[must_use]
pub fn distance(point: Point, p: Point, along: Along) -> f64 {
    distance_squared(point, p, along).sqrt()
}

/// The row whose point lies nearest `p` and within `max_radius` pixels of it.
/// `points` holds the rows' positions, `None` for a row without one. Of two equally near, the later row is picked.
#[must_use]
pub fn nearest(points: &[Option<Point>], p: Point, along: Along, max_radius: f64) -> Option<usize> {
    let mut best = max_radius * max_radius;
    let mut row = None;
    for (i, point) in points.iter().enumerate() {
        let Some(point) = point else { continue };
        let distance = distance_squared(*point, p, along);
        if distance <= best {
            best = distance;
            row = Some(i);
        }
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(row: usize, x: f64, y: f64, r: f64) -> Element {
        Element {
            row,
            outline: Outline::Circle(Circle::new((x, y), r)),
        }
    }

    fn polyline(points: &[(f64, f64)]) -> BezPath {
        let mut path = BezPath::new();
        path.move_to(points[0]);
        for p in &points[1..] {
            path.line_to(*p);
        }
        path
    }

    fn stroke(row: usize, points: &[(f64, f64)]) -> Element {
        Element {
            row,
            outline: Outline::Stroke {
                path: polyline(points),
                width: 1.0,
            },
        }
    }

    fn square(row: usize, lo: f64, hi: f64) -> Element {
        let mut path = polyline(&[(lo, lo), (hi, lo), (hi, hi), (lo, hi)]);
        path.close_path();
        Element {
            row,
            outline: Outline::Filled(path),
        }
    }

    #[test]
    fn a_point_picks_the_top_element_and_nothing_beside_it() {
        let dots = [dot(0, 10.0, 10.0, 5.0), dot(1, 13.0, 10.0, 5.0)];
        assert_eq!(at(&dots, Point::new(12.0, 10.0)), Some(1));
        assert_eq!(at(&dots, Point::new(6.0, 10.0)), Some(0));
        assert_eq!(at(&dots, Point::new(30.0, 10.0)), None);
    }

    #[test]
    fn a_thin_line_is_picked_from_two_pixels_away_and_no_further() {
        let line = [stroke(4, &[(0.0, 0.0), (100.0, 0.0)])];
        assert_eq!(at(&line, Point::new(50.0, 1.9)), Some(4));
        assert_eq!(at(&line, Point::new(50.0, 2.1)), None);
    }

    #[test]
    fn a_rectangle_near_a_dots_corner_must_reach_the_circle_not_its_box() {
        let dots = [dot(0, 0.0, 0.0, 10.0)];
        // (8, 8) is in the dot's bounding box and 11.3 pixels from its centre.
        assert!(touching(&dots, Rect::new(8.0, 8.0, 20.0, 20.0)).is_empty());
        assert_eq!(touching(&dots, Rect::new(7.0, 7.0, 20.0, 20.0)), [0]);
        assert_eq!(touching(&dots, Rect::new(-1.0, -1.0, 1.0, 1.0)), [0]);
    }

    #[test]
    fn a_rectangle_takes_a_line_only_where_the_line_runs() {
        // An elbow, whose bounding box covers the empty corner at (90, 10).
        let line = [stroke(2, &[(0.0, 0.0), (0.0, 100.0), (100.0, 100.0)])];
        assert!(touching(&line, Rect::new(80.0, 5.0, 95.0, 20.0)).is_empty());
        assert_eq!(touching(&line, Rect::new(40.0, 90.0, 60.0, 110.0)), [2]);
        let slope = [stroke(3, &[(0.0, 0.0), (100.0, 100.0)])];
        assert!(touching(&slope, Rect::new(60.0, 10.0, 80.0, 40.0)).is_empty());
        assert_eq!(touching(&slope, Rect::new(45.0, 40.0, 60.0, 50.0)), [3]);
    }

    #[test]
    fn a_rectangle_inside_a_shape_takes_it() {
        let shape = [square(7, 0.0, 100.0)];
        assert_eq!(touching(&shape, Rect::new(40.0, 40.0, 50.0, 50.0)), [7]);
        assert!(touching(&shape, Rect::new(140.0, 40.0, 150.0, 50.0)).is_empty());
    }

    #[test]
    fn a_box_is_taken_by_any_overlap() {
        let bar = [Element {
            row: 1,
            outline: Outline::Box(Rect::new(10.0, 0.0, 20.0, 50.0)),
        }];
        assert_eq!(touching(&bar, Rect::new(0.0, 45.0, 10.0, 60.0)), [1]);
        assert!(touching(&bar, Rect::new(0.0, 45.0, 9.0, 60.0)).is_empty());
        assert_eq!(at(&bar, Point::new(15.0, 50.0)), Some(1));
    }

    #[test]
    fn nearest_reads_along_its_axis_within_the_radius_and_ties_go_to_the_later_row() {
        let points = [
            Some(Point::new(10.0, 0.0)),
            None,
            Some(Point::new(14.0, 300.0)),
            Some(Point::new(14.0, 300.0)),
        ];
        let p = Point::new(13.0, 0.0);
        assert_eq!(nearest(&points, p, Along::Both, 40.0), Some(0));
        // 300 pixels down counts for 3 along x: 1 across and 3 down is farther
        // than 3 across.
        assert_eq!(nearest(&points, p, Along::X, 40.0), Some(0));
        assert_eq!(
            nearest(&points, Point::new(14.0, 200.0), Along::X, 40.0),
            Some(3)
        );
        assert_eq!(
            nearest(&points, Point::new(500.0, 290.0), Along::Y, 40.0),
            Some(3)
        );
        assert_eq!(
            nearest(&points, Point::new(500.0, 0.0), Along::X, 40.0),
            None
        );
    }
}

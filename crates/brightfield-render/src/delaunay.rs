//! The Delaunay triangulation of a set of points and the Voronoi cells dual to
//! it, clipped to a rectangle.
//!
//! The triangulation is the `delaunator` crate's. What is built on it here
//! (which edge a point's cell starts from, how a cell that runs to infinity is
//! closed, how a cell is clipped to the frame) follows `d3-delaunay` (ISC),
//! which Observable Plot draws its Voronoi and Delaunay marks with.
//! `tests/specialist_marks.rs` holds the paths to Plot's own.

use delaunator::{triangulate, Point, EMPTY};
use kurbo::{BezPath, Rect};

/// A triangulated set of points.
pub struct Delaunay {
    points: Vec<(f64, f64)>,
    triangles: Vec<usize>,
    halfedges: Vec<usize>,
    hull: Vec<usize>,
    /// One halfedge arriving at each point; [`EMPTY`] for a point that
    /// coincides with another and so has no cell.
    inedges: Vec<usize>,
    hull_index: Vec<usize>,
}

/// The next halfedge round the same triangle.
fn next(e: usize) -> usize {
    if e % 3 == 2 {
        e - 2
    } else {
        e + 1
    }
}

fn run(points: &[(f64, f64)]) -> delaunator::Triangulation {
    let points: Vec<Point> = points.iter().map(|&(x, y)| Point { x, y }).collect();
    triangulate(&points)
}

/// Whether no triangle has any area, which is also true of no triangles.
fn collinear(points: &[(f64, f64)], triangles: &[usize]) -> bool {
    triangles.chunks_exact(3).all(|t| {
        let (a, b, c) = (points[t[0]], points[t[1]], points[t[2]]);
        (c.0 - a.0) * (b.1 - a.1) - (b.0 - a.0) * (c.1 - a.1) <= 1e-10
    })
}

impl Delaunay {
    /// Triangulate `points`, each of which must be finite.
    #[must_use]
    pub fn new(mut points: Vec<(f64, f64)>) -> Self {
        let mut t = run(&points);
        if t.hull.len() > 2 && collinear(&points, &t.triangles) {
            // Points on one line have no triangles, and so no cells. Each is
            // moved by a hundred-millionth of the line's length, which no
            // screen shows and which gives them some.
            let by_place =
                |a: &&(f64, f64), b: &&(f64, f64)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1));
            let lo = points.iter().min_by(by_place).copied().unwrap_or_default();
            let hi = points.iter().max_by(by_place).copied().unwrap_or_default();
            let r = 1e-8 * (hi.1 - lo.1).hypot(hi.0 - lo.0);
            for (x, y) in &mut points {
                (*x, *y) = (*x + (*x + *y).sin() * r, *y + (*x - *y).cos() * r);
            }
            t = run(&points);
        }
        let (mut triangles, mut halfedges, hull) = (t.triangles, t.halfedges, t.hull);
        let mut inedges = vec![EMPTY; points.len()];
        let mut hull_index = vec![EMPTY; points.len()];
        for (e, &opposite) in halfedges.iter().enumerate() {
            let p = triangles[next(e)];
            // An edge on the hull wins, so a walk round a hull point's cell
            // starts at the open end.
            if opposite == EMPTY || inedges[p] == EMPTY {
                inedges[p] = e;
            }
        }
        for (i, &h) in hull.iter().enumerate() {
            hull_index[h] = i;
        }
        if let [first, rest @ ..] = hull.as_slice() {
            if rest.len() < 2 {
                triangles = vec![*first, EMPTY, EMPTY];
                halfedges = vec![EMPTY; 3];
                inedges[*first] = 1;
                if let [second] = rest {
                    inedges[*second] = 0;
                    triangles[1] = *second;
                    triangles[2] = *second;
                }
            }
        }
        Self {
            points,
            triangles,
            halfedges,
            hull,
            inedges,
            hull_index,
        }
    }

    /// Each edge of the triangulation once, as a pair of point indices: the
    /// inner edges, then those of the hull.
    #[must_use]
    pub fn links(&self) -> Vec<(usize, usize)> {
        let inner = self.inner_edges();
        let n = self.hull.len();
        let hull = (0..n).map(|i| (self.hull[i], self.hull[(i + 1) % n]));
        inner.chain(hull).collect()
    }

    fn inner_edges(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.halfedges
            .iter()
            .enumerate()
            .filter(|&(i, &j)| j != EMPTY && j > i)
            .map(|(i, &j)| (self.triangles[i], self.triangles[j]))
    }

    /// The edges of the triangulation as one path.
    #[must_use]
    pub fn mesh(&self) -> BezPath {
        let mut path = BezPath::new();
        for (a, b) in self.inner_edges() {
            path.move_to(self.points[a]);
            path.line_to(self.points[b]);
        }
        path.extend(self.hull_path());
        path
    }

    /// The three points of each triangle.
    pub(crate) fn triangles(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        self.triangles
            .chunks_exact(3)
            .filter(|t| !t.contains(&EMPTY))
            .map(|t| [t[0], t[1], t[2]])
    }

    /// The points round the outside, in order.
    pub(crate) fn hull(&self) -> &[usize] {
        &self.hull
    }

    /// The point nearest `(x, y)`, looked for from point `from` outward.
    pub(crate) fn find(&self, x: f64, y: f64, from: usize) -> usize {
        let mut at = from;
        loop {
            let nearer = self.step(at, x, y);
            if nearer == at || nearer == from {
                return nearer;
            }
            at = nearer;
        }
    }

    /// The convex hull of the points as a closed path.
    #[must_use]
    pub fn hull_path(&self) -> BezPath {
        closed(self.hull.iter().map(|&h| self.points[h]))
    }

    /// Of point `i` and its neighbours, the one nearest `(x, y)`.
    fn step(&self, i: usize, x: f64, y: f64) -> usize {
        let e0 = self.inedges[i];
        if e0 == EMPTY {
            return (i + 1) % self.points.len();
        }
        let distance = |p: usize| (x - self.points[p].0).powi(2) + (y - self.points[p].1).powi(2);
        let (mut nearest, mut least) = (i, distance(i));
        let mut e = e0;
        loop {
            let t = self.triangles[e];
            if t != EMPTY && distance(t) < least {
                (nearest, least) = (t, distance(t));
            }
            e = next(e);
            if self.triangles[e] != i {
                break;
            }
            e = self.halfedges[e];
            if e == EMPTY {
                let after = self.hull[(self.hull_index[i] + 1) % self.hull.len()];
                if after != t && distance(after) < least {
                    return after;
                }
                break;
            }
            if e == e0 {
                break;
            }
        }
        nearest
    }
}

fn closed(points: impl IntoIterator<Item = (f64, f64)>) -> BezPath {
    let mut path = BezPath::new();
    let mut points = points.into_iter();
    if let Some(first) = points.next() {
        path.move_to(first);
        for p in points {
            path.line_to(p);
        }
        path.close_path();
    }
    path
}

/// The sides of the frame a point lies on, or beyond: a set of the four bits.
const LEFT: u8 = 0b0001;
const RIGHT: u8 = 0b0010;
const TOP: u8 = 0b0100;
const BOTTOM: u8 = 0b1000;

/// The Voronoi cells of a [`Delaunay`]'s points, clipped to a frame.
pub struct Voronoi<'a> {
    delaunay: &'a Delaunay,
    frame: Rect,
    /// The centre of the circle through each triangle: the cells' corners.
    centres: Vec<(f64, f64)>,
    /// For each point on the hull, the directions its open cell runs off in.
    rays: Vec<[(f64, f64); 2]>,
}

impl<'a> Voronoi<'a> {
    /// The cells of `delaunay` inside `frame`.
    #[must_use]
    pub fn new(delaunay: &'a Delaunay, frame: Rect) -> Self {
        let Delaunay {
            points,
            triangles,
            hull,
            ..
        } = delaunay;
        #[allow(clippy::cast_precision_loss)]
        let count = hull.len().max(1) as f64;
        let middle = hull.iter().fold((0.0, 0.0), |(x, y), &h| {
            (x + points[h].0 / count, y + points[h].1 / count)
        });
        // One or two points have a stand-in triangle whose missing corners read
        // as no place at all, so that its centre is no place either.
        let at = |p: usize| points.get(p).copied().unwrap_or((f64::NAN, f64::NAN));
        let centres = triangles
            .chunks_exact(3)
            .map(|t| {
                let ((x1, y1), (x2, y2), (x3, y3)) = (at(t[0]), at(t[1]), at(t[2]));
                let (dx, dy, ex, ey) = (x2 - x1, y2 - y1, x3 - x1, y3 - y1);
                let ab = (dx * ey - dy * ex) * 2.0;
                if ab.abs() < 1e-9 {
                    // A triangle with no area has its centre at infinity, away
                    // from the middle of the hull.
                    let side = (middle.0 - x1) * ey - (middle.1 - y1) * ex;
                    let a = if side == 0.0 {
                        0.0
                    } else {
                        1e9 * side.signum()
                    };
                    return ((x1 + x3) / 2.0 - a * ey, (y1 + y3) / 2.0 + a * ex);
                }
                let (bl, cl) = (dx * dx + dy * dy, ex * ex + ey * ey);
                (x1 + (ey * bl - dy * cl) / ab, y1 + (dx * cl - ex * bl) / ab)
            })
            .collect();
        let mut rays = vec![[(0.0, 0.0); 2]; points.len()];
        for (i, &h1) in hull.iter().enumerate() {
            let h0 = hull[(i + hull.len() - 1) % hull.len()];
            let ((x0, y0), (x1, y1)) = (points[h0], points[h1]);
            let ray = (y0 - y1, x1 - x0);
            rays[h0][1] = ray;
            rays[h1][0] = ray;
        }
        Self {
            delaunay,
            frame,
            centres,
            rays,
        }
    }

    /// The cell of point `i`, or `None` for a point that coincides with an
    /// earlier one or whose cell lies outside the frame.
    #[must_use]
    pub fn cell(&self, i: usize) -> Option<BezPath> {
        let mut cell = self.clip(i)?;
        while cell.len() > 1 && cell.first() == cell.last() {
            cell.pop();
        }
        cell.dedup();
        (!cell.is_empty()).then(|| closed(cell))
    }

    /// The boundaries between the cells as one path, or an empty path for
    /// fewer than two distinct points.
    #[must_use]
    pub fn mesh(&self) -> BezPath {
        let d = self.delaunay;
        let mut path = BezPath::new();
        if d.hull.len() <= 1 {
            return path;
        }
        let mut segment = |a: (f64, f64), b: (f64, f64)| {
            if let Some((a, b)) = self.clip_segment(a, b) {
                path.move_to(a);
                path.line_to(b);
            }
        };
        for (i, &j) in d.halfedges.iter().enumerate() {
            if j != EMPTY && j > i {
                segment(self.centres[i / 3], self.centres[j / 3]);
            }
        }
        for (i, &h1) in d.hull.iter().enumerate() {
            let h0 = d.hull[(i + d.hull.len() - 1) % d.hull.len()];
            // Points `Delaunay::new` could not move off one line have a hull
            // and no triangles, so no cell to start from.
            let Some(&from) = self.centres.get(d.inedges[h1] / 3) else {
                continue;
            };
            if let Some(to) = self.project(from, self.rays[h0][1]) {
                segment(from, to);
            }
        }
        path
    }

    fn corners(&self) -> Vec<(f64, f64)> {
        let f = self.frame;
        vec![(f.x1, f.y0), (f.x1, f.y1), (f.x0, f.y1), (f.x0, f.y0)]
    }

    /// The corners of the cell of `i` before clipping.
    fn open_cell(&self, i: usize) -> Option<Vec<(f64, f64)>> {
        let d = self.delaunay;
        let e0 = d.inedges[i];
        if e0 == EMPTY {
            return None;
        }
        let mut out = Vec::new();
        let mut e = e0;
        loop {
            out.push(self.centres[e / 3]);
            e = next(e);
            if d.triangles[e] != i {
                break;
            }
            e = d.halfedges[e];
            if e == e0 || e == EMPTY {
                break;
            }
        }
        Some(out)
    }

    fn clip(&self, i: usize) -> Option<Vec<(f64, f64)>> {
        if self.delaunay.hull.as_slice() == [i] {
            return Some(self.corners());
        }
        let cell = self.open_cell(i)?;
        let [start, end] = self.rays[i];
        let clipped = if start == (0.0, 0.0) {
            self.clip_closed(i, &cell)
        } else {
            self.clip_open(i, cell, start, end)
        }?;
        simplify(clipped)
    }

    /// Whether `(x, y)` is nearer to point `i` than to its neighbours.
    fn contains(&self, i: usize, (x, y): (f64, f64)) -> bool {
        self.delaunay.step(i, x, y) == i
    }

    /// The frame itself for a cell that covers it, and `None` for one that
    /// misses it.
    fn whole_frame(&self, i: usize) -> Option<Vec<(f64, f64)>> {
        let middle = self.frame.center();
        self.contains(i, (middle.x, middle.y))
            .then(|| self.corners())
    }

    fn clip_closed(&self, i: usize, cell: &[(f64, f64)]) -> Option<Vec<(f64, f64)>> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        let mut before = *cell.last()?;
        let mut edge = 0;
        for &here in cell {
            if self.beyond(before) == 0 && self.beyond(here) == 0 {
                edge = 0;
                out.push(here);
            } else if let Some((a, b)) = self.clip_segment(before, here) {
                if self.beyond(before) != 0 {
                    let left = std::mem::replace(&mut edge, self.on_edge(a));
                    self.walk_corners(i, left, edge, &mut out, None);
                    out.push(a);
                }
                let left = std::mem::replace(&mut edge, self.on_edge(b));
                self.walk_corners(i, left, edge, &mut out, None);
                out.push(b);
            }
            before = here;
        }
        let Some(&first) = out.first() else {
            return self.whole_frame(i);
        };
        self.walk_corners(i, edge, self.on_edge(first), &mut out, None);
        Some(out)
    }

    fn clip_open(
        &self,
        i: usize,
        mut cell: Vec<(f64, f64)>,
        start: (f64, f64),
        end: (f64, f64),
    ) -> Option<Vec<(f64, f64)>> {
        if let Some(p) = self.project(*cell.first()?, start) {
            cell.insert(0, p);
        }
        if let Some(p) = self.project(*cell.last()?, end) {
            cell.push(p);
        }
        let Some(mut out) = self.clip_closed(i, &cell) else {
            return self.whole_frame(i);
        };
        let mut edge = self.on_edge(*out.last()?);
        let mut j = 0;
        while j < out.len() {
            let left = std::mem::replace(&mut edge, self.on_edge(out[j]));
            j = self.walk_corners(i, left, edge, &mut out, Some(j)) + 1;
        }
        Some(out)
    }

    /// Put into `out` each corner of the frame between two of its edges that
    /// belongs to the cell of `i`, going clockwise on the screen: at `at`, or at
    /// the end. Returns the place after the last one put in.
    fn walk_corners(
        &self,
        i: usize,
        mut from: u8,
        to: u8,
        out: &mut Vec<(f64, f64)>,
        at: Option<usize>,
    ) -> usize {
        let mut at = at.unwrap_or(out.len());
        if from == 0 || to == 0 {
            return at;
        }
        let f = self.frame;
        while from != to {
            let corner;
            (from, corner) = match from {
                TOP => (TOP | RIGHT, Some((f.x1, f.y0))),
                RIGHT => (BOTTOM | RIGHT, Some((f.x1, f.y1))),
                BOTTOM => (BOTTOM | LEFT, Some((f.x0, f.y1))),
                LEFT => (TOP | LEFT, Some((f.x0, f.y0))),
                c if c == TOP | LEFT => (TOP, None),
                c if c == TOP | RIGHT => (RIGHT, None),
                c if c == BOTTOM | RIGHT => (BOTTOM, None),
                _ => (LEFT, None),
            };
            if let Some(corner) = corner {
                if out.get(at) != Some(&corner) && self.contains(i, corner) {
                    out.insert(at, corner);
                    at += 1;
                }
            }
        }
        at
    }

    fn clip_segment(&self, a: (f64, f64), b: (f64, f64)) -> Option<((f64, f64), (f64, f64))> {
        let f = self.frame;
        // Taken in one order whichever way it is walked, so two cells that
        // share an edge are cut at the same place to the last bit.
        let flip = self.beyond(a) < self.beyond(b);
        let (mut p, mut q) = if flip { (b, a) } else { (a, b) };
        loop {
            let (c0, c1) = (self.beyond(p), self.beyond(q));
            if c0 == 0 && c1 == 0 {
                return Some(if flip { (q, p) } else { (p, q) });
            }
            // A corner that is no place (a centre with a missing point) has no
            // side to be cut at.
            if c0 & c1 != 0 || !(p.0 + p.1 + q.0 + q.1).is_finite() {
                return None;
            }
            let c = if c0 == 0 { c1 } else { c0 };
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            let cut = if c & BOTTOM != 0 {
                (p.0 + dx * (f.y1 - p.1) / dy, f.y1)
            } else if c & TOP != 0 {
                (p.0 + dx * (f.y0 - p.1) / dy, f.y0)
            } else if c & RIGHT != 0 {
                (f.x1, p.1 + dy * (f.x1 - p.0) / dx)
            } else {
                (f.x0, p.1 + dy * (f.x0 - p.0) / dx)
            };
            if c0 == 0 {
                q = cut;
            } else {
                p = cut;
            }
        }
    }

    /// Where a ray from `(x0, y0)` meets the frame, or `None` when it starts
    /// past the side it is heading for.
    fn project(&self, (x0, y0): (f64, f64), (vx, vy): (f64, f64)) -> Option<(f64, f64)> {
        let f = self.frame;
        let mut t = f64::INFINITY;
        let mut hit = None;
        if vy < 0.0 {
            if y0 <= f.y0 {
                return None;
            }
            t = (f.y0 - y0) / vy;
            hit = Some((x0 + t * vx, f.y0));
        } else if vy > 0.0 {
            if y0 >= f.y1 {
                return None;
            }
            t = (f.y1 - y0) / vy;
            hit = Some((x0 + t * vx, f.y1));
        }
        if vx > 0.0 {
            if x0 >= f.x1 {
                return None;
            }
            let c = (f.x1 - x0) / vx;
            if c < t {
                hit = Some((f.x1, y0 + c * vy));
            }
        } else if vx < 0.0 {
            if x0 <= f.x0 {
                return None;
            }
            let c = (f.x0 - x0) / vx;
            if c < t {
                hit = Some((f.x0, y0 + c * vy));
            }
        }
        hit
    }

    #[allow(clippy::float_cmp)]
    fn on_edge(&self, (x, y): (f64, f64)) -> u8 {
        let f = self.frame;
        let across = if x == f.x0 {
            LEFT
        } else if x == f.x1 {
            RIGHT
        } else {
            0
        };
        let down = if y == f.y0 {
            TOP
        } else if y == f.y1 {
            BOTTOM
        } else {
            0
        };
        across | down
    }

    fn beyond(&self, (x, y): (f64, f64)) -> u8 {
        let f = self.frame;
        let across = if x < f.x0 {
            LEFT
        } else if x > f.x1 {
            RIGHT
        } else {
            0
        };
        let down = if y < f.y0 {
            TOP
        } else if y > f.y1 {
            BOTTOM
        } else {
            0
        };
        across | down
    }
}

/// Drop each corner that lies on a straight run along one side of the frame.
#[allow(clippy::float_cmp)]
fn simplify(mut p: Vec<(f64, f64)>) -> Option<Vec<(f64, f64)>> {
    if p.len() > 2 {
        let mut i = 0;
        while i < p.len() {
            let (j, k) = ((i + 1) % p.len(), (i + 2) % p.len());
            let (a, b, c) = (p[i], p[j], p[k]);
            if (a.0 == b.0 && b.0 == c.0) || (a.1 == b.1 && b.1 == c.1) {
                p.remove(j);
                if j < i {
                    i -= 1;
                }
            } else {
                i += 1;
            }
        }
    }
    (!p.is_empty()).then_some(p)
}

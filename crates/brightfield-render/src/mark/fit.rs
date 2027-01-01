//! What a map is fitted to when its plot writes a `projectionDomain`: the box
//! round the domain's shapes, as the projection draws them.
//!
//! A shape's edges are great circles, cut where the projection stops or comes
//! round again, and the box takes in the part of the map's own edge a polygon
//! holds. d3-geo finds the same box from the points it would draw, each within a
//! fraction of a pixel of its curve; this one follows the curve.

use brightfield_spec::layout::{GeoShape, Position};

use super::globe::{edge_of, sphere_outline, Edge};
use super::projection::MERCATOR_CLIP_LAT;
use super::Projection;

/// Degrees of a great circle between the points its curve is followed through.
const STEP: f64 = 0.25;

/// How many times a cut is halved to find where it falls.
const HALVINGS: usize = 40;

/// How far inside the map's edge a place on it is asked about, in degrees, so
/// that one on a polygon's own border is asked about on the side it stands.
const INSIDE: f64 = 1e-6;

/// A box `(u0, u1, v0, v1)` in a projection's own units.
type Frame = (f64, f64, f64, f64);

#[derive(Default)]
struct Extent(Option<Frame>);

impl Extent {
    fn take_in(&mut self, (u, v): (f64, f64)) {
        if !(u.is_finite() && v.is_finite()) {
            return;
        }
        self.0 = Some(match self.0 {
            None => (u, u, v, v),
            Some((u0, u1, v0, v1)) => (u0.min(u), u1.max(u), v0.min(v), v1.max(v)),
        });
    }
}

/// The box round `shapes` under `projection`, in its own units. `None` where
/// they have no extent there: a single place, an empty list, or shapes out of
/// the map's sight.
#[must_use]
pub fn shapes_frame(projection: Projection, shapes: &[GeoShape]) -> Option<Frame> {
    let mut extent = Extent::default();
    let globe = edge_of(projection);
    for shape in shapes {
        let Some((centre, edge)) = &globe else {
            // A flat drawing: straight edges, and no globe for a sphere.
            let corners: Box<dyn Iterator<Item = &Position>> = match shape {
                GeoShape::Sphere => Box::new(std::iter::empty()),
                GeoShape::Points(places) | GeoShape::Line(places) => Box::new(places.iter()),
                GeoShape::Polygon(rings) => Box::new(rings.iter().flatten()),
            };
            for (lon, lat) in corners {
                if let Some(at) = projection.project(*lon, *lat) {
                    extent.take_in(at);
                }
            }
            continue;
        };
        let map = Map {
            projection,
            centre: *centre,
            edge,
        };
        match shape {
            GeoShape::Sphere => map.whole(&mut extent),
            GeoShape::Points(places) => {
                for place in places {
                    if let Some(at) = map.place(map.turned(*place)) {
                        extent.take_in(at);
                    }
                }
            }
            GeoShape::Line(places) => {
                map.follow(&map.ring(places), &mut extent);
            }
            GeoShape::Polygon(rings) => map.area(rings, &mut extent),
        }
    }
    extent
        .0
        .filter(|(u0, u1, v0, v1)| u1 - u0 > 1e-9 || v1 - v0 > 1e-9)
}

/// A projection of the globe, its places counted from the longitude it is
/// centred on.
struct Map<'a> {
    projection: Projection,
    centre: f64,
    edge: &'a Edge,
}

impl Map<'_> {
    /// `place` with its longitude counted from the centre, within half a turn.
    fn turned(&self, (lon, lat): Position) -> Position {
        let mut from_centre = lon - self.centre;
        if from_centre.abs() > 180.0 {
            from_centre -= (from_centre / 360.0).round() * 360.0;
        }
        (from_centre, lat)
    }

    /// The places of a line or a ring, turned.
    fn ring(&self, places: &[Position]) -> Vec<Position> {
        places.iter().map(|place| self.turned(*place)).collect()
    }

    /// Where a turned place is drawn, or `None` past the map's edge.
    fn place(&self, (lon, lat): Position) -> Option<(f64, f64)> {
        let shown = match self.edge {
            Edge::Angle(angle) => {
                lon.to_radians().cos() * lat.to_radians().cos() >= angle.to_radians().cos() - 1e-9
            }
            Edge::Latitudes(most) => lat.abs() <= *most,
            Edge::Frame => true,
        };
        if !shown {
            return None;
        }
        self.projection.project(lon + self.centre, lat)
    }

    /// Whether the map comes round again between two places a step apart.
    fn seam(&self, from: Position, to: Position) -> bool {
        match self.edge {
            Edge::Angle(_) => false,
            Edge::Latitudes(_) => (from.0 - to.0).abs() > 180.0,
            Edge::Frame => match (self.place(from), self.place(to)) {
                (Some((_, v)), Some((_, w))) => (v - w).abs() > std::f64::consts::PI,
                _ => false,
            },
        }
    }

    fn whole(&self, extent: &mut Extent) {
        for at in sphere_outline(self.projection) {
            extent.take_in(at);
        }
    }

    /// Take in the great circles through `places`, and whether the map cuts one.
    fn follow(&self, places: &[Position], extent: &mut Extent) -> bool {
        let mut cut = false;
        for &place in places {
            match self.place(place) {
                Some(at) => extent.take_in(at),
                None => cut = true,
            }
        }
        for pair in places.windows(2) {
            let arc = Arc::new(pair[0], pair[1]);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let steps = (arc.degrees / STEP).ceil().max(1.0) as usize;
            let mut before = (0.0, arc.at(0.0));
            for i in 1..=steps {
                #[allow(clippy::cast_precision_loss)]
                let t = i as f64 / steps as f64;
                let here = (t, arc.at(t));
                let hidden = [before.1, here.1].map(|place| self.place(place).is_none());
                if hidden[0] != hidden[1] || self.seam(before.1, here.1) {
                    cut = true;
                    self.edge_between(&arc, before.0, t, extent);
                }
                if let Some(at) = self.place(here.1) {
                    extent.take_in(at);
                }
                before = here;
            }
        }
        cut
    }

    /// Take in both sides of the cut that falls between `low` and `high` along
    /// `arc`.
    fn edge_between(&self, arc: &Arc, mut low: f64, mut high: f64, extent: &mut Extent) {
        let hides = self.place(arc.at(low)).is_none() != self.place(arc.at(high)).is_none();
        for _ in 0..HALVINGS {
            let middle = (low + high) / 2.0;
            let (from, to) = (arc.at(low), arc.at(middle));
            let falls = if hides {
                self.place(from).is_none() != self.place(to).is_none()
            } else {
                self.seam(from, to)
            };
            if falls {
                high = middle;
            } else {
                low = middle;
            }
        }
        for t in [low, high] {
            if let Some(at) = self.place(arc.at(t)) {
                extent.take_in(at);
            }
        }
    }

    /// Take in a polygon: its rings, and the map's edge where it holds it.
    fn area(&self, rings: &[Vec<Position>], extent: &mut Extent) {
        let rings: Vec<Vec<Position>> = rings
            .iter()
            .map(|ring| {
                let mut ring = self.ring(ring);
                if ring.len() > 1 && ring.first() != ring.last() {
                    ring.push(ring[0]);
                }
                ring
            })
            .filter(|ring| ring.len() > 1)
            .collect();
        if rings.is_empty() {
            return;
        }
        let mut cut = false;
        for ring in &rings {
            cut |= self.follow(ring, extent);
        }
        let inside = Inside::new(&rings);
        let edge = self.edge_places();
        // A side can step over the far side of a round map, so its edge is always
        // asked about place by place.
        if cut || matches!(self.edge, Edge::Angle(_)) {
            // A round map's edge is its outline, place for place. The projection
            // itself gives no place to one that near the far side of the globe.
            let drawn: Vec<Option<(f64, f64)>> = match self.edge {
                Edge::Angle(_) => sphere_outline(self.projection)
                    .into_iter()
                    .map(Some)
                    .collect(),
                _ => edge.iter().map(|place| self.place(*place)).collect(),
            };
            for (place, at) in edge.into_iter().zip(drawn) {
                if let Some(at) = at.filter(|_| inside.holds(place)) {
                    extent.take_in(at);
                }
            }
            return;
        }
        // The map's edge is one line, so a polygon it does not cut holds all of
        // it or none. Places a quarter of it apart are asked about, as one of
        // them can stand beside a border that runs along the edge.
        if edge
            .iter()
            .step_by((edge.len() / 8).max(1))
            .all(|place| inside.holds(*place))
        {
            self.whole(extent);
        }
    }

    /// Places every degree along the map's edge and just inside it. A round map's
    /// run as its outline does, anticlockwise from the right.
    fn edge_places(&self) -> Vec<Position> {
        let near = 180.0 - INSIDE;
        match self.edge {
            Edge::Angle(angle) => {
                let (sin, cos) = (angle - INSIDE).to_radians().sin_cos();
                (0..360)
                    .map(|degree| {
                        let (up, along) = f64::from(degree).to_radians().sin_cos();
                        (
                            (sin * along).atan2(cos).to_degrees(),
                            (sin * up).asin().to_degrees(),
                        )
                    })
                    .collect()
            }
            Edge::Latitudes(most) => {
                let most = most - INSIDE;
                let side =
                    |lon: f64| (-90..=90).map(move |lat| (lon, f64::from(lat).clamp(-most, most)));
                let end = |lat: f64| {
                    (-180..=180).map(move |lon| (f64::from(lon).clamp(-near, near), lat))
                };
                side(-near)
                    .chain(end(most))
                    .chain(side(near))
                    .chain(end(-most))
                    .collect()
            }
            Edge::Frame => {
                // The sine of the turned latitude at the sides, and the meridian
                // the two ends meet on.
                let side = (MERCATOR_CLIP_LAT - INSIDE).to_radians().sin();
                let at = |b: f64, v: f64| {
                    let across = (1.0 - b * b).sqrt();
                    let (sin, cos) = v.to_radians().sin_cos();
                    (
                        b.atan2(across * cos).to_degrees(),
                        (across * sin).asin().to_degrees(),
                    )
                };
                let up =
                    move |b: f64| (-180..=180).map(move |v| at(b, f64::from(v).clamp(-near, near)));
                let over = move |v: f64| {
                    (-90..=90)
                        .map(move |lat| at(f64::from(lat).to_radians().sin().clamp(-side, side), v))
                };
                up(-side)
                    .chain(over(near))
                    .chain(up(side))
                    .chain(over(-near))
                    .collect()
            }
        }
    }
}

type Vector = [f64; 3];

fn vector((lon, lat): Position) -> Vector {
    let ((sin_lon, cos_lon), (sin_lat, cos_lat)) =
        (lon.to_radians().sin_cos(), lat.to_radians().sin_cos());
    [cos_lat * cos_lon, cos_lat * sin_lon, sin_lat]
}

fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(a: Vector) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// The shorter great circle between two places.
struct Arc {
    from: Position,
    to: Position,
    ends: (Vector, Vector),
    degrees: f64,
}

impl Arc {
    fn new(from: Position, to: Position) -> Self {
        let (a, b) = (vector(from), vector(to));
        let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        Self {
            from,
            to,
            ends: (a, b),
            degrees: length(cross(a, b)).atan2(dot).to_degrees(),
        }
    }

    /// The place `t` of the way along.
    fn at(&self, t: f64) -> Position {
        if t <= 0.0 {
            return self.from;
        }
        if t >= 1.0 {
            return self.to;
        }
        // Along one meridian the longitude is its own, on whichever side of the
        // map's edge it was written.
        if (self.from.0 - self.to.0).abs() < 1e-9 {
            return (self.from.0, self.from.1 + (self.to.1 - self.from.1) * t);
        }
        let whole = self.degrees.to_radians();
        if whole < 1e-12 {
            return self.from;
        }
        let (a, b) = (((1.0 - t) * whole).sin(), (t * whole).sin());
        let (p, q) = self.ends;
        let [x, y, z] = [0, 1, 2].map(|i| (a * p[i] + b * q[i]) / whole.sin());
        (y.atan2(x).to_degrees(), z.atan2(x.hypot(y)).to_degrees())
    }
}

/// A polygon on the globe, for asking which places it holds.
struct Inside<'a> {
    rings: &'a [Vec<Position>],
    south_pole: bool,
}

impl<'a> Inside<'a> {
    /// `rings`, each closed and turned.
    fn new(rings: &'a [Vec<Position>]) -> Self {
        // Whether the South pole is inside: the rings wind round it eastward, with
        // it on their right, or they do not wind round it and run anticlockwise.
        let (mut wound, mut area) = (0.0, 0.0);
        for pair in rings.iter().flat_map(|ring| ring.windows(2)) {
            let (from, to) = (pair[0], pair[1]);
            let turn = (to.0 - from.0).to_radians();
            let crosses = turn.abs() > std::f64::consts::PI;
            let sign = if turn >= 0.0 { 1.0 } else { -1.0 };
            let half = |lat: f64| (lat.to_radians() / 2.0 + std::f64::consts::FRAC_PI_4).sin_cos();
            let ((sin0, cos0), (sin1, cos1)) = (half(from.1), half(to.1));
            let k = sin0 * sin1;
            area += (k * sign * turn.abs().sin()).atan2(cos0 * cos1 + k * turn.abs().cos());
            wound += if crosses {
                turn - sign * std::f64::consts::TAU
            } else {
                turn
            };
        }
        Self {
            rings,
            south_pole: wound > 1e-6 || (wound > -1e-6 && area < -1e-12),
        }
    }

    /// Whether the polygon holds `place`: the side the South pole is on, turned
    /// over at each edge between the two along the place's meridian.
    fn holds(&self, (lon, lat): Position) -> bool {
        let (sin, cos) = lon.to_radians().sin_cos();
        let meridian = [sin, -cos, 0.0];
        let mut crossed = false;
        for pair in self.rings.iter().flat_map(|ring| ring.windows(2)) {
            let (from, to) = (pair[0], pair[1]);
            let turn = to.0 - from.0;
            let round = turn.abs() > 180.0;
            if !(round ^ (from.0 >= lon) ^ (to.0 >= lon)) {
                continue;
            }
            let arc = cross(vector(from), vector(to));
            let meets = cross(meridian, arc);
            let size = length(meets);
            if size == 0.0 {
                continue;
            }
            let east = round ^ (turn >= 0.0);
            let at = (meets[2] / size).clamp(-1.0, 1.0).asin().to_degrees();
            if lat > if east { -at } else { at } {
                crossed = !crossed;
            }
        }
        self.south_pole ^ crossed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(west: f64, east: f64, south: f64, north: f64) -> GeoShape {
        GeoShape::Polygon(vec![vec![
            (west, south),
            (west, north),
            (east, north),
            (east, south),
            (west, south),
        ]])
    }

    fn close(ours: Option<Frame>, theirs: Frame) {
        let ours = ours.expect("a box");
        let off = [
            ours.0 - theirs.0,
            ours.1 - theirs.1,
            ours.2 - theirs.2,
            ours.3 - theirs.3,
        ];
        assert!(off.iter().all(|d| d.abs() < 1e-4), "{ours:?} {theirs:?}");
    }

    /// A polygon over the map's edge reaches both sides of it, one round a pole
    /// reaches the pole, and one wound the other way is the rest of the globe.
    #[test]
    fn a_polygon_takes_in_the_edge_it_holds() {
        let flat = Projection::Equirectangular;
        let box_of = |shape| shapes_frame(flat, &[shape]);
        // The top is a great circle, so it rises over the latitude of its ends.
        let bulge = |lat: f64, half: f64| {
            (lat.to_radians().tan() / half.to_radians().cos())
                .atan()
                .to_degrees()
        };
        close(
            box_of(square(-10.0, 10.0, 0.0, 20.0)),
            (-10.0, 10.0, 0.0, bulge(20.0, 10.0)),
        );
        close(
            box_of(square(170.0, -170.0, 0.0, 20.0)),
            (-180.0, 180.0, 0.0, bulge(20.0, 10.0)),
        );
        // Along the edge and not over it.
        close(
            box_of(square(160.0, 180.0, 0.0, 20.0)),
            (160.0, 180.0, 0.0, bulge(20.0, 10.0)),
        );
        let cap = |lat: f64, step: i32| {
            GeoShape::Polygon(vec![(0..=6)
                .map(|i| (f64::from(i * step) * 60.0 - 170.0, lat))
                .map(|(lon, lat)| ((lon + 540.0).rem_euclid(360.0) - 180.0, lat))
                .collect()])
        };
        let (_, _, south, north) = box_of(cap(60.0, -1)).expect("a cap");
        assert!((north - 90.0).abs() < 1e-4 && (south - 60.0).abs() < 1e-4);
        let (west, east, south, _) = box_of(cap(-60.0, 1)).expect("a cap");
        assert!((south + 90.0).abs() < 1e-4 && east - west > 359.9);
        let GeoShape::Polygon(mut rings) = square(-10.0, 10.0, 0.0, 20.0) else {
            unreachable!()
        };
        rings[0].reverse();
        close(
            box_of(GeoShape::Polygon(rings)),
            (-180.0, 180.0, -90.0, 90.0),
        );
    }

    /// Past the horizon a shape is cut at it, and one wholly past it has no box.
    #[test]
    fn a_shape_past_the_horizon_is_cut_at_it() {
        let globe = Projection::Orthographic;
        let (u0, u1, ..) = shapes_frame(globe, &[square(40.0, 140.0, -10.0, 10.0)]).expect("cut");
        assert!((u1 - 1.0).abs() < 1e-4 && u0 < 0.65, "{u0} {u1}");
        assert_eq!(
            shapes_frame(globe, &[square(150.0, 170.0, -10.0, 10.0)]),
            None
        );
        for alone in [
            GeoShape::Points(vec![(10.0, 20.0)]),
            GeoShape::Points(Vec::new()),
        ] {
            assert_eq!(shapes_frame(globe, &[alone]), None);
        }
        assert_eq!(
            shapes_frame(Projection::Identity, &[GeoShape::Sphere]),
            None
        );
    }

    /// A side through the place opposite the centre takes in the rim beside it,
    /// wherever along the side its curve is followed through.
    #[test]
    fn a_side_past_the_far_side_takes_in_the_rim_it_holds() {
        let map = Projection::AzimuthalEqualArea;
        for half in [45.0, 45.1, 45.06, 60.13] {
            let (u0, u1, ..) =
                shapes_frame(map, &[square(90.0, 180.0, -half, half)]).expect("a box");
            assert!((u1 - 2.0).abs() < 1e-4 && u0 > 0.0, "{half}: {u0} {u1}");
        }
    }

    /// A sphere is the whole of each map.
    #[test]
    fn a_sphere_is_the_whole_map() {
        for (projection, half) in [
            (Projection::Orthographic, (1.0, 1.0)),
            (Projection::Equirectangular, (180.0, 90.0)),
            (
                Projection::TransverseMercator,
                (std::f64::consts::PI, std::f64::consts::PI),
            ),
        ] {
            let (u0, u1, v0, v1) = shapes_frame(projection, &[GeoShape::Sphere]).expect("a box");
            assert!((u1 - half.0).abs() < 1e-4 && (u0 + half.0).abs() < 1e-4);
            assert!((v1 - half.1).abs() < 1e-4 && (v0 + half.1).abs() < 1e-4);
        }
    }
}

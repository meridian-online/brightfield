//! The conic projections cut at standard parallels a file writes.
//!
//! Each is d3-geo's raw projection for any two latitudes. The names without
//! parallels keep the transforms at d3's own, in [`super::projection`].

use std::f64::consts::FRAC_PI_2;

use super::projection::{mercator_y, tany, Projection, MERCATOR_CLIP_LAT};

/// The size under which d3 takes a cone for a cylinder, and its distance from a
/// pole that has no place.
const EPSILON: f64 = 1e-6;

/// Which conic projection is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConicKind {
    /// `conic-equal-area`.
    EqualArea,
    /// `conic-conformal`.
    Conformal,
    /// `conic-equidistant`.
    Equidistant,
    /// `albers`: equal area about 96 degrees west.
    Albers,
}

impl ConicKind {
    /// The projection of this kind at its own parallels.
    #[must_use]
    pub fn named(self) -> Projection {
        match self {
            Self::EqualArea => Projection::ConicEqualArea,
            Self::Conformal => Projection::ConicConformal,
            Self::Equidistant => Projection::ConicEquidistant,
            Self::Albers => Projection::Albers,
        }
    }
}

/// A conic projection at two standard parallels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Conic {
    /// Which one.
    pub kind: ConicKind,
    /// The latitudes it is cut at, in radians.
    parallels: (f64, f64),
}

/// How a cone at two parallels places a longitude and a latitude.
enum Cone {
    /// By the cone's constant and its two other numbers, which each kind reads
    /// its own way.
    Cone { n: f64, a: f64, b: f64 },
    /// The parallels stand evenly about the equator and the cone is a cylinder,
    /// held at the first of them.
    Cylinder,
}

impl Conic {
    /// `kind` at `parallels`, in degrees; `None` where the two give a place on
    /// the globe no position, as an equal-area cylinder held at a pole does.
    #[must_use]
    pub fn new(kind: ConicKind, (first, second): (f64, f64)) -> Option<Self> {
        let conic = Self {
            kind,
            parallels: (first.to_radians(), second.to_radians()),
        };
        let centre = conic.centre_lon();
        let placed = |lat: f64| {
            conic
                .project(centre + 60.0, lat)
                .is_some_and(|(u, v)| u.abs() < 1e6 && v.abs() < 1e6)
        };
        (placed(-45.0) && placed(0.0) && placed(45.0)).then_some(conic)
    }

    /// The longitude the projection is centred on, in degrees.
    #[must_use]
    pub fn centre_lon(self) -> f64 {
        if self.kind == ConicKind::Albers {
            -96.0
        } else {
            0.0
        }
    }

    /// The latitude past which a place has no position, north and south.
    pub(super) fn last_latitude(self) -> f64 {
        match (self.kind, self.cone()) {
            (ConicKind::Conformal, Cone::Cylinder) => MERCATOR_CLIP_LAT,
            _ => 90.0,
        }
    }

    fn cone(self) -> Cone {
        let (y0, y1) = self.parallels;
        match self.kind {
            ConicKind::EqualArea | ConicKind::Albers => {
                let n = (y0.sin() + y1.sin()) / 2.0;
                if n.abs() < EPSILON {
                    return Cone::Cylinder;
                }
                let c = 1.0 + y0.sin() * (2.0 * n - y0.sin());
                Cone::Cone {
                    n,
                    a: c,
                    b: c.sqrt() / n,
                }
            }
            ConicKind::Equidistant => {
                #[allow(clippy::float_cmp)]
                let n = if y0 == y1 {
                    y0.sin()
                } else {
                    (y0.cos() - y1.cos()) / (y1 - y0)
                };
                if n.abs() < EPSILON {
                    return Cone::Cylinder;
                }
                let g = y0.cos() / n + y0;
                Cone::Cone { n, a: g, b: g }
            }
            ConicKind::Conformal => {
                #[allow(clippy::float_cmp)]
                let n = if y0 == y1 {
                    y0.sin()
                } else {
                    (y0.cos() / y1.cos()).ln() / (tany(y1) / tany(y0)).ln()
                };
                // d3 takes a cylinder at exactly none; a cone this flat places
                // the globe past any number a chart can be drawn from.
                if n.abs() < EPSILON {
                    return Cone::Cylinder;
                }
                let f = y0.cos() * tany(y0).powf(n) / n;
                Cone::Cone { n, a: f, b: f }
            }
        }
    }

    /// The planar place of a longitude and a latitude in degrees, north up.
    #[must_use]
    pub fn project(self, lon: f64, lat: f64) -> Option<(f64, f64)> {
        let mut from_centre = lon - self.centre_lon();
        if from_centre.abs() > 180.0 {
            from_centre -= (from_centre / 360.0).round() * 360.0;
        }
        let (lam, phi) = (from_centre.to_radians(), lat.to_radians());
        let on_cone = |n: f64, r: f64, r0: f64| (r * (n * lam).sin(), r0 - r * (n * lam).cos());
        let (u, v) = match (self.kind, self.cone()) {
            (ConicKind::EqualArea | ConicKind::Albers, Cone::Cone { n, a, b }) => {
                let r = (a - 2.0 * n * phi.sin()).max(0.0).sqrt() / n;
                on_cone(n, r, b)
            }
            (ConicKind::EqualArea | ConicKind::Albers, Cone::Cylinder) => {
                let c = self.parallels.0.cos();
                (lam * c, phi.sin() / c)
            }
            (ConicKind::Equidistant, Cone::Cone { n, a, b }) => on_cone(n, a - phi, b),
            (ConicKind::Equidistant, Cone::Cylinder) => (lam, phi),
            (ConicKind::Conformal, Cone::Cone { n, a, b }) => {
                let phi = if a > 0.0 {
                    phi.max(-FRAC_PI_2 + EPSILON)
                } else {
                    phi.min(FRAC_PI_2 - EPSILON)
                };
                on_cone(n, a / tany(phi).powf(n), b)
            }
            (ConicKind::Conformal, Cone::Cylinder) => {
                if lat.abs() >= MERCATOR_CLIP_LAT {
                    return None;
                }
                (lam, mercator_y(phi))
            }
        };
        (u.is_finite() && v.is_finite()).then_some((u, v))
    }
}

impl Projection {
    /// This projection cut at `parallels`, in degrees. `None` for one that is
    /// not conic, and where the two latitudes give the map no size.
    #[must_use]
    pub fn at_parallels(self, parallels: (f64, f64)) -> Option<Self> {
        let kind = match self {
            Self::ConicEqualArea => ConicKind::EqualArea,
            Self::ConicConformal => ConicKind::Conformal,
            Self::ConicEquidistant => ConicKind::Equidistant,
            Self::Albers => ConicKind::Albers,
            Self::Conic(conic) => conic.kind,
            _ => return None,
        };
        Conic::new(kind, parallels).map(Self::Conic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written at d3's own parallels a conic places the globe as its name does.
    #[test]
    fn a_conic_at_its_own_parallels_is_the_named_one() {
        for (named, parallels) in [
            (Projection::ConicEqualArea, (0.0, 60.0)),
            (Projection::ConicConformal, (30.0, 30.0)),
            (Projection::ConicEquidistant, (0.0, 60.0)),
        ] {
            let cut = named.at_parallels(parallels).expect("a conic");
            assert!(matches!(cut, Projection::Conic(conic) if conic.kind.named() == named));
            for (lon, lat) in [(0.0, 0.0), (-120.0, 50.0), (150.0, -35.0), (20.0, 89.0)] {
                let (a, b) = (named.project(lon, lat), cut.project(lon, lat));
                let ((u, v), (p, q)) = (a.expect("a place"), b.expect("a place"));
                assert!(
                    (u - p).abs() < 1e-9 && (v - q).abs() < 1e-9,
                    "{named:?} {lon} {lat}"
                );
            }
        }
        // Albers is measured from another latitude, which only moves it.
        let cut = Projection::Albers
            .at_parallels((29.5, 45.5))
            .expect("a conic");
        let apart = |projection: Projection| {
            let (u, v) = projection.project(-80.0, 40.0).expect("a place");
            let (p, q) = projection.project(-120.0, 25.0).expect("a place");
            (u - p, v - q)
        };
        let (named, cut) = (apart(Projection::Albers), apart(cut));
        assert!((named.0 - cut.0).abs() < 1e-9 && (named.1 - cut.1).abs() < 1e-9);
    }

    #[test]
    fn parallels_even_about_the_equator_make_a_cylinder() {
        for (named, like) in [
            (Projection::ConicConformal, Projection::Mercator),
            (Projection::ConicEquidistant, Projection::Equirectangular),
        ] {
            let cut = named.at_parallels((-35.0, 35.0)).expect("a cylinder");
            let (u, v) = cut.project(20.0, 65.0).expect("a place");
            let (p, q) = like.project(20.0, 65.0).expect("a place");
            assert!((v / u - q / p).abs() < 1e-9, "{named:?}");
        }
        let cut = Projection::ConicEqualArea.at_parallels((-35.0, 35.0));
        let (u, v) = cut
            .expect("a cylinder")
            .project(90.0, 90.0)
            .expect("a place");
        let c = 35f64.to_radians().cos();
        assert!((u - FRAC_PI_2 * c).abs() < 1e-9 && (v - 1.0 / c).abs() < 1e-9);
        // Held at the poles the cylinder has no width.
        assert_eq!(Projection::ConicEqualArea.at_parallels((-90.0, 90.0)), None);
        assert_eq!(Projection::Mercator.at_parallels((20.0, 50.0)), None);
    }
}

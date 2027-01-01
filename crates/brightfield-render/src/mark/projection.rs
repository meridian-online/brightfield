//! Map projections shared by geographic and projected point marks.

use super::Conic;

/// Client-side map projection forward math — the pure-math half of the geo
/// semantic split. WHICH projection is a spec decision
/// ([`brightfield_spec::layout::ResolvedProjection`], converted via `From`); the
/// forward transform lives here.
///
/// The projections here output "math-convention" coordinates (`v` increasing
/// NORTHWARD). The renderer feeds them through the plot's inverted Y
/// [`crate::scale::Scale::Linear`] (`ChartLayout::y_range` is `(bottom, top)`), which supplies
/// the screen flip so north renders up — so, unlike a scale-free d3 projection,
/// there is NO `-lat` negation here (it would double-flip).
///
/// # Where the formulas come from
///
/// Each arm is d3-geo's raw projection (`d3-geo/src/projection/*.js`, ISC),
/// transcribed with d3's own default parameters, because Mosaic's
/// `projectionType` vocabulary IS Observable Plot's, and Plot's projections are
/// d3-geo's. `Projection::project` takes DEGREES where a d3 raw takes radians;
/// that conversion is the systematic divergence, and it is per-arm rather than
/// global because [`Self::Identity`] and [`Self::ReflectY`] are planar
/// passthroughs that d3 does not convert either.
///
/// The expected values in this crate's tests were produced by an oracle written
/// independently of this code and cross-checked two ways — see
/// `tests/projection_reference.rs` for the provenance of every literal.
///
/// # Scale and translation are NOT applied
///
/// d3 composes a raw projection with `scale`/`translate`/`rotate`/`center`.
/// Brightfield applies neither the scale nor the translation: the renderer
/// aspect-fits the projected bounding box into the plot rect
/// (`aspect_fit_domains`), so a uniform scale and any translation are absorbed
/// by the fit and cannot change the picture. A ROTATION is not absorbed, which
/// is why `projectionRotate` remains unread and each projection here draws at
/// d3's default rotation — [`Self::Albers`] excepted, because d3 bakes its
/// `rotate([96, 0])` into the projection itself.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Projection {
    /// `u = lon`, `v = lat` — the identity plate carrée, aspect-fit by the
    /// renderer. The default when `projectionType` is absent / unrecognised.
    #[default]
    Equirectangular,
    /// d3's `geoIdentity` — a planar passthrough, `u = lon`, `v = lat`. Draws
    /// the same picture as [`Self::Equirectangular`] under the fit; a separate
    /// variant because it is a separate name in the spec language.
    Identity,
    /// [`Self::Identity`] with the latitude axis flipped (`v = -lat`).
    ReflectY,
    /// Spherical Mercator. Conformal — local shape survives at each latitude,
    /// which is what an unprojected lon/lat scatter gets wrong away from the
    /// equator. Undefined at the poles: beyond [`MERCATOR_CLIP_LAT`] a
    /// coordinate has no position and `project` returns `None`.
    Mercator,
    /// Transverse spherical Mercator at d3's default `rotate([0, 0, 90])` —
    /// conformal about the prime meridian rather than about the equator.
    TransverseMercator,
    /// Orthographic — the globe seen from infinitely far away. The far
    /// hemisphere has no position.
    Orthographic,
    /// Stereographic — conformal azimuthal. The antipode has no position.
    Stereographic,
    /// Gnomonic — great circles draw straight. Only the near hemisphere has a
    /// position, and it diverges towards the rim.
    Gnomonic,
    /// Lambert azimuthal equal-area.
    AzimuthalEqualArea,
    /// Azimuthal equidistant.
    AzimuthalEquidistant,
    /// Equal Earth (Šavrič, Patterson & Jenny, 2018) — equal-area and
    /// pseudocylindrical, defined at every latitude, so a world point map keeps
    /// its clustering honest without dropping polar rows.
    EqualEarth,
    /// Albers conic equal-area at d3's default standard parallels (0°, 60°).
    ConicEqualArea,
    /// Lambert conic conformal at d3's default standard parallels (30°, 30°).
    ConicConformal,
    /// Conic equidistant at d3's default standard parallels (0°, 60°).
    ConicEquidistant,
    /// US-tuned Albers equal-area conic (fixed standard parallels 29.5°N/45.5°N,
    /// reference (−96°, 23°) — d3-geo's `geoAlbers` US defaults). Contiguous-US
    /// correct; AK/HI render in true geographic position (the albers-usa
    /// composite is deferred, a stated gap).
    Albers,
    /// One of the four conics at two standard parallels a file writes
    /// ([`Projection::at_parallels`]).
    Conic(Conic),
}

impl From<brightfield_spec::layout::ResolvedProjection> for Projection {
    fn from(p: brightfield_spec::layout::ResolvedProjection) -> Self {
        use brightfield_spec::layout::ResolvedProjection as R;
        match p {
            R::Equirectangular => Self::Equirectangular,
            R::Identity => Self::Identity,
            R::ReflectY => Self::ReflectY,
            R::Mercator => Self::Mercator,
            R::TransverseMercator => Self::TransverseMercator,
            R::Orthographic => Self::Orthographic,
            R::Stereographic => Self::Stereographic,
            R::Gnomonic => Self::Gnomonic,
            R::AzimuthalEqualArea => Self::AzimuthalEqualArea,
            R::AzimuthalEquidistant => Self::AzimuthalEquidistant,
            R::EqualEarth => Self::EqualEarth,
            R::ConicEqualArea => Self::ConicEqualArea,
            R::ConicConformal => Self::ConicConformal,
            R::ConicEquidistant => Self::ConicEquidistant,
            R::Albers => Self::Albers,
        }
    }
}

/// Degrees to radians.
const D2R: f64 = std::f64::consts::PI / 180.0;

/// d3-geo's Mercator clip latitude, `atan(sinh(π))` in degrees, pinned by the
/// test `the_mercator_clip_latitude_is_atan_sinh_pi`. Beyond it
/// [`Projection::Mercator`] diverges, and d3 clips the geometry away rather than
/// drawing it at an arbitrary distance; [`Projection::project`] returns `None`
/// there for the same reason.
pub const MERCATOR_CLIP_LAT: f64 = 85.051_128_779_806_6;

/// The margin by which a coordinate must be on the near side of the horizon for
/// an azimuthal projection to give it a position. Guards the divide-by-zero at
/// the rim (gnomonic) and at the antipode (stereographic, azimuthal).
const HORIZON_EPS: f64 = 1e-6;

impl Projection {
    /// Project `(lon, lat)` in DEGREES to planar `(u, v)`, with `v` increasing
    /// north. Pure — no allocation.
    ///
    /// `None` means this projection has no position for that coordinate: the far
    /// hemisphere under [`Self::Orthographic`] / [`Self::Gnomonic`], the antipode
    /// under [`Self::Stereographic`] / the azimuthals, or a latitude past
    /// [`MERCATOR_CLIP_LAT`] under either Mercator. The caller SKIPS such a
    /// coordinate — the alternative is drawing it at a mirrored or effectively
    /// infinite position, which is a lie rather than an approximation. The
    /// projections that are total (equirectangular, identity, reflect-y, equal
    /// earth, the conics, albers) return a position for each coordinate they are
    /// given, and the test `an_unrepresentable_coordinate_has_no_position` holds
    /// both halves.
    ///
    /// **A spec that predates this can still lose a point**, because a spec that
    /// names `orthographic` was drawing the plate carrée before the catalogue
    /// widened and draws an orthographic now — the vendored
    /// `earthquakes-globe.yaml` is exactly that spec. What is true is narrower:
    /// a spec whose `projectionType` this build ALREADY recognised —
    /// `equirectangular`, `albers`, `albers-usa` — changes nothing it draws,
    /// because those names are total, which the last block of
    /// `an_unrepresentable_coordinate_has_no_position` enumerates.
    #[must_use]
    pub fn project(self, lon: f64, lat: f64) -> Option<(f64, f64)> {
        match self {
            Self::Equirectangular | Self::Identity => Some((lon, lat)),
            Self::ReflectY => Some((lon, -lat)),
            Self::Mercator => {
                (lat.abs() < MERCATOR_CLIP_LAT).then(|| (lon * D2R, mercator_y(lat * D2R)))
            }
            Self::TransverseMercator => {
                // d3's geoTransverseMercator is the raw `[log(tan((π/2+φ)/2)), -λ]`
                // under a default `rotate([0, 0, 90])`. Composing the two gives
                // Snyder's closed form for the spherical transverse Mercator,
                // which is what this computes: it is the same map with no
                // rotation machinery, and `tests/projection_reference.rs` pins
                // the two against each other.
                let (lam, phi) = (lon * D2R, lat * D2R);
                // `b` is the sine of the ROTATED latitude, which is the one
                // Mercator's clip applies to — d3 clips the rotated sphere, not
                // the input coordinate, so a point on the equator at ±90°
                // longitude is what falls off here rather than a polar one.
                let b = phi.cos() * lam.sin();
                (b.abs() < (MERCATOR_CLIP_LAT * D2R).sin()).then(|| {
                    (
                        0.5 * ((1.0 + b) / (1.0 - b)).ln(),
                        phi.tan().atan2(lam.cos()),
                    )
                })
            }
            Self::Orthographic => {
                let (lam, phi) = (lon * D2R, lat * D2R);
                near_side(lam, phi).then(|| (phi.cos() * lam.sin(), phi.sin()))
            }
            Self::Gnomonic => {
                let (lam, phi) = (lon * D2R, lat * D2R);
                let (cy, k) = (phi.cos(), lam.cos() * phi.cos());
                (k > HORIZON_EPS).then(|| (cy * lam.sin() / k, phi.sin() / k))
            }
            Self::Stereographic => {
                let (lam, phi) = (lon * D2R, lat * D2R);
                let cy = phi.cos();
                let k = 1.0 + lam.cos() * cy;
                (k > HORIZON_EPS).then(|| (cy * lam.sin() / k, phi.sin() / k))
            }
            Self::AzimuthalEqualArea => azimuthal(lon, lat, |cxcy| (2.0 / (1.0 + cxcy)).sqrt()),
            Self::AzimuthalEquidistant => azimuthal(lon, lat, |cxcy| {
                let c = cxcy.clamp(-1.0, 1.0).acos();
                if c == 0.0 {
                    1.0
                } else {
                    c / c.sin()
                }
            }),
            Self::EqualEarth => Some(equal_earth_forward(lon * D2R, lat * D2R)),
            Self::ConicEqualArea => Some(conic_equal_area_forward(lon * D2R, lat * D2R)),
            Self::ConicConformal => Some(conic_conformal_forward(lon * D2R, lat * D2R)),
            Self::ConicEquidistant => Some(conic_equidistant_forward(lon * D2R, lat * D2R)),
            Self::Albers => Some(albers_forward(lon, lat)),
            Self::Conic(conic) => conic.project(lon, lat),
        }
    }
}

impl Projection {
    /// The longitude an x-axis planar `u` came from, WITHOUT knowing `v`.
    ///
    /// `None` for a projection whose `u` depends on the latitude as well (the
    /// conics, the azimuthals, Equal Earth). Which names answer is enumerated by
    /// `separability_is_the_claim_the_inverses_keep`; see
    /// [`Self::axes_invert_separately`] for what it costs a brush.
    #[must_use]
    pub fn invert_lon(self, u: f64) -> Option<f64> {
        match self {
            Self::Equirectangular | Self::Identity | Self::ReflectY => Some(u),
            // The forward is `lon * D2R`.
            Self::Mercator => Some(u / D2R),
            _ => None,
        }
    }

    /// The latitude a y-axis planar `v` came from, WITHOUT knowing `u`.
    ///
    /// `None` for a projection whose `v` depends on the longitude as well.
    #[must_use]
    pub fn invert_lat(self, v: f64) -> Option<f64> {
        match self {
            Self::Equirectangular | Self::Identity => Some(v),
            Self::ReflectY => Some(-v),
            // The forward is `log(tan((π/2 + φ)/2))`, whose inverse is the
            // Gudermannian `2·atan(e^v) - π/2`.
            Self::Mercator => Some((2.0 * v.exp().atan() - std::f64::consts::FRAC_PI_2) / D2R),
            _ => None,
        }
    }

    /// Whether both per-axis inverses exist — the render-side half of
    /// [`brightfield_spec::layout::ResolvedProjection::axes_invert_separately`],
    /// which is the claim the parser and `build_brushable_bindings` act on.
    ///
    /// The two are pinned against each other over the whole catalogue by
    /// `separability_is_the_claim_the_inverses_keep`, so neither can move
    /// alone: a projection declared separable whose inverses are missing is a
    /// brush that silently stops filtering, and one declared curved whose
    /// inverses exist is a brush needlessly refused.
    #[must_use]
    pub fn axes_invert_separately(self) -> bool {
        self.invert_lon(0.0).is_some() && self.invert_lat(0.0).is_some()
    }
}

/// d3's `mercatorRaw` y half: `log(tan((π/2 + φ) / 2))`, φ in radians.
pub(super) fn mercator_y(phi: f64) -> f64 {
    ((std::f64::consts::FRAC_PI_2 + phi) / 2.0).tan().ln()
}

/// Whether `(λ, φ)` in radians is on the visible hemisphere of an azimuthal
/// projection centred at (0, 0) — d3 clips the far side away rather than drawing
/// it mirrored.
fn near_side(lam: f64, phi: f64) -> bool {
    lam.cos() * phi.cos() > HORIZON_EPS
}

/// d3's `azimuthalRaw(scale)` — the shared body of the two azimuthal arms.
/// Returns `None` at the antipode, where the scale factor diverges.
fn azimuthal(lon: f64, lat: f64, scale: impl Fn(f64) -> f64) -> Option<(f64, f64)> {
    let (lam, phi) = (lon * D2R, lat * D2R);
    let (cx, cy) = (lam.cos(), phi.cos());
    if 1.0 + cx * cy <= HORIZON_EPS {
        return None;
    }
    let k = scale(cx * cy);
    k.is_finite().then(|| (k * cy * lam.sin(), k * phi.sin()))
}

/// d3's `equalEarthRaw` — the Šavrič, Patterson & Jenny (2018) polynomial, λ/φ
/// in radians.
///
/// `A3` is `0.000893`, the coefficient the paper publishes and d3-geo carries.
/// Noted because the `d3_geo_rs` port (3.2.4) writes `0.008_93` here, which
/// moves a projected coordinate in the third decimal place; that discrepancy is
/// what `tests/projection_reference.rs` records, and it is why these formulas
/// are transcribed from d3-geo rather than taken from the port.
fn equal_earth_forward(lam: f64, phi: f64) -> (f64, f64) {
    const A1: f64 = 1.340_264;
    const A2: f64 = -0.081_106;
    const A3: f64 = 0.000_893;
    const A4: f64 = 0.003_796;
    let m = 3.0_f64.sqrt() / 2.0;
    let l = (m * phi.sin()).asin();
    let l2 = l * l;
    let l6 = l2 * l2 * l2;
    (
        lam * l.cos() / (m * (A1 + 3.0 * A2 * l2 + l6 * (7.0 * A3 + 9.0 * A4 * l2))),
        l * (A1 + A2 * l2 + l6 * (A3 + A4 * l2)),
    )
}

/// d3's `conicEqualAreaRaw(y0, y1)` at `conicProjection`'s default standard
/// parallels (0°, 60°), λ/φ in radians.
///
/// The constants d3 closes over are derived here on each call rather than
/// written down, for the reason [`albers_forward`] derives its own: a
/// transcribed constant is a claim no check reddens on, and the trigonometry
/// costs less than the mistake.
fn conic_equal_area_forward(lam: f64, phi: f64) -> (f64, f64) {
    let (y0, y1) = (0.0_f64, std::f64::consts::FRAC_PI_3);
    let sy0 = y0.sin();
    let n = (sy0 + y1.sin()) / 2.0;
    if n.abs() < 1e-12 {
        // d3 degrades to cylindrical equal area when the parallels are
        // symmetric about the equator. Unreachable at these fixed parallels,
        // and kept so the math is total rather than dividing by zero.
        let c = y0.cos();
        return (lam * c, phi.sin() / c);
    }
    let c = 1.0 + sy0 * (2.0 * n - sy0);
    let r0 = c.sqrt() / n;
    let r = (c - 2.0 * n * phi.sin()).max(0.0).sqrt() / n;
    let nx = n * lam;
    (r * nx.sin(), r0 - r * nx.cos())
}

/// d3's `conicEquidistantRaw(y0, y1)` at `conicProjection`'s default standard
/// parallels (0°, 60°), λ/φ in radians.
fn conic_equidistant_forward(lam: f64, phi: f64) -> (f64, f64) {
    let (y0, y1) = (0.0_f64, std::f64::consts::FRAC_PI_3);
    let cy0 = y0.cos();
    let n = (cy0 - y1.cos()) / (y1 - y0);
    if n.abs() < 1e-12 {
        return (lam, phi); // d3 degrades to equirectangular.
    }
    let g = cy0 / n + y0;
    let gy = g - phi;
    let nx = n * lam;
    (gy * nx.sin(), g - gy * nx.cos())
}

/// d3's `conicConformalRaw(y0, y1)` at `geoConicConformal`'s default standard
/// parallels (30°, 30°), λ/φ in radians.
fn conic_conformal_forward(lam: f64, phi: f64) -> (f64, f64) {
    let y0 = 30.0 * D2R;
    // The parallels are equal, so d3 takes `n = sin(y0)` rather than the log
    // ratio its unequal-parallel branch computes.
    let n = y0.sin();
    let f = y0.cos() * tany(y0).powf(n) / n;
    // d3 clamps the latitude off one pole rather than dividing by zero, picking
    // which by the sign of `f`. `f` is positive at these parallels, so it is the
    // south pole; the branch is written out because the sign is a property of
    // the parallels and not of this projection.
    let phi = if f > 0.0 {
        phi.max(-std::f64::consts::FRAC_PI_2 + 1e-6)
    } else {
        phi.min(std::f64::consts::FRAC_PI_2 - 1e-6)
    };
    let r = f / tany(phi).powf(n);
    let nx = n * lam;
    (r * nx.sin(), f - r * nx.cos())
}

/// d3's `tany`: `tan((π/2 + y) / 2)`.
pub(super) fn tany(y: f64) -> f64 {
    ((std::f64::consts::FRAC_PI_2 + y) / 2.0).tan()
}

/// US Albers equal-area conic forward. Standard parallels φ1=29.5°, φ2=45.5°,
/// reference longitude λ0=−96°, reference latitude φ0=23°. Returns `(x, y)` with
/// `y` increasing north (see [`Projection`]). Unit sphere — the renderer's
/// aspect-fit rescales, so the absolute radius is immaterial, and so is the
/// choice of φ0, which shifts `y` by a constant and does no more than that.
fn albers_forward(lon: f64, lat: f64) -> (f64, f64) {
    let d2r = std::f64::consts::PI / 180.0;
    let (phi1, phi2) = (29.5 * d2r, 45.5 * d2r);
    let (lon0, lat0) = (-96.0 * d2r, 23.0 * d2r);
    let lam = lon * d2r;
    let phi = lat * d2r;
    let n = (phi1.sin() + phi2.sin()) / 2.0;
    // Degenerate n≈0 (parallels symmetric about the equator) — not our fixed US
    // parallels, but keep the math total rather than dividing by zero.
    if n.abs() < 1e-12 {
        return (lam - lon0, phi - lat0);
    }
    let c = phi1.cos().powi(2) + 2.0 * n * phi1.sin();
    let rho = (c - 2.0 * n * phi.sin()).max(0.0).sqrt() / n;
    let rho0 = (c - 2.0 * n * lat0.sin()).max(0.0).sqrt() / n;
    let theta = n * (lam - lon0);
    (rho * theta.sin(), rho0 - rho * theta.cos())
}

#[cfg(test)]
mod tests {
    use super::Projection;

    #[test]
    fn projection_equirect_identity_and_albers_reference() {
        // Equirectangular is the identity (u=lon, v=lat).
        assert_eq!(
            Projection::Equirectangular.project(12.0, -34.0),
            Some((12.0, -34.0))
        );

        // Albers reference point (−96°, 23°) projects to ≈ (0, 0): λ=λ0 → θ=0 → x=0;
        // φ=φ0 → ρ=ρ0 → y=0. (Structurally insensitive to the parallels on its
        // own — the non-reference point below pins the conic constants.)
        let (rx, ry) = Projection::Albers
            .project(-96.0, 23.0)
            .expect("albers is total");
        assert!(
            rx.abs() < 1e-9 && ry.abs() < 1e-9,
            "reference point ≈ origin: ({rx}, {ry})"
        );

        // A NON-reference point pins the standard-parallel / conic math. The
        // expected value is computed INDEPENDENTLY by hand from the d3-geo
        // conicEqualArea forward (parallels 29.5°/45.5°, reference −96°/23°),
        // NOT by running `albers_forward`, so a regression in the constants (e.g.
        // to 20°/60°) fails here. For (lon −80°, lat 40°):
        //   n=0.6028370, C=1.3512237, ρ0=1.5562005, ρ=1.2591903, θ=0.1683544
        //   x=ρ·sinθ=0.211010, y=ρ0−ρ·cosθ=0.314810.
        let (ax, ay) = Projection::Albers
            .project(-80.0, 40.0)
            .expect("albers is total");
        assert!(
            (ax - 0.211010).abs() < 1e-4 && (ay - 0.314810).abs() < 1e-4,
            "albers(−80,40) must match the independent conic value (0.211010, 0.314810); got ({ax}, {ay})"
        );

        // North is up in math coords: a more-northern point has a LARGER v.
        let (_, y_south) = Projection::Albers
            .project(-96.0, 30.0)
            .expect("albers is total");
        let (_, y_north) = Projection::Albers
            .project(-96.0, 45.0)
            .expect("albers is total");
        assert!(
            y_north > y_south,
            "albers v increases north: {y_north} !> {y_south}"
        );

        // ResolvedProjection → Projection conversion is faithful.
        use brightfield_spec::layout::ResolvedProjection as R;
        assert_eq!(
            Projection::from(R::Equirectangular),
            Projection::Equirectangular
        );
        assert_eq!(Projection::from(R::Albers), Projection::Albers);
    }
}

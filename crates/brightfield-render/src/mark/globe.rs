//! `sphere` and `graticule`: the outline of a projected plot's globe, and its
//! lines of longitude and latitude every 10 degrees.

use arrow::record_batch::RecordBatch;
use kurbo::{Affine, BezPath};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::scale::{Scale, ScaleSet};

use super::conic::ConicKind;
use super::geo::{aspect_fit_domains, clip_polyline};
use super::projection::MERCATOR_CLIP_LAT;
use super::specialist::{frame, Defaults, Ink};
use super::{GlobeMark, HighlightState, MarkRenderer, Projection};

/// Degrees between the points a line is drawn through.
const SAMPLE_DEGREES: f64 = 1.0;

/// How a projection shows the globe, as Observable Plot sets it up.
struct Globe {
    /// The longitude it is centred on.
    centre_lon: f64,
    /// The box a plot shows, `(u0, u1, v0, v1)` in the projection's own units.
    frame: (f64, f64, f64, f64),
    /// What of the globe it draws.
    edge: Edge,
}

/// Where a projection stops.
pub(super) enum Edge {
    /// This many degrees from its centre: a round outline.
    Angle(f64),
    /// The meridian opposite its centre, and these latitudes.
    Latitudes(f64),
    /// The box itself.
    Frame,
}

/// `projection`'s globe, or `None` for the two that draw their numbers as they
/// stand.
fn globe(projection: Projection) -> Option<Globe> {
    use std::f64::consts::TAU;
    if let Projection::Conic(conic) = projection {
        let edge = Edge::Latitudes(conic.last_latitude());
        // The pole opposite a conformal cone stands so far away that the whole
        // outline leaves every place on one point, so the map keeps the frame it
        // has with no parallels written.
        if conic.kind == ConicKind::Conformal {
            let (u, v) = projection.project(conic.centre_lon(), 0.0)?;
            let half = TAU / 2.0;
            return Some(Globe {
                centre_lon: conic.centre_lon(),
                frame: (u - half, u + half, v - half, v + half),
                edge,
            });
        }
        // Plot fits the outline of a conic whose parallels are written.
        let outline = latitudes_outline(projection, conic.centre_lon(), conic.last_latitude());
        let (mut u, mut v) = (
            (f64::INFINITY, f64::NEG_INFINITY),
            (f64::INFINITY, f64::NEG_INFINITY),
        );
        for (at_u, at_v) in outline {
            u = (u.0.min(at_u), u.1.max(at_u));
            v = (v.0.min(at_v), v.1.max(at_v));
        }
        return Some(Globe {
            centre_lon: conic.centre_lon(),
            frame: (u.0, u.1, v.0, v.1),
            edge,
        });
    }
    use Projection as P;
    // The width and height Plot fits into the plot, then the latitude at its
    // middle: its `scaleProjection` and `conicProjection`, and d3-geo's centres.
    let (width, height, middle, edge) = match projection {
        P::Identity | P::ReflectY => return None,
        P::Equirectangular => (360.0, 180.0, 0.0, Edge::Latitudes(90.0)),
        P::Mercator => (TAU, TAU, 0.0, Edge::Latitudes(MERCATOR_CLIP_LAT)),
        P::TransverseMercator => (TAU, TAU, 0.0, Edge::Frame),
        P::Orthographic => (2.0, 2.0, 0.0, Edge::Angle(90.0)),
        P::Stereographic => (2.0, 2.0, 0.0, Edge::Angle(142.0)),
        P::Gnomonic => (3.4641, 3.4641, 0.0, Edge::Angle(60.0)),
        P::AzimuthalEqualArea => (4.0, 4.0, 0.0, Edge::Angle(179.999)),
        P::AzimuthalEquidistant => (TAU, TAU, 0.0, Edge::Angle(179.999)),
        P::EqualEarth => (5.4133, 2.6347, 0.0, Edge::Latitudes(90.0)),
        P::ConicEqualArea => (6.1702, 2.9781, 33.6442, Edge::Latitudes(90.0)),
        P::ConicConformal => (TAU, TAU, 0.0, Edge::Latitudes(90.0)),
        P::ConicEquidistant => (7.312, 3.6282, 13.9389, Edge::Latitudes(90.0)),
        P::Albers => (0.7463, 0.4673, 38.7, Edge::Latitudes(90.0)),
        P::Conic(_) => return None,
    };
    let centre_lon = if projection == P::Albers { -96.0 } else { 0.0 };
    let middle_lon = if projection == P::Albers { -0.6 } else { 0.0 };
    let (u, v) = projection.project(centre_lon + middle_lon, middle)?;
    Some(Globe {
        centre_lon,
        frame: (
            u - width / 2.0,
            u + width / 2.0,
            v - height / 2.0,
            v + height / 2.0,
        ),
        edge,
    })
}

/// The longitude `projection` is centred on and where it stops, or `None` for
/// the two that draw their numbers as they stand.
pub(super) fn edge_of(projection: Projection) -> Option<(f64, Edge)> {
    globe(projection).map(|globe| (globe.centre_lon, globe.edge))
}

/// The box a plot that holds a `sphere` or a `graticule` shows, in
/// `projection`'s own units: the one Observable Plot gives a named projection,
/// whatever data is on it.
#[must_use]
pub fn globe_frame(projection: Projection) -> Option<(f64, f64, f64, f64)> {
    Some(globe(projection)?.frame)
}

/// Fit `scales` to `bbox`, a box in the plot's projection's own units, unless
/// the reader has panned or zoomed to a frame of their own.
pub(crate) fn fit_map(
    scales: &mut ScaleSet,
    bbox: (f64, f64, f64, f64),
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    if scales.navigated() {
        return;
    }
    let (x, y) = aspect_fit_domains(bbox, x_range, y_range);
    for (channel, (lo, hi), range) in [(Channel::X, x, x_range), (Channel::Y, y, y_range)] {
        scales.insert(
            channel,
            Scale::Linear {
                domain_min: lo,
                domain_max: hi,
                range_start: range.0,
                range_end: range.1,
                tuning: crate::scale::Tuning::PLAIN,
            },
        );
    }
}

/// `at(0)` to `at(1)`, each a longitude counted from the projection's centre and
/// a latitude, as the runs of it the projection shows.
fn runs(
    projection: Projection,
    globe: &Globe,
    degrees: f64,
    at: impl Fn(f64) -> (f64, f64),
) -> Vec<Vec<(f64, f64)>> {
    let place = |t: f64| {
        let (lon, lat) = at(t);
        let shown = match globe.edge {
            Edge::Angle(angle) => {
                lon.to_radians().cos() * lat.to_radians().cos() > angle.to_radians().cos()
            }
            Edge::Latitudes(most) => lat.abs() <= most,
            Edge::Frame => true,
        };
        if !shown {
            return None;
        }
        projection
            .project(lon + globe.centre_lon, lat)
            .filter(|(u, v)| u.is_finite() && v.is_finite())
    };
    // A step longer than this is the projection's seam and not a line.
    let seam = (globe.frame.1 - globe.frame.0) / 2.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = (degrees / SAMPLE_DEGREES).ceil().max(1.0) as usize;
    #[allow(clippy::cast_precision_loss)]
    let part = |i: usize| i as f64 / steps as f64;
    // The last place shown between one that is and one that is not.
    let edge = |mut shown: f64, mut hidden: f64| {
        let mut last = place(shown);
        for _ in 0..30 {
            let middle = (shown + hidden) / 2.0;
            match place(middle) {
                Some(point) => (shown, last) = (middle, Some(point)),
                None => hidden = middle,
            }
        }
        last
    };
    let mut out: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut run: Vec<(f64, f64)> = Vec::new();
    let mut before: Option<(f64, f64)> = None;
    for i in 0..=steps {
        let here = place(part(i));
        match (before, here) {
            (Some(_), None) => {
                run.extend(edge(part(i - 1), part(i)));
                out.push(std::mem::take(&mut run));
            }
            (None, Some(point)) => {
                if i > 0 {
                    run.extend(edge(part(i), part(i - 1)));
                }
                run.push(point);
            }
            (Some(last), Some(point)) => {
                if (point.0 - last.0).hypot(point.1 - last.1) > seam {
                    out.push(std::mem::take(&mut run));
                }
                run.push(point);
            }
            (None, None) => {}
        }
        before = here;
    }
    out.push(run);
    out.retain(|run| run.len() > 1);
    out
}

/// The outline of the globe `scales` draw a map of, in pixels, or `None` for a
/// plot with no projection or one whose projection has no outline.
pub(crate) fn sphere_path(scales: &ScaleSet) -> Option<BezPath> {
    let outline = sphere_outline(scales.projection()?);
    let (x, y) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
    let mut points = outline.iter().map(|(u, v)| (x.map_f64(*u), y.map_f64(*v)));
    let mut path = BezPath::new();
    path.move_to(points.next()?);
    points.for_each(|point| path.line_to(point));
    path.close_path();
    Some(path)
}

/// The outline of the globe under `projection`, a closed ring in its own units,
/// or nothing for a projection that has none.
#[must_use]
pub fn sphere_outline(projection: Projection) -> Vec<(f64, f64)> {
    let Some(globe) = globe(projection) else {
        return Vec::new();
    };
    match globe.edge {
        Edge::Frame => {
            let (u0, u1, v0, v1) = globe.frame;
            vec![(u0, v0), (u1, v0), (u1, v1), (u0, v1)]
        }
        Edge::Angle(angle) => {
            let radius = match projection {
                Projection::Orthographic => 1.0,
                Projection::Stereographic => (angle.to_radians() / 2.0).tan(),
                Projection::Gnomonic => angle.to_radians().tan(),
                Projection::AzimuthalEqualArea => 2.0 * (angle.to_radians() / 2.0).sin(),
                _ => angle.to_radians(),
            };
            (0..360)
                .map(|d| {
                    let (sin, cos) = f64::from(d).to_radians().sin_cos();
                    (radius * cos, radius * sin)
                })
                .collect()
        }
        Edge::Latitudes(most) => latitudes_outline(projection, globe.centre_lon, most),
    }
}

/// The outline of a globe cut along the meridian opposite `centre_lon` and at
/// `most` degrees north and south.
fn latitudes_outline(projection: Projection, centre_lon: f64, most: f64) -> Vec<(f64, f64)> {
    // Just inside, where a projection stops short of its last latitude.
    let most = most - 1e-9;
    let sides: [(f64, f64, f64, f64); 4] = [
        (-180.0, -most, -180.0, most),
        (-180.0, most, 180.0, most),
        (180.0, most, 180.0, -most),
        (180.0, -most, -180.0, -most),
    ];
    sides
        .into_iter()
        .flat_map(|(lon0, lat0, lon1, lat1)| {
            (0..360).filter_map(move |i| {
                let t = f64::from(i) / 360.0;
                let lon = centre_lon + lon0 + (lon1 - lon0) * t;
                projection.project(lon, lat0 + (lat1 - lat0) * t)
            })
        })
        .collect()
}

/// The lines of longitude and latitude every 10 degrees under `projection`, in
/// its own units: the meridians to 80 degrees north and south, each fourth part
/// of the way round to the poles, and the parallels all the way round.
#[must_use]
pub fn graticule_every_ten(projection: Projection) -> Vec<Vec<(f64, f64)>> {
    let Some(globe) = globe(projection) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for i in -18..18 {
        let lon = f64::from(i * 10);
        let most = if i % 9 == 0 { 90.0 } else { 80.0 };
        // Counted from the centre, within half a turn of it.
        let mut from_centre = (lon - globe.centre_lon + 180.0).rem_euclid(360.0) - 180.0;
        if projection == Projection::Orthographic && (from_centre.abs() - 90.0).abs() < 1e-9 {
            // Along the edge of the disc, which `Projection::project` stops
            // just short of.
            from_centre *= 1.0 - 1e-4;
        }
        lines.extend(runs(projection, &globe, 2.0 * most, |t| {
            (from_centre, most * (2.0 * t - 1.0))
        }));
    }
    for i in -8..=8 {
        let lat = f64::from(i * 10);
        lines.extend(runs(projection, &globe, 360.0, |t| {
            (360.0 * t - 180.0, lat)
        }));
    }
    lines
}

/// Draws the globe's outline, or its graticule.
#[derive(Debug, Clone, Copy)]
pub struct GlobeRenderer {
    /// Whether it draws the graticule and not the outline.
    pub graticule: bool,
}

impl MarkRenderer for GlobeRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let (Some(projection), Some(area), Some(x), Some(y)) = (
            channel_map.projection(),
            frame(scales),
            scales.get(Channel::X),
            scales.get(Channel::Y),
        ) else {
            return;
        };
        let pixels = |line: &[(f64, f64)]| -> Vec<(f64, f64)> {
            line.iter()
                .map(|(u, v)| (x.map_f64(*u), y.map_f64(*v)))
                .collect()
        };
        let ink = Ink::of(
            batch,
            channel_map,
            scales,
            None,
            &Defaults {
                fill: Some(false),
                stroke: true,
                round: true,
                stroke_width: if self.graticule { 1.0 } else { 1.5 },
                fill_opacity: 1.0,
                stroke_opacity: if self.graticule { 0.1 } else { 1.0 },
            },
        );
        let mut path = BezPath::new();
        if self.graticule {
            let rect = (area.x0, area.y0, area.x1, area.y1);
            for line in graticule_every_ten(projection) {
                for run in clip_polyline(&pixels(&line), rect) {
                    for (i, point) in run.into_iter().enumerate() {
                        if i == 0 {
                            path.move_to(point);
                        } else {
                            path.line_to(point);
                        }
                    }
                }
            }
        } else {
            path = sphere_path(scales).unwrap_or_default();
        }
        ink.paint(scene, &path, Affine::IDENTITY, 0);
    }

    /// A globe is its own frame, as a `geo` mark's map is.
    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        channel_map.projection().is_some()
    }

    fn globe(&self) -> Option<GlobeMark> {
        Some(if self.graticule {
            GlobeMark::Graticule
        } else {
            GlobeMark::Outline
        })
    }
}

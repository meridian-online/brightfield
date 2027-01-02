//! Geo mark renderer (`geo` projected GeoJSON basemap and choropleth) and plot graticule.

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::DEFAULT_GEOMETRY_COLUMN;
use kurbo::{Affine, BezPath, Circle, Shape as _};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::pick::{self, Element};
use crate::scale::{merge_linear_scale, ColourScale, Scale, ScaleSet, SequentialScheme};

use super::dot::{number_ramp_for, DotRadius};
use super::outline::{augment_stroke_ramp, Outline};
use super::projection::Projection;
use super::{column_as_f64, column_as_string, FillColour, HighlightState, MarkRenderer};

/// The geographic rectangle a projected mark is showing, in DEGREES.
///
/// This is the graticule's whole input besides the projection: which lines exist
/// and how finely they are spaced is decided from the span, and where they land
/// is decided by the projection. Recorded on the plot's scale set from the
/// coordinates its projected marks draw, so a plot showing one country picks
/// that country's step and not the world's; [`PlotGraticule`] then lays the
/// lines across the plot area at that step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoExtent {
    /// West edge, degrees.
    pub lon_min: f64,
    /// East edge, degrees.
    pub lon_max: f64,
    /// South edge, degrees.
    pub lat_min: f64,
    /// North edge, degrees.
    pub lat_max: f64,
}

impl GeoExtent {
    /// Order the bounds and clamp them to the sphere. A degenerate span (one
    /// coordinate, or a column of constants) is widened to
    /// [`MIN_EXTENT_DEGREES`] so the step ladder has something to divide.
    #[must_use]
    pub fn new(lon_a: f64, lon_b: f64, lat_a: f64, lat_b: f64) -> Self {
        let (lon_min, lon_max) = widen(lon_a.min(lon_b), lon_a.max(lon_b), -180.0, 180.0);
        let (lat_min, lat_max) = widen(lat_a.min(lat_b), lat_a.max(lat_b), -90.0, 90.0);
        Self {
            lon_min,
            lon_max,
            lat_min,
            lat_max,
        }
    }

    /// East–west span in degrees.
    #[must_use]
    pub fn lon_span(&self) -> f64 {
        self.lon_max - self.lon_min
    }

    /// North–south span in degrees.
    #[must_use]
    pub fn lat_span(&self) -> f64 {
        self.lat_max - self.lat_min
    }
}

/// The narrowest span [`GeoExtent`] will represent. A single coordinate has no
/// span to space a graticule across, and dividing by it produces either one line
/// or an unbounded number of them.
pub const MIN_EXTENT_DEGREES: f64 = 1e-4;

fn widen(lo: f64, hi: f64, floor: f64, ceil: f64) -> (f64, f64) {
    let (lo, hi) = (lo.clamp(floor, ceil), hi.clamp(floor, ceil));
    if hi - lo >= MIN_EXTENT_DEGREES {
        return (lo, hi);
    }
    let mid = (lo + hi) / 2.0;
    let half = MIN_EXTENT_DEGREES / 2.0;
    ((mid - half).max(floor), (mid + half).min(ceil))
}

/// Whether a graticule line holds a constant longitude or a constant latitude.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraticuleKind {
    /// Constant longitude, running north–south.
    Meridian,
    /// Constant latitude, running east–west.
    Parallel,
}

/// One graticule line: the degree it stands at, and its projected polyline.
///
/// A line the projection cannot represent along its whole length comes back as
/// SEVERAL entries at the same `degrees` — one per contiguous run — rather than
/// as one polyline with a chord jumping the gap, which is what joining the runs
/// would draw.
#[derive(Debug, Clone, PartialEq)]
pub struct GraticuleLine {
    /// Meridian or parallel.
    pub kind: GraticuleKind,
    /// The longitude (meridian) or latitude (parallel) it stands at, in degrees.
    pub degrees: f64,
    /// The projected `(u, v)` polyline, in the same planar units
    /// [`Projection::project`] returns, at least two points long.
    pub points: Vec<(f64, f64)>,
}

/// The spacings a graticule may take, coarsest first — nine whole-degree rungs
/// from 90° to 1°, then six fractional ones down to 0.01° (about a kilometre),
/// so a map of a city and a map of the world both land on a number a reader
/// recognises rather than on a computed spacing like 7.3°.
const GRATICULE_STEPS: [f64; 15] = [
    90.0, 45.0, 30.0, 20.0, 15.0, 10.0, 5.0, 2.0, 1.0, 0.5, 0.2, 0.1, 0.05, 0.02, 0.01,
];

/// How many intervals a span must be divided into before a step is fine enough.
/// Six intervals is seven lines on the axis that is fully spanned, which is
/// dense enough to read a position off and sparse enough not to hatch the plot.
const GRATICULE_MIN_INTERVALS: f64 = 6.0;

/// How many points each graticule line is sampled at before projection. A
/// meridian under a conic or azimuthal projection is a curve, and this is what
/// decides how smoothly it draws; a cylindrical projection would be exact at two.
const GRATICULE_SAMPLES: usize = 33;

/// The coarsest spacing that divides `span` into at least six intervals, or the
/// finest the ladder offers when no coarser one manages it.
///
/// The ladder runs 90° down to 0.01° (about a kilometre) — nine whole-degree
/// rungs and six fractional ones (0.5°, 0.2°, 0.1°, 0.05°, 0.02°, 0.01°) — so a
/// map of a city and a map of the world both land on a number a reader
/// recognises rather than on a computed spacing like 7.3°. Six intervals is
/// seven lines on a fully spanned axis — dense enough to read a position off,
/// sparse enough not to hatch the plot.
#[must_use]
pub fn graticule_step(span: f64) -> f64 {
    let span = span.abs();
    for step in GRATICULE_STEPS {
        if span / step >= GRATICULE_MIN_INTERVALS {
            return step;
        }
    }
    GRATICULE_STEPS[GRATICULE_STEPS.len() - 1]
}

/// The meridians and parallels visible in `extent`, projected, each axis at the
/// step its own span picks.
///
/// Both halves of the answer come from the two arguments: the EXTENT decides
/// which lines exist and how far apart they are
/// ([`graticule_step`]), and the PROJECTION decides where each sampled point
/// lands. There is no data dependency and no network — this is the reason a
/// graticule is what a projected plot draws behind its marks rather than a
/// basemap; the tests `the_graticule_lines_are_the_whole_degrees_the_extent_contains`
/// and `narrowing_the_extent_changes_the_graticule_rather_than_redrawing_it`
/// hold the extent's half of it. A plot draws [`PlotGraticule`], which picks
/// ONE step for both axes and hands it to [`graticule_at`].
///
/// Meridians come first, then parallels, each in ascending degree order, so two
/// runs over the same extent produce the same list in the same order.
#[must_use]
pub fn graticule(projection: Projection, extent: GeoExtent) -> Vec<GraticuleLine> {
    graticule_at(
        projection,
        extent,
        graticule_step(extent.lon_span()),
        graticule_step(extent.lat_span()),
    )
}

/// [`graticule`] at a given meridian step and parallel step, in degrees.
#[must_use]
pub fn graticule_at(
    projection: Projection,
    extent: GeoExtent,
    lon_step: f64,
    lat_step: f64,
) -> Vec<GraticuleLine> {
    let mut out = Vec::new();
    let lat_samples = samples(extent.lat_min, extent.lat_max);
    let lon_samples = samples(extent.lon_min, extent.lon_max);
    for lon in ticks(extent.lon_min, extent.lon_max, lon_step) {
        push_runs(
            &mut out,
            GraticuleKind::Meridian,
            lon,
            projection,
            lat_samples.iter().map(|lat| (lon, *lat)),
        );
    }
    for lat in ticks(extent.lat_min, extent.lat_max, lat_step) {
        push_runs(
            &mut out,
            GraticuleKind::Parallel,
            lat,
            projection,
            lon_samples.iter().map(|lon| (*lon, lat)),
        );
    }
    out
}

/// The multiples of `step` inside `[lo, hi]`, ascending. Snapped to the step, so
/// each line stands at a round value of it: a whole number of degrees at a
/// whole-degree step, a hundredth of a degree at 0.01°.
fn ticks(lo: f64, hi: f64, step: f64) -> Vec<f64> {
    let first = (lo / step).ceil();
    let last = (hi / step).floor();
    let mut out = Vec::new();
    let mut i = first;
    while i <= last {
        // Multiplied back rather than accumulated, so the hundredth tick is not
        // the hundredth rounding error.
        out.push(i * step);
        i += 1.0;
    }
    out
}

/// [`GRATICULE_SAMPLES`] evenly spaced values across `[lo, hi]`, endpoints
/// included.
fn samples(lo: f64, hi: f64) -> Vec<f64> {
    let n = GRATICULE_SAMPLES;
    let last = (n - 1) as f64;
    (0..n)
        .map(|i| {
            let t = i as f64 / last;
            lo + (hi - lo) * t
        })
        .collect()
}

/// Project each coordinate and append each contiguous run of at least two
/// representable points as its own [`GraticuleLine`].
fn push_runs(
    out: &mut Vec<GraticuleLine>,
    kind: GraticuleKind,
    degrees: f64,
    projection: Projection,
    coords: impl Iterator<Item = (f64, f64)>,
) {
    let mut run: Vec<(f64, f64)> = Vec::new();
    let flush = |run: &mut Vec<(f64, f64)>, out: &mut Vec<GraticuleLine>| {
        if run.len() >= 2 {
            out.push(GraticuleLine {
                kind,
                degrees,
                points: std::mem::take(run),
            });
        } else {
            run.clear();
        }
    };
    for (lon, lat) in coords {
        match projection.project(lon, lat) {
            Some(p) => run.push(p),
            None => flush(&mut run, out),
        }
    }
    flush(&mut run, out);
}

/// Graticule hairline width in pixels — thinner than a gridline's mark, because
/// it is scaffolding under the data and there are more of them.
const GRATICULE_STROKE_WIDTH: f64 = 0.5;

/// Stroke `lines` through the plot's two scales in the grid ink, clipped to the
/// pixel rect those scales map onto.
///
/// The clip is what keeps a graticule inside its plot: the lines are generated
/// over a geographic rectangle, and the projection of that rectangle's corners
/// can fall outside the projection of the DATA the scales were fitted to — a
/// conic bulges its corners outward. Clipping here rather than in [`graticule`]
/// keeps that function about geography and this one about drawing.
fn stroke_graticule(
    scene: &mut Scene,
    lines: &[GraticuleLine],
    x_scale: &Scale,
    y_scale: &Scale,
    ink: Color,
) {
    let Some(rect) = scale_rect(x_scale, y_scale) else {
        return;
    };
    let stroke = kurbo::Stroke::new(GRATICULE_STROKE_WIDTH);
    for line in lines {
        let pixels: Vec<(f64, f64)> = line
            .points
            .iter()
            .map(|(u, v)| (x_scale.map_f64(*u), y_scale.map_f64(*v)))
            .collect();
        for run in clip_polyline(&pixels, rect) {
            let mut path = BezPath::new();
            let mut pts = run.into_iter();
            if let Some((x0, y0)) = pts.next() {
                path.move_to((x0, y0));
                for (x, y) in pts {
                    path.line_to((x, y));
                }
            }
            scene.stroke(&stroke, Affine::IDENTITY, ink, None, &path);
        }
    }
}

/// The pixel rectangle two linear scales map onto, as `(x0, y0, x1, y1)` with
/// `x0 <= x1` and `y0 <= y1`. `None` for a non-linear axis, which is not a shape
/// a projected mark takes.
fn scale_rect(x_scale: &Scale, y_scale: &Scale) -> Option<(f64, f64, f64, f64)> {
    let (
        Scale::Linear {
            range_start: xs,
            range_end: xe,
            ..
        },
        Scale::Linear {
            range_start: ys,
            range_end: ye,
            ..
        },
    ) = (x_scale, y_scale)
    else {
        return None;
    };
    Some((xs.min(*xe), ys.min(*ye), xs.max(*xe), ys.max(*ye)))
}

/// How many intervals the widest axis of a plot's graticule may hold before its
/// step coarsens: six times [`GRATICULE_MIN_INTERVALS`], so a viewport may hold
/// six data extents' worth of lines across before the step leaves the data's.
/// The data's own step holds at any fit a pane gives the California fixture;
/// what this stops is a zoom-out hatching the plot at a step picked for a
/// region a fraction of the view's size.
const GRATICULE_MAX_INTERVALS: f64 = 36.0;

/// How far a clipped line's end may sit from the plot area's edge, in pixels,
/// and still count as meeting it — the tolerance [`PlotGraticule::edge_ticks`]
/// reads a label position off.
const GRATICULE_EDGE_TOLERANCE: f64 = 0.5;

/// The graticule a projected PLOT draws: once, behind every layer, over the
/// plot area's fitted extent, at one step for both axes.
///
/// **One per plot.** The scene builders build one of these from the plot's
/// shared [`ScaleSet`] and stroke it before any mark draws, so a point map's
/// ghost and its brushed subset are laid over ONE set of hairlines rather than
/// one apiece — `a_plot_strokes_its_graticule_once_whatever_its_layer_count`
/// counts them.
///
/// **Over the plot area, not the data.** The x and y domains the scales carry
/// are the data's projected bbox widened to the pane's aspect
/// (`aspect_fit_domains`, then any pan or zoom), so inverting them through the
/// projection gives the geographic rectangle the plot area shows, and the
/// lines reach its edges on four sides
/// (`the_graticule_reaches_the_plot_areas_fitted_extent_over_the_california_fixture`),
/// while the plot margins round the plot area stay blank but for the labels. A projection whose axes do not
/// invert separately has no per-axis
/// inverse to take the rectangle back through, so its graticule stays on the
/// data's extent and the plot clip trims what overhangs.
///
/// **One step, the data's.** The step is the coarser of the two the DATA's
/// extent picks ([`graticule_step`]), used for meridians and parallels alike,
/// so an equal-aspect map draws square cells and widening the extent to the
/// plot area changes how far the lines reach and not how far apart they are.
/// It coarsens when the plot area would hold more than 36 intervals of it
/// (`GRATICULE_MAX_INTERVALS`,
/// `zooming_out_coarsens_the_graticule_step_rather_than_hatching_the_plot`).
#[derive(Debug, Clone)]
pub struct PlotGraticule {
    /// The geographic rectangle the lines are laid across, in degrees.
    pub extent: GeoExtent,
    /// The spacing of both the meridians and the parallels, in degrees.
    pub step: f64,
    /// The projected lines, meridians first.
    pub lines: Vec<GraticuleLine>,
    x_scale: Scale,
    y_scale: Scale,
}

impl PlotGraticule {
    /// The graticule of the plot `scales` belong to, or `None` for a plot no
    /// mark projected onto: no projection, no geographic extent (a `geo`
    /// mark's plot records the projection with no extent), or a positional
    /// axis that is not linear.
    #[must_use]
    pub fn of(scales: &ScaleSet) -> Option<Self> {
        let projection = scales.projection()?;
        let data = scales.geo_extent()?;
        let (x_scale, y_scale) = (scales.get(Channel::X)?, scales.get(Channel::Y)?);
        let (
            Scale::Linear {
                domain_min: u0,
                domain_max: u1,
                ..
            },
            Scale::Linear {
                domain_min: v0,
                domain_max: v1,
                ..
            },
        ) = (x_scale, y_scale)
        else {
            return None;
        };
        let extent = match (
            projection.invert_lon(*u0),
            projection.invert_lon(*u1),
            projection.invert_lat(*v0),
            projection.invert_lat(*v1),
        ) {
            (Some(lon_a), Some(lon_b), Some(lat_a), Some(lat_b)) => {
                GeoExtent::new(lon_a, lon_b, lat_a, lat_b)
            }
            _ => data,
        };
        let step = plot_graticule_step(data, extent);
        Some(Self {
            extent,
            step,
            lines: graticule_at(projection, extent, step, step),
            x_scale: x_scale.clone(),
            y_scale: y_scale.clone(),
        })
    }

    /// This graticule with 10 degrees between its lines: the lines a `graticule` mark
    /// draws, so the labels at the plot's edges name them.
    #[must_use]
    pub fn every_ten(self, projection: Projection) -> Self {
        let step = 10.0;
        Self {
            step,
            lines: graticule_at(projection, self.extent, step, step),
            ..self
        }
    }

    /// Stroke every line through the plot's scales in `ink`, clipped to the
    /// plot area.
    pub fn stroke(&self, scene: &mut Scene, ink: Color) {
        stroke_graticule(scene, &self.lines, &self.x_scale, &self.y_scale, ink);
    }

    /// Where the lines meet the plot area's edges, as the ticks their labels
    /// are drawn at: each meridian where it meets the BOTTOM edge, positioned
    /// by pixel x, and each parallel where it meets the LEFT edge, positioned
    /// by pixel y — the edges the x and y tick labels sat along.
    ///
    /// A line that leaves the plot area through another edge — a meridian
    /// under a curved projection can run out of the side — has no tick, since
    /// a label on the bottom edge would name a line that is not there.
    #[must_use]
    pub fn edge_ticks(&self) -> (Vec<crate::axis::Tick>, Vec<crate::axis::Tick>) {
        let mut meridians = Vec::new();
        let mut parallels = Vec::new();
        let Some(rect) = scale_rect(&self.x_scale, &self.y_scale) else {
            return (meridians, parallels);
        };
        let (left, bottom) = (rect.0, rect.3);
        for line in &self.lines {
            let pixels: Vec<(f64, f64)> = line
                .points
                .iter()
                .map(|(u, v)| (self.x_scale.map_f64(*u), self.y_scale.map_f64(*v)))
                .collect();
            let ends: Vec<(f64, f64)> = clip_polyline(&pixels, rect)
                .into_iter()
                .flat_map(|run| [run[0], run[run.len() - 1]])
                .collect();
            let meets = |(x, y): &(f64, f64)| match line.kind {
                GraticuleKind::Meridian => (y - bottom).abs() <= GRATICULE_EDGE_TOLERANCE,
                GraticuleKind::Parallel => (x - left).abs() <= GRATICULE_EDGE_TOLERANCE,
            };
            let Some(&(x, y)) = ends.iter().find(|p| meets(p)) else {
                continue;
            };
            let (target, position) = match line.kind {
                GraticuleKind::Meridian => (&mut meridians, x),
                GraticuleKind::Parallel => (&mut parallels, y),
            };
            // A line broken into several runs meets the edge once at most.
            if target.iter().any(|t| t.value == line.degrees) {
                continue;
            }
            target.push(crate::axis::Tick {
                value: line.degrees,
                label: graticule_label(line.degrees, self.step),
                position,
            });
        }
        (meridians, parallels)
    }
}

/// The one step a plot's graticule takes for both axes: the coarser of the two
/// the data's extent picks, coarsened further along [`GRATICULE_STEPS`]
/// while the widest axis of `viewport` would hold more than
/// [`GRATICULE_MAX_INTERVALS`] of it.
fn plot_graticule_step(data: GeoExtent, viewport: GeoExtent) -> f64 {
    let step = graticule_step(data.lon_span().max(data.lat_span()));
    let widest = viewport.lon_span().max(viewport.lat_span());
    let rung = GRATICULE_STEPS
        .iter()
        .position(|s| (*s - step).abs() < 1e-12)
        .unwrap_or(GRATICULE_STEPS.len() - 1);
    GRATICULE_STEPS[..=rung]
        .iter()
        .rev()
        .copied()
        .find(|s| widest / s <= GRATICULE_MAX_INTERVALS)
        .unwrap_or(GRATICULE_STEPS[0])
}

/// A graticule line's label: its degrees, signed, with as many decimals as
/// `step` needs and a degree sign — `-124°` at a whole-degree step, `37.5°`
/// at a half-degree one.
#[must_use]
pub fn graticule_label(degrees: f64, step: f64) -> String {
    let decimals = if step >= 1.0 {
        0
    } else if step >= 0.1 {
        1
    } else {
        2
    };
    let text = format!("{degrees:.decimals$}");
    // `-0°` reads as a sign error; the equator and the prime meridian are 0°.
    let text = match text.strip_prefix('-') {
        Some(rest) if rest.chars().all(|c| c == '0' || c == '.') => rest.to_string(),
        _ => text,
    };
    format!("{text}°")
}

/// Split a pixel polyline into the runs that lie inside `rect`, interpolating a
/// crossing segment to the boundary. Liang–Barsky per segment.
pub(super) fn clip_polyline(
    points: &[(f64, f64)],
    rect: (f64, f64, f64, f64),
) -> Vec<Vec<(f64, f64)>> {
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut run: Vec<(f64, f64)> = Vec::new();
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let Some((ca, cb)) = clip_segment(a, b, rect) else {
            if run.len() >= 2 {
                runs.push(std::mem::take(&mut run));
            } else {
                run.clear();
            }
            continue;
        };
        // A segment that re-enters the rect starts a new run; one that continues
        // the last extends it.
        match run.last() {
            Some(last) if same_point(*last, ca) => run.push(cb),
            _ => {
                if run.len() >= 2 {
                    runs.push(std::mem::take(&mut run));
                } else {
                    run.clear();
                }
                run.push(ca);
                run.push(cb);
            }
        }
    }
    if run.len() >= 2 {
        runs.push(run);
    }
    runs
}

fn same_point(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

/// Liang–Barsky: the portion of segment `a`→`b` inside `rect`, or `None`.
fn clip_segment(
    a: (f64, f64),
    b: (f64, f64),
    rect: (f64, f64, f64, f64),
) -> Option<((f64, f64), (f64, f64))> {
    let (x0, y0, x1, y1) = rect;
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, a.0 - x0),
        (dx, x1 - a.0),
        (-dy, a.1 - y0),
        (dy, y1 - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None; // parallel to this edge and outside it
            }
            continue;
        }
        let r = q / p;
        if p < 0.0 {
            if r > t1 {
                return None;
            }
            t0 = t0.max(r);
        } else {
            if r < t0 {
                return None;
            }
            t1 = t1.min(r);
        }
    }
    if t0 > t1 {
        return None;
    }
    Some((
        (a.0 + t0 * dx, a.1 + t0 * dy),
        (a.0 + t1 * dx, a.1 + t1 * dy),
    ))
}

/// Basemap outline width for a stroke-only (no-fill) geo mark. The COLOUR is
/// [`ChartInk::geo_stroke`](crate::ink::ChartInk::geo_stroke), read off the
/// `ScaleSet`, so a basemap drawn in dark is drawn in dark ink.
const GEO_STROKE_WIDTH: f64 = 0.75;

/// Renders the geo mark: projected GeoJSON Polygon/MultiPolygon features as a
/// filled choropleth or stroked basemap (the last mark of the family).
///
/// The geometry column is always the canonical [`DEFAULT_GEOMETRY_COLUMN`]
/// (`geom`) — the `GeoLowerer` canonicalises the author's `geometry:` column to
/// it (like the reserved `__bf_count` idiom), so the renderer reads one fixed
/// name and never depends on the source column's name. It holds GeoJSON text
/// (`ST_AsGeoJSON` for a spatial source; inline `VARCHAR` otherwise). Each
/// vertex is projected client-side ([`Projection`]); [`Self::augment_scales`]
/// bboxes the projected coordinates and aspect-fits them (equal px-per-unit,
/// centred) into two synthesized [`Scale::Linear`]; [`Self::render`] maps each
/// ring vertex through those scales and draws one [`BezPath`] per feature
/// (`Fill::NonZero` so RFC-7946-wound holes subtract). A `fill:` channel fills
/// each feature — a numeric fill through the sequential ramp (choropleth), else
/// the categorical colour path; a mark with NO fill strokes a basemap outline.
///
/// It draws the shapes of a Polygon or a MultiPolygon, and the places of a Point
/// or a MultiPoint as circles whose radius is the mark's `r`. Lines are not drawn. The
/// `highlight` arg is ignored, so a selection dims no shape; a layer that
/// reads one through `filterBy:` is re-queried under it instead, and a click
/// on a shape is hit-tested through [`GeoFeatures`].
///
/// **The projection is not a field here.** It reaches this renderer the way it
/// reaches a projected `dot` — on the [`ChannelMap`], put there by
/// `ChannelMap::from_mark_in` from the owning plot's `projectionType`. A geo
/// mark on an unprojected plot draws the plate carrée, which
/// `MarkProjection::of` supplies, and beside a layer that binds x and y it draws
/// in that layer's scales rather than fitting its own
/// ([`ChannelMap::draws_in_plot_scales`]). That a geo mark and a dot mark on one plot
/// draw in the same coordinate system is held by
/// `the_land_is_drawn_where_the_orthographic_puts_it` and
/// `an_earthquake_lands_where_the_orthographic_puts_it`
/// (`tests/vendored_globe_one_coordinate_system.rs`), over the vendored globe spec.
#[derive(Debug, Clone, Copy, Default)]
pub struct GeoRenderer {
    /// Sequential scheme for a numeric `fill:` choropleth (default viridis).
    pub scheme: SequentialScheme,
    /// How the choropleth's ramp is scaled: the plot's `colorScale`. `log` and
    /// `quantile` build their own ramp from the values drawn; any other scale
    /// keeps the zero-anchored sequential ramp.
    pub colour_scale: ColourScale,
}

/// The projected bounding box `(u_min, u_max, v_min, v_max)` of the features
/// in a geo batch's [`DEFAULT_GEOMETRY_COLUMN`], or `None` when
/// that column is absent / empty / unparseable (the caller then widens no
/// scale). Under [`Projection::Equirectangular`] it is the box in degrees of
/// longitude and latitude, which is what `crate::scale::infer_scales_multi`
/// widens a cartesian plot's axes by for a `geo` layer drawn in its scales.
pub(crate) fn geo_projected_bbox(
    batch: &RecordBatch,
    projection: Projection,
) -> Option<(f64, f64, f64, f64)> {
    let geoms = column_as_string(batch, DEFAULT_GEOMETRY_COLUMN)?;
    let (mut umin, mut umax) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut vmin, mut vmax) = (f64::INFINITY, f64::NEG_INFINITY);
    for geom in geoms.iter().flatten() {
        let Geometry { rings, points } = parse_geojson(geom);
        for ring in rings.into_iter().chain([points]) {
            for (lon, lat) in ring {
                let Some((u, v)) = projection.project(lon, lat) else {
                    continue;
                };
                umin = umin.min(u);
                umax = umax.max(u);
                vmin = vmin.min(v);
                vmax = vmax.max(v);
            }
        }
    }
    (umin.is_finite() && umax.is_finite() && vmin.is_finite() && vmax.is_finite())
        .then_some((umin, umax, vmin, vmax))
}

impl MarkRenderer for GeoRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        &[Channel::Fill, Channel::Stroke]
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        let (Some(x_scale), Some(y_scale)) = (scales.get(Channel::X), scales.get(Channel::Y))
        else {
            return;
        };
        let Some(geoms) = column_as_string(batch, DEFAULT_GEOMETRY_COLUMN) else {
            return;
        };
        let projection = channel_map.projection().unwrap_or_default();

        // A `fill:` channel or colour fills each feature (numeric → the ramp
        // built by augment_scales; else the colour path, which takes a
        // constant first). No fill → a stroke-only basemap outline.
        // A constant that paints nothing (`none`, `transparent`) is no fill.
        let has_fill = channel_map.get(Channel::Fill).is_some()
            || channel_map
                .colour(Channel::Fill)
                .is_some_and(|c| c.components[3] > 0.0);
        // A `stroke:` colour outlines each feature, over its fill when it has
        // one, at the mark's `strokeWidth:`: a countries backdrop stroked in
        // the page's own colour reads its borders as gaps.
        let outline = Outline::of(scales, channel_map, batch);
        let fill_vals = channel_map
            .get(Channel::Fill)
            .and_then(|c| column_as_f64(batch, c));
        let fill_ramp = match scales.get(Channel::Fill) {
            Some(
                scale @ (Scale::Sequential { .. }
                | Scale::LogSequential { .. }
                | Scale::Ramp(_)
                | Scale::Quantile { .. }),
            ) => Some(scale),
            _ => None,
        };
        let paint = Paint::of(channel_map, batch, kurbo::Stroke::new(GEO_STROKE_WIDTH));
        let fill_colour = FillColour::of(scales, channel_map, batch);

        let radius = PointRadius::of(batch, channel_map, scales);
        for row in radius.order(geoms.len(), channel_map) {
            let Some(path) = geoms[row]
                .as_deref()
                .and_then(|text| feature_path(text, projection, x_scale, y_scale, radius.at(row)))
            else {
                continue;
            };
            if has_fill {
                let colour = match (&fill_ramp, fill_vals.as_ref().and_then(|v| v[row])) {
                    (Some(ramp), Some(value)) => Color::new(ramp.map_continuous(value)),
                    // A choropleth feature whose metric is NULL renders NULL
                    // ink — a warm gray no ramp value produces — instead of
                    // impersonating a high value (the NULL-reads-as-high bug).
                    (Some(_), None) if fill_vals.is_some() => scales.ink().null,
                    _ => fill_colour.resolve(row),
                };
                let outline = outline.as_ref().map(|stroke| stroke.colour(row));
                paint.draw(scene, row, &path, Some(colour), outline);
            } else {
                // `stroke: none` is a stroke that paints nothing, and keeps the
                // basemap's own line off.
                let colour = outline
                    .as_ref()
                    .map(|stroke| stroke.colour(row))
                    .or_else(|| channel_map.colour_in(Channel::Stroke, scales.ink()))
                    .unwrap_or(scales.ink().geo_stroke);
                paint.stroke(scene, row, &path, colour);
            }
        }
    }

    /// Aspect-fit the projected geometry into two synthesized [`Scale::Linear`]
    /// (shared px-per-unit `k`, centred), and build the numeric-fill → colour
    /// ramp for a choropleth. There is no inferable positional column (the geom
    /// column is a string), so `merge_linear_scale` CREATES the x/y scales here.
    ///
    /// **A `geo` layer drawn in its plot's scales fits no domain of its own**
    /// ([`ChannelMap::draws_in_plot_scales`]), held by
    /// `a_geo_backdrop_leaves_fixed_axes_and_a_zoom_to_the_scatter`. There the plot's x and y are
    /// cartesian axes another layer's longitude and latitude columns gave
    /// domains, and the geometry's degrees are in the same units, so the shapes
    /// draw through those scales as they stand: a grey countries layer behind
    /// a scatter of earthquakes puts each tremor on its coast.
    ///
    /// **A `geo` backdrop behind other layers sets no extent** on a projected
    /// plot either ([`ChannelMap::beside_cartesian_layers`]), held by
    /// `a_geo_backdrop_on_a_projected_map_leaves_the_frame_to_the_points`: the
    /// points frame the map, and the land around them draws clipped to it. A
    /// layer whose fill reads a column, an aggregate or a `$param`
    /// ([`ChannelMap::fill_reads_data`]) is the map's subject and still frames
    /// it (`a_data_filled_geo_layer_frames_the_plot_beside_points`,
    /// `a_param_filled_geo_layer_frames_the_plot_beside_points`).
    ///
    /// **Several `geo` layers on a plot that names no projection share one
    /// fit.** Each fits the box that holds its own geometry and, axis by axis,
    /// the domain already on the plot (the layers before it, or a mark that
    /// binds one axis only, such as a rule at a longitude), so the plot ends at
    /// one px-per-degree on both axes whatever the order
    /// (`two_geo_layers_on_a_bare_plot_share_one_aspect_fit`). Over a plot a
    /// pan or zoom has navigated ([`ScaleSet::navigated`]) it fits the
    /// navigated frame alone, widening its narrower axis as
    /// [`super::DotRenderer::augment_scales`] does, so a zoom inside the shapes stays
    /// inside them (`a_lone_geo_layer_zoomed_inside_its_shapes_stays_there`).
    /// On a plot that names a projection and holds no other layer the fit
    /// merges into whatever domain is already there.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        augment_stroke_ramp(self.scheme, scales, batch, channel_map);
        if !channel_map.draws_in_plot_scales() {
            let projection = channel_map.projection().unwrap_or_default();
            let unprojected = channel_map.mark_projection().on_the_plot().is_none();
            let linear = |channel| match scales.get(channel) {
                Some(Scale::Linear {
                    domain_min,
                    domain_max,
                    ..
                }) => Some((*domain_min, *domain_max)),
                _ => None,
            };
            let (x_have, y_have) = (linear(Channel::X), linear(Channel::Y));
            // A layer whose fill reads a column, an aggregate or a `$param` is
            // the map's subject and frames it; one with a literal fill or none
            // is the land behind the data, and leaves the frame to the data.
            let behind_the_data = channel_map.beside_cartesian_layers()
                && !channel_map.fill_reads_data()
                && x_have.is_some()
                && y_have.is_some();
            // The box this layer frames the plot round, read once, and kept on
            // the scales so the map's place in its box is known after the fit.
            let bbox = (!behind_the_data && (!unprojected || !scales.navigated()))
                .then(|| geo_projected_bbox(batch, projection))
                .flatten();
            if let Some(bbox) = bbox {
                scales.widen_shape_frame(bbox);
            }
            let fitted = if behind_the_data {
                None
            } else if unprojected && scales.navigated() {
                match (x_have, y_have) {
                    (Some((x0, x1)), Some((y0, y1))) => Some((x0, x1, y0, y1)),
                    _ => None,
                }
            } else if unprojected {
                let union = |(lo, hi): (f64, f64), have: Option<(f64, f64)>| {
                    have.map_or((lo, hi), |(a, b)| (lo.min(a), hi.max(b)))
                };
                bbox.map(|(u0, u1, v0, v1)| {
                    let ((x0, x1), (y0, y1)) = (union((u0, u1), x_have), union((v0, v1), y_have));
                    (x0, x1, y0, y1)
                })
            } else {
                if let Some(bbox) = bbox {
                    let ((x0, x1), (y0, y1)) = aspect_fit_domains(bbox, x_range, y_range);
                    merge_linear_scale(scales, Channel::X, x0, x1, x_range);
                    merge_linear_scale(scales, Channel::Y, y0, y1, y_range);
                }
                None
            };
            if let Some(bbox) = fitted {
                let ((x0, x1), (y0, y1)) = aspect_fit_domains(bbox, x_range, y_range);
                for (channel, (lo, hi), range) in [
                    (Channel::X, (x0, x1), x_range),
                    (Channel::Y, (y0, y1), y_range),
                ] {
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
        }
        build_geo_fill_ramp(scales, batch, channel_map, self.scheme, self.colour_scale);
    }

    /// Geo draws no cartesian frame — it projects its own coordinate space and
    /// reads as a map — except when it is drawn in its plot's cartesian scales
    /// ([`ChannelMap::draws_in_plot_scales`]): a backdrop behind a scatter of
    /// longitudes and latitudes leaves the scatter its axes and its labels, and
    /// the plot's axis keys still apply
    /// (`a_geo_backdrop_beside_a_scatter_keeps_the_plot_cartesian`).
    fn suppresses_frame(&self, channel_map: &ChannelMap) -> bool {
        !channel_map.draws_in_plot_scales()
    }
}

/// How large a point is drawn: the mark's `r`, or Observable Plot's three pixels.
struct PointRadius<'a>(DotRadius<'a>);

impl<'a> PointRadius<'a> {
    fn of(batch: &RecordBatch, channel_map: &ChannelMap, scales: &'a ScaleSet) -> Self {
        let written = channel_map.has(Channel::R) || channel_map.literal(Channel::R).is_some();
        Self(if written {
            DotRadius::of(scales, channel_map, batch)
        } else {
            DotRadius::Constant(3.0)
        })
    }

    fn at(&self, row: usize) -> Option<f64> {
        self.0.radius(row)
    }

    /// The rows in the order they are drawn: the largest radius first where `r` is
    /// a channel, unless the mark writes an order of its own.
    fn order(&self, rows: usize, channel_map: &ChannelMap) -> Vec<usize> {
        let mut order: Vec<usize> = (0..rows).collect();
        let style = channel_map.style();
        if self.0.is_channel() && style.sort.is_none() && !style.reverse {
            let size = |row: &usize| self.at(*row).unwrap_or(0.0);
            order.sort_by(|a, b| size(b).total_cmp(&size(a)));
        }
        order
    }
}

/// The pixel path of one feature's GeoJSON text `text`, each ring projected
/// through `projection` and mapped through the plot's scales, and each point a
/// circle of `radius` pixels, or `None` for text with no shape or place to draw.
/// What [`GeoRenderer::render`] fills
/// or strokes, and what [`GeoFeatures::geo_feature_at`] tests a pointer
/// against, so a click lands on the shape that is drawn.
fn feature_path(
    text: &str,
    projection: Projection,
    x_scale: &Scale,
    y_scale: &Scale,
    radius: Option<f64>,
) -> Option<BezPath> {
    let Geometry { rings, points } = parse_geojson(text);
    if rings.is_empty() && (points.is_empty() || radius.is_none()) {
        return None;
    }
    let mut path = BezPath::new();
    for (lon, lat) in points {
        if let (Some((u, v)), Some(radius)) = (projection.project(lon, lat), radius) {
            let middle = (x_scale.map_f64(u), y_scale.map_f64(v));
            path.extend(Circle::new(middle, radius).path_elements(0.1));
        }
    }
    for ring in &rings {
        // A ring is drawn whole or not at all. A projection with a
        // horizon (orthographic, gnomonic) has no position for a vertex
        // on the far side, and joining the vertices that remain draws a
        // chord across the globe rather than the shape that was asked
        // for. Proper clipping — cutting the ring at the horizon and
        // closing it along the rim — is d3's `clipCircle`, and this
        // build has no equivalent, so it declines rather than
        // approximates. The three names this build recognised before the
        // catalogue widened are total, so a spec naming one of those
        // loses no ring; a spec naming `orthographic` was getting a
        // plate carrée and now gets a globe, which is a changed picture
        // and is the point of the change.
        let Some(pixels) = ring
            .iter()
            .map(|(lon, lat)| {
                projection
                    .project(*lon, *lat)
                    .map(|(u, v)| (x_scale.map_f64(u), y_scale.map_f64(v)))
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let mut pts = pixels.into_iter();
        if let Some((x0, y0)) = pts.next() {
            path.move_to((x0, y0));
            for (x, y) in pts {
                path.line_to((x, y));
            }
            path.close_path();
        }
    }
    Some(path)
}

/// **The shapes a `geo` layer drew, as pixel paths**, for asking which of
/// them a pointer is on: the hit-test a click on a choropleth and its tip
/// read. Built from the same batch, channel map and scales the layer was drawn
/// with, through the path [`GeoRenderer::render`] draws, so a shape is hit
/// exactly where it is painted (`a_point_inside_a_drawn_shape_hits_its_row`).
#[derive(Debug, Clone, Default)]
pub struct GeoFeatures {
    /// Each drawn feature's row of the batch, with its path in the plot's
    /// pixels.
    paths: Vec<(usize, BezPath)>,
}

impl GeoFeatures {
    /// The features of `batch` as `channel_map` and `scales` draw them: those its
    /// `filter` and `select` leave, in the order its `sort` and `reverse` ask for
    /// (`the_shapes_hit_are_the_ones_drawn_in_the_order_they_are_drawn`). Empty
    /// when the plot has no positional scales or the batch no geometry.
    #[must_use]
    pub fn of(batch: &RecordBatch, channel_map: &ChannelMap, scales: &ScaleSet) -> Self {
        match super::filter_rows_for_mark(batch, channel_map) {
            super::MarkFilterRows::Unfiltered => Self::placed(batch, channel_map, scales),
            super::MarkFilterRows::MissingColumn(_) => Self::default(),
            super::MarkFilterRows::Filtered { batch, rows } => {
                let mut kept = Self::placed(&batch, channel_map, scales);
                for (row, _) in &mut kept.paths {
                    *row = rows[*row];
                }
                kept
            }
        }
    }

    /// The features of a `batch` that holds the rows drawn already, in their order.
    pub(super) fn placed(batch: &RecordBatch, channel_map: &ChannelMap, scales: &ScaleSet) -> Self {
        let (Some(x_scale), Some(y_scale)) = (scales.get(Channel::X), scales.get(Channel::Y))
        else {
            return Self::default();
        };
        let Some(geoms) = column_as_string(batch, DEFAULT_GEOMETRY_COLUMN) else {
            return Self::default();
        };
        let projection = channel_map.projection().unwrap_or_default();
        let radius = PointRadius::of(batch, channel_map, scales);
        let moved = Affine::translate((channel_map.style().dx, channel_map.style().dy));
        let paths = radius
            .order(geoms.len(), channel_map)
            .into_iter()
            .filter_map(|row| {
                let text = geoms[row].as_deref()?;
                Some((
                    row,
                    moved * feature_path(text, projection, x_scale, y_scale, radius.at(row))?,
                ))
            })
            .collect();
        Self { paths }
    }

    /// The row of the feature under `px`, a point in the plot's pixels, or
    /// `None` where no shape is drawn (`a_point_inside_a_drawn_shape_hits_its_row`). A hole in a shape is not the shape, as its fill
    /// leaves it unpainted. Where two shapes overlap the one drawn last, on
    /// top, is the one hit.
    #[must_use]
    pub fn geo_feature_at(&self, px: kurbo::Point) -> Option<usize> {
        use kurbo::Shape;
        self.paths
            .iter()
            .rev()
            .find(|(_, path)| path.winding(px) != 0)
            .map(|(row, _)| *row)
    }

    /// The features as shapes to pick from ([`crate::pick`]).
    #[must_use]
    pub fn into_elements(self) -> Vec<Element> {
        self.paths
            .into_iter()
            .map(|(row, path)| Element {
                row,
                outline: pick::Outline::Filled(path),
            })
            .collect()
    }

    /// How many features were drawn.
    #[must_use]
    pub fn len(&self) -> usize {
        self.paths.len()
    }

    /// Whether no feature was drawn.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
}

/// Aspect-fit a projected bbox `(u0, u1, v0, v1)` into the plot pixel ranges,
/// returning the centred `((x_dom_min, x_dom_max), (y_dom_min, y_dom_max))` two
/// [`Scale::Linear`] domains that, mapped through `x_range` / `y_range`, give an
/// EQUAL px-per-unit `k` on both axes (so the map is aspect-correct) and centre
/// the data in the plot rect. `y_range` is `(bottom, top)` — inverted — so
/// north (larger `v`) maps up. Degenerate spans are floored to avoid div-by-0.
pub(super) fn aspect_fit_domains(
    bbox: (f64, f64, f64, f64),
    x_range: (f64, f64),
    y_range: (f64, f64),
) -> ((f64, f64), (f64, f64)) {
    let (u0, u1, v0, v1) = bbox;
    let du = (u1 - u0).max(1e-9);
    let dv = (v1 - v0).max(1e-9);
    let wp = (x_range.1 - x_range.0).abs().max(1e-9);
    let hp = (y_range.0 - y_range.1).abs().max(1e-9);
    // Equal px-per-unit — the smaller of the two axis fits centres the map.
    let k = (wp / du).min(hp / dv);
    let span_x = wp / k;
    let span_y = hp / k;
    let ucx = (u0 + u1) / 2.0;
    let vcx = (v0 + v1) / 2.0;
    (
        (ucx - span_x / 2.0, ucx + span_x / 2.0),
        (vcx - span_y / 2.0, vcx + span_y / 2.0),
    )
}

/// Build the numeric-fill → colour ramp under [`Channel::Fill`] for a geo
/// choropleth (`fill: <numeric col>`). As in [`super::CellRenderer::augment_scales`],
/// a Utf8/absent fill reads as `None` and keeps the categorical colour path, and
/// a numeric fill REPLACES the inferred Linear with a [`Scale::Sequential`];
/// unlike the cell's, this one is anchored `[0, max]` when `min >= 0`, else
/// `[min, max]`.
fn build_geo_fill_ramp(
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scheme: SequentialScheme,
    colour_scale: ColourScale,
) {
    let Some(fill_col) = channel_map.get(Channel::Fill) else {
        return;
    };
    let Some(vals) = column_as_f64(batch, fill_col) else {
        return; // Utf8 fill → categorical colour path, untouched.
    };
    if let Some(ramp) = number_ramp_for(
        colour_scale,
        &vals,
        scheme.stops(),
        scales.get(Channel::Fill),
    ) {
        scales.insert(Channel::Fill, ramp);
        return;
    }
    let lo = vals.iter().flatten().cloned().fold(f64::INFINITY, f64::min);
    let hi = vals
        .iter()
        .flatten()
        .cloned()
        .fold(f64::NEG_INFINITY, f64::max);
    if !(lo.is_finite() && hi.is_finite()) {
        return;
    }
    let (d0, d1) = if lo >= 0.0 { (0.0, hi) } else { (lo, hi) };
    scales.insert(
        Channel::Fill,
        Scale::Sequential {
            domain_min: d0,
            domain_max: d1,
            stops: scheme.stops(),
        },
    );
}

/// What of a GeoJSON geometry is drawn, in degrees of longitude and latitude.
#[derive(Default)]
struct Geometry {
    rings: Vec<Vec<(f64, f64)>>,
    points: Vec<(f64, f64)>,
}

/// Parse one GeoJSON geometry string. A `Polygon` yields its rings; a
/// `MultiPolygon` yields its polygons' rings flattened, drawn into one feature
/// [`BezPath`]; a `Point` and a `MultiPoint` yield their places; a
/// `Feature` is unwrapped to its geometry. A line and malformed JSON
/// are not drawn.
fn parse_geojson(text: &str) -> Geometry {
    let mut found = Geometry::default();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return found;
    };
    let mut geom = &value;
    if geom.get("type").and_then(|t| t.as_str()) == Some("Feature") {
        match geom.get("geometry") {
            Some(g) => geom = g,
            None => return found,
        }
    }
    let ty = geom.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let Some(coords) = geom.get("coordinates") else {
        return found;
    };
    let rings = &mut found.rings;
    match ty {
        "Polygon" => collect_polygon_rings(coords, rings),
        "MultiPolygon" => {
            if let Some(polys) = coords.as_array() {
                for poly in polys {
                    collect_polygon_rings(poly, rings);
                }
            }
        }
        "Point" => found.points.extend(position(coords)),
        "MultiPoint" => {
            let places = coords.as_array().into_iter().flatten();
            found.points.extend(places.filter_map(position));
        }
        _ => {}
    }
    found
}

/// One GeoJSON position as `(lon, lat)`.
fn position(written: &serde_json::Value) -> Option<(f64, f64)> {
    let pair = written.as_array()?;
    Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
}

/// Append each ring of a GeoJSON Polygon `coordinates` (an array of rings, each
/// an array of `[lon, lat]` positions) to `out`. Rings with fewer than 2 points
/// are dropped.
fn collect_polygon_rings(coords: &serde_json::Value, out: &mut Vec<Vec<(f64, f64)>>) {
    let Some(ring_arr) = coords.as_array() else {
        return;
    };
    for ring in ring_arr {
        let Some(points) = ring.as_array() else {
            continue;
        };
        let mut r = Vec::with_capacity(points.len());
        r.extend(points.iter().filter_map(position));
        if r.len() >= 2 {
            out.push(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Array, Float64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use brightfield_spec::ast::Component;
    use brightfield_spec::vocab::MarkKind;
    use brightfield_spec::{parse_spec, Format};
    use peniko::Color;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{infer_scales, ColourScale, Scale, ScaleSet, SequentialScheme};

    use super::super::dot::DotRenderer;
    use super::super::{count_scene_paths, parse_colour_literal, parse_css_hex};
    use super::{build_geo_fill_ramp, parse_geojson, GeoFeatures, GeoRenderer, MarkRenderer};
    use kurbo::{BezPath, Shape as _};

    /// A one-square-polygon batch, optionally with a numeric `rate` fill column.
    fn geo_batch(geoms: Vec<&str>, fill: Option<Vec<f64>>) -> RecordBatch {
        let mut fields = vec![Field::new("geom", DataType::Utf8, true)];
        let mut cols: Vec<Arc<dyn Array>> = vec![Arc::new(StringArray::from(geoms))];
        if let Some(f) = fill {
            fields.push(Field::new("rate", DataType::Float64, true));
            cols.push(Arc::new(Float64Array::from(f)));
        }
        RecordBatch::try_new(Arc::new(Schema::new(fields)), cols).unwrap()
    }

    const SQUARE: &str =
        r#"{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}"#;

    /// **A point inside a drawn shape hits its row, and a point outside every
    /// shape, or in a shape's hole, hits none.** Two squares side by side, the
    /// second with a hole wound the other way, as GeoJSON winds one: a point in
    /// each solid part is that row.
    #[test]
    fn a_point_inside_a_drawn_shape_hits_its_row() {
        const HOLED: &str = r#"{"type":"Polygon","coordinates":[[[20,0],[30,0],[30,10],[20,10],[20,0]],[[24,4],[24,6],[26,6],[26,4],[24,4]]]}"#;
        let batch = geo_batch(vec![SQUARE, HOLED], None);
        let cm = ChannelMap::new();
        let (x_range, y_range) = ((0.0, 600.0), (400.0, 0.0));
        let mut scales = infer_scales(&batch, &cm, x_range, y_range);
        GeoRenderer::default().augment_scales(&mut scales, &batch, &cm, x_range, y_range);
        let features = GeoFeatures::of(&batch, &cm, &scales);
        assert_eq!(features.len(), 2);
        let px = |lon: f64, lat: f64| {
            kurbo::Point::new(
                scales.get(Channel::X).unwrap().map_f64(lon),
                scales.get(Channel::Y).unwrap().map_f64(lat),
            )
        };
        assert_eq!(features.geo_feature_at(px(5.0, 5.0)), Some(0));
        assert_eq!(features.geo_feature_at(px(22.0, 5.0)), Some(1));
        assert_eq!(features.geo_feature_at(px(25.0, 5.0)), None, "the hole");
        assert_eq!(features.geo_feature_at(px(15.0, 5.0)), None, "between");

        // `dx` moves the shapes drawn, and what a click lands on with them.
        let mut moved = cm;
        moved.set_style(brightfield_spec::layout::MarkStyle {
            dx: px(10.0, 0.0).x - px(0.0, 0.0).x,
            ..Default::default()
        });
        let features = GeoFeatures::of(&batch, &moved, &scales);
        assert_eq!(features.geo_feature_at(px(5.0, 5.0)), None);
        assert_eq!(features.geo_feature_at(px(15.0, 5.0)), Some(0));
    }

    /// A shape that `select` leaves out is under no pointer, and where two overlap
    /// the one `sort` and `reverse` draw on top is hit. Both readers of a map's
    /// shapes find the same rows in the same order.
    #[test]
    fn the_shapes_hit_are_the_ones_drawn_in_the_order_they_are_drawn() {
        const OVER: &str =
            r#"{"type":"Polygon","coordinates":[[[5,0],[15,0],[15,10],[5,10],[5,0]]]}"#;
        let batch = geo_batch(vec![SQUARE, OVER, SQUARE], Some(vec![2.0, 3.0, 1.0]));
        for (options, drawn, over) in [
            ("", vec![0, 1, 2], Some(2)),
            ("reverse: true,", vec![2, 1, 0], Some(0)),
            ("sort: rate,", vec![2, 0, 1], Some(1)),
            ("sort: rate, reverse: true,", vec![1, 0, 2], Some(2)),
            ("select: first,", vec![0], Some(0)),
            ("select: last,", vec![2], Some(2)),
            ("select: first, reverse: true,", vec![2], Some(2)),
        ] {
            let text = format!("plot:\n- {{ mark: geo, {options} data: {{ from: t }} }}\n");
            let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
            let Some(Component::Plot(plot)) = &spec.root else {
                panic!("a plot");
            };
            let Component::Mark(mark) = &plot.items[0] else {
                panic!("a mark");
            };
            let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
            let (x_range, y_range) = ((0.0, 600.0), (400.0, 0.0));
            let mut scales = infer_scales(&batch, &map, x_range, y_range);
            GeoRenderer::default().augment_scales(&mut scales, &batch, &map, x_range, y_range);
            let at = kurbo::Point::new(
                scales.get(Channel::X).expect("x").map_f64(7.0),
                scales.get(Channel::Y).expect("y").map_f64(5.0),
            );
            let found = GeoFeatures::of(&batch, &map, &scales);
            let rows: Vec<usize> = found.paths.iter().map(|(row, _)| *row).collect();
            assert_eq!(rows, drawn, "{options}");
            assert_eq!(found.geo_feature_at(at), over, "{options}");
            let listed = super::super::elements(MarkKind::Geo, &batch, &map, &scales);
            let listed: Vec<usize> = listed.iter().map(|element| element.row).collect();
            assert_eq!(listed, drawn, "{options}");
        }
    }

    #[test]
    fn augment_scales_aspect_fits_and_suppresses_frame() {
        let batch = geo_batch(vec![SQUARE], None);
        let cm = ChannelMap::new(); // basemap — no fill channel
        let renderer = GeoRenderer::default();
        let (x_range, y_range) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, x_range, y_range);
        renderer.augment_scales(&mut scales, &batch, &cm, x_range, y_range);

        // augment_scales CREATES the x/y linear scales (no inferable column).
        let (
            Some(Scale::Linear {
                domain_min: xd0,
                domain_max: xd1,
                range_start: xr0,
                range_end: xr1,
                ..
            }),
            Some(Scale::Linear {
                domain_min: yd0,
                domain_max: yd1,
                range_start: yr0,
                range_end: yr1,
                ..
            }),
        ) = (scales.get(Channel::X), scales.get(Channel::Y))
        else {
            panic!("geo augment_scales must synthesize linear x/y scales");
        };
        // Equal px-per-unit on both axes (aspect-correct): |slope_x| == |slope_y|.
        let slope_x = (xr1 - xr0) / (xd1 - xd0);
        let slope_y = (yr1 - yr0) / (yd1 - yd0);
        assert!(
            (slope_x.abs() - slope_y.abs()).abs() < 1e-6,
            "equal px-per-unit: |{slope_x}| vs |{slope_y}|"
        );
        // Centred: the data centroid (5, 5) maps to the plot-rect centre.
        let cx = scales.get(Channel::X).unwrap().map_f64(5.0);
        let cy = scales.get(Channel::Y).unwrap().map_f64(5.0);
        assert!(
            (cx - (x_range.0 + x_range.1) / 2.0).abs() < 1e-6,
            "x centred: {cx}"
        );
        assert!(
            (cy - (y_range.0 + y_range.1) / 2.0).abs() < 1e-6,
            "y centred: {cy}"
        );

        // Geo suppresses the cartesian frame.
        assert!(renderer.suppresses_frame(&cm), "geo drops grid + axes");

        // A basemap (no fill) strokes each feature — non-empty scene.
        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert!(
            count_scene_paths(&scene) > 0,
            "basemap strokes the polygon outline"
        );
    }

    #[test]
    fn choropleth_builds_sequential_fill_ramp() {
        let batch = geo_batch(vec![SQUARE, SQUARE], Some(vec![2.0, 8.0]));
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "rate".to_string());
        let renderer = GeoRenderer::default();
        let (x_range, y_range) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, x_range, y_range);
        renderer.augment_scales(&mut scales, &batch, &cm, x_range, y_range);

        // A numeric fill builds a Sequential ramp anchored [0, max] (min >= 0).
        match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                ..
            }) => {
                assert_eq!(*domain_min, 0.0);
                assert_eq!(*domain_max, 8.0);
            }
            other => panic!("expected a Sequential fill ramp, got {other:?}"),
        }
        // Render fills the features (does not early-return).
        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert!(
            count_scene_paths(&scene) > 0,
            "choropleth fills the features"
        );
    }

    /// A place is a circle of the mark's `r`, three pixels unless it says, and is
    /// under the pointer where it is drawn. A row of several places has a circle
    /// at each.
    #[test]
    fn a_place_is_a_circle_as_large_as_its_r() {
        let places = vec![
            r#"{"type":"Point","coordinates":[0,0]}"#,
            r#"{"type":"MultiPoint","coordinates":[[10,10],[4,8]]}"#,
        ];
        let batch = geo_batch(places, Some(vec![1.0, 4.0]));
        // Each row's circles, as how many and how wide the first is.
        let circles = |map: &ChannelMap| -> Vec<(usize, usize, f64)> {
            let (x_range, y_range) = ((0.0, 400.0), (300.0, 0.0));
            let mut scales = infer_scales(&batch, map, x_range, y_range);
            GeoRenderer::default().augment_scales(&mut scales, &batch, map, x_range, y_range);
            let found = GeoFeatures::of(&batch, map, &scales);
            let at = kurbo::Point::new(
                scales.get(Channel::X).expect("x").map_f64(10.0),
                scales.get(Channel::Y).expect("y").map_f64(10.0),
            );
            assert_eq!(found.geo_feature_at(at), Some(1));
            let size = |path: &BezPath| {
                let first = path.elements().iter().skip(1);
                let first = first.take_while(|part| !matches!(part, kurbo::PathEl::MoveTo(_)));
                let start = path.elements()[..1].iter().chain(first).copied();
                start.collect::<BezPath>().bounding_box().width().round()
            };
            let starts = |path: &BezPath| {
                let parts = path.elements().iter();
                parts
                    .filter(|p| matches!(p, kurbo::PathEl::MoveTo(_)))
                    .count()
            };
            let paths = found.paths.iter();
            paths
                .map(|(row, path)| (*row, starts(path), size(path)))
                .collect()
        };
        let mut map = ChannelMap::new();
        assert_eq!(circles(&map), [(0, 1, 6.0), (1, 2, 6.0)]);
        map.insert_literal(Channel::R, 8.0);
        assert_eq!(circles(&map), [(0, 1, 16.0), (1, 2, 16.0)]);
        // By a column, an area for each value, and the largest is drawn first.
        let mut map = ChannelMap::new();
        map.insert(Channel::R, "rate".to_string());
        let sized = circles(&map);
        assert_eq!([sized[0].0, sized[1].0], [1, 0]);
        assert!(sized[0].2 > 1.5 * sized[1].2, "{sized:?}");
    }

    #[test]
    fn geo_multipolygon_and_malformed_geojson_are_handled() {
        // MultiPolygon parses to multiple rings; malformed / non-polygon yields
        // an empty ring set (the feature draws nothing, no panic).
        let multi = r#"{"type":"MultiPolygon","coordinates":[[[[0,0],[1,0],[1,1],[0,0]]],[[[2,2],[3,2],[3,3],[2,2]]]]}"#;
        assert_eq!(parse_geojson(multi).rings.len(), 2, "two sub-polygon rings");
        assert!(parse_geojson("not json").rings.is_empty());
        assert!(
            parse_geojson(r#"{"type":"LineString","coordinates":[[0,0],[1,1]]}"#)
                .rings
                .is_empty(),
            "a line is not drawn"
        );
        // A Feature is unwrapped to its geometry.
        let feature = r#"{"type":"Feature","geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]},"properties":{}}"#;
        assert_eq!(parse_geojson(feature).rings.len(), 1);
    }

    /// A one-row-per-point batch of `longitude` / `latitude`.
    fn lon_lat_batch(points: &[(f64, f64)]) -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("longitude", DataType::Float64, false),
            Field::new("latitude", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(
                    points.iter().map(|p| p.0).collect::<Vec<_>>(),
                )),
                Arc::new(Float64Array::from(
                    points.iter().map(|p| p.1).collect::<Vec<_>>(),
                )),
            ],
        )
        .unwrap()
    }

    /// The `(x_min, x_max, y_min, y_max)` pixel bounds of every point a
    /// scene's paths pass through.
    fn scene_pixel_bounds(scene: &Scene) -> (f64, f64, f64, f64) {
        scene
            .encoding()
            .path_data
            .chunks_exact(2)
            .map(|pair| {
                (
                    f64::from(f32::from_bits(pair[0])),
                    f64::from(f32::from_bits(pair[1])),
                )
            })
            .fold(
                (
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                ),
                |(x0, x1, y0, y1), (x, y)| (x0.min(x), x1.max(x), y0.min(y), y1.max(y)),
            )
    }

    /// A `geo` layer on a plot that names no projection draws in the plot's
    /// own x and y scales, longitude on x and latitude on y, so a point at
    /// London lands inside a rectangle drawn around London. Under
    /// `xDomain: Fixed` the backdrop leaves x to the point layer, and the
    /// unfixed y is the point layer's too: a backdrop sets no extent.
    #[test]
    fn geo_under_a_cartesian_plot_shares_its_scales() {
        use crate::channel::MarkProjection;
        use brightfield_spec::layout::FixedDomains;

        let dots = lon_lat_batch(&[(-0.1, 51.5), (0.5, 52.0)]);
        let mut dot_cm = ChannelMap::new();
        dot_cm.insert(Channel::X, "longitude".to_string());
        dot_cm.insert(Channel::Y, "latitude".to_string());
        let rectangle =
            r#"{"type":"Polygon","coordinates":[[[-2,50],[2,50],[2,53],[-2,53],[-2,50]]]}"#;
        let geo = geo_batch(vec![rectangle], None);
        let mut geo_cm = ChannelMap::new();
        geo_cm.set_projection(MarkProjection::of_resolved(MarkKind::Geo, None));
        geo_cm.set_beside_cartesian_layers(true);
        geo_cm.set_fixed_domains(FixedDomains {
            x: true,
            y: false,
            colour: false,
            ..FixedDomains::default()
        });

        let (x_range, y_range) = ((40.0, 600.0), (450.0, 20.0));
        let dot_alone = infer_scales(&dots, &dot_cm, x_range, y_range);

        // The backdrop is the first layer, as the scene builders order it.
        let mut scales = crate::scale::infer_scales_multi(
            &[(&geo, &geo_cm), (&dots, &dot_cm)],
            x_range,
            y_range,
        );
        GeoRenderer::default().augment_scales(&mut scales, &geo, &geo_cm, x_range, y_range);
        DotRenderer::default().augment_scales(&mut scales, &dots, &dot_cm, x_range, y_range);

        assert_eq!(
            format!("{:?}", scales.get(Channel::X)),
            format!("{:?}", dot_alone.get(Channel::X)),
            "a fixed x is the point layer's alone"
        );
        let Some(Scale::Linear {
            domain_min,
            domain_max,
            ..
        }) = scales.get(Channel::Y)
        else {
            panic!("a linear y scale");
        };
        let dot_y = match dot_alone.get(Channel::Y) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                ..
            }) => (*domain_min, *domain_max),
            other => panic!("a linear y scale: {other:?}"),
        };
        assert_eq!(
            (*domain_min, *domain_max),
            dot_y,
            "an unfixed y is the point layer's too: the backdrop sets no extent"
        );

        let px = scales.get(Channel::X).unwrap().map_f64(-0.1);
        let py = scales.get(Channel::Y).unwrap().map_f64(51.5);
        let mut scene = Scene::new();
        GeoRenderer::default().render(&mut scene, &geo, &geo_cm, &scales, None);
        let (x0, x1, y0, y1) = scene_pixel_bounds(&scene);
        assert!(
            (x0..=x1).contains(&px) && (y0..=y1).contains(&py),
            "the point ({px}, {py}) lies inside the rectangle's pixels \
             x {x0}..{x1}, y {y0}..{y1}"
        );
    }

    /// A `geo` layer with a constant `fill:` fills each shape in that colour, and
    /// a constant `stroke:` outlines it over the fill at the mark's
    /// `strokeWidth:`: the countries behind a map, filled in a quiet wash with
    /// their borders in the page's colour.
    #[test]
    fn a_geo_fill_and_stroke_colour_fill_then_outline_each_shape() {
        use crate::channel::MarkProjection;
        let fill = parse_css_hex("#7f7a7530").expect("a hex colour");
        let border = parse_css_hex("#fcfcfb").expect("a hex colour");
        let word = |c: Color| {
            let rgba = c.premultiply().to_rgba8();
            u32::from_le_bytes([rgba.r, rgba.g, rgba.b, rgba.a])
        };
        let batch = geo_batch(vec![SQUARE], None);
        let mut cm = ChannelMap::new();
        cm.set_projection(MarkProjection::of_resolved(MarkKind::Geo, None));
        cm.insert_colour(Channel::Fill, fill);
        let (x_range, y_range) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = ScaleSet::new();
        GeoRenderer::default().augment_scales(&mut scales, &batch, &cm, x_range, y_range);

        let mut filled = Scene::new();
        GeoRenderer::default().render(&mut filled, &batch, &cm, &scales, None);
        let words: Vec<u32> = filled.encoding().draw_data.clone();
        assert_eq!(
            words,
            [word(fill)],
            "one shape, filled in the constant and not outlined in the basemap ink"
        );

        cm.insert_colour(Channel::Stroke, border);
        cm.set_stroke_width(0.5);
        let mut outlined = Scene::new();
        GeoRenderer::default().render(&mut outlined, &batch, &cm, &scales, None);
        assert_eq!(
            outlined.encoding().draw_data,
            [word(fill), word(border)],
            "the fill, then the outline over it"
        );
        assert!(
            outlined
                .encoding()
                .styles
                .iter()
                .any(|style| (style.line_width - 0.5).abs() < 1e-6),
            "the outline is drawn at the width the mark wrote"
        );
    }

    /// `stroke: var(--plot-background)`, Observable Plot's own name for the page
    /// behind the plot, strokes in the chart surface of the theme drawn: the
    /// light surface in light and the dark surface in dark.
    #[test]
    fn a_stroke_of_the_plot_background_takes_the_themes_surface() {
        use crate::channel::MarkProjection;
        use brightfield_spec::ast::{Mark, SpecValue, ValueOrParamRef};
        use brightfield_spec::vocab::ImplStatus;
        let word = |c: Color| {
            let rgba = c.premultiply().to_rgba8();
            u32::from_le_bytes([rgba.r, rgba.g, rgba.b, rgba.a])
        };
        let mut mark = Mark {
            kind: MarkKind::Geo,
            status: ImplStatus::Implemented,
            data: None,
            options: Default::default(),
        };
        for (key, value) in [("fill", "#7f7a7530"), ("stroke", "var(--plot-background)")] {
            mark.options.insert(
                key.to_string(),
                ValueOrParamRef::Value(SpecValue::String(value.to_string())),
            );
        }
        let mut cm = ChannelMap::from_mark(&mark);
        cm.set_projection(MarkProjection::of_resolved(MarkKind::Geo, None));
        let batch = geo_batch(vec![SQUARE], None);
        let (x_range, y_range) = ((40.0, 600.0), (450.0, 20.0));
        for ink in [crate::ink::ChartInk::LIGHT, crate::ink::ChartInk::DARK] {
            let mut scales = ScaleSet::in_ink(ink);
            GeoRenderer::default().augment_scales(&mut scales, &batch, &cm, x_range, y_range);
            let mut scene = Scene::new();
            GeoRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
            let words = scene.encoding().draw_data.clone();
            assert_eq!(
                words.last().copied(),
                Some(word(ink.background)),
                "the outline is this theme's surface: {words:?}"
            );
        }
    }

    /// A constant fill that paints nothing (`none`, `transparent`) is no fill:
    /// the shapes draw as a basemap outline, as they do with no fill at all.
    #[test]
    fn a_geo_fill_of_none_draws_the_basemap_outline() {
        use crate::channel::MarkProjection;
        let word = |c: Color| {
            let rgba = c.premultiply().to_rgba8();
            u32::from_le_bytes([rgba.r, rgba.g, rgba.b, rgba.a])
        };
        let batch = geo_batch(vec![SQUARE], None);
        let (x_range, y_range) = ((40.0, 600.0), (450.0, 20.0));
        for none in ["none", "transparent"] {
            let mut cm = ChannelMap::new();
            cm.set_projection(MarkProjection::of_resolved(MarkKind::Geo, None));
            cm.insert_colour(
                Channel::Fill,
                parse_colour_literal(none).expect("a keyword"),
            );
            let mut scales = ScaleSet::new();
            GeoRenderer::default().augment_scales(&mut scales, &batch, &cm, x_range, y_range);
            let mut scene = Scene::new();
            GeoRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
            assert_eq!(
                scene.encoding().draw_data,
                [word(scales.ink().geo_stroke)],
                "`fill: {none}` outlines the shape in the basemap ink"
            );
        }
    }

    /// A mark that binds one axis only (a rule at a longitude) on a geo-only
    /// map keeps its extent: the geometry's box is joined to the domain on
    /// that axis before the fit, not put in its place.
    #[test]
    fn a_geo_fit_keeps_a_one_axis_marks_extent() {
        use crate::channel::MarkProjection;
        let batch = geo_batch(vec![SQUARE], None);
        let mut cm = ChannelMap::new();
        cm.set_projection(MarkProjection::of_resolved(MarkKind::Geo, None));
        let (x_range, y_range) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: -50.0,
                domain_max: -40.0,
                range_start: x_range.0,
                range_end: x_range.1,
                tuning: Default::default(),
            },
        );
        GeoRenderer::default().augment_scales(&mut scales, &batch, &cm, x_range, y_range);
        let Some(Scale::Linear {
            domain_min,
            domain_max,
            ..
        }) = scales.get(Channel::X)
        else {
            panic!("a linear x scale");
        };
        assert!(
            *domain_min <= -50.0 + 1e-9 && *domain_max >= 10.0 - 1e-9,
            "x {domain_min}..{domain_max} holds the rule and the square"
        );
    }

    /// **A geo mark filled by a `DECIMAL` column builds the ramp its `DOUBLE`
    /// twin does**, rather than falling back to the flat default fill.
    #[test]
    fn a_decimal_geo_fill_builds_the_ramp_its_double_twin_does() {
        let batch = crate::scale::decimal_twin_batch();
        let ramp = |col: &str| {
            let mut cm = ChannelMap::new();
            cm.insert(Channel::Fill, col.to_string());
            let mut scales = ScaleSet::new();
            build_geo_fill_ramp(
                &mut scales,
                &batch,
                &cm,
                SequentialScheme::Viridis,
                ColourScale::Linear,
            );
            match scales.get(Channel::Fill) {
                Some(Scale::Sequential {
                    domain_min,
                    domain_max,
                    ..
                }) => (*domain_min, *domain_max),
                other => panic!("{col}: expected a sequential fill ramp, got {other:?}"),
            }
        };
        assert_eq!(ramp("f"), (-0.5, 999.99), "fixture check");
        assert_eq!(ramp("d"), ramp("f"));
    }

    #[test]
    fn geo_features_skip_filtered_out_rows_and_preserve_original_row_indices() {
        use super::DEFAULT_GEOMETRY_COLUMN;
        use arrow::array::{BooleanArray, StringArray};
        let left_sq = r#"{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}"#;
        let right_sq =
            r#"{"type":"Polygon","coordinates":[[[20,0],[30,0],[30,10],[20,10],[20,0]]]}"#;
        let schema = Arc::new(Schema::new(vec![
            Field::new(DEFAULT_GEOMETRY_COLUMN, DataType::Utf8, false),
            Field::new("keep", DataType::Boolean, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec![left_sq, right_sq])),
                Arc::new(BooleanArray::from(vec![false, true])),
            ],
        )
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.set_projection(crate::channel::MarkProjection::PlateCarree);
        cm.set_filter_column("keep".to_string());
        let mut scales = ScaleSet::new();
        GeoRenderer::default().augment_scales(&mut scales, &batch, &cm, (0.0, 300.0), (100.0, 0.0));
        let features = GeoFeatures::of(&batch, &cm, &scales);
        let xs = scales.get(Channel::X).expect("x scale");
        let ys = scales.get(Channel::Y).expect("y scale");
        let left_centre = kurbo::Point::new(xs.map_f64(5.0), ys.map_f64(5.0));
        let right_centre = kurbo::Point::new(xs.map_f64(25.0), ys.map_f64(5.0));
        assert_eq!(
            features.geo_feature_at(left_centre),
            None,
            "filtered-out polygon must not be hit"
        );
        assert_eq!(
            features.geo_feature_at(right_centre),
            Some(1),
            "kept polygon retains its original row index"
        );

        let mut missing_cm = cm;
        missing_cm.set_filter_column("nonexistent".to_string());
        let missing = GeoFeatures::of(&batch, &missing_cm, &scales);
        assert_eq!(missing.geo_feature_at(right_centre), None);
    }
}

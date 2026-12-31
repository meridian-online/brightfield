//! Idle flow-direction dots and optional ambient vector field for the Protocol
//! canvas.
//!
//! Both layers sit outside the cached Vello node texture so the node scene is
//! never re-encoded per frame:
//!
//! - [`edge_dots_at_time`] samples one dot per routed edge strictly along the
//!   drawn line, bends included, travelling in the direction data flows.
//! - [`ambient_field_segments`] evaluates the curl of a layered sinusoidal
//!   scalar potential on a regular viewport grid, yielding batched arrow
//!   segments painted behind the graph when the ambient-field preference is on.
//!
//! Neither layer owns window focus, OS reduced-motion state, or repaint
//! scheduling: the shell checks those and calls into these pure helpers.

use brightfield_protocol::layout::{EdgeRoute, Flow, Layout};

use super::Emphasis;

/// The radius an edge turns its corners at, in layout points.
pub const EDGE_BEND_RADIUS: f64 = 6.0;

/// How many straight pieces a flow dot's track cuts one bend into. At
/// [`EDGE_BEND_RADIUS`] that keeps the track within a tenth of a point of the
/// drawn curve.
const BEND_PIECES: usize = 6;

/// Dot radius in logical points at full (`1.0`) graph scale.
pub const EDGE_DOT_RADIUS: f32 = 2.2;

/// Minimum scaled dot radius in logical points when the graph is fitted down.
const EDGE_DOT_MIN_RADIUS: f32 = 1.4;

/// Minimum edge length in screen points before a flow dot is drawn on it.
const EDGE_DOT_MIN_SCREEN_LENGTH: f64 = 8.0;

/// Nominal flow-dot speed in layout points per second along medium/long edges.
const EDGE_DOT_SPEED_PTS_PER_SEC: f64 = 55.0;

/// Minimum full-edge travel cycle in seconds so short adjacent-rank edges stay
/// calm rather than strobing.
const EDGE_DOT_MIN_PERIOD_SECS: f64 = 2.2;

/// Maximum full-edge travel cycle in seconds so very long edges still read as
/// moving at a glance.
const EDGE_DOT_MAX_PERIOD_SECS: f64 = 5.5;

/// Normalised fade-in window at the start of an edge (`[0, FADE_IN]`).
const EDGE_DOT_FADE_IN: f64 = 0.08;

/// Normalised fade-out start near the target arrowhead (`[FADE_OUT, 1]`).
const EDGE_DOT_FADE_OUT: f64 = 0.90;

/// Logical grid spacing in points for the ambient background vector field.
pub const AMBIENT_SPACING: f32 = 45.0;

/// Maximum shaft length in logical points at full curl speed.
pub const AMBIENT_MAX_LENGTH: f32 = 22.0;

/// Maximum arrowhead leg length in logical points.
pub const AMBIENT_HEAD_SIZE: f32 = 2.0;

/// Stroke width in logical points for ambient vector field marks.
pub const AMBIENT_LINE_WIDTH: f32 = 1.1;

/// Fixed seed timestamp in milliseconds used when drawing a static ambient
/// field snapshot (for example while Reduce motion is active).
pub const AMBIENT_STATIC_TIME_MS: f64 = 50_000.0;

/// Reference curl speed that maps to [`AMBIENT_MAX_LENGTH`].
const AMBIENT_MAX_SPEED: f64 = 1.5;

/// Curl speed threshold below which arrowheads fade out to dots.
const AMBIENT_HEAD_FADE_SPEED: f64 = 0.35;

/// Curl speed threshold below which angle updates damp down to avoid flipping
/// through calm zones.
const AMBIENT_ANGLE_STABLE_SPEED: f64 = 0.4;

/// Opacity applied to the ambient vector field strokes so they stay subtle
/// behind node cards and edges in each theme.
#[must_use]
pub const fn ambient_field_opacity(dark: bool) -> f32 {
    if dark {
        0.16
    } else {
        0.18
    }
}

/// Radius of a flow dot in logical screen points at graph `scale`.
#[must_use]
pub fn edge_dot_radius(scale: f32) -> f32 {
    (EDGE_DOT_RADIUS * scale).clamp(EDGE_DOT_MIN_RADIUS, EDGE_DOT_RADIUS)
}

/// Expand `points` into the exact orthogonal polyline vertices drawn for `flow`.
///
/// Horizontal flow runs each row-changing hop H-V-H (out to the rounded
/// midpoint, across to the next row, in); vertical flow transposes to V-H-V.
/// These are the corners before they are rounded: [`bends`] says where the drawn
/// line leaves and rejoins them.
#[must_use]
pub fn orthogonal_polyline(points: &[(f64, f64)], flow: Flow) -> Vec<(f64, f64)> {
    let Some(&(x0, y0)) = points.first() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(points.len() * 3);
    out.push((x0, y0));
    let mut prev = (x0, y0);
    for &(x, y) in &points[1..] {
        match flow {
            Flow::Horizontal => {
                if (y - prev.1).abs() < 0.5 {
                    out.push((x, y));
                } else {
                    let mid_x = ((prev.0 + x) / 2.0).round();
                    out.push((mid_x, prev.1));
                    out.push((mid_x, y));
                    out.push((x, y));
                }
            }
            Flow::Vertical => {
                if (x - prev.0).abs() < 0.5 {
                    out.push((x, y));
                } else {
                    let mid_y = ((prev.1 + y) / 2.0).round();
                    out.push((prev.0, mid_y));
                    out.push((x, mid_y));
                    out.push((x, y));
                }
            }
        }
        prev = (x, y);
    }
    out
}

/// One rounded corner of an edge: the line runs straight to `from`, curves
/// round `corner` as a quadratic with that control point, and leaves at `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bend {
    /// Where the curve starts, on the leg into the corner.
    pub from: (f64, f64),
    /// The square corner the curve cuts.
    pub corner: (f64, f64),
    /// Where the curve ends, on the leg out of the corner.
    pub to: (f64, f64),
}

/// The rounded corners of `polyline` at `radius`, in order. A leg shorter than
/// two radii gives each of its corners half its length, so two bends never
/// overlap and the middle of a leg is always on the drawn line
/// (`the_middle_of_each_leg_stays_on_the_drawn_line`).
#[must_use]
pub fn bends(polyline: &[(f64, f64)], radius: f64) -> Vec<Bend> {
    let toward = |a: (f64, f64), b: (f64, f64), by: f64, len: f64| {
        (a.0 + (b.0 - a.0) * by / len, a.1 + (b.1 - a.1) * by / len)
    };
    polyline
        .windows(3)
        .filter_map(|w| {
            let (a, corner, b) = (w[0], w[1], w[2]);
            let turn = (corner.0 - a.0) * (b.1 - corner.1) - (corner.1 - a.1) * (b.0 - corner.0);
            let into = (corner.0 - a.0).hypot(corner.1 - a.1);
            let out = (b.0 - corner.0).hypot(b.1 - corner.1);
            let r = radius.min(into / 2.0).min(out / 2.0);
            (turn.abs() > 1e-9 && r > 0.0).then(|| Bend {
                from: toward(corner, a, r, into),
                corner,
                to: toward(corner, b, r, out),
            })
        })
        .collect()
}

/// The line an edge is drawn along at full size, as the flow dots walk it:
/// [`orthogonal_polyline`] with each corner replaced by points on its bend.
#[must_use]
pub fn drawn_polyline(points: &[(f64, f64)], flow: Flow) -> Vec<(f64, f64)> {
    let square = orthogonal_polyline(points, flow);
    let mut rounded = bends(&square, EDGE_BEND_RADIUS).into_iter().peekable();
    let mut out = Vec::with_capacity(square.len() * BEND_PIECES);
    for at in square {
        match rounded.next_if(|bend| bend.corner == at) {
            Some(Bend { from, corner, to }) => {
                out.extend((0..=BEND_PIECES).map(|i| {
                    let t = i as f64 / BEND_PIECES as f64;
                    let on = |a: f64, c: f64, b: f64| {
                        (1.0 - t) * (1.0 - t) * a + 2.0 * (1.0 - t) * t * c + t * t * b
                    };
                    (on(from.0, corner.0, to.0), on(from.1, corner.1, to.1))
                }));
            }
            None => out.push(at),
        }
    }
    out
}

/// Total Euclidean length of `polyline`.
#[must_use]
pub fn polyline_length(polyline: &[(f64, f64)]) -> f64 {
    polyline
        .windows(2)
        .map(|seg| {
            let dx = seg[1].0 - seg[0].0;
            let dy = seg[1].1 - seg[0].1;
            dx.hypot(dy)
        })
        .sum()
}

/// Sample the point at arc-length `distance` along `polyline` from start to end,
/// clamped to `[0, total_length]`.
#[must_use]
pub fn sample_polyline(polyline: &[(f64, f64)], distance: f64) -> Option<(f64, f64)> {
    let &first = polyline.first()?;
    if polyline.len() == 1 || distance <= 0.0 {
        return Some(first);
    }
    let mut remaining = distance;
    for seg in polyline.windows(2) {
        let (ax, ay) = seg[0];
        let (bx, by) = seg[1];
        let len = (bx - ax).hypot(by - ay);
        if len <= f64::EPSILON {
            continue;
        }
        if remaining <= len {
            let frac = remaining / len;
            return Some((ax + (bx - ax) * frac, ay + (by - ay) * frac));
        }
        remaining -= len;
    }
    polyline.last().copied()
}

/// Deterministic base phase in `[0.18, 0.82]` keyed by an edge's endpoints so
/// sibling edges move organically and every edge shows a mid-flight dot at `t = 0`.
#[must_use]
pub fn edge_phase_offset(from: &str, to: &str) -> f64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut h = OFFSET_BASIS;
    for b in from.as_bytes().iter().chain([&0xff]).chain(to.as_bytes()) {
        h ^= u64::from(*b);
        h = h.wrapping_mul(PRIME);
    }
    let unit = (h & 0xffff) as f64 / 65_535.0;
    0.18 + unit * 0.64
}

/// Full travel period in seconds for an edge of `length` layout points.
#[must_use]
pub fn edge_period_secs(length: f64) -> f64 {
    (length / EDGE_DOT_SPEED_PTS_PER_SEC).clamp(EDGE_DOT_MIN_PERIOD_SECS, EDGE_DOT_MAX_PERIOD_SECS)
}

/// Smoothstep alpha envelope in `[0, 1]` that fades dots in leaving the source
/// card and out arriving at the target arrowhead.
#[must_use]
fn edge_dot_envelope(u: f64) -> f32 {
    let smooth = |t: f64| {
        let x = t.clamp(0.0, 1.0);
        (x * x * (3.0 - 2.0 * x)) as f32
    };
    if u < EDGE_DOT_FADE_IN {
        smooth(u / EDGE_DOT_FADE_IN)
    } else if u > EDGE_DOT_FADE_OUT {
        smooth((1.0 - u) / (1.0 - EDGE_DOT_FADE_OUT))
    } else {
        1.0
    }
}

/// One sampled flow dot in layout coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeDot {
    /// Layout x coordinate.
    pub x: f64,
    /// Layout y coordinate.
    pub y: f64,
    /// Effective opacity in `[0, 1]`, including end fades and its edge's own.
    pub alpha: f32,
    /// Whether this dot sits on an edge belonging to the currently picked step.
    pub picked: bool,
    /// Whether this dot's edge is faded, by a filter or by a choice whose path
    /// it is not on.
    pub dimmed: bool,
}

/// Sample one flow dot for a single `route` at `time_secs`, returning `None` if
/// the route is shorter than the minimum visible screen length at `scale`.
/// `faded` is the opacity its edge is drawn at, where that is not full.
#[must_use]
pub fn sample_edge_dot(
    route: &EdgeRoute,
    flow: Flow,
    picked: bool,
    faded: Option<f32>,
    scale: f32,
    time_secs: f64,
) -> Option<EdgeDot> {
    let polyline = drawn_polyline(&route.points, flow);
    let length = polyline_length(&polyline);
    let scale = f64::from(scale.max(0.0));
    if length * scale < EDGE_DOT_MIN_SCREEN_LENGTH {
        return None;
    }
    let t = if time_secs.is_finite() {
        time_secs
    } else {
        0.0
    };
    let period = edge_period_secs(length);
    let phase = edge_phase_offset(&route.from, &route.to);
    let u = (t / period + phase).rem_euclid(1.0);
    let (x, y) = sample_polyline(&polyline, u * length)?;
    Some(EdgeDot {
        x,
        y,
        alpha: edge_dot_envelope(u) * faded.unwrap_or(1.0),
        picked,
        dimmed: faded.is_some(),
    })
}

/// Whether any edge in `layout.lanes` data came along is long enough at `scale`
/// to animate a flow dot, independent of instantaneous endpoint fade-out, viewport clip, or
/// intermediate node-card occlusion.
#[must_use]
pub fn has_animatable_edges(layout: &Layout, emphasis: Emphasis<'_>, scale: f32) -> bool {
    let scale = f64::from(scale.max(0.0));
    layout.lanes.iter().any(|route| {
        let polyline = drawn_polyline(&route.points, layout.flow);
        !emphasis.is_dormant(route)
            && polyline_length(&polyline) * scale >= EDGE_DOT_MIN_SCREEN_LENGTH
    })
}

/// Whether `(x, y)` lies strictly inside any node card's interior in `layout`,
/// so a flow dot on a multi-rank dogleg passing behind an intermediate card is
/// occluded just as Vello hides the edge stroke behind the card.
fn occluded_by_node(layout: &Layout, x: f64, y: f64) -> bool {
    const BORDER_EPS: f64 = 0.5;
    layout.positions.values().any(|r| {
        x > r.x + BORDER_EPS
            && x < r.x + r.width - BORDER_EPS
            && y > r.y + BORDER_EPS
            && y < r.y + r.height - BORDER_EPS
    })
}

/// Sample one flow dot per visible edge in `layout.lanes` at `time_secs`,
/// omitting dots whose position lies strictly inside an intermediate node card
/// and those of dormant edges, since no data came along them.
///
/// Unpicked edges come first and picked-step edges last, matching the draw
/// order of `asset_scene::render_asset_graph_with_marks`.
#[must_use]
pub fn edge_dots_at_time(
    layout: &Layout,
    emphasis: Emphasis<'_>,
    scale: f32,
    time_secs: f64,
) -> Vec<EdgeDot> {
    let mut dots = Vec::with_capacity(layout.lanes.len());
    for on_top in [false, true] {
        for route in layout
            .lanes
            .iter()
            .filter(|r| emphasis.is_picked(r) == on_top && !emphasis.is_dormant(r))
        {
            if let Some(dot) = sample_edge_dot(
                route,
                layout.flow,
                on_top,
                emphasis.edge_fade(route),
                scale,
                time_secs,
            ) {
                if !occluded_by_node(layout, dot.x, dot.y) {
                    dots.push(dot);
                }
            }
        }
    }
    dots
}

// ---------------------------------------------------------------------------
// Ambient background vector field (curl of layered sinusoidal potential)
// ---------------------------------------------------------------------------

/// Layered sinusoidal scalar potential whose curl produces divergence-free wind
/// flow without artificial vortex centres.
fn potential(x: f64, y: f64, t_ms: f64) -> f64 {
    let ts = 0.001;
    let l1 = (x * 0.004 + y * 0.003 + t_ms * ts * 0.3).sin()
        * (y * 0.005 - x * 0.002 + t_ms * ts * 0.25).cos()
        * 200.0;
    let l2 = (x * 0.008 + y * 0.006 + t_ms * ts * 0.6).sin()
        * (y * 0.009 - x * 0.005 + t_ms * ts * 0.45).cos()
        * 60.0;
    let l3 = (x * 0.015 - y * 0.012 + t_ms * ts * 1.0).sin()
        * (x * 0.013 + y * 0.018 + t_ms * ts * 0.8).cos()
        * 15.0;
    let l4 = (x * 0.03 + y * 0.025 + t_ms * ts * 1.4).sin()
        * (y * 0.035 - x * 0.02 + t_ms * ts * 1.1).cos()
        * 4.0;
    l1 + l2 + l3 + l4
}

/// Curl of [`potential`] at `(x, y)` in logical points at `t_ms` milliseconds.
fn flow_field(x: f64, y: f64, t_ms: f64) -> (f64, f64) {
    let eps = 1.0;
    let dp_dy = (potential(x, y + eps, t_ms) - potential(x, y - eps, t_ms)) / (2.0 * eps);
    let dp_dx = (potential(x + eps, y, t_ms) - potential(x - eps, y, t_ms)) / (2.0 * eps);
    (dp_dy, -dp_dx)
}

/// Shortest angular delta in `[-pi, pi]`.
fn angle_delta(from: f64, to: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    let mut d = (to - from) % TAU;
    if d > PI {
        d -= TAU;
    } else if d < -PI {
        d += TAU;
    }
    d
}

/// Persistent per-grid-point angle smoothing state for the ambient vector field.
///
/// Held on the Protocol document across frames so arrows glide through calm
/// zones without abrupt flips, and reset whenever the viewport grid dimensions
/// change or the document swaps.
#[derive(Clone, Debug)]
pub struct AmbientFieldState {
    cols: usize,
    rows: usize,
    smooth_angles: Vec<f64>,
    /// Last animated timestamp in milliseconds, preserved when the window loses
    /// focus so the background freezes calmly in place without jumping.
    pub last_time_ms: f64,
}

impl Default for AmbientFieldState {
    fn default() -> Self {
        Self {
            cols: 0,
            rows: 0,
            smooth_angles: Vec::new(),
            last_time_ms: AMBIENT_STATIC_TIME_MS,
        }
    }
}

impl AmbientFieldState {
    /// Reset smoothed angles and frozen timestamp (for example on document swap).
    pub fn reset(&mut self) {
        self.cols = 0;
        self.rows = 0;
        self.smooth_angles.clear();
        self.last_time_ms = AMBIENT_STATIC_TIME_MS;
    }
}

/// One line segment of the ambient vector field in pane-local logical points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AmbientSegment {
    /// Start point `(x, y)` in logical points relative to the viewport origin.
    pub a: [f32; 2],
    /// End point `(x, y)` in logical points relative to the viewport origin.
    pub b: [f32; 2],
}

/// How [`ambient_field_segments`] evaluates arrow angles on one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmbientFieldMode {
    /// Advance per-grid-point angle smoothing toward the live curl field.
    Animated,
    /// Hold the last smoothed orientation without advancing (used when the
    /// window loses focus or a modal overlay pauses the canvas so arrows stay
    /// steady without snapping).
    Frozen,
    /// Evaluate a deterministic, state-free snapshot from `(x, y, time_ms)`
    /// (used under Reduce motion at [`AMBIENT_STATIC_TIME_MS`]).
    StaticSnapshot,
}

/// Build the ambient vector field line segments for a viewport of `width` by
/// `height` logical points at `time_ms` milliseconds under `mode`.
#[must_use]
pub fn ambient_field_segments(
    state: &mut AmbientFieldState,
    width: f32,
    height: f32,
    time_ms: f64,
    mode: AmbientFieldMode,
) -> Vec<AmbientSegment> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let spacing = f64::from(AMBIENT_SPACING);
    let w = f64::from(width);
    let h = f64::from(height);
    let cols = (w / spacing).ceil().max(1.0) as usize;
    let rows = (h / spacing).ceil().max(1.0) as usize;
    let offset_x = (w - (cols - 1) as f64 * spacing) / 2.0;
    let offset_y = (h - (rows - 1) as f64 * spacing) / 2.0;
    let count = cols.saturating_mul(rows);
    let t_ms = if time_ms.is_finite() {
        time_ms
    } else {
        AMBIENT_STATIC_TIME_MS
    };

    let grid_matches =
        state.cols == cols && state.rows == rows && state.smooth_angles.len() == count;
    if mode == AmbientFieldMode::Animated && !grid_matches {
        state.cols = cols;
        state.rows = rows;
        state.smooth_angles.clear();
        state.smooth_angles.reserve(count);
        for row in 0..rows {
            let y = offset_y + row as f64 * spacing;
            for col in 0..cols {
                let x = offset_x + col as f64 * spacing;
                let (vx, vy) = flow_field(x, y, t_ms);
                state.smooth_angles.push(vy.atan2(vx));
            }
        }
    }
    let use_frozen_angles = mode == AmbientFieldMode::Frozen && grid_matches;

    let mut segments = Vec::with_capacity(count * 3);
    let max_len = f64::from(AMBIENT_MAX_LENGTH);
    let head_max = f64::from(AMBIENT_HEAD_SIZE);

    for row in 0..rows {
        let y = offset_y + row as f64 * spacing;
        for col in 0..cols {
            let x = offset_x + col as f64 * spacing;
            let idx = row * cols + col;
            let (vx, vy) = flow_field(x, y, t_ms);
            let speed = vx.hypot(vy);
            let raw_angle = vy.atan2(vx);

            let angle = match mode {
                AmbientFieldMode::Animated => {
                    let prev = state.smooth_angles[idx];
                    let speed_blend = (speed / AMBIENT_ANGLE_STABLE_SPEED).min(1.0);
                    let lerp = 0.02 + 0.18 * speed_blend;
                    let next = prev + angle_delta(prev, raw_angle) * lerp;
                    state.smooth_angles[idx] = next;
                    next
                }
                AmbientFieldMode::Frozen if use_frozen_angles => state.smooth_angles[idx],
                AmbientFieldMode::Frozen | AmbientFieldMode::StaticSnapshot => raw_angle,
            };

            let speed_norm = (speed / AMBIENT_MAX_SPEED).min(1.0);
            let len = max_len * speed_norm * speed_norm;
            let half_len = len / 2.0;
            let (sin, cos) = angle.sin_cos();

            let x1 = x - half_len * cos;
            let y1 = y - half_len * sin;
            let x2 = x + half_len * cos;
            let y2 = y + half_len * sin;

            segments.push(AmbientSegment {
                a: [x1 as f32, y1 as f32],
                b: [x2 as f32, y2 as f32],
            });

            if speed > AMBIENT_HEAD_FADE_SPEED * 0.5 {
                let head_blend = ((speed - AMBIENT_HEAD_FADE_SPEED * 0.5)
                    / (AMBIENT_HEAD_FADE_SPEED * 0.5))
                    .min(1.0);
                let head_s = head_max * head_blend;
                if head_s > 0.5 {
                    let hx = x2 - head_s * cos;
                    let hy = y2 - head_s * sin;
                    let px = -sin * head_s * 0.6;
                    let py = cos * head_s * 0.6;
                    segments.push(AmbientSegment {
                        a: [(hx + px) as f32, (hy + py) as f32],
                        b: [x2 as f32, y2 as f32],
                    });
                    segments.push(AmbientSegment {
                        a: [(hx - px) as f32, (hy - py) as f32],
                        b: [x2 as f32, y2 as f32],
                    });
                }
            }
        }
    }

    segments
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use brightfield_protocol::filter::FilterMatches;
    use brightfield_protocol::layout::{EdgeRoute, Flow, Layout};
    use brightfield_protocol::path::GraphPath;

    use super::*;
    use crate::asset_scene::{AssetInk, FILTER_DIM_ALPHA};
    use crate::ink::ink;

    fn sample_route(points: Vec<(f64, f64)>) -> EdgeRoute {
        EdgeRoute {
            from: "src".to_string(),
            to: "dst".to_string(),
            via: Some("step_a".to_string()),
            vias: vec!["step_a".to_string()],
            shield: false,
            points,
        }
    }

    /// Distance from `(px, py)` to the closest segment on `polyline`.
    fn distance_to_polyline(polyline: &[(f64, f64)], px: f64, py: f64) -> f64 {
        polyline
            .windows(2)
            .map(|seg| {
                let (ax, ay) = seg[0];
                let (bx, by) = seg[1];
                let dx = bx - ax;
                let dy = by - ay;
                let len_sq = dx * dx + dy * dy;
                let t = if len_sq <= f64::EPSILON {
                    0.0
                } else {
                    (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0)
                };
                let cx = ax + dx * t;
                let cy = ay + dy * t;
                (px - cx).hypot(py - cy)
            })
            .fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn flow_dot_travels_in_flow_direction_along_horizontal_and_vertical_edges() {
        let h_route = sample_route(vec![(10.0, 20.0), (130.0, 20.0)]);
        let d0 = sample_edge_dot(&h_route, Flow::Horizontal, false, None, 1.0, 0.0).unwrap();
        let d1 = sample_edge_dot(&h_route, Flow::Horizontal, false, None, 1.0, 0.25).unwrap();
        assert!(
            d1.x > d0.x,
            "horizontal dot must advance left-to-right: d0.x={}, d1.x={}",
            d0.x,
            d1.x
        );
        assert!((d0.y - 20.0).abs() < 1e-6 && (d1.y - 20.0).abs() < 1e-6);

        let v_route = sample_route(vec![(50.0, 10.0), (50.0, 150.0)]);
        let v0 = sample_edge_dot(&v_route, Flow::Vertical, false, None, 1.0, 0.0).unwrap();
        let v1 = sample_edge_dot(&v_route, Flow::Vertical, false, None, 1.0, 0.25).unwrap();
        assert!(
            v1.y > v0.y,
            "vertical dot must advance top-to-bottom: v0.y={}, v1.y={}",
            v0.y,
            v1.y
        );
        assert!((v0.x - 50.0).abs() < 1e-6 && (v1.x - 50.0).abs() < 1e-6);
    }

    #[test]
    fn flow_dot_stays_on_the_rounded_line() {
        use kurbo::{ParamCurveNearest, PathSeg, Point};
        let route = sample_route(vec![(0.0, 0.0), (100.0, 60.0), (220.0, 20.0)]);
        for flow in [Flow::Horizontal, Flow::Vertical] {
            let drawn = crate::asset_scene::rounded_path(&route.points, flow, EDGE_BEND_RADIUS);
            assert!(
                drawn.segments().any(|s| matches!(s, PathSeg::Quad(_))),
                "the route has no bend to follow"
            );
            for step in 0..80 {
                let t = step as f64 * 0.07;
                let dot = sample_edge_dot(&route, flow, false, None, 1.0, t).unwrap();
                let at = Point::new(dot.x, dot.y);
                let dist = drawn
                    .segments()
                    .map(|s| s.nearest(at, 1e-6).distance_sq.sqrt())
                    .fold(f64::INFINITY, f64::min);
                assert!(
                    dist < 0.1,
                    "dot ({}, {}) is {dist} off the {flow:?} line at t={t}",
                    dot.x,
                    dot.y
                );
            }
        }
    }

    #[test]
    fn dot_ink_comes_from_chrome_tokens_not_series_palette() {
        for dark in [false, true] {
            let palette = AssetInk::for_mode(dark);
            let sem = meridian_design::semantic(dark);
            assert_eq!(palette.flow_dot, ink(sem.text.muted));
            assert_eq!(palette.ambient_field, ink(sem.borders.focus));
            let series_palette = if dark {
                meridian_design::viz::CATEGORICAL_DARK
            } else {
                meridian_design::viz::CATEGORICAL_LIGHT
            };
            for series in series_palette {
                assert_ne!(
                    palette.flow_dot,
                    ink(series),
                    "flow_dot in dark={dark} must not use a series palette swatch"
                );
            }
        }
    }

    #[test]
    fn edge_dots_respect_picked_step_and_filter_dimming() {
        let route_a = sample_route(vec![(0.0, 0.0), (120.0, 0.0)]);
        let route_b = EdgeRoute {
            from: "dst".to_string(),
            to: "sink".to_string(),
            via: Some("step_b".to_string()),
            vias: vec!["step_b".to_string()],
            shield: false,
            points: vec![(120.0, 0.0), (240.0, 0.0)],
        };
        let layout = Layout {
            width: 260.0,
            height: 60.0,
            positions: BTreeMap::new(),
            lanes: vec![route_a, route_b],
            flow: Flow::Horizontal,
            view_chips: BTreeMap::new(),
            drawer_rects: BTreeMap::new(),
        };
        let filter = FilterMatches {
            active: true,
            visible_matches: BTreeSet::from(["src".to_string(), "dst".to_string()]),
            ..FilterMatches::default()
        };
        let picked = "step_a".to_string();
        let emphasis = Emphasis {
            picked_step: Some(&picked),
            filter_matches: Some(&filter),
            path: None,
        };
        let dots = edge_dots_at_time(&layout, emphasis, 1.0, 0.5);
        assert_eq!(dots.len(), 2);
        // Unpicked route_b comes first and is dimmed; picked route_a comes last.
        assert!(!dots[0].picked && dots[0].dimmed);
        assert!(dots[0].alpha <= FILTER_DIM_ALPHA + 1e-6);
        assert!(dots[1].picked && !dots[1].dimmed);
        assert!(dots[1].alpha > FILTER_DIM_ALPHA);

        // No data came along an edge whose step a condition skipped.
        let skipped = GraphPath::resting(["step_b".to_string()].into());
        let emphasis = Emphasis {
            path: Some(&skipped),
            ..Emphasis::default()
        };
        assert_eq!(edge_dots_at_time(&layout, emphasis, 1.0, 0.5).len(), 1);
        assert!(has_animatable_edges(&layout, emphasis, 1.0));
        let both = GraphPath::resting(["step_a".to_string(), "step_b".to_string()].into());
        let emphasis = Emphasis {
            path: Some(&both),
            ..Emphasis::default()
        };
        assert!(
            !has_animatable_edges(&layout, emphasis, 1.0),
            "a graph with nothing moving asked for another frame"
        );
    }

    #[test]
    fn a_bend_is_six_points_and_shrinks_to_fit_a_short_leg() {
        let long = [(0.0, 0.0), (50.0, 0.0), (50.0, 80.0), (100.0, 80.0)];
        let round = bends(&long, EDGE_BEND_RADIUS);
        assert_eq!(round.len(), 2);
        assert_eq!((round[0].from, round[0].to), ((44.0, 0.0), (50.0, 6.0)));
        let short = [(0.0, 0.0), (50.0, 0.0), (50.0, 4.0), (100.0, 4.0)];
        let tight = bends(&short, EDGE_BEND_RADIUS);
        assert_eq!(tight[0].to, (50.0, 2.0));
        assert_eq!(
            tight[1].from,
            (50.0, 2.0),
            "two bends overlap on a short leg"
        );
        assert!(bends(&[(0.0, 0.0), (9.0, 0.0), (20.0, 0.0)], 6.0).is_empty());
    }

    #[test]
    fn the_middle_of_each_leg_stays_on_the_drawn_line() {
        let points = [(0.0, 0.0), (32.0, 5.0), (64.0, 200.0)];
        for flow in [Flow::Horizontal, Flow::Vertical] {
            let drawn = drawn_polyline(&points, flow);
            for leg in orthogonal_polyline(&points, flow).windows(2) {
                let mid = ((leg[0].0 + leg[1].0) / 2.0, (leg[0].1 + leg[1].1) / 2.0);
                let off = distance_to_polyline(&drawn, mid.0, mid.1);
                assert!(off < 1e-6, "{flow:?}: {mid:?} is {off} off the line");
            }
        }
    }

    #[test]
    fn ambient_field_evolves_when_animated_freezes_without_snap_and_is_identical_when_static() {
        let mut state = AmbientFieldState::default();
        let static_a = ambient_field_segments(
            &mut state,
            450.0,
            300.0,
            AMBIENT_STATIC_TIME_MS,
            AmbientFieldMode::StaticSnapshot,
        );
        let static_b = ambient_field_segments(
            &mut state,
            450.0,
            300.0,
            AMBIENT_STATIC_TIME_MS,
            AmbientFieldMode::StaticSnapshot,
        );
        assert!(!static_a.is_empty());
        assert_eq!(static_a, static_b, "static snapshot must be deterministic");

        let t0 = ambient_field_segments(&mut state, 450.0, 300.0, 0.0, AmbientFieldMode::Animated);
        let t1 = ambient_field_segments(
            &mut state,
            450.0,
            300.0,
            4_000.0,
            AmbientFieldMode::Animated,
        );
        assert!(!t0.is_empty() && !t1.is_empty());
        assert_ne!(t0, t1, "animated ambient field must evolve over time");

        let frozen_a =
            ambient_field_segments(&mut state, 450.0, 300.0, 4_000.0, AmbientFieldMode::Frozen);
        let frozen_b =
            ambient_field_segments(&mut state, 450.0, 300.0, 4_000.0, AmbientFieldMode::Frozen);
        assert_eq!(
            t1, frozen_a,
            "freezing on focus loss or modal open must preserve the exact smoothed orientation"
        );
        assert_eq!(
            frozen_a, frozen_b,
            "repeated frozen frames must remain byte-identical"
        );
    }

    #[test]
    fn flow_dot_is_occluded_when_orthogonal_dogleg_crosses_behind_an_intermediate_card() {
        use brightfield_protocol::layout::Rect as LayoutRect;
        let route = sample_route(vec![(0.0, 20.0), (200.0, 120.0)]);
        // Horizontal dogleg runs (0,20) -> (100,20) -> (100,120) -> (200,120).
        // Place an intermediate card directly over the vertical crossbar at x=100.
        let card = LayoutRect {
            x: 70.0,
            y: 40.0,
            width: 60.0,
            height: 60.0,
        };
        let layout = Layout {
            width: 240.0,
            height: 160.0,
            positions: BTreeMap::from([("mid".to_string(), card.clone())]),
            lanes: vec![route],
            flow: Flow::Horizontal,
            view_chips: BTreeMap::new(),
            drawer_rects: BTreeMap::new(),
        };
        assert!(has_animatable_edges(&layout, Emphasis::default(), 1.0));
        let mut saw_visible = false;
        let mut saw_occluded = false;
        for step in 0..40 {
            let t = step as f64 * 0.15;
            let dots = edge_dots_at_time(&layout, Emphasis::default(), 1.0, t);
            if dots.is_empty() {
                saw_occluded = true;
            } else {
                saw_visible = true;
                for dot in dots {
                    let inside = dot.x > card.x + 0.5
                        && dot.x < card.x + card.width - 0.5
                        && dot.y > card.y + 0.5
                        && dot.y < card.y + card.height - 0.5;
                    assert!(
                        !inside,
                        "dot ({}, {}) must be occluded behind intermediate card {card:?}",
                        dot.x, dot.y
                    );
                }
            }
        }
        assert!(
            saw_visible && saw_occluded,
            "expected dot to be visible on exposed spans and occluded behind the intermediate card"
        );
    }
}

//! Filling the empty cells of a density's grid from the ones that hold rows, by
//! the three ways Mosaic names beside linear binning: `nearest`, `barycentric`
//! and `random-walk`.
//!
//! The rules are Observable Plot's own raster interpolators (ISC). Each sample
//! stands here at the middle of its cell, so a cell that holds rows keeps its
//! own value; Mosaic hands Plot the cell's corner, half a cell away
//! (deviations.yaml DEV-0043).

use crate::delaunay::Delaunay;

/// How the cells with no rows are filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Interpolate {
    /// With the value of the nearest cell that has some.
    Nearest,
    /// Across the triangles between the cells that have some, and along the
    /// nearest edge outside them.
    Barycentric,
    /// With the value a short random walk from the cell ends at.
    RandomWalk,
}

impl Interpolate {
    /// The way `word` names, in any case. `None` for `none`, for `linear`,
    /// which the query does as it bins, and for any other word.
    pub(super) fn from_wire(word: &str) -> Option<Self> {
        match word.to_ascii_lowercase().as_str() {
            "nearest" => Some(Self::Nearest),
            "barycentric" => Some(Self::Barycentric),
            "random-walk" => Some(Self::RandomWalk),
            _ => None,
        }
    }
}

/// A cell that holds rows, by its column and its row, with its value.
pub(super) type Sample = (usize, usize, f64);

/// `nx` by `ny` cells filled from `samples`.
pub(super) fn filled(how: Interpolate, samples: &[Sample], nx: usize, ny: usize) -> Vec<f64> {
    if samples.is_empty() {
        return vec![0.0; nx * ny];
    }
    match how {
        Interpolate::Nearest => nearest(samples, nx, ny),
        Interpolate::Barycentric => barycentric(samples, nx, ny),
        Interpolate::RandomWalk => random_walk(samples, nx, ny),
    }
}

/// The middle of cell `i`.
#[allow(clippy::cast_precision_loss)]
fn middle(i: usize) -> f64 {
    i as f64 + 0.5
}

fn nearest(samples: &[Sample], nx: usize, ny: usize) -> Vec<f64> {
    // The samples of each row of cells, from left to right.
    let mut rows: Vec<Vec<(usize, f64)>> = vec![Vec::new(); ny];
    for &(i, j, value) in samples {
        rows[j].push((i, value));
    }
    for row in &mut rows {
        row.sort_by_key(|(i, _)| *i);
    }
    let mut cells = Vec::with_capacity(nx * ny);
    for j in 0..ny {
        for i in 0..nx {
            let mut best = (usize::MAX, 0.0);
            // Outward a row at a time, until a row is further than the best.
            for up in 0..ny {
                if up * up >= best.0 {
                    break;
                }
                let sides = [
                    j.checked_sub(up),
                    Some(j + up).filter(|j| up > 0 && *j < ny),
                ];
                for row in sides.into_iter().flatten() {
                    let row = &rows[row];
                    let at = row.partition_point(|(x, _)| *x < i);
                    for &(x, value) in &row[at.saturating_sub(1)..(at + 1).min(row.len())] {
                        let away = x.abs_diff(i).pow(2) + up * up;
                        if away < best.0 {
                            best = (away, value);
                        }
                    }
                }
            }
            cells.push(best.1);
        }
    }
    cells
}

fn triangulated(samples: &[Sample]) -> Delaunay {
    Delaunay::new(
        samples
            .iter()
            .map(|&(i, j, _)| (middle(i), middle(j)))
            .collect(),
    )
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names
)]
fn barycentric(samples: &[Sample], nx: usize, ny: usize) -> Vec<f64> {
    if samples.len() < 2 {
        return vec![samples[0].2; nx * ny];
    }
    let net = triangulated(samples);
    let place = |p: usize| (middle(samples[p].0), middle(samples[p].1));
    let mut cells = vec![f64::NAN; nx * ny];
    for [a, b, c] in net.triangles() {
        let (pa, pb, pc) = (place(a), place(b), place(c));
        let whole = (pb.1 - pc.1) * (pa.0 - pc.0) + (pa.1 - pc.1) * (pc.0 - pb.0);
        if whole == 0.0 {
            continue;
        }
        let lowest = |p: f64, q: f64, r: f64| p.min(q).min(r).floor() as usize;
        let highest = |p: f64, q: f64, r: f64, n: usize| (p.max(q).max(r).ceil() as usize).min(n);
        for j in lowest(pa.1, pb.1, pc.1)..highest(pa.1, pb.1, pc.1, ny) {
            for i in lowest(pa.0, pb.0, pc.0)..highest(pa.0, pb.0, pc.0, nx) {
                let (x, y) = (middle(i), middle(j));
                let wa = ((pb.1 - pc.1) * (x - pc.0) + (y - pc.1) * (pc.0 - pb.0)) / whole;
                let wb = ((pc.1 - pa.1) * (x - pc.0) + (y - pc.1) * (pa.0 - pc.0)) / whole;
                let wc = 1.0 - wa - wb;
                if wa >= 0.0 && wb >= 0.0 && wc >= -1e-12 {
                    cells[j * nx + i] = wa * samples[a].2 + wb * samples[b].2 + wc * samples[c].2;
                }
            }
        }
    }
    // Outside the triangles, the value at the nearest place on their edge.
    let hull = net.hull();
    let edges: Vec<(usize, usize)> = (0..hull.len())
        .map(|k| (hull[k], hull[(k + 1) % hull.len()]))
        .collect();
    for j in 0..ny {
        for i in 0..nx {
            let cell = &mut cells[j * nx + i];
            if !cell.is_nan() {
                continue;
            }
            let (x, y) = (middle(i), middle(j));
            let mut best = (f64::INFINITY, 0.0);
            for &(a, b) in &edges {
                let (pa, pb) = (place(a), place(b));
                let (dx, dy) = (pb.0 - pa.0, pb.1 - pa.1);
                let long = dx * dx + dy * dy;
                let along = if long > 0.0 {
                    (((x - pa.0) * dx + (y - pa.1) * dy) / long).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let away = (x - pa.0 - along * dx).hypot(y - pa.1 - along * dy);
                if away < best.0 {
                    best = (away, samples[a].2 * (1.0 - along) + samples[b].2 * along);
                }
            }
            *cell = best.1;
        }
    }
    cells
}

/// The nearest sample is near enough at half a cell away.
const NEAR: f64 = 0.5;
/// The most steps one walk takes.
const STEPS: usize = 2;

fn random_walk(samples: &[Sample], nx: usize, ny: usize) -> Vec<f64> {
    let net = triangulated(samples);
    let mut random = Lcg(42);
    let mut cells = Vec::with_capacity(nx * ny);
    let mut line = 0;
    for j in 0..ny {
        let mut from = line;
        for i in 0..nx {
            let (mut x, mut y) = (middle(i), middle(j));
            from = net.find(x, y, from);
            if i == 0 {
                line = from;
            }
            let mut at = from;
            for _ in 0..STEPS {
                let (sx, sy, _) = samples[at];
                let away = (middle(sx) - x).hypot(middle(sy) - y);
                if away <= NEAR {
                    break;
                }
                let angle = random.next() * std::f64::consts::TAU;
                x += angle.cos() * away;
                y += angle.sin() * away;
                at = net.find(x, y, at);
            }
            cells.push(samples[at].2);
        }
    }
    cells
}

/// d3's `randomLcg`, so a walk is the same each time it is drawn.
struct Lcg(i32);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
        f64::from(self.0.cast_unsigned()) / 4_294_967_296.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORNERS: [Sample; 4] = [(0, 0, 0.0), (4, 0, 4.0), (0, 4, 8.0), (4, 4, 12.0)];

    #[test]
    fn nearest_takes_the_value_of_the_closest_cell_that_has_one() {
        let cells = filled(Interpolate::Nearest, &CORNERS, 5, 5);
        assert_eq!(cells[0], 0.0);
        assert_eq!(
            cells[3], 4.0,
            "one cell from the right, three from the left"
        );
        assert_eq!(cells[3 * 5 + 1], 8.0);
        assert_eq!(cells[3 * 5 + 3], 12.0);
    }

    #[test]
    fn barycentric_runs_straight_between_samples_and_holds_outside_them() {
        let cells = filled(Interpolate::Barycentric, &CORNERS, 5, 5);
        for j in 0..5_u8 {
            for i in 0..5_u8 {
                let at = cells[usize::from(j) * 5 + usize::from(i)];
                let plane = f64::from(i) + 2.0 * f64::from(j);
                assert!((at - plane).abs() < 1e-9, "({i}, {j}) is {at}");
            }
        }
        let beyond = filled(Interpolate::Barycentric, &[(1, 1, 3.0), (3, 1, 5.0)], 5, 3);
        assert_eq!(beyond[0], 3.0, "left of both");
        assert!((beyond[2] - 4.0).abs() < 1e-9, "above their middle");
        assert_eq!(beyond[2 * 5 + 4], 5.0);
        let one = filled(Interpolate::Barycentric, &[(1, 1, 3.0)], 2, 2);
        assert_eq!(one, [3.0; 4]);
    }

    #[test]
    fn a_random_walk_ends_at_a_sample_and_is_the_same_each_time() {
        let cells = filled(Interpolate::RandomWalk, &CORNERS, 5, 5);
        assert!(cells.iter().all(|v| CORNERS.iter().any(|s| s.2 == *v)));
        assert_eq!((cells[0], cells[24]), (0.0, 12.0));
        assert_eq!(cells, filled(Interpolate::RandomWalk, &CORNERS, 5, 5));
        assert_ne!(cells, filled(Interpolate::Nearest, &CORNERS, 5, 5));
    }

    /// d3's own first numbers for a seed of 42.
    #[test]
    fn the_random_numbers_are_d3s() {
        let mut random = Lcg(42);
        let first = random.next();
        assert!((first - 0.252_345_174_783_840_8).abs() < 1e-12, "{first}");
    }

    #[test]
    fn the_words_are_read_in_any_case() {
        assert_eq!(
            Interpolate::from_wire("Random-Walk"),
            Some(Interpolate::RandomWalk)
        );
        assert_eq!(Interpolate::from_wire("linear"), None);
        assert_eq!(Interpolate::from_wire("none"), None);
    }
}

//! Smoothing a grid of cells by a Gaussian, one axis after the other.

/// The widest Gaussian worked out, in cells: over the widest grid it is flat to
/// a thousandth.
const FLAT: f64 = 100_000.0;

/// How many cells a Gaussian is measured over at least. One that spreads over
/// twice as many or more is worked out on cells gathered into larger ones, so a
/// wide one takes no longer than a narrow one.
const FINE: f64 = 16.0;

/// Smooth `cells`, rows of `nx`, by a Gaussian of `across` and `up` cells, with
/// nothing beyond the edges. `exact` weighs each cell however wide that is.
pub(super) fn smooth(cells: &mut [f64], nx: usize, across: f64, up: f64, exact: bool) {
    if nx == 0 || cells.is_empty() {
        return;
    }
    let ny = cells.len() / nx;
    if let Some(blur) = Blur::of(across, nx, exact) {
        let mut line = Vec::new();
        for row in cells.chunks_mut(nx) {
            line.clear();
            line.extend_from_slice(row);
            blur.line(&line, row);
        }
    }
    match Blur::of(up, ny, exact) {
        None => {}
        // A row at a time, since a column's cells are far apart in memory.
        Some(Blur::Each(kernel)) => {
            let from = cells.to_vec();
            let row = |j: usize| &from[j * nx..(j + 1) * nx];
            for (j, out) in cells.chunks_mut(nx).enumerate() {
                for (cell, held) in out.iter_mut().zip(row(j)) {
                    *cell = held * kernel[0];
                }
                for (d, weight) in kernel.iter().enumerate().skip(1) {
                    if d <= j {
                        add(out, row(j - d), *weight);
                    }
                    if j + d < ny {
                        add(out, row(j + d), *weight);
                    }
                }
            }
        }
        Some(blur) => {
            let mut out = vec![0.0; ny];
            for i in 0..nx {
                let line: Vec<f64> = (0..ny).map(|j| cells[j * nx + i]).collect();
                blur.line(&line, &mut out);
                for (j, value) in out.iter().enumerate() {
                    cells[j * nx + i] = *value;
                }
            }
        }
    }
}

/// Add `from` to `to`, cell by cell, `weight` times over.
fn add(to: &mut [f64], from: &[f64], weight: f64) {
    for (cell, value) in to.iter_mut().zip(from) {
        *cell += value * weight;
    }
}

/// How a line of cells is smoothed.
enum Blur {
    /// Each cell by the ones near it, by these weights, the middle one first.
    Each(Vec<f64>),
    /// The same over sums of this many cells, read between their middles.
    Gathered(usize, Vec<f64>),
}

impl Blur {
    /// The smoothing of a line of `cells` by `sigma`, or `None` where it changes no cell.
    fn of(sigma: f64, cells: usize, exact: bool) -> Option<Self> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let by = (sigma.min(FLAT) / FINE) as usize;
        if exact || by < 2 {
            return Some(Self::Each(kernel(sigma, cells)?));
        }
        #[allow(clippy::cast_precision_loss)]
        let kernel = kernel(sigma.min(FLAT) / by as f64, cells.div_ceil(by) + 2)?;
        Some(Self::Gathered(by, kernel))
    }

    /// Smooth `line` into `out`, which is as long.
    #[allow(clippy::cast_precision_loss)]
    fn line(&self, line: &[f64], out: &mut [f64]) {
        match self {
            Self::Each(kernel) => {
                for (cell, held) in out.iter_mut().zip(line) {
                    *cell = held * kernel[0];
                }
                for (d, weight) in kernel.iter().enumerate().skip(1) {
                    if d >= line.len() {
                        break;
                    }
                    add(&mut out[d..], line, *weight);
                    add(out, &line[d..], *weight);
                }
            }
            Self::Gathered(by, kernel) => {
                // The middles of the larger cells, with one past each end. What a
                // cell holds is shared between the two middles it lies between,
                // and it is read back from them the same way.
                let middle = (by - 1) as f64 / 2.0;
                let between = |i: usize| {
                    let at = (i as f64 - middle) / *by as f64 + 1.0;
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let before = at as usize;
                    (before, at - before as f64)
                };
                let mut sums = vec![0.0; line.len().div_ceil(*by) + 2];
                for (i, value) in line.iter().enumerate() {
                    let (before, share) = between(i);
                    sums[before] += value * (1.0 - share) / *by as f64;
                    sums[before + 1] += value * share / *by as f64;
                }
                let mut smoothed = vec![0.0; sums.len()];
                Self::Each(kernel.clone()).line(&sums, &mut smoothed);
                for (i, cell) in out.iter_mut().enumerate() {
                    let (before, share) = between(i);
                    *cell = smoothed[before] * (1.0 - share) + smoothed[before + 1] * share;
                }
            }
        }
    }
}

/// One side of a Gaussian of `sigma` cells, its middle first, the whole of it
/// adding up to 1 and as much of it as a line of `cells` reaches. `None` for no
/// smoothing.
fn kernel(sigma: f64, cells: usize) -> Option<Vec<f64>> {
    if sigma.is_nan() || sigma <= 0.0 {
        return None;
    }
    let sigma = sigma.min(FLAT);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let reach = (sigma * 4.0).ceil() as usize;
    #[allow(clippy::cast_precision_loss)]
    let weight = |d: usize| (-0.5 * (d as f64 / sigma).powi(2)).exp();
    let whole = weight(0) + 2.0 * (1..=reach).map(weight).sum::<f64>();
    Some((0..=reach).take(cells).map(|d| weight(d) / whole).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mistyped bandwidth costs no more than a line's own length, and an
    /// ordinary one is the Gaussian it asks for.
    #[test]
    fn a_kernel_is_no_longer_than_the_line_it_smooths() {
        let huge = kernel(1e9, 200).expect("a kernel");
        assert_eq!(huge.len(), 200);
        assert!(huge[0] > 0.0 && huge[199] / huge[0] > 0.999);
        let plain = kernel(2.0, 200).expect("a kernel");
        assert_eq!(plain.len(), 9);
        let whole = plain[0] + 2.0 * plain[1..].iter().sum::<f64>();
        assert!((whole - 1.0).abs() < 1e-12);
        let cut = kernel(2.0, 4).expect("a kernel");
        assert_eq!(cut, plain[..4], "the rest of it is still counted");
        assert!(kernel(0.0, 200).is_none() && kernel(f64::NAN, 200).is_none());
    }

    /// Cells with a few rows here and there, in rows of `nx`.
    #[allow(clippy::cast_precision_loss)]
    fn scattered(nx: usize, ny: usize) -> Vec<f64> {
        (0..nx * ny)
            .map(|i| {
                if i * 7919 % 97 == 0 {
                    (i % 5 + 1) as f64
                } else {
                    0.0
                }
            })
            .collect()
    }

    /// Each cell is the weights of the Gaussian over the cells of its row and
    /// then of its column, those past an edge counting for nothing.
    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn a_grid_is_smoothed_by_the_cells_on_each_side() {
        let (nx, ny) = (23, 17);
        let from = scattered(nx, ny);
        let (across, up) = (
            kernel(1.5, nx).expect("a kernel"),
            kernel(3.0, ny).expect("a kernel"),
        );
        let mut cells = from.clone();
        smooth(&mut cells, nx, 1.5, 3.0, false);
        for (at, cell) in cells.iter().enumerate() {
            let (i, j) = (at % nx, at / nx);
            let weight = |kernel: &[f64], d: usize| kernel.get(d).copied().unwrap_or(0.0);
            let expected: f64 = from
                .iter()
                .enumerate()
                .map(|(k, v)| {
                    v * weight(&across, i.abs_diff(k % nx)) * weight(&up, j.abs_diff(k / nx))
                })
                .sum();
            assert!((cell - expected).abs() < 1e-12, "{i}, {j}");
        }
    }

    /// A wide Gaussian worked out on gathered cells is the exact one to
    /// within one of a picture's 256 shades.
    #[test]
    fn a_wide_gaussian_is_worked_out_on_fewer_cells() {
        let (nx, ny) = (700, 450);
        for sigma in [32.0, 90.0, 333.0, 1e7] {
            let (mut exact, mut fast) = (scattered(nx, ny), scattered(nx, ny));
            exact[3] = 4000.0;
            fast[3] = 4000.0;
            smooth(&mut exact, nx, sigma, sigma, true);
            smooth(&mut fast, nx, sigma, sigma, false);
            let most = exact.iter().copied().fold(0.0, f64::max);
            let off = exact
                .iter()
                .zip(&fast)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f64::max);
            assert!(off < most / 256.0, "{sigma}: {off} of {most}");
        }
        assert!(matches!(Blur::of(31.9, 700, false), Some(Blur::Each(_))));
        let Some(Blur::Gathered(_, kernel)) = Blur::of(1000.0, 4096, false) else {
            panic!("gathered");
        };
        assert!(kernel.len() <= 129, "{}", kernel.len());
    }
}

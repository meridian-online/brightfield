//! The shapes a dot can be drawn as: Mosaic's `symbol:`.
//!
//! These are d3-shape's symbols and Observable Plot's hexagon. Each has the
//! area of a circle of the dot's radius, or close to it for the ones made of
//! lines, so a chart that mixes them weighs each row the same.

use std::f64::consts::{PI, TAU};

pub use brightfield_spec::layout::Symbol;
use kurbo::{Affine, BezPath, Circle, Point, Shape};

/// The square root of three.
const SQRT_3: f64 = 1.732_050_807_568_877_2;

/// `symbol` centred on the origin, for a dot of radius `r`.
#[must_use]
pub fn symbol_path(symbol: Symbol, r: f64) -> BezPath {
    let size = PI * r * r;
    match symbol {
        Symbol::Circle => Circle::new(Point::ZERO, r).to_path(0.01),
        Symbol::Asterisk => {
            let r = (size + (size / 28.0).min(0.75)).sqrt() * 0.594_36;
            let (t, u) = (r / 2.0, r / 2.0 * SQRT_3);
            lines(&[
                ((0.0, r), (0.0, -r)),
                ((-u, -t), (u, t)),
                ((-u, t), (u, -t)),
            ])
        }
        Symbol::Plus => {
            let r = (size - (size / 7.0).min(2.0)).sqrt() * 0.875_59;
            lines(&[((-r, 0.0), (r, 0.0)), ((0.0, r), (0.0, -r))])
        }
        Symbol::Times => {
            let r = (size - (size / 6.0).min(1.7)).sqrt() * 0.618_9;
            lines(&[((-r, -r), (r, r)), ((-r, r), (r, -r))])
        }
        Symbol::Cross => {
            let r = (size / 5.0).sqrt() / 2.0;
            let far = 3.0 * r;
            polygon(&[
                (-far, -r),
                (-r, -r),
                (-r, -far),
                (r, -far),
                (r, -r),
                (far, -r),
                (far, r),
                (r, r),
                (r, far),
                (-r, far),
                (-r, r),
                (-far, r),
            ])
        }
        Symbol::Diamond => {
            let y = (size * SQRT_3 / 2.0).sqrt();
            let x = y / SQRT_3;
            polygon(&[(0.0, -y), (x, 0.0), (0.0, y), (-x, 0.0)])
        }
        Symbol::Diamond2 => {
            let r = size.sqrt() * 0.626_25;
            polygon(&[(0.0, -r), (r, 0.0), (0.0, r), (-r, 0.0)])
        }
        Symbol::Hexagon => {
            let y = r * 2.0 / SQRT_3;
            let half = y / 2.0;
            polygon(&[
                (0.0, y),
                (r, half),
                (r, -half),
                (0.0, -y),
                (-r, -half),
                (-r, half),
            ])
        }
        Symbol::Square => {
            let h = size.sqrt() / 2.0;
            polygon(&[(-h, -h), (h, -h), (h, h), (-h, h)])
        }
        Symbol::Square2 => {
            let r = size.sqrt() * 0.443_1;
            polygon(&[(r, r), (r, -r), (-r, -r), (-r, r)])
        }
        Symbol::Star => {
            let r = (size * 0.890_813_091_529_285_2).sqrt();
            let inner = r * (PI / 10.0).sin() / (7.0 * PI / 10.0).sin();
            let corners: Vec<(f64, f64)> = (0..5)
                .flat_map(|i| {
                    let out = TAU * f64::from(i) / 5.0;
                    let between = out + TAU / 10.0;
                    [
                        (r * out.sin(), -r * out.cos()),
                        (inner * between.sin(), -inner * between.cos()),
                    ]
                })
                .collect();
            polygon(&corners)
        }
        Symbol::Triangle => {
            let y = (size / (SQRT_3 * 3.0)).sqrt();
            polygon(&[(0.0, -2.0 * y), (SQRT_3 * y, y), (-SQRT_3 * y, y)])
        }
        Symbol::Triangle2 => {
            let s = size.sqrt() * 0.682_4;
            let (t, u) = (s / 2.0, s * SQRT_3 / 2.0);
            polygon(&[(0.0, -s), (u, t), (-u, t)])
        }
        Symbol::Wye => {
            let k = 1.0 / 12f64.sqrt();
            let r = (size / ((k / 2.0 + 1.0) * 3.0)).sqrt();
            let arm = [
                (r / 2.0, r * k),
                (r / 2.0, r * k + r),
                (-r / 2.0, r * k + r),
            ];
            let corners: Vec<(f64, f64)> = (0..3)
                .flat_map(|i| {
                    let turn = Affine::rotate(TAU / 3.0 * f64::from(i));
                    arm.map(|(x, y)| {
                        let p = turn * Point::new(x, y);
                        (p.x, p.y)
                    })
                })
                .collect();
            polygon(&corners)
        }
    }
}

fn polygon(corners: &[(f64, f64)]) -> BezPath {
    let mut path = BezPath::new();
    for (i, corner) in corners.iter().enumerate() {
        if i == 0 {
            path.move_to(*corner);
        } else {
            path.line_to(*corner);
        }
    }
    path.close_path();
    path
}

/// The two ends of a straight line.
type Segment = ((f64, f64), (f64, f64));

fn lines(ends: &[Segment]) -> BezPath {
    let mut path = BezPath::new();
    for (from, to) in ends {
        path.move_to(*from);
        path.line_to(*to);
    }
    path
}

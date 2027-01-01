//! How two colours of a range are mixed, in the spaces `colorInterpolate` names.
//!
//! The arithmetic is d3's: a hue takes the shorter way round, and a colour with
//! no hue or no chroma of its own (a grey, white, black) takes the other's.

use brightfield_spec::layout::ColourMix;

/// The colour at `t` along `stops`, evenly spaced and mixed two at a time in
/// the space `mix` names. A `t` outside 0 to 1 runs on along the end pair, each
/// channel held between none and full. Opaque black for no stops.
pub(super) fn mixed(stops: &[[f32; 4]], mix: ColourMix, t: f64) -> [f32; 4] {
    let n = stops.len();
    match n {
        0 => return [0.0, 0.0, 0.0, 1.0],
        1 => return stops[0],
        _ => {}
    }
    if t.is_nan() {
        return stops[0];
    }
    let scaled = t * (n - 1) as f64;
    let i = (scaled.floor().max(0.0) as usize).min(n - 2);
    let between = scaled - i as f64;
    let (a, b) = (stops[i].map(f64::from), stops[i + 1].map(f64::from));
    let line = |k: usize| a[k] + (b[k] - a[k]) * between;
    let (from, to) = ([a[0], a[1], a[2]], [b[0], b[1], b[2]]);
    let [red, green, blue] = match mix {
        ColourMix::Rgb => [line(0), line(1), line(2)],
        ColourMix::Hsl => hsl_to_rgb(pairwise(rgb_to_hsl(from), rgb_to_hsl(to), between, Some(0))),
        ColourMix::Lab => lab_to_rgb(pairwise(rgb_to_lab(from), rgb_to_lab(to), between, None)),
        ColourMix::Hcl => lab_to_rgb(hcl_to_lab(pairwise(
            lab_to_hcl(rgb_to_lab(from)),
            lab_to_hcl(rgb_to_lab(to)),
            between,
            Some(0),
        ))),
    };
    [red, green, blue, line(3)].map(|channel| channel.clamp(0.0, 1.0) as f32)
}

/// Each part of `a` carried `t` of the way to `b`'s, the part at `hue` round the
/// shorter side of the circle. A part one colour lacks (`NaN`) is the other's.
fn pairwise(a: [f64; 3], b: [f64; 3], t: f64, hue: Option<usize>) -> [f64; 3] {
    std::array::from_fn(|k| {
        let (from, to) = (a[k], b[k]);
        if from.is_nan() {
            return to;
        }
        if to.is_nan() {
            return from;
        }
        let mut gap = to - from;
        if hue == Some(k) && gap.abs() > 180.0 {
            gap -= 360.0 * (gap / 360.0).round();
        }
        from + gap * t
    })
}

/// Hue in degrees, saturation and lightness.
fn rgb_to_hsl([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (min, max) = (r.min(g).min(b), r.max(g).max(b));
    let (span, sum) = (max - min, max + min);
    let light = sum / 2.0;
    if span == 0.0 {
        let saturation = if light > 0.0 && light < 1.0 {
            0.0
        } else {
            f64::NAN
        };
        return [f64::NAN, saturation, light];
    }
    let turn = if r == max {
        (g - b) / span + if g < b { 6.0 } else { 0.0 }
    } else if g == max {
        (b - r) / span + 2.0
    } else {
        (r - g) / span + 4.0
    };
    let saturation = span / if light < 0.5 { sum } else { 2.0 - sum };
    [turn * 60.0, saturation, light]
}

fn hsl_to_rgb([hue, saturation, light]: [f64; 3]) -> [f64; 3] {
    if hue.is_nan() || saturation.is_nan() {
        return [light; 3];
    }
    let hue = hue.rem_euclid(360.0);
    let high = light + light.min(1.0 - light) * saturation;
    let low = 2.0 * light - high;
    let channel = |hue: f64| {
        let hue = hue.rem_euclid(360.0);
        if hue < 60.0 {
            low + (high - low) * hue / 60.0
        } else if hue < 180.0 {
            high
        } else if hue < 240.0 {
            low + (high - low) * (240.0 - hue) / 60.0
        } else {
            low
        }
    };
    [channel(hue + 120.0), channel(hue), channel(hue - 120.0)]
}

/// The white point and the joins of the CIE curve, as d3-color has them.
const WHITE_X: f64 = 0.96422;
const WHITE_Z: f64 = 0.82521;
const LAB_OFFSET: f64 = 4.0 / 29.0;
const LAB_JOIN: f64 = 6.0 / 29.0;

fn rgb_to_lab(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let curve = |t: f64| {
        if t > LAB_JOIN.powi(3) {
            t.cbrt()
        } else {
            t / (3.0 * LAB_JOIN * LAB_JOIN) + LAB_OFFSET
        }
    };
    let y = curve(0.2225045 * r + 0.7168786 * g + 0.0606169 * b);
    let (x, z) = if r == g && g == b {
        (y, y)
    } else {
        (
            curve((0.4360747 * r + 0.3850649 * g + 0.1430804 * b) / WHITE_X),
            curve((0.0139322 * r + 0.0971045 * g + 0.7141733 * b) / WHITE_Z),
        )
    };
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

fn lab_to_rgb([light, a, b]: [f64; 3]) -> [f64; 3] {
    let back = |t: f64| {
        if t > LAB_JOIN {
            t.powi(3)
        } else {
            3.0 * LAB_JOIN * LAB_JOIN * (t - LAB_OFFSET)
        }
    };
    let y = (light + 16.0) / 116.0;
    let (x, z) = (WHITE_X * back(y + a / 500.0), WHITE_Z * back(y - b / 200.0));
    let y = back(y);
    [
        3.1338561 * x - 1.6168667 * y - 0.4906146 * z,
        -0.9787684 * x + 1.9161415 * y + 0.0334540 * z,
        0.0719453 * x - 0.2289914 * y + 1.4052427 * z,
    ]
    .map(|c| {
        if c <= 0.0031308 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    })
}

/// Hue in degrees, chroma and lightness.
fn lab_to_hcl([light, a, b]: [f64; 3]) -> [f64; 3] {
    if a == 0.0 && b == 0.0 {
        let chroma = if light > 0.0 && light < 100.0 {
            0.0
        } else {
            f64::NAN
        };
        return [f64::NAN, chroma, light];
    }
    let hue = b.atan2(a).to_degrees();
    [hue.rem_euclid(360.0), a.hypot(b), light]
}

fn hcl_to_lab([hue, chroma, light]: [f64; 3]) -> [f64; 3] {
    if hue.is_nan() || chroma.is_nan() {
        return [light, 0.0, 0.0];
    }
    let hue = hue.to_radians();
    [light, hue.cos() * chroma, hue.sin() * chroma]
}

//! Regression mark renderer (`regressionY` and `regressionX`) with confidence band.

use arrow::record_batch::RecordBatch;
use kurbo::{Affine, BezPath, Line};
use peniko::{Color, Fill};
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::scale::{merge_linear_scale, ScaleSet};

use super::{
    column_as_f64, dash_polyline, HighlightState, MarkOpacity, MarkRenderer, StrokeColour,
    BAND_ALPHA, BEYOND_FRAME_DASH, BEYOND_FRAME_GAP, LINE_STROKE_WIDTH,
};

/// Two-tailed Student-t critical value for confidence level `ci` and sample
/// size `n`. Degrees of freedom is `n - 2` (OLS with one slope + one intercept).
///
/// Implementation: small lookup table for the canonical CIs (0.90, 0.95, 0.99)
/// at common df values, with linear interpolation between bracketing rows.
/// For df ≥ 30 the values approach the normal-distribution z-quantiles
/// (1.645, 1.96, 2.576), and for df ≥ 60 we use those directly. For df < 1
/// the band is undefined; the caller (`band_enabled`) gates this and we
/// return 0 here as a safe fallback.
fn t_critical(ci: f64, n: f64) -> f64 {
    let df = (n - 2.0).max(0.0);

    // Pick the bracketing CI column. We support 0.90 / 0.95 / 0.99 exactly;
    // values in between snap to the nearest standard column. Out-of-range
    // values clamp to 0.95.
    let column = if ci >= 0.99 {
        2 // 0.99
    } else if ci >= 0.95 {
        1 // 0.95
    } else if ci >= 0.90 {
        0 // 0.90
    } else {
        1 // default to 0.95
    };

    // Two-tailed critical values t(α/2, df) for α = 0.10, 0.05, 0.01.
    // Source: standard t-tables; values rounded to 3 decimal places.
    // Each row: (df, t_0.10, t_0.05, t_0.01).
    const ROWS: &[(f64, [f64; 3])] = &[
        (1.0, [6.314, 12.706, 63.657]),
        (2.0, [2.920, 4.303, 9.925]),
        (3.0, [2.353, 3.182, 5.841]),
        (4.0, [2.132, 2.776, 4.604]),
        (5.0, [2.015, 2.571, 4.032]),
        (6.0, [1.943, 2.447, 3.707]),
        (7.0, [1.895, 2.365, 3.499]),
        (8.0, [1.860, 2.306, 3.355]),
        (9.0, [1.833, 2.262, 3.250]),
        (10.0, [1.812, 2.228, 3.169]),
        (12.0, [1.782, 2.179, 3.055]),
        (15.0, [1.753, 2.131, 2.947]),
        (20.0, [1.725, 2.086, 2.845]),
        (25.0, [1.708, 2.060, 2.787]),
        (30.0, [1.697, 2.042, 2.750]),
        (60.0, [1.671, 2.000, 2.660]),
    ];
    const Z_LIMIT: [f64; 3] = [1.645, 1.960, 2.576];

    if df < 1.0 {
        return 0.0;
    }
    if df >= 60.0 {
        return Z_LIMIT[column];
    }

    // Linear interpolation between bracketing rows.
    for w in ROWS.windows(2) {
        let (df_lo, vals_lo) = w[0];
        let (df_hi, vals_hi) = w[1];
        if df >= df_lo && df <= df_hi {
            let t = (df - df_lo) / (df_hi - df_lo);
            return vals_lo[column] + t * (vals_hi[column] - vals_lo[column]);
        }
    }
    // df > 60 handled above; df < 1 handled above; everything in between
    // matched a row. Safe fallback to z.
    Z_LIMIT[column]
}

/// Renders a linear OLS fit line plus a 95% (or configurable) CI band.
///
/// Expects a one-row aggregate batch with columns:
///   - `slope` — regr_slope(y, x)
///   - `intercept` — regr_intercept(y, x)
///   - `n` — regr_count(y, x)
///   - `x_bar` — regr_avgx(y, x)
///   - `sxx` — regr_sxx(y, x)  (sum (x - x_bar)^2)
///   - `sxy` — regr_sxy(y, x)  (sum (x - x_bar)(y - mean_y))
///   - `syy` — regr_syy(y, x)  (sum (y - mean_y)^2)
///
/// The fitted line is sampled at 32 evenly-spaced x values across the
/// x-axis domain. A confidence band is drawn as a filled path between
/// upper and lower bounds at each sample point.
pub struct RegressionRenderer {
    /// Confidence level (e.g. 0.95). The renderer uses the normal-approximation
    /// `z_{1-alpha/2}` for `n >= 30`, defaulting to 1.96 for 95%.
    pub ci: f64,
}

impl Default for RegressionRenderer {
    fn default() -> Self {
        Self { ci: 0.95 }
    }
}

impl RegressionRenderer {
    /// The one drawing routine. `beyond_frame` decides only how the fitted line
    /// and the band's edges are stroked — everything the fit CLAIMS is computed
    /// identically either way, because recomputing it over the visible rows
    /// would be a different answer to a question nobody asked, and it was
    /// considered and not taken.
    ///
    /// # Why the band wears the caveat too
    ///
    /// The band is the interval claim itself, it is computed from the same rows
    /// the frame excludes, and it is by area the larger half of this mark. A
    /// treatment that dashed only the fitted line would leave the bigger object
    /// asserting confidence over a range the fit no longer speaks for — half
    /// the mark saying "this summarises data outside the frame" and half not.
    ///
    /// The band keeps its FILL at full [`BAND_ALPHA`] and gains a dashed edge on
    /// the fit's own [`BEYOND_FRAME_DASH`]/[`BEYOND_FRAME_GAP`] rhythm. Both
    /// halves of that are constrained rather than chosen. Dropping or hollowing
    /// the fill is the "refuse to draw" that was rejected for the whole mark,
    /// applied to half of it — the interval would simply stop being stated,
    /// which is a worse answer than an unqualified one. Thinning or fading
    /// the fill is the desaturation that [`dash_polyline`] argues against at
    /// length, and it fails here for the extra reason that a band's alpha is
    /// read as its confidence level. What is left is texture, and the texture
    /// the fit already uses, so the mark speaks with one vocabulary instead of
    /// growing a second.
    fn draw(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        beyond_frame: bool,
    ) {
        let x_scale = match scales.get(Channel::X) {
            Some(s) => s,
            None => return,
        };
        let y_scale = match scales.get(Channel::Y) {
            Some(s) => s,
            None => return,
        };

        // Read regression aggregates from the (single-row) batch.
        // For multi-group rendering, the batch has multiple rows — one per
        // stroke category.
        let slope_vals = match column_as_f64(batch, "slope") {
            Some(v) => v,
            None => return,
        };
        let intercept_vals = match column_as_f64(batch, "intercept") {
            Some(v) => v,
            None => return,
        };
        let n_vals = match column_as_f64(batch, "n") {
            Some(v) => v,
            None => return,
        };
        let x_bar_vals = match column_as_f64(batch, "x_bar") {
            Some(v) => v,
            None => return,
        };
        let sxx_vals = match column_as_f64(batch, "sxx") {
            Some(v) => v,
            None => return,
        };
        let sxy_vals = match column_as_f64(batch, "sxy") {
            Some(v) => v,
            None => return,
        };
        let syy_vals = match column_as_f64(batch, "syy") {
            Some(v) => v,
            None => return,
        };

        // x sampling domain — full x-axis domain.
        let x_min = match x_scale.domain_min() {
            Some(v) => v,
            None => return,
        };
        let x_max = match x_scale.domain_max() {
            Some(v) => v,
            None => return,
        };

        const SAMPLES: usize = 32;
        let opacity = MarkOpacity::of(channel_map, batch);
        let stroke_colour = StrokeColour::of(scales, channel_map, batch);

        // Stroke colour resolution: one row per group (if any), else default.
        for row in 0..batch.num_rows() {
            let slope = match slope_vals[row] {
                Some(v) => v,
                None => continue,
            };
            let intercept = match intercept_vals[row] {
                Some(v) => v,
                None => continue,
            };
            // Spec: render the fitted line for n >= 2; suppress only the CI
            // band when df = n - 2 < 1 (n < 3) — variance estimate undefined.
            let n = match n_vals[row] {
                Some(v) if v >= 2.0 => v,
                _ => continue,
            };
            // band_enabled: whether to draw the CI band on top of the line.
            let band_enabled = n >= 3.0;
            let x_bar = x_bar_vals[row].unwrap_or(0.0);
            let sxx = sxx_vals[row].unwrap_or(0.0);
            let sxy = sxy_vals[row].unwrap_or(0.0);
            let syy = syy_vals[row].unwrap_or(0.0);

            // Residual variance: s² = (Syy - Sxy²/Sxx) / (n - 2)
            // Only meaningful when n >= 3; for n == 2 we still draw the line
            // (the OLS fit is exact through both points).
            let s_sq = if band_enabled && sxx > 0.0 {
                (syy - (sxy * sxy) / sxx) / (n - 2.0)
            } else {
                0.0
            };
            let s = s_sq.max(0.0).sqrt();

            let base_colour = stroke_colour.resolve(row);
            let colour = opacity.apply(base_colour, row);

            // Sample CI band points.
            let mut upper: Vec<(f64, f64)> = Vec::with_capacity(SAMPLES);
            let mut lower: Vec<(f64, f64)> = Vec::with_capacity(SAMPLES);
            let mut line_pts: Vec<(f64, f64)> = Vec::with_capacity(SAMPLES);
            for i in 0..SAMPLES {
                let t = (i as f64) / ((SAMPLES - 1) as f64);
                let xv = x_min + (x_max - x_min) * t;
                let yhat = slope * xv + intercept;
                // se(ŷ|x) = s · √(1/n + (x - x_bar)² / sxx)
                let se = if sxx > 0.0 {
                    s * (1.0 / n + (xv - x_bar).powi(2) / sxx).sqrt()
                } else {
                    0.0
                };
                let half = t_critical(self.ci, n) * se;

                let px = x_scale.map_f64(xv);
                let py_line = y_scale.map_f64(yhat);
                line_pts.push((px, py_line));
                upper.push((px, y_scale.map_f64(yhat + half)));
                lower.push((px, y_scale.map_f64(yhat - half)));
            }

            // Draw CI band as a filled polygon (upper forward, lower reversed).
            // Suppressed when n < 3 — variance estimate has no degrees of
            // freedom; the line still renders below.
            if band_enabled {
                let mut band = BezPath::new();
                band.move_to(upper[0]);
                for &p in &upper[1..] {
                    band.line_to(p);
                }
                for &p in lower.iter().rev() {
                    band.line_to(p);
                }
                band.close_path();

                let [cr, cg, cb, _] = base_colour.components;
                let band_colour = opacity.apply(Color::new([cr, cg, cb, BAND_ALPHA]), row);
                scene.fill(Fill::NonZero, Affine::IDENTITY, band_colour, None, &band);

                // …and, when the interval it draws was computed from rows the
                // frame excludes, break its two edges on the fit's own rhythm.
                // The fill stays; only the boundary picks up the texture, at
                // the band's own alpha so it stays the quieter statement.
                if beyond_frame {
                    let edge = kurbo::Stroke::new(LINE_STROKE_WIDTH);
                    for bound in [&upper, &lower] {
                        for run in dash_polyline(bound, BEYOND_FRAME_DASH, BEYOND_FRAME_GAP) {
                            scene.stroke(&edge, Affine::IDENTITY, band_colour, None, &run);
                        }
                    }
                }
            }

            // Draw the fitted line on top — solid when the fit describes what
            // is on screen, dashed when it still summarises rows that are not.
            // Same colour, same width, same geometry: only the texture moves,
            // so the mark keeps its identity while ceasing to look like a fit
            // over the visible points.
            let stroke = kurbo::Stroke::new(LINE_STROKE_WIDTH);
            let segments = if beyond_frame {
                dash_polyline(&line_pts, BEYOND_FRAME_DASH, BEYOND_FRAME_GAP)
            } else {
                line_pts
                    .windows(2)
                    .map(|w| {
                        Line::new(
                            kurbo::Point::new(w[0].0, w[0].1),
                            kurbo::Point::new(w[1].0, w[1].1),
                        )
                    })
                    .collect()
            };
            for line in segments {
                scene.stroke(&stroke, Affine::IDENTITY, colour, None, &line);
            }
        }
    }
}

impl MarkRenderer for RegressionRenderer {
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        self.draw(scene, batch, channel_map, scales, false);
    }

    /// The fit is dashed and so are the two edges of its confidence band —
    /// same colour, same widths, same geometry, only the texture moves.
    /// `dash_polyline` in this module carries the argument for that treatment
    /// over the two beside it (desaturation, an end-cap); the private `draw`
    /// below carries the argument for the band wearing it as well as the line.
    fn render_beyond_frame(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        self.draw(scene, batch, channel_map, scales, true);
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        _channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        // The executed batch holds only coefficients (no raw x/y rows), so build
        // the x/y scales the renderer samples over from the emitted data
        // extents. Unioned with any sibling-provided scale via merge_linear_scale.
        if let Some((min, max)) = column_extent(batch, "x_min", "x_max") {
            merge_linear_scale(scales, Channel::X, min, max, x_range);
        }
        if let Some((min, max)) = column_extent(batch, "y_min", "y_max") {
            merge_linear_scale(scales, Channel::Y, min, max, y_range);
        }
    }
}

/// Min of `min_col` and max of `max_col` across all rows (the regression batch
/// has one row, or one per stroke group). `None` if either column is absent or
/// entirely null.
fn column_extent(batch: &RecordBatch, min_col: &str, max_col: &str) -> Option<(f64, f64)> {
    let mins = column_as_f64(batch, min_col)?;
    let maxs = column_as_f64(batch, max_col)?;
    let lo = mins.into_iter().flatten().fold(f64::INFINITY, f64::min);
    let hi = maxs.into_iter().flatten().fold(f64::NEG_INFINITY, f64::max);
    (lo.is_finite() && hi.is_finite()).then_some((lo, hi))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::Float64Array;
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{Scale, ScaleSet};

    use super::super::{count_scene_paths, dash_polyline, BEYOND_FRAME_DASH, BEYOND_FRAME_GAP};
    use super::{MarkRenderer, RegressionRenderer};

    #[test]
    fn regression_renders_line_and_ci_band() {
        // Anscombe Quartet I (the canonical OLS dataset).
        // n=11, slope=0.5, intercept=3, x_bar=9, sxx=110.
        // We compute syy and sxy from the data.
        let xs = [10.0, 8.0, 13.0, 9.0, 11.0, 14.0, 6.0, 4.0, 12.0, 7.0, 5.0];
        let ys = [
            8.04, 6.95, 7.58, 8.81, 8.33, 9.96, 7.24, 4.26, 10.84, 4.82, 5.68,
        ];
        let n = xs.len() as f64;
        let x_bar = xs.iter().sum::<f64>() / n;
        let mean_y = ys.iter().sum::<f64>() / n;
        let sxx: f64 = xs.iter().map(|x| (x - x_bar).powi(2)).sum();
        let syy: f64 = ys.iter().map(|y| (y - mean_y).powi(2)).sum();
        let sxy: f64 = xs
            .iter()
            .zip(ys.iter())
            .map(|(x, y)| (x - x_bar) * (y - mean_y))
            .sum();
        let slope = sxy / sxx;
        let intercept = mean_y - slope * x_bar;

        // Build a one-row aggregate batch.
        let schema = Arc::new(Schema::new(vec![
            Field::new("slope", DataType::Float64, false),
            Field::new("intercept", DataType::Float64, false),
            Field::new("n", DataType::Float64, false),
            Field::new("x_bar", DataType::Float64, false),
            Field::new("sxx", DataType::Float64, false),
            Field::new("sxy", DataType::Float64, false),
            Field::new("syy", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![slope])),
                Arc::new(Float64Array::from(vec![intercept])),
                Arc::new(Float64Array::from(vec![n])),
                Arc::new(Float64Array::from(vec![x_bar])),
                Arc::new(Float64Array::from(vec![sxx])),
                Arc::new(Float64Array::from(vec![sxy])),
                Arc::new(Float64Array::from(vec![syy])),
            ],
        )
        .unwrap();

        let cm = ChannelMap::new();
        // Build scales manually with a known x domain so x_min/x_max are non-default.
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 20.0,
                range_start: 40.0,
                range_end: 600.0,
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 12.0,
                range_start: 450.0,
                range_end: 20.0,
            },
        );

        let mut scene = Scene::new();
        let renderer = RegressionRenderer { ci: 0.95 };
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        // The spec requires both a fitted line (stroke) AND a CI band
        // (fill). vello's n_paths counter increments once per fill or
        // stroke, so the regression renderer must produce ≥2 paths.
        assert!(
            count_scene_paths(&scene) >= 2,
            "RegressionRenderer must emit ≥2 paths (fitted line + CI band), got {}",
            count_scene_paths(&scene)
        );
        // Sanity-check the slope/intercept on Anscombe I.
        assert!(
            (slope - 0.5).abs() < 0.01,
            "Anscombe I slope ≈ 0.5 ({slope})"
        );
        assert!(
            (intercept - 3.0).abs() < 0.05,
            "Anscombe I intercept ≈ 3.0 ({intercept})"
        );
    }
    /// **A fit that could not rescope is drawn differently from one that did**,
    /// through the two entry points the scene builder chooses between.
    ///
    /// This is a structural check and says so: it holds that the dashed call
    /// emits more, shorter strokes over the same path from the same batch. What
    /// holds that the difference reaches a PICTURE is the shell's
    /// `the_unrescoped_fit_is_dashed_in_the_exported_picture`, which counts
    /// runs of mark ink in an exported PNG. Name the test that fails.
    #[test]
    fn the_two_entry_points_draw_the_fit_differently() {
        let (batch, cm, scales) = anscombe_fit();
        let renderer = RegressionRenderer::default();

        let mut solid = Scene::new();
        renderer.render(&mut solid, &batch, &cm, &scales, None);
        let mut dashed = Scene::new();
        renderer.render_beyond_frame(&mut dashed, &batch, &cm, &scales, None);

        let (solid_paths, dashed_paths) = (count_scene_paths(&solid), count_scene_paths(&dashed));
        assert!(
            dashed_paths > solid_paths,
            "the dashed fit emitted {dashed_paths} paths against the solid fit's \
             {solid_paths} — if they are equal, `render_beyond_frame` is still the \
             default forward and the picture says nothing"
        );

        // …and the extra paths are gaps, not subdivision: the dashed geometry
        // covers well under the whole path.
        let path = sampled_fit_path(&scales);
        let full: f64 = path
            .windows(2)
            .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
            .sum();
        let inked: f64 = dash_polyline(&path, BEYOND_FRAME_DASH, BEYOND_FRAME_GAP)
            .iter()
            .map(|l| (l.p1 - l.p0).hypot())
            .sum();
        assert!(
            inked < full * 0.8,
            "the dashed fit covers {:.0}% of the path — too close to solid to read as a \
             different treatment",
            inked / full * 100.0
        );
    }

    /// A census of the ink a scene draws in: packed premultiplied RGBA8 word →
    /// how many path-producing ops were drawn with it.
    ///
    /// `Scene::fill` and `Scene::stroke` with a solid brush each push exactly
    /// one such word onto the encoding's draw-data stream (`encode_color`), so
    /// this is a faithful account of what was drawn AND in what ink — the ALPHA
    /// channel included, which is the channel this treatment is forbidden from
    /// touching. The word is little-endian with red in the low byte, so alpha
    /// is the top one.
    fn ink_census(scene: &Scene) -> std::collections::BTreeMap<u32, usize> {
        let mut out = std::collections::BTreeMap::new();
        for &word in &scene.encoding().draw_data {
            *out.entry(word).or_insert(0usize) += 1;
        }
        out
    }

    /// Split a regression scene's paths into (band paths, fit-line paths) by
    /// the alpha they were drawn at.
    ///
    /// The band is the only thing `RegressionRenderer` draws below full
    /// opacity, so a sub-alpha path is a band path BY CONSTRUCTION and the
    /// fitted line's dashes — full alpha, every one — cannot inflate that
    /// count. That is the whole point of measuring this way: a test that
    /// counted the scene's paths would be satisfied by a treatment applied to
    /// the line alone, which is exactly the state this work is fixing.
    ///
    /// The two-ink requirement is asserted rather than assumed. If a third ever
    /// appears the premise is gone, and this fails loudly instead of quietly
    /// counting the wrong thing.
    fn band_and_fit_paths(scene: &Scene) -> (usize, usize) {
        let census = ink_census(scene);
        assert_eq!(
            census.len(),
            2,
            "a one-group regression is supposed to draw in exactly two inks — the \
             fit at full alpha and its band below it — but the scene holds {}: \
             {census:?}. Until that is understood, sub-alpha no longer means band",
            census.len()
        );
        let mut band = 0usize;
        let mut fit = 0usize;
        for (word, count) in census {
            if (word >> 24) as u8 == 0xff {
                fit += count;
            } else {
                band += count;
            }
        }
        (band, fit)
    }

    /// **A confidence band belonging to a fit that could not rescope is drawn
    /// differently from one that did**, and the difference is the BAND's, not
    /// borrowed from the fitted line beside it.
    ///
    /// The band is the interval claim itself and by area the larger half of the
    /// mark. Before this, it was filled identically either way: half the mark
    /// said "computed from rows outside this frame" and half went on asserting
    /// a confidence interval over exactly those rows.
    ///
    /// Counted on sub-alpha paths, so the fit line's own dashes cannot pay for
    /// the band's caveat — see [`band_and_fit_paths`].
    #[test]
    fn the_band_of_an_unrescoped_fit_is_drawn_differently_from_one_that_rescoped() {
        let (batch, cm, scales) = anscombe_fit();
        let renderer = RegressionRenderer::default();

        let mut solid = Scene::new();
        renderer.render(&mut solid, &batch, &cm, &scales, None);
        let mut dashed = Scene::new();
        renderer.render_beyond_frame(&mut dashed, &batch, &cm, &scales, None);

        let (solid_band, _) = band_and_fit_paths(&solid);
        let (dashed_band, _) = band_and_fit_paths(&dashed);

        assert_eq!(
            solid_band, 1,
            "a fit that rescoped draws its band as one filled polygon and nothing \
             else; this scene drew {solid_band} band paths, so the baseline the \
             comparison below rests on has moved"
        );
        assert!(
            dashed_band > solid_band,
            "the band drew {dashed_band} paths whether or not the fit outlived its \
             frame, so the caveat sits on the fitted line alone — the larger half of \
             the mark still asserts an interval over rows that are off screen"
        );
    }

    /// **The band's caveat is the fit's own dash, not a second vocabulary** —
    /// asserted as two separate claims, because they fail separately.
    ///
    /// The RHYTHM. Each band edge is a slightly bowed copy of the fitted line
    /// over the same x span, so at one shared 6-on/4-off period the two edges
    /// together must ink about twice the runs the line does. A period twice as
    /// coarse lands near 1×, one twice as fine near 4×, and a solid outline at
    /// two paths for the pair — none of those survive the bound.
    ///
    /// The INK. The set of colours the scene draws in does not change. The
    /// treatment moves texture and nothing else: `dash_polyline`'s own comment
    /// records why desaturation was refused for the line, and a band answering
    /// the caveat by fading, by thinning to some third alpha, or by reaching
    /// for a status hue would put a word in this set that the untreated scene
    /// does not hold. [`BAND_ALPHA`] records what else rides on the edge
    /// keeping the fill's own alpha, and why that one is not guarded by a test
    /// that fails.
    #[test]
    fn the_bands_caveat_is_the_fits_own_dash_and_not_a_second_vocabulary() {
        let (batch, cm, scales) = anscombe_fit();
        let renderer = RegressionRenderer::default();

        let mut solid = Scene::new();
        renderer.render(&mut solid, &batch, &cm, &scales, None);
        let mut dashed = Scene::new();
        renderer.render_beyond_frame(&mut dashed, &batch, &cm, &scales, None);

        let (solid_band, _) = band_and_fit_paths(&solid);
        let (dashed_band, dashed_fit) = band_and_fit_paths(&dashed);

        // The band's fill is one path in either scene; what is left is the edge.
        let edge_runs = dashed_band - solid_band;
        let ratio = edge_runs as f64 / dashed_fit as f64;
        assert!(
            (1.8..=2.6).contains(&ratio),
            "the two band edges inked {edge_runs} runs against the fitted line's \
             {dashed_fit} — {ratio:.2}× where one shared rhythm over two bowed \
             copies of the same span has to land near 2×. Near 1× is a coarser \
             period, near 4× a finer one, and a handful is a solid outline: any of \
             them is a second texture in a mark that is supposed to speak once"
        );

        let solid_inks: Vec<u32> = ink_census(&solid).into_keys().collect();
        let dashed_inks: Vec<u32> = ink_census(&dashed).into_keys().collect();
        assert_eq!(
            solid_inks, dashed_inks,
            "the treated mark draws in inks the untreated one does not. Only the \
             texture is allowed to move: a new word here is a fade, a third alpha, \
             or a hue this vocabulary has not earned"
        );
    }

    /// Whether a scene encodes at least one FILL, as against strokes only.
    ///
    /// vello packs "fill or stroke" into the top bit of its style stream's
    /// `flags_and_miter_limit` — `Style::FLAGS_STYLE_BIT`, 0 for a fill and 1
    /// for a stroke. The constant is public but sits on a type vello does not
    /// re-export, so it is written out here rather than imported. The test
    /// below proves the bit is being read the right way round before it trusts
    /// the answer.
    fn draws_a_fill(scene: &Scene) -> bool {
        const STYLE_BIT: u32 = 0x8000_0000;
        scene
            .encoding()
            .styles
            .iter()
            .any(|s| s.flags_and_miter_limit & STYLE_BIT == 0)
    }

    /// The same fit with `n` overridden.
    ///
    /// `n` is the one knob that turns the band off — below 3 the variance
    /// estimate has no degrees of freedom — without moving the fitted line,
    /// whose pixels are slope and intercept alone.
    fn with_n(batch: &RecordBatch, n: f64) -> RecordBatch {
        let idx = batch.schema().index_of("n").expect("n column");
        let mut cols = batch.columns().to_vec();
        cols[idx] = Arc::new(Float64Array::from(vec![n]));
        RecordBatch::try_new(batch.schema(), cols).expect("rebuilt batch")
    }

    /// **A band that wears the caveat still states its interval.** The dash is
    /// a texture on the boundary, not the loss of what the boundary encloses.
    ///
    /// Neither test above holds this. Both count band paths, and an
    /// implementation that dropped the fill and drew only the two dashed edges
    /// would satisfy them both — while being the "refuse to draw" answer that
    /// was rejected for the whole mark, applied to half of it. A reader would
    /// lose the interval on a gesture they read as a camera move, which is a
    /// worse state than the unqualified band this work started from.
    ///
    /// The `n = 2` scene is here to prove the measure discriminates: it
    /// suppresses the band and leaves a stroked line, so a `draws_a_fill` that
    /// answered yes to everything — the bit read the wrong way round — fails
    /// there instead of passing silently below.
    #[test]
    fn the_band_that_wears_the_caveat_still_states_its_interval() {
        let (batch, cm, scales) = anscombe_fit();
        let renderer = RegressionRenderer::default();

        let mut bandless = Scene::new();
        renderer.render_beyond_frame(&mut bandless, &with_n(&batch, 2.0), &cm, &scales, None);
        assert!(
            !draws_a_fill(&bandless),
            "a fit drawn with its band suppressed encodes nothing but strokes, yet \
             the fill probe says otherwise — it is not reading vello's style bit, so \
             the assertion below would pass on anything"
        );

        let mut dashed = Scene::new();
        renderer.render_beyond_frame(&mut dashed, &batch, &cm, &scales, None);
        assert!(
            draws_a_fill(&dashed),
            "the band that could not rescope has stopped being filled. Dashing its \
             edge is meant to qualify the interval, not withdraw it — a hollow \
             outline says the fit no longer states one at all"
        );

        // …and the fill is still the band's own, at the band's own alpha: one
        // sub-alpha path over and above the two dashed edges.
        let mut solid = Scene::new();
        renderer.render(&mut solid, &batch, &cm, &scales, None);
        let (solid_band, _) = band_and_fit_paths(&solid);
        assert_eq!(
            solid_band, 1,
            "the untreated band is supposed to be exactly one filled path at its own \
             alpha, got {solid_band}"
        );
    }

    /// Anscombe I as a one-row regression batch plus the scales the fit is
    /// sampled over — the fixture two tests share.
    fn anscombe_fit() -> (RecordBatch, ChannelMap, ScaleSet) {
        let xs = [10.0, 8.0, 13.0, 9.0, 11.0, 14.0, 6.0, 4.0, 12.0, 7.0, 5.0];
        let ys = [
            8.04, 6.95, 7.58, 8.81, 8.33, 9.96, 7.24, 4.26, 10.84, 4.82, 5.68,
        ];
        let n = xs.len() as f64;
        let x_bar = xs.iter().sum::<f64>() / n;
        let mean_y = ys.iter().sum::<f64>() / n;
        let sxx: f64 = xs.iter().map(|x| (x - x_bar).powi(2)).sum();
        let syy: f64 = ys.iter().map(|y| (y - mean_y).powi(2)).sum();
        let sxy: f64 = xs
            .iter()
            .zip(ys.iter())
            .map(|(x, y)| (x - x_bar) * (y - mean_y))
            .sum();
        let slope = sxy / sxx;
        let intercept = mean_y - slope * x_bar;

        let schema = Arc::new(Schema::new(vec![
            Field::new("slope", DataType::Float64, false),
            Field::new("intercept", DataType::Float64, false),
            Field::new("n", DataType::Float64, false),
            Field::new("x_bar", DataType::Float64, false),
            Field::new("sxx", DataType::Float64, false),
            Field::new("sxy", DataType::Float64, false),
            Field::new("syy", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![slope])),
                Arc::new(Float64Array::from(vec![intercept])),
                Arc::new(Float64Array::from(vec![n])),
                Arc::new(Float64Array::from(vec![x_bar])),
                Arc::new(Float64Array::from(vec![sxx])),
                Arc::new(Float64Array::from(vec![sxy])),
                Arc::new(Float64Array::from(vec![syy])),
            ],
        )
        .unwrap();

        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 20.0,
                range_start: 40.0,
                range_end: 600.0,
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 12.0,
                range_start: 450.0,
                range_end: 20.0,
            },
        );
        (batch, ChannelMap::new(), scales)
    }

    /// The pixel path the fit is stroked along, in the same 32 samples the
    /// renderer takes.
    fn sampled_fit_path(scales: &ScaleSet) -> Vec<(f64, f64)> {
        let x = scales.get(Channel::X).expect("x scale");
        let y = scales.get(Channel::Y).expect("y scale");
        let (lo, hi) = (x.domain_min().unwrap(), x.domain_max().unwrap());
        (0..32)
            .map(|i| {
                let t = f64::from(i) / 31.0;
                let xv = lo + (hi - lo) * t;
                (x.map_f64(xv), y.map_f64(0.5 * xv + 3.0))
            })
            .collect()
    }
}

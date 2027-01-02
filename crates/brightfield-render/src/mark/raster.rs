//! Raster mark renderer (`raster` binned 2D heatmap).

use arrow::record_batch::RecordBatch;
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{merge_cell_extent, ColourScale, Scale, ScaleSet, SequentialScheme};

use super::outline::outline_stroke;
use super::pixel_grid::{is_grid, PixelGridRenderer};
use super::specialist::Colouring;
use super::{column_as_f64, FillColour, HighlightState, MarkRenderer, DENSITY_COUNT_COL};

/// Minimum alpha for an occupied bin on the legacy single-hue fallback (when
/// no continuous Fill scale is present), so the sparsest cells stay visible.
pub(super) const RASTER_MIN_T: f64 = 0.15;

/// Sorted unique values from a nullable column, de-duplicated within a tolerance.
fn sorted_unique(vals: &[Option<f64>]) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for v in vals.iter().flatten() {
        if !out.iter().any(|u| (*u - *v).abs() < 1e-9) {
            out.push(*v);
        }
    }
    out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// The bin pitch (width of one bin, in data units). Equiwidth bin centres sit at
/// `lo + (bucket + 0.5)·w`, so every gap between two occupied centres is an
/// *integer multiple* of the width `w` — the pitch is therefore the GCD of the
/// gaps (their largest common divisor), which we recover as `min_gap / k` for the
/// smallest `k` whose quotient divides every gap.
///
/// This stays correct when NO two occupied bins are adjacent: with discrete data
/// and `bins` over-specified relative to the range, consecutive values can land in
/// buckets two-or-more apart, so the smallest gap alone would over-estimate the
/// width (a 2-apart gap reads as `2w`) and cells would over-cover the empty bins
/// between them. `None` for fewer than two distinct centres.
pub(super) fn bin_step(centres: &[f64]) -> Option<f64> {
    let gaps: Vec<f64> = centres
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|d| *d > 1e-9)
        .collect();
    let min_gap = gaps.iter().copied().fold(f64::INFINITY, f64::min);
    if !min_gap.is_finite() {
        return None;
    }
    // The width divides min_gap, so try min_gap/1, min_gap/2, … and take the first
    // (largest width) that divides every gap — that is their GCD. The common dense
    // case has an adjacent occupied pair, so k=1 (width == min_gap) hits immediately.
    // Cap k so extreme sparsity (>12-apart bins) degrades to min_gap rather than
    // float noise picking a spuriously tiny width.
    let divides = |w: f64, gap: f64| {
        let ratio = gap / w;
        (ratio - ratio.round()).abs() < 1e-6
    };
    for k in 1..=12 {
        let w = min_gap / f64::from(k);
        if gaps.iter().all(|g| divides(w, *g)) {
            return Some(w);
        }
    }
    Some(min_gap)
}

/// Union the ramp of a measured fill, `[lo, hi]`, into [`Channel::Fill`]. A ramp
/// already there keeps its stops, and a scale of categories is left as it is.
pub(super) fn merge_measured_ramp(
    scales: &mut ScaleSet,
    lo: f64,
    hi: f64,
    scheme: SequentialScheme,
) {
    merge_ramp(scales, Channel::Fill, lo, hi, scheme);
}

/// [`merge_measured_ramp`] into either colour channel.
pub(super) fn merge_ramp(
    scales: &mut ScaleSet,
    channel: Channel,
    lo: f64,
    hi: f64,
    scheme: SequentialScheme,
) {
    let merged = match scales.get(channel) {
        Some(Scale::Sequential {
            domain_min,
            domain_max,
            stops,
        }) => Scale::Sequential {
            domain_min: domain_min.min(lo),
            domain_max: domain_max.max(hi),
            stops: stops.clone(),
        },
        Some(Scale::Colour { .. }) => return,
        _ => Scale::Sequential {
            domain_min: lo,
            domain_max: hi,
            stops: scheme.stops(),
        },
    };
    scales.insert(channel, merged);
}

/// The column a raster's cells are coloured by when that is not their count.
fn measured_fill<'a>(channel_map: &'a ChannelMap, batch: &RecordBatch) -> Option<&'a str> {
    channel_map
        .get(Channel::Fill)
        .filter(|col| *col != DENSITY_COUNT_COL && batch.schema().index_of(col).is_ok())
}

/// Resolve the data-unit cell pitch for one raster axis.
///
/// When unnavigated and the enclosing plot fixed numeric ends on this axis, the
/// SQL lowerer binned into `grid_bins` equal cells over those bounds, so the
/// pitch is known even for a single occupied cell or widely spaced cells
/// (`sparse_and_single_cell_raster_uses_declared_grid_cell_size`). While
/// navigated (including live zoom previews where the rendered scale moves ahead
/// of a settled batch), occupied-centre `bin_step` takes precedence so cells do
/// not shrink or overlap, falling back to the scale span divided by `grid_bins`
/// for a single occupied cell (`navigated_raster_keeps_batch_cell_pitch_during_live_zoom`).
fn raster_cell_pitch(
    channel: Channel,
    centres: &[f64],
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<f64> {
    let known = match channel {
        Channel::X => channel_map.grid_cell_size().0,
        Channel::Y => channel_map.grid_cell_size().1,
        _ => None,
    };
    let is_time = matches!(scales.get(channel), Some(Scale::Time { .. }));
    if !is_time {
        if let Some(step) = known {
            if !scales.axis_navigated(channel) {
                return Some(step);
            }
            if let Some(observed) = bin_step(centres) {
                return Some(observed);
            }
            if let Some(scale) = scales.get(channel) {
                if let (Some(lo), Some(hi)) = (scale.domain_min(), scale.domain_max()) {
                    let bins = channel_map.grid_bins().unwrap_or(100);
                    if bins > 0 && hi > lo {
                        return Some((hi - lo) / bins as f64);
                    }
                }
            }
            return Some(step);
        }
    }
    bin_step(centres)
}

/// Renders a 2D count heatmap. The density lowerer emits `(x_centre, y_centre,
/// count)` for each OCCUPIED bin; this draws one filled cell per bin coloured by
/// its raw count through a sequential colour ramp — a true count → gradient
/// heatmap, no KDE smoothing.
///
/// The ramp is the Fill [`Scale::Sequential`] this mark's [`Self::augment_scales`]
/// builds from the count domain; `scheme` selects its colours. If the Fill scale
/// is somehow absent, `render` falls back to the legacy alpha-on-default-blue path.
///
/// A `fill:` that measures each cell (`{ avg: v }`, `{ argmax: [name, n] }`)
/// colours it by that value instead: a number through the ramp, a category in
/// its own colour.
#[derive(Debug, Clone, Copy, Default)]
pub struct RasterRenderer {
    /// The continuous colour scheme (default viridis).
    pub scheme: SequentialScheme,
}

impl RasterRenderer {
    /// What draws the cells a file sizes in pixels.
    fn in_pixels(&self) -> PixelGridRenderer {
        PixelGridRenderer {
            colouring: Colouring {
                scheme: self.scheme,
                colour_scale: ColourScale::default(),
            },
            gaps: true,
        }
    }
}

impl MarkRenderer for RasterRenderer {
    fn ramp_channels(&self) -> &'static [Channel] {
        &[Channel::Fill]
    }

    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        _highlight: Option<&HighlightState>,
    ) {
        if is_grid(batch) {
            self.in_pixels()
                .render(scene, batch, channel_map, scales, None);
            return;
        }
        let (Some(x_col), Some(y_col)) = (channel_map.get(Channel::X), channel_map.get(Channel::Y))
        else {
            return;
        };
        let (Some(x_scale), Some(y_scale)) = (scales.get(Channel::X), scales.get(Channel::Y))
        else {
            return;
        };
        let (Some(x_vals), Some(y_vals), Some(count_vals)) = (
            column_as_f64(batch, x_col),
            column_as_f64(batch, y_col),
            column_as_f64(batch, DENSITY_COUNT_COL),
        ) else {
            return;
        };

        // Bin pitch from the plot's declared grid domain when known, otherwise
        // recovered from the unique centres on each axis.
        let (Some(dx), Some(dy)) = (
            raster_cell_pitch(Channel::X, &sorted_unique(&x_vals), channel_map, scales),
            raster_cell_pitch(Channel::Y, &sorted_unique(&y_vals), channel_map, scales),
        ) else {
            return;
        };

        let max_count = count_vals.iter().flatten().cloned().fold(0.0_f64, f64::max);
        if max_count <= 0.0 {
            return;
        }

        // Prefer the Fill Sequential ramp (built by augment_scales). Its domain
        // spans [min_count, max_count] of the drawn cells, and each cell maps
        // directly through `map_continuous`, matching `DotRenderer`. A missing
        // or non-Sequential Fill scale falls back to alpha-on-default-blue, and
        // one written colour is as solid as its cell is full.
        let solid = channel_map.colour_in(Channel::Fill, scales.ink());
        let fill_ramp = match scales.get(Channel::Fill) {
            _ if solid.is_some() => None,
            Some(scale @ (Scale::Sequential { .. } | Scale::Ramp(_))) => Some(scale),
            _ => None,
        };
        let [cr, cg, cb, _] = scales.ink().mark_default.components;
        let measured = measured_fill(channel_map, batch).map(|col| {
            (
                column_as_f64(batch, col),
                FillColour::of(scales, channel_map, batch),
            )
        });
        let mut paint = Paint::of(channel_map, batch, outline_stroke());
        let plot = kurbo::Rect::new(
            x_scale.range_start(),
            y_scale.range_start(),
            x_scale.range_end(),
            y_scale.range_end(),
        )
        .abs();
        let picture = paint.begin_picture(scene, plot);
        for i in 0..batch.num_rows() {
            let (Some(cx), Some(cy), Some(count)) = (x_vals[i], y_vals[i], count_vals[i]) else {
                continue;
            };
            if count <= 0.0 {
                continue;
            }
            // Cell spans its centre ± half a bin, mapped to pixels.
            let xa = x_scale.map_f64(cx - dx / 2.0);
            let xb = x_scale.map_f64(cx + dx / 2.0);
            let ya = y_scale.map_f64(cy - dy / 2.0);
            let yb = y_scale.map_f64(cy + dy / 2.0);
            let (left, right) = (xa.min(xb), xa.max(xb));
            let (top, bottom) = (ya.min(yb), ya.max(yb));
            if !(left.is_finite() && right.is_finite() && top.is_finite() && bottom.is_finite()) {
                continue;
            }
            let colour = match (&measured, fill_ramp) {
                (Some((Some(values), categories)), Some(ramp)) => match values[i] {
                    Some(value) => Color::new(ramp.map_continuous(value)),
                    None => categories.resolve(i),
                },
                (Some((_, categories)), _) => categories.resolve(i),
                (None, Some(ramp)) => Color::new(ramp.map_continuous(count)),
                (None, None) if solid.is_some() => {
                    let ink = solid.unwrap_or(scales.ink().mark_default);
                    #[allow(clippy::cast_possible_truncation)]
                    ink.multiply_alpha((count / max_count).clamp(0.0, 1.0) as f32)
                }
                (None, None) => {
                    // Legacy fallback: single-hue with count-proportional alpha,
                    // floored at RASTER_MIN_T so every occupied cell is visible.
                    let t = (count / max_count).clamp(0.0, 1.0).max(RASTER_MIN_T) as f32;
                    Color::new([cr, cg, cb, t])
                }
            };
            let cell = kurbo::Rect::new(left, top, right, bottom);
            paint.fill(scene, i, &cell, colour);
        }
        Paint::end_picture(scene, picture);
    }

    /// Widen the linear x/y domains by half a bin so the outermost cells (which
    /// extend ±half a bin past their centres) fit inside the plot area rather
    /// than overflowing into the axis margins, and build the count → colour ramp
    /// under [`Channel::Fill`] so the legend plumbing picks it up.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        if is_grid(batch) {
            self.in_pixels()
                .augment_scales(scales, batch, channel_map, x_range, y_range);
            return;
        }
        for (channel, range) in [(Channel::X, x_range), (Channel::Y, y_range)] {
            let Some(col) = channel_map.get(channel) else {
                continue;
            };
            let Some(vals) = column_as_f64(batch, col) else {
                continue;
            };
            let centres = sorted_unique(&vals);
            if let (Some(step), Some(&lo), Some(&hi)) = (
                raster_cell_pitch(channel, &centres, channel_map, scales),
                centres.first(),
                centres.last(),
            ) {
                merge_cell_extent(scales, channel, lo - step / 2.0, hi + step / 2.0, range);
            }
        }

        if channel_map.colour(Channel::Fill).is_some() {
            return;
        }
        if let Some(col) = measured_fill(channel_map, batch) {
            let values = column_as_f64(batch, col).unwrap_or_default();
            let (lo, hi) = values
                .iter()
                .flatten()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(*v), hi.max(*v))
                });
            if lo.is_finite() && hi.is_finite() {
                merge_measured_ramp(scales, lo, hi, self.scheme);
            }
            return;
        }

        // Count → colour ramp under Fill, spanning [min_count, max_count] of
        // the drawn positive cells so no ramp colours go to values no cell
        // holds (matching `DotRenderer`). Generic column inference can't build
        // this — the count lives in the reserved `__bf_count` column, not the
        // mark's channel map.
        //
        // Merge rather than clobber: build_multi_mark_scene runs every mark's
        // augment_scales against one shared ScaleSet, so blind-inserting would
        // (a) destroy a sibling mark's categorical Colour Fill (a layered
        // `dot fill:<category>` + raster would lose its swatches), and (b) let a
        // second raster overwrite the first's domain. A co-rendered raster
        // unions its [min_count, max_count] domain (keeping the first's stops,
        // per union_scales); a non-Sequential Fill is left untouched — render
        // falls back to the legacy path for it, so the layered plot degrades
        // gracefully.
        if let Some(counts) = column_as_f64(batch, DENSITY_COUNT_COL) {
            let (lo, hi) = counts
                .iter()
                .flatten()
                .copied()
                .filter(|c| c.is_finite() && *c > 0.0)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), c| {
                    (lo.min(c), hi.max(c))
                });
            if lo.is_finite() && hi.is_finite() {
                let merged = match scales.get(Channel::Fill) {
                    Some(Scale::Sequential {
                        domain_min,
                        domain_max,
                        stops,
                    }) => Some(Scale::Sequential {
                        domain_min: domain_min.min(lo),
                        domain_max: domain_max.max(hi),
                        stops: stops.clone(),
                    }),
                    Some(_) => None, // a sibling's categorical Fill scale wins
                    None => Some(Scale::Sequential {
                        domain_min: lo,
                        domain_max: hi,
                        stops: self.scheme.stops(),
                    }),
                };
                if let Some(scale) = merged {
                    scales.insert(Channel::Fill, scale);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::Float64Array;
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::ink::ChartInk;
    use crate::scale::{infer_scales, Scale, ScaleSet, SequentialScheme};

    use super::super::tests::packed;
    use super::super::{count_scene_paths, DENSITY_COUNT_COL};
    use super::{bin_step, sorted_unique, MarkRenderer, RasterRenderer, RASTER_MIN_T};

    /// Four cells, each holding two rows, with `fill` as its measured value.
    fn measured(fill: Arc<dyn arrow::array::Array>) -> (RecordBatch, ChannelMap) {
        let numbers = |v: [f64; 4]| Arc::new(Float64Array::from(v.to_vec()));
        let batch = RecordBatch::try_from_iter([
            (
                "x",
                numbers([0.0, 0.0, 1.0, 1.0]) as Arc<dyn arrow::array::Array>,
            ),
            ("y", numbers([0.0, 1.0, 0.0, 1.0])),
            (DENSITY_COUNT_COL, numbers([2.0; 4])),
            ("__bf_ch_fill", fill),
        ])
        .expect("a batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "__bf_ch_fill".to_string());
        (batch, cm)
    }

    fn painted(batch: &RecordBatch, cm: &ChannelMap) -> (Vec<u32>, ScaleSet) {
        let (x, y) = ((40.0, 600.0), (450.0, 20.0));
        let raster = RasterRenderer::default();
        let mut scales = infer_scales(batch, cm, x, y);
        raster.augment_scales(&mut scales, batch, cm, x, y);
        let mut scene = Scene::new();
        raster.render(&mut scene, batch, cm, &scales, None);
        (scene.encoding().draw_data.clone(), scales)
    }

    #[test]
    fn a_category_measured_for_each_cell_colours_it() {
        let (batch, cm) = measured(Arc::new(arrow::array::StringArray::from(vec![
            "a", "b", "b", "a",
        ])));
        let (cells, scales) = painted(&batch, &cm);
        let fill = scales.get(Channel::Fill).expect("a fill scale");
        let of = |name: &str| packed(fill.map_colour(name).expect(name));
        assert_ne!(of("a"), of("b"));
        assert_eq!(cells, [of("a"), of("b"), of("b"), of("a")]);
    }

    #[test]
    fn a_number_measured_for_each_cell_reads_the_ramp_and_not_the_count() {
        let (batch, cm) = measured(Arc::new(Float64Array::from(vec![-1.0, 0.0, 1.0, 3.0])));
        let (cells, scales) = painted(&batch, &cm);
        let fill = scales.get(Channel::Fill).expect("a fill scale");
        assert_eq!(fill.domain_max(), Some(3.0));
        let want: Vec<u32> = [-1.0, 0.0, 1.0, 3.0]
            .into_iter()
            .map(|v| packed(fill.map_continuous(v)))
            .collect();
        assert_ne!(want[0], want[3]);
        assert_eq!(cells, want);
    }

    // bin_step recovers the true pitch as the GCD of the gaps, even when NO two
    // occupied bins are adjacent (the min-gap-only approach would over-estimate).
    #[test]
    fn raster_bin_step_recovers_pitch_from_sparse_centres() {
        // Occupied bins at 0, 2, 3 (bin at 1 empty): gaps {2, 1}, GCD 1.
        assert_eq!(bin_step(&[0.0, 2.0, 3.0]), Some(1.0));
        // No adjacent occupied pair: centres 2 & 3 buckets apart → gaps {0.9, 1.35}.
        // Min-gap alone would say 0.9 (2× too wide); the GCD recovers the true 0.45.
        let step = bin_step(&[0.0, 0.9, 2.25]).expect("recovers pitch");
        assert!(
            (step - 0.45).abs() < 1e-9,
            "GCD of {{0.9, 1.35}} is 0.45, got {step}"
        );
        assert_eq!(bin_step(&[10.0]), None, "one centre → no step");
        assert_eq!(
            sorted_unique(&[Some(2.0), None, Some(2.0), Some(1.0)]),
            vec![1.0, 2.0]
        );
    }

    // A raster draws one filled cell per occupied bin — a 3×3 grid → ≥9 fills.
    #[test]
    fn raster_renders_one_cell_per_bin() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let xs = vec![0.0, 1.0, 2.0, 0.0, 1.0, 2.0, 0.0, 1.0, 2.0];
        let ys = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0];
        let counts = vec![1.0, 4.0, 1.0, 4.0, 16.0, 4.0, 1.0, 4.0, 1.0];
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(xs)),
                Arc::new(Float64Array::from(ys)),
                Arc::new(Float64Array::from(counts)),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        RasterRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );

        let mut scene = Scene::new();
        RasterRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        assert!(
            count_scene_paths(&scene) >= 9,
            "raster on a 3×3 grid must emit ≥9 filled cells, got {}",
            count_scene_paths(&scene)
        );
    }
    // each occupied cell is coloured through the Fill Sequential ramp
    // (count → map_continuous) at full alpha, so the colours ACTUALLY ENCODED into
    // the scene are the ramp samples — probed via draw_data, not re-derived from
    // the Scale. With no Fill scale it falls back to the legacy alpha path.
    #[test]
    fn raster_colours_cells_through_ramp() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        // Two occupied bins on a diagonal (so each axis has ≥2 distinct centres
        // for the bin-pitch recovery) with very different counts (1 vs 100).
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 1.0])),
                Arc::new(Float64Array::from(vec![0.0, 1.0])),
                Arc::new(Float64Array::from(vec![1.0, 100.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        RasterRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );

        // Expected ramp samples, mapped directly through the [min, max] ramp.
        let ramp = scales.get(Channel::Fill).expect("fill ramp built");
        assert_eq!(
            (ramp.domain_min(), ramp.domain_max()),
            (Some(1.0), Some(100.0)),
            "fill ramp spans the drawn counts [min, max]"
        );
        let expect_low = ramp.map_continuous(1.0);
        let expect_high = ramp.map_continuous(100.0);
        // Both ramp samples carry full alpha (byte 255) and DIFFER in RGB.
        assert_eq!(expect_low[3], 1.0, "ramp colours are full-alpha");
        assert_eq!(expect_high[3], 1.0, "ramp colours are full-alpha");
        assert!(
            expect_low != expect_high,
            "ramp maps the two counts to distinct colours"
        );
        let stops = SequentialScheme::default().stops();
        assert_eq!(
            expect_low,
            *stops.first().expect("stops"),
            "the lowest drawn count maps to the ramp's first stop"
        );
        assert_eq!(
            expect_high,
            *stops.last().expect("stops"),
            "the highest drawn count maps to the ramp's last stop"
        );

        // Probe the colours ACTUALLY encoded into the scene: exactly the two cell
        // fills, and they equal the expected ramp samples byte-for-byte.
        let mut scene = Scene::new();
        RasterRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn,
            std::collections::HashSet::from([packed(expect_low), packed(expect_high)]),
            "the two cell fills are the ramp samples, not a constant hue or the fallback"
        );

        // Fallback: with the Fill scale removed, cells render through the legacy
        // default-blue path — same hue, count-proportional (floored) alpha.
        let mut no_fill = ScaleSet::new();
        no_fill.insert(Channel::X, scales.get(Channel::X).unwrap().clone());
        no_fill.insert(Channel::Y, scales.get(Channel::Y).unwrap().clone());
        let mut scene2 = Scene::new();
        RasterRenderer::default().render(&mut scene2, &batch, &cm, &no_fill, None);
        let [cr, cg, cb, _] = ChartInk::LIGHT.mark_default.components;
        let alpha_low = (1.0_f64 / 100.0).clamp(0.0, 1.0).max(RASTER_MIN_T) as f32;
        let fallback: std::collections::HashSet<u32> =
            scene2.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            fallback,
            std::collections::HashSet::from([
                packed([cr, cg, cb, alpha_low]),
                packed([cr, cg, cb, 1.0])
            ]),
            "fallback keeps the default-blue hue with count-proportional alpha"
        );
    }

    // Regression: a raster's augment_scales MERGES into the
    // shared Fill scale instead of clobbering it — a sibling's categorical Colour
    // survives, and two rasters union their zero-anchored domains.
    #[test]
    fn raster_augment_scales_merges_fill_not_clobber() {
        let make = |counts: Vec<f64>| {
            let schema = Arc::new(Schema::new(vec![
                Field::new("x_bin", DataType::Float64, false),
                Field::new("y_bin", DataType::Float64, false),
                Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
            ]));
            RecordBatch::try_new(
                schema,
                vec![
                    Arc::new(Float64Array::from(vec![0.0, 1.0])),
                    Arc::new(Float64Array::from(vec![0.0, 1.0])),
                    Arc::new(Float64Array::from(counts)),
                ],
            )
            .unwrap()
        };
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());

        // (a) A sibling mark's categorical Colour Fill is left untouched.
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".to_string(), "b".to_string()],
                palette: vec![[0.1, 0.2, 0.3, 1.0], [0.4, 0.5, 0.6, 1.0]],
            },
        );
        RasterRenderer::default().augment_scales(
            &mut scales,
            &make(vec![1.0, 9.0]),
            &cm,
            (0.0, 100.0),
            (100.0, 0.0),
        );
        match scales.get(Channel::Fill) {
            Some(Scale::Colour { categories, .. }) => assert_eq!(categories, &["a", "b"]),
            other => panic!("categorical Fill must survive a raster augment_scales, got {other:?}"),
        }

        // (b) Two rasters union their [min, max] domains ([3, 10] and [50, 100] → [3, 100]).
        let mut scales = ScaleSet::new();
        RasterRenderer::default().augment_scales(
            &mut scales,
            &make(vec![3.0, 10.0]),
            &cm,
            (0.0, 100.0),
            (100.0, 0.0),
        );
        RasterRenderer::default().augment_scales(
            &mut scales,
            &make(vec![50.0, 100.0]),
            &cm,
            (0.0, 100.0),
            (100.0, 0.0),
        );
        match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                ..
            }) => {
                assert!(
                    (domain_min - 3.0).abs() < f64::EPSILON,
                    "union keeps the lowest drawn count"
                );
                assert!(
                    (domain_max - 100.0).abs() < f64::EPSILON,
                    "union to the larger max"
                );
            }
            other => panic!("expected a unioned Sequential Fill, got {other:?}"),
        }
    }

    // Regression: render samples the ramp in the Fill ramp's OWN domain, not
    // the local batch max — so a smaller raster sharing a larger unioned domain
    // maps each count directly against the shared [min, max] domain.
    #[test]
    fn raster_render_samples_against_shared_ramp_domain() {
        let make = |counts: Vec<f64>| {
            let schema = Arc::new(Schema::new(vec![
                Field::new("x_bin", DataType::Float64, false),
                Field::new("y_bin", DataType::Float64, false),
                Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
            ]));
            RecordBatch::try_new(
                schema,
                vec![
                    Arc::new(Float64Array::from(vec![0.0, 1.0])),
                    Arc::new(Float64Array::from(vec![0.0, 1.0])),
                    Arc::new(Float64Array::from(counts)),
                ],
            )
            .unwrap()
        };
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());

        // Shared domain [20, 100] from big [50, 100] unioned with small [20, 40].
        let big = make(vec![50.0, 100.0]);
        let small = make(vec![20.0, 40.0]);
        let mut scales = infer_scales(&small, &cm, (40.0, 600.0), (450.0, 20.0));
        RasterRenderer::default().augment_scales(
            &mut scales,
            &big,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        RasterRenderer::default().augment_scales(
            &mut scales,
            &small,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        let ramp = scales.get(Channel::Fill).expect("shared ramp");
        assert_eq!(
            (ramp.domain_min(), ramp.domain_max()),
            (Some(20.0), Some(100.0)),
            "domain unioned to [20, 100]"
        );

        // Against the shared [20, 100] domain, count 20 is t = 0.0 and count 40
        // is t = 0.25 (not t = 1.0 as under the local batch [20, 40]).
        let mut scene = Scene::new();
        RasterRenderer::default().render(&mut scene, &small, &cm, &scales, None);
        let expect_lo = ramp.map_continuous(20.0);
        let expect_hi = ramp.map_continuous(40.0);
        assert!(
            expect_lo != expect_hi,
            "the two cells are distinct under the shared domain"
        );
        assert_ne!(
            expect_hi,
            ramp.map_continuous(100.0),
            "count 40 maps against the shared [20, 100] domain, not the local max"
        );
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn,
            std::collections::HashSet::from([packed(expect_lo), packed(expect_hi)]),
            "colours sample directly against the shared domain"
        );
    }

    // augment_scales widens the linear x/y domains by half a bin so the edge
    // cells (which extend ±half a bin past their centres) fit in the plot.
    #[test]
    fn raster_augment_scales_widens_domain_by_half_bin() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        // Centres 0,1,2 on both axes → bin pitch 1.0.
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 1.0, 2.0])),
                Arc::new(Float64Array::from(vec![0.0, 1.0, 2.0])),
                Arc::new(Float64Array::from(vec![1.0, 1.0, 1.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        RasterRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );

        match scales.get(Channel::X) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                ..
            }) => {
                assert!(
                    (domain_min - (-0.5)).abs() < 1e-9,
                    "x domain min widened to -0.5"
                );
                assert!(
                    (domain_max - 2.5).abs() < 1e-9,
                    "x domain max widened to 2.5"
                );
            }
            other => panic!("expected a widened linear x scale, got {other:?}"),
        }
    }

    // augment_scales builds a Fill Sequential spanning [min_count, max_count]
    // of the drawn positive counts with the scheme's stops (ignoring any
    // non-positive bin that `render` skips), alongside the x/y half-bin widening.
    #[test]
    fn raster_augment_scales_builds_fill_sequential() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        // Centres 0,1,2 on both axes; drawn counts 3, 7, 11 (plus a skipped 0) → domain [3, 11].
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 1.0, 2.0, 2.0])),
                Arc::new(Float64Array::from(vec![0.0, 1.0, 2.0, 0.0])),
                Arc::new(Float64Array::from(vec![3.0, 11.0, 7.0, 0.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        let renderer = RasterRenderer {
            scheme: SequentialScheme::Blues,
        };
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));

        match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            }) => {
                assert!(
                    (domain_min - 3.0).abs() < f64::EPSILON,
                    "domain_min == lowest drawn positive count"
                );
                assert!(
                    (domain_max - 11.0).abs() < f64::EPSILON,
                    "domain_max == max count"
                );
                assert_eq!(
                    stops,
                    &SequentialScheme::Blues.stops(),
                    "stops match the scheme"
                );
            }
            other => panic!("expected a Fill Sequential scale, got {other:?}"),
        }
        // The x/y half-bin widening still holds.
        assert_eq!(scales.get(Channel::X).unwrap().domain_min(), Some(-0.5));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_max(), Some(2.5));
    }

    // Regression: when a plot fixes numeric xDomain/yDomain ends on a raster,
    // `grid_cell_size` gives the exact SQL bin pitch so sparse or single-cell
    // rasters paint 1-cell rectangles instead of slabs spanning the gap.
    #[test]
    fn sparse_and_single_cell_raster_uses_declared_grid_cell_size() {
        let yaml = r#"
data:
  pts:
    - { px: 10, py: 20 }
plot:
  - mark: raster
    data: { from: pts }
    x: px
    y: py
xDomain: [0, 100]
yDomain: [0, 100]
"#;
        let spec = brightfield_spec::parse::parse_spec(yaml, brightfield_spec::parse::Format::Yaml)
            .expect("parses")
            .spec;
        let plot = match spec.root.as_ref().unwrap() {
            brightfield_spec::ast::Component::Plot(p) => p,
            _ => panic!("expected plot"),
        };
        let mark = match &plot.items[0] {
            brightfield_spec::ast::Component::Mark(m) => m,
            _ => panic!("expected mark"),
        };
        let cm = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
        assert_eq!(cm.grid_cell_size(), (Some(1.0), Some(1.0)));

        // Single occupied cell at (10.5, 20.5): with `grid_cell_size`, 1 cell
        // paints instead of bailing out on a missing bin pitch.
        let schema = Arc::new(Schema::new(vec![
            Field::new("px", DataType::Float64, false),
            Field::new("py", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let single = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(Float64Array::from(vec![10.5])),
                Arc::new(Float64Array::from(vec![20.5])),
                Arc::new(Float64Array::from(vec![3.0])),
            ],
        )
        .unwrap();
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 100.0,
                range_start: 100.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        RasterRenderer::default().augment_scales(
            &mut scales,
            &single,
            &cm,
            (0.0, 100.0),
            (100.0, 0.0),
        );
        let mut scene = Scene::new();
        RasterRenderer::default().render(&mut scene, &single, &cm, &scales, None);
        assert_eq!(
            scene.encoding().draw_tags.len(),
            1,
            "single occupied cell must render when grid_cell_size is known"
        );

        // Two widely separated cells at 10.5 and 50.5: pitch stays 1.0 (not 40.0).
        let sparse = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![10.5, 50.5])),
                Arc::new(Float64Array::from(vec![20.5, 60.5])),
                Arc::new(Float64Array::from(vec![1.0, 2.0])),
            ],
        )
        .unwrap();
        assert_eq!(
            super::raster_cell_pitch(Channel::X, &[10.5, 50.5], &cm, &scales),
            Some(1.0)
        );
        let mut sparse_scales = infer_scales(&sparse, &cm, (0.0, 100.0), (100.0, 0.0));
        RasterRenderer::default().augment_scales(
            &mut sparse_scales,
            &sparse,
            &cm,
            (0.0, 100.0),
            (100.0, 0.0),
        );
        assert_eq!(
            sparse_scales.get(Channel::X).unwrap().domain_min(),
            Some(10.0),
            "half-bin widening uses pitch 1.0 (10.5 - 0.5), not 40.0"
        );
    }

    #[test]
    fn navigated_raster_keeps_batch_cell_pitch_during_live_zoom() {
        let yaml = r#"
data:
  pts:
    - { px: 40, py: 40 }
plot:
  - mark: raster
    data: { from: pts }
    x: px
    y: py
xDomain: [0, 100]
yDomain: [0, 100]
"#;
        let spec = brightfield_spec::parse::parse_spec(yaml, brightfield_spec::parse::Format::Yaml)
            .expect("parses")
            .spec;
        let plot = match spec.root.as_ref().unwrap() {
            brightfield_spec::ast::Component::Plot(p) => p,
            _ => panic!("expected plot"),
        };
        let mark = match &plot.items[0] {
            brightfield_spec::ast::Component::Mark(m) => m,
            _ => panic!("expected mark"),
        };
        let cm = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 37.5,
                domain_max: 62.5,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        );
        scales.set_navigated();
        // Batch still holds [0, 100]-binned centres spaced by 1.0 during live zoom.
        assert_eq!(
            super::raster_cell_pitch(Channel::X, &[40.5, 41.5, 42.5], &cm, &scales),
            Some(1.0),
            "live zoom must preserve the batch's 1.0 bin pitch rather than shrinking to 0.25"
        );

        // Single-axis navigation (X navigated, Y unnavigated): sparse Y centres
        // at 10.5 and 60.5 still keep Y's declared 1.0 pitch instead of 50.0.
        let mut x_only = ScaleSet::new();
        x_only.set_navigated_axes(true, false);
        assert_eq!(
            super::raster_cell_pitch(Channel::Y, &[10.5, 60.5], &cm, &x_only),
            Some(1.0),
            "unnavigated Y axis retains its declared grid_cell_size under X-only navigation"
        );
    }
}

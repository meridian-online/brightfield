//! Heatmap mark renderer (`heatmap` KDE-smoothed density ramp).

use arrow::record_batch::RecordBatch;
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{merge_cell_extent, ColourScale, Scale, ScaleSet, SequentialScheme};

use super::density::{build_kde_grid_with_steps, kde_cell_steps};
use super::outline::outline_stroke;
use super::pixel_grid::{fit_group_ramp, is_grid, PixelGridRenderer};
use super::raster::bin_step;
use super::specialist::Colouring;
use super::{HighlightState, MarkRenderer};

/// Renders the KDE-smoothed 2D density field as ramp-filled grid cells — the
/// smoothed sibling of raster (density marks). Raster ramps the raw
/// `__bf_count` of each OCCUPIED bin; heatmap ramps the `build_kde_grid`
/// field over EVERY grid cell, so the plot reads as a continuous density
/// surface rather than discrete count tiles. Both register against the same
/// 2D density lowerer.
///
/// The ramp is the Fill [`Scale::Sequential`] this mark's
/// [`Self::augment_scales`] builds from the density domain (zero-anchored
/// `[0, max_density]`); `scheme` selects its colours and `bandwidth` (the
/// mark's attribute, in data units) overrides Silverman's rule on both axes.
/// If the Fill scale is somehow absent, `render` falls back to
/// alpha-on-default-blue like the density mark.
#[derive(Debug, Clone, Copy, Default)]
pub struct HeatmapRenderer {
    /// The continuous colour scheme (default viridis).
    pub scheme: SequentialScheme,
    /// Explicit KDE bandwidth in data units (both axes); Silverman per axis
    /// when absent.
    pub bandwidth: Option<f64>,
}

impl HeatmapRenderer {
    /// What draws the cells a file sizes in pixels.
    fn in_pixels(&self) -> PixelGridRenderer {
        PixelGridRenderer {
            colouring: Colouring {
                scheme: self.scheme,
                colour_scale: ColourScale::default(),
            },
            gaps: false,
        }
    }
}

impl MarkRenderer for HeatmapRenderer {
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
        let cell_steps = kde_cell_steps(channel_map, scales);
        let Some(grid) = build_kde_grid_with_steps(batch, x_col, y_col, self.bandwidth, cell_steps)
        else {
            return;
        };

        // Draw pitch per axis. The KDE lattice is DENSE (a
        // `first..last` run at the recovered `bin_step` pitch, interior gap bins
        // materialised), so `grid.dx`/`grid.dy` already ARE the true uniform
        // pitch. The `bin_step` recompute below is therefore a no-op on that
        // uniform lattice — kept only as a defensive belt (its GCD equals the
        // adjacent gap on any uniform run) so a future caller passing a
        // non-uniform grid still sizes the drawn cells truthfully.
        let draw_dx = bin_step(&grid.x_centres).unwrap_or(grid.dx);
        let draw_dy = bin_step(&grid.y_centres).unwrap_or(grid.dy);

        // One colour is as solid as the cell is dense. Otherwise prefer the Fill
        // Sequential ramp (built by augment_scales); a missing / non-Sequential
        // Fill scale falls back to alpha-on-default-blue.
        let solid = channel_map.colour_in(Channel::Fill, scales.ink());
        let fill_ramp = match scales.get(Channel::Fill) {
            _ if solid.is_some() => None,
            Some(scale @ (Scale::Sequential { .. } | Scale::Ramp(_))) => Some(scale),
            _ => None,
        };
        let [cr, cg, cb, ca] = solid.unwrap_or(scales.ink().mark_default).components;
        let mut paint = Paint::of(channel_map, batch, outline_stroke());
        let plot = kurbo::Rect::new(
            x_scale.range_start(),
            y_scale.range_start(),
            x_scale.range_end(),
            y_scale.range_end(),
        )
        .abs();
        let picture = paint.begin_picture(scene, plot);
        let (rows, cols) = (grid.rows(), grid.cols());
        for r in 0..rows {
            for c in 0..cols {
                let value = grid.density[r * cols + c];
                // Cell spans its centre ± half a bin, mapped to pixels.
                let cx = grid.x_centres[c];
                let cy = grid.y_centres[r];
                let xa = x_scale.map_f64(cx - draw_dx / 2.0);
                let xb = x_scale.map_f64(cx + draw_dx / 2.0);
                let ya = y_scale.map_f64(cy - draw_dy / 2.0);
                let yb = y_scale.map_f64(cy + draw_dy / 2.0);
                let (left, right) = (xa.min(xb), xa.max(xb));
                let (top, bottom) = (ya.min(yb), ya.max(yb));
                if !(left.is_finite() && right.is_finite() && top.is_finite() && bottom.is_finite())
                {
                    continue;
                }
                let colour = match fill_ramp {
                    // Sample the ramp in ITS OWN domain (which may be a union of
                    // co-rendered marks' domains). No occupancy floor here — the
                    // smoothed field is continuous, so the ramp's low end IS the
                    // zero-density background.
                    Some(ramp) => Color::new(ramp.map_continuous(value)),
                    None => {
                        let t = (value / grid.max_density).clamp(0.0, 1.0) as f32;
                        Color::new([cr, cg, cb, ca * t])
                    }
                };
                let cell = kurbo::Rect::new(left, top, right, bottom);
                paint.fill(scene, 0, &cell, colour);
            }
        }
        Paint::end_picture(scene, picture);
    }

    /// Widen the linear x/y domains by half a bin so the outermost cells fit
    /// inside the plot area, and build the density → colour ramp under
    /// [`Channel::Fill`] (zero-anchored `[0, max_density]`) so the legend
    /// plumbing picks it up. Merge-not-clobber mirrors
    /// [`super::RasterRenderer::augment_scales`]: a co-rendered Sequential unions its
    /// domain (keeping the first's stops); a sibling's categorical Colour Fill
    /// survives untouched.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        let channels = self.ramp_channels();
        fit_group_ramp(scales, batch, channel_map, channels, self.scheme);
        if is_grid(batch) {
            self.in_pixels()
                .augment_scales(scales, batch, channel_map, x_range, y_range);
            return;
        }
        let (Some(x_col), Some(y_col)) = (channel_map.get(Channel::X), channel_map.get(Channel::Y))
        else {
            return;
        };
        let cell_steps = kde_cell_steps(channel_map, scales);
        let Some(grid) = build_kde_grid_with_steps(batch, x_col, y_col, self.bandwidth, cell_steps)
        else {
            return;
        };

        // Same per-axis DRAW pitch as `render`. On the dense lattice this
        // equals `grid.dx`/`grid.dy` (a no-op recompute); kept in lockstep with
        // `render` so the half-bin widening matches the cells actually drawn.
        let draw_dx = bin_step(&grid.x_centres).unwrap_or(grid.dx);
        let draw_dy = bin_step(&grid.y_centres).unwrap_or(grid.dy);

        if let (Some(&x_lo), Some(&x_hi)) = (grid.x_centres.first(), grid.x_centres.last()) {
            merge_cell_extent(
                scales,
                Channel::X,
                x_lo - draw_dx / 2.0,
                x_hi + draw_dx / 2.0,
                x_range,
            );
        }
        if let (Some(&y_lo), Some(&y_hi)) = (grid.y_centres.first(), grid.y_centres.last()) {
            merge_cell_extent(
                scales,
                Channel::Y,
                y_lo - draw_dy / 2.0,
                y_hi + draw_dy / 2.0,
                y_range,
            );
        }

        if channel_map.colour(Channel::Fill).is_some() {
            return;
        }
        let merged = match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            }) => Some(Scale::Sequential {
                domain_min: domain_min.min(0.0),
                domain_max: domain_max.max(grid.max_density),
                stops: stops.clone(),
            }),
            Some(_) => None, // a sibling's categorical Fill scale wins
            None => Some(Scale::Sequential {
                domain_min: 0.0,
                domain_max: grid.max_density,
                stops: self.scheme.stops(),
            }),
        };
        if let Some(scale) = merged {
            scales.insert(Channel::Fill, scale);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::Arc;

    use arrow::array::Float64Array;
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::ink::ChartInk;
    use crate::scale::{infer_scales, Scale, ScaleSet, SequentialScheme};

    use super::super::density::build_kde_grid;
    use super::super::raster::bin_step;
    use super::super::tests::packed;
    use super::super::{count_scene_paths, DENSITY_COUNT_COL};
    use super::{HeatmapRenderer, MarkRenderer};

    /// The shared 3×3 density-lowerer fixture for the heatmap probes: a hot
    /// centre so the smoothed field has clearly distinct cell values.
    pub(in crate::mark) fn heatmap_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![
                    0.0, 1.0, 2.0, 0.0, 1.0, 2.0, 0.0, 1.0, 2.0,
                ])),
                Arc::new(Float64Array::from(vec![
                    0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0,
                ])),
                Arc::new(Float64Array::from(vec![
                    1.0, 4.0, 1.0, 4.0, 16.0, 4.0, 1.0, 4.0, 1.0,
                ])),
            ],
        )
        .unwrap()
    }

    // every KDE grid cell is coloured through the Fill Sequential ramp
    // (density → map_continuous) — the colours ACTUALLY ENCODED into the scene
    // are the ramp samples of the smoothed field (probed via draw_data, the #36
    // precedent), cells with different densities encode different colours, and
    // with no Fill scale the render falls back to alpha-on-default-blue. Driven by
    // the fixture — 8 SCRAMBLED rows with cell (2, 2) OMITTED — so the
    // "every cell" claim is falsifiable: an occupied-bins-only regression draws
    // 8 cells and misses the unoccupied cell's smoothed colour.
    // `1 * 3 + 1` is `row * width + col` for a 3-wide grid, not arithmetic to be
    // folded. Collapsing the `1 *` (clippy::identity_op) hides which cell the
    // "centre" is.
    #[allow(clippy::identity_op)]
    #[test]
    fn heatmap_colours_cells_through_ramp() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![
                    1.0, 0.0, 2.0, 0.0, 1.0, 2.0, 1.0, 0.0,
                ])),
                Arc::new(Float64Array::from(vec![
                    1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 2.0, 2.0,
                ])),
                Arc::new(Float64Array::from(vec![
                    16.0, 1.0, 1.0, 4.0, 4.0, 4.0, 4.0, 1.0,
                ])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());
        let renderer = HeatmapRenderer::default();
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));

        // Expected ramp samples over the smoothed field, exactly as render maps.
        let grid = build_kde_grid(&batch, "x_bin", "y_bin", None).expect("grid builds");
        let ramp = scales.get(Channel::Fill).expect("fill ramp built");
        let expected: std::collections::HashSet<u32> = grid
            .density
            .iter()
            .map(|v| packed(ramp.map_continuous(*v)))
            .collect();
        let centre = packed(ramp.map_continuous(grid.density[1 * 3 + 1]));
        let corner = packed(ramp.map_continuous(grid.density[0]));
        assert_ne!(
            centre, corner,
            "distinct densities encode distinct ramp colours"
        );
        // The UNOCCUPIED bin (2, 2): zero count, but the smoothed field is
        // positive there, so its ramp colour must be drawn like any other cell.
        let unoccupied_density = grid.density[2 * 3 + 2];
        assert!(
            unoccupied_density > 0.0,
            "the smoothed field is positive at the unoccupied bin"
        );
        let unoccupied = packed(ramp.map_continuous(unoccupied_density));

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene),
            9,
            "heatmap fills EVERY grid cell (9 on a 3×3 with only 8 occupied bins), \
             not just occupied bins"
        );
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn, expected,
            "the cell fills are the ramp samples of the smoothed field"
        );
        assert!(
            drawn.contains(&unoccupied),
            "the unoccupied bin's smoothed ramp colour is drawn — an \
             occupied-bins-only regression fails here"
        );

        // Fallback: no Fill scale → the default blue with density-proportional alpha.
        let mut no_fill = ScaleSet::new();
        no_fill.insert(Channel::X, scales.get(Channel::X).unwrap().clone());
        no_fill.insert(Channel::Y, scales.get(Channel::Y).unwrap().clone());
        let mut scene2 = Scene::new();
        renderer.render(&mut scene2, &batch, &cm, &no_fill, None);
        let [cr, cg, cb, _] = ChartInk::LIGHT.mark_default.components;
        let fallback_expected: std::collections::HashSet<u32> = grid
            .density
            .iter()
            .map(|v| packed([cr, cg, cb, (v / grid.max_density).clamp(0.0, 1.0) as f32]))
            .collect();
        let fallback: std::collections::HashSet<u32> =
            scene2.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            fallback, fallback_expected,
            "fallback keeps the default-blue hue with density-proportional alpha"
        );
    }

    // augment_scales builds a Fill Sequential zero-anchored at
    // [0, max_density] with the scheme's stops, widens x/y by half a bin to the
    // grid extent, and merges rather than clobbers (a sibling's categorical
    // Colour Fill survives) — mirroring raster's augment_scales contract.
    #[test]
    fn heatmap_augment_scales_builds_zero_anchored_fill() {
        let batch = heatmap_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());
        let renderer = HeatmapRenderer {
            scheme: SequentialScheme::Blues,
            bandwidth: None,
        };
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let grid = build_kde_grid(&batch, "x_bin", "y_bin", None).expect("grid builds");
        match scales.get(Channel::Fill) {
            Some(Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            }) => {
                assert!(
                    (domain_min - 0.0).abs() < f64::EPSILON,
                    "domain zero-anchored"
                );
                assert!(
                    (domain_max - grid.max_density).abs() < f64::EPSILON,
                    "domain_max == max smoothed density"
                );
                assert_eq!(
                    stops,
                    &SequentialScheme::Blues.stops(),
                    "stops match the scheme"
                );
            }
            other => panic!("expected a Fill Sequential scale, got {other:?}"),
        }
        // x/y widened by half a bin past the outermost centres (0..2, pitch 1).
        assert_eq!(scales.get(Channel::X).unwrap().domain_min(), Some(-0.5));
        assert_eq!(scales.get(Channel::X).unwrap().domain_max(), Some(2.5));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_min(), Some(-0.5));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_max(), Some(2.5));

        // A sibling mark's categorical Colour Fill is left untouched.
        let mut with_colour = ScaleSet::new();
        with_colour.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".to_string(), "b".to_string()],
                palette: vec![[0.1, 0.2, 0.3, 1.0], [0.4, 0.5, 0.6, 1.0]],
            },
        );
        renderer.augment_scales(&mut with_colour, &batch, &cm, (40.0, 600.0), (450.0, 20.0));
        match with_colour.get(Channel::Fill) {
            Some(Scale::Colour { categories, .. }) => assert_eq!(categories, &["a", "b"]),
            other => {
                panic!("categorical Fill must survive a heatmap augment_scales, got {other:?}")
            }
        }
    }

    // the mark's `bandwidth` attribute reaches kde_2d through the
    // renderer — an explicit bandwidth renders a DIFFERENT field than the
    // Silverman fallback, and exactly the field build_kde_grid produces for it.
    #[test]
    fn heatmap_bandwidth_attr_reaches_kde() {
        let batch = heatmap_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());

        let render_with = |renderer: &HeatmapRenderer| {
            let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
            renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));
            let mut scene = Scene::new();
            renderer.render(&mut scene, &batch, &cm, &scales, None);
            let drawn: std::collections::HashSet<u32> =
                scene.encoding().draw_data.iter().copied().collect();
            (drawn, scales)
        };

        let explicit = HeatmapRenderer {
            scheme: SequentialScheme::default(),
            bandwidth: Some(0.5),
        };
        let (drawn_explicit, scales_explicit) = render_with(&explicit);
        let (drawn_silverman, _) = render_with(&HeatmapRenderer::default());
        assert_ne!(
            drawn_explicit, drawn_silverman,
            "an explicit bandwidth changes the rendered field vs the Silverman fallback"
        );

        // The explicit render equals the ramp samples of build_kde_grid(Some(0.5)).
        let grid = build_kde_grid(&batch, "x_bin", "y_bin", Some(0.5)).expect("grid builds");
        let ramp = scales_explicit.get(Channel::Fill).expect("fill ramp built");
        let expected: std::collections::HashSet<u32> = grid
            .density
            .iter()
            .map(|v| packed(ramp.map_continuous(*v)))
            .collect();
        assert_eq!(
            drawn_explicit, expected,
            "bandwidth threads through to the drawn field"
        );
    }

    // build_kde_grid materialises a DENSE first..last lattice at the
    // recovered pitch — unoccupied interior bins carry zero mass. x centres
    // {0.5, 15.5, 16.5} have a TRUE pitch of 1 (the GCD of the gaps {15, 1}),
    // so the grid now spans {0.5, 1.5, ..., 16.5} (17 columns) at grid.dx == 1
    // rather than the old three-column grid whose naive first-gap pitch read 15.
    // The draw already recovered the pitch; the fix moves the SMOOTHED lattice
    // onto the same true geometry (the deliberate density-family re-baseline).
    #[test]
    fn heatmap_gapped_centres_cells_drawn_at_recovered_pitch() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x_bin", DataType::Float64, false),
            Field::new("y_bin", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.5, 15.5, 16.5, 0.5])),
                Arc::new(Float64Array::from(vec![0.5, 1.5, 0.5, 1.5])),
                Arc::new(Float64Array::from(vec![1.0, 4.0, 2.0, 3.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x_bin".to_string());
        cm.insert(Channel::Y, "y_bin".to_string());

        let grid = build_kde_grid(&batch, "x_bin", "y_bin", None).expect("grid builds");
        assert_eq!(
            grid.dx, 1.0,
            "the dense lattice carries the recovered pitch 1"
        );
        assert_eq!(
            grid.x_centres.len(),
            17,
            "dense first..last lattice materialises the gap bins"
        );
        assert_eq!(
            bin_step(&grid.x_centres),
            Some(1.0),
            "the dense lattice is uniform at the true pitch"
        );

        // Identity scales (domain == pixel range), so drawn coordinates ARE data
        // units and the encoded f32 coordinate stream can be read back directly.
        let identity = |hi: f64| Scale::Linear {
            domain_min: 0.0,
            domain_max: hi,
            range_start: 0.0,
            range_end: hi,
            tuning: Default::default(),
        };
        let mut scales = ScaleSet::new();
        scales.insert(Channel::X, identity(20.0));
        scales.insert(Channel::Y, identity(20.0));
        let mut scene = Scene::new();
        HeatmapRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        // path_data is the packed f32 coordinate stream (vello 0.9 stores it as
        // u32 bit patterns); quantise to quarter-units for exact set membership.
        let coords: std::collections::HashSet<i64> = scene
            .encoding()
            .path_data
            .iter()
            .map(|w| (f32::from_bits(*w) as f64 * 4.0).round() as i64)
            .collect();
        let has = |v: f64| coords.contains(&((v * 4.0).round() as i64));
        // Every cell spans its centre ± half the recovered pitch: the first cell
        // (centre 0.5) has edges 0 and 1, the sparse cells keep 1-wide edges too.
        assert!(
            has(0.0) && has(1.0),
            "first cell drawn at the recovered pitch 1"
        );
        assert!(
            has(15.0) && has(17.0),
            "sparse cells drawn at the recovered pitch 1"
        );
        // The dense lattice tiles the whole span at unit pitch: interior gap bins
        // are materialised (zero mass) and drawn, so an interior edge like 8.0
        // is a genuine cell boundary now — but nothing spills past the [0, 17]
        // lattice bounds (the old gap-naive smear reached 0.5 ± 7.5 → -7 and 8).
        assert!(
            has(8.0),
            "interior gap bins are materialised in the dense lattice"
        );
        assert!(
            !has(-7.0) && !has(24.0),
            "no cell spills past the dense lattice bounds"
        );

        // augment_scales widens the axes by half the SAME recovered pitch, so
        // the domain hugs the drawn cells: x [0, 17], y [0, 2].
        let mut aug = ScaleSet::new();
        HeatmapRenderer::default().augment_scales(&mut aug, &batch, &cm, (0.0, 20.0), (0.0, 20.0));
        assert_eq!(aug.get(Channel::X).unwrap().domain_min(), Some(0.0));
        assert_eq!(aug.get(Channel::X).unwrap().domain_max(), Some(17.0));
        assert_eq!(aug.get(Channel::Y).unwrap().domain_min(), Some(0.0));
        assert_eq!(aug.get(Channel::Y).unwrap().domain_max(), Some(2.0));
    }
}

//! Hexgrid mark renderer (`hexgrid` decorative dataless hex mesh).

use arrow::record_batch::RecordBatch;
use kurbo::BezPath;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{HexLattice, Scale, ScaleSet};

use super::hexbin::HexbinRenderer;
use super::{HighlightState, MarkRenderer};

/// Default `binWidth` (pixels) — matches the hexbin default so a sibling
/// overlays on-lattice.
pub(super) const DEFAULT_HEX_BIN_WIDTH: f64 = 20.0;

/// Mesh stroke width. The COLOUR comes from
/// [`ChartInk::hexgrid_stroke`](crate::ink::ChartInk::hexgrid_stroke) on the
/// `ScaleSet` this renderer is handed, as the rest of the canvas's paints do —
/// `every_registered_mark_repaints_when_the_mode_changes` is the test that
/// holds that of all of them. Spec-level `stroke`/`strokeOpacity` attrs are
/// still deferred on the literal-colour substrate (the contour precedent).
const HEXGRID_STROKE_WIDTH: f64 = 0.75;

/// Renders a decorative pointy-top hex MESH across the plot area at `binWidth`
/// px — the dataless sibling of hexbin. Ignoring the (singleton) batch, it draws
/// in spec order (before a later hexbin) in one of two modes:
///
/// - **Sibling** — when a hexbin has established RAW-anchored widened data
///   scales, the mesh is the hexbin lattice reconstructed from those scales and
///   drawn through them (the private `sibling_lattice`), so the hexbin overlays
///   it EXACTLY on-lattice (same pitch and phase, not merely the same
///   `binWidth`).
///   Drawing the mesh in raw pixel space at `binWidth` would drift, because the
///   hexbin's centres travel through the half-hex-widened scales.
/// - **Standalone** — a dataless hexgrid-only spec has no widening to invert:
///   [`Self::augment_scales`] synthesises unit x/y scales and the mesh is the
///   plot-corner pixel lattice at `binWidth`.
#[derive(Debug, Clone, Copy)]
pub struct HexgridRenderer {
    /// Hex `binWidth` in pixels (horizontal centre spacing).
    pub bin_width: f64,
}

impl Default for HexgridRenderer {
    fn default() -> Self {
        Self {
            bin_width: DEFAULT_HEX_BIN_WIDTH,
        }
    }
}

/// The pixel range `(start, end)` a scale maps onto, for the positional scales.
fn scale_pixel_range(scale: &Scale) -> Option<(f64, f64)> {
    (scale.number_type().is_some() || matches!(scale, Scale::Time { .. } | Scale::Band { .. }))
        .then(|| (scale.range_start(), scale.range_end()))
}

/// `(domain_min, domain_max, range_start, range_end)` of a linear scale — the
/// hexbin-widened positional scales the hexgrid rides. `None` for any other
/// scale kind (the hexgrid then falls back to its plot-corner pixel mesh).
fn linear_parts(scale: &Scale) -> Option<(f64, f64, f64, f64)> {
    match scale {
        Scale::Linear {
            domain_min,
            domain_max,
            range_start,
            range_end,
            ..
        } => Some((*domain_min, *domain_max, *range_start, *range_end)),
        _ => None,
    }
}

/// The hexbin lattice recovered in DATA units from a pair of hexbin-WIDENED
/// positional scales, so a sibling hexgrid mesh coincides with the hexbin's
/// hexes exactly rather than drifting in pitch and phase.
///
/// The hexbin lowerer bins in RAW plot-pixel space (`px = (x-xmin)/xspan·W`),
/// anchoring hex (0,0) at data `(xmin, ymin)`, then `augment_scales` widens the
/// domain by one constant half-hex per axis, RAW-anchored: `[xmin - dx,
/// xmax + dx]`. That widening is exact and invertible — given the widened
/// domain, the pixel range `W`/`H`, and `binWidth`, we recover the raw data
/// extent `[xmin, xmax]` the lowerer binned over (bit-exact because the domain
/// is anchored on that extent, NOT on quantised occupied centres), regenerate
/// the raw-pixel lattice anchored at (0,0) — so the row stagger matches the
/// lowerer bit-for-bit — and map each centre back to data. The mesh is then
/// drawn through the SAME scales as the hexes, so they land together. See the
/// hexgrid alignment probe.
///
/// The exactness holds on the FRESH / static-scale path (a plot's initial
/// build, and any rebuild that re-derives the scales from the re-executed
/// batch). It relies on the widened domain matching the batch the mesh is drawn
/// against. Under the live ANCHORED path (`anchor_scales`'s widen-only union,
/// which holds the launch domain while data widens) a rebuild whose binning
/// EXTENT changed while the held domain did not would make the reconstruction
/// invert a stale domain and the mesh drift (~9.6px measured). That is
/// unreachable today — selection cross-filters wrap in an outer `Filter` and do
/// NOT re-bin, `binWidth` is literal-only, and no example composes a
/// param-driven `data.filter` on a hexbin — so it is a documented limit, not a
/// regression; revisit if binWidth/extent ever become param-driven.
struct SiblingLattice {
    bin_width: f64,
    /// Raw data extent (un-widened) the lowerer binned over.
    xmin_raw: f64,
    xspan_raw: f64,
    ymin_raw: f64,
    yspan_raw: f64,
    /// Raw plot pixel extent (the scale range magnitude, unchanged by widening).
    w: f64,
    h: f64,
    /// Constant hex half-extents in data units (equal to the lowerer's emitted
    /// `__bf_hex_dx`/`__bf_hex_dy`).
    dx_data: f64,
    dy_data: f64,
}

impl SiblingLattice {
    /// Hex centres in DATA units, over the raw plot rect (with the one-cell
    /// margin `lattice_centres` adds), ready to map through the shared scales.
    fn data_centres(&self) -> Vec<(f64, f64)> {
        HexgridRenderer::lattice_centres(0.0, self.w, 0.0, self.h, self.bin_width)
            .into_iter()
            .map(|(px, py)| {
                (
                    self.xmin_raw + px * self.xspan_raw / self.w,
                    self.ymin_raw + py * self.yspan_raw / self.h,
                )
            })
            .collect()
    }
}

impl HexgridRenderer {
    /// Pointy-top hex centres (pixel space) covering the rect `[x0,x1]×[y0,y1]`
    /// at `bin_width`, with a one-cell margin so the clip trims cleanly. Rows are
    /// `dy = 1.5·size` apart (`size = bin_width/√3`), odd rows offset by half a
    /// horizontal step (`dx = bin_width`) — the d3-hexbin / Observable Plot mesh.
    fn lattice_centres(x0: f64, x1: f64, y0: f64, y1: f64, bin_width: f64) -> Vec<(f64, f64)> {
        let sqrt3 = 1.732_050_807_568_877_2_f64;
        let size = bin_width / sqrt3;
        let dx = bin_width;
        let dy = 1.5 * size;
        if !(dx > 0.0 && dy > 0.0) {
            return Vec::new();
        }
        let (lo_x, hi_x) = (x0.min(x1), x0.max(x1));
        let (lo_y, hi_y) = (y0.min(y1), y0.max(y1));
        let mut out = Vec::new();
        let j_max = ((hi_y - lo_y) / dy).ceil() as i64 + 1;
        let i_max = ((hi_x - lo_x) / dx).ceil() as i64 + 1;
        for j in -1..=j_max {
            let cy = lo_y + (j as f64) * dy;
            let offset = if j.rem_euclid(2) == 1 { dx / 2.0 } else { 0.0 };
            for i in -1..=i_max {
                let cx = lo_x + offset + (i as f64) * dx;
                out.push((cx, cy));
            }
        }
        out
    }

    /// Recover the sibling-hexbin lattice from the RAW-anchored widened scales,
    /// so the mesh rides the hexbin's exact hexes. Over a navigated frame the
    /// domains are the reader's and invert to nothing, so the lattice the
    /// hexbin `recorded` there is read instead. Returns `None` — falling back
    /// to the plot-corner pixel mesh — when there is no sibling to align to: the
    /// scales are the synthesised unit `[0,1]` scales of a DATALESS standalone
    /// hexgrid, are non-linear, or the geometry is degenerate.
    ///
    /// KNOWN v1 LIMIT: the trigger is "linear, non-unit, non-degenerate scales",
    /// NOT "a hexbin sibling exists" — the renderer has no cross-mark visibility.
    /// So a hexgrid co-plotted with a NON-hexbin mark (a dot/scatter) that
    /// established a plain data domain would reconstruct a spurious hex lattice
    /// from THAT mark's (un-hex-widened) domain instead of the plot-corner mesh.
    /// The mesh would still be a plausible hex grid, just not the plot-corner
    /// one. Distinguishing a hexbin-widened domain from any other needs a
    /// cross-mark seam we deliberately do not build here; the ratified use is
    /// hexgrid + hexbin, where this is correct. Revisit if hexgrid-over-non-
    /// hexbin becomes a supported composition.
    // clippy::neg_cmp_op_on_partial_ord flags `!(b > 0.0)`. That form is the
    // point: these are f64s that reach here from scale inversion and from a
    // user-supplied `binWidth`, so NaN is reachable. `!(b > 0.0)` rejects NaN;
    // the suggested `b <= 0.0` accepts it and lets a NaN lattice pitch through.
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    fn sibling_lattice(
        &self,
        x_scale: &Scale,
        y_scale: &Scale,
        recorded: Option<HexLattice>,
    ) -> Option<SiblingLattice> {
        if let Some(lattice) = recorded {
            return self.recorded_lattice(lattice);
        }
        let (x0d, x1d, rsx, rex) = linear_parts(x_scale)?;
        let (y0d, y1d, rsy, rey) = linear_parts(y_scale)?;
        // A dataless standalone hexgrid: augment_scales wrote the exact unit
        // scales below, so bit-exact equality against its own constants is the
        // signal (a hexbin-widened data domain is never exactly [0,1]). Keep the
        // plot-corner pixel mesh — there is no widening to invert.
        let is_unit = |lo: f64, hi: f64| lo == 0.0 && hi == 1.0;
        if is_unit(x0d, x1d) && is_unit(y0d, y1d) {
            return None;
        }
        let b = self.bin_width;
        if !(b > 0.0) {
            return None;
        }
        let sqrt3 = 1.732_050_807_568_877_2_f64;
        let size = b / sqrt3;
        let w = (rex - rsx).abs();
        let h = (rey - rsy).abs();
        let span_x = x1d - x0d;
        let span_y = y1d - y0d;
        if !(w > 0.0 && h > 0.0 && span_x > 0.0 && span_y > 0.0) {
            return None;
        }
        // Un-widen: augment added one half-hex (data units) per side, RAW-
        // anchored — `widened_span = raw_span + 2·half`, half = (px_half/plot)·
        // raw_span (half-width binWidth/2 px on x, half-height size px on y).
        // Solving for the raw span/half recovers the lowerer's raw affine
        // exactly; the recovered `dx_data`/`dy_data` equal its emitted
        // `__bf_hex_dx`/`_dy`, and `xmin_raw`/`ymin_raw` its raw `min`.
        let dx_data = (b / 2.0) * span_x / (w + b);
        let dy_data = size * span_y / (h + 2.0 * size);
        Some(SiblingLattice {
            bin_width: b,
            xmin_raw: x0d + dx_data,
            xspan_raw: span_x - 2.0 * dx_data,
            ymin_raw: y0d + dy_data,
            yspan_raw: span_y - 2.0 * dy_data,
            w,
            h,
            dx_data,
            dy_data,
        })
    }
}

impl HexgridRenderer {
    /// The sibling-hexbin lattice from the one the hexbin recorded over a
    /// navigated frame ([`HexLattice`]), where the domains are the reader's
    /// frame and inverting them would place the mesh against the frame's
    /// corner. The lowerer's half-width is `binWidth/2` pixels and its
    /// half-height `binWidth/√3` pixels of the plot it binned on, so the
    /// recorded half-extents give back that plot's pixel size.
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    fn recorded_lattice(&self, lattice: HexLattice) -> Option<SiblingLattice> {
        let b = self.bin_width;
        if !(b > 0.0) {
            return None;
        }
        let sqrt3 = 1.732_050_807_568_877_2_f64;
        let size = b / sqrt3;
        let xspan_raw = lattice.x_max - lattice.x_min;
        let yspan_raw = lattice.y_max - lattice.y_min;
        let w = (b / 2.0) * xspan_raw / lattice.half_width;
        let h = size * yspan_raw / lattice.half_height;
        if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) {
            return None;
        }
        Some(SiblingLattice {
            bin_width: b,
            xmin_raw: lattice.x_min,
            xspan_raw,
            ymin_raw: lattice.y_min,
            yspan_raw,
            w,
            h,
            dx_data: lattice.half_width,
            dy_data: lattice.half_height,
        })
    }
}

impl MarkRenderer for HexgridRenderer {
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
        let mesh = Self {
            bin_width: channel_map.style().bin_width.unwrap_or(self.bin_width),
        };
        let paint = Paint::of(channel_map, batch, kurbo::Stroke::new(HEXGRID_STROKE_WIDTH));
        let colour = channel_map
            .colour_in(Channel::Stroke, scales.ink())
            .unwrap_or(scales.ink().hexgrid_stroke);

        if let Some(lat) = mesh.sibling_lattice(x_scale, y_scale, scales.hex_lattice()) {
            // Sibling hexbin: draw the mesh in DATA units and map through the
            // shared (widened) scales, so it coincides with the hexbin's hexes.
            for (cx, cy) in lat.data_centres() {
                let verts = HexbinRenderer::hex_vertices(cx, cy, lat.dx_data, lat.dy_data);
                let mut mapped = verts
                    .iter()
                    .map(|(vx, vy)| (x_scale.map_f64(*vx), y_scale.map_f64(*vy)));
                let Some(first) = mapped.next() else { continue };
                if !(first.0.is_finite() && first.1.is_finite()) {
                    continue;
                }
                let mut path = BezPath::new();
                path.move_to(first);
                let mut ok = true;
                for p in mapped {
                    if !(p.0.is_finite() && p.1.is_finite()) {
                        ok = false;
                        break;
                    }
                    path.line_to(p);
                }
                if ok {
                    path.close_path();
                    paint.stroke(scene, 0, &path, colour);
                }
            }
            return;
        }

        // Standalone (dataless) hexgrid: plot-corner pixel mesh at binWidth.
        let (Some((x0, x1)), Some((y0, y1))) =
            (scale_pixel_range(x_scale), scale_pixel_range(y_scale))
        else {
            return;
        };
        let sqrt3 = 1.732_050_807_568_877_2_f64;
        let size = mesh.bin_width / sqrt3;
        let (dx, dy) = (mesh.bin_width / 2.0, size); // half-width, half-height
        for (cx, cy) in Self::lattice_centres(x0, x1, y0, y1, mesh.bin_width) {
            let verts = HexbinRenderer::hex_vertices(cx, cy, dx, dy);
            let mut path = BezPath::new();
            path.move_to(verts[0]);
            for v in &verts[1..] {
                path.line_to(*v);
            }
            path.close_path();
            paint.stroke(scene, 0, &path, colour);
        }
    }

    /// Synthesise unit x/y linear scales when none exist, so a DATALESS
    /// hexgrid-only spec still has a plot-area pixel rect to draw the mesh in.
    /// When a sibling mark (e.g. hexbin) has already established data-driven x/y
    /// scales, this is a no-op — `render` then reconstructs the mesh from those
    /// scales (the private `sibling_lattice`) so it stays exactly on-lattice.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        _batch: &RecordBatch,
        _channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        if scales.get(Channel::X).is_none() {
            scales.insert(
                Channel::X,
                Scale::Linear {
                    domain_min: 0.0,
                    domain_max: 1.0,
                    range_start: x_range.0,
                    range_end: x_range.1,
                    tuning: crate::scale::Tuning::PLAIN,
                },
            );
        }
        if scales.get(Channel::Y).is_none() {
            scales.insert(
                Channel::Y,
                Scale::Linear {
                    domain_min: 0.0,
                    domain_max: 1.0,
                    range_start: y_range.0,
                    range_end: y_range.1,
                    tuning: crate::scale::Tuning::PLAIN,
                },
            );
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
    use crate::scale::{infer_scales, Scale, ScaleSet};

    use super::super::hexbin::{
        HexbinRenderer, HEX_DX_COL, HEX_DY_COL, HEX_X0_COL, HEX_X1_COL, HEX_Y0_COL, HEX_Y1_COL,
    };
    use super::super::{count_scene_paths, DENSITY_COUNT_COL};
    use super::{HexgridRenderer, MarkRenderer};

    /// A singleton batch, as the hexgrid lowerer emits (one row, no positional
    /// columns) — the renderer draws from the plot extent, not this batch.
    fn hexgrid_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![Field::new(
            "__bf_hexgrid",
            DataType::Int64,
            false,
        )]));
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow::array::Int64Array::from(vec![1]))],
        )
        .unwrap()
    }

    /// A ScaleSet with linear x/y scales over a known plot-area pixel rect.
    fn plot_scales(x: (f64, f64), y: (f64, f64)) -> ScaleSet {
        let mut s = ScaleSet::new();
        s.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: x.0,
                range_end: x.1,
                tuning: Default::default(),
            },
        );
        s.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: y.0,
                range_end: y.1,
                tuning: Default::default(),
            },
        );
        s
    }

    /// the mesh covers the plot rect with the right hex count for a
    /// known extent + binWidth (one stroked outline per lattice centre).
    #[test]
    fn hexgrid_mesh_covers_plot_extent() {
        let renderer = HexgridRenderer { bin_width: 20.0 };
        // Plot rect 200×150 px (x range 40..240, y range 170..20).
        let scales = plot_scales((40.0, 240.0), (170.0, 20.0));
        let expected_centres =
            HexgridRenderer::lattice_centres(40.0, 240.0, 170.0, 20.0, 20.0).len();
        assert!(expected_centres > 0, "lattice must cover the rect");

        let mut scene = Scene::new();
        renderer.render(
            &mut scene,
            &hexgrid_batch(),
            &ChannelMap::new(),
            &scales,
            None,
        );
        assert_eq!(
            count_scene_paths(&scene),
            expected_centres,
            "one stroked hex outline per lattice centre"
        );
    }

    /// Faithfully replicate the hexbin lowerer's lattice: for a plot pixel
    /// extent `W×H`, `binWidth` `b`, and raw data extent, the hex `(q, r)` centre
    /// in DATA units and the constant half-extents — the exact expressions from
    /// `build_hexbin_plan`. Returns the occupied centres (those whose data centre
    /// falls in the extent) plus `(dx_data, dy_data)`.
    fn lowerer_hex_centres(
        w: f64,
        h: f64,
        b: f64,
        xmin: f64,
        xmax: f64,
        ymin: f64,
        ymax: f64,
    ) -> (Vec<(f64, f64)>, f64, f64) {
        let sqrt3 = 1.732_050_807_568_877_2_f64;
        let size = b / sqrt3;
        let dx_data = (b / 2.0) / w * (xmax - xmin);
        let dy_data = size / h * (ymax - ymin);
        let mut out = Vec::new();
        for r in -40..=40 {
            for q in -40..=40 {
                let cx_px = size * (sqrt3 * q as f64 + (sqrt3 / 2.0) * r as f64);
                let cy_px = size * 1.5 * r as f64;
                let cx = xmin + cx_px / w * (xmax - xmin);
                let cy = ymin + cy_px / h * (ymax - ymin);
                if cx >= xmin && cx <= xmax && cy >= ymin && cy <= ymax {
                    out.push((cx, cy));
                }
            }
        }
        (out, dx_data, dy_data)
    }

    /// One case for the hexbin/mesh alignment probe: viewport size, `binWidth`,
    /// raw data extent, and an optional zoom window.
    struct HexbinMeshCase {
        w: f64,
        h: f64,
        b: f64,
        raw_x: (f64, f64),
        raw_y: (f64, f64),
        zoom: Option<(f64, f64, f64, f64)>,
    }

    /// F1 alignment probe — the reinstated one. A sibling hexbin
    /// overlays the hexgrid mesh EXACTLY on-lattice. Map a faithful hexbin
    /// batch's centres through the REAL render pipeline (`infer_scales` +
    /// `HexbinRenderer::augment_scales`, which now widens RAW-anchored from the
    /// in-band `__bf_hex_x0/x1/y0/y1` extent), then generate the `HexgridRenderer`
    /// mesh at the same `binWidth` and assert every hexbin centre coincides with
    /// a mesh centre — in PIXELS, tolerance 1e-6. This is the probe whose absence
    /// let the pitch/phase drift ship; the earlier mesh-only pitch self-check
    /// never touched hexbin output.
    ///
    /// The probe body: build a faithful hexbin batch for `(w, h, binWidth, raw
    /// extent)`, run it through the real render pipeline, and assert every hexbin
    /// centre coincides with a mesh centre in pixels (1e-6).
    fn assert_hexbin_mesh_coincides(case: HexbinMeshCase) {
        let HexbinMeshCase {
            w,
            h,
            b,
            raw_x: (raw_x0, raw_x1),
            raw_y: (raw_y0, raw_y1),
            zoom,
        } = case;
        let x_range = (40.0, 40.0 + w);
        let y_range = (20.0 + h, 20.0); // inverted, as the render pipeline builds it
        let (centres, dx_data, dy_data) =
            lowerer_hex_centres(w, h, b, raw_x0, raw_x1, raw_y0, raw_y1);
        assert!(centres.len() > 20, "enough occupied hexes to probe");

        // Build the hexbin batch exactly as the lowerer emits it — INCLUDING the
        // raw-extent columns augment_scales widens from.
        let f = |v: Vec<f64>| Arc::new(Float64Array::from(v)) as arrow::array::ArrayRef;
        let n = centres.len();
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new(HEX_DX_COL, DataType::Float64, false),
            Field::new(HEX_DY_COL, DataType::Float64, false),
            Field::new(HEX_X0_COL, DataType::Float64, false),
            Field::new(HEX_X1_COL, DataType::Float64, false),
            Field::new(HEX_Y0_COL, DataType::Float64, false),
            Field::new(HEX_Y1_COL, DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                f(centres.iter().map(|c| c.0).collect()),
                f(centres.iter().map(|c| c.1).collect()),
                f(vec![dx_data; n]),
                f(vec![dy_data; n]),
                f(vec![raw_x0; n]),
                f(vec![raw_x1; n]),
                f(vec![raw_y0; n]),
                f(vec![raw_y1; n]),
                f(vec![1.0; n]),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, DENSITY_COUNT_COL.to_string());

        let mut scales = infer_scales(&batch, &cm, x_range, y_range);
        HexbinRenderer::default().augment_scales(&mut scales, &batch, &cm, x_range, y_range);
        // A zoom installs the reader's frame and re-runs the pass over it, as
        // the scene does for a navigated plot.
        if let Some((x0, x1, y0, y1)) = zoom {
            for (channel, lo, hi, range) in
                [(Channel::X, x0, x1, x_range), (Channel::Y, y0, y1, y_range)]
            {
                scales.insert(
                    channel,
                    Scale::Linear {
                        domain_min: lo,
                        domain_max: hi,
                        range_start: range.0,
                        range_end: range.1,
                        tuning: Default::default(),
                    },
                );
            }
            scales.set_navigated();
            HexbinRenderer::default().augment_scales(&mut scales, &batch, &cm, x_range, y_range);
            let x = scales.get(Channel::X).unwrap();
            assert_eq!((x.domain_min(), x.domain_max()), (Some(x0), Some(x1)));
        }
        let x_scale = scales.get(Channel::X).unwrap();
        let y_scale = scales.get(Channel::Y).unwrap();

        // Mesh centres in pixels, via the same reconstruction render uses — with
        // the SAME binWidth the hexbin was binned at (so a binWidth-plumbing bug
        // would surface).
        let hexgrid = HexgridRenderer { bin_width: b };
        let lat = hexgrid
            .sibling_lattice(x_scale, y_scale, scales.hex_lattice())
            .expect("a widened data scale yields the sibling lattice");
        let mesh_px: Vec<(f64, f64)> = lat
            .data_centres()
            .into_iter()
            .map(|(cx, cy)| (x_scale.map_f64(cx), y_scale.map_f64(cy)))
            .collect();

        // Every hexbin centre (in pixels) must coincide with a mesh centre.
        let mut worst = 0.0_f64;
        for (cx, cy) in &centres {
            let (hx, hy) = (x_scale.map_f64(*cx), y_scale.map_f64(*cy));
            let nearest = mesh_px
                .iter()
                .map(|(mx, my)| ((mx - hx).powi(2) + (my - hy).powi(2)).sqrt())
                .fold(f64::INFINITY, f64::min);
            worst = worst.max(nearest);
        }
        assert!(
            worst < 1e-6,
            "every hexbin centre must sit on a mesh centre (w={w}, h={h}, binWidth={b}); \
             worst offset {worst} px"
        );
    }

    #[test]
    fn lattice_pitch_matches_hexbin_geometry() {
        // (a) Default binWidth, ISOTROPIC data-per-pixel (both axes ≈ 0.02).
        assert_hexbin_mesh_coincides(HexbinMeshCase {
            w: 460.0,
            h: 370.0,
            b: 20.0,
            raw_x: (0.0, 9.2),
            raw_y: (0.0, 7.4),
            zoom: None,
        });
        // (b) NON-default binWidth (30) on an ANISOTROPIC domain: x maps
        // 50 units over 500 px (0.10/px), y maps 6 units over 300 px (0.02/px) —
        // a 5× axis-ratio difference. This exercises binWidth plumbing and
        // independent per-axis scaling; a bug in either would break 1e-6.
        assert_hexbin_mesh_coincides(HexbinMeshCase {
            w: 500.0,
            h: 300.0,
            b: 30.0,
            raw_x: (0.0, 50.0),
            raw_y: (0.0, 6.0),
            zoom: None,
        });
    }

    /// Over a zoomed frame the plot's domains are the reader's, not the
    /// hexbin's widened extent, and the mesh still sits on the hexbin's hexes:
    /// the hexgrid reads the lattice the hexbin recorded rather than inverting
    /// the domains.
    #[test]
    fn a_zoomed_hexbin_keeps_its_mesh_on_lattice() {
        assert_hexbin_mesh_coincides(HexbinMeshCase {
            w: 460.0,
            h: 370.0,
            b: 20.0,
            raw_x: (0.0, 9.2),
            raw_y: (0.0, 7.4),
            zoom: Some((2.0, 4.5, 1.0, 3.0)),
        });
        assert_hexbin_mesh_coincides(HexbinMeshCase {
            w: 500.0,
            h: 300.0,
            b: 30.0,
            raw_x: (0.0, 50.0),
            raw_y: (0.0, 6.0),
            zoom: Some((10.0, 20.0, 2.5, 4.0)),
        });
    }

    /// a DATALESS hexgrid renders headlessly with NO data-driven
    /// scales — augment_scales synthesises the unit x/y scales from the plot
    /// ranges, and render then produces mesh geometry.
    #[test]
    fn dataless_hexgrid_renders_headlessly() {
        let renderer = HexgridRenderer::default();
        let batch = hexgrid_batch();
        let cm = ChannelMap::new();
        // No x/y scales to begin with (no data columns).
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        assert!(scales.get(Channel::X).is_none(), "no data-driven x scale");
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));
        assert!(scales.get(Channel::X).is_some(), "unit x scale synthesised");
        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert!(count_scene_paths(&scene) > 0, "dataless mesh still renders");
    }

    /// augment_scales does NOT clobber a sibling's data-driven scale
    /// (so a hexgrid + hexbin plot keeps the hexbin's real domain and the mesh
    /// rides it).
    #[test]
    fn hexgrid_augment_preserves_existing_scales() {
        let renderer = HexgridRenderer::default();
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 5.0,
                domain_max: 50.0,
                range_start: 40.0,
                range_end: 600.0,
                tuning: Default::default(),
            },
        );
        renderer.augment_scales(
            &mut scales,
            &hexgrid_batch(),
            &ChannelMap::new(),
            (40.0, 600.0),
            (450.0, 20.0),
        );
        // The existing x scale's data domain survives (not reset to [0,1]).
        assert_eq!(scales.get(Channel::X).unwrap().domain_max(), Some(50.0));
    }
}

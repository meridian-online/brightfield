//! Hexbin mark renderer (`hexbin` pointy-top hexagonal density bins).

use arrow::record_batch::RecordBatch;
use kurbo::{Affine, BezPath};
use peniko::Color;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{merge_linear_scale, HexLattice, Scale, ScaleSet, SequentialScheme};
use crate::symbol::{symbol_path, Symbol};

use super::dot::{placed_symbol_path, DotRadius, DotRotate, DotSymbol};
use super::outline::{augment_stroke_ramp, is_filled, outline_stroke, Outline};
use super::raster::{merge_measured_ramp, RASTER_MIN_T};
use super::{column_as_f64, FillColour, HighlightState, MarkRenderer};

/// Reserved in-band geometry columns the hexbin lowerer emits (constant per
/// row): the hexagon half-width and half-height in DATA units. The six
/// pointy-top vertices are reconstructed from these, so the hex is regular on
/// screen by construction and survives live rebuilds (no bin-step recovery).
/// Must match `brightfield-sql`'s `HEX_DX_COL` / `HEX_DY_COL`.
pub(super) const HEX_DX_COL: &str = "__bf_hex_dx";
pub(super) const HEX_DY_COL: &str = "__bf_hex_dy";

/// Reserved RAW-extent columns (constant per row): the raw table min/max of the
/// x/y channels the lowerer binned over. `augment_scales` widens the positional
/// scales from THESE (raw-anchored domain), so the widened domain encodes the
/// exact raw pixel→data pitch and a sibling hexgrid reconstructs the lattice
/// exactly. Must match `brightfield-sql`'s `HEX_X0_COL` … `HEX_Y1_COL`.
pub(super) const HEX_X0_COL: &str = "__bf_hex_x0";
pub(super) const HEX_X1_COL: &str = "__bf_hex_x1";
pub(super) const HEX_Y0_COL: &str = "__bf_hex_y0";
pub(super) const HEX_Y1_COL: &str = "__bf_hex_y1";

/// Renders one pointy-top hexagon per row (Mosaic's flagship at-scale mark).
/// The hexbin lowerer has already binned in pixel space and emitted, per hex,
/// the centre in DATA units (aliased to the x/y channel columns), the aggregate
/// (`__bf_count` for count, the source column for avg), and the constant hex
/// half-extents `__bf_hex_dx`/`__bf_hex_dy`. This maps each centre through the
/// shared scales and draws the six vertices from the half-extents.
///
/// A numeric fill (whether count or column aggregate) ramps the configured
/// [`Scale::Sequential`] from the lowest drawn value to the highest `[min, max]`,
/// as [`super::DotRenderer`] does, and maps each value directly through
/// [`Scale::map_continuous`], as do stepped (`Quantized`, `Quantile`),
/// `Diverging` and `LogSequential` fill scales, so every hex matches its legend
/// (`count_and_avg_fills_under_quantized_scale_paint_exact_step_colours`). The
/// scheme rides `MarkInput::renderer_override` (live-rebuild parity). A missing
/// or non-continuous Fill scale falls back to alpha-on-default-blue (floored at
/// `RASTER_MIN_T` so the sparsest hex stays visible).
///
/// `type: circle` (or `dot`) draws a circle half a `binWidth` in radius on each
/// centre in place of the hexagon.
#[derive(Debug, Clone, Copy, Default)]
pub struct HexbinRenderer {
    /// The continuous colour scheme (default viridis).
    pub scheme: SequentialScheme,
}

impl HexbinRenderer {
    /// The six pointy-top vertices (in DATA units) of the hex centred at
    /// `(cx, cy)` with half-width `dx` and half-height `dy`, top vertex first.
    pub(super) fn hex_vertices(cx: f64, cy: f64, dx: f64, dy: f64) -> [(f64, f64); 6] {
        [
            (cx, cy + dy),
            (cx + dx, cy + dy / 2.0),
            (cx + dx, cy - dy / 2.0),
            (cx, cy - dy),
            (cx - dx, cy - dy / 2.0),
            (cx - dx, cy + dy / 2.0),
        ]
    }
}

/// The shapes of a hexbin whose file writes an `r`, a `rotate` or a `symbol`: each
/// is a dot at its hexagon's middle.
pub(super) struct HexDots<'a> {
    /// The radius asked for, or `None` for one that fills the hexagon's width.
    radius: Option<DotRadius<'a>>,
    rotate: DotRotate,
    /// The shape `type` names, or `None` for the one `symbol` does.
    shape: Option<Symbol>,
    symbols: DotSymbol<'a>,
}

impl<'a> HexDots<'a> {
    /// `None` for a hexbin that does not write one of them, which fills its hexagons.
    pub(super) fn of(
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &'a ScaleSet,
    ) -> Option<Self> {
        let options = channel_map.specialist();
        let sized = channel_map.has(Channel::R) || channel_map.literal(Channel::R).is_some();
        let shape = match options.text("type") {
            Some("dot") => None,
            Some("circle") => Some(Symbol::Circle),
            _ => Some(Symbol::Hexagon),
        };
        let asked = sized
            || channel_map.style().rotate.is_some()
            || shape.is_none() && options.wrote("symbol");
        asked.then(|| Self {
            radius: sized.then(|| DotRadius::of(scales, channel_map, batch)),
            rotate: DotRotate::of(channel_map, batch),
            shape,
            symbols: DotSymbol::of(scales, channel_map, batch, false),
        })
    }

    /// The rows in the order they are drawn: the largest first where `r` is a
    /// channel, as Observable Plot draws dots, unless the mark writes an order.
    fn order(dots: Option<&Self>, rows: usize, channel_map: &ChannelMap) -> Vec<usize> {
        let mut order: Vec<usize> = (0..rows).collect();
        let style = channel_map.style();
        if let Some(radius) = dots.and_then(|dots| dots.radius.as_ref()) {
            if radius.is_channel() && style.sort.is_none() && !style.reverse {
                let size = |row: &usize| radius.radius(*row).unwrap_or(0.0);
                order.sort_by(|a, b| size(b).total_cmp(&size(a)));
            }
        }
        order
    }

    /// The dot of `row` about `(x, y)`, where a hexagon is `half` pixels from its
    /// middle to its side.
    pub(super) fn path(&self, row: usize, (x, y): (f64, f64), half: f64) -> Option<BezPath> {
        let radius = match &self.radius {
            Some(radius) => radius.radius(row)?,
            None => half,
        };
        let symbol = match self.shape {
            Some(shape) => shape,
            None => self.symbols.at(row)?,
        };
        Some(placed_symbol_path(
            symbol,
            radius,
            x,
            y,
            self.rotate.at(row),
        ))
    }
}

impl MarkRenderer for HexbinRenderer {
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
        let (Some(x_col), Some(y_col)) = (channel_map.get(Channel::X), channel_map.get(Channel::Y))
        else {
            return;
        };
        let (Some(x_scale), Some(y_scale)) = (scales.get(Channel::X), scales.get(Channel::Y))
        else {
            return;
        };
        let (Some(x_vals), Some(y_vals), Some(dx_vals), Some(dy_vals)) = (
            column_as_f64(batch, x_col),
            column_as_f64(batch, y_col),
            column_as_f64(batch, HEX_DX_COL),
            column_as_f64(batch, HEX_DY_COL),
        ) else {
            return;
        };

        let fill_col = channel_map.get(Channel::Fill);
        let fill_vals = fill_col.and_then(|c| column_as_f64(batch, c));
        let max_fill = fill_vals
            .as_ref()
            .map(|v| v.iter().flatten().cloned().fold(0.0_f64, f64::max))
            .unwrap_or(0.0);
        let fill_ramp = match scales.get(Channel::Fill) {
            Some(
                scale @ (Scale::Sequential { .. }
                | Scale::Diverging { .. }
                | Scale::Quantized { .. }
                | Scale::LogSequential { .. }
                | Scale::Ramp(_)
                | Scale::Quantile { .. }),
            ) => Some(scale),
            _ => None,
        };
        let [cr, cg, cb, _] = scales.ink().mark_default.components;
        let paint = Paint::of(channel_map, batch, outline_stroke());
        let filled = is_filled(channel_map, scales);
        let outline = Outline::of(scales, channel_map, batch);
        let categories = FillColour::of(scales, channel_map, batch);

        let drawn_as = channel_map.specialist().text("type");
        let round = matches!(drawn_as, Some("circle" | "dot"));
        let dots = HexDots::of(batch, channel_map, scales);

        for i in HexDots::order(dots.as_ref(), batch.num_rows(), channel_map) {
            let (Some(cx), Some(cy), Some(dx), Some(dy)) =
                (x_vals[i], y_vals[i], dx_vals[i], dy_vals[i])
            else {
                continue;
            };
            let verts = Self::hex_vertices(cx, cy, dx, dy);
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
            if !ok {
                continue;
            }
            path.close_path();
            let (x, y) = (x_scale.map_f64(cx), y_scale.map_f64(cy));
            let radius = (x_scale.map_f64(cx + dx) - x).abs();
            if let Some(dots) = &dots {
                let Some(dot) = dots.path(i, (x, y), radius) else {
                    continue;
                };
                path = dot;
            } else if round {
                path = Affine::translate((x, y)) * symbol_path(Symbol::Circle, radius);
            }

            let value = fill_vals.as_ref().and_then(|v| v[i]);
            let colour = match (fill_ramp, value) {
                (Some(ramp), Some(v)) => Color::new(ramp.map_continuous(v)),
                // Fallback: single-hue with fill-proportional alpha.
                (None, Some(v)) if max_fill > 0.0 => {
                    let t = (v / max_fill).clamp(0.0, 1.0).max(RASTER_MIN_T) as f32;
                    Color::new([cr, cg, cb, t])
                }
                // A bound numeric fill whose value is NULL at this row is
                // genuinely NULL — NULL ink, never the default colour (which
                // reads as a data value). A category (`fill: { mode: kind }`)
                // has its own colour. Other fallthroughs (no fill channel, an
                // all-zero fill) keep the default.
                (_, None) if fill_vals.is_some() => scales.ink().null,
                (_, None) => categories.resolve(i),
                _ => scales.ink().mark_default,
            };
            let outline = outline.as_ref().map(|stroke| stroke.colour(i));
            paint.draw(scene, i, &path, filled.then_some(colour), outline);
        }
    }

    /// Widen the linear x/y domains by half a hex so the outermost hexes fit
    /// inside the plot area, and build the fill → colour ramp under
    /// [`Channel::Fill`] running `[min, max]` of the rows drawn, as
    /// [`super::DotRenderer`] and [`super::CellRenderer`] do.
    /// Merge-not-clobber mirrors raster/cell: a co-rendered Sequential unions
    /// its domain (keeping the first's stops); a sibling's categorical Colour
    /// Fill survives untouched.
    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        augment_stroke_ramp(self.scheme, scales, batch, channel_map);
        // Widen each positional scale by one constant half-hex, RAW-ANCHORED:
        // domain = [raw_min - dx, raw_max + dx], where raw_min/raw_max are the
        // lowerer's binning extent carried in-band (__bf_hex_x0/x1/y0/y1) and dx
        // is the constant half-extent (__bf_hex_dx/dy).
        //
        // Raw-anchored — NOT the occupied-centre span — is the contract: it
        // makes the widened domain encode the exact raw pixel→data pitch
        // (span = raw_span·(W+binWidth)/W), which a sibling HexgridRenderer
        // inverts to place its mesh EXACTLY on the hexbin lattice. The
        // occupied-centre span loses that pitch (max_centre - min_centre ≠ raw
        // span, off by up to a hex from quantisation), so the mesh would drift
        // and accumulate multi-pixel error across the lattice — the bug the
        // alignment probe now guards. It also matches every other
        // mark's domain = data extent, and Plot/d3-hexbin (which don't extend
        // the domain for hex overhang at all). The one cost is up to a half-hex
        // clip on the outermost edge hex; bins represent data inside the raw
        // extent, so that is honest. Falls back to the centre-column span only
        // when the raw-extent columns are absent (a non-hexbin batch).
        //
        // A navigated plot is the exception: once a pan or zoom has installed
        // the frame the reader chose, the scene re-runs this pass over that
        // frame, and widening to the lattice here would union the whole
        // table's extent back in, so the plot would not move on screen. The
        // frame is left as navigated, and the lattice is recorded on the scale
        // set for a sibling hexgrid, which can no longer recover it from the
        // domains. Only the fill ramp below is built.
        let first = |c| column_as_f64(batch, c).and_then(|v| v.into_iter().flatten().next());
        let dx = first(HEX_DX_COL);
        let dy = first(HEX_DY_COL);
        if scales.navigated() {
            if let (
                Some(half_width),
                Some(half_height),
                Some(x_min),
                Some(x_max),
                Some(y_min),
                Some(y_max),
            ) = (
                dx,
                dy,
                first(HEX_X0_COL),
                first(HEX_X1_COL),
                first(HEX_Y0_COL),
                first(HEX_Y1_COL),
            ) {
                scales.set_hex_lattice(HexLattice {
                    x_min,
                    x_max,
                    y_min,
                    y_max,
                    half_width,
                    half_height,
                });
            }
        }
        let (dx, dy) = if scales.navigated() {
            (None, None)
        } else {
            (dx, dy)
        };
        for (channel, range, half, lo_col, hi_col) in [
            (Channel::X, x_range, dx, HEX_X0_COL, HEX_X1_COL),
            (Channel::Y, y_range, dy, HEX_Y0_COL, HEX_Y1_COL),
        ] {
            let Some(half) = half else { continue };
            let (lo, hi) = match (first(lo_col), first(hi_col)) {
                (Some(a), Some(b)) => (a, b),
                _ => {
                    // Fallback: occupied-centre span from the channel column.
                    let Some(col) = channel_map.get(channel) else {
                        continue;
                    };
                    let Some(vals) = column_as_f64(batch, col) else {
                        continue;
                    };
                    let lo = vals.iter().flatten().cloned().fold(f64::INFINITY, f64::min);
                    let hi = vals
                        .iter()
                        .flatten()
                        .cloned()
                        .fold(f64::NEG_INFINITY, f64::max);
                    (lo, hi)
                }
            };
            if lo.is_finite() && hi.is_finite() {
                merge_linear_scale(scales, channel, lo - half, hi + half, range);
            }
        }

        // Fill → colour ramp over the rows' own ends [min, max], as a dot's
        // number fill runs.
        let Some(fill_col) = channel_map.get(Channel::Fill) else {
            return;
        };
        let Some(vals) = column_as_f64(batch, fill_col) else {
            return;
        };
        let lo = vals.iter().flatten().cloned().fold(f64::INFINITY, f64::min);
        let hi = vals
            .iter()
            .flatten()
            .cloned()
            .fold(f64::NEG_INFINITY, f64::max);
        if !(lo.is_finite() && hi.is_finite()) {
            return;
        }
        merge_measured_ramp(scales, lo, hi, self.scheme);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::Float64Array;
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use brightfield_spec::vocab::MarkKind;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{infer_scales, Scale, ScaleSet, SequentialScheme};

    use super::super::tests::packed;
    use super::super::{configured_renderer, count_scene_paths, DENSITY_COUNT_COL};
    use super::{HexbinRenderer, MarkRenderer, HEX_DX_COL, HEX_DY_COL};

    /// A hexbin batch: two hexes, `(x, y)` centres, a fill column, and the
    /// constant in-band half-extents `__bf_hex_dx`/`__bf_hex_dy`.
    fn hexbin_batch(fill_col: &str, fills: Vec<f64>) -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new(fill_col, DataType::Float64, false),
            Field::new(HEX_DX_COL, DataType::Float64, false),
            Field::new(HEX_DY_COL, DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 10.0])),
                Arc::new(Float64Array::from(vec![0.0, 10.0])),
                Arc::new(Float64Array::from(fills)),
                Arc::new(Float64Array::from(vec![2.0, 2.0])),
                Arc::new(Float64Array::from(vec![2.0, 2.0])),
            ],
        )
        .unwrap()
    }

    fn hexbin_cm(fill_col: &str) -> ChannelMap {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, fill_col.to_string());
        cm
    }

    #[test]
    fn a_category_measured_for_each_hexagon_colours_it() {
        let numbers =
            |v: [f64; 2]| Arc::new(Float64Array::from(v.to_vec())) as Arc<dyn arrow::array::Array>;
        let batch = RecordBatch::try_from_iter([
            ("x", numbers([0.0, 10.0])),
            ("y", numbers([0.0, 10.0])),
            (
                "__bf_ch_fill",
                Arc::new(arrow::array::StringArray::from(vec!["a", "b"])),
            ),
            (HEX_DX_COL, numbers([2.0, 2.0])),
            (HEX_DY_COL, numbers([2.0, 2.0])),
        ])
        .expect("a batch");
        let cm = hexbin_cm("__bf_ch_fill");
        let (x, y) = ((0.0, 100.0), (100.0, 0.0));
        let mut scales = infer_scales(&batch, &cm, x, y);
        HexbinRenderer::default().augment_scales(&mut scales, &batch, &cm, x, y);
        let mut scene = Scene::new();
        HexbinRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        let fill = scales.get(Channel::Fill).expect("a fill scale");
        let of = |name: &str| packed(fill.map_colour(name).expect(name));
        assert_ne!(of("a"), of("b"));
        assert_eq!(scene.encoding().draw_data, [of("a"), of("b")]);
    }

    /// A count fill ramps through the `[min, max]` Sequential scale built from
    /// the counts drawn, and the colours ACTUALLY encoded into the scene are
    /// those direct ramp samples — probed via `draw_data`, not re-derived. One
    /// filled hexagon per row.
    #[test]
    fn count_fills_ramp_through_sequential() {
        let batch = hexbin_batch(DENSITY_COUNT_COL, vec![40.0, 90.0]);
        let cm = hexbin_cm(DENSITY_COUNT_COL);
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        HexbinRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );

        let ramp = scales.get(Channel::Fill).expect("count ramp built");
        assert_eq!(
            (ramp.domain_min(), ramp.domain_max()),
            (Some(40.0), Some(90.0)),
            "count ramp spans the drawn counts [min, max], not [0, max]"
        );

        let mut scene = Scene::new();
        HexbinRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 2, "one hexagon fill per row");
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        let stops = SequentialScheme::default().stops();
        assert_eq!(
            drawn,
            std::collections::HashSet::from([
                packed(*stops.first().expect("stops")),
                packed(*stops.last().expect("stops")),
            ]),
            "the lowest and highest drawn counts map directly to the ramp's first and last stops"
        );
    }

    /// An avg fill runs `[min, max]` of the rows drawn, matching cell and dot
    /// anchoring, and maps directly through `map_continuous`.
    #[test]
    fn avg_fills_follow_cell_anchoring() {
        let batch = hexbin_batch("v", vec![15.0, 100.0]);
        let cm = hexbin_cm("v");
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        HexbinRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        let ramp = scales.get(Channel::Fill).expect("avg ramp built");
        assert_eq!(
            (ramp.domain_min(), ramp.domain_max()),
            (Some(15.0), Some(100.0))
        );
        let mut scene = Scene::new();
        HexbinRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn,
            std::collections::HashSet::from([
                packed(ramp.map_continuous(15.0)),
                packed(ramp.map_continuous(100.0)),
            ]),
        );
    }

    /// A hexbin count fill under [`Scale::Quantized`] paints each hex with the
    /// exact colour of its quantized step rather than falling back to
    /// single-hue alpha or shifting low counts out of step 0 via
    /// `RASTER_MIN_T`.
    #[test]
    fn count_and_avg_fills_under_quantized_scale_paint_exact_step_colours() {
        // Ten steps over [0, 100]: step 0 is [0, 10), narrower than
        // RASTER_MIN_T (0.15), so count 1.0 must stay in step 0.
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
            Field::new(HEX_DX_COL, DataType::Float64, false),
            Field::new(HEX_DY_COL, DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 4.0, 8.0, 12.0])),
                Arc::new(Float64Array::from(vec![0.0, 4.0, 8.0, 12.0])),
                Arc::new(Float64Array::from(vec![1.0, 10.0, 50.0, 100.0])),
                Arc::new(Float64Array::from(vec![1.0; 4])),
                Arc::new(Float64Array::from(vec![1.0; 4])),
            ],
        )
        .unwrap();
        let cm = hexbin_cm(DENSITY_COUNT_COL);
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        HexbinRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        let quant = Scale::quantized(0.0, 100.0, &SequentialScheme::Viridis.stops(), 10);
        let Scale::Quantized { ref colours, .. } = quant else {
            unreachable!();
        };
        let expected_words = std::collections::HashSet::from([
            packed(colours[0]),
            packed(colours[1]),
            packed(colours[5]),
            packed(colours[9]),
        ]);
        scales.insert(Channel::Fill, quant);

        let mut scene = Scene::new();
        HexbinRenderer::default().render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 4, "one hexagon fill per row");
        let drawn: std::collections::HashSet<u32> =
            scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            drawn, expected_words,
            "every hex paints the exact quantized step colour, including step 0 for count 1"
        );

        // Capped domain [1, 50] with 5 steps: values above 50 clamp to step 4.
        let capped_batch = hexbin_batch(DENSITY_COUNT_COL, vec![1.0, 200.0]);
        let mut capped_scales = infer_scales(&capped_batch, &cm, (40.0, 600.0), (450.0, 20.0));
        HexbinRenderer::default().augment_scales(
            &mut capped_scales,
            &capped_batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        let capped_quant = Scale::quantized(1.0, 50.0, &SequentialScheme::Viridis.stops(), 5);
        let Scale::Quantized {
            colours: ref capped_colours,
            ..
        } = capped_quant
        else {
            unreachable!();
        };
        let capped_expected =
            std::collections::HashSet::from([packed(capped_colours[0]), packed(capped_colours[4])]);
        capped_scales.insert(Channel::Fill, capped_quant);
        let mut capped_scene = Scene::new();
        HexbinRenderer::default().render(
            &mut capped_scene,
            &capped_batch,
            &cm,
            &capped_scales,
            None,
        );
        let capped_drawn: std::collections::HashSet<u32> =
            capped_scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(
            capped_drawn, capped_expected,
            "low count paints step 0 and count above cap paints top step"
        );

        // Avg (non-count) fill under Scale::Quantized paints exact step colours.
        let avg_batch = hexbin_batch("v", vec![5.0, 95.0]);
        let avg_cm = hexbin_cm("v");
        let mut avg_scales = infer_scales(&avg_batch, &avg_cm, (40.0, 600.0), (450.0, 20.0));
        HexbinRenderer::default().augment_scales(
            &mut avg_scales,
            &avg_batch,
            &avg_cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        let avg_quant = Scale::quantized(0.0, 100.0, &SequentialScheme::Viridis.stops(), 5);
        let Scale::Quantized {
            colours: ref avg_colours,
            ..
        } = avg_quant
        else {
            unreachable!();
        };
        let avg_expected =
            std::collections::HashSet::from([packed(avg_colours[0]), packed(avg_colours[4])]);
        avg_scales.insert(Channel::Fill, avg_quant);
        let mut avg_scene = Scene::new();
        HexbinRenderer::default().render(&mut avg_scene, &avg_batch, &avg_cm, &avg_scales, None);
        let avg_drawn: std::collections::HashSet<u32> =
            avg_scene.encoding().draw_data.iter().copied().collect();
        assert_eq!(avg_drawn, avg_expected);
    }

    /// augment_scales widens x/y by half a hex (the constant in-band
    /// half-extents) and applies the cell anchoring rule for a signed avg fill.
    #[test]
    fn augment_scales_widens_and_anchors() {
        // Signed avg fill ([-5, 10]) exercises the [min, max] branch.
        let batch = hexbin_batch("v", vec![-5.0, 10.0]);
        let cm = hexbin_cm("v");
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        HexbinRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );

        // x/y centres [0,10] widened by dx=dy=2 → [-2, 12].
        let x = scales.get(Channel::X).unwrap();
        assert!(
            (x.domain_min().unwrap() - (-2.0)).abs() < 1e-9,
            "x widened lo"
        );
        assert!(
            (x.domain_max().unwrap() - 12.0).abs() < 1e-9,
            "x widened hi"
        );
        let y = scales.get(Channel::Y).unwrap();
        assert!((y.domain_min().unwrap() - (-2.0)).abs() < 1e-9);
        assert!((y.domain_max().unwrap() - 12.0).abs() < 1e-9);

        // Signed avg ⇒ [min, max], not zero-anchored.
        let fill = scales.get(Channel::Fill).unwrap();
        assert_eq!(fill.domain_max(), Some(10.0));
        match fill {
            Scale::Sequential { domain_min, .. } => assert!((domain_min - (-5.0)).abs() < 1e-9),
            other => panic!("expected Sequential fill, got {other:?}"),
        }
    }

    /// Over a navigated frame the hexbin leaves the positional domains as the
    /// reader zoomed them, rather than widening them back out to its lattice,
    /// and still builds its fill ramp.
    #[test]
    fn augment_scales_keeps_a_navigated_frame() {
        let batch = hexbin_batch(DENSITY_COUNT_COL, vec![1.0, 100.0]);
        let cm = hexbin_cm(DENSITY_COUNT_COL);
        let mut scales = ScaleSet::new();
        for channel in [Channel::X, Channel::Y] {
            scales.insert(
                channel,
                Scale::Linear {
                    domain_min: 3.0,
                    domain_max: 5.0,
                    range_start: 0.0,
                    range_end: 100.0,
                    tuning: Default::default(),
                },
            );
        }
        scales.set_navigated();
        HexbinRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (0.0, 100.0),
            (0.0, 100.0),
        );
        for channel in [Channel::X, Channel::Y] {
            let scale = scales.get(channel).unwrap();
            assert_eq!(
                (scale.domain_min(), scale.domain_max()),
                (Some(3.0), Some(5.0)),
                "{channel:?} kept the navigated frame"
            );
        }
        assert_eq!(
            scales.get(Channel::Fill).and_then(Scale::domain_max),
            Some(100.0),
            "the fill ramp is still built"
        );
    }

    /// augment_scales MERGES the Fill scale — a sibling's categorical
    /// Colour Fill survives untouched (merge-not-clobber, raster/cell precedent).
    #[test]
    fn augment_scales_merges_not_clobber() {
        let batch = hexbin_batch(DENSITY_COUNT_COL, vec![1.0, 100.0]);
        let cm = hexbin_cm(DENSITY_COUNT_COL);
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["a".to_string(), "b".to_string()],
                palette: vec![[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]],
            },
        );
        HexbinRenderer::default().augment_scales(
            &mut scales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        assert!(
            matches!(scales.get(Channel::Fill), Some(Scale::Colour { .. })),
            "a sibling's categorical Colour fill must survive"
        );
    }

    /// the configured renderer (the cfr `renderer_override` seam)
    /// draws a rebuild byte-identically — the same override renderer is used for
    /// the first render and every live rebuild, so output is stable.
    #[test]
    fn configured_renderer_rebuild_parity() {
        let batch = hexbin_batch(DENSITY_COUNT_COL, vec![1.0, 100.0]);
        let cm = hexbin_cm(DENSITY_COUNT_COL);
        let renderer =
            configured_renderer(MarkKind::Hexbin, SequentialScheme::Turbo, None, None, None)
                .expect("hexbin has a configured renderer");
        let mut scales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        renderer.augment_scales(&mut scales, &batch, &cm, (40.0, 600.0), (450.0, 20.0));

        let mut a = Scene::new();
        renderer.render(&mut a, &batch, &cm, &scales, None);
        let mut b = Scene::new();
        renderer.render(&mut b, &batch, &cm, &scales, None);
        let da: Vec<u32> = a.encoding().draw_data.to_vec();
        let db: Vec<u32> = b.encoding().draw_data.to_vec();
        assert_eq!(
            da, db,
            "the override renderer draws the rebuild identically"
        );
        // Turbo scheme actually rides through (distinct from the viridis default).
        let mut viridis_scene = Scene::new();
        let mut vscales = infer_scales(&batch, &cm, (40.0, 600.0), (450.0, 20.0));
        HexbinRenderer::default().augment_scales(
            &mut vscales,
            &batch,
            &cm,
            (40.0, 600.0),
            (450.0, 20.0),
        );
        HexbinRenderer::default().render(&mut viridis_scene, &batch, &cm, &vscales, None);
        let dv: Vec<u32> = viridis_scene.encoding().draw_data.to_vec();
        assert_ne!(
            da, dv,
            "the configured scheme (turbo) differs from the viridis default"
        );
    }
}

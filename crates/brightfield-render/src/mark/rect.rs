//! Rect mark renderer (`rect`, `rectX`, and `rectY`).

use arrow::record_batch::RecordBatch;
use kurbo::Rect;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{merge_linear_scale, ScaleSet};

use super::outline::{is_filled, outline_stroke, Outline};
use super::{
    apply_highlight, column_as_f64, inset_rect, remainder_ink, selected_counts,
    selected_fraction_of, selected_tip, FillColour, HighlightState, MarkRenderer,
    DENSITY_COUNT_COL,
};

/// Which ranged form a rect mark takes.
#[derive(Clone, Copy)]
pub enum RectKind {
    /// `rect`: an explicit x-extent (`x1`..`x2`) × y-extent (`y1`..`y2`).
    Xy,
    /// `rectX`: the x-axis is a zero-baselined value (`x`), the y-axis a ranged
    /// interval (`y1`..`y2`) — a horizontal numeric-edged bar / histogram.
    X,
    /// `rectY`: the y-axis is a zero-baselined value (`y`), the x-axis a ranged
    /// interval (`x1`..`x2`) — a vertical numeric-edged bar / histogram.
    Y,
}

/// Renders a rectangle per row spanning an x-extent × y-extent. Unlike
/// [`super::BarRenderer`] (categorical band axis + value axis), rect works in a purely
/// quantitative frame: the extents come from `x1`/`x2`/`y1`/`y2` columns, or —
/// for the `rectX`/`rectY` value forms — from a zero baseline to the `x`/`y`
/// value. This is the substrate for binned 2-D charts and histograms with
/// numeric bin edges.
pub struct RectRenderer {
    /// The ranged form (`rect` / `rectX` / `rectY`).
    pub kind: RectKind,
}

/// Min/max over one or more `Option<f64>` column vectors, ignoring nulls.
fn columns_extent(cols: &[&[Option<f64>]]) -> Option<(f64, f64)> {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for col in cols {
        for v in col.iter().flatten() {
            min = min.min(*v);
            max = max.max(*v);
        }
    }
    (min.is_finite() && max.is_finite()).then_some((min, max))
}

impl RectRenderer {
    /// Per-row data-space edges `(a, b)` for one axis. For a ranged axis these
    /// are the two interval columns; for a value axis they are the zero baseline
    /// and the value column. `None` when a required channel/column is absent.
    // The return type IS the documentation here: two per-row columns of
    // optional f64, one per edge. A `type` alias would name it something like
    // `AxisEdges` and force the reader to jump to find out it means exactly
    // what it already says. Single call site, private to the impl.
    #[allow(clippy::type_complexity)]
    fn axis_edges(
        &self,
        ranged: bool,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        interval: (Channel, Channel),
        value: Channel,
        stack_lo: &str,
    ) -> Option<(Vec<Option<f64>>, Vec<Option<f64>>)> {
        // A STACKED value axis is read as a ranged one. `bind_stacked_value_axis`
        // binds the interval channels to the reserved running-total columns for a
        // binned rect split by a `fill:` column, and a segment there runs from the
        // total beneath it to the total including it — a pair of edges, not a
        // value over a baseline. The binding is recognised by the reserved name
        // rather than by the channel being bound, so an author's own `y1`/`y2`
        // on a rectY reads as it did before.
        let stacked = channel_map.get(interval.0).is_some_and(|c| c == stack_lo);
        if ranged || stacked {
            let a = column_as_f64(batch, channel_map.get(interval.0)?)?;
            let b = column_as_f64(batch, channel_map.get(interval.1)?)?;
            Some((a, b))
        } else {
            let v = column_as_f64(batch, channel_map.get(value)?)?;
            let baseline = vec![Some(0.0); v.len()];
            Some((baseline, v))
        }
    }
}

impl MarkRenderer for RectRenderer {
    // clippy::float_equality_without_abs fires on the `(right - left) <
    // f64::EPSILON` degeneracy guards below. Taking its advice would change what
    // the guard rejects: `(right - left).abs() < EPSILON` skips only a rect that
    // is degenerate, and KEEPS one whose edges are inverted (right < left), which
    // is exactly the malformed path the guard exists to drop before it reaches
    // the rasteriser. The unsigned comparison is deliberate — it means "no
    // positive extent", not "the two edges are equal".
    #[allow(clippy::float_equality_without_abs)]
    fn render(
        &self,
        scene: &mut Scene,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        scales: &ScaleSet,
        highlight: Option<&HighlightState>,
    ) {
        let x_scale = match scales.get(Channel::X) {
            Some(s) => s,
            None => return,
        };
        let y_scale = match scales.get(Channel::Y) {
            Some(s) => s,
            None => return,
        };

        // X ranged for rect/rectY; a value (baseline→x) for rectX.
        let x_ranged = matches!(self.kind, RectKind::Xy | RectKind::Y);
        let y_ranged = matches!(self.kind, RectKind::Xy | RectKind::X);
        let (xa, xb) = match self.axis_edges(
            x_ranged,
            batch,
            channel_map,
            (Channel::X1, Channel::X2),
            Channel::X,
            crate::channel::STACK_LO_X_COL,
        ) {
            Some(e) => e,
            None => return,
        };
        let (ya, yb) = match self.axis_edges(
            y_ranged,
            batch,
            channel_map,
            (Channel::Y1, Channel::Y2),
            Channel::Y,
            crate::channel::STACK_LO_Y_COL,
        ) {
            Some(e) => e,
            None => return,
        };

        let counts = selected_counts(batch);
        // A stacked binned rect carries its segment's raw count in `__bf_count`
        // beside its stack edges (`__bf_stack_y1`/`__bf_stack_y2` or `_x1`/`_x2`).
        // Under `stackOffset: normalize` those edges are per-bin shares in
        // `[0, 1]`, while `__bf_selected_count` stays a raw selected row count.
        // Using `__bf_count` as the denominator keeps both sides in count units
        // under both count-stacked and normalised stacks; when `__bf_count` is
        // absent (unstacked rects or synthetic stacked batches without it), the
        // edge span `ybv - yav` / `xbv - xav` remains the denominator.
        let stacked = match self.kind {
            RectKind::Y => channel_map.get(Channel::Y1) == Some(crate::channel::STACK_LO_Y_COL),
            RectKind::X => channel_map.get(Channel::X1) == Some(crate::channel::STACK_LO_X_COL),
            RectKind::Xy => false,
        };
        let segment_totals = stacked
            .then(|| column_as_f64(batch, DENSITY_COUNT_COL))
            .flatten();
        let inset = channel_map.inset().unwrap_or(0.0);
        let paint = Paint::of(channel_map, batch, outline_stroke());
        let filled = is_filled(channel_map, scales);
        let outline = Outline::of(scales, channel_map, batch);
        let fill_colour = FillColour::of(scales, channel_map, batch);

        for i in 0..batch.num_rows() {
            let (xav, xbv, yav, ybv) = match (xa[i], xb[i], ya[i], yb[i]) {
                (Some(a), Some(b), Some(c), Some(d)) => (a, b, c, d),
                _ => continue,
            };
            // Map both endpoints through the ONE shared axis scale, then order.
            let (left, right) = {
                let (p, q) = (x_scale.map_f64(xav), x_scale.map_f64(xbv));
                (p.min(q), p.max(q))
            };
            let (top, bottom) = {
                let (p, q) = (y_scale.map_f64(yav), y_scale.map_f64(ybv));
                (p.min(q), p.max(q))
            };
            // Drop non-finite geometry before it reaches Vello. A genuine (non-
            // null) NaN in a bound column survives the None check above, and
            // `f64::min/max` propagate NaN only when BOTH endpoints of an axis are
            // NaN (a single NaN edge collapses to the finite one → caught as
            // zero-area below). A zero-span synthesized scale can likewise map to
            // ±inf. Reject both here rather than rasterise malformed paths.
            if !left.is_finite() || !right.is_finite() || !top.is_finite() || !bottom.is_finite() {
                continue;
            }
            // Skip degenerate (zero-area) rects — an empty bin or collapsed edge.
            let Some(rect) = inset_rect(left, top, right, bottom, inset) else {
                continue;
            };

            let ink = fill_colour.resolve(i);
            // The whole bar. Deemphasised when this mark carries per-group
            // selected counts — it is about to become the denominator behind a
            // part — and otherwise exactly as before.
            let muted = |ink| {
                if counts.is_some() {
                    remainder_ink(ink, i, highlight)
                } else {
                    apply_highlight(ink, i, highlight)
                }
            };
            let line = outline.as_ref().map(|stroke| stroke.colour(i));
            paint.draw(scene, i, &rect, filled.then(|| muted(ink)), line.map(muted));

            // THE PART-OF-WHOLE READING. When the batch carries a per-group
            // count of selected rows, the whole bar above has just been drawn
            // deemphasised — it is the denominator — and the selected part is
            // overdrawn on it at full ink, growing from the same baseline. So a
            // selection reads as a fraction of a bar that did not move, rather
            // than as a bar that changed height for reasons off the page.
            //
            // Only a value form has a baseline to grow that part from; the
            // fully-ranged `rect` has none, so it keeps the deemphasised whole.
            // The fraction is of the SEGMENT's own total: on a stacked rect
            // carrying `__bf_count`, that raw segment count matches
            // `__bf_selected_count` even when `stackOffset: normalize` scales
            // the drawn edges into `[0, 1]`; otherwise the edge span `ybv - yav`
            // (or `xbv - xav`) gives the bar's value on unstacked rects and the
            // segment height on un-normalised stacked batches without `__bf_count`.
            let part = match self.kind {
                RectKind::Y => {
                    let total = match &segment_totals {
                        Some(totals) => totals[i],
                        None => Some(ybv - yav),
                    };
                    total
                        .and_then(|t| selected_fraction_of(counts.as_ref(), i, t))
                        .and_then(|f| {
                            let base = y_scale.map_f64(yav);
                            let edge = selected_tip(base, y_scale.map_f64(ybv), f);
                            let y0 = base.min(edge).clamp(rect.y0, rect.y1);
                            let y1 = base.max(edge).clamp(rect.y0, rect.y1);
                            (y1 - y0 >= f64::EPSILON).then(|| Rect::new(rect.x0, y0, rect.x1, y1))
                        })
                }
                RectKind::X => {
                    let total = match &segment_totals {
                        Some(totals) => totals[i],
                        None => Some(xbv - xav),
                    };
                    total
                        .and_then(|t| selected_fraction_of(counts.as_ref(), i, t))
                        .and_then(|f| {
                            let base = x_scale.map_f64(xav);
                            let edge = selected_tip(base, x_scale.map_f64(xbv), f);
                            let x0 = base.min(edge).clamp(rect.x0, rect.x1);
                            let x1 = base.max(edge).clamp(rect.x0, rect.x1);
                            (x1 - x0 >= f64::EPSILON).then(|| Rect::new(x0, rect.y0, x1, rect.y1))
                        })
                }
                RectKind::Xy => None,
            };
            if let Some(part) = part {
                paint.draw(scene, i, &part, filled.then_some(ink), line);
            }
        }
    }

    fn zero_baseline_channel(&self) -> Option<Channel> {
        // The value form baselines at zero on its value axis, so that axis's
        // domain must include 0. The fully-ranged `rect` has no baseline.
        match self.kind {
            RectKind::Y => Some(Channel::Y),
            RectKind::X => Some(Channel::X),
            RectKind::Xy => None,
        }
    }

    fn augment_scales(
        &self,
        scales: &mut ScaleSet,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        x_range: (f64, f64),
        y_range: (f64, f64),
    ) {
        // The first pass already merged `x1..x2` / `y1..y2` into the shared
        // scales. When the scene re-runs `augment_scales` over a navigated
        // frame, re-merging bin edges here would widen the zoomed domain back
        // out to the surviving bins' outer edges.
        if scales.navigated() {
            return;
        }
        // A ranged axis has x1/x2 (or y1/y2) columns but no bare x/y column, so
        // `infer_scales` never builds Channel::X/Y — which axes and grid key off.
        // Synthesise one shared Channel::X (Y) Linear scale spanning both edges,
        // so both endpoints map through the SAME scale (not their own X1/X2).
        //
        // KNOWN LIMITATION (inherited from `merge_linear_scale`, shared with the
        // regression/density synthesis; see the rect-marks follow-up memo):
        //   * If a sibling mark in the same plot already set a NON-linear
        //     Channel::X/Y (a line over a Timestamp → Time, a bar over a Band),
        //     `merge_linear_scale` leaves it untouched, so this rect's extent
        //     never widens that axis and bins past the sibling's domain clip.
        //   * A standalone time-binned rect synthesises a plain Linear scale over
        //     raw-microsecond edges (`column_as_f64` casts Timestamp → µs), so the
        //     axis shows microsecond integers rather than a Time scale.
        // Both await time/band-aware ranged-axis synthesis; geometry is correct.
        if let (Some(x1c), Some(x2c)) = (channel_map.get(Channel::X1), channel_map.get(Channel::X2))
        {
            if let (Some(x1), Some(x2)) = (column_as_f64(batch, x1c), column_as_f64(batch, x2c)) {
                if let Some((min, max)) = columns_extent(&[&x1, &x2]) {
                    merge_linear_scale(scales, Channel::X, min, max, x_range);
                }
            }
        }
        if let (Some(y1c), Some(y2c)) = (channel_map.get(Channel::Y1), channel_map.get(Channel::Y2))
        {
            if let (Some(y1), Some(y2)) = (column_as_f64(batch, y1c), column_as_f64(batch, y2c)) {
                if let Some((min, max)) = columns_extent(&[&y1, &y2]) {
                    merge_linear_scale(scales, Channel::Y, min, max, y_range);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use vello::Scene;

    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{infer_scales, Scale, ScaleSet};

    use super::super::{count_scene_paths, DENSITY_COUNT_COL, SELECTED_COUNT_COLUMN};
    use super::{MarkRenderer, RectKind, RectRenderer};

    // -----------------------------------------------------------------------
    // RectRenderer
    // -----------------------------------------------------------------------

    /// rectY: three x-binned bars from a zero y baseline. Proves (a) one fill per
    /// row and (b) the load-bearing mechanism — augment_scales synthesizes a
    /// single shared Channel::X Linear scale spanning [min(x1), max(x2)], which
    /// infer_scales never builds (there is no bare x column).
    #[test]
    fn recty_one_fill_per_row_and_synthesizes_shared_x_scale() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x1", DataType::Float64, false),
            Field::new("x2", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 1.0, 2.0])),
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 15.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "x1".to_string());
        cm.insert(Channel::X2, "x2".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let (xr, yr) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        assert!(
            scales.get(Channel::X).is_none(),
            "no bare Channel::X before augment (only X1/X2 from the columns)"
        );

        let renderer = RectRenderer { kind: RectKind::Y };
        renderer.augment_scales(&mut scales, &batch, &cm, xr, yr);
        match scales.get(Channel::X) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                ..
            }) => {
                assert_eq!(*domain_min, 0.0, "shared X domain min = min(x1)");
                assert_eq!(*domain_max, 3.0, "shared X domain max = max(x2)");
            }
            other => panic!("expected synthesized Linear X scale, got {other:?}"),
        }
        assert_eq!(
            renderer.zero_baseline_channel(),
            Some(Channel::Y),
            "rectY baselines on the y value axis"
        );

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 3, "one fill per x-bin");
    }

    /// rectX: y-binned horizontal bars from a zero x baseline. Mirror of rectY —
    /// augment synthesizes the shared Channel::Y scale, baseline is on X.
    #[test]
    fn rectx_synthesizes_shared_y_scale_and_baselines_on_x() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("y1", DataType::Float64, false),
            Field::new("y2", DataType::Float64, false),
            Field::new("x", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 2.0])),
                Arc::new(Float64Array::from(vec![2.0, 5.0])),
                Arc::new(Float64Array::from(vec![10.0, 30.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Y1, "y1".to_string());
        cm.insert(Channel::Y2, "y2".to_string());
        cm.insert(Channel::X, "x".to_string());

        let (xr, yr) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        let renderer = RectRenderer { kind: RectKind::X };
        renderer.augment_scales(&mut scales, &batch, &cm, xr, yr);
        match scales.get(Channel::Y) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                ..
            }) => {
                assert_eq!(*domain_min, 0.0);
                assert_eq!(*domain_max, 5.0);
            }
            other => panic!("expected synthesized Linear Y scale, got {other:?}"),
        }
        assert_eq!(renderer.zero_baseline_channel(), Some(Channel::X));

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 2, "one fill per y-bin");
    }

    /// Bare `rect`: both axes ranged (x1/x2 × y1/y2). augment synthesizes BOTH
    /// shared scales; no zero baseline.
    #[test]
    fn rect_xy_both_axes_ranged() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x1", DataType::Float64, false),
            Field::new("x2", DataType::Float64, false),
            Field::new("y1", DataType::Float64, false),
            Field::new("y2", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 2.0])),
                Arc::new(Float64Array::from(vec![1.0, 4.0])),
                Arc::new(Float64Array::from(vec![0.0, 1.0])),
                Arc::new(Float64Array::from(vec![3.0, 6.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "x1".to_string());
        cm.insert(Channel::X2, "x2".to_string());
        cm.insert(Channel::Y1, "y1".to_string());
        cm.insert(Channel::Y2, "y2".to_string());

        let (xr, yr) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        let renderer = RectRenderer { kind: RectKind::Xy };
        renderer.augment_scales(&mut scales, &batch, &cm, xr, yr);
        assert!(scales.get(Channel::X).is_some(), "shared X synthesized");
        assert!(scales.get(Channel::Y).is_some(), "shared Y synthesized");
        assert_eq!(
            renderer.zero_baseline_channel(),
            None,
            "bare rect has no baseline"
        );

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 2);
    }

    /// A zero-width bin (x1 == x2) and a null endpoint are skipped, never
    /// panicking — only the one valid bin draws.
    #[test]
    fn rect_skips_degenerate_and_null_rows() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x1", DataType::Float64, true),
            Field::new("x2", DataType::Float64, true),
            Field::new("y", DataType::Float64, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![Some(0.0), Some(1.0), Some(2.0)])),
                // row 1: x1==x2 (zero width); row 2: null upper edge.
                Arc::new(Float64Array::from(vec![Some(1.0), Some(1.0), None])),
                Arc::new(Float64Array::from(vec![Some(10.0), Some(20.0), Some(15.0)])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "x1".to_string());
        cm.insert(Channel::X2, "x2".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let (xr, yr) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        let renderer = RectRenderer { kind: RectKind::Y };
        renderer.augment_scales(&mut scales, &batch, &cm, xr, yr);

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene),
            1,
            "only the single well-formed bin draws (zero-width + null skipped)"
        );
    }

    /// A categorical fill column colours each rect — still one fill per row.
    #[test]
    fn rect_categorical_fill() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x1", DataType::Float64, false),
            Field::new("x2", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("g", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 1.0])),
                Arc::new(Float64Array::from(vec![1.0, 2.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0])),
                Arc::new(StringArray::from(vec!["a", "b"])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "x1".to_string());
        cm.insert(Channel::X2, "x2".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.insert(Channel::Fill, "g".to_string());

        let (xr, yr) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        let renderer = RectRenderer { kind: RectKind::Y };
        renderer.augment_scales(&mut scales, &batch, &cm, xr, yr);

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene),
            2,
            "one filled rect per row, coloured by g"
        );
    }

    /// A genuine (non-null) NaN in both x-edges of a row is dropped, not handed
    /// to Vello as malformed geometry; the finite rows still draw. `columns_extent`
    /// ignores NaN, so the synthesized scale stays finite.
    #[test]
    fn rect_skips_non_finite_edges() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x1", DataType::Float64, false),
            Field::new("x2", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0, f64::NAN, 2.0])),
                Arc::new(Float64Array::from(vec![1.0, f64::NAN, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 15.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "x1".to_string());
        cm.insert(Channel::X2, "x2".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let (xr, yr) = ((40.0, 600.0), (450.0, 20.0));
        let mut scales = infer_scales(&batch, &cm, xr, yr);
        let renderer = RectRenderer { kind: RectKind::Y };
        renderer.augment_scales(&mut scales, &batch, &cm, xr, yr);
        match scales.get(Channel::X) {
            Some(Scale::Linear {
                domain_min,
                domain_max,
                ..
            }) => {
                assert!(domain_min.is_finite() && domain_max.is_finite());
                assert_eq!(*domain_min, 0.0);
                assert_eq!(*domain_max, 3.0);
            }
            other => panic!("expected finite Linear X scale, got {other:?}"),
        }

        let mut scene = Scene::new();
        renderer.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(
            count_scene_paths(&scene),
            2,
            "the NaN-edged row is dropped; the two finite bins draw"
        );
    }

    /// On a normalised stacked rect (`__bf_stack_*` edges in `[0, 1]`),
    /// `RectRenderer` reads the segment's raw total from `__bf_count` so
    /// `__bf_selected_count` divides by the segment count rather than the
    /// normalised share (which would clamp a non-empty selection to 1.0).
    #[test]
    fn rect_stacked_normalised_highlight_uses_segment_count_not_share_span() {
        // RectKind::Y: two segments in one bin, each spanning 0.5 of [0, 1]
        // (mapped to pixel y [200.0, 0.0], so each segment is 100px tall).
        // Row 0 (`y=[0.0, 0.5]`, pixel `[200, 100]`): count=4, selected=1 (25% -> edge at y=175).
        // Row 1 (`y=[0.5, 1.0]`, pixel `[100, 0]`): count=4, selected=3 (75% -> edge at y=25).
        let schema_y = Arc::new(Schema::new(vec![
            Field::new("x1", DataType::Float64, false),
            Field::new("x2", DataType::Float64, false),
            Field::new(crate::channel::STACK_LO_Y_COL, DataType::Float64, false),
            Field::new(crate::channel::STACK_HI_Y_COL, DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
            Field::new(SELECTED_COUNT_COLUMN, DataType::Float64, true),
        ]));
        let batch_y = RecordBatch::try_new(
            schema_y,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 0.0])),
                Arc::new(Float64Array::from(vec![1.0, 1.0])),
                Arc::new(Float64Array::from(vec![0.0, 0.5])),
                Arc::new(Float64Array::from(vec![0.5, 1.0])),
                Arc::new(Float64Array::from(vec![4.0, 4.0])),
                Arc::new(Float64Array::from(vec![Some(1.0), Some(3.0)])),
            ],
        )
        .unwrap();
        let mut cm_y = ChannelMap::new();
        cm_y.insert(Channel::X1, "x1".to_string());
        cm_y.insert(Channel::X2, "x2".to_string());
        cm_y.insert(Channel::Y1, crate::channel::STACK_LO_Y_COL.to_string());
        cm_y.insert(Channel::Y2, crate::channel::STACK_HI_Y_COL.to_string());
        cm_y.insert(Channel::Y, crate::channel::STACK_HI_Y_COL.to_string());

        let mut scales_y = ScaleSet::new();
        scales_y.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 0.0,
                range_end: 100.0,
            },
        );
        scales_y.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 200.0,
                range_end: 0.0,
            },
        );
        let mut scene_y = Scene::new();
        RectRenderer { kind: RectKind::Y }.render(&mut scene_y, &batch_y, &cm_y, &scales_y, None);
        assert_eq!(
            count_scene_paths(&scene_y),
            4,
            "two whole segments + two selected overdraws"
        );
        let coords_y: Vec<f32> = scene_y
            .encoding()
            .path_data
            .iter()
            .map(|w| f32::from_bits(*w))
            .collect();
        assert!(
            coords_y.iter().any(|&v| (v - 175.0).abs() < 0.01),
            "row 0 overdraw (1/4 of 100px from y=200) must stop at y=175, got {coords_y:?}"
        );
        assert!(
            coords_y.iter().any(|&v| (v - 25.0).abs() < 0.01),
            "row 1 overdraw (3/4 of 100px from y=100) must stop at y=25, got {coords_y:?}"
        );

        // RectKind::X: horizontal mirror on pixel x [0.0, 200.0].
        // Row 0 (`x=[0.0, 0.5]`, pixel `[0, 100]`): count=4, selected=1 (25% -> edge at x=25).
        // Row 1 (`x=[0.5, 1.0]`, pixel `[100, 200]`): count=4, selected=3 (75% -> edge at x=175).
        let schema_x = Arc::new(Schema::new(vec![
            Field::new("y1", DataType::Float64, false),
            Field::new("y2", DataType::Float64, false),
            Field::new(crate::channel::STACK_LO_X_COL, DataType::Float64, false),
            Field::new(crate::channel::STACK_HI_X_COL, DataType::Float64, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
            Field::new(SELECTED_COUNT_COLUMN, DataType::Float64, true),
        ]));
        let batch_x = RecordBatch::try_new(
            schema_x,
            vec![
                Arc::new(Float64Array::from(vec![0.0, 0.0])),
                Arc::new(Float64Array::from(vec![1.0, 1.0])),
                Arc::new(Float64Array::from(vec![0.0, 0.5])),
                Arc::new(Float64Array::from(vec![0.5, 1.0])),
                Arc::new(Float64Array::from(vec![4.0, 4.0])),
                Arc::new(Float64Array::from(vec![Some(1.0), Some(3.0)])),
            ],
        )
        .unwrap();
        let mut cm_x = ChannelMap::new();
        cm_x.insert(Channel::Y1, "y1".to_string());
        cm_x.insert(Channel::Y2, "y2".to_string());
        cm_x.insert(Channel::X1, crate::channel::STACK_LO_X_COL.to_string());
        cm_x.insert(Channel::X2, crate::channel::STACK_HI_X_COL.to_string());
        cm_x.insert(Channel::X, crate::channel::STACK_HI_X_COL.to_string());

        let mut scales_x = ScaleSet::new();
        scales_x.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 0.0,
                range_end: 200.0,
            },
        );
        scales_x.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 100.0,
                range_end: 0.0,
            },
        );
        let mut scene_x = Scene::new();
        RectRenderer { kind: RectKind::X }.render(&mut scene_x, &batch_x, &cm_x, &scales_x, None);
        assert_eq!(count_scene_paths(&scene_x), 4);
        let coords_x: Vec<f32> = scene_x
            .encoding()
            .path_data
            .iter()
            .map(|w| f32::from_bits(*w))
            .collect();
        assert!(
            coords_x.iter().any(|&v| (v - 25.0).abs() < 0.01),
            "rectX row 0 overdraw (1/4 of 100px from x=0) must stop at x=25, got {coords_x:?}"
        );
        assert!(
            coords_x.iter().any(|&v| (v - 175.0).abs() < 0.01),
            "rectX row 1 overdraw (3/4 of 100px from x=100) must stop at x=175, got {coords_x:?}"
        );
    }

    /// When a stacked rect batch carries no `__bf_count` column, `RectRenderer`
    /// falls back to the segment edge span `ybv - yav` (not the stack top `ybv`).
    #[test]
    fn rect_stacked_highlight_without_count_column_uses_segment_edge_span() {
        // Upper segment spans y=[4.0, 8.0] (height 4, pixel [100, 0]) with
        // selected=3 -> 3/4 = 75% -> edge at y=25 (dividing by ybv=8 would put
        // the edge at y=62.5).
        let schema = Arc::new(Schema::new(vec![
            Field::new("x1", DataType::Float64, false),
            Field::new("x2", DataType::Float64, false),
            Field::new(crate::channel::STACK_LO_Y_COL, DataType::Float64, false),
            Field::new(crate::channel::STACK_HI_Y_COL, DataType::Float64, false),
            Field::new(SELECTED_COUNT_COLUMN, DataType::Float64, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![0.0])),
                Arc::new(Float64Array::from(vec![1.0])),
                Arc::new(Float64Array::from(vec![4.0])),
                Arc::new(Float64Array::from(vec![8.0])),
                Arc::new(Float64Array::from(vec![Some(3.0)])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "x1".to_string());
        cm.insert(Channel::X2, "x2".to_string());
        cm.insert(Channel::Y1, crate::channel::STACK_LO_Y_COL.to_string());
        cm.insert(Channel::Y2, crate::channel::STACK_HI_Y_COL.to_string());
        cm.insert(Channel::Y, crate::channel::STACK_HI_Y_COL.to_string());

        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 0.0,
                range_end: 100.0,
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 8.0,
                range_start: 200.0,
                range_end: 0.0,
            },
        );
        let mut scene = Scene::new();
        RectRenderer { kind: RectKind::Y }.render(&mut scene, &batch, &cm, &scales, None);
        assert_eq!(count_scene_paths(&scene), 2);
        let coords: Vec<f32> = scene
            .encoding()
            .path_data
            .iter()
            .map(|w| f32::from_bits(*w))
            .collect();
        assert!(
            coords.iter().any(|&v| (v - 25.0).abs() < 0.01),
            "fallback edge span ybv-yav=4 with selected=3 must reach y=25, got {coords:?}"
        );
    }
}

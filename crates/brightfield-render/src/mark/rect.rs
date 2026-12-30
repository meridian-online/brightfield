//! Rect mark renderer (`rect`, `rectX`, and `rectY`).

use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{MarkStackOffset, Series};
use kurbo::Rect;
use vello::Scene;

use crate::channel::{Channel, ChannelMap};
use crate::paint::Paint;
use crate::scale::{merge_cell_extent, ScaleSet};

use super::outline::{is_filled, outline_stroke, Outline};
use super::series::series_column;
use super::stack::{
    binned_stack_series_rank, column_is_temporal, compute_stacks, needs_render_recompute,
    offset_is_active, plot_series_rank, recompute_binned_stack, snap_interval, OrderKeys,
    StackBucketKey, StackItem,
};
use super::{
    apply_highlight, column_as_f64, column_as_labels, draw_rect_shape, inset_rect_sides,
    mark_side_insets, rect_radii, remainder_ink, selected_counts, selected_fraction_of,
    selected_tip, value_key, FillColour, HighlightState, MarkRenderer, DENSITY_COUNT_COL,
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

/// Each row's two edges on one axis, one column for each edge.
type Edges = (Vec<Option<f64>>, Vec<Option<f64>>);

/// Whether `channel` is bound to a column or numeric literal.
fn has_bound(channel_map: &ChannelMap, channel: Channel) -> bool {
    channel_map.get(channel).is_some() || channel_map.literal(channel).is_some()
}

/// Read a positional channel as column values or a repeated literal.
fn bound_values(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    channel: Channel,
) -> Option<Vec<Option<f64>>> {
    if let Some(col) = channel_map.get(channel) {
        column_as_f64(batch, col)
    } else {
        channel_map
            .literal(channel)
            .map(|lit| vec![Some(lit); batch.num_rows()])
    }
}

/// Expand a single positional channel via `interval:` into `(lo, hi)` edges.
fn interval_edges(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    channel: Channel,
) -> Option<Edges> {
    let interval = channel_map.style().interval.as_ref()?;
    let col = channel_map.get(channel);
    let vals = bound_values(batch, channel_map, channel)?;
    let is_time = col.is_some_and(|c| column_is_temporal(batch, c));
    let mut lo = Vec::with_capacity(vals.len());
    let mut hi = Vec::with_capacity(vals.len());
    for v in vals {
        match v.and_then(|x| snap_interval(x, is_time, interval)) {
            Some((a, b)) => {
                lo.push(Some(a));
                hi.push(Some(b));
            }
            None => {
                lo.push(None);
                hi.push(None);
            }
        }
    }
    Some((lo, hi))
}

/// Parameters describing one axis resolved by [`RectRenderer::axis_edges`].
struct AxisSpec<'a> {
    ranged: bool,
    interval: (Channel, Channel),
    value: Channel,
    stack_lo: &'a str,
    other_edges: Option<&'a Edges>,
    other_explicit: bool,
}

impl RectRenderer {
    /// Per-row data-space edges `(a, b)` for one axis. Supports SQL-stacked
    /// binned rects (recomputing `center`, `wiggle`, `sum`, `appearance`, and
    /// `inside-out` from the raw measure), explicit `x1`/`x2` or `y1`/`y2`
    /// bounds (columns or literals), `interval:` expansion, and zero-baselined
    /// values.
    fn axis_edges(
        &self,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
        spec: AxisSpec<'_>,
    ) -> Option<Edges> {
        let AxisSpec {
            ranged,
            interval,
            value,
            stack_lo,
            other_edges,
            other_explicit,
        } = spec;
        let style = channel_map.style();
        let sql_stacked = channel_map.get(interval.0).is_some_and(|c| c == stack_lo);
        if sql_stacked {
            if needs_render_recompute(style) {
                let bin_ch = match value {
                    Channel::Y => Channel::X,
                    _ => Channel::Y,
                };
                let measure_col = channel_map.stack_measure().unwrap_or(DENSITY_COUNT_COL);
                let group_col = channel_map
                    .stacked_group()
                    .or_else(|| series_column(channel_map, Channel::Fill))
                    .or_else(|| series_column(channel_map, Channel::Stroke));
                if let Some(group_col) = group_col {
                    if let Some(edges) =
                        recompute_binned_stack(batch, channel_map, bin_ch, group_col, measure_col)
                    {
                        return Some(edges);
                    }
                }
            }
            let a = column_as_f64(batch, channel_map.get(interval.0)?)?;
            let b = column_as_f64(batch, channel_map.get(interval.1)?)?;
            return Some((a, b));
        }

        let has_lo = has_bound(channel_map, interval.0);
        let has_hi = has_bound(channel_map, interval.1);
        if ranged || (has_lo && has_hi) {
            if has_lo && has_hi {
                let a = bound_values(batch, channel_map, interval.0)?;
                let b = bound_values(batch, channel_map, interval.1)?;
                return Some((a, b));
            }
            if let Some(edges) = interval_edges(batch, channel_map, value) {
                return Some(edges);
            }
            if !has_lo && !has_hi && other_edges.is_some() && has_bound(channel_map, value) {
                // Fall through to single-value stacking for bare `rect` when
                // `y1`/`y2` are omitted and `y` is bound.
            } else {
                let a = bound_values(batch, channel_map, interval.0)?;
                let b = bound_values(batch, channel_map, interval.1)?;
                return Some((a, b));
            }
        }

        // Single-value axis on `rectX`/`rectY`: allow optional single explicit end
        // (`y1`/`y2` or `x1`/`x2`) paired with the value channel or zero.
        if has_lo || has_hi {
            let zeros = || vec![Some(0.0); batch.num_rows()];
            return Some(if has_lo {
                (
                    bound_values(batch, channel_map, interval.0)?,
                    bound_values(batch, channel_map, value).unwrap_or_else(zeros),
                )
            } else {
                (
                    bound_values(batch, channel_map, value).unwrap_or_else(zeros),
                    bound_values(batch, channel_map, interval.1)?,
                )
            });
        }

        // When the ranged axis already had explicit bounds (so it did not
        // consume `interval`), apply `interval` on the value axis.
        if other_explicit {
            if let Some(edges) = interval_edges(batch, channel_map, value) {
                return Some(edges);
            }
        }

        let v = bound_values(batch, channel_map, value)?;
        let series_col = series_column(channel_map, Channel::Fill)
            .or_else(|| series_column(channel_map, Channel::Stroke));
        let should_stack = !matches!(style.series, Series::One)
            && (offset_is_active(style)
                || style.order.is_some()
                || style.reverse
                || series_col.is_some());
        if should_stack {
            if let Some((oa, ob)) = other_edges {
                let series_labels = series_col.and_then(|col| column_as_labels(batch, col));
                let order_keys = OrderKeys::of(batch, style, series_col);
                let panels = (!channel_map.facets().is_empty())
                    .then(|| crate::facet::row_panels(batch, channel_map.facets()));
                let items: Vec<StackItem<'_>> = (0..batch.num_rows())
                    .filter_map(|row| {
                        let lo = oa[row].filter(|x| x.is_finite())?;
                        let hi = ob[row].filter(|x| x.is_finite())?;
                        let value = v[row].filter(|x| x.is_finite())?;
                        let panel = panels.as_ref().map_or(0, |p| p[row]);
                        Some(StackItem {
                            row,
                            panel,
                            bucket: StackBucketKey::Span(value_key(lo), value_key(hi)),
                            pos: lo,
                            series: series_labels
                                .as_ref()
                                .and_then(|labels| labels[row].as_deref()),
                            order_key: order_keys.as_ref().and_then(|k| k.get(row)),
                            value,
                        })
                    })
                    .collect();
                let spans = compute_stacks(
                    batch.num_rows(),
                    items,
                    style.order.as_ref(),
                    style.reverse,
                    style.offset.unwrap_or(MarkStackOffset::None),
                    channel_map.stack_series_rank(),
                );
                let lo = spans.iter().map(|s| s.map(|sp| sp.from)).collect();
                let hi = spans.iter().map(|s| s.map(|sp| sp.to)).collect();
                return Some((lo, hi));
            }
        }
        let baseline = vec![Some(0.0); v.len()];
        Some((baseline, v))
    }

    /// Each row's edges on x and on y, in the data's units.
    pub(super) fn edges(
        &self,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
    ) -> Option<(Edges, Edges)> {
        let explicit_x = has_bound(channel_map, Channel::X1) && has_bound(channel_map, Channel::X2);
        let explicit_y = has_bound(channel_map, Channel::Y1) && has_bound(channel_map, Channel::Y2);
        match self.kind {
            RectKind::Xy => {
                let x = self.axis_edges(
                    batch,
                    channel_map,
                    AxisSpec {
                        ranged: true,
                        interval: (Channel::X1, Channel::X2),
                        value: Channel::X,
                        stack_lo: crate::channel::STACK_LO_X_COL,
                        other_edges: None,
                        other_explicit: explicit_y,
                    },
                )?;
                let y = self.axis_edges(
                    batch,
                    channel_map,
                    AxisSpec {
                        ranged: true,
                        interval: (Channel::Y1, Channel::Y2),
                        value: Channel::Y,
                        stack_lo: crate::channel::STACK_LO_Y_COL,
                        other_edges: Some(&x),
                        other_explicit: explicit_x,
                    },
                )?;
                Some((x, y))
            }
            RectKind::Y => {
                let x = self.axis_edges(
                    batch,
                    channel_map,
                    AxisSpec {
                        ranged: true,
                        interval: (Channel::X1, Channel::X2),
                        value: Channel::X,
                        stack_lo: crate::channel::STACK_LO_X_COL,
                        other_edges: None,
                        other_explicit: explicit_y,
                    },
                )?;
                let y = self.axis_edges(
                    batch,
                    channel_map,
                    AxisSpec {
                        ranged: false,
                        interval: (Channel::Y1, Channel::Y2),
                        value: Channel::Y,
                        stack_lo: crate::channel::STACK_LO_Y_COL,
                        other_edges: Some(&x),
                        other_explicit: explicit_x,
                    },
                )?;
                Some((x, y))
            }
            RectKind::X => {
                let y = self.axis_edges(
                    batch,
                    channel_map,
                    AxisSpec {
                        ranged: true,
                        interval: (Channel::Y1, Channel::Y2),
                        value: Channel::Y,
                        stack_lo: crate::channel::STACK_LO_Y_COL,
                        other_edges: None,
                        other_explicit: explicit_x,
                    },
                )?;
                let x = self.axis_edges(
                    batch,
                    channel_map,
                    AxisSpec {
                        ranged: false,
                        interval: (Channel::X1, Channel::X2),
                        value: Channel::X,
                        stack_lo: crate::channel::STACK_LO_X_COL,
                        other_edges: Some(&y),
                        other_explicit: explicit_y,
                    },
                )?;
                Some((x, y))
            }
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

        let Some(((xa, xb), (ya, yb))) = self.edges(batch, channel_map) else {
            return;
        };

        let counts = selected_counts(batch);
        // A stacked binned rect carries its segment's own measure, a count or a
        // sum, in the column `ChannelMap::stack_measure` names, beside its stack
        // edges (`__bf_stack_y1`/`__bf_stack_y2` or `_x1`/`_x2`). Under
        // `stackOffset: normalize` those edges are per-bin shares in `[0, 1]`,
        // while `__bf_selected_count` is the selected part of that measure, so
        // the measure is what it is a fraction of. A map that names no measure
        // is read as a plain histogram's, in `__bf_count`; where the batch has
        // no such column, the edge span `ybv - yav` / `xbv - xav` is used.
        let stacked = match self.kind {
            RectKind::Y => channel_map.get(Channel::Y1) == Some(crate::channel::STACK_LO_Y_COL),
            RectKind::X => channel_map.get(Channel::X1) == Some(crate::channel::STACK_LO_X_COL),
            RectKind::Xy => false,
        };
        let segment_totals = stacked
            .then(|| {
                let measure = channel_map.stack_measure().unwrap_or(DENSITY_COUNT_COL);
                column_as_f64(batch, measure)
            })
            .flatten();
        let insets = mark_side_insets(channel_map);
        let radii = rect_radii(channel_map);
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
            let Some(rect) = inset_rect_sides(left, top, right, bottom, insets) else {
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
            draw_rect_shape(
                &paint,
                scene,
                i,
                rect,
                radii,
                (filled.then(|| muted(ink)), line.map(muted)),
            );

            // THE PART-OF-WHOLE READING. When the batch carries a per-group
            // count of selected rows, the whole bar above has just been drawn
            // deemphasised — it is the denominator — and the selected part is
            // overdrawn on it at full ink, growing from the same baseline. So a
            // selection reads as a fraction of a bar that did not move, rather
            // than as a bar that changed height for reasons off the page.
            //
            // Only a value form has a baseline to grow that part from; the
            // fully-ranged `rect` has none, so it keeps the deemphasised whole.
            // The fraction is of the SEGMENT's own total, `segment_totals`, which
            // is in the units of `__bf_selected_count` even when
            // `stackOffset: normalize` scales the drawn edges into `[0, 1]`;
            // otherwise the edge span `ybv - yav` (or `xbv - xav`) gives the
            // bar's value on unstacked rects.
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
                draw_rect_shape(&paint, scene, i, part, radii, (filled.then_some(ink), line));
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

    fn plot_stack_series_rank(
        &self,
        batch: &RecordBatch,
        channel_map: &ChannelMap,
    ) -> Option<std::collections::HashMap<Option<String>, usize>> {
        let style = channel_map.style();
        let (interval, value, stack_lo, bin_ch, other_interval, other_value, other_stack_lo) =
            match self.kind {
                RectKind::Xy | RectKind::Y => (
                    (Channel::Y1, Channel::Y2),
                    Channel::Y,
                    crate::channel::STACK_LO_Y_COL,
                    Channel::X,
                    (Channel::X1, Channel::X2),
                    Channel::X,
                    crate::channel::STACK_LO_X_COL,
                ),
                RectKind::X => (
                    (Channel::X1, Channel::X2),
                    Channel::X,
                    crate::channel::STACK_LO_X_COL,
                    Channel::Y,
                    (Channel::Y1, Channel::Y2),
                    Channel::Y,
                    crate::channel::STACK_LO_Y_COL,
                ),
            };
        let sql_stacked = channel_map.get(interval.0).is_some_and(|c| c == stack_lo);
        if sql_stacked {
            if !needs_render_recompute(style) {
                return None;
            }
            let measure_col = channel_map.stack_measure().unwrap_or(DENSITY_COUNT_COL);
            let group_col = channel_map
                .stacked_group()
                .or_else(|| series_column(channel_map, Channel::Fill))
                .or_else(|| series_column(channel_map, Channel::Stroke))?;
            return binned_stack_series_rank(batch, channel_map, bin_ch, group_col, measure_col);
        }
        if has_bound(channel_map, interval.0) || has_bound(channel_map, interval.1) {
            return None;
        }
        let other_explicit =
            has_bound(channel_map, other_interval.0) && has_bound(channel_map, other_interval.1);
        if other_explicit && style.interval.is_some() {
            return None;
        }
        let series_col = series_column(channel_map, Channel::Fill)
            .or_else(|| series_column(channel_map, Channel::Stroke));
        let should_stack = !matches!(style.series, Series::One)
            && (offset_is_active(style)
                || style.order.is_some()
                || style.reverse
                || series_col.is_some());
        if !should_stack {
            return None;
        }
        let other_edges = self.axis_edges(
            batch,
            channel_map,
            AxisSpec {
                ranged: true,
                interval: other_interval,
                value: other_value,
                stack_lo: other_stack_lo,
                other_edges: None,
                other_explicit: false,
            },
        )?;
        let v = bound_values(batch, channel_map, value)?;
        let series_labels = series_col.and_then(|col| column_as_labels(batch, col));
        let items: Vec<StackItem<'_>> = (0..batch.num_rows())
            .filter_map(|row| {
                let lo = other_edges.0[row].filter(|x| x.is_finite())?;
                let hi = other_edges.1[row].filter(|x| x.is_finite())?;
                let value = v[row].filter(|x| x.is_finite())?;
                Some(StackItem {
                    row,
                    panel: 0,
                    bucket: StackBucketKey::Span(value_key(lo), value_key(hi)),
                    pos: lo,
                    series: series_labels
                        .as_ref()
                        .and_then(|labels| labels[row].as_deref()),
                    order_key: None,
                    value,
                })
            })
            .collect();
        plot_series_rank(&items, style)
    }

    fn zero_baseline_channel_for_map(&self, channel_map: &ChannelMap) -> Option<Channel> {
        let explicit_pair = |lo: Channel, hi: Channel, stack_lo: &str| {
            has_bound(channel_map, lo)
                && has_bound(channel_map, hi)
                && channel_map.get(lo) != Some(stack_lo)
        };
        let value_interval = |lo: Channel, hi: Channel| {
            channel_map.style().interval.is_some()
                && has_bound(channel_map, lo)
                && has_bound(channel_map, hi)
        };
        match self.kind {
            RectKind::Xy => None,
            RectKind::Y
                if explicit_pair(Channel::Y1, Channel::Y2, crate::channel::STACK_LO_Y_COL)
                    || value_interval(Channel::X1, Channel::X2) =>
            {
                None
            }
            RectKind::X
                if explicit_pair(Channel::X1, Channel::X2, crate::channel::STACK_LO_X_COL)
                    || value_interval(Channel::Y1, Channel::Y2) =>
            {
                None
            }
            RectKind::Y => Some(Channel::Y),
            RectKind::X => Some(Channel::X),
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
        merge_ends(scales, batch, channel_map, x_range, y_range);
        // Expand interval/recomputed stack edges so they never clip outside the
        // inferred domain.
        if channel_map.style().interval.is_some()
            || needs_render_recompute(channel_map.style())
            || channel_map.style().offset.is_some()
            || has_bound(channel_map, Channel::X1)
            || has_bound(channel_map, Channel::Y1)
        {
            if let Some(((xa, xb), (ya, yb))) = self.edges(batch, channel_map) {
                if let Some((min, max)) = columns_extent(&[&xa, &xb]) {
                    merge_cell_extent(scales, Channel::X, min, max, x_range);
                }
                if let Some((min, max)) = columns_extent(&[&ya, &yb]) {
                    merge_cell_extent(scales, Channel::Y, min, max, y_range);
                }
            }
        }
    }
}

/// Widen the plot's x and y scales over a mark's `x1..x2` and `y1..y2`.
///
/// An axis written as two ends has no bare `x` or `y` column, so `infer_scales`
/// builds no `Channel::X` or `Channel::Y` for the axes and the grid to read. One
/// linear scale is made here over both ends, so that both are placed by it.
///
/// Two limits come from `merge_cell_extent`. An axis another mark has already
/// made one of categories is left as it is, so an interval past its ends is cut
/// off. And ends that are times, on a plot where nothing else has made the axis
/// one of time, are drawn on a linear axis of microseconds. A bin over dates
/// binds the bare channel too, and has a time axis.
pub(super) fn merge_ends(
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    if let (Some(x1c), Some(x2c)) = (channel_map.get(Channel::X1), channel_map.get(Channel::X2)) {
        if let (Some(x1), Some(x2)) = (column_as_f64(batch, x1c), column_as_f64(batch, x2c)) {
            if let Some((min, max)) = columns_extent(&[&x1, &x2]) {
                merge_cell_extent(scales, Channel::X, min, max, x_range);
            }
        }
    }
    if let (Some(y1c), Some(y2c)) = (channel_map.get(Channel::Y1), channel_map.get(Channel::Y2)) {
        if let (Some(y1), Some(y2)) = (column_as_f64(batch, y1c), column_as_f64(batch, y2c)) {
            if let Some((min, max)) = columns_extent(&[&y1, &y2]) {
                merge_cell_extent(scales, Channel::Y, min, max, y_range);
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

    /// The selected part of a normalised stack of sums is a fraction of the
    /// segment's own sum, which is not in the column a histogram counts into.
    #[test]
    fn a_normalised_stack_of_sums_highlights_a_fraction_of_the_sum() {
        use brightfield_spec::ast::Component;
        let spec = brightfield_spec::parse::parse_spec(
            "data:\n  t: [{ v: 1, c: a }]\nplot:\n  - { mark: rectY, data: { from: t }, \
             x: { bin: v }, y: { sum: { sql: v * 2 } }, stroke: c }\nstackOffset: normalize\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let Some(Component::Plot(plot)) = &spec.root else {
            panic!("a plot");
        };
        let Component::Mark(mark) = &plot.items[0] else {
            panic!("a mark");
        };
        let cm = ChannelMap::from_mark_in(mark, Some(plot));
        let measure = cm.stack_measure().expect("a stack");
        assert_ne!(measure, DENSITY_COUNT_COL);

        // Two segments of a sum of 4, each half of the bar: 1 and 3 selected.
        let columns = [
            (cm.get(Channel::X1).unwrap(), [0.0, 0.0]),
            (cm.get(Channel::X2).unwrap(), [1.0, 1.0]),
            (cm.get(Channel::Y1).unwrap(), [0.0, 0.5]),
            (cm.get(Channel::Y2).unwrap(), [0.5, 1.0]),
            (measure, [4.0, 4.0]),
            (SELECTED_COUNT_COLUMN, [1.0, 3.0]),
        ];
        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(
                columns
                    .iter()
                    .map(|(name, _)| Field::new(*name, DataType::Float64, false))
                    .collect::<Vec<_>>(),
            )),
            columns
                .iter()
                .map(|(_, held)| Arc::new(Float64Array::from(held.to_vec())) as _)
                .collect(),
        )
        .unwrap();
        let mut scales = ScaleSet::new();
        for (channel, range_start, range_end) in
            [(Channel::X, 0.0, 100.0), (Channel::Y, 200.0, 0.0)]
        {
            scales.insert(
                channel,
                Scale::Linear {
                    domain_min: 0.0,
                    domain_max: 1.0,
                    range_start,
                    range_end,
                    tuning: Default::default(),
                },
            );
        }
        let mut scene = Scene::new();
        RectRenderer { kind: RectKind::Y }.render(&mut scene, &batch, &cm, &scales, None);
        let drawn: Vec<f32> = scene
            .encoding()
            .path_data
            .iter()
            .map(|w| f32::from_bits(*w))
            .collect();
        // A quarter of the lower segment and three quarters of the upper.
        for edge in [175.0, 25.0] {
            assert!(
                drawn.iter().any(|v| (v - edge).abs() < 0.01),
                "no edge at {edge}: {drawn:?}"
            );
        }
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
                tuning: Default::default(),
            },
        );
        scales_y.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 200.0,
                range_end: 0.0,
                tuning: Default::default(),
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
                tuning: Default::default(),
            },
        );
        scales_x.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 100.0,
                range_end: 0.0,
                tuning: Default::default(),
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
                tuning: Default::default(),
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 8.0,
                range_start: 200.0,
                range_end: 0.0,
                tuning: Default::default(),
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

    #[test]
    fn rect_explicit_bounds_interval_and_stack_recompute() {
        use arrow::array::ArrayRef;
        use brightfield_spec::layout::{Interval, MarkStackOffset, MarkStyle, Series, StackOrder};

        // Explicit `y1`/`y2` on `rectY` drops forced zero baseline.
        let batch = RecordBatch::try_from_iter([
            (
                "x1",
                Arc::new(Float64Array::from(vec![0.0, 1.0])) as ArrayRef,
            ),
            ("x2", Arc::new(Float64Array::from(vec![1.0, 2.0]))),
            ("y1", Arc::new(Float64Array::from(vec![10.0, 12.0]))),
            ("y2", Arc::new(Float64Array::from(vec![20.0, 22.0]))),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X1, "x1".into());
        cm.insert(Channel::X2, "x2".into());
        cm.insert(Channel::Y1, "y1".into());
        cm.insert(Channel::Y2, "y2".into());
        let rect_y = RectRenderer { kind: RectKind::Y };
        assert_eq!(rect_y.zero_baseline_channel_for_map(&cm), None);
        let mut scales = infer_scales(&batch, &cm, (40.0, 400.0), (300.0, 20.0));
        rect_y.augment_scales(&mut scales, &batch, &cm, (40.0, 400.0), (300.0, 20.0));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_min(), Some(10.0));

        // `interval` expands single `x` into `[floor(x/step)*step, +step]`.
        let iv_batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.5, 4.2])) as ArrayRef,
            ),
            ("y", Arc::new(Float64Array::from(vec![5.0, 8.0]))),
        ])
        .expect("iv batch");
        let mut iv_cm = ChannelMap::new();
        iv_cm.insert(Channel::X, "x".into());
        iv_cm.insert(Channel::Y, "y".into());
        iv_cm.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        let ((xa, xb), _) = rect_y.edges(&iv_batch, &iv_cm).expect("edges");
        assert_eq!(xa, vec![Some(0.0), Some(4.0)]);
        assert_eq!(xb, vec![Some(2.0), Some(6.0)]);

        // Unbinned `rectY` with `z`, `order: z`, `reverse: true`, and `offset: center`.
        let s_batch = RecordBatch::try_from_iter([
            (
                "x1",
                Arc::new(Float64Array::from(vec![0.0, 0.0])) as ArrayRef,
            ),
            ("x2", Arc::new(Float64Array::from(vec![1.0, 1.0]))),
            ("y", Arc::new(Float64Array::from(vec![2.0, 6.0]))),
            ("v", Arc::new(StringArray::from(vec!["a", "b"]))),
        ])
        .expect("s batch");
        let mut s_cm = ChannelMap::new();
        s_cm.insert(Channel::X1, "x1".into());
        s_cm.insert(Channel::X2, "x2".into());
        s_cm.insert(Channel::Y, "y".into());
        s_cm.set_style(MarkStyle {
            series: Series::Column("v".into()),
            order: Some(StackOrder::Z),
            reverse: true,
            offset: Some(MarkStackOffset::Center),
            ..MarkStyle::default()
        });
        let (_, (ya, yb)) = rect_y.edges(&s_batch, &s_cm).expect("stacked edges");
        assert_eq!(ya, vec![Some(6.0), Some(0.0)]);
        assert_eq!(yb, vec![Some(8.0), Some(6.0)]);

        // Unbinned `rectY` with categorical `fill` (no explicit `z`) stacks too.
        let mut fill_cm = ChannelMap::new();
        fill_cm.insert(Channel::X1, "x1".into());
        fill_cm.insert(Channel::X2, "x2".into());
        fill_cm.insert(Channel::Y, "y".into());
        fill_cm.insert(Channel::Fill, "v".into());
        let (_, (fya, fyb)) = rect_y.edges(&s_batch, &fill_cm).expect("fill stacked");
        assert_eq!(fya, vec![Some(0.0), Some(2.0)]);
        assert_eq!(fyb, vec![Some(2.0), Some(8.0)]);

        // `rectY` with explicit `x1`/`x2` and `interval` expands `y` into `[lo, hi]`.
        let vi_batch = RecordBatch::try_from_iter([
            (
                "x1",
                Arc::new(Float64Array::from(vec![0.0, 1.0])) as ArrayRef,
            ),
            ("x2", Arc::new(Float64Array::from(vec![1.0, 2.0]))),
            ("y", Arc::new(Float64Array::from(vec![3.5, 7.2]))),
        ])
        .expect("vi batch");
        let mut vi_cm = ChannelMap::new();
        vi_cm.insert(Channel::X1, "x1".into());
        vi_cm.insert(Channel::X2, "x2".into());
        vi_cm.insert(Channel::Y, "y".into());
        vi_cm.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        assert_eq!(rect_y.zero_baseline_channel_for_map(&vi_cm), None);
        let (_, (vya, vyb)) = rect_y.edges(&vi_batch, &vi_cm).expect("val interval");
        assert_eq!(vya, vec![Some(2.0), Some(6.0)]);
        assert_eq!(vyb, vec![Some(4.0), Some(8.0)]);

        // `rectY` with bare `x` and `y` under `interval` expands `x` and leaves `y` at `[0, y]`.
        let ((_, _), (iya, iyb)) = rect_y.edges(&iv_batch, &iv_cm).expect("x interval edges");
        assert_eq!(iya, vec![Some(0.0), Some(0.0)]);
        assert_eq!(iyb, vec![Some(5.0), Some(8.0)]);

        // Mirror check for `rectX` with explicit `y1`/`y2` and `interval` on `x`.
        let rect_x = RectRenderer { kind: RectKind::X };
        let xi_batch = RecordBatch::try_from_iter([
            (
                "y1",
                Arc::new(Float64Array::from(vec![0.0, 1.0])) as ArrayRef,
            ),
            ("y2", Arc::new(Float64Array::from(vec![1.0, 2.0]))),
            ("x", Arc::new(Float64Array::from(vec![3.5, 7.2]))),
        ])
        .expect("xi batch");
        let mut xi_cm = ChannelMap::new();
        xi_cm.insert(Channel::Y1, "y1".into());
        xi_cm.insert(Channel::Y2, "y2".into());
        xi_cm.insert(Channel::X, "x".into());
        xi_cm.set_style(MarkStyle {
            interval: Some(Interval::Number(2.0)),
            ..MarkStyle::default()
        });
        assert_eq!(rect_x.zero_baseline_channel_for_map(&xi_cm), None);
        let ((xxa, xxb), _) = rect_x.edges(&xi_batch, &xi_cm).expect("x val interval");
        assert_eq!(xxa, vec![Some(2.0), Some(6.0)]);
        assert_eq!(xxb, vec![Some(4.0), Some(8.0)]);
    }
}

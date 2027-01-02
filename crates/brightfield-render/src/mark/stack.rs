//! Shared stack ordering, stack offsets, and interval snapping helpers for
//! `area`, `areaX`, `areaY`, `barX`, `barY`, `rect`, `rectX`, `rectY`, `ruleX`,
//! and `ruleY`.

use std::collections::HashMap;

use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{
    Interval, MarkStackOffset, MarkStyle, SortSpec, StackOrder, TimeIntervalUnit,
};

use crate::channel::{Channel, ChannelMap};
use crate::scale::{merge_cell_extent, ScaleSet};

use super::{column_as_f64, column_as_labels, value_key};

/// Explicit key used when ordering stacked rows by a column (`order: col`).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum OrderKey<'a> {
    Number(f64),
    Text(&'a str),
}

impl OrderKey<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Number(_), Self::Text(_)) => std::cmp::Ordering::Less,
            (Self::Text(_), Self::Number(_)) => std::cmp::Ordering::Greater,
        }
    }
}

/// Exact bucket key within a panel so distinct stack buckets cannot collide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum StackBucketKey {
    /// Single value position (used by `area*` and binned `rect*`).
    Pos(u64),
    /// Interval pair `(lo, hi)` (used by unbinned `rect*`).
    Span(u64, u64),
    /// Category band index assigned in first-appearance order (used by `bar*`).
    Band(u64),
}

/// One row entering a stack computation.
pub(super) struct StackItem<'a> {
    pub(super) row: usize,
    pub(super) panel: usize,
    pub(super) bucket: StackBucketKey,
    pub(super) pos: f64,
    pub(super) series: Option<&'a str>,
    pub(super) order_key: Option<OrderKey<'a>>,
    pub(super) value: f64,
}

/// Resulting stacked span for one row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StackSpan {
    /// End closer to the baseline (or bottom of this segment).
    pub(super) from: f64,
    /// End away from the baseline (or top of this segment).
    pub(super) to: f64,
    /// Whether this row sits at the outer tip of its signed stack.
    pub(super) outermost: bool,
}

/// Whether `style` requests a stack offset or order that SQL's single-SELECT
/// `stack_exprs` defers to `brightfield-render`.
pub(super) fn needs_render_recompute(style: &MarkStyle) -> bool {
    matches!(
        style.offset,
        Some(MarkStackOffset::Center | MarkStackOffset::Wiggle)
    ) || style.order.as_ref().is_some_and(StackOrder::is_whole_panel)
}

/// Whether `style` asks for stacking transforms even on a single series.
pub(super) fn offset_is_active(style: &MarkStyle) -> bool {
    matches!(
        style.offset,
        Some(MarkStackOffset::Normalize | MarkStackOffset::Center | MarkStackOffset::Wiggle)
    )
}

/// Read an explicit `order: col` column from `batch` as numbers or strings.
pub(super) struct OrderKeys {
    numbers: Option<Vec<Option<f64>>>,
    labels: Option<Vec<Option<String>>>,
}

impl OrderKeys {
    pub(super) fn of(
        batch: &RecordBatch,
        style: &MarkStyle,
        series_col: Option<&str>,
    ) -> Option<Self> {
        let col = match style.order.as_ref().map(|o| o.unwrap_direction().0) {
            Some(StackOrder::Column(col)) => col.as_str(),
            Some(StackOrder::Z) => series_col?,
            _ => return None,
        };
        let numbers = column_as_f64(batch, col);
        let labels = if numbers.is_none() {
            column_as_labels(batch, col)
        } else {
            None
        };
        if numbers.is_none() && labels.is_none() {
            return None;
        }
        Some(Self { numbers, labels })
    }

    pub(super) fn get(&self, row: usize) -> Option<OrderKey<'_>> {
        if let Some(nums) = &self.numbers {
            return nums.get(row).copied().flatten().map(OrderKey::Number);
        }
        self.labels
            .as_ref()?
            .get(row)?
            .as_deref()
            .map(OrderKey::Text)
    }
}

/// One placed row within a stack bucket before final offset shifting.
struct PlacedSegment<'a> {
    row: usize,
    series: Option<&'a str>,
    value: f64,
    from: f64,
    to: f64,
    outermost: bool,
}

/// Pair of nullable lower/upper edge vectors returned for a recomputed binned stack.
pub(super) type EdgeColumns = (Vec<Option<f64>>, Vec<Option<f64>>);

/// Resolve `(base_order, order_descending)` for `order` and `offset`, applying
/// Observable Plot's rule that `offset: wiggle` defaults to `order: inside-out`
/// when `order` is unspecified (leaving explicit `order: none` untouched).
fn effective_stack_order(
    order: Option<&StackOrder>,
    offset: MarkStackOffset,
) -> (Option<&StackOrder>, bool) {
    let effective = match order {
        Some(explicit) => Some(explicit),
        None if offset == MarkStackOffset::Wiggle => Some(&StackOrder::InsideOut),
        None => None,
    };
    match effective {
        Some(o) => {
            let (base, desc) = o.unwrap_direction();
            (Some(base), desc)
        }
        None => (None, false),
    }
}

/// Compute the plot-wide series rank map for `items` under `style`, or `None`
/// when `style` does not rank series plot-wide.
pub(super) fn plot_series_rank(
    items: &[StackItem<'_>],
    style: &MarkStyle,
) -> Option<HashMap<Option<String>, usize>> {
    let offset = style.offset.unwrap_or(MarkStackOffset::None);
    let (base_order, _) = effective_stack_order(style.order.as_ref(), offset);
    build_series_rank(items, base_order)
}

/// Compute stacked `(from, to, outermost)` spans for every row in `items`,
/// matching Observable Plot's `order`, `reverse`, and `offset` rules.
///
/// When `held_rank` is `Some`, uses that precomputed plot-wide series ranking
/// (set before a faceted plot splits its batch into per-panel slices) while
/// keeping stack baselines and `center`/`wiggle` offsets scoped to each panel.
pub(super) fn compute_stacks(
    num_rows: usize,
    items: Vec<StackItem<'_>>,
    order: Option<&StackOrder>,
    reverse: bool,
    offset: MarkStackOffset,
    held_rank: Option<&HashMap<Option<String>, usize>>,
) -> Vec<Option<StackSpan>> {
    let mut out = vec![None; num_rows];
    if items.is_empty() {
        return out;
    }

    let (base_order, order_descending) = effective_stack_order(order, offset);
    let effective_reverse = reverse ^ order_descending;

    // Compute whole-plot series ranking (`sum`, `appearance`, `inside-out`,
    // default first-appearance) once across all finite items unless the caller
    // already held the full-batch ranking before splitting into facet panels.
    let finite_items: Vec<StackItem<'_>> = items
        .into_iter()
        .filter(|item| item.value.is_finite())
        .collect();
    let owned_rank;
    let series_rank: Option<&HashMap<Option<String>, usize>> = if let Some(held) = held_rank {
        Some(held)
    } else {
        owned_rank = build_series_rank(&finite_items, base_order);
        owned_rank.as_ref()
    };

    // Group items by panel so baseline offsets (`center`, `wiggle`) stay scoped
    // to each small-multiple panel.
    let mut by_panel: HashMap<usize, Vec<StackItem<'_>>> = HashMap::new();
    for item in finite_items {
        by_panel.entry(item.panel).or_default().push(item);
    }

    for panel_items in by_panel.into_values() {
        // Group by exact bucket key and sort buckets by `pos` (needed for wiggle).
        let mut buckets: HashMap<StackBucketKey, (f64, Vec<StackItem<'_>>)> = HashMap::new();
        for item in panel_items {
            let entry = buckets
                .entry(item.bucket)
                .or_insert_with(|| (item.pos, Vec::new()));
            entry.1.push(item);
        }
        let mut sorted_buckets: Vec<(StackBucketKey, f64, Vec<StackItem<'_>>)> = buckets
            .into_iter()
            .map(|(id, (pos, rows))| (id, pos, rows))
            .collect();
        sorted_buckets.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

        // Order each bucket's items and compute base signed stacks.
        let mut stacked_buckets: Vec<Vec<PlacedSegment<'_>>> =
            Vec::with_capacity(sorted_buckets.len());

        for (_, _, mut bucket) in sorted_buckets {
            sort_bucket(&mut bucket, base_order, series_rank);
            if effective_reverse {
                bucket.reverse();
            }

            let mut pos_acc = 0.0;
            let mut neg_acc = 0.0;
            let mut last_pos: Option<usize> = None;
            let mut last_neg: Option<usize> = None;
            let mut placed: Vec<PlacedSegment<'_>> = Vec::with_capacity(bucket.len());

            for item in &bucket {
                let (from, to) = if item.value < 0.0 {
                    let from = neg_acc;
                    neg_acc += item.value;
                    if let Some(prev) = last_neg {
                        placed[prev].outermost = false;
                    }
                    last_neg = Some(placed.len());
                    (from, neg_acc)
                } else {
                    let from = pos_acc;
                    pos_acc += item.value;
                    if let Some(prev) = last_pos {
                        placed[prev].outermost = false;
                    }
                    last_pos = Some(placed.len());
                    (from, pos_acc)
                };
                placed.push(PlacedSegment {
                    row: item.row,
                    series: item.series,
                    value: item.value,
                    from,
                    to,
                    outermost: true,
                });
            }

            match offset {
                MarkStackOffset::None => {}
                MarkStackOffset::Normalize => {
                    let abs_total: f64 = bucket.iter().map(|it| it.value.abs()).sum();
                    if abs_total > 0.0 {
                        let neg_sum = neg_acc;
                        for entry in &mut placed {
                            entry.from = (entry.from - neg_sum) / abs_total;
                            entry.to = (entry.to - neg_sum) / abs_total;
                        }
                    }
                }
                MarkStackOffset::Center => {
                    let mid = (neg_acc + pos_acc) * 0.5;
                    for entry in &mut placed {
                        entry.from -= mid;
                        entry.to -= mid;
                    }
                }
                MarkStackOffset::Wiggle => {}
            }

            stacked_buckets.push(placed);
        }

        if offset == MarkStackOffset::Wiggle {
            apply_wiggle_offset(&mut stacked_buckets);
        }

        if matches!(offset, MarkStackOffset::Center | MarkStackOffset::Wiggle) {
            let mut global_min = f64::INFINITY;
            for bucket in &stacked_buckets {
                for entry in bucket {
                    global_min = global_min.min(entry.from.min(entry.to));
                }
            }
            if global_min.is_finite() {
                for bucket in &mut stacked_buckets {
                    for entry in bucket {
                        entry.from -= global_min;
                        entry.to -= global_min;
                    }
                }
            }
        }

        for bucket in stacked_buckets {
            for entry in bucket {
                out[entry.row] = Some(StackSpan {
                    from: entry.from,
                    to: entry.to,
                    outermost: entry.outermost,
                });
            }
        }
    }

    out
}

/// Build a series-key rank map for whole-plot orders (`sum`, `appearance`,
/// `inside-out`, and default first-appearance). Returns `None` for per-stack
/// or explicit-none orders.
fn build_series_rank(
    items: &[StackItem<'_>],
    order: Option<&StackOrder>,
) -> Option<HashMap<Option<String>, usize>> {
    match order {
        None if items.iter().any(|item| item.series.is_some()) => {
            let mut rank: HashMap<Option<String>, usize> = HashMap::new();
            for item in items {
                let next = rank.len();
                rank.entry(item.series.map(str::to_owned)).or_insert(next);
            }
            Some(rank)
        }
        Some(StackOrder::Sum) => {
            let mut totals: HashMap<Option<&str>, f64> = HashMap::new();
            for item in items {
                *totals.entry(item.series).or_insert(0.0) += item.value;
            }
            let mut ranked: Vec<(Option<&str>, f64)> = totals.into_iter().collect();
            ranked.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            Some(
                ranked
                    .into_iter()
                    .enumerate()
                    .map(|(i, (s, _))| (s.map(str::to_owned), i))
                    .collect(),
            )
        }
        Some(StackOrder::Appearance | StackOrder::InsideOut) => {
            let mut peaks: HashMap<Option<&str>, (f64, f64, f64)> = HashMap::new();
            for item in items {
                let entry = peaks
                    .entry(item.series)
                    .or_insert((item.pos, f64::NEG_INFINITY, 0.0));
                if item.value > entry.1 {
                    entry.0 = item.pos;
                    entry.1 = item.value;
                }
                entry.2 += item.value.abs();
            }
            let mut ordered: Vec<(Option<&str>, f64, f64)> = peaks
                .into_iter()
                .map(|(s, (pos, _, sum))| (s, pos, sum))
                .collect();
            ordered.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            if matches!(order, Some(StackOrder::InsideOut)) {
                let (mut top_sum, mut bot_sum) = (0.0, 0.0);
                let mut tops = Vec::new();
                let mut bots = Vec::new();
                for (s, _, sum) in ordered {
                    if top_sum < bot_sum {
                        top_sum += sum;
                        tops.push(s);
                    } else {
                        bot_sum += sum;
                        bots.push(s);
                    }
                }
                bots.reverse();
                bots.extend(tops);
                Some(
                    bots.into_iter()
                        .enumerate()
                        .map(|(i, s)| (s.map(str::to_owned), i))
                        .collect(),
                )
            } else {
                Some(
                    ordered
                        .into_iter()
                        .enumerate()
                        .map(|(i, (s, _, _))| (s.map(str::to_owned), i))
                        .collect(),
                )
            }
        }
        _ => None,
    }
}

fn sort_bucket<'a>(
    bucket: &mut [StackItem<'a>],
    order: Option<&StackOrder>,
    series_rank: Option<&HashMap<Option<String>, usize>>,
) {
    match order {
        Some(StackOrder::None) => {}
        None | Some(StackOrder::Sum | StackOrder::Appearance | StackOrder::InsideOut) => {
            if let Some(rank) = series_rank {
                bucket.sort_by_key(|item| {
                    let key = item.series.map(str::to_owned);
                    rank.get(&key).copied().unwrap_or(usize::MAX)
                });
            }
        }
        Some(StackOrder::Z) => {
            bucket.sort_by(|a, b| match (&a.order_key, &b.order_key) {
                (Some(ka), Some(kb)) => ka.cmp(kb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => match (a.series, b.series) {
                    (Some(sa), Some(sb)) => sa.cmp(sb),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                },
            });
        }
        Some(StackOrder::Value) => {
            bucket.sort_by(|a, b| a.value.total_cmp(&b.value));
        }
        Some(StackOrder::Column(_)) => {
            bucket.sort_by(|a, b| match (&a.order_key, &b.order_key) {
                (Some(ka), Some(kb)) => ka.cmp(kb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            });
        }
        Some(StackOrder::Descending(_)) => {
            unreachable!("compute_stacks unwraps StackOrder::Descending before sorting")
        }
    }
}

/// Apply the Byron & Wattenberg `wiggle` baseline offset across ordered stacks.
fn apply_wiggle_offset(buckets: &mut [Vec<PlacedSegment<'_>>]) {
    if buckets.len() < 2 {
        return;
    }
    let mut y0 = 0.0;
    let mut prev_vals: HashMap<Option<&str>, f64> = buckets[0]
        .iter()
        .map(|entry| (entry.series, entry.value.abs()))
        .collect();

    for bucket in buckets.iter_mut().skip(1) {
        let s1: f64 = bucket.iter().map(|entry| entry.value.abs()).sum();
        if s1 > 0.0 {
            let mut cum_diff = 0.0;
            let mut s4 = 0.0;
            for entry in bucket.iter() {
                let curr = entry.value.abs();
                let prev = prev_vals.get(&entry.series).copied().unwrap_or(0.0);
                let diff = curr - prev;
                s4 += (cum_diff + 0.5 * diff) * curr;
                cum_diff += diff;
            }
            y0 -= s4 / s1;
        }
        for entry in bucket.iter_mut() {
            entry.from += y0;
            entry.to += y0;
        }
        prev_vals = bucket
            .iter()
            .map(|entry| (entry.series, entry.value.abs()))
            .collect();
    }
}

/// Recompute stacked edges for a binned `rectX`/`rectY` batch when the mark
/// requests a stack mode (`center`, `wiggle`, `sum`, `appearance`, `inside-out`)
/// that SQL leaves unshifted.
pub(super) fn recompute_binned_stack(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    bin_channel: Channel,
    group_col: &str,
    measure_col: &str,
) -> Option<EdgeColumns> {
    let style = channel_map.style();
    let bins = column_as_f64(batch, channel_map.get(bin_channel)?)?;
    let groups = column_as_labels(batch, group_col)?;
    let measures = column_as_f64(batch, measure_col)?;
    let order_keys = OrderKeys::of(batch, style, Some(group_col));
    let panels = (!channel_map.facets().is_empty())
        .then(|| crate::facet::row_panels(batch, channel_map.facets()));

    let items: Vec<StackItem<'_>> = (0..batch.num_rows())
        .filter_map(|row| {
            let pos = bins[row].filter(|v| v.is_finite())?;
            let value = measures[row].filter(|v| v.is_finite())?;
            let panel = panels.as_ref().map_or(0, |p| p[row]);
            Some(StackItem {
                row,
                panel,
                bucket: StackBucketKey::Pos(value_key(pos)),
                pos,
                series: groups[row].as_deref(),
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
    Some((lo, hi))
}

/// Compute the plot-wide series rank for a render-recomputed binned stack.
pub(super) fn binned_stack_series_rank(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    bin_channel: Channel,
    group_col: &str,
    measure_col: &str,
) -> Option<HashMap<Option<String>, usize>> {
    let style = channel_map.style();
    let bins = column_as_f64(batch, channel_map.get(bin_channel)?)?;
    let groups = column_as_labels(batch, group_col)?;
    let measures = column_as_f64(batch, measure_col)?;
    let items: Vec<StackItem<'_>> = (0..batch.num_rows())
        .filter_map(|row| {
            let pos = bins[row].filter(|v| v.is_finite())?;
            let value = measures[row].filter(|v| v.is_finite())?;
            Some(StackItem {
                row,
                panel: 0,
                bucket: StackBucketKey::Pos(value_key(pos)),
                pos,
                series: groups[row].as_deref(),
                order_key: None,
                value,
            })
        })
        .collect();
    plot_series_rank(&items, style)
}

/// Resolve a `SortSpec`'s per-row sort keys for `area*` and `line*` marks.
pub(super) struct RowSortKeys {
    numbers: Option<Vec<Option<f64>>>,
    labels: Option<Vec<Option<String>>>,
    pub(super) descending: bool,
}

impl RowSortKeys {
    pub(super) fn of(batch: &RecordBatch, channel_map: &ChannelMap) -> Option<Self> {
        let (col, descending) = match channel_map.style().sort.as_ref()? {
            SortSpec::None => return None,
            SortSpec::Column { name, descending } => (name.as_str(), *descending),
            SortSpec::Channel {
                channel,
                descending,
            } => {
                let ch = Channel::from_wire(channel)?;
                (channel_map.get(ch)?, *descending)
            }
        };
        let numbers = column_as_f64(batch, col);
        let labels = if numbers.is_none() {
            column_as_labels(batch, col)
        } else {
            None
        };
        if numbers.is_none() && labels.is_none() {
            return None;
        }
        Some(Self {
            numbers,
            labels,
            descending,
        })
    }

    /// The order of rows `a` and `b`. One with no value comes last whichever way
    /// the rest run.
    pub(super) fn cmp_rows(&self, a: usize, b: usize) -> std::cmp::Ordering {
        fn compare<T>(
            a: Option<T>,
            b: Option<T>,
            descending: bool,
            by: impl Fn(&T, &T) -> std::cmp::Ordering,
        ) -> std::cmp::Ordering {
            match (a, b) {
                (Some(x), Some(y)) if descending => by(&y, &x),
                (Some(x), Some(y)) => by(&x, &y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
        }
        if let Some(nums) = &self.numbers {
            let at = |row: usize| nums.get(row).copied().flatten();
            compare(at(a), at(b), self.descending, f64::total_cmp)
        } else if let Some(labels) = &self.labels {
            let at = |row: usize| labels.get(row).and_then(|v| v.as_deref());
            compare(at(a), at(b), self.descending, |x, y| x.cmp(y))
        } else {
            std::cmp::Ordering::Equal
        }
    }
}

/// Whether `col` in `batch` holds a date or timestamp (scaled as microseconds).
pub(super) fn column_is_temporal(batch: &RecordBatch, col: &str) -> bool {
    batch
        .schema()
        .field_with_name(col)
        .is_ok_and(|f| matches!(f.data_type(), DataType::Date32 | DataType::Timestamp(_, _)))
}

/// Snap a finite numeric or microsecond-temporal value to its interval bounds
/// `(lo, hi)`.
pub(super) fn snap_interval(value: f64, is_time: bool, interval: &Interval) -> Option<(f64, f64)> {
    if !value.is_finite() {
        return None;
    }
    match interval {
        Interval::Number(step) => {
            if !step.is_finite() || *step <= 0.0 {
                return None;
            }
            let lo = (value / step).floor() * step;
            Some((lo, lo + step))
        }
        Interval::Time { unit, count } => {
            if !is_time || *count == 0 {
                return None;
            }
            snap_time_us(value.floor() as i64, *unit, *count).map(|(lo, hi)| (lo as f64, hi as f64))
        }
    }
}

const US_PER_SEC: i64 = 1_000_000;
const US_PER_DAY: i64 = 86_400 * US_PER_SEC;

/// Floor a UTC microsecond timestamp to its calendar interval `(lo, hi)`.
fn snap_time_us(us: i64, unit: TimeIntervalUnit, count: u32) -> Option<(i64, i64)> {
    let c = i64::from(count);
    match unit {
        TimeIntervalUnit::Second => {
            let step = c.checked_mul(US_PER_SEC)?;
            let lo = us.div_euclid(step) * step;
            Some((lo, lo.checked_add(step)?))
        }
        TimeIntervalUnit::Minute => {
            let step = c.checked_mul(60 * US_PER_SEC)?;
            let lo = us.div_euclid(step) * step;
            Some((lo, lo.checked_add(step)?))
        }
        TimeIntervalUnit::Hour => {
            let step = c.checked_mul(3600 * US_PER_SEC)?;
            let lo = us.div_euclid(step) * step;
            Some((lo, lo.checked_add(step)?))
        }
        TimeIntervalUnit::Day => {
            let days = us.div_euclid(US_PER_DAY);
            let lo_days = days.div_euclid(c) * c;
            Some((
                lo_days.checked_mul(US_PER_DAY)?,
                lo_days.checked_add(c)?.checked_mul(US_PER_DAY)?,
            ))
        }
        TimeIntervalUnit::Week => {
            // 1970-01-01 was Thursday (offset 4 from Sunday).
            let days = us.div_euclid(US_PER_DAY);
            let span = c.checked_mul(7)?;
            let lo_days = (days + 4).div_euclid(span) * span - 4;
            Some((
                lo_days.checked_mul(US_PER_DAY)?,
                lo_days.checked_add(span)?.checked_mul(US_PER_DAY)?,
            ))
        }
        TimeIntervalUnit::Month | TimeIntervalUnit::Quarter => {
            let span_months = if unit == TimeIntervalUnit::Quarter {
                c.checked_mul(3)?
            } else {
                c
            };
            let days = us.div_euclid(US_PER_DAY);
            let (year, month, _) = civil_from_days(days);
            let total_months = year * 12 + i64::from(month - 1);
            let lo_total = total_months.div_euclid(span_months) * span_months;
            let hi_total = lo_total.checked_add(span_months)?;
            let lo_days = days_from_civil(
                lo_total.div_euclid(12),
                (lo_total.rem_euclid(12) + 1) as u32,
                1,
            );
            let hi_days = days_from_civil(
                hi_total.div_euclid(12),
                (hi_total.rem_euclid(12) + 1) as u32,
                1,
            );
            Some((
                lo_days.checked_mul(US_PER_DAY)?,
                hi_days.checked_mul(US_PER_DAY)?,
            ))
        }
        TimeIntervalUnit::Year => {
            let days = us.div_euclid(US_PER_DAY);
            let (year, _, _) = civil_from_days(days);
            let lo_year = year.div_euclid(c) * c;
            let hi_year = lo_year.checked_add(c)?;
            let lo_days = days_from_civil(lo_year, 1, 1);
            let hi_days = days_from_civil(hi_year, 1, 1);
            Some((
                lo_days.checked_mul(US_PER_DAY)?,
                hi_days.checked_mul(US_PER_DAY)?,
            ))
        }
    }
}

/// Widen `ch`'s scale to cover the `[lo, hi]` interval buckets produced by
/// `interval:` on an oriented mark (`dotX`/`dotY`, `textX`/`textY`).
pub(super) fn widen_interval_axis(
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    ch: Channel,
    range: (f64, f64),
) {
    if scales.axis_navigated(ch) {
        return;
    }
    let Some(iv) = channel_map.style().interval.as_ref() else {
        return;
    };
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    if let Some(col) = channel_map.get(ch) {
        let is_time = column_is_temporal(batch, col);
        if let Some(vals) = column_as_f64(batch, col) {
            for v in vals.into_iter().flatten() {
                if let Some((lo, hi)) = snap_interval(v, is_time, iv) {
                    min = min.min(lo);
                    max = max.max(hi);
                }
            }
        }
    } else if let Some(lit) = channel_map.literal(ch) {
        if let Some((lo, hi)) = snap_interval(lit, false, iv) {
            min = min.min(lo);
            max = max.max(hi);
        }
    }
    if min.is_finite() && max.is_finite() {
        merge_cell_extent(scales, ch, min, max, range);
    }
}

/// Convert Unix epoch days to `(year, month 1..=12, day 1..=31)` in proleptic Gregorian calendar.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

/// Convert `(year, month 1..=12, day 1..=31)` to Unix epoch days.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from(m) + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Float64Array};
    use arrow::record_batch::RecordBatch;
    use brightfield_spec::layout::{Interval, MarkStackOffset, MarkStyle};

    use super::{compute_stacks, widen_interval_axis, StackBucketKey, StackItem};
    use crate::channel::{Channel, ChannelMap};
    use crate::scale::{Scale, ScaleSet};

    #[test]
    fn widen_interval_axis_preserves_navigated_axis_domain() {
        let batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(Float64Array::from(vec![1.5, 9.5])) as ArrayRef,
            ),
            (
                "y",
                Arc::new(Float64Array::from(vec![1.5, 9.5])) as ArrayRef,
            ),
        ])
        .expect("batch");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());
        cm.set_style(MarkStyle {
            interval: Some(Interval::Number(5.0)),
            ..MarkStyle::default()
        });
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 2.0,
                domain_max: 8.0,
                range_start: 0.0,
                range_end: 200.0,
                tuning: Default::default(),
            },
        );
        scales.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 2.0,
                domain_max: 8.0,
                range_start: 200.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        scales.set_navigated_axes(true, true);
        widen_interval_axis(&mut scales, &batch, &cm, Channel::X, (0.0, 200.0));
        assert_eq!(scales.get(Channel::X).unwrap().domain_min(), Some(2.0));
        assert_eq!(scales.get(Channel::X).unwrap().domain_max(), Some(8.0));

        use crate::mark::{DotAxis, DotRenderer, MarkRenderer};
        let dot_x = DotRenderer {
            axis: DotAxis::X,
            ..DotRenderer::default()
        };
        dot_x.augment_scales(&mut scales, &batch, &cm, (0.0, 200.0), (200.0, 0.0));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_min(), Some(2.0));
        assert_eq!(scales.get(Channel::Y).unwrap().domain_max(), Some(8.0));

        let mut unnavigated = ScaleSet::new();
        unnavigated.insert(
            Channel::Y,
            Scale::Linear {
                domain_min: 2.0,
                domain_max: 8.0,
                range_start: 200.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        widen_interval_axis(&mut unnavigated, &batch, &cm, Channel::Y, (200.0, 0.0));
        assert_eq!(unnavigated.get(Channel::Y).unwrap().domain_min(), Some(0.0));
        assert_eq!(
            unnavigated.get(Channel::Y).unwrap().domain_max(),
            Some(10.0)
        );
    }

    #[test]
    fn exact_bucket_keys_do_not_collide_under_xor_rotate_collision() {
        // Construct two distinct (lo, hi) bit patterns whose `lo ^ hi.rotate_left(17)`
        // are equal: `(0, 0)` and `(1 << 17, 1)`.
        let lo1 = f64::from_bits(0);
        let hi1 = f64::from_bits(0);
        let lo2 = f64::from_bits(1_u64 << 17);
        let hi2 = f64::from_bits(1);
        assert_eq!(
            lo1.to_bits() ^ hi1.to_bits().rotate_left(17),
            lo2.to_bits() ^ hi2.to_bits().rotate_left(17)
        );
        let items = vec![
            StackItem {
                row: 0,
                panel: 0,
                bucket: StackBucketKey::Span(lo1.to_bits(), hi1.to_bits()),
                pos: lo1,
                series: Some("a"),
                order_key: None,
                value: 3.0,
            },
            StackItem {
                row: 1,
                panel: 0,
                bucket: StackBucketKey::Span(lo2.to_bits(), hi2.to_bits()),
                pos: lo2,
                series: Some("b"),
                order_key: None,
                value: 5.0,
            },
        ];
        let spans = compute_stacks(2, items, None, false, MarkStackOffset::None, None);
        assert_eq!(spans[0].map(|s| (s.from, s.to)), Some((0.0, 3.0)));
        assert_eq!(spans[1].map(|s| (s.from, s.to)), Some((0.0, 5.0)));
    }

    #[test]
    fn descending_stack_orders_reverse_ascending_stacks_and_combine_with_reverse() {
        use super::{OrderKey, StackOrder};
        let make_items = || {
            vec![
                StackItem {
                    row: 0,
                    panel: 0,
                    bucket: StackBucketKey::Band(0),
                    pos: 0.0,
                    series: Some("a"),
                    order_key: Some(OrderKey::Number(1.0)),
                    value: 2.0,
                },
                StackItem {
                    row: 1,
                    panel: 0,
                    bucket: StackBucketKey::Band(0),
                    pos: 0.0,
                    series: Some("b"),
                    order_key: Some(OrderKey::Number(3.0)),
                    value: 10.0,
                },
                StackItem {
                    row: 2,
                    panel: 0,
                    bucket: StackBucketKey::Band(0),
                    pos: 0.0,
                    series: Some("c"),
                    order_key: Some(OrderKey::Number(2.0)),
                    value: 5.0,
                },
            ]
        };

        for (asc_wire, desc_wire) in [
            ("value", "-value"),
            ("sum", "-sum"),
            ("z", "-z"),
            ("weight", "-weight"),
        ] {
            let asc = StackOrder::from_wire(asc_wire).expect("asc parses");
            let desc = StackOrder::from_wire(desc_wire).expect("desc parses");
            let asc_rev = compute_stacks(
                3,
                make_items(),
                Some(&asc),
                true,
                MarkStackOffset::None,
                None,
            );
            let desc_only = compute_stacks(
                3,
                make_items(),
                Some(&desc),
                false,
                MarkStackOffset::None,
                None,
            );
            assert_eq!(
                desc_only, asc_rev,
                "`order: {desc_wire}` must match `order: {asc_wire}, reverse: true`"
            );

            // Combining `-order` with `reverse: true` restores ascending order.
            let asc_only = compute_stacks(
                3,
                make_items(),
                Some(&asc),
                false,
                MarkStackOffset::None,
                None,
            );
            let desc_rev = compute_stacks(
                3,
                make_items(),
                Some(&desc),
                true,
                MarkStackOffset::None,
                None,
            );
            assert_eq!(
                desc_rev, asc_only,
                "`order: {desc_wire}, reverse: true` must match `order: {asc_wire}`"
            );
        }
    }

    #[test]
    fn wiggle_defaults_to_inside_out_order_unless_explicitly_overridden() {
        use super::StackOrder;
        // Three series peaking at different positions so `inside-out` places
        // them differently from input order (`s1`, `s2`, `s3`).
        let make_items = || {
            let data: &[(u64, &str, f64)] = &[
                (0, "late", 1.0),
                (0, "early", 9.0),
                (0, "mid", 2.0),
                (1, "late", 2.0),
                (1, "early", 3.0),
                (1, "mid", 8.0),
                (2, "late", 10.0),
                (2, "early", 1.0),
                (2, "mid", 2.0),
            ];
            data.iter()
                .enumerate()
                .map(|(row, &(x, s, v))| StackItem {
                    row,
                    panel: 0,
                    bucket: StackBucketKey::Band(x),
                    pos: x as f64,
                    series: Some(s),
                    order_key: None,
                    value: v,
                })
                .collect()
        };

        let default_wiggle =
            compute_stacks(9, make_items(), None, false, MarkStackOffset::Wiggle, None);
        let explicit_inside_out = compute_stacks(
            9,
            make_items(),
            Some(&StackOrder::InsideOut),
            false,
            MarkStackOffset::Wiggle,
            None,
        );
        let explicit_none = compute_stacks(
            9,
            make_items(),
            Some(&StackOrder::None),
            false,
            MarkStackOffset::Wiggle,
            None,
        );
        assert_eq!(
            default_wiggle, explicit_inside_out,
            "`offset: wiggle` with no order must match `order: inside-out`"
        );
        assert_ne!(
            default_wiggle, explicit_none,
            "explicit `order: none` must keep input order rather than inside-out"
        );
    }

    #[test]
    fn order_z_sorts_numeric_series_numerically_and_order_sum_is_shared_across_panels() {
        use super::{OrderKeys, StackOrder};
        use arrow::array::{Float64Array, Int64Array};
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;

        // 1. Numeric `z` column (`month = [10, 2, 1]`): `order: z` stacks 1, 2, 10
        //    (not lexicographical 1, 10, 2), and `order: -z` stacks 10, 2, 1.
        let schema = Arc::new(Schema::new(vec![
            Field::new("month", DataType::Int64, false),
            Field::new("val", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int64Array::from(vec![10, 2, 1])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .expect("batch");
        let style_z = MarkStyle {
            order: Some(StackOrder::Z),
            ..MarkStyle::default()
        };
        let keys = OrderKeys::of(&batch, &style_z, Some("month")).expect("numeric z order keys");
        let make_z_items = || {
            let labels = ["10", "2", "1"];
            let vals = [10.0, 20.0, 30.0];
            (0..3)
                .map(|row| StackItem {
                    row,
                    panel: 0,
                    bucket: StackBucketKey::Band(0),
                    pos: 0.0,
                    series: Some(labels[row]),
                    order_key: keys.get(row),
                    value: vals[row],
                })
                .collect()
        };
        let asc = compute_stacks(
            3,
            make_z_items(),
            Some(&StackOrder::Z),
            false,
            MarkStackOffset::None,
            None,
        );
        // Order: row 2 (month 1, val 30) -> [0, 30], row 1 (month 2, val 20) -> [30, 50], row 0 (month 10, val 10) -> [50, 60].
        assert_eq!(asc[2].map(|s| (s.from, s.to)), Some((0.0, 30.0)));
        assert_eq!(asc[1].map(|s| (s.from, s.to)), Some((30.0, 50.0)));
        assert_eq!(asc[0].map(|s| (s.from, s.to)), Some((50.0, 60.0)));

        let desc_z = StackOrder::from_wire("-z").expect("-z");
        let desc = compute_stacks(
            3,
            make_z_items(),
            Some(&desc_z),
            false,
            MarkStackOffset::None,
            None,
        );
        assert_eq!(desc[0].map(|s| (s.from, s.to)), Some((0.0, 10.0)));
        assert_eq!(desc[1].map(|s| (s.from, s.to)), Some((10.0, 30.0)));
        assert_eq!(desc[2].map(|s| (s.from, s.to)), Some((30.0, 60.0)));

        // 2. Across two faceted panels, `order: sum` ranks by plot-wide series total:
        //    series A has total 10 + 1 = 11, series B has total 2 + 5 = 7, so B sits
        //    below A in BOTH panels (even panel 1 where B=5 > A=1).
        let facet_items = vec![
            StackItem {
                row: 0,
                panel: 0,
                bucket: StackBucketKey::Band(0),
                pos: 0.0,
                series: Some("A"),
                order_key: None,
                value: 10.0,
            },
            StackItem {
                row: 1,
                panel: 0,
                bucket: StackBucketKey::Band(0),
                pos: 0.0,
                series: Some("B"),
                order_key: None,
                value: 2.0,
            },
            StackItem {
                row: 2,
                panel: 1,
                bucket: StackBucketKey::Band(0),
                pos: 0.0,
                series: Some("A"),
                order_key: None,
                value: 1.0,
            },
            StackItem {
                row: 3,
                panel: 1,
                bucket: StackBucketKey::Band(0),
                pos: 0.0,
                series: Some("B"),
                order_key: None,
                value: 5.0,
            },
        ];
        let sums = compute_stacks(
            4,
            facet_items,
            Some(&StackOrder::Sum),
            false,
            MarkStackOffset::None,
            None,
        );
        // Panel 0: B [0, 2], then A [2, 12].
        assert_eq!(sums[1].map(|s| (s.from, s.to)), Some((0.0, 2.0)));
        assert_eq!(sums[0].map(|s| (s.from, s.to)), Some((2.0, 12.0)));
        // Panel 1: B [0, 5], then A [5, 6] (same plot-wide order as panel 0).
        assert_eq!(sums[3].map(|s| (s.from, s.to)), Some((0.0, 5.0)));
        assert_eq!(sums[2].map(|s| (s.from, s.to)), Some((5.0, 6.0)));
    }

    #[test]
    fn faceted_draw_plot_shares_plot_wide_series_order_and_matches_wiggle_domain() {
        use crate::facet::{FacetGrid, FacetValues, MeasuredFacets};
        use crate::ink::ChartInk;
        use crate::layout::ChartLayout;
        use crate::mark::bar::bar_spans_for_mark;
        use crate::mark::{default_renderers, find_renderer};
        use crate::scale::{ColourOverride, PinnedDomains};
        use crate::scene::{draw_plot, ChartData, PlotOptions, UnsampledDomains};
        use crate::title::ResolvedTitles;
        use arrow::array::{Float64Array, StringArray};
        use arrow::datatypes::{DataType, Field, Schema};
        use brightfield_spec::ast::Component;
        use brightfield_spec::layout::{AxesSettings, AxisEnds, AxisReverse};
        use brightfield_spec::parse::{parse_spec, Format};
        use brightfield_spec::vocab::MarkKind;
        use brightfield_sql::collect_marks;
        use std::sync::Arc;

        let parse_cm = |yaml: &str| {
            let parsed = parse_spec(yaml, Format::Yaml).expect("spec parses").spec;
            let plot = match &parsed.root {
                Some(Component::Plot(p)) => Some(p),
                _ => None,
            };
            let mark = collect_marks(&parsed)[0];
            ChannelMap::from_mark_in_spec(mark, plot, &parsed.params)
        };

        // 1. Split `barY` with `order: sum`: panel R1 has A=10, B=2; panel R2
        //    has A=1, B=5. Plot-wide totals are A=11 > B=7, so BOTH panels must
        //    stack B below A when `FacetGrid::split` slices per panel.
        let bar_schema = Arc::new(Schema::new(vec![
            Field::new("cat", DataType::Utf8, false),
            Field::new("region", DataType::Utf8, false),
            Field::new("series", DataType::Utf8, false),
            Field::new("val", DataType::Float64, false),
        ]));
        let bar_batch = RecordBatch::try_new(
            bar_schema,
            vec![
                Arc::new(StringArray::from(vec!["K", "K", "K", "K"])),
                Arc::new(StringArray::from(vec!["R1", "R1", "R2", "R2"])),
                Arc::new(StringArray::from(vec!["A", "B", "A", "B"])),
                Arc::new(Float64Array::from(vec![10.0, 2.0, 1.0, 5.0])),
            ],
        )
        .expect("bar_batch");
        let bar_cm = parse_cm(
            "plot:\n  - { mark: barY, data: { from: t }, x: cat, y: val, fill: series, fx: region, order: sum }\n",
        );

        // The renderers a chart is drawn with, and not the bare ones inside them.
        let registry = default_renderers();
        let bar_renderer = find_renderer(&registry, MarkKind::BarY).expect("a bar");
        let rank = bar_renderer
            .plot_stack_series_rank(&bar_batch, &bar_cm)
            .expect("plot-wide rank for order: sum");
        let mut held_cm = bar_cm.clone();
        held_cm.set_stack_series_rank(rank);

        let layout = ChartLayout::new(640.0, 320.0);
        let values = FacetValues::of([(&bar_batch, bar_cm.facets())], &MeasuredFacets::default())
            .expect("faceted");
        let grid = FacetGrid::new(values, layout);
        let panels = grid.split(&bar_batch, bar_cm.facets());
        assert_eq!(panels.len(), 2);
        // Panel R2 (index 1): rows are A=1 (idx 0), B=5 (idx 1).
        // With plot-wide ranking (B=7 < A=11), B must sit at [0, 5] and A at [5, 6].
        let r2 = &panels[1].batch;
        let r2_bands = crate::mark::column_as_labels(r2, "cat").expect("cat");
        let r2_vals = crate::mark::column_as_f64(r2, "val").expect("val");
        let r2_spans = bar_spans_for_mark(r2, &held_cm, &r2_bands, &r2_vals, true);
        assert_eq!(r2_spans[1].map(|s| (s.from, s.to)), Some((0.0, 5.0)));
        assert_eq!(r2_spans[0].map(|s| (s.from, s.to)), Some((5.0, 6.0)));

        // Also draw through `draw_plot` with `order: sum` vs explicit `order: z`
        // and verify `draw_plot` succeeds without blank panels.
        let panel_layout = grid.panel_layout(0, 0);
        let entry = ChartData {
            batch: &bar_batch,
            channel_map: &bar_cm,
            renderer: bar_renderer,
            layout: panel_layout,
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let opts = PlotOptions {
            draw_inline_legend: false,
            titles: &ResolvedTitles::default(),
            domains: &UnsampledDomains::default(),
            pins: &PinnedDomains::default(),
            axes: &AxesSettings::default(),
            clip: None,
            axis_ends: AxisEnds::default(),
            axis_reverse: AxisReverse::default(),
            colour_override: &ColourOverride::default(),
            colour_reverse: false,
            ink: ChartInk::LIGHT,
            strip_chrome: false,
            facets: Some(&grid),
        };
        let drawn = draw_plot(&[&entry], &opts);
        assert!(drawn.blank.is_empty());

        // 2. Faceted `areaY` with `offset: wiggle` over three series whose peak
        //    positions differ across two panels: scale inference and per-panel
        //    drawing must use the same plot-wide series order so drawn y-spans
        //    stay strictly inside the inferred y domain.
        let area_schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
            Field::new("s", DataType::Utf8, false),
            Field::new("panel", DataType::Utf8, false),
        ]));
        let area_batch = RecordBatch::try_new(
            area_schema,
            vec![
                Arc::new(Float64Array::from(vec![
                    0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0,
                    2.0, 2.0,
                ])),
                Arc::new(Float64Array::from(vec![
                    20.0, 1.0, 1.0, 2.0, 15.0, 2.0, 1.0, 2.0, 18.0, 1.0, 2.0, 12.0, 10.0, 1.0, 1.0,
                    2.0, 14.0, 1.0,
                ])),
                Arc::new(StringArray::from(vec![
                    "A", "B", "C", "A", "B", "C", "A", "B", "C", "A", "B", "C", "A", "B", "C", "A",
                    "B", "C",
                ])),
                Arc::new(StringArray::from(vec![
                    "P1", "P1", "P1", "P1", "P1", "P1", "P1", "P1", "P1", "P2", "P2", "P2", "P2",
                    "P2", "P2", "P2", "P2", "P2",
                ])),
            ],
        )
        .expect("area_batch");
        let area_cm = parse_cm(
            "plot:\n  - { mark: areaY, data: { from: t }, x: x, y: y, fill: s, fx: panel, offset: wiggle }\n",
        );
        let area_renderer = find_renderer(&registry, MarkKind::AreaY).expect("an area");
        let area_values = FacetValues::of(
            [(&area_batch, area_cm.facets())],
            &MeasuredFacets::default(),
        )
        .expect("area faceted");
        let area_grid = FacetGrid::new(area_values, layout);
        let area_entry = ChartData {
            batch: &area_batch,
            channel_map: &area_cm,
            renderer: area_renderer,
            layout: area_grid.panel_layout(0, 0),
            view_extent: None,
            highlight: None,
            sample: None,
            beyond_frame: false,
        };
        let area_opts = PlotOptions {
            facets: Some(&area_grid),
            ..opts
        };
        let area_drawn = draw_plot(&[&area_entry], &area_opts);
        assert!(area_drawn.blank.is_empty());
        let y_scale = area_drawn.scales.get(Channel::Y).expect("y scale");
        let (y_min, y_max) = (
            y_scale.domain_min().expect("y min"),
            y_scale.domain_max().expect("y max"),
        );

        // Check every panel's rendered wiggle extent (using the plot-wide rank)
        // stays inside the inferred [y_min, y_max] domain.
        let area_rank = area_renderer
            .plot_stack_series_rank(&area_batch, &area_cm)
            .expect("plot-wide wiggle rank");
        let mut held_area_cm = area_cm.clone();
        held_area_cm.set_stack_series_rank(area_rank);
        for panel in area_grid.split(&area_batch, area_cm.facets()) {
            let (lo, hi) = crate::mark::area::stacked_area_extent(&panel.batch, &held_area_cm)
                .expect("panel wiggle extent");
            assert!(
                lo >= y_min - 1e-9 && hi <= y_max + 1e-9,
                "panel wiggle extent ({lo}, {hi}) must lie within inferred y domain ({y_min}, {y_max})"
            );
        }
    }
}

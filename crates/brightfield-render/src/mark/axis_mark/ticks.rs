//! Which ticks an axis draws and the text of each: the values its settings list
//! or its rows hold, the steps of its interval, or the round values its count,
//! its spacing or its scale gives it.

use std::collections::BTreeSet;

use arrow::record_batch::RecordBatch;
use brightfield_spec::date_format::iso_date_micros;
use brightfield_spec::layout::{
    AxisFormat, AxisSettings, AxisTicks, Interval, TickValue, DEFAULT_TICK_COUNT, MAX_TICK_COUNT,
};

use crate::axis::{compute_ticks_formatted, format_default_time_tick, format_number, Tick};
use crate::channel::{Channel, ChannelMap, RULE_VALUE_COL};
use crate::mark::stack::snap_interval;
use crate::mark::{column_as_f64, column_as_labels};
use crate::scale::Scale;

/// The texts a mark's `text:` gives its ticks in place of their values.
struct TickTexts {
    texts: Vec<Option<String>>,
    /// Whether they are a column's, so that a tick from no row has none.
    of_rows: bool,
}

impl TickTexts {
    fn of(batch: &RecordBatch, channel_map: &ChannelMap) -> Option<Self> {
        if let Some(listed) = channel_map.literal_texts() {
            return Some(Self {
                texts: listed.to_vec(),
                of_rows: false,
            });
        }
        channel_map.get(Channel::Text).map(|column| Self {
            texts: column_as_labels(batch, column).unwrap_or_default(),
            of_rows: true,
        })
    }

    fn at(&self, row: usize) -> String {
        self.texts.get(row).cloned().flatten().unwrap_or_default()
    }

    /// The text of the `at`th tick of a list, which is no row of a column's.
    fn of_a_listed_tick(&self, at: usize) -> String {
        if self.of_rows {
            String::new()
        } else {
            self.at(at)
        }
    }

    /// Give `ticks`, which are of no row, the texts of a list in its order.
    fn in_order(&self, mut ticks: Vec<Tick>) -> Vec<Tick> {
        for (i, tick) in ticks.iter_mut().enumerate() {
            tick.label = self.of_a_listed_tick(i);
        }
        ticks
    }
}

/// `value` with the error of a division taken off where it is a whole number.
fn whole(value: f64) -> f64 {
    if (value - value.round()).abs() < 1e-9 * value.abs().max(1.0) {
        value.round()
    } else {
        value
    }
}

/// Whether the category `name`, a number or a day, is one of `interval`'s steps.
fn is_a_step(name: &str, interval: &Interval) -> bool {
    let (value, is_time) = match interval {
        Interval::Number(_) => (name.parse().ok(), false),
        Interval::Time { .. } => (iso_date_micros(name).map(|us| us as f64), true),
    };
    match (value, interval) {
        (Some(value), Interval::Number(step)) => whole(value / step).fract() == 0.0,
        (Some(value), _) => {
            snap_interval(value, is_time, interval).is_some_and(|(lo, _)| lo == value)
        }
        (None, _) => false,
    }
}

/// A tick at each step of `interval` along `scale`. `None` where the interval is
/// not one of this scale's kind, or has more steps on it than an axis draws.
fn interval_ticks(scale: &Scale, interval: &Interval, axis: &AxisSettings) -> Option<Vec<Tick>> {
    if let Scale::Band { categories, .. } = scale {
        let mut ticks =
            compute_ticks_formatted(scale, DEFAULT_TICK_COUNT, axis.tick_format.as_ref());
        ticks.retain(|tick| {
            categories
                .get(tick.value as usize)
                .is_some_and(|name| is_a_step(name, interval))
        });
        return Some(ticks);
    }
    let (a, b) = (scale.domain_min()?, scale.domain_max()?);
    let (lo, hi) = (a.min(b), a.max(b));
    let is_time = matches!(scale, Scale::Time { .. });
    let (first, second) = snap_interval(lo, is_time, interval)?;
    let steps = (hi - lo) / (second - first);
    if !steps.is_finite() || steps > MAX_TICK_COUNT as f64 {
        return None;
    }
    let mut values = Vec::new();
    match interval {
        Interval::Number(step) => {
            // A step of a tenth is a division by ten, which is exact where a
            // multiplication by a tenth is not.
            let parts = whole(1.0 / step);
            let start = whole(lo / step).ceil();
            for i in 0..=steps as usize + 1 {
                let nth = start + i as f64;
                if nth > whole(hi / step).floor() {
                    break;
                }
                values.push(if *step < 1.0 && parts.fract() == 0.0 {
                    nth / parts
                } else {
                    nth * step
                });
            }
        }
        Interval::Time { .. } => {
            let mut at = if first < lo { second } else { first };
            while at <= hi && values.len() <= MAX_TICK_COUNT {
                values.push(at);
                at = snap_interval(at, is_time, interval)?.1;
            }
        }
    }
    let ticks = values
        .into_iter()
        .filter_map(|value| tick_for_number(scale, value, axis));
    Some(ticks.collect())
}

/// Filter and format facet panel ticks according to `ticks`, `data:`,
/// `interval`, `tickSpacing`, and `tickFormat`, matching the band formatter used
/// by `compute_band_ticks`. `column` is the one a mark reads its names from, and
/// `channel_map` the mark's own; the names a plot draws itself come with neither.
///
/// Each tick's `value` is its place among `raw_names`.
pub(super) fn filter_and_format_facet_ticks(
    raw_names: &[&str],
    positions: &[f64],
    axis_len_px: f64,
    batch: &RecordBatch,
    axis: &AxisSettings,
    channel_map: Option<&ChannelMap>,
    column: Option<&str>,
) -> Vec<Tick> {
    let texts = channel_map.and_then(|cm| TickTexts::of(batch, cm));
    let in_order = |ticks| match &texts {
        Some(texts) => texts.in_order(ticks),
        None => ticks,
    };
    let interval = channel_map.and_then(|cm| cm.style().interval.as_ref());
    let all: Vec<(&str, Tick)> = raw_names
        .iter()
        .zip(positions)
        .enumerate()
        .map(|(i, (&raw, &position))| {
            (
                raw,
                Tick {
                    value: i as f64,
                    label: format_band_tick_label(raw, axis),
                    position,
                },
            )
        })
        .collect();
    let listed = match &axis.ticks {
        Some(AxisTicks::Values(values)) => Some(values.as_slice()),
        _ => None,
    };
    let data_values: Option<Vec<TickValue>> = if listed.is_some() {
        None
    } else {
        batch.column_by_name(RULE_VALUE_COL).and_then(|col| {
            if matches!(
                col.data_type(),
                arrow::datatypes::DataType::Float64 | arrow::datatypes::DataType::Float32
            ) {
                column_as_f64(batch, RULE_VALUE_COL).map(|vals| {
                    vals.into_iter()
                        .flatten()
                        .filter(|v| v.is_finite())
                        .map(TickValue::Number)
                        .collect()
                })
            } else {
                column_as_labels(batch, RULE_VALUE_COL)
                    .map(|vals| vals.into_iter().flatten().map(TickValue::Text).collect())
            }
        })
    };
    let from_rows = listed
        .is_none()
        .then(|| crate::facet::row_names(batch, column?))
        .flatten();
    if let Some(rows) = from_rows {
        return all
            .into_iter()
            .filter_map(|(raw, mut tick)| {
                let row = rows.iter().position(|name| name == raw)?;
                if let Some(texts) = &texts {
                    tick.label = texts.at(row);
                }
                Some(tick)
            })
            .collect();
    }
    if let Some(values) = listed.or(data_values.as_deref()) {
        return all
            .into_iter()
            .filter_map(|(raw, mut tick)| {
                let raw_num = raw.parse::<f64>().ok().filter(|v| v.is_finite());
                let matched = values.iter().position(|wanted| match wanted {
                    TickValue::Text(s) => s == raw || s == &tick.label,
                    TickValue::Number(n) => {
                        raw_num.is_some_and(|v| (v - n).abs() <= f64::EPSILON * n.abs().max(1.0))
                            || n.to_string() == raw
                    }
                })?;
                if let Some(texts) = &texts {
                    tick.label = texts.of_a_listed_tick(matched);
                }
                Some(tick)
            })
            .collect();
    }
    if let Some(interval) = interval.filter(|_| axis.ticks.is_none()) {
        let steps = all.into_iter().filter(|(raw, _)| is_a_step(raw, interval));
        return in_order(steps.map(|(_, tick)| tick).collect());
    }
    let target = axis.tick_target(axis_len_px);
    if target == Some(0) {
        return Vec::new();
    }
    let mut ticks: Vec<Tick> = all.into_iter().map(|(_, tick)| tick).collect();
    if let Some(limit) = target {
        if ticks.len() > limit {
            let step = ticks.len().div_ceil(limit);
            ticks = ticks.into_iter().step_by(step).collect();
        }
    }
    in_order(ticks)
}

fn format_numeric_tick(scale: &Scale, value: f64, axis: &AxisSettings) -> String {
    match &axis.tick_format {
        Some(AxisFormat::Number(fmt)) => fmt.format(value),
        Some(AxisFormat::Date(fmt)) => fmt.format(value as i64),
        None => match scale {
            Scale::Time {
                domain_min_us,
                domain_max_us,
                ..
            } => format_default_time_tick(
                value as i64,
                *domain_min_us,
                *domain_max_us,
                DEFAULT_TICK_COUNT,
            ),
            _ => format_number(value),
        },
    }
}

fn tick_for_number(scale: &Scale, value: f64, axis: &AxisSettings) -> Option<Tick> {
    if !value.is_finite() {
        return None;
    }
    if matches!(scale, Scale::Band { .. }) {
        let cat = value.to_string();
        let position = scale.map_category(&cat)?;
        let label = match &axis.tick_format {
            Some(AxisFormat::Number(fmt)) => fmt.format(value),
            _ => cat,
        };
        return Some(Tick {
            value,
            label,
            position,
        });
    }
    let position = scale.map_f64(value);
    if !position.is_finite() {
        return None;
    }
    let lo = scale.range_start().min(scale.range_end());
    let hi = scale.range_start().max(scale.range_end());
    const RANGE_TOL: f64 = 0.5;
    if position < lo - RANGE_TOL || position > hi + RANGE_TOL {
        return None;
    }
    Some(Tick {
        value,
        label: format_numeric_tick(scale, value, axis),
        position,
    })
}

pub(crate) fn format_band_tick_label(raw: &str, axis: &AxisSettings) -> String {
    match &axis.tick_format {
        Some(AxisFormat::Number(fmt)) => raw
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map_or_else(|| raw.to_string(), |v| fmt.format(v)),
        Some(AxisFormat::Date(fmt)) => {
            iso_date_micros(raw).map_or_else(|| raw.to_string(), |us| fmt.format(us))
        }
        None => raw.to_string(),
    }
}

fn ticks_from_column(
    batch: &RecordBatch,
    column: &str,
    scale: &Scale,
    axis: &AxisSettings,
    texts: Option<&TickTexts>,
) -> Vec<Tick> {
    let text = |row: usize, label: String| texts.map_or(label, |texts| texts.at(row));
    if matches!(scale, Scale::Band { .. }) {
        if let Some(labels) = column_as_labels(batch, column) {
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            let named = labels.into_iter().enumerate();
            for (row, raw) in named.filter_map(|(row, raw)| Some((row, raw?))) {
                if !seen.insert(raw.clone()) {
                    continue;
                }
                if let Some(position) = scale.map_category(&raw) {
                    out.push(Tick {
                        value: out.len() as f64,
                        label: text(row, format_band_tick_label(&raw, axis)),
                        position,
                    });
                    if out.len() >= MAX_TICK_COUNT {
                        break;
                    }
                }
            }
            return out;
        }
    }
    if let Some(vals) = column_as_f64(batch, column) {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        let held = vals.into_iter().enumerate();
        for (row, v) in held.filter_map(|(row, v)| Some((row, v?))) {
            if !v.is_finite() {
                continue;
            }
            let bits = (if v == 0.0 { 0.0 } else { v }).to_bits();
            if !seen.insert(bits) {
                continue;
            }
            if let Some(mut tick) = tick_for_number(scale, v, axis) {
                tick.label = text(row, tick.label);
                out.push(tick);
                if out.len() >= MAX_TICK_COUNT {
                    break;
                }
            }
        }
        return out;
    }
    Vec::new()
}

pub(super) fn resolve_ticks(
    scale: &Scale,
    axis_len_px: f64,
    axis: &AxisSettings,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    pos_channel: Channel,
) -> Vec<Tick> {
    let texts = TickTexts::of(batch, channel_map);
    let in_order = |ticks| match &texts {
        Some(texts) => texts.in_order(ticks),
        None => ticks,
    };
    if let Some(AxisTicks::Values(values)) = &axis.ticks {
        return in_order(ticks_at(scale, values, axis));
    }
    // Inline scalar `data: [10, 50, 90]` explicitly names tick positions.
    let position = channel_map.get(pos_channel);
    if position == Some(RULE_VALUE_COL) {
        return ticks_from_column(batch, RULE_VALUE_COL, scale, axis, texts.as_ref());
    }
    let of_rows = position.is_some_and(|column| batch.column_by_name(column).is_some());
    let interval = channel_map.style().interval.as_ref();
    if let Some(interval) = interval.filter(|_| axis.ticks.is_none() && !of_rows) {
        if let Some(ticks) = interval_ticks(scale, interval, axis) {
            return in_order(ticks);
        }
    }
    if let Some(target) = axis.tick_target(axis_len_px) {
        if target == 0 {
            return Vec::new();
        }
        return in_order(compute_ticks_formatted(
            scale,
            target,
            axis.tick_format.as_ref(),
        ));
    }
    if let Some(col) = position {
        let from_data = ticks_from_column(batch, col, scale, axis, texts.as_ref());
        if !from_data.is_empty() {
            return from_data;
        }
    }
    in_order(compute_ticks_formatted(
        scale,
        DEFAULT_TICK_COUNT,
        axis.tick_format.as_ref(),
    ))
}

/// The ticks of a list of `values`: each one the axis holds, at its place.
pub(crate) fn ticks_at(scale: &Scale, values: &[TickValue], axis: &AxisSettings) -> Vec<Tick> {
    let mut out = Vec::with_capacity(values.len().min(MAX_TICK_COUNT));
    for value in values {
        match value {
            TickValue::Number(v) => {
                if let Some(tick) = tick_for_number(scale, *v, axis) {
                    out.push(tick);
                }
            }
            TickValue::Text(s) => {
                if matches!(scale, Scale::Time { .. }) {
                    if let Some(micros) = iso_date_micros(s).or_else(|| {
                        arrow::compute::kernels::cast_utils::string_to_timestamp_nanos(s)
                            .ok()
                            .map(|ns| ns.div_euclid(1_000))
                    }) {
                        if let Some(tick) = tick_for_number(scale, micros as f64, axis) {
                            out.push(tick);
                        }
                    }
                } else if let Some(position) = scale.map_category(s) {
                    out.push(Tick {
                        value: out.len() as f64,
                        label: format_band_tick_label(s, axis),
                        position,
                    });
                }
            }
        }
        if out.len() >= MAX_TICK_COUNT {
            break;
        }
    }
    out
}

/// The ticks a plot's own axis draws, and its gridlines follow: the values its
/// settings list, the ones its spacing leaves room for, or about `count`.
pub(crate) fn plot_axis_ticks(scale: &Scale, axis: &AxisSettings, count: usize) -> Vec<Tick> {
    if let Some(AxisTicks::Values(values)) = &axis.ticks {
        return ticks_at(scale, values, axis);
    }
    let length = (scale.range_end() - scale.range_start()).abs();
    let target = match axis.ticks {
        Some(_) => count,
        None => axis.tick_target(length).unwrap_or(count),
    };
    compute_ticks_formatted(scale, target, axis.tick_format.as_ref())
}

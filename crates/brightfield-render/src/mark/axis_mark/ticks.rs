//! Which ticks an axis draws and the text of each: the values its settings list
//! or its rows hold, or the round values its count, its spacing or its scale
//! gives it.

use std::collections::BTreeSet;

use arrow::record_batch::RecordBatch;
use brightfield_spec::date_format::iso_date_micros;
use brightfield_spec::layout::{
    AxisFormat, AxisSettings, AxisTicks, TickValue, DEFAULT_TICK_COUNT, MAX_TICK_COUNT,
};

use crate::axis::{compute_ticks_formatted, format_default_time_tick, format_number, Tick};
use crate::channel::{Channel, ChannelMap, RULE_VALUE_COL};
use crate::mark::{column_as_f64, column_as_labels};
use crate::scale::Scale;

/// Filter and format facet panel ticks according to `ticks`, inline `data:`,
/// `tickSpacing`, and `tickFormat`, matching the band formatter used by
/// `compute_band_ticks`.
pub(super) fn filter_and_format_facet_ticks(
    raw_names: &[&str],
    positions: &[f64],
    axis_len_px: f64,
    batch: &RecordBatch,
    axis: &AxisSettings,
) -> Vec<Tick> {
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
    if let Some(values) = listed.or(data_values.as_deref()) {
        return all
            .into_iter()
            .filter_map(|(raw, tick)| {
                let raw_num = raw.parse::<f64>().ok().filter(|v| v.is_finite());
                let matched = values.iter().any(|wanted| match wanted {
                    TickValue::Text(s) => s == raw || s == &tick.label,
                    TickValue::Number(n) => {
                        raw_num.is_some_and(|v| (v - n).abs() <= f64::EPSILON * n.abs().max(1.0))
                            || n.to_string() == raw
                    }
                });
                matched.then_some(tick)
            })
            .collect();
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
    ticks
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

fn format_band_tick_label(raw: &str, axis: &AxisSettings) -> String {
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
) -> Vec<Tick> {
    if matches!(scale, Scale::Band { .. }) {
        if let Some(labels) = column_as_labels(batch, column) {
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            for raw in labels.into_iter().flatten() {
                if !seen.insert(raw.clone()) {
                    continue;
                }
                if let Some(position) = scale.map_category(&raw) {
                    out.push(Tick {
                        value: out.len() as f64,
                        label: format_band_tick_label(&raw, axis),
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
        for v in vals.into_iter().flatten() {
            if !v.is_finite() {
                continue;
            }
            let bits = (if v == 0.0 { 0.0 } else { v }).to_bits();
            if !seen.insert(bits) {
                continue;
            }
            if let Some(tick) = tick_for_number(scale, v, axis) {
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
    if let Some(AxisTicks::Values(values)) = &axis.ticks {
        return ticks_at(scale, values, axis);
    }
    // Inline scalar `data: [10, 50, 90]` explicitly names tick positions.
    if channel_map.get(pos_channel) == Some(RULE_VALUE_COL) {
        return ticks_from_column(batch, RULE_VALUE_COL, scale, axis);
    }
    if let Some(target) = axis.tick_target(axis_len_px) {
        if target == 0 {
            return Vec::new();
        }
        return compute_ticks_formatted(scale, target, axis.tick_format.as_ref());
    }
    if let Some(col) = channel_map.get(pos_channel) {
        let from_data = ticks_from_column(batch, col, scale, axis);
        if !from_data.is_empty() {
            return from_data;
        }
    }
    compute_ticks_formatted(scale, DEFAULT_TICK_COUNT, axis.tick_format.as_ref())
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

/// The ticks a plot's own axis along `scale` draws from `axis`.
#[must_use]
pub fn axis_ticks(scale: &Scale, axis: &AxisSettings) -> Vec<Tick> {
    plot_axis_ticks(scale, axis, DEFAULT_TICK_COUNT)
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

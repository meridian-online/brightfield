//! Which ticks an axis draws and the text of each: the values its settings list
//! or its rows hold, the steps of its interval, or the round values its count,
//! its spacing or its scale gives it.

use std::collections::BTreeSet;

use arrow::record_batch::RecordBatch;
use brightfield_spec::date_format::iso_date_micros;
use brightfield_spec::layout::{
    AxisFormat, AxisSettings, AxisTicks, Interval, TickValue, DEFAULT_TICK_COUNT, MAX_TICK_COUNT,
};

use crate::axis::{
    compute_ticks_formatted, format_default_time_tick, format_number, of_the_data,
    shown_in_percent, Tick,
};
use crate::channel::{Channel, ChannelMap, RULE_VALUE_COL};
use crate::mark::stack::snap_interval;
use crate::mark::{column_as_f64, column_as_labels};
use crate::scale::Scale;

/// The texts a mark's `text:` gives its ticks in place of their values.
struct TickTexts {
    texts: Vec<Option<String>>,
    /// Whether they are a column's, so that they are for ticks its rows place.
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
        let column = channel_map.get(Channel::Text)?;
        Some(Self {
            texts: column_as_labels(batch, column)?,
            of_rows: true,
        })
    }

    fn at(&self, row: usize) -> String {
        self.texts.get(row).cloned().flatten().unwrap_or_default()
    }

    /// Give `ticks`, which no row places, the texts of a list in its order. A
    /// column's leave them the labels they have.
    fn in_order(&self, mut ticks: Vec<Tick>) -> Vec<Tick> {
        if !self.of_rows {
            for (i, tick) in ticks.iter_mut().enumerate() {
                tick.label = self.at(i);
            }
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

/// The category `name` as `interval` measures it: a number, or a day in
/// microseconds. `None` for a name that is not one.
fn measured(name: &str, interval: &Interval) -> Option<f64> {
    match interval {
        Interval::Number(_) => name.parse().ok().filter(|value: &f64| value.is_finite()),
        Interval::Time { .. } => iso_date_micros(name).map(|us| us as f64),
    }
}

/// Whether the category `name`, a number or a day, is one of `interval`'s steps.
fn is_a_step(name: &str, interval: &Interval) -> bool {
    let is_time = matches!(interval, Interval::Time { .. });
    measured(name, interval).is_some_and(|value| match interval {
        Interval::Number(step) => whole(value / step).fract() == 0.0,
        Interval::Time { .. } => {
            snap_interval(value, is_time, interval).is_some_and(|(lo, _)| lo == value)
        }
    })
}

/// Whether `interval` can pick from `names`: one of them is a value of its kind,
/// a number for a number and a day for a calendar step.
#[must_use]
pub fn interval_cuts_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
    interval: &Interval,
) -> bool {
    names
        .into_iter()
        .any(|name| measured(name, interval).is_some())
}

/// Whether an axis mark's `interval` places ticks along `scale`: it is of the
/// scale's kind, and has no more steps on it than an axis draws. On an axis in
/// percent it is in percent.
#[must_use]
pub fn interval_cuts_axis(scale: &Scale, interval: &Interval) -> bool {
    if let Some(shown) = shown_in_percent(scale) {
        return interval_cuts_axis(&shown, interval);
    }
    match scale {
        Scale::Band { categories, .. } => {
            interval_cuts_names(categories.iter().map(String::as_str), interval)
        }
        _ => steps_along(scale, interval).is_some(),
    }
}

/// The steps of `interval` along a scale of numbers or times.
struct Steps {
    /// The ends of the axis, the lower first.
    ends: (f64, f64),
    /// The step at or before the lower end, and the one after it.
    first: (f64, f64),
    /// How many lengths of a step the axis is.
    count: f64,
}

/// `None` where `interval` is not of `scale`'s kind, or has more steps on it than
/// an axis draws.
fn steps_along(scale: &Scale, interval: &Interval) -> Option<Steps> {
    let (a, b) = (scale.domain_min()?, scale.domain_max()?);
    let ends = (a.min(b), a.max(b));
    let first = snap_interval(ends.0, matches!(scale, Scale::Time { .. }), interval)?;
    let count = (ends.1 - ends.0) / (first.1 - first.0);
    (count.is_finite() && count <= MAX_TICK_COUNT as f64).then_some(Steps { ends, first, count })
}

/// A tick at each step of `interval` along `scale`, or `None` where
/// [`interval_cuts_axis`] is false.
fn interval_ticks(scale: &Scale, interval: &Interval, axis: &AxisSettings) -> Option<Vec<Tick>> {
    if let Some(shown) = shown_in_percent(scale) {
        return interval_ticks(&shown, interval, axis).map(of_the_data);
    }
    if !interval_cuts_axis(scale, interval) {
        return None;
    }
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
    let is_time = matches!(scale, Scale::Time { .. });
    let Steps {
        ends: (lo, hi),
        first: (first, second),
        count: steps,
    } = steps_along(scale, interval)?;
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

/// Filter and format facet panel ticks according to the mark's rows or its
/// `data:` list, `ticks`, `interval`, `tickSpacing`, and `tickFormat`, matching the band formatter used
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
    let data_values: Option<Vec<TickValue>> =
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
        });
    if let Some(rows) = column.and_then(|column| crate::facet::row_names(batch, column)) {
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
    if let Some(values) = data_values.as_deref().or(listed) {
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
                if let Some(texts) = texts.as_ref().filter(|texts| !texts.of_rows) {
                    tick.label = texts.at(matched);
                }
                Some(tick)
            })
            .collect();
    }
    let cuts = |interval: &&Interval| interval_cuts_names(raw_names.iter().copied(), interval);
    if let Some(interval) = interval.filter(|_| axis.ticks.is_none()).filter(cuts) {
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

/// The ticks the rows of `column` place. A row holds the data's own number, on an
/// axis in percent too, and its tick reads what the axis shows there.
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
        let shown = shown_in_percent(scale);
        for (row, v) in held.filter_map(|(row, v)| Some((row, v?))) {
            if !v.is_finite() {
                continue;
            }
            let bits = (if v == 0.0 { 0.0 } else { v }).to_bits();
            if !seen.insert(bits) {
                continue;
            }
            if let Some(mut tick) = tick_for_number(scale, v, axis) {
                if let Some(shown) = &shown {
                    tick.label = format_numeric_tick(shown, whole(v * 100.0), axis);
                }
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
    // Inline scalar `data: [10, 50, 90]` explicitly names tick positions.
    let position = channel_map.get(pos_channel);
    if position == Some(RULE_VALUE_COL) {
        return ticks_from_column(batch, RULE_VALUE_COL, scale, axis, texts.as_ref());
    }
    // The rows of a mark that names a column are its ticks, as Observable Plot has
    // it, whatever else the mark says of ticks. Where no row is left, nor is a tick.
    if let Some(column) = position.filter(|column| batch.column_by_name(column).is_some()) {
        return ticks_from_column(batch, column, scale, axis, texts.as_ref());
    }
    if let Some(AxisTicks::Values(values)) = &axis.ticks {
        return in_order(ticks_at(scale, values, axis));
    }
    let interval = channel_map.style().interval.as_ref();
    if let Some(interval) = interval.filter(|_| axis.ticks.is_none()) {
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
    in_order(compute_ticks_formatted(
        scale,
        DEFAULT_TICK_COUNT,
        axis.tick_format.as_ref(),
    ))
}

/// The ticks of a list of `values`: each one the axis holds, at its place. The
/// list is in the numbers the axis shows, so in percent on an axis in percent.
pub(crate) fn ticks_at(scale: &Scale, values: &[TickValue], axis: &AxisSettings) -> Vec<Tick> {
    if let Some(shown) = shown_in_percent(scale) {
        return of_the_data(ticks_at(&shown, values, axis));
    }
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Float64Array};
    use arrow::datatypes::Schema;
    use brightfield_spec::ast::{Component, Mark, PlotNode, Spec};
    use brightfield_spec::layout::{collect_plot_nodes, read_axes_settings, read_scale_settings};
    use brightfield_spec::{parse_spec, Format};
    use serde_json::Value;

    use super::*;
    use crate::scale::{as_scale_type, AxisTuning, Tuning};

    /// A chart file with `settings`, and `mark` where it has one of its own.
    fn chart(mark: &str, settings: &str) -> Spec {
        let text = format!(
            "data: {{ t: {{ file: t.csv }} }}\nplot:\n- {{ mark: dot, data: {{ from: t }}, x: v, y: v }}\n{mark}{settings}"
        );
        let parsed = parse_spec(&text, Format::Yaml).expect("the case parses");
        assert!(parsed.warnings.is_empty(), "{text}{:?}", parsed.warnings);
        parsed.spec
    }

    /// The options of a case, as a chart file writes them: under `prefix` on a
    /// plot, and as they are on a mark.
    fn written(options: &Value, prefix: &str) -> Vec<String> {
        let options = options.as_object().expect("the options");
        let named = options.iter().filter(|(key, _)| *key != "data");
        named
            .map(|(key, value)| {
                let key = match prefix {
                    "" => key.clone(),
                    _ => format!("{prefix}{}{}", key[..1].to_uppercase(), &key[1..]),
                };
                format!("{key}: {value}")
            })
            .collect()
    }

    fn mark_and_plot(spec: &Spec) -> (&Mark, &PlotNode) {
        let plot = collect_plot_nodes(spec)[0].1;
        let mut marks = plot.items.iter().filter_map(|item| match item {
            Component::Mark(mark) => Some(mark),
            _ => None,
        });
        (marks.next_back().expect("a mark"), plot)
    }

    /// The x axis of a case over rows of 0 to 1, in percent as its file writes it,
    /// in the frame `generate.mjs` draws it in.
    fn axis_of(spec: &Spec, domain: (f64, f64)) -> Scale {
        let plot = mark_and_plot(spec).1;
        let settings = read_scale_settings(plot, &spec.params, "x");
        let plain = Scale::Linear {
            domain_min: domain.0,
            domain_max: domain.1,
            range_start: 40.0,
            range_end: 280.0,
            tuning: Tuning::PLAIN,
        };
        let scale = as_scale_type(plain, settings.curve().kind);
        AxisTuning::of(&settings, 300.0).applied_to(&scale, false, 300.0)
    }

    fn rows(values: &Value) -> RecordBatch {
        let Some(values) = values.as_array() else {
            return RecordBatch::new_empty(Arc::new(Schema::empty()));
        };
        let values: Vec<f64> = values.iter().filter_map(Value::as_f64).collect();
        let column: ArrayRef = Arc::new(Float64Array::from(values));
        RecordBatch::try_from_iter([("v", column)]).expect("the rows")
    }

    /// The ticks of an axis in percent stand where Observable Plot stands them: a
    /// list and an interval are in percent, and rows are in their own numbers.
    /// Each reads the percent it stands at. Plot writes a row's own number there,
    /// so the labels of those cases are not compared.
    #[test]
    fn a_percent_axis_stands_its_ticks_where_observable_plot_does() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/plot_reference/percent_ticks.json"
        );
        let text = std::fs::read_to_string(path).expect("the reference is there");
        let cases: serde_json::Map<String, Value> =
            serde_json::from_str(&text).expect("the reference is an object");
        assert_eq!(cases.len(), 12);
        for (name, case) in &cases {
            let (options, by) = (&case["options"], case["by"].as_str().expect("by"));
            let kind = case["scale"]["type"].as_str().unwrap_or("linear");
            let ends = &case["scale"]["domain"];
            let ends = (
                ends[0].as_f64().unwrap_or(0.0),
                ends[1].as_f64().unwrap_or(100.0),
            );
            let mut settings = format!("xPercent: true\nxScale: {kind}\n");
            let mut mark = String::new();
            if by == "plot" {
                settings += &(written(options, "x").join("\n") + "\n");
            } else {
                let mut all = vec!["mark: axisX".to_string()];
                if by == "data" {
                    all.push("data: { from: t }, x: v".to_string());
                }
                all.extend(written(options, ""));
                mark = format!("- {{ {} }}\n", all.join(", "));
            }
            let spec = chart(&mark, &settings);
            let scale = axis_of(&spec, (ends.0 / 100.0, ends.1 / 100.0));
            let (mark, plot) = mark_and_plot(&spec);
            let ticks = if by == "plot" {
                let axes = read_axes_settings(plot, &spec.params);
                plot_axis_ticks(&scale, &axes.x, DEFAULT_TICK_COUNT)
            } else {
                let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
                let axis = &map.axis_mark().expect("an axis mark").options.axis;
                resolve_ticks(
                    &scale,
                    240.0,
                    axis,
                    &rows(&options["data"]),
                    &map,
                    Channel::X,
                )
            };
            let plots = case["ticks"].as_array().expect("ticks");
            assert_eq!(ticks.len(), plots.len(), "{name}: {ticks:?}");
            for (ours, plots) in ticks.iter().zip(plots) {
                let at = plots[1].as_f64().expect("a place");
                assert!(
                    (ours.position - at).abs() < 0.01,
                    "{name}: {ours:?}, and Plot's at {at}"
                );
                assert!(
                    (scale.map_f64(ours.value) - at).abs() < 0.01,
                    "{name}: {ours:?} is not in the data's numbers"
                );
                if by != "data" {
                    assert_eq!(plots[0], ours.label.as_str(), "{name}");
                }
            }
            if by == "data" {
                let labels: Vec<_> = ticks.iter().map(|tick| tick.label.as_str()).collect();
                let shown = match options.get("tickFormat") {
                    Some(_) => ["0.00", "25.00", "50.00", "100.00"],
                    None => ["0", "25", "50", "100"],
                };
                assert_eq!(labels, shown, "{name}");
            }
        }
    }

    /// A row's tick on a log axis in percent stands at the row's value, however
    /// near to nothing that is.
    #[test]
    fn a_very_small_row_on_a_percent_axis_keeps_its_place() {
        let mark = "- { mark: axisX, data: { from: t }, x: v }\n";
        let spec = chart(mark, "xPercent: true\nxScale: log\n");
        let scale = axis_of(&spec, (1e-14, 1.0));
        let (mark, plot) = mark_and_plot(&spec);
        let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
        let values = [1e-13, 1e-12, 0.07];
        let batch = rows(&serde_json::json!(values));
        let axis = AxisSettings::default();
        let ticks = resolve_ticks(&scale, 240.0, &axis, &batch, &map, Channel::X);
        let places: Vec<f64> = ticks.iter().map(|tick| tick.position).collect();
        assert_eq!(places, values.map(|v| scale.map_f64(v)));
        assert!(places[0] + 1.0 < places[1], "{places:?}");
        assert_eq!(ticks[2].label, "7");
        // One before the axis starts has no tick, however it would be rounded.
        let scale = axis_of(&spec, (1e-10, 1.0));
        let batch = rows(&serde_json::json!([5e-12, 0.07]));
        let ticks = resolve_ticks(&scale, 240.0, &axis, &batch, &map, Channel::X);
        let labels: Vec<_> = ticks.iter().map(|tick| tick.label.as_str()).collect();
        assert_eq!(labels, ["7"], "{ticks:?}");
    }

    /// An interval counts its steps in percent, so one that suits the data's own
    /// numbers can have more of them than an axis draws.
    #[test]
    fn an_interval_on_a_percent_axis_is_measured_in_percent() {
        let spec = chart("", "xPercent: true\n");
        let scale = axis_of(&spec, (0.0, 1.0));
        assert!(interval_cuts_axis(&scale, &Interval::Number(25.0)));
        let fine = 50.0 / MAX_TICK_COUNT as f64;
        assert!(!interval_cuts_axis(&scale, &Interval::Number(fine)));
    }
}

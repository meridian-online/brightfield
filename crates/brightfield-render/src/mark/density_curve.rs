//! The curve a `densityX` or a `densityY` draws once its file says how it is
//! smoothed, measured, stacked or split: Mosaic's own, smoothed by a Gaussian
//! measured in pixels and as high as the rows it stands for.
//!
//! The curve is worked out as rows of its own and handed to the renderer of an
//! area, a line or a dot, so it stacks, colours and dashes as those do.

use std::sync::Arc;

use arrow::array::{ArrayRef, Float64Array, StringArray, UInt64Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use brightfield_spec::ast::SpecValue;
use brightfield_spec::layout::{Series, Symbol, SymbolOrColumn, CURVE_OPTION_KEYS, DENSITY_WORD};

use crate::channel::{Channel, ChannelMap};
use crate::scale::{merge_cell_extent, Scale, ScaleSet};

use super::area::{stacked_spans_extent, AreaAxis, AreaRenderer};
use super::density::DensityAxis;
use super::dot::{DotAxis, DotRenderer};
use super::line::{LineAxis, LineRenderer};
use super::{column_as_f64, column_as_labels, MarkRenderer, DENSITY_COUNT_COL};

/// The column a curve's height is returned in.
const HEIGHT: &str = "__bf_density";
/// The column that tells one curve from another.
const SERIES: &str = "__bf_curve";

/// Mosaic's smoothing where the file writes none, in pixels.
const BANDWIDTH: f64 = 20.0;

/// What a curve is measured against.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Measure {
    /// Rows for each unit of the axis.
    Rows,
    /// The share of the curve's own rows at each place.
    Share,
    /// The curve's own highest place.
    Peak,
}

/// Curves as rows, with the channels and the renderer that draw them.
pub(super) struct Curves {
    pub(super) rows: RecordBatch,
    pub(super) channels: ChannelMap,
    pub(super) renderer: Box<dyn MarkRenderer>,
}

/// The columns of `batch` that split it into curves: what the `fill` and the
/// `stroke` name.
fn groups<'a>(batch: &RecordBatch, channel_map: &'a ChannelMap, along: &str) -> Vec<&'a str> {
    let mut groups = Vec::new();
    for channel in [Channel::Fill, Channel::Stroke] {
        let named = channel_map.get(channel).filter(|column| {
            channel_map.colour(channel).is_none()
                && ![along, DENSITY_WORD].contains(column)
                && !groups.contains(column)
                && batch.schema().index_of(column).is_ok()
        });
        groups.extend(named);
    }
    groups
}

/// The two channels of a density over `axis`: the one its values are on, and
/// the one its curve rises along.
fn channels(axis: DensityAxis) -> (Channel, Channel) {
    match axis {
        DensityAxis::X => (Channel::X, Channel::Y),
        DensityAxis::Y => (Channel::Y, Channel::X),
    }
}

/// Whether the mark is drawn as Mosaic's curve: it writes one of the options
/// that shape one, or it is split by a column.
pub(super) fn in_pixels(axis: DensityAxis, batch: &RecordBatch, channel_map: &ChannelMap) -> bool {
    let options = channel_map.specialist();
    let along = channel_map.get(channels(axis).0).unwrap_or_default();
    CURVE_OPTION_KEYS.iter().any(|key| options.wrote(key))
        || !groups(batch, channel_map, along).is_empty()
}

/// The value `scale` puts at pixel `at`, between `lo` and `hi`.
fn value_at(scale: &Scale, at: f64, mut lo: f64, mut hi: f64) -> f64 {
    let (from, to) = (scale.map_f64(lo), scale.map_f64(hi));
    if matches!(scale, Scale::Linear { .. } | Scale::Time { .. }) {
        return lo + (at - from) / (to - from) * (hi - lo);
    }
    let rises = to > from;
    for _ in 0..60 {
        let middle = f64::midpoint(lo, hi);
        if (scale.map_f64(middle) < at) == rises {
            lo = middle;
        } else {
            hi = middle;
        }
    }
    f64::midpoint(lo, hi)
}

/// The height of a curve at `at`: the weight of `points` near it, each spread by
/// a Gaussian of `sigma` pixels. `points` run from low pixels to high.
fn height(points: &[(f64, f64)], at: f64, sigma: f64) -> f64 {
    let reach = 4.0 * sigma;
    let from = points.partition_point(|(p, _)| *p < at - reach);
    let whole = sigma * std::f64::consts::TAU.sqrt();
    points[from..]
        .iter()
        .take_while(|(p, _)| *p <= at + reach)
        .map(|(p, weight)| weight * (-0.5 * ((p - at) / sigma).powi(2)).exp() / whole)
        .sum()
}

/// The curves of `batch` over the axis `scales` has. `None` where there is no
/// axis, or nothing to draw on it.
#[allow(clippy::cast_precision_loss)]
pub(super) fn curves(
    axis: DensityAxis,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    scales: &ScaleSet,
) -> Option<Curves> {
    let (along, rises) = channels(axis);
    let column = channel_map.get(along)?;
    let scale = scales.get(along)?;
    let (lo, hi) = (scale.domain_min()?, scale.domain_max()?);
    let (start, end) = (scale.map_f64(lo), scale.map_f64(hi));
    let run = (end - start).abs();
    if !(run.is_finite() && run > 0.0 && hi > lo) {
        return None;
    }
    let options = channel_map.specialist();
    let places = channel_map.grid_bins()?.max(2);
    let step = run / (places - 1) as f64;
    // Rows come counted into cells as wide as a step, so a curve no wider than
    // one is those counts.
    let sigma = options
        .number("bandwidth")
        .unwrap_or(BANDWIDTH)
        .max(step / 2.0);
    let measure = match options.value("normalize") {
        Some(SpecValue::Bool(true)) => Measure::Share,
        Some(SpecValue::String(word)) if word == "sum" => Measure::Share,
        Some(SpecValue::String(word)) if word == "max" => Measure::Peak,
        _ => Measure::Rows,
    };

    let (values, counts) = (
        column_as_f64(batch, column)?,
        column_as_f64(batch, DENSITY_COUNT_COL)?,
    );
    let split = groups(batch, channel_map, column);
    let labels: Vec<_> = split
        .iter()
        .filter_map(|name| column_as_labels(batch, name))
        .collect();
    // Each curve's first row, its name and its points.
    type Curve<'a> = (usize, Vec<Option<&'a str>>, Vec<(f64, f64)>);
    let mut found: Vec<Curve<'_>> = Vec::new();
    for row in 0..batch.num_rows() {
        let (Some(value), Some(count)) = (values[row], counts[row]) else {
            continue;
        };
        let place = scale.map_f64(value);
        if !place.is_finite() || count <= 0.0 {
            continue;
        }
        let name: Vec<_> = labels.iter().map(|l| l[row].as_deref()).collect();
        let at = found
            .iter()
            .position(|(_, known, _)| *known == name)
            .unwrap_or_else(|| {
                found.push((row, name, Vec::new()));
                found.len() - 1
            });
        found[at].2.push((place, count));
    }
    if found.is_empty() {
        return None;
    }

    let (mut on, mut high, mut from, mut series) = (vec![], vec![], vec![], vec![]);
    for (curve, (row, _, points)) in found.iter_mut().enumerate() {
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let heights: Vec<f64> = (0..places)
            .map(|i| {
                height(
                    points,
                    start + (end - start) * i as f64 / (places - 1) as f64,
                    sigma,
                )
            })
            .collect();
        let held: f64 = points.iter().map(|(_, count)| count).sum();
        let unit = match measure {
            // A time is counted in milliseconds, as Mosaic counts it.
            Measure::Rows if matches!(scale, Scale::Time { .. }) => 1000.0 * run / (hi - lo),
            Measure::Rows => run / (hi - lo),
            Measure::Share => step / held,
            Measure::Peak => 1.0 / heights.iter().copied().fold(f64::MIN_POSITIVE, f64::max),
        };
        for (i, height) in heights.into_iter().enumerate() {
            let at = start + (end - start) * i as f64 / (places - 1) as f64;
            on.push(value_at(scale, at, lo, hi));
            high.push(height * unit);
            from.push(*row as u64);
            series.push(curve.to_string());
        }
    }

    let mut columns: Vec<(String, ArrayRef)> = vec![
        (column.to_string(), Arc::new(Float64Array::from(on))),
        (HEIGHT.to_string(), Arc::new(Float64Array::from(high))),
        (SERIES.to_string(), Arc::new(StringArray::from(series))),
    ];
    let from = UInt64Array::from(from);
    for name in &split {
        let held = arrow::compute::take(batch.column_by_name(name)?, &from, None).ok()?;
        columns.push(((*name).to_string(), held));
    }
    let schema = Schema::new(
        columns
            .iter()
            .map(|(name, values)| Field::new(name, values.data_type().clone(), true))
            .collect::<Vec<_>>(),
    );
    debug_assert_eq!(schema.field(0).data_type(), &DataType::Float64);
    let rows = RecordBatch::try_new(
        Arc::new(schema),
        columns.into_iter().map(|(_, values)| values).collect(),
    )
    .ok()?;

    let mut drawn = channel_map.clone();
    let mut style = drawn.style().clone();
    if !split.is_empty() {
        style.series = Series::Column(SERIES.to_string());
    }
    let kind = options.text("type").unwrap_or("area");
    let renderer: Box<dyn MarkRenderer> = if kind.starts_with("line") {
        drawn.insert(rises, HEIGHT.to_string());
        Box::new(LineRenderer {
            axis: match axis {
                DensityAxis::X => LineAxis::Y,
                DensityAxis::Y => LineAxis::X,
            },
            scheme: crate::scale::SequentialScheme::default(),
        })
    } else if kind.starts_with("dot") || matches!(kind, "circle" | "hexagon") {
        drawn.insert(rises, HEIGHT.to_string());
        if kind == "hexagon" {
            style.symbol = Some(SymbolOrColumn::Constant(Symbol::Hexagon));
        }
        Box::new(DotRenderer {
            scheme: crate::scale::SequentialScheme::default(),
            colour_scale: crate::scale::ColourScale::default(),
            axis: DotAxis::Xy,
            circle_only: false,
        })
    } else {
        if options.is_on("stack") {
            drawn.insert(rises, HEIGHT.to_string());
        } else {
            // Each curve stands on the axis, in front of the ones before it.
            let (foot, top) = match rises {
                Channel::Y => (Channel::Y1, Channel::Y2),
                _ => (Channel::X1, Channel::X2),
            };
            drawn.insert_literal(foot, 0.0);
            drawn.insert(top, HEIGHT.to_string());
        }
        Box::new(AreaRenderer {
            axis: area_axis(axis),
        })
    };
    drawn.set_style(style);
    Some(Curves {
        rows,
        channels: drawn,
        renderer,
    })
}

fn area_axis(axis: DensityAxis) -> AreaAxis {
    match axis {
        DensityAxis::X => AreaAxis::Y,
        DensityAxis::Y => AreaAxis::X,
    }
}

/// Run the axis the curves rise along from nothing to the highest of them, or
/// over the stack they make.
pub(super) fn fit_height(
    axis: DensityAxis,
    scales: &mut ScaleSet,
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    range: (f64, f64),
) {
    let rises = channels(axis).1;
    if scales.navigated() && scales.get(rises).is_some() {
        return;
    }
    let Some(made) = curves(axis, batch, channel_map, scales) else {
        return;
    };
    let ends = if made.channels.has(rises) && made.channels.specialist().is_on("stack") {
        stacked_spans_extent(area_axis(axis), &made.rows, &made.channels)
    } else {
        column_as_f64(&made.rows, HEIGHT).map(|heights| {
            let top = heights.into_iter().flatten().fold(0.0, f64::max);
            (0.0, top)
        })
    };
    if let Some((lo, hi)) = ends.filter(|(lo, hi)| lo.is_finite() && hi > lo) {
        merge_cell_extent(scales, rises, lo.min(0.0), hi, range);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::ChartLayout;
    use crate::scale::infer_scales;
    use brightfield_spec::ast::Component;
    use brightfield_spec::{parse_spec, Format};

    /// The channels of a `densityY` over `v` with `options`.
    fn channels_of(options: &str) -> ChannelMap {
        let text = format!(
            "data:\n  t: [{{ v: 1 }}]\nplot:\n- {{ mark: densityY, data: {{ from: t }}, x: v, {options} }}\n"
        );
        let spec = parse_spec(&text, Format::Yaml).expect("parses").spec;
        let Some(Component::Plot(plot)) = &spec.root else {
            panic!("a plot");
        };
        match &plot.items[0] {
            Component::Mark(mark) => ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params),
            other => panic!("a mark, not {other:?}"),
        }
    }

    /// Thirty rows of `p` around 30 and ten of `q` around 70, on an axis from 0
    /// to 100.
    fn cells() -> RecordBatch {
        let schema = Schema::new(vec![
            Field::new("v", DataType::Float64, false),
            Field::new("c", DataType::Utf8, false),
            Field::new(DENSITY_COUNT_COL, DataType::Float64, false),
        ]);
        let columns: Vec<ArrayRef> = vec![
            Arc::new(Float64Array::from(vec![0.0, 30.0, 70.0, 100.0])),
            Arc::new(StringArray::from(vec!["p", "p", "q", "q"])),
            Arc::new(Float64Array::from(vec![0.0, 30.0, 10.0, 0.0])),
        ];
        RecordBatch::try_new(Arc::new(schema), columns).expect("the cells")
    }

    fn heights(options: &str) -> Vec<f64> {
        let (batch, map) = (cells(), channels_of(options));
        let layout = ChartLayout::new(560.0, 250.0);
        let scales = infer_scales(&batch, &map, layout.x_range(), layout.y_range());
        let made = curves(DensityAxis::X, &batch, &map, &scales).expect("a curve");
        column_as_f64(&made.rows, HEIGHT)
            .expect("heights")
            .into_iter()
            .flatten()
            .collect()
    }

    /// A curve adds up to its rows over the axis, to 1 over its places with
    /// `normalize: sum`, and peaks at 1 with `normalize: max`.
    #[test]
    fn a_curve_is_measured_as_its_file_says() {
        let close = |a: f64, b: f64| assert!((a - b).abs() < 0.01 * b, "{a} is not {b}");
        let rows = heights("bandwidth: 10");
        assert_eq!(rows.len(), 1024);
        close(rows.iter().sum::<f64>() * 100.0 / 1023.0, 40.0);
        for word in ["sum", "true"] {
            let shares = heights(&format!("bandwidth: 10, normalize: {word}"));
            close(shares.iter().sum(), 1.0);
        }
        let peaked = heights("bandwidth: 10, normalize: max");
        close(peaked.into_iter().fold(0.0, f64::max), 1.0);
    }

    /// The smoothing is a width in pixels: the curve of one place falls to
    /// `exp(-1/2)` of its peak that many pixels away.
    #[test]
    fn a_bandwidth_is_a_width_in_pixels() {
        let one = heights("bandwidth: 25, normalize: max");
        // The axis is 500 pixels and 1,024 places long, and the rows are at 30.
        let at = |pixels: f64| one[((150.0 + pixels) / 500.0 * 1023.0).round() as usize];
        assert!((at(0.0) - 1.0).abs() < 0.01);
        assert!((at(-25.0) - (-0.5_f64).exp()).abs() < 0.02, "{}", at(-25.0));
    }

    /// A column on `fill` draws a curve for each of its values, each of its own
    /// rows.
    #[test]
    fn a_column_splits_the_curve() {
        let split = heights("fill: c, bandwidth: 10");
        assert_eq!(split.len(), 2048);
        let held = |rows: &[f64]| rows.iter().sum::<f64>() * 100.0 / 1023.0;
        assert!((held(&split[..1024]) - 30.0).abs() < 0.3);
        assert!((held(&split[1024..]) - 10.0).abs() < 0.3);
    }
}

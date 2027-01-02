//! Scale inference from Arrow batches, multi-layer unioning, axis classes, and decimal conversion.

use arrow::array::{Array, Decimal128Array, Float64Array, StringArray, TimestampMicrosecondArray};
use arrow::datatypes::{DataType, TimeUnit};
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{RampSettings, ScaleType, Symbol};

use crate::channel::{Channel, ChannelMap};
use crate::ink::ChartInk;

use super::anchor::anchor_scale;
use super::ramp::{radius_scale, tunes};
use super::{
    date32_to_micros, distinct_day_categories, order_categories, quantile_sorted, signed_sqrt,
    sorted_day_categories, Scale, ScaleSet, Tuning,
};

/// Infer scales from a RecordBatch and ChannelMap.
///
/// For each channel in the map, examines the corresponding Arrow column type:
/// - Float64 / Int64 / Int32 / Int16 / numeric -> LinearScale, or a band of
///   its values in ascending order on a channel the mark draws as bands
///   ([`ChannelMap::wants_band`])
/// - Utf8 / string -> BandScale
/// - Timestamp -> TimeScale
///
/// `x_range` and `y_range` are the pixel ranges for x and y axes respectively.
/// Fold literal channel values (e.g. `y: 0`) into the scale set so a
/// constant-positioned mark (like a baseline or target rule) stays on-plot. A
/// literal on a positional axis extends an existing `Linear`, `Log` (for
/// finite positive values), `Symlog` or `Pow` (for finite values) scale's domain to
/// include the value while keeping its transform, or — when no column gave
/// that axis a scale — synthesises a `Linear` scale around the value.
/// `Band`, `Time` and colour scales are left unchanged.
fn extend_scales_with_literals<I: Iterator<Item = (Channel, f64)>>(
    set: &mut ScaleSet,
    literals: I,
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    for (channel, value) in literals {
        let (range_start, range_end) = match channel {
            Channel::X | Channel::X1 | Channel::X2 => x_range,
            Channel::Y | Channel::Y1 | Channel::Y2 => y_range,
            _ => continue, // literals only position on x/y axes
        };
        let new_scale = match set.get(channel) {
            Some(scale) if scale.number_type().is_some() => {
                let on_axis = value.is_finite() && value > 0.0;
                match (scale, scale.number_domain()) {
                    // A log axis has no place for a value at or below zero.
                    (Scale::Log { .. }, _) if !on_axis => None,
                    (Scale::Symlog { .. } | Scale::Pow { .. }, _) if !value.is_finite() => None,
                    (scale, Some((lo, hi))) => Some(
                        scale
                            .with_number_domain(lo.min(value), hi.max(value))
                            .with_range(range_start, range_end),
                    ),
                    _ => None,
                }
            }
            Some(_) => None, // band/time/colour axis, or non-positive literal on log
            None => {
                // No column scale on this axis — synthesise one spanning 0..value
                // (baseline-friendly), guarding against a zero span.
                let (lo, hi) = (value.min(0.0), value.max(0.0));
                let (lo, hi) = if (hi - lo).abs() < f64::EPSILON {
                    (value - 1.0, value + 1.0)
                } else {
                    (lo, hi)
                };
                Some(Scale::Linear {
                    domain_min: lo,
                    domain_max: hi,
                    range_start,
                    range_end,
                    tuning: crate::scale::Tuning::PLAIN,
                })
            }
        };
        if let Some(s) = new_scale {
            set.insert(channel, s);
        }
    }
}

/// Insert or widen a Linear scale on `channel` so its domain spans `[min, max]`
/// over the given pixel `range`.
///
/// Statistical marks build positional scales from emitted data extents rather
/// than an inferable column (e.g. regression's x/y come from `x_min`/`x_max`
/// aggregates — the executed batch has no raw x/y column). When a sibling mark
/// already established a Linear scale on the channel, the domain is unioned so
/// co-rendered marks share one axis; an existing non-Linear (Band/Time/Colour)
/// scale is left untouched.
///
/// **A log, symlog or power axis widens like a linear one and keeps its transform.**
/// Its domain is in the column's own units — the transform is applied per
/// value at map time — so a data extent means the same thing on it, and the
/// `Some(_) => return` branch below would otherwise silently drop the widening
/// on exactly the axes this is most often called for: a binned rect merges its
/// HIGH bin edges onto the bin channel through here, so a log tile's last bar
/// would have run past the end of its own axis.
pub fn merge_linear_scale(
    set: &mut ScaleSet,
    channel: Channel,
    min: f64,
    max: f64,
    range: (f64, f64),
) {
    let widened = match set.get(channel) {
        Some(scale) => match scale.number_domain() {
            Some((lo, hi)) => scale
                .with_number_domain(lo.min(min), hi.max(max))
                .with_range(range.0, range.1),
            // Band / Time / Colour / Sequential: a different KIND of axis, and
            // a numeric extent is not a widening of one.
            None => return,
        },
        None => Scale::Linear {
            domain_min: min,
            domain_max: max,
            range_start: range.0,
            range_end: range.1,
            tuning: Tuning::PLAIN,
        },
    };
    set.insert(channel, widened);
}

/// [`merge_linear_scale`] for a mark that is drawn past the values its scale
/// was inferred from, a bar to its high edge or a cell to its own, on an axis
/// that may be one of time: a time scale widens to `[min, max]`, in
/// microseconds. Only a mark that measured `min` and `max` in the axis's own
/// column may call it, since a number is not a time.
pub(crate) fn merge_cell_extent(
    set: &mut ScaleSet,
    channel: Channel,
    min: f64,
    max: f64,
    range: (f64, f64),
) {
    match set.get(channel) {
        Some(Scale::Time {
            domain_min_us,
            domain_max_us,
            range_start,
            range_end,
            tuning,
        }) => {
            let widened = Scale::Time {
                domain_min_us: (*domain_min_us).min(min.floor() as i64),
                domain_max_us: (*domain_max_us).max(max.ceil() as i64),
                range_start: *range_start,
                range_end: *range_end,
                tuning: *tuning,
            };
            set.insert(channel, widened);
        }
        _ => merge_linear_scale(set, channel, min, max, range),
    }
}

/// Re-cast a freshly inferred scale into the transform its plot asked for.
///
/// A [`Scale::Linear`] converts; a band, time or colour scale is left exactly
/// as inferred. `xScale: log` on a categorical axis is a name the reference
/// itself ignores there — Embedding Atlas's picker hides on a band scale — and
/// a time axis's ticks are calendar ticks, which a decade tick generator has
/// nothing to say about.
#[must_use]
pub fn as_scale_type(scale: Scale, kind: ScaleType) -> Scale {
    let Scale::Linear {
        domain_min,
        domain_max,
        range_start,
        range_end,
        tuning,
    } = scale
    else {
        return scale;
    };
    match kind {
        ScaleType::Linear => scale,
        ScaleType::Log => Scale::Log {
            domain_min,
            domain_max,
            range_start,
            range_end,
            tuning,
        },
        ScaleType::Symlog => Scale::Symlog {
            domain_min,
            domain_max,
            range_start,
            range_end,
            tuning,
        },
        ScaleType::Pow | ScaleType::Sqrt => Scale::Pow {
            domain_min,
            domain_max,
            range_start,
            range_end,
            tuning: Tuning {
                exponent: if kind == ScaleType::Sqrt {
                    0.5
                } else {
                    tuning.exponent
                },
                ..tuning
            },
        },
    }
}

/// [`infer_scales_in`] on the light canvas.
pub fn infer_scales(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    x_range: (f64, f64),
    y_range: (f64, f64),
) -> ScaleSet {
    infer_scales_in(batch, channel_map, x_range, y_range, ChartInk::LIGHT)
}

/// Infer scales from a `RecordBatch` and `ChannelMap`, resolving a colour scale
/// against `ink`'s canvas rather than against a compile-time palette.
pub fn infer_scales_in(
    batch: &RecordBatch,
    channel_map: &ChannelMap,
    x_range: (f64, f64),
    y_range: (f64, f64),
    ink: ChartInk,
) -> ScaleSet {
    let mut set = ScaleSet::in_ink(ink);
    set.set_plot_frame((
        x_range.0.min(x_range.1),
        x_range.0.max(x_range.1),
        y_range.0.min(y_range.1),
        y_range.0.max(y_range.1),
    ));

    for (channel, col_name) in channel_map.iter() {
        if matches!(*channel, Channel::R | Channel::Symbol) {
            continue;
        }
        if normalized_stack_value(channel_map, *channel) {
            continue;
        }
        let col_idx = match batch.schema().index_of(col_name) {
            Ok(idx) => idx,
            Err(_) => continue,
        };
        let col = batch.column(col_idx);
        let (range_start, range_end) = match channel {
            Channel::X | Channel::X1 | Channel::X2 => x_range,
            Channel::Y | Channel::Y1 | Channel::Y2 => y_range,
            _ => (0.0, 0.0),
        };

        let scale = infer_channel_scale(
            col.as_ref(),
            range_start,
            range_end,
            *channel,
            ink,
            channel_map.wants_band(*channel),
            channel_map.keeps_band_order(*channel),
        );
        if let Some(s) = scale {
            set.insert(
                *channel,
                as_scale_type(s, channel_map.scale_type_for(*channel)),
            );
        }
    }

    insert_radius_scale(&mut set, &[(batch, channel_map)]);
    if let Some(symbol_scale) = infer_symbol_scale(&[(batch, channel_map)], ink) {
        set.insert(Channel::Symbol, symbol_scale);
    }

    extend_scales_with_literals(&mut set, channel_map.literals_iter(), x_range, y_range);
    widen_by_stacked_bars(&mut set, &[(batch, channel_map)], x_range, y_range);
    project_positional_domains(&mut set, &[(batch, channel_map)], x_range, y_range);
    set
}

/// Default radius in pixels assigned to the positive first quartile (`h25`) on
/// an unspecified `r` scale, matching Observable Plot.
const DEFAULT_RADIUS_Q25: f64 = 3.0;

/// Maximum default radius in pixels when neither `rRange` nor a radius limit is
/// written, matching Observable Plot's `inferRadialRange` cap.
const DEFAULT_RADIUS_MAX: f64 = 30.0;

/// Derive Observable Plot's default radial output range for `(d0, d1)` given
/// the positive-only first quartile `h25`: map each domain endpoint through
/// `3 * signed_sqrt(d / h25)` and, if the largest magnitude exceeds 30 px,
/// scale both endpoints down by `30 / max`. Falls back to `(0.0, 3.0)` when no
/// positive sample exists.
fn infer_radial_range(domain: (f64, f64), h25: Option<f64>) -> (f64, f64) {
    let Some(h25) = h25.filter(|v| *v > 0.0) else {
        return (0.0, DEFAULT_RADIUS_Q25);
    };
    let mut r0 = DEFAULT_RADIUS_Q25 * signed_sqrt(domain.0 / h25);
    let mut r1 = DEFAULT_RADIUS_Q25 * signed_sqrt(domain.1 / h25);
    let peak = r0.abs().max(r1.abs());
    if peak > DEFAULT_RADIUS_MAX {
        let scale = DEFAULT_RADIUS_MAX / peak;
        r0 *= scale;
        r1 *= scale;
    }
    (r0, r1)
}

/// Put the radius scale of `scales` over `values` as well, the densities of the
/// cells of a mark whose dots are as large as their own. The plot has one radius
/// scale, so it covers the other layers' radii too.
pub(crate) fn fit_density_radii(
    scales: &mut ScaleSet,
    values: impl IntoIterator<Item = f64>,
    channel_map: &ChannelMap,
) {
    scales.density_radii.extend(values);
    let both = scales.column_radii.iter().chain(&scales.density_radii);
    let scale = radius_scale_over(both.copied().collect(), &[channel_map]);
    if let Some(scale) = scale {
        scales.insert(Channel::R, scale);
    }
}

/// The numbers the layers' `r` columns hold, or `None` where no layer has one.
fn radii(entries: &[(&RecordBatch, &ChannelMap)]) -> Option<Vec<f64>> {
    let mut columns = entries
        .iter()
        .filter_map(|(batch, cm)| Some((batch, cm.get(Channel::R)?)))
        .peekable();
    columns.peek()?;
    let held = columns.filter_map(|(batch, name)| crate::mark::column_as_f64(batch, name));
    Some(held.flatten().flatten().filter(|v| v.is_finite()).collect())
}

/// Record the layers' radii on `set`, with the scale they are drawn on.
fn insert_radius_scale(set: &mut ScaleSet, entries: &[(&RecordBatch, &ChannelMap)]) {
    let Some(values) = radii(entries) else {
        return;
    };
    set.column_radii.clone_from(&values);
    let maps: Vec<&ChannelMap> = entries.iter().map(|(_, cm)| *cm).collect();
    if let Some(scale) = radius_scale_over(values, &maps) {
        set.insert(Channel::R, scale);
    }
}

/// The radius scale, a square root unless the plot names another, over `values`,
/// the radii of every layer on the plot `maps` are of, matching Observable Plot's `r` scale:
/// - Domain defaults to `[0, max]` (zero-anchored) unless `rDomain` is set.
/// - Range defaults via `infer_radial_range` (`3 * sqrt(d / h25)` using the
///   0.25 quantile of positive values, scaled down so the peak is at most
///   30 px) unless `rRange` is set.
///
/// The plot's other radius settings bend the scale and move its ends after the
/// range is read from them, as Plot does. Under `rScale: identity` each value is
/// its own radius.
fn radius_scale_over(mut values: Vec<f64>, maps: &[&ChannelMap]) -> Option<Scale> {
    let r_domain = maps.iter().find_map(|cm| cm.r_domain());
    let r_range = maps.iter().find_map(|cm| cm.r_range());
    let settings = maps.iter().map(|cm| cm.r_settings());
    let settings = settings.clone().find(|s| **s != Default::default());
    if settings.is_some_and(|s| s.identity) {
        return Some(radius_scale(
            &RampSettings {
                linear: true,
                ..Default::default()
            },
            (0.0, 1.0),
            (0.0, 1.0),
            false,
        ));
    }

    let mut positives: Vec<f64> = values.iter().copied().filter(|&v| v > 0.0).collect();
    positives.sort_by(f64::total_cmp);
    let h25 = quantile_sorted(&positives, 0.25);

    let (d0, d1) = if let Some(explicit) = r_domain {
        explicit
    } else {
        if values.is_empty() {
            return None;
        }
        values.sort_by(f64::total_cmp);
        let max_val = *values.last().expect("non-empty values");
        if max_val > 0.0 {
            (0.0, max_val)
        } else {
            (values[0], 0.0)
        }
    };

    let anchored_to_data = !(r_domain.is_some() && r_range.is_some());
    let (r0, r1) = r_range.unwrap_or_else(|| infer_radial_range((d0, d1), h25));
    if let Some(settings) = settings.filter(|s| tunes(s) || s.linear || s.scale.scale.is_set()) {
        // A logarithm has no place for the zero the other scales start from.
        let positive = positives.first().copied().zip(positives.last().copied());
        let placed = r_domain.filter(|(low, _)| *low > 0.0);
        let (ends, range) = match (settings.scale.scale.scale(), placed, positive) {
            (ScaleType::Log, None, Some(ends)) => (
                ends,
                r_range.unwrap_or_else(|| infer_radial_range(ends, h25)),
            ),
            _ => ((d0, d1), (r0, r1)),
        };
        // A written domain the logarithm passed over leaves the rows' own ends.
        let passed_over = settings.scale.scale.scale() == ScaleType::Log
            && placed.is_none()
            && positive.is_some();
        let anchored_to_data = anchored_to_data || passed_over;
        return Some(radius_scale(settings, ends, range, anchored_to_data));
    }
    Some(Scale::Sqrt {
        domain_min: d0,
        domain_max: d1,
        range_start: r0,
        range_end: r1,
        anchored_to_data,
        bent: None,
    })
}

/// Infer the categorical symbol scale for `Channel::Symbol` across the layers
/// on a plot, matching `symbol_legend` in the shell crate: explicit
/// `symbolDomain` wins over inferred distinct categories, explicit
/// `symbolRange` wins over `Symbol::FILLED` / `Symbol::OUTLINED`, and `filled`
/// comes from the first mark that sets `symbol:`.
///
/// Under `symbolScale: identity` the column holds the shapes' own names, so each
/// name stands for its shape and a name of none is a circle.
fn infer_symbol_scale(entries: &[(&RecordBatch, &ChannelMap)], ink: ChartInk) -> Option<Scale> {
    enum SymbolColKind {
        Empty,
        Date,
        Number,
        Text,
    }

    let mut written_domain: Option<Vec<String>> = None;
    let mut written_range: Option<Vec<brightfield_spec::layout::Symbol>> = None;
    let mut filled: Option<bool> = None;
    let mut has_symbol_channel = false;
    let mut col_kind = SymbolColKind::Empty;
    let mut days = std::collections::BTreeSet::new();
    let mut numbers: Vec<f64> = Vec::new();
    let mut categories: Vec<String> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for (batch, cm) in entries {
        if written_domain.is_none() {
            written_domain = cm.symbol_domain().map(<[String]>::to_vec);
        }
        if written_range.is_none() {
            written_range = cm
                .symbol_range()
                .map(<[brightfield_spec::layout::Symbol]>::to_vec);
        }
        if filled.is_none() {
            filled = cm.symbol_filled();
        }
        let Some(col_name) = cm.get(Channel::Symbol) else {
            continue;
        };
        has_symbol_channel = true;
        if filled.is_none() {
            filled = Some(crate::mark::mark_is_filled(cm, ink));
        }
        let Ok(idx) = batch.schema().index_of(col_name) else {
            continue;
        };
        let col = batch.column(idx);
        match col.data_type() {
            DataType::Date32 => {
                if matches!(col_kind, SymbolColKind::Empty | SymbolColKind::Date) {
                    col_kind = SymbolColKind::Date;
                    if let Some(arr) = col.as_any().downcast_ref::<arrow::array::Date32Array>() {
                        days.extend(arr.iter().flatten());
                    }
                } else {
                    col_kind = SymbolColKind::Text;
                }
            }
            DataType::Utf8 | DataType::Boolean => {
                col_kind = SymbolColKind::Text;
            }
            _ => {
                if matches!(col_kind, SymbolColKind::Empty | SymbolColKind::Number) {
                    if let Some(vals) = crate::mark::column_as_f64(batch, col_name) {
                        col_kind = SymbolColKind::Number;
                        numbers.extend(
                            vals.into_iter()
                                .flatten()
                                .filter(|v| v.is_finite())
                                .map(|v| v + 0.0),
                        );
                    } else {
                        col_kind = SymbolColKind::Text;
                    }
                } else {
                    col_kind = SymbolColKind::Text;
                }
            }
        }
        if let Some(values) = crate::mark::distinct_categories(batch, col_name) {
            for value in values {
                if seen.insert(value.clone()) {
                    categories.push(value);
                }
            }
        }
    }

    if !has_symbol_channel && written_domain.is_none() {
        return None;
    }

    let filled = filled.unwrap_or(false);
    if entries.iter().any(|(_, cm)| cm.symbol_identity()) {
        let (categories, range) = categories
            .into_iter()
            .filter_map(|name| Symbol::from_wire(&name).map(|shape| (name, shape)))
            .unzip();
        return Some(Scale::Symbol {
            categories,
            range,
            filled,
            anchored_to_data: false,
        });
    }
    let anchored_to_data = written_domain.is_none();
    let categories = if let Some(domain) = written_domain {
        domain
    } else {
        match col_kind {
            SymbolColKind::Date => sorted_day_categories(days),
            SymbolColKind::Number => {
                numbers.sort_by(f64::total_cmp);
                numbers.dedup();
                numbers.into_iter().map(|v| v.to_string()).collect()
            }
            SymbolColKind::Empty | SymbolColKind::Text => {
                order_categories(&mut categories);
                categories
            }
        }
    };
    let range = written_range.unwrap_or_else(|| {
        if filled {
            brightfield_spec::layout::Symbol::FILLED.to_vec()
        } else {
            brightfield_spec::layout::Symbol::OUTLINED.to_vec()
        }
    });
    Some(Scale::Symbol {
        categories,
        range,
        filled,
        anchored_to_data,
    })
}

/// Infer scales from multiple (RecordBatch, ChannelMap) pairs with unioned domains.
///
/// For each channel that appears in any channel map, collects domain values from
/// all batches and produces a single scale spanning the combined range:
/// - Linear: min(all_mins), max(all_maxes)
/// - Band: set union of categories, preserving insertion order, then days in
///   time order and numbers in ascending order ahead of the rest, unless a
///   layer carries a lifted `sort:` on that channel
///   ([`ChannelMap::keeps_band_order`]), in which case its row order comes
///   first ahead of any unsorted layers' values. A number column takes a band
///   when any mark on the plot draws that channel as bands
///   ([`ChannelMap::wants_band`]), and the line beside a bar shares it
///   (`layers_on_one_number_band_merge_in_ascending_order_and_a_line_joins_the_band`).
/// - Colour: set union of categories, then [`order_categories`]
/// - Time: min(all_mins), max(all_maxes)
///
/// The existing `infer_scales()` is unchanged.
pub fn infer_scales_multi(
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
) -> ScaleSet {
    infer_scales_multi_in(entries, x_range, y_range, ChartInk::LIGHT)
}

/// [`infer_scales_multi`] on `ink`'s canvas — a colour scale takes that mode's
/// Harbour slots.
pub fn infer_scales_multi_in(
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
    ink: ChartInk,
) -> ScaleSet {
    // Collect all channels across all entries.
    let mut all_channels: Vec<Channel> = Vec::new();
    for (_, cm) in entries {
        for (ch, _) in cm.iter() {
            if !all_channels.contains(ch) {
                all_channels.push(*ch);
            }
        }
    }

    let mut set = ScaleSet::in_ink(ink);
    set.set_plot_frame((
        x_range.0.min(x_range.1),
        x_range.0.max(x_range.1),
        y_range.0.min(y_range.1),
        y_range.0.max(y_range.1),
    ));

    for channel in &all_channels {
        if matches!(*channel, Channel::R | Channel::Symbol) {
            continue;
        }
        let (range_start, range_end) = match channel {
            Channel::X | Channel::X1 | Channel::X2 => x_range,
            Channel::Y | Channel::Y1 | Channel::Y2 => y_range,
            _ => (0.0, 0.0),
        };
        // One mark that draws this channel as bands makes it a band for every
        // layer on the plot, as a bar's band scale is the line's beside it in
        // Plot; the line is then drawn through the band's centres.
        let band = entries.iter().any(|(_, cm)| cm.wants_band(*channel));

        // Collect per-batch scales for this channel and union them.
        let mut scales_for_channel: Vec<Scale> = Vec::new();
        for (batch, cm) in entries {
            if normalized_stack_value(cm, *channel) {
                continue;
            }
            if let Some(col_name) = cm.get(*channel) {
                let col_idx = match batch.schema().index_of(col_name) {
                    Ok(idx) => idx,
                    Err(_) => continue,
                };
                let col = batch.column(col_idx);
                if let Some(s) = infer_channel_scale(
                    col.as_ref(),
                    range_start,
                    range_end,
                    *channel,
                    ink,
                    band,
                    cm.keeps_band_order(*channel),
                ) {
                    scales_for_channel.push(s);
                }
            }
        }

        if let Some(mut merged) = union_scales(&scales_for_channel, range_start, range_end) {
            // Layers on one `DATE` axis each bring their own days, and the
            // union appends the unseen ones; layers carrying a lifted `sort:`
            // keep their query row order ahead of any unsorted layers' days
            // (which stay in time order), and any other column's categories
            // follow in the order the union found them.
            if let Scale::Band { categories, .. } = &mut merged {
                let mut ordered_days: Vec<i32> = Vec::new();
                let mut unsorted_days = std::collections::BTreeSet::new();
                for (batch, cm) in entries {
                    let Some(name) = cm.get(*channel) else {
                        continue;
                    };
                    let Ok(idx) = batch.schema().index_of(name) else {
                        continue;
                    };
                    if let Some(arr) = batch
                        .column(idx)
                        .as_any()
                        .downcast_ref::<arrow::array::Date32Array>()
                    {
                        if cm.keeps_band_order(*channel) {
                            ordered_days.extend(arr.iter().flatten());
                        } else {
                            unsorted_days.extend(arr.iter().flatten());
                        }
                    }
                }
                if !ordered_days.is_empty() || !unsorted_days.is_empty() {
                    ordered_days.extend(unsorted_days);
                    let dated = distinct_day_categories(ordered_days);
                    let rest: Vec<String> = categories
                        .iter()
                        .filter(|c| !dated.contains(c))
                        .cloned()
                        .collect();
                    *categories = dated.into_iter().chain(rest).collect();
                }
                // Layers on one band over numbers follow the same rule: layers
                // carrying a lifted `sort:` keep their query row order first,
                // and unsorted layers' numbers follow in ascending value order.
                let mut ordered_numbers: Vec<(f64, String)> = Vec::new();
                let mut unsorted_numbers: Vec<(f64, String)> = Vec::new();
                for (batch, cm) in entries.iter().filter(|_| band) {
                    let Some(name) = cm.get(*channel) else {
                        continue;
                    };
                    let Ok(idx) = batch.schema().index_of(name) else {
                        continue;
                    };
                    let nums = number_categories(batch.column(idx).as_ref());
                    if cm.keeps_band_order(*channel) {
                        ordered_numbers.extend(nums);
                    } else {
                        unsorted_numbers.extend(nums);
                    }
                }
                if !ordered_numbers.is_empty() || !unsorted_numbers.is_empty() {
                    unsorted_numbers.sort_by(|a, b| a.0.total_cmp(&b.0));
                    ordered_numbers.extend(unsorted_numbers);
                    // Every label a number was written with, the ones a
                    // second spelling of an earlier value lost included: none
                    // of them is a category of another kind.
                    let numbered: std::collections::HashSet<String> =
                        ordered_numbers.iter().map(|(_, l)| l.clone()).collect();
                    let ordered = row_order_number_categories(ordered_numbers);
                    let seen: std::collections::HashSet<&String> = numbered.iter().collect();
                    let rest: Vec<String> = categories
                        .iter()
                        .filter(|c| !seen.contains(c))
                        .cloned()
                        .collect();
                    *categories = ordered.into_iter().chain(rest).collect();
                }
            }
            // Every entry is a layer of ONE plot, so they share that plot's
            // attributes; the first channel map that binds this channel is
            // asked, which is the same map the domain came from.
            let kind = entries
                .iter()
                .find(|(_, cm)| cm.get(*channel).is_some())
                .map_or(ScaleType::Linear, |(_, cm)| cm.scale_type_for(*channel));
            set.insert(*channel, as_scale_type(merged, kind));
        }
    }

    insert_radius_scale(&mut set, entries);
    if let Some(symbol_scale) = infer_symbol_scale(entries, ink) {
        set.insert(Channel::Symbol, symbol_scale);
    }

    for (_, cm) in entries {
        extend_scales_with_literals(&mut set, cm.literals_iter(), x_range, y_range);
    }
    widen_by_mapped_geometry(&mut set, entries, x_range, y_range);
    widen_by_stacked_bars(&mut set, entries, x_range, y_range);
    project_positional_domains(&mut set, entries, x_range, y_range);
    set
}

/// Widen a cartesian plot's x and y by the extent, in degrees, of each `geo`
/// layer drawn in its scales ([`ChannelMap::draws_in_plot_scales`]) whose fill
/// reads data ([`ChannelMap::fill_reads_data`]), as the column pass above widens them by each
/// layer's rows. Such a layer is the map's subject; one with a constant fill or
/// none is the land behind the data and widens nothing.
///
/// Here rather than in the layer's `augment_scales` because this is where a
/// layer's rows reach the domain: before a pan or zoom is installed, and before
/// a `Domain: Fixed` pin is captured. An axis the plot writes `Fixed` for is
/// left to the other layers.
fn widen_by_mapped_geometry(
    set: &mut ScaleSet,
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    for (batch, cm) in entries {
        if !cm.draws_in_plot_scales() || !cm.fill_reads_data() {
            continue;
        }
        let Some((lon0, lon1, lat0, lat1)) =
            crate::mark::geo_projected_bbox(batch, crate::mark::Projection::Equirectangular)
        else {
            continue;
        };
        let fixed = cm.fixed_domains();
        if !fixed.x {
            merge_linear_scale(set, Channel::X, lon0, lon1, x_range);
        }
        if !fixed.y {
            merge_linear_scale(set, Channel::Y, lat0, lat1, y_range);
        }
    }
}

/// Whether `channel` is the value axis of a stacked bar (excluding waffles),
/// area, or unbinned `rectX`/`rectY` with `offset: normalize`, whose drawn
/// extent is `[0, 1]` rather than its raw column range.
fn normalized_stack_value(cm: &ChannelMap, channel: Channel) -> bool {
    matches!(
        cm.style().offset,
        Some(brightfield_spec::layout::MarkStackOffset::Normalize)
    ) && cm
        .bar_stack()
        .filter(|stack| !stack.whole)
        .or_else(|| cm.area_stack())
        .or_else(|| cm.rect_stack())
        .is_some_and(|stack| stack.value == channel)
}

/// Widen a bar's or a split area's value axis to the ends of its stacks. The column pass above
/// reads the rows one at a time, so it stops at the largest row, and a bar over
/// rows that share a category ends at their total.
///
/// Here, as [`widen_by_mapped_geometry`] is, so a pan, a zoom or a fixed domain
/// is applied over the widened axis.
fn widen_by_stacked_bars(
    set: &mut ScaleSet,
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    for (batch, cm) in entries {
        let Some(stack) = cm.bar_stack().or(cm.area_stack()) else {
            continue;
        };
        let Some((min, max)) = crate::mark::stacked_extent(batch, cm, set)
            .or_else(|| crate::mark::stacked_area_extent(batch, cm))
        else {
            continue;
        };
        let range = match stack.value {
            Channel::X => x_range,
            _ => y_range,
        };
        merge_cell_extent(set, stack.value, min, max, range);
    }
}

/// Replace the X/Y linear domains with the PROJECTED extent of the coordinates,
/// when the marks carry a map projection.
///
/// The column pass above reads `x`/`y` as plain numbers and leaves domains in
/// degrees of longitude and latitude. A projected mark does not draw at those
/// numbers — it draws at `Projection::project` of them — so its axes have to be
/// in the projection's planar units or the points land off the scale entirely.
/// Under Mercator a latitude of 64° is a `v` of 1.47, and a domain that spans
/// both is a plot with its marks crowded into one corner.
///
/// The domains are **replaced** rather than unioned with the degree-unit ones
/// for exactly that reason, and the union across `entries` happens here instead:
/// a point map's ghost and subset layers are two entries, and the extent that
/// has to reach the axes is the wider of the two, or the ghost is drawn outside
/// its own frame.
///
/// A mark the plot's projection leaves undrawable contributes no coordinates
/// here and is not drawn either (`crate::scene::render_entry`, held by
/// `a_mark_that_cannot_project_contributes_no_geometry`), so its degrees do not
/// widen an axis in planar units.
///
/// The plot's projection and the geographic extent of everything projected are
/// recorded on the set as they are computed — the graticule and the brush both
/// need them, and re-deriving either from one mark's batch is what made a
/// brushed point map draw a second graticule over its selection.
fn project_positional_domains(
    set: &mut ScaleSet,
    entries: &[(&RecordBatch, &ChannelMap)],
    x_range: (f64, f64),
    y_range: (f64, f64),
) {
    // From a mark that DRAWS through it, not from the plot naming one — held by
    // `the_scales_carry_a_projection_only_when_something_drew_through_it`. The
    // two differ for a plot whose positional marks cannot project: the plot
    // names a projection, no mark applied it, so the domains below stay in the
    // degrees column inference produced, and a scale set describing those as
    // planar units would have `axis_interval` unproject a raw degree.
    //
    // A `geo` layer drawn in a cartesian plot's scales is not such a mark: its
    // plate carrée is the identity in degrees, and the plot it sits on names no
    // projection, so its axes stay axes.
    let Some(projection) = entries
        .iter()
        .filter(|(_, cm)| !cm.draws_in_plot_scales())
        .find_map(|(_, cm)| cm.projection())
    else {
        return;
    };
    let (mut umin, mut umax) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut vmin, mut vmax) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut lon0, mut lon1) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut lat0, mut lat1) = (f64::INFINITY, f64::NEG_INFINITY);
    for (batch, cm) in entries {
        let Some(projection) = cm.projection() else {
            continue;
        };
        let (Some(lon_col), Some(lat_col)) = (cm.get(Channel::X), cm.get(Channel::Y)) else {
            continue;
        };
        let (Some(lons), Some(lats)) = (
            crate::mark::column_as_f64(batch, lon_col),
            crate::mark::column_as_f64(batch, lat_col),
        ) else {
            continue;
        };
        for (lon, lat) in lons.iter().zip(lats.iter()) {
            let (Some(lon), Some(lat)) = (lon, lat) else {
                continue;
            };
            let Some((u, v)) = projection.project(*lon, *lat) else {
                continue;
            };
            umin = umin.min(u);
            umax = umax.max(u);
            vmin = vmin.min(v);
            vmax = vmax.max(v);
            lon0 = lon0.min(*lon);
            lon1 = lon1.max(*lon);
            lat0 = lat0.min(*lat);
            lat1 = lat1.max(*lat);
        }
    }
    let extent = (lon0.is_finite() && lat0.is_finite())
        .then(|| crate::mark::GeoExtent::new(lon0, lon1, lat0, lat1));
    set.set_projection(projection, extent);
    if !(umin.is_finite() && umax.is_finite() && vmin.is_finite() && vmax.is_finite()) {
        return;
    }
    set.insert(
        Channel::X,
        Scale::Linear {
            domain_min: umin,
            domain_max: umax,
            range_start: x_range.0,
            range_end: x_range.1,
            tuning: crate::scale::Tuning::PLAIN,
        },
    );
    set.insert(
        Channel::Y,
        Scale::Linear {
            domain_min: vmin,
            domain_max: vmax,
            range_start: y_range.0,
            range_end: y_range.1,
            tuning: crate::scale::Tuning::PLAIN,
        },
    );
}

/// Union a list of scales of the same type into a single scale.
pub(crate) fn union_scales(scales: &[Scale], range_start: f64, range_end: f64) -> Option<Scale> {
    if scales.is_empty() {
        return None;
    }

    match &scales[0] {
        // The transform is applied per value at map time, so the widest pair of
        // data ends is the union on any scale over numbers, and the union keeps
        // the first one's transform.
        first @ (Scale::Linear { .. }
        | Scale::Log { .. }
        | Scale::Symlog { .. }
        | Scale::Pow { .. }) => {
            let kind = first.number_type();
            let (min, max) = scales
                .iter()
                .filter(|s| s.number_type() == kind)
                .filter_map(Scale::number_domain)
                .fold(
                    (f64::INFINITY, f64::NEG_INFINITY),
                    |(min, max), (lo, hi)| {
                        (
                            if lo < min { lo } else { min },
                            if hi > max { hi } else { max },
                        )
                    },
                );
            (!min.is_infinite()).then(|| {
                first
                    .with_number_domain(min, max)
                    .with_range(range_start, range_end)
            })
        }
        Scale::Band {
            padding, spacing, ..
        } => {
            let (padding, spacing) = (*padding, *spacing);
            let mut categories: Vec<String> = Vec::new();
            for s in scales {
                if let Scale::Band {
                    categories: cats, ..
                } = s
                {
                    for cat in cats {
                        if !categories.contains(cat) {
                            categories.push(cat.clone());
                        }
                    }
                }
            }
            Some(Scale::Band {
                categories,
                range_start,
                range_end,
                padding,
                spacing,
            })
        }
        Scale::Colour { palette, .. } => {
            let palette = palette.clone();
            let mut categories: Vec<String> = Vec::new();
            for s in scales {
                if let Scale::Colour {
                    categories: cats, ..
                } = s
                {
                    for cat in cats {
                        if !categories.contains(cat) {
                            categories.push(cat.clone());
                        }
                    }
                }
            }
            // The union of two ordered lists is not ordered, so the rule is
            // re-applied to the merged set rather than inherited from the parts.
            order_categories(&mut categories);
            Some(Scale::Colour {
                categories,
                palette,
            })
        }
        Scale::Time { tuning, .. } => {
            let mut min = i64::MAX;
            let mut max = i64::MIN;
            for s in scales {
                if let Scale::Time {
                    domain_min_us,
                    domain_max_us,
                    ..
                } = s
                {
                    if *domain_min_us < min {
                        min = *domain_min_us;
                    }
                    if *domain_max_us > max {
                        max = *domain_max_us;
                    }
                }
            }
            if min == i64::MAX {
                None
            } else {
                Some(Scale::Time {
                    domain_min_us: min,
                    domain_max_us: max,
                    range_start,
                    range_end,
                    tuning: *tuning,
                })
            }
        }
        Scale::Sequential { stops, .. } => {
            // Union the ramp extents by min-of-mins / max-of-maxes, keeping the
            // first scale's stops (co-rendered rasters share one scheme).
            let stops = stops.clone();
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for s in scales {
                if let Scale::Sequential {
                    domain_min,
                    domain_max,
                    ..
                } = s
                {
                    if *domain_min < min {
                        min = *domain_min;
                    }
                    if *domain_max > max {
                        max = *domain_max;
                    }
                }
            }
            if min.is_infinite() {
                None
            } else {
                Some(Scale::Sequential {
                    domain_min: min,
                    domain_max: max,
                    stops,
                })
            }
        }
        // The first ramp's pivot and stops, widened about that pivot by the rest.
        Scale::Diverging { .. } => Some(
            scales[1..]
                .iter()
                .fold(scales[0].clone(), |acc, s| anchor_scale(&acc, s)),
        ),
        // A stepped scale is cut from the ramp the marks built, after their scales
        // are united ([`apply_colour_override`]), so the list does not hold one;
        // were one there, the first stands. A log or quantile ramp is built by
        // the marks themselves ([`Scale::log_widened_over`],
        // [`Scale::quantile_over`]), so the list does not hold one either.
        Scale::Quantized { .. }
        | Scale::Quantile { .. }
        | Scale::LogSequential { .. }
        | Scale::Ramp(_)
        | Scale::Sqrt { .. }
        | Scale::Symbol { .. } => Some(scales[0].clone()),
    }
}

/// The kind of a positional axis, classified from its bound columns' Arrow
/// types WITHOUT building scales — a datatype peek mirroring the private
/// `infer_column_scale`'s arms. Used to decide the default axis inset
/// (axis-inset round) before ranges are fed to scale inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisClass {
    /// A linear or time scale (numeric / timestamp column). Gets the default
    /// inset on non-zero-baseline ends.
    Continuous,
    /// A band scale (`Utf8` column). Gets no default inset (band `padding`
    /// already owns categorical edge spacing); explicit insets still apply.
    Band,
}

/// Classify a positional axis (the `X`/`X1`/`X2` or `Y`/`Y1`/`Y2` family) as
/// continuous or band by peeking the bound columns' Arrow `DataType` across all
/// mark entries — no value scan, no scale built. `Continuous` wins over `Band`
/// if any mark binds a numeric/time column to the axis (a mixed axis is
/// continuous). Returns `None` when no mark binds a column to the axis: an
/// augment-only axis (regression/1-D density perpendicular) or an absent one —
/// no default inset is applied there (conservative: never floats a baseline we
/// can't see).
pub fn positional_axis_class(
    entries: &[(&RecordBatch, &ChannelMap)],
    axis: Channel,
) -> Option<AxisClass> {
    let family: &[Channel] = match axis {
        Channel::X => &[Channel::X, Channel::X1, Channel::X2],
        Channel::Y => &[Channel::Y, Channel::Y1, Channel::Y2],
        _ => return None,
    };
    let mut saw_continuous = false;
    let mut saw_band = false;
    // A date or number column on an axis a bar or a cell bands is a band, as
    // `infer_scales_multi_in` draws it; otherwise a date runs continuous on a
    // time scale, as a timestamp does.
    let wants_band = entries.iter().any(|(_, cm)| cm.wants_band(axis));
    for (batch, cm) in entries {
        for ch in family {
            let Some(col_name) = cm.get(*ch) else {
                continue;
            };
            let Ok(idx) = batch.schema().index_of(col_name) else {
                continue;
            };
            match batch.column(idx).data_type() {
                DataType::Utf8 | DataType::Boolean => saw_band = true,
                DataType::Date32 if wants_band && *ch == axis => saw_band = true,
                DataType::Float64
                | DataType::Float32
                | DataType::Decimal128(..)
                | DataType::Int64
                | DataType::Int32
                | DataType::Int16
                | DataType::Int8
                | DataType::UInt64
                | DataType::UInt32
                | DataType::UInt16
                | DataType::UInt8
                    if wants_band && *ch == axis =>
                {
                    saw_band = true;
                }
                DataType::Float64
                | DataType::Decimal128(..)
                | DataType::Int64
                | DataType::Int32
                | DataType::Int16
                | DataType::Date32
                | DataType::Timestamp(TimeUnit::Microsecond, _) => saw_continuous = true,
                _ => {}
            }
        }
    }
    if saw_continuous {
        Some(AxisClass::Continuous)
    } else if saw_band {
        Some(AxisClass::Band)
    } else {
        None
    }
}

/// `10^n` for the scales 0 to 38 a `DECIMAL` can carry, each written as a
/// literal so it is the correctly rounded double rather than a product of
/// roundings.
const POW10: [f64; 39] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22, 1e23, 1e24, 1e25, 1e26, 1e27, 1e28, 1e29, 1e30, 1e31, 1e32,
    1e33, 1e34, 1e35, 1e36, 1e37, 1e38,
];

/// One `DECIMAL` cell — its unscaled integer and its scale — as the `DOUBLE`
/// DuckDB casts it to.
///
/// DuckDB's own cast, which is what the engine's facts query measures a
/// column through: an unscaled value a double holds exactly is divided by
/// `10^scale` once; a wider one converts its integer and fractional parts
/// apart, so the quotient is not rounded twice.
pub(crate) fn decimal128_as_f64(unscaled: i128, scale: i8) -> f64 {
    let pow = POW10[usize::from(scale.unsigned_abs()).min(POW10.len() - 1)];
    if scale <= 0 {
        return unscaled as f64 * pow;
    }
    const EXACT: i128 = 1 << 53;
    if (-EXACT..=EXACT).contains(&unscaled) {
        return unscaled as f64 / pow;
    }
    let whole = 10i128.pow(u32::from(scale.unsigned_abs()).min(38));
    (unscaled / whole) as f64 + (unscaled % whole) as f64 / pow
}

/// A `Decimal128` column's values as `f64`, null for null — the arm
/// `infer_column_scale` and both `column_as_f64` readers share.
///
/// DuckDB hands a `DECIMAL(p, s)` column over as Arrow `Decimal128`, and a SQL
/// step makes one whenever it multiplies by a literal (`x * 10.0`). A reader
/// without this arm skips the column, and the plot draws nothing for a column
/// the engine has already measured.
pub(crate) fn decimal_column_as_f64(col: &dyn Array) -> Option<Vec<Option<f64>>> {
    let arr = col.as_any().downcast_ref::<Decimal128Array>()?;
    let scale = arr.scale();
    Some(
        (0..arr.len())
            .map(|i| (!arr.is_null(i)).then(|| decimal128_as_f64(arr.value(i), scale)))
            .collect(),
    )
}

/// A `DECIMAL(18, 2)` column `d` beside its `DOUBLE` twin `f`, row for row:
/// a fraction, a negative, a null, a three-digit whole and a half. Each f64
/// reader's `Decimal128` arm is pinned by reading `d` and `f` and requiring
/// the same answer from both.
#[cfg(test)]
pub(crate) fn decimal_twin_batch() -> RecordBatch {
    use arrow::datatypes::{Field, Schema};
    use std::sync::Arc;
    let unscaled = [Some(1234_i128), Some(-50), None, Some(99_999), Some(250)];
    let double = [Some(12.34), Some(-0.5), None, Some(999.99), Some(2.5)];
    let schema = Arc::new(Schema::new(vec![
        Field::new("d", DataType::Decimal128(18, 2), true),
        Field::new("f", DataType::Float64, true),
    ]));
    RecordBatch::try_new(
        schema,
        vec![
            Arc::new(
                Decimal128Array::from(unscaled.to_vec())
                    .with_precision_and_scale(18, 2)
                    .unwrap(),
            ),
            Arc::new(Float64Array::from(double.to_vec())),
        ],
    )
    .unwrap()
}

/// [`infer_column_scale`], or, when `band` is set and the column holds dates
/// or numbers, a band over its distinct values: in ascending order unless
/// `keep_band_order` is set (a lifted `sort:`), which keeps the column's
/// first-seen row order.
///
/// `band` is [`ChannelMap::wants_band`]: a bar's band axis or a cell's axes,
/// where Observable Plot takes a date or number column's values as ordinal
/// categories rather than as positions on a continuous axis. An unsorted date
/// band is sorted by day number and named by its ISO spelling; each number
/// category is named as `crate::mark::column_as_labels` writes the number, so
/// `3` and not `3.0`, and the marks look their rows up by the same spelling. A
/// timestamp keeps its time scale.
fn infer_channel_scale(
    col: &dyn Array,
    range_start: f64,
    range_end: f64,
    channel: Channel,
    ink: ChartInk,
    band: bool,
    keep_band_order: bool,
) -> Option<Scale> {
    if band && !matches!(col.data_type(), DataType::Timestamp(..)) {
        if let DataType::Date32 = col.data_type() {
            let arr = col.as_any().downcast_ref::<arrow::array::Date32Array>()?;
            // Unsorted date bands sort by day number rather than by spelling:
            // an ISO string sorts in time order only for years 0000 to 9999.
            let categories = if keep_band_order {
                distinct_day_categories(arr.iter().flatten().collect())
            } else {
                sorted_day_categories(arr.iter().flatten().collect())
            };
            return Some(Scale::Band {
                categories,
                range_start,
                range_end,
                padding: 0.1,
                spacing: None,
            });
        }
        let numbers = number_categories(col);
        if !numbers.is_empty() {
            let categories = if keep_band_order {
                row_order_number_categories(numbers)
            } else {
                sorted_number_categories(numbers)
            };
            return Some(Scale::Band {
                categories,
                range_start,
                range_end,
                padding: 0.1,
                spacing: None,
            });
        }
    }
    infer_column_scale(col, range_start, range_end, channel, ink)
}

/// Each finite number in `col` with its label, or nothing for a column that
/// holds no numbers (strings, days, timestamps).
fn number_categories(col: &dyn Array) -> Vec<(f64, String)> {
    if matches!(col.data_type(), DataType::Timestamp(..) | DataType::Date32) {
        return Vec::new();
    }
    let (Some(values), Some(labels)) = (
        crate::mark::array_as_f64(col),
        crate::mark::number_labels(col),
    ) else {
        return Vec::new();
    };
    values
        .into_iter()
        .zip(labels)
        .filter_map(|(v, l)| Some((v.filter(|v| v.is_finite())?, l?)))
        .collect()
}

/// The labels of `numbers` in first-seen row order, one per distinct numeric
/// value: where two labels name one value (an `INTEGER` 3 and a `DECIMAL` 3.0,
/// `-0.0` and `0.0`), the first met names its band, and the marks find that
/// band by value (`crate::mark` reads a number band through
/// `band_categories_by_value`), so two layers land in the one slot.
fn row_order_number_categories(numbers: Vec<(f64, String)>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out: Vec<String> = Vec::new();
    for (value, label) in numbers {
        let key = if value == 0.0 {
            0.0_f64.to_bits()
        } else {
            value.to_bits()
        };
        if seen.insert(key) {
            out.push(label);
        }
    }
    out
}

/// The labels of `numbers` in ascending order of value, one per value: where
/// two labels name one value (an `INTEGER` 3 and a `DECIMAL` 3.0, a `3.50` and
/// a `3.5`), the first met names its band, and the marks find that band by the
/// value (`crate::mark` reads a number band through
/// `band_categories_by_value`), so two layers land in the one slot
/// (`layers_at_two_number_types_share_one_band_per_value`).
fn sorted_number_categories(mut numbers: Vec<(f64, String)>) -> Vec<String> {
    numbers.sort_by(|a, b| a.0.total_cmp(&b.0));
    row_order_number_categories(numbers)
}

fn infer_column_scale(
    col: &dyn Array,
    range_start: f64,
    range_end: f64,
    channel: Channel,
    ink: ChartInk,
) -> Option<Scale> {
    match col.data_type() {
        DataType::Float64 => {
            let arr = col.as_any().downcast_ref::<Float64Array>()?;
            let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min.is_infinite() {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min,
                domain_max: max,
                range_start,
                range_end,
                tuning: crate::scale::Tuning::PLAIN,
            })
        }
        // Read as the `DOUBLE` it casts to, so the domain is the one the
        // engine's facts query measured the column at.
        DataType::Decimal128(..) => {
            let vals = decimal_column_as_f64(col)?;
            let (min, max) = vals
                .iter()
                .flatten()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
                    (lo.min(v), hi.max(v))
                });
            if min.is_infinite() {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min,
                domain_max: max,
                range_start,
                range_end,
                tuning: crate::scale::Tuning::PLAIN,
            })
        }
        DataType::Int64 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Int64Array>()?;
            let (mut min, mut max) = (i64::MAX, i64::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i64::MAX {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min as f64,
                domain_max: max as f64,
                range_start,
                range_end,
                tuning: crate::scale::Tuning::PLAIN,
            })
        }
        DataType::Int32 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Int32Array>()?;
            let (mut min, mut max) = (i32::MAX, i32::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i32::MAX {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min as f64,
                domain_max: max as f64,
                range_start,
                range_end,
                tuning: crate::scale::Tuning::PLAIN,
            })
        }
        DataType::Int16 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Int16Array>()?;
            let (mut min, mut max) = (i16::MAX, i16::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i16::MAX {
                return None;
            }
            Some(Scale::Linear {
                domain_min: min as f64,
                domain_max: max as f64,
                range_start,
                range_end,
                tuning: crate::scale::Tuning::PLAIN,
            })
        }
        // A `DATE` column draws on a continuous time scale under dot, line,
        // area and other non-banding marks, as a `TIMESTAMP` does and as Mosaic
        // and Plot draw it: each day sits at its UTC midnight in microseconds
        // so irregular dates keep their real intervals. Bars and cells keep a
        // band of days through [`infer_channel_scale`].
        DataType::Date32 => {
            let arr = col.as_any().downcast_ref::<arrow::array::Date32Array>()?;
            let (mut min, mut max) = (i64::MAX, i64::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let Some(v) = date32_to_micros(arr.value(i)) else {
                        continue;
                    };
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i64::MAX {
                return None;
            }
            Some(Scale::Time {
                domain_min_us: min,
                domain_max_us: max,
                range_start,
                range_end,
                tuning: crate::scale::Tuning::PLAIN,
            })
        }
        DataType::Utf8 => {
            let arr = col.as_any().downcast_ref::<StringArray>().unwrap();
            let mut categories = Vec::new();
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i).to_string();
                    if !categories.contains(&v) {
                        categories.push(v);
                    }
                }
            }
            if matches!(channel, Channel::Fill | Channel::Stroke) {
                order_categories(&mut categories);
                Some(Scale::Colour {
                    palette: ink.categorical.to_vec(),
                    categories,
                })
            } else {
                Some(Scale::Band {
                    categories,
                    range_start,
                    range_end,
                    padding: 0.1,
                    spacing: None,
                })
            }
        }
        // A boolean is two categories, `true` and `false`. On a colour channel
        // a line or a mark split by it wears one ink per value. On a
        // positional channel it is a band of the two, in the order the rows
        // give them, as a text column's is, so a bar over a true/false column
        // has a band to stand on.
        DataType::Boolean => {
            let arr = col.as_any().downcast_ref::<arrow::array::BooleanArray>()?;
            let mut categories: Vec<String> = Vec::new();
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i).to_string();
                    if !categories.contains(&v) {
                        categories.push(v);
                    }
                }
            }
            if matches!(channel, Channel::Fill | Channel::Stroke) {
                order_categories(&mut categories);
                Some(Scale::Colour {
                    palette: ink.categorical.to_vec(),
                    categories,
                })
            } else {
                Some(Scale::Band {
                    categories,
                    range_start,
                    range_end,
                    padding: 0.1,
                    spacing: None,
                })
            }
        }
        DataType::Timestamp(TimeUnit::Microsecond, _) => {
            let arr = col.as_any().downcast_ref::<TimestampMicrosecondArray>()?;
            let (mut min, mut max) = (i64::MAX, i64::MIN);
            for i in 0..arr.len() {
                if !arr.is_null(i) {
                    let v = arr.value(i);
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
            if min == i64::MAX {
                return None;
            }
            Some(Scale::Time {
                domain_min_us: min,
                domain_max_us: max,
                range_start,
                range_end,
                tuning: crate::scale::Tuning::PLAIN,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Array, Float64Array, StringArray, TimestampMicrosecondArray};
    use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
    use arrow::record_batch::RecordBatch;

    use crate::channel::{Channel, ChannelMap};
    use crate::ink::ChartInk;

    use super::super::{date32_to_micros, Scale, ScaleSet};
    use super::{
        decimal128_as_f64, decimal_twin_batch, infer_column_scale, infer_scales,
        infer_scales_multi, merge_cell_extent, merge_linear_scale, positional_axis_class,
        union_scales, AxisClass,
    };

    fn make_numeric_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 2.0, 3.0])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap()
    }

    fn make_categorical_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("category", DataType::Utf8, false),
            Field::new("value", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec!["a", "b", "c"])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 30.0])),
            ],
        )
        .unwrap()
    }

    fn make_time_batch() -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new(
                "ts",
                DataType::Timestamp(TimeUnit::Microsecond, None),
                false,
            ),
            Field::new("value", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(TimestampMicrosecondArray::from(vec![
                    1_000_000, 2_000_000, 3_000_000, 4_000_000,
                ])),
                Arc::new(Float64Array::from(vec![10.0, 20.0, 15.0, 25.0])),
            ],
        )
        .unwrap()
    }

    /// A true/false column on a positional channel is a band of its two
    /// values, in the order the rows give them, and its axis is classed a band.
    #[test]
    fn a_boolean_column_bands_on_a_positional_channel() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("survived", DataType::Boolean, true),
            Field::new("count", DataType::Float64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow::array::BooleanArray::from(vec![
                    Some(false),
                    Some(true),
                    None,
                ])),
                Arc::new(Float64Array::from(vec![549.0, 342.0, 1.0])),
            ],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "count".to_string());
        cm.insert(Channel::Y, "survived".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));
        match scales.get(Channel::Y) {
            Some(Scale::Band { categories, .. }) => {
                assert_eq!(categories, &["false".to_string(), "true".to_string()]);
            }
            other => panic!("a boolean y should band, and got {other:?}"),
        }
        assert_eq!(
            positional_axis_class(&[(&batch, &cm)], Channel::Y),
            Some(AxisClass::Band)
        );
    }

    #[test]
    fn infer_linear_scales() {
        let batch = make_numeric_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));

        let x = scales.get(Channel::X).expect("x scale should exist");
        match x {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => {
                assert!((domain_min - 1.0).abs() < f64::EPSILON);
                assert!((domain_max - 3.0).abs() < f64::EPSILON);
            }
            other => panic!("expected Linear scale for x, got: {other:?}"),
        }

        let y = scales.get(Channel::Y).expect("y scale should exist");
        match y {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => {
                assert!((domain_min - 10.0).abs() < f64::EPSILON);
                assert!((domain_max - 30.0).abs() < f64::EPSILON);
            }
            other => panic!("expected Linear scale for y, got: {other:?}"),
        }
    }

    #[test]
    fn infer_band_scale() {
        let batch = make_categorical_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "category".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));

        let x = scales.get(Channel::X).expect("x scale should exist");
        match x {
            Scale::Band { categories, .. } => {
                assert_eq!(categories, &["a", "b", "c"]);
            }
            other => panic!("expected Band scale for x, got: {other:?}"),
        }
    }

    #[test]
    fn infer_time_scale() {
        let batch = make_time_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "ts".to_string());
        cm.insert(Channel::Y, "value".to_string());

        let scales = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));

        let x = scales.get(Channel::X).expect("x scale should exist");
        match x {
            Scale::Time {
                domain_min_us,
                domain_max_us,
                ..
            } => {
                assert_eq!(*domain_min_us, 1_000_000);
                assert_eq!(*domain_max_us, 4_000_000);
            }
            other => panic!("expected Time scale for x, got: {other:?}"),
        }
    }

    fn date_batch(days: Vec<i32>) -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("d", DataType::Date32, false),
            Field::new("v", DataType::Float64, false),
        ]));
        let n = days.len();
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow::array::Date32Array::from(days)),
                Arc::new(Float64Array::from(vec![1.0; n])),
            ],
        )
        .unwrap()
    }

    #[test]
    fn two_layers_on_one_date_axis_merge_in_time_order() {
        // Overlapping, offset ranges on a banded date axis (bar/cell):
        // appending the unseen days would give 19031, 19060, 19000, 19090.
        let a = date_batch(vec![19060, 19031]);
        let b = date_batch(vec![19090, 19000, 19031]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "d".to_string());
        cm.insert(Channel::Y, "v".to_string());
        cm.set_wants_band(Channel::X);
        let scales = infer_scales_multi(&[(&a, &cm), (&b, &cm)], (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("a banded DATE axis is a band");
        };
        assert_eq!(
            categories,
            &["2022-01-08", "2022-02-08", "2022-03-09", "2022-04-08"]
        );
    }

    #[test]
    fn a_date_column_without_wants_band_infers_a_time_scale_and_unions_across_layers() {
        let a = date_batch(vec![19060, 19031]);
        let b = date_batch(vec![19090, 19000]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "d".to_string());
        cm.insert(Channel::Y, "v".to_string());

        let single = infer_scales(&a, &cm, (0.0, 100.0), (0.0, 100.0));
        assert!(
            matches!(
                single.get(Channel::X),
                Some(Scale::Time {
                    domain_min_us,
                    domain_max_us,
                    ..
                }) if *domain_min_us == date32_to_micros(19031).unwrap()
                    && *domain_max_us == date32_to_micros(19060).unwrap()
            ),
            "got {:?}",
            single.get(Channel::X)
        );
        assert_eq!(
            positional_axis_class(&[(&a, &cm)], Channel::X),
            Some(AxisClass::Continuous)
        );

        let multi = infer_scales_multi(&[(&a, &cm), (&b, &cm)], (0.0, 100.0), (0.0, 100.0));
        assert!(
            matches!(
                multi.get(Channel::X),
                Some(Scale::Time {
                    domain_min_us,
                    domain_max_us,
                    ..
                }) if *domain_min_us == date32_to_micros(19000).unwrap()
                    && *domain_max_us == date32_to_micros(19090).unwrap()
            ),
            "got {:?}",
            multi.get(Channel::X)
        );

        // Beside a banding mark (bar/cell), the shared axis stays a band in time order.
        let mut bar_cm = cm.clone();
        bar_cm.set_wants_band(Channel::X);
        assert_eq!(
            positional_axis_class(&[(&a, &bar_cm), (&b, &cm)], Channel::X),
            Some(AxisClass::Band)
        );
        let shared = infer_scales_multi(&[(&a, &bar_cm), (&b, &cm)], (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = shared.get(Channel::X) else {
            panic!("a bar beside a line keeps x a band");
        };
        assert_eq!(
            categories,
            &["2022-01-08", "2022-02-08", "2022-03-09", "2022-04-08"]
        );
    }

    fn month_batch(months: Vec<i32>) -> RecordBatch {
        let schema = Arc::new(Schema::new(vec![
            Field::new("m", DataType::Int32, false),
            Field::new("v", DataType::Float64, false),
        ]));
        let n = months.len();
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow::array::Int32Array::from(months)),
                Arc::new(Float64Array::from(vec![1.0; n])),
            ],
        )
        .unwrap()
    }

    fn banded_x() -> ChannelMap {
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "m".to_string());
        cm.insert(Channel::Y, "v".to_string());
        cm.set_wants_band(Channel::X);
        cm
    }

    #[test]
    fn a_number_column_a_bar_bands_is_a_band_in_ascending_order() {
        let batch = month_batch(vec![7, 1, 12, 3, 10, 5, 2, 11, 4, 9, 6, 8, 3]);
        let scales = infer_scales(&batch, &banded_x(), (0.0, 120.0), (100.0, 0.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!(
                "a bar's x over months is a band: {:?}",
                scales.get(Channel::X)
            );
        };
        let wanted: Vec<String> = (1..=12).map(|m| m.to_string()).collect();
        assert_eq!(categories, &wanted);
        assert!(
            matches!(scales.get(Channel::Y), Some(Scale::Linear { .. })),
            "the value axis stays continuous"
        );
    }

    #[test]
    fn a_number_column_no_mark_bands_stays_linear() {
        let batch = month_batch(vec![3, 1, 2]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "m".to_string());
        cm.insert(Channel::Y, "v".to_string());
        let scales = infer_scales(&batch, &cm, (0.0, 120.0), (100.0, 0.0));
        assert!(matches!(scales.get(Channel::X), Some(Scale::Linear { .. })));
    }

    #[test]
    fn a_band_over_fractions_names_each_as_it_reads_and_orders_by_value() {
        let schema = Arc::new(Schema::new(vec![Field::new("m", DataType::Float64, false)]));
        let batch = RecordBatch::try_new(
            schema,
            vec![Arc::new(Float64Array::from(vec![10.0, 2.5, -1.0, 2.0]))],
        )
        .unwrap();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "m".to_string());
        cm.set_wants_band(Channel::X);
        let scales = infer_scales(&batch, &cm, (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("a band");
        };
        assert_eq!(categories, &["-1", "2", "2.5", "10"]);
    }

    #[test]
    fn layers_on_one_number_band_merge_in_ascending_order_and_a_line_joins_the_band() {
        // The bar brings 5, 1 and 9; the line beside it 3 and 7. Appending the
        // line's unseen values would give 1, 5, 9, 3, 7.
        let bars = month_batch(vec![5, 1, 9]);
        let line = month_batch(vec![7, 3]);
        let mut line_cm = ChannelMap::new();
        line_cm.insert(Channel::X, "m".to_string());
        line_cm.insert(Channel::Y, "v".to_string());
        let scales = infer_scales_multi(
            &[(&bars, &banded_x()), (&line, &line_cm)],
            (0.0, 100.0),
            (100.0, 0.0),
        );
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("one mark bands x, so x is a band for both");
        };
        assert_eq!(categories, &["1", "3", "5", "7", "9"]);
        // Whichever layer comes first.
        let scales = infer_scales_multi(
            &[(&line, &line_cm), (&bars, &banded_x())],
            (0.0, 100.0),
            (100.0, 0.0),
        );
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("the band does not depend on layer order");
        };
        assert_eq!(categories, &["1", "3", "5", "7", "9"]);
    }

    #[test]
    fn a_date_band_sorts_by_day_not_by_spelling() {
        // Two orders text gets wrong. Year 10000 spells "+10000-01-01", and
        // `+` sorts before every digit and `-`, so by text it would come
        // first. Of two years before year 0, the earlier has the larger
        // number after its `-` ("-0069" against "-0056"), so by text it would
        // come second.
        let a = date_batch(vec![2_932_897, -740_000, 19_000, -745_000, -719_000]);
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "d".to_string());
        cm.set_wants_band(Channel::X);
        let scales = infer_scales(&a, &cm, (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("a banded DATE axis is a band");
        };
        assert_eq!(categories.len(), 5);
        assert!(
            categories[0].starts_with('-') && categories[1].starts_with('-'),
            "{categories:?}"
        );
        assert!(
            categories[0] > categories[1],
            "the earlier year first: {categories:?}"
        );
        assert_eq!(categories[3], "2022-01-08");
        assert_eq!(categories[4], "+10000-01-01", "{categories:?}");
    }

    #[test]
    fn ranked_bars_over_bigint_category_keep_query_row_order() {
        use brightfield_spec::ast::{AggregateFunc, Mark, SpecValue, ValueOrParamRef};
        use brightfield_spec::vocab::{ImplStatus, MarkKind};

        // Rows in descending count order: 1000 (count 4), 500 (count 3),
        // 999 (count 2), 2024 (count 1). Value order would be 500, 999, 1000, 2024.
        let schema = Arc::new(Schema::new(vec![
            Field::new("code", DataType::Int64, false),
            Field::new("__bf_count", DataType::Int64, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow::array::Int64Array::from(vec![
                    1000_i64, 500, 999, 2024,
                ])),
                Arc::new(arrow::array::Int64Array::from(vec![4_i64, 3, 2, 1])),
            ],
        )
        .unwrap();

        let mut options = indexmap::IndexMap::new();
        options.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }),
        );
        options.insert(
            "y".to_string(),
            ValueOrParamRef::Value(SpecValue::String("code".to_string())),
        );
        let unsorted_mark = Mark {
            kind: MarkKind::BarX,
            status: ImplStatus::Implemented,
            data: None,
            options: options.clone(),
        };
        let unsorted_cm = ChannelMap::from_mark(&unsorted_mark);

        options.insert(
            "sort".to_string(),
            ValueOrParamRef::Value(SpecValue::Sort {
                channel: "y".to_string(),
                by: "x".to_string(),
                descending: true,
                limit: None,
            }),
        );
        let sorted_mark = Mark {
            kind: MarkKind::BarX,
            status: ImplStatus::Implemented,
            data: None,
            options,
        };
        let sorted_cm = ChannelMap::from_mark(&sorted_mark);

        // Unsorted control draws in ascending numeric value order.
        let unsorted_single = infer_scales(&batch, &unsorted_cm, (0.0, 200.0), (200.0, 0.0));
        let Some(Scale::Band { categories, .. }) = unsorted_single.get(Channel::Y) else {
            panic!("unsorted barX y is a band");
        };
        assert_eq!(categories, &["500", "999", "1000", "2024"]);

        let unsorted_multi =
            infer_scales_multi(&[(&batch, &unsorted_cm)], (0.0, 200.0), (200.0, 0.0));
        let Some(Scale::Band { categories, .. }) = unsorted_multi.get(Channel::Y) else {
            panic!("unsorted multi barX y is a band");
        };
        assert_eq!(categories, &["500", "999", "1000", "2024"]);

        // With lifted `sort: { y: -x }`, both single and multi inference keep row order.
        let sorted_single = infer_scales(&batch, &sorted_cm, (0.0, 200.0), (200.0, 0.0));
        let Some(Scale::Band { categories, .. }) = sorted_single.get(Channel::Y) else {
            panic!("sorted barX y is a band");
        };
        assert_eq!(categories, &["1000", "500", "999", "2024"]);

        let sorted_multi = infer_scales_multi(&[(&batch, &sorted_cm)], (0.0, 200.0), (200.0, 0.0));
        let Some(Scale::Band { categories, .. }) = sorted_multi.get(Channel::Y) else {
            panic!("sorted multi barX y is a band");
        };
        assert_eq!(categories, &["1000", "500", "999", "2024"]);
    }

    #[test]
    fn sorted_number_and_date_bands_keep_row_order_and_deduplicate_across_layers() {
        // Double band with duplicate values (including -0.0 and 0.0) keeps first-seen row order.
        let floats = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("m", DataType::Float64, false)])),
            vec![Arc::new(Float64Array::from(vec![
                10.0, -0.0, 2.5, 0.0, 10.0, -1.0,
            ]))],
        )
        .unwrap();
        let mut sorted_cm = ChannelMap::new();
        sorted_cm.insert(Channel::X, "m".to_string());
        sorted_cm.set_keeps_band_order(Channel::X);
        let scales = infer_scales(&floats, &sorted_cm, (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = scales.get(Channel::X) else {
            panic!("sorted double band");
        };
        assert_eq!(categories, &["10", "0", "2.5", "-1"]);

        // Multi-layer merge: sorted bar over Int64 + unsorted layer over Decimal128.
        // Regardless of layer order, the sorted bar's row order comes first, equal
        // values (`3` and `3.0`) share one slot, and unseen values follow ascending.
        let bars = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("m", DataType::Int64, false)])),
            vec![Arc::new(arrow::array::Int64Array::from(vec![30_i64, 3]))],
        )
        .unwrap();
        let overlay = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new(
                "m",
                DataType::Decimal128(4, 1),
                false,
            )])),
            vec![Arc::new(
                arrow::array::Decimal128Array::from(vec![200_i128, 30, 50])
                    .with_precision_and_scale(4, 1)
                    .unwrap(),
            )],
        )
        .unwrap();
        let mut bar_cm = ChannelMap::new();
        bar_cm.insert(Channel::X, "m".to_string());
        bar_cm.set_keeps_band_order(Channel::X);
        let mut overlay_cm = ChannelMap::new();
        overlay_cm.insert(Channel::X, "m".to_string());

        for entries in [
            [(&bars, &bar_cm), (&overlay, &overlay_cm)],
            [(&overlay, &overlay_cm), (&bars, &bar_cm)],
        ] {
            let merged = infer_scales_multi(&entries, (0.0, 100.0), (0.0, 100.0));
            let Some(Scale::Band { categories, .. }) = merged.get(Channel::X) else {
                panic!("merged sorted band");
            };
            assert_eq!(categories, &["30", "3", "5.0", "20.0"]);
        }

        // Date band with lifted sort keeps row order instead of re-sorting by day.
        let days = date_batch(vec![19060, 19000, 19031, 19000]);
        let mut date_cm = ChannelMap::new();
        date_cm.insert(Channel::X, "d".to_string());
        date_cm.insert(Channel::Y, "v".to_string());
        date_cm.set_keeps_band_order(Channel::X);
        let single_dates = infer_scales(&days, &date_cm, (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = single_dates.get(Channel::X) else {
            panic!("sorted date band");
        };
        assert_eq!(categories, &["2022-03-09", "2022-01-08", "2022-02-08"]);

        let multi_dates = infer_scales_multi(&[(&days, &date_cm)], (0.0, 100.0), (0.0, 100.0));
        let Some(Scale::Band { categories, .. }) = multi_dates.get(Channel::X) else {
            panic!("sorted multi date band");
        };
        assert_eq!(categories, &["2022-03-09", "2022-01-08", "2022-02-08"]);
    }

    #[test]
    fn infer_colour_scale_for_fill_channel() {
        let batch = make_categorical_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Fill, "category".to_string());

        let scales = infer_scales(&batch, &cm, (0.0, 0.0), (0.0, 0.0));

        let fill = scales.get(Channel::Fill).expect("fill scale should exist");
        match fill {
            Scale::Colour {
                categories,
                palette,
            } => {
                assert_eq!(categories, &["a", "b", "c"]);
                assert!(!palette.is_empty());
            }
            other => panic!("expected Colour scale for fill, got: {other:?}"),
        }
    }
    #[test]
    fn multi_unions_linear_domains() {
        // Batch 1: x in [1, 5], y in [10, 50]
        let schema1 = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch1 = RecordBatch::try_new(
            schema1,
            vec![
                Arc::new(Float64Array::from(vec![1.0, 5.0])),
                Arc::new(Float64Array::from(vec![10.0, 50.0])),
            ],
        )
        .unwrap();

        // Batch 2: x in [3, 8], y in [5, 30]
        let schema2 = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        let batch2 = RecordBatch::try_new(
            schema2,
            vec![
                Arc::new(Float64Array::from(vec![3.0, 8.0])),
                Arc::new(Float64Array::from(vec![5.0, 30.0])),
            ],
        )
        .unwrap();

        let mut cm1 = ChannelMap::new();
        cm1.insert(Channel::X, "x".to_string());
        cm1.insert(Channel::Y, "y".to_string());
        let mut cm2 = ChannelMap::new();
        cm2.insert(Channel::X, "x".to_string());
        cm2.insert(Channel::Y, "y".to_string());

        let entries: Vec<(&RecordBatch, &ChannelMap)> = vec![(&batch1, &cm1), (&batch2, &cm2)];
        let scales = infer_scales_multi(&entries, (40.0, 600.0), (450.0, 20.0));

        let x = scales.get(Channel::X).expect("x scale should exist");
        match x {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => {
                assert!(
                    (domain_min - 1.0).abs() < f64::EPSILON,
                    "x min should be 1.0"
                );
                assert!(
                    (domain_max - 8.0).abs() < f64::EPSILON,
                    "x max should be 8.0"
                );
            }
            other => panic!("expected Linear scale for x, got: {other:?}"),
        }

        let y = scales.get(Channel::Y).expect("y scale should exist");
        match y {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => {
                assert!(
                    (domain_min - 5.0).abs() < f64::EPSILON,
                    "y min should be 5.0"
                );
                assert!(
                    (domain_max - 50.0).abs() < f64::EPSILON,
                    "y max should be 50.0"
                );
            }
            other => panic!("expected Linear scale for y, got: {other:?}"),
        }
    }

    #[test]
    fn multi_unions_categorical_fill() {
        let schema1 = Arc::new(Schema::new(vec![Field::new(
            "category",
            DataType::Utf8,
            false,
        )]));
        let batch1 = RecordBatch::try_new(
            schema1,
            vec![Arc::new(StringArray::from(vec!["red", "blue"]))],
        )
        .unwrap();

        let schema2 = Arc::new(Schema::new(vec![Field::new(
            "category",
            DataType::Utf8,
            false,
        )]));
        let batch2 = RecordBatch::try_new(
            schema2,
            vec![Arc::new(StringArray::from(vec!["blue", "green"]))],
        )
        .unwrap();

        let mut cm1 = ChannelMap::new();
        cm1.insert(Channel::Fill, "category".to_string());
        let mut cm2 = ChannelMap::new();
        cm2.insert(Channel::Fill, "category".to_string());

        let entries: Vec<(&RecordBatch, &ChannelMap)> = vec![(&batch1, &cm1), (&batch2, &cm2)];
        let scales = infer_scales_multi(&entries, (0.0, 0.0), (0.0, 0.0));

        let fill = scales.get(Channel::Fill).expect("fill scale should exist");
        match fill {
            Scale::Colour { categories, .. } => {
                // Union of {red, blue} and {blue, green} = {red, blue, green}
                assert_eq!(categories.len(), 3);
                assert!(categories.contains(&"red".to_string()));
                assert!(categories.contains(&"blue".to_string()));
                assert!(categories.contains(&"green".to_string()));
            }
            other => panic!("expected Colour scale for fill, got: {other:?}"),
        }
    }

    #[test]
    fn multi_single_entry_matches_infer_scales() {
        let batch = make_numeric_batch();
        let mut cm = ChannelMap::new();
        cm.insert(Channel::X, "x".to_string());
        cm.insert(Channel::Y, "y".to_string());

        let single = infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0));
        let multi = infer_scales_multi(&[(&batch, &cm)], (40.0, 600.0), (400.0, 20.0));

        // Both should produce identical domains
        let sx = single.get(Channel::X).unwrap();
        let mx = multi.get(Channel::X).unwrap();
        assert!((sx.domain_min().unwrap() - mx.domain_min().unwrap()).abs() < f64::EPSILON);
        assert!((sx.domain_max().unwrap() - mx.domain_max().unwrap()).abs() < f64::EPSILON);
    }

    #[test]
    fn cells_past_the_first_and_last_time_widen_a_time_axis() {
        let range = (0.0, 100.0);
        let mut set = ScaleSet::new();
        set.insert(
            Channel::X,
            Scale::Time {
                domain_min_us: 1_000,
                domain_max_us: 9_000,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        );
        merge_cell_extent(&mut set, Channel::X, 499.5, 9_500.5, range);
        assert!(matches!(
            set.get(Channel::X),
            Some(Scale::Time {
                domain_min_us: 499,
                domain_max_us: 9_501,
                ..
            })
        ));
        // Narrower cells leave it, and a number axis widens as ever.
        merge_cell_extent(&mut set, Channel::X, 2_000.0, 3_000.0, range);
        assert_eq!(set.get(Channel::X).unwrap().domain_min(), Some(499.0));
        merge_cell_extent(&mut set, Channel::Y, 2.0, 8.0, range);
        assert_eq!(set.get(Channel::Y).unwrap().domain_max(), Some(8.0));
    }

    #[test]
    fn merge_linear_scale_inserts_unions_and_skips_nonlinear() {
        let range = (0.0, 100.0);

        // Absent → insert.
        let mut set = ScaleSet::new();
        merge_linear_scale(&mut set, Channel::X, 2.0, 8.0, range);
        match set.get(Channel::X).expect("x scale inserted") {
            Scale::Linear {
                domain_min,
                domain_max,
                range_start,
                range_end,
                ..
            } => {
                assert_eq!((*domain_min, *domain_max), (2.0, 8.0));
                assert_eq!((*range_start, *range_end), (0.0, 100.0));
            }
            other => panic!("expected Linear, got {other:?}"),
        }

        // Present Linear → union (widen) on both ends.
        merge_linear_scale(&mut set, Channel::X, 1.0, 5.0, range);
        merge_linear_scale(&mut set, Channel::X, 4.0, 12.0, range);
        match set.get(Channel::X).unwrap() {
            Scale::Linear {
                domain_min,
                domain_max,
                ..
            } => assert_eq!((*domain_min, *domain_max), (1.0, 12.0)),
            other => panic!("expected Linear, got {other:?}"),
        }

        // Present non-Linear → left untouched (don't clobber a Band axis).
        let mut set2 = ScaleSet::new();
        set2.insert(
            Channel::X,
            Scale::Band {
                categories: vec!["a".to_string(), "b".to_string()],
                range_start: 0.0,
                range_end: 10.0,
                padding: 0.1,
                spacing: None,
            },
        );
        merge_linear_scale(&mut set2, Channel::X, 1.0, 9.0, range);
        assert!(
            matches!(set2.get(Channel::X).unwrap(), Scale::Band { .. }),
            "non-linear scale must not be overwritten by merge_linear_scale"
        );
    }
    #[test]
    fn axi_positional_axis_class_peeks_datatypes() {
        let num = make_numeric_batch();
        let mut ncm = ChannelMap::new();
        ncm.insert(Channel::X, "x".into());
        ncm.insert(Channel::Y, "y".into());
        let np = [(&num, &ncm)];
        assert_eq!(
            positional_axis_class(&np, Channel::X),
            Some(AxisClass::Continuous)
        );
        assert_eq!(
            positional_axis_class(&np, Channel::Y),
            Some(AxisClass::Continuous)
        );

        let cat = make_categorical_batch();
        let mut ccm = ChannelMap::new();
        ccm.insert(Channel::X, "category".into());
        ccm.insert(Channel::Y, "value".into());
        let cp = [(&cat, &ccm)];
        assert_eq!(
            positional_axis_class(&cp, Channel::X),
            Some(AxisClass::Band)
        );
        assert_eq!(
            positional_axis_class(&cp, Channel::Y),
            Some(AxisClass::Continuous)
        );

        // No binding on an axis → None (augment-only / absent — no default).
        let mut only_x = ChannelMap::new();
        only_x.insert(Channel::X, "x".into());
        let op = [(&num, &only_x)];
        assert_eq!(positional_axis_class(&op, Channel::Y), None);

        // Mixed: one mark bands x, another binds x numeric → Continuous wins.
        let mixed = [(&cat, &ccm), (&num, &ncm)];
        assert_eq!(
            positional_axis_class(&mixed, Channel::X),
            Some(AxisClass::Continuous)
        );

        // Time (Timestamp) axis classifies Continuous — the AC's "linear/time".
        let tim = make_time_batch();
        let mut tcm = ChannelMap::new();
        tcm.insert(Channel::X, "ts".into());
        let tp = [(&tim, &tcm)];
        assert_eq!(
            positional_axis_class(&tp, Channel::X),
            Some(AxisClass::Continuous)
        );
    }
    /// **A colour domain's order is the ordering rule's; a band domain's is the
    /// rows'.** One column, two channels, and the two answers differ — which is
    /// the whole of why `order_categories` is scoped to colour.
    ///
    /// A band scale's category order is where the marks ARE, and the query that
    /// produced these rows may have ordered them on purpose. Sorting it would
    /// answer a determinism problem by discarding an author's `ORDER BY`.
    #[test]
    fn colour_inference_orders_categories_and_band_inference_does_not() {
        let col = StringArray::from(vec!["zulu", "alpha", "zulu", "mike"]);

        let fill = infer_column_scale(&col, 0.0, 0.0, Channel::Fill, ChartInk::LIGHT)
            .expect("a string column gives the fill channel a colour scale");
        match &fill {
            Scale::Colour { categories, .. } => assert_eq!(
                categories,
                &["alpha".to_string(), "mike".to_string(), "zulu".to_string()],
                "a palette slot must be a function of the category set, not of arrival order"
            ),
            other => panic!("expected a colour scale, got {other:?}"),
        }

        let x = infer_column_scale(&col, 0.0, 100.0, Channel::X, ChartInk::LIGHT)
            .expect("a string column gives a positional channel a band scale");
        match &x {
            Scale::Band { categories, .. } => assert_eq!(
                categories,
                &["zulu".to_string(), "alpha".to_string(), "mike".to_string()],
                "the bands must stay in the order the rows arrived in"
            ),
            other => panic!("expected a band scale, got {other:?}"),
        }
    }

    /// The union of two ordered lists is not ordered, so the merge re-applies
    /// the rule rather than inheriting it from the parts.
    #[test]
    fn unioning_two_colour_scales_re_orders_the_merged_set() {
        let left = infer_column_scale(
            &StringArray::from(vec!["alpha", "zulu"]),
            0.0,
            0.0,
            Channel::Fill,
            ChartInk::LIGHT,
        )
        .expect("colour scale");
        let right = infer_column_scale(
            &StringArray::from(vec!["mike"]),
            0.0,
            0.0,
            Channel::Fill,
            ChartInk::LIGHT,
        )
        .expect("colour scale");

        match union_scales(&[left, right], 0.0, 0.0).expect("a union of colour scales") {
            Scale::Colour { categories, .. } => assert_eq!(
                categories,
                vec!["alpha".to_string(), "mike".to_string(), "zulu".to_string()],
                "appending the second list to the first would leave `mike` after `zulu`"
            ),
            other => panic!("expected a colour scale, got {other:?}"),
        }
    }

    /// **A `DECIMAL` column infers the scale its `DOUBLE` twin does.** Without
    /// the `Decimal128` arm `infer_column_scale` returns no scale for it, and
    /// the plot draws an empty axis over a column the engine has measured.
    #[test]
    fn a_decimal_column_infers_the_scale_its_double_twin_does() {
        let batch = decimal_twin_batch();
        let x_scale = |col: &str| {
            let mut cm = ChannelMap::new();
            cm.insert(Channel::X, col.to_string());
            match infer_scales(&batch, &cm, (40.0, 600.0), (400.0, 20.0)).get(Channel::X) {
                Some(Scale::Linear {
                    domain_min,
                    domain_max,
                    range_start,
                    range_end,
                    ..
                }) => (*domain_min, *domain_max, *range_start, *range_end),
                other => panic!("{col}: expected a linear x scale, got {other:?}"),
            }
        };
        assert_eq!(x_scale("f"), (-0.5, 999.99, 40.0, 600.0), "fixture check");
        assert_eq!(x_scale("d"), x_scale("f"));
    }

    /// **A `DECIMAL` axis is continuous, as its `DOUBLE` twin's is.** A
    /// classifier that does not count it returns `None`, the axis takes no
    /// default inset, and the marks on it land a few pixels away from where the
    /// same column cast to `DOUBLE` puts them.
    #[test]
    fn a_decimal_axis_is_continuous_like_its_double_twin() {
        let batch = decimal_twin_batch();
        for col in ["d", "f"] {
            let mut cm = ChannelMap::new();
            cm.insert(Channel::X, col.to_string());
            assert_eq!(
                positional_axis_class(&[(&batch, &cm)], Channel::X),
                Some(AxisClass::Continuous),
                "{col}"
            );
        }
    }

    /// **A `DECIMAL` wider than a double holds exactly converts its whole and
    /// its fraction apart, as DuckDB's cast does.** `692721592851106.19` is
    /// `69272159285110619` at scale 2, past `2^53`: one division rounds the
    /// unscaled integer first and lands on `…106.1`, a neighbour of the
    /// correctly rounded `…106.2` the cast returns.
    #[test]
    fn a_wide_decimal_converts_its_whole_and_its_fraction_apart() {
        for (unscaled, text) in [
            (69_272_159_285_110_619_i128, "692721592851106.19"),
            (-69_272_159_285_110_619_i128, "-692721592851106.19"),
        ] {
            assert_eq!(
                decimal128_as_f64(unscaled, 2),
                text.parse::<f64>().unwrap(),
                "{text}"
            );
        }
    }

    #[test]
    fn extend_scales_with_literals_widens_log_and_symlog() {
        let x_range = (0.0, 100.0);
        let y_range = (100.0, 0.0);

        let mut log_set = ScaleSet::new();
        log_set.insert(
            Channel::Y,
            Scale::Log {
                domain_min: 1.0,
                domain_max: 800.0,
                range_start: 100.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        super::extend_scales_with_literals(
            &mut log_set,
            [(Channel::Y, 1000.0), (Channel::Y, 0.0), (Channel::Y, -5.0)].into_iter(),
            x_range,
            y_range,
        );
        match log_set.get(Channel::Y) {
            Some(Scale::Log {
                domain_min,
                domain_max,
                ..
            }) => assert_eq!((*domain_min, *domain_max), (1.0, 1000.0)),
            other => panic!("expected widened Log scale, got {other:?}"),
        }

        let mut symlog_set = ScaleSet::new();
        symlog_set.insert(
            Channel::Y,
            Scale::Symlog {
                domain_min: 1.0,
                domain_max: 50.0,
                range_start: 100.0,
                range_end: 0.0,
                tuning: Default::default(),
            },
        );
        super::extend_scales_with_literals(
            &mut symlog_set,
            [(Channel::Y, -10.0), (Channel::Y, 200.0)].into_iter(),
            x_range,
            y_range,
        );
        match symlog_set.get(Channel::Y) {
            Some(Scale::Symlog {
                domain_min,
                domain_max,
                ..
            }) => assert_eq!((*domain_min, *domain_max), (-10.0, 200.0)),
            other => panic!("expected widened Symlog scale, got {other:?}"),
        }

        let mut band_set = ScaleSet::new();
        band_set.insert(
            Channel::X,
            Scale::Band {
                categories: vec!["a".to_string(), "b".to_string()],
                range_start: 0.0,
                range_end: 100.0,
                padding: 0.1,
                spacing: None,
            },
        );
        super::extend_scales_with_literals(
            &mut band_set,
            [(Channel::X, 5.0)].into_iter(),
            x_range,
            y_range,
        );
        assert!(matches!(band_set.get(Channel::X), Some(Scale::Band { .. })));
    }

    #[test]
    fn infer_symbol_scale_preserves_numeric_and_negative_year_date_order() {
        use arrow::array::Date32Array;
        use brightfield_spec::layout::Symbol;

        // Multi-layer numeric symbols sort numerically (`["1", "2", "10"]`, not `["1", "10", "2"]`).
        let b1 = RecordBatch::try_from_iter([(
            "s",
            Arc::new(Float64Array::from(vec![10.0, 2.0])) as Arc<dyn Array>,
        )])
        .expect("b1");
        let b2 = RecordBatch::try_from_iter([(
            "s",
            Arc::new(Float64Array::from(vec![1.0, -0.0])) as Arc<dyn Array>,
        )])
        .expect("b2");
        let mut cm = ChannelMap::new();
        cm.insert(Channel::Symbol, "s".into());
        let num_scales = infer_scales_multi(&[(&b1, &cm), (&b2, &cm)], (0.0, 100.0), (100.0, 0.0));
        match num_scales.get(Channel::Symbol) {
            Some(Scale::Symbol {
                categories, range, ..
            }) => {
                assert_eq!(categories, &["0", "1", "2", "10"]);
                assert_eq!(
                    num_scales
                        .get(Channel::Symbol)
                        .and_then(|s| s.map_symbol("2")),
                    Some(range[2])
                );
                assert_eq!(
                    num_scales
                        .get(Channel::Symbol)
                        .and_then(|s| s.map_symbol("10")),
                    Some(range[3])
                );
                assert_eq!(range, &Symbol::FILLED);
            }
            other => panic!("expected Scale::Symbol, got {other:?}"),
        }

        // Negative-year `Date32` values sort chronologically by day number.
        // -1000-01-01 (-1_084_775) < -0050-01-01 (-737_790) < 2000-01-01 (10_957).
        let d_batch = RecordBatch::try_from_iter([(
            "s",
            Arc::new(Date32Array::from(vec![10_957, -1_084_775, -737_790])) as Arc<dyn Array>,
        )])
        .expect("d_batch");
        let date_scales = infer_scales(&d_batch, &cm, (0.0, 100.0), (100.0, 0.0));
        match date_scales.get(Channel::Symbol) {
            Some(Scale::Symbol { categories, .. }) => {
                let expected = crate::scale::sorted_day_categories(
                    [-1_084_775, -737_790, 10_957].into_iter().collect(),
                );
                assert_eq!(categories, &expected);
            }
            other => panic!("expected Date32 Scale::Symbol, got {other:?}"),
        }
    }

    #[test]
    fn temporal_bar_interval_widens_time_scale() {
        use brightfield_spec::ast::Component;
        use brightfield_spec::{parse_spec, Format};

        let spec = parse_spec(
            "data:\n  t: [{ k: a, d: '2024-01-01' }]\nplot:\n  - { mark: barY, data: { from: t }, x: k, y: d, interval: '1 day' }\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let Some(Component::Plot(plot)) = &spec.root else {
            panic!("plot");
        };
        let Component::Mark(mark) = &plot.items[0] else {
            panic!("mark");
        };
        let cm = ChannelMap::from_mark_in(mark, Some(plot));
        // 2024-01-01T12:00:00Z in microseconds: snaps to [2024-01-01 00:00, 2024-01-02 00:00].
        let day_us: i64 = 86_400_000_000;
        let base_day: i64 = 19_723 * day_us;
        let batch = RecordBatch::try_from_iter([
            (
                "k",
                Arc::new(StringArray::from(vec!["a"])) as Arc<dyn Array>,
            ),
            (
                "d",
                Arc::new(TimestampMicrosecondArray::from(vec![base_day + day_us / 2]))
                    as Arc<dyn Array>,
            ),
        ])
        .expect("batch");
        let scales = infer_scales(&batch, &cm, (0.0, 200.0), (200.0, 0.0));
        match scales.get(Channel::Y) {
            Some(Scale::Time {
                domain_min_us,
                domain_max_us,
                ..
            }) => {
                assert_eq!(*domain_min_us, base_day);
                assert_eq!(*domain_max_us, base_day + day_us);
            }
            other => panic!("expected widened Scale::Time, got {other:?}"),
        }
    }

    #[test]
    fn normalized_stack_value_excludes_waffles_and_includes_unbinned_rect() {
        use crate::mark::{MarkRenderer, RectKind, RectRenderer};
        use brightfield_spec::ast::Component;
        use brightfield_spec::{parse_spec, Format};

        let parse_cm = |yaml: &str| {
            let spec = parse_spec(yaml, Format::Yaml).expect("parses").spec;
            let Some(Component::Plot(plot)) = &spec.root else {
                panic!("plot");
            };
            let Component::Mark(mark) = &plot.items[0] else {
                panic!("mark");
            };
            ChannelMap::from_mark_in(mark, Some(plot))
        };

        // Waffle with `offset: normalize` is NOT skipped by `normalized_stack_value`.
        let waffle_cm = parse_cm(
            "data:\n  t: [{ x: a, y: 10, s: p }]\nplot:\n  - { mark: waffleY, data: { from: t }, x: x, y: y, fill: s, offset: normalize }\n",
        );
        assert!(!super::normalized_stack_value(&waffle_cm, Channel::Y));
        let waffle_batch = RecordBatch::try_from_iter([
            (
                "x",
                Arc::new(StringArray::from(vec!["a"])) as Arc<dyn Array>,
            ),
            (
                "y",
                Arc::new(Float64Array::from(vec![10.0])) as Arc<dyn Array>,
            ),
            (
                "s",
                Arc::new(StringArray::from(vec!["p"])) as Arc<dyn Array>,
            ),
        ])
        .expect("waffle batch");
        let waffle_scales = infer_scales(&waffle_batch, &waffle_cm, (0.0, 200.0), (200.0, 0.0));
        assert_eq!(
            waffle_scales.get(Channel::Y).and_then(Scale::domain_max),
            Some(10.0)
        );

        // Unbinned `rectY` with `offset: normalize` skips raw `y` during `infer_scales`,
        // and `RectRenderer::augment_scales` establishes `[0.0, 1.0]`.
        let rect_cm = parse_cm(
            "data:\n  t: [{ x1: 0, x2: 1, y: 10, s: p }]\nplot:\n  - { mark: rectY, data: { from: t }, x1: x1, x2: x2, y: y, fill: s, offset: normalize }\n",
        );
        assert!(super::normalized_stack_value(&rect_cm, Channel::Y));
        let rect_batch = RecordBatch::try_from_iter([
            (
                "x1",
                Arc::new(Float64Array::from(vec![0.0, 0.0])) as Arc<dyn Array>,
            ),
            (
                "x2",
                Arc::new(Float64Array::from(vec![1.0, 1.0])) as Arc<dyn Array>,
            ),
            (
                "y",
                Arc::new(Float64Array::from(vec![10.0, 30.0])) as Arc<dyn Array>,
            ),
            (
                "s",
                Arc::new(StringArray::from(vec!["p", "q"])) as Arc<dyn Array>,
            ),
        ])
        .expect("rect batch");
        let mut rect_scales = infer_scales(&rect_batch, &rect_cm, (0.0, 200.0), (200.0, 0.0));
        assert!(rect_scales.get(Channel::Y).is_none());
        RectRenderer { kind: RectKind::Y }.augment_scales(
            &mut rect_scales,
            &rect_batch,
            &rect_cm,
            (0.0, 200.0),
            (200.0, 0.0),
        );
        assert_eq!(
            rect_scales.get(Channel::Y).and_then(Scale::domain_min),
            Some(0.0)
        );
        assert_eq!(
            rect_scales.get(Channel::Y).and_then(Scale::domain_max),
            Some(1.0)
        );

        // Explicit-bound `rectY`, `z: null`, and value-interval `rectY` stay excluded.
        let explicit_rect = parse_cm(
            "data:\n  t: [{ x1: 0, x2: 1, y1: 2, y2: 8, y: 10 }]\nplot:\n  - { mark: rectY, data: { from: t }, x1: x1, x2: x2, y1: y1, y2: y2, y: y, offset: normalize }\n",
        );
        assert!(!super::normalized_stack_value(&explicit_rect, Channel::Y));
        let unstacked_rect = parse_cm(
            "data:\n  t: [{ x1: 0, x2: 1, y: 10 }]\nplot:\n  - { mark: rectY, data: { from: t }, x1: x1, x2: x2, y: y, z: null, offset: normalize }\n",
        );
        assert!(!super::normalized_stack_value(&unstacked_rect, Channel::Y));
        let iv_rect = parse_cm(
            "data:\n  t: [{ x1: 0, x2: 1, y: 10 }]\nplot:\n  - { mark: rectY, data: { from: t }, x1: x1, x2: x2, y: y, interval: 2, offset: normalize }\n",
        );
        assert!(!super::normalized_stack_value(&iv_rect, Channel::Y));
    }
}

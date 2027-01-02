//! **What a mark's `title`, `tip` and `channels` read out under the pointer.**
//!
//! Each mark that asks is kept with the rows it drew ([`TipRows`]), so a resting
//! pointer is answered from what is on screen and no query is run for it. A
//! `tip` finds the row nearest the pointer, and a `title` with no tip the shape
//! the pointer is over, as in Observable Plot.

use brightfield_render::axis::tick_format_as_drawn;
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::facet::FacetGrid;
use brightfield_render::mark::{sort_reads_a_column, sort_reads_a_point, TipRows};
use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_spec::ast::{
    BinOperand, Component, Mark, ParamNode, PlotNode, SpecValue, ValueOrParamRef,
};
use brightfield_spec::layout::{
    mark_kind_works_out_points, resolve_plot_clip_in, AxisFormat, MarkReadout, MarkTip, PlotClip,
    TickCounts, TickFormats, TipFormat, TIP_RADIUS,
};
use brightfield_spec::transform::ChannelExpr;
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::ParseWarning;
use brightfield_sql::ir::ScalarValue;
use indexmap::IndexMap;

use super::handles::{computed_labels, HoverKind, HoverLayer, PlotHandle, ShapeLayer};
use crate::data_grid::Shown;
use crate::pick::value_at;

/// A mark that says what it reads out.
#[derive(Clone, Debug)]
pub struct TipLayer {
    kind: MarkKind,
    rows: TipRows,
    /// The nearest-row tip, or `None` for a title over the shape itself.
    tip: Option<MarkTip>,
    title: Option<Title>,
    entries: Vec<Entry>,
    /// The mark's channels, for printing a value as its axis does.
    printed: HoverLayer,
}

#[derive(Clone, Debug)]
enum Title {
    /// The text in this column.
    Column(String),
    /// The text itself, on a mark with no rows.
    Text(String),
}

/// One line of a readout.
#[derive(Clone, Debug)]
struct Entry {
    /// What the line is called, where that is not its column's name.
    label: Option<String>,
    column: String,
    format: Option<AxisFormat>,
    /// The other end of a bin, which is printed as a range from one to the other.
    bin: Option<BinEnd>,
}

/// The high edge of a bin whose low edge is on an axis's own channel.
#[derive(Clone, Debug)]
struct BinEnd {
    column: String,
    axis: Channel,
    /// Whether the bins are equal ratios and not equal widths.
    nonlinear: bool,
}

impl BinEnd {
    /// The end of the bins `rows` hold on `channel`. `None` for a channel that is
    /// not binned.
    fn of(channel: Channel, rows: &TipRows, scales: &ScaleSet) -> Option<Self> {
        let high = match channel {
            Channel::X => Channel::X2,
            Channel::Y => Channel::Y2,
            _ => return None,
        };
        let column = rows.channels.get(high)?;
        (column.starts_with("__bf_bin_") && rows.rows.column_by_name(column).is_some()).then(|| {
            Self {
                column: column.to_string(),
                axis: channel,
                nonlinear: matches!(
                    scales.get(channel),
                    Some(Scale::Log { .. } | Scale::Symlog { .. } | Scale::Pow { .. })
                ),
            }
        })
    }

    /// The range from `low` to `high`, as the plot's own readout of a bin writes
    /// it: in `format`, or as the column `source` is shown.
    fn written(
        &self,
        low: &ScalarValue,
        high: &ScalarValue,
        format: Option<&AxisFormat>,
        shown: &Shown,
        source: &str,
    ) -> Option<String> {
        let number = |value: &ScalarValue| match value {
            ScalarValue::Float(n) => Some(*n),
            #[allow(clippy::cast_precision_loss)]
            ScalarValue::Int(n) => Some(*n as f64),
            _ => None,
        };
        let (Some(low), Some(high)) = (number(low), number(high)) else {
            let edge = |value| {
                format
                    .and_then(|format| dated(format, value))
                    .unwrap_or_else(|| written(value))
            };
            return Some(format!("{} to {}", edge(low), edge(high)));
        };
        let format = match format {
            Some(AxisFormat::Number(format)) => Some(format),
            _ => None,
        };
        Some(crate::representation::format_bin_range(
            shown.get(source),
            format,
            false,
            self.nonlinear,
            low,
            high,
            high - low,
        ))
    }
}

/// The column `mark` cuts into bins on `channel`, where it is a plain one.
fn binned_column(mark: &Mark, channel: Channel) -> Option<String> {
    let ValueOrParamRef::Value(value) = mark.options.get(channel.wire_name())? else {
        return None;
    };
    match value {
        SpecValue::Bin {
            operand: BinOperand::Column(column),
            ..
        } => Some(column.clone()),
        SpecValue::Transform(computed) => match computed.as_bin()?.0 {
            ChannelExpr::Column(column) => Some(column.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// A readout's row, held until its values are printed.
pub(crate) struct Found<'a> {
    layer: &'a TipLayer,
    row: usize,
}

/// The facts of a plot its tips are made from.
pub(super) struct TipPlot<'a> {
    pub node: Option<&'a PlotNode>,
    pub params: &'a IndexMap<String, ParamNode>,
    pub scales: &'a ScaleSet,
    /// The small charts of a split plot.
    pub panels: Option<&'a FacetGrid>,
    pub tick_counts: TickCounts,
    pub tick_formats: &'a TickFormats,
    /// The mark the plot's own readout is of, where it shows that mark's extra
    /// channels.
    pub told: Option<usize>,
    /// Whether the table a mark reads is known not to hold a column it reads out.
    pub lacks: &'a dyn Fn(&Mark, &str) -> bool,
}

impl TipPlot<'_> {
    /// Whether a mark is cut off at the plot's frame, as it is unless its own
    /// `clip`, or else its plot's, says not.
    fn cuts_off(&self, kind: MarkKind, map: &ChannelMap) -> bool {
        let plots = self
            .node
            .and_then(|node| resolve_plot_clip_in(node, self.params));
        match (map.style().clip, plots) {
            (Some(clip), _) => clip != PlotClip::Off,
            (None, Some(PlotClip::Off)) => false,
            (None, plots) => {
                let on_the_edge = matches!(
                    kind,
                    MarkKind::AxisX
                        | MarkKind::AxisY
                        | MarkKind::AxisFx
                        | MarkKind::AxisFy
                        | MarkKind::Frame
                );
                !on_the_edge && (plots.is_some() || map.frame_anchor().is_none())
            }
        }
    }

    /// What the plot calls its radius: its `rLabel`.
    fn radius_label(&self) -> Option<String> {
        let value = brightfield_spec::layout::literal_attribute(self.node?, self.params, "rLabel")?;
        match value {
            SpecValue::String(label) if !label.trim().is_empty() => Some(label.clone()),
            _ => None,
        }
    }
}

/// The channels a tip lists, in its order.
const LISTED: [Channel; 12] = [
    Channel::X,
    Channel::X1,
    Channel::X2,
    Channel::Y,
    Channel::Y1,
    Channel::Y2,
    Channel::Fill,
    Channel::Stroke,
    Channel::R,
    Channel::Size,
    Channel::Symbol,
    Channel::Text,
];

impl TipLayer {
    /// What `mark`, drawn from `batch` on `map`, reads out. `None` for a mark with
    /// no readout option, and for a map whose one readout is the tip its shapes have
    /// ([`ShapeLayer::tip`]).
    pub(super) fn of(
        index: usize,
        mark: &Mark,
        batch: &arrow::record_batch::RecordBatch,
        map: &ChannelMap,
        plot: &TipPlot<'_>,
    ) -> Option<Self> {
        let mut readout = MarkReadout::of(mark, plot.params);
        // Extra channels on a mark with no tip and no readout of its own are
        // shown as a tip shows them, and not passed over.
        let asked = readout.speaks() || readout.silent;
        if !(asked || plot.told == Some(index) || readout.channels.is_empty()) {
            readout.tip = Some(MarkTip {
                along: brightfield_spec::analysis::Along::Both,
                max_radius: TIP_RADIUS,
                format: Vec::new(),
            });
        }
        let plain = matches!(
            mark.options.get("tip"),
            Some(ValueOrParamRef::Value(SpecValue::Bool(true)))
        );
        let shapes_alone = mark.kind == MarkKind::Geo
            && plain
            && readout.title.is_none()
            && readout.channels.is_empty();
        if !readout.speaks() || shapes_alone {
            return None;
        }
        let rows = if plot.scales.is_split() {
            TipRows::of_panel_names(mark.kind, batch, map, plot.panels?)?
        } else {
            let rows = TipRows::of(mark.kind, batch, map, plot.scales)?;
            if plot.cuts_off(mark.kind, map) {
                rows.cut_off(mark.kind, plot.scales)
            } else {
                rows
            }
        };
        let title = readout.title.take().and_then(|title| {
            if mark.kind == MarkKind::Frame {
                return Some(Title::Text(title));
            }
            spelt(&rows.rows, &title).map(Title::Column)
        });
        for (_, column) in &mut readout.channels {
            if let Some(held) = spelt(&rows.rows, column) {
                *column = held;
            }
        }
        let entries = entries(mark, &readout, &rows, plot);
        if readout.tip.is_none() && title.is_none() {
            return None;
        }
        let as_drawn = |channel, target, format: &Option<AxisFormat>| {
            Some(tick_format_as_drawn(
                plot.scales.get(channel)?,
                target,
                format.as_ref()?,
            ))
        };
        let printed = HoverLayer {
            mark: 0,
            channels: [Channel::X, Channel::Y]
                .into_iter()
                .filter_map(|c| Some((c, rows.channels.get(c)?.to_string())))
                .collect(),
            tooltip_channels: Vec::new(),
            labels: Vec::new(),
            tick_formats: TickFormats {
                x: as_drawn(
                    Channel::X,
                    plot.tick_counts.x_target(),
                    &plot.tick_formats.x,
                ),
                y: as_drawn(
                    Channel::Y,
                    plot.tick_counts.y_target(),
                    &plot.tick_formats.y,
                ),
            },
            kind: HoverKind::Rows,
        };
        Some(Self {
            kind: mark.kind,
            rows,
            tip: readout.tip,
            title,
            entries,
            printed,
        })
    }

    /// Whether the pointer at `p`, in the plot's pixels, is over something the
    /// mark drew. A frame is round the whole plot, and is not something in it
    /// (`a_titled_frame_is_not_something_in_the_plot`).
    pub(crate) fn is_over(&self, p: kurbo::Point) -> bool {
        self.kind != MarkKind::Frame && self.rows.at(p).is_some()
    }

    fn text(&self, column: &str, row: usize) -> Option<String> {
        value_at(&self.rows.rows, column, row)?.map(|value| written(&value))
    }
}

/// Whether `mark`, drawn from `batch`, has no part in the readout a plot has
/// without being asked: it turns its own off, or says what it reads out itself.
pub(super) fn answers_for_itself(
    mark: &Mark,
    batch: &arrow::record_batch::RecordBatch,
    params: &IndexMap<String, ParamNode>,
) -> bool {
    let readout = MarkReadout::of(mark, params);
    let titled = |title: &String| mark.kind == MarkKind::Frame || spelt(batch, title).is_some();
    readout.silent || readout.tip.is_some() || readout.title.as_ref().is_some_and(titled)
}

/// The lines a tip lists: the channels its `format` names, then the extra
/// channels, then the mark's own. A column is listed once.
fn entries(mark: &Mark, readout: &MarkReadout, rows: &TipRows, plot: &TipPlot<'_>) -> Vec<Entry> {
    let labels = computed_labels(&rows.channels);
    let mut named: Vec<(String, Option<String>, String)> = Vec::new();
    for (label, column) in &readout.channels {
        named.push((label.clone(), Some(label.clone()), column.clone()));
    }
    let radius = plot.radius_label();
    for channel in LISTED {
        let Some(column) = rows.channels.get(channel) else {
            continue;
        };
        let label = match channel {
            Channel::R | Channel::Size if radius.is_some() => radius.clone(),
            Channel::X | Channel::Y if binned_column(mark, channel).is_some() => {
                binned_column(mark, channel)
            }
            _ => rows
                .names
                .iter()
                .find(|(reserved, _)| *reserved == column)
                .map(|(_, name)| (*name).to_string())
                .or_else(|| {
                    let computed = labels.iter().find(|(computed, _)| computed == column);
                    computed.map(|(_, label)| label.clone())
                }),
        };
        named.push((channel.wire_name().to_string(), label, column.to_string()));
    }
    // What a summary works out is on no channel of the file's.
    for (column, name) in &rows.names {
        named.push((
            (*name).to_string(),
            Some((*name).to_string()),
            (*column).to_string(),
        ));
    }
    if names_panels(mark.kind) {
        let facets = rows.channels.facets();
        for (name, column) in [("fx", &facets.fx), ("fy", &facets.fy)] {
            named.extend(column.clone().map(|c| (name.to_string(), None, c)));
        }
    }
    let formats = readout.tip.as_ref().map_or(&[][..], |tip| &tip.format);
    let asked = |name: &str| formats.iter().position(|(channel, _)| channel == name);
    named.sort_by_key(|(name, ..)| asked(name).unwrap_or(usize::MAX));
    let mut listed: Vec<Entry> = Vec::new();
    for (name, label, column) in named {
        let format = asked(&name).map(|at| &formats[at].1);
        let nameless = column.starts_with("__bf_") && label.is_none();
        if format == Some(&TipFormat::Hidden)
            || nameless
            || rows.rows.column_by_name(&column).is_none()
            || listed.iter().any(|entry| entry.column == column)
        {
            continue;
        }
        let bin = match name.as_str() {
            "x" => BinEnd::of(Channel::X, rows, plot.scales),
            "y" => BinEnd::of(Channel::Y, rows, plot.scales),
            _ => None,
        };
        listed.push(Entry {
            bin,
            label,
            column,
            format: match format {
                Some(TipFormat::As(format)) => Some(format.clone()),
                _ => None,
            },
        });
    }
    listed
}

/// What the pointer at `p`, in the plot's pixels, reads out: the nearest row of
/// any tip within its reach, the later mark's where two are as near, or else the
/// title of the topmost shape under it.
pub(crate) fn found(plot: &PlotHandle, p: kurbo::Point) -> Option<Found<'_>> {
    let mut best: Option<(f64, Found<'_>)> = None;
    for layer in &plot.tips {
        let Some(tip) = &layer.tip else { continue };
        let Some((row, away)) = layer.rows.nearest(p, tip.along, tip.max_radius) else {
            continue;
        };
        if best.as_ref().is_none_or(|(nearest, _)| away <= *nearest) {
            best = Some((away, Found { layer, row }));
        }
    }
    best.map(|(_, found)| found).or_else(|| {
        let titled = plot.tips.iter().rev().filter(|layer| layer.tip.is_none());
        titled
            .filter_map(|layer| {
                let row = layer.rows.at(p)?;
                Some(Found { layer, row })
            })
            .find(|found| found.title().is_some())
    })
}

impl Found<'_> {
    fn title(&self) -> Option<String> {
        match self.layer.title.as_ref()? {
            Title::Text(text) => Some(text.clone()),
            Title::Column(column) => self.layer.text(column, self.row),
        }
        .filter(|title| !title.is_empty())
    }

    /// The lines of the readout. A title is shown by itself.
    pub(crate) fn lines(&self, shown: &Shown) -> Option<Vec<String>> {
        let lines: Vec<String> = if self.layer.title.is_some() {
            self.title()?.lines().map(str::to_string).collect()
        } else {
            let entries = self.layer.entries.iter();
            entries
                .filter_map(|entry| self.line(shown, entry))
                .collect()
        };
        (!lines.is_empty()).then_some(lines)
    }

    fn line(&self, shown: &Shown, entry: &Entry) -> Option<String> {
        let value = value_at(&self.layer.rows.rows, &entry.column, self.row)??;
        let name = entry.label.as_deref().unwrap_or(&entry.column);
        if let Some(bin) = &entry.bin {
            let high = value_at(&self.layer.rows.rows, &bin.column, self.row)??;
            let drawn = match bin.axis {
                Channel::X => &self.layer.printed.tick_formats.x,
                _ => &self.layer.printed.tick_formats.y,
            };
            let format = entry.format.as_ref().or(drawn.as_ref());
            let range = bin.written(&value, &high, format, shown, name)?;
            return Some(format!("{name}: {range}"));
        }
        let formatted = match (&entry.format, &value) {
            (Some(AxisFormat::Number(format)), ScalarValue::Float(n)) => Some(format.format(*n)),
            #[allow(clippy::cast_precision_loss)]
            (Some(AxisFormat::Number(format)), ScalarValue::Int(n)) => {
                Some(format.format(*n as f64))
            }
            (Some(format), value) => dated(format, value),
            _ => None,
        };
        Some(match formatted {
            Some(text) => format!("{name}: {text}"),
            None => crate::chart_item::hover_line(
                shown,
                &self.layer.printed,
                entry.label.as_deref(),
                &entry.column,
                &written(&value),
            ),
        })
    }
}

/// A moment or a day in the date format `format`. `None` for any other value, and
/// for a format that is not of dates.
fn dated(format: &AxisFormat, value: &ScalarValue) -> Option<String> {
    let AxisFormat::Date(format) = format else {
        return None;
    };
    match value {
        ScalarValue::TimestampMicros(at) | ScalarValue::TimestampTzMicros(at) => {
            Some(format.format(*at))
        }
        ScalarValue::Text(date) => format.format_iso_date(date),
        _ => None,
    }
}

/// The name `batch` holds the column a file writes as `name` under. DuckDB reads
/// a name in either case and returns it as its table spells it.
fn spelt(batch: &arrow::record_batch::RecordBatch, name: &str) -> Option<String> {
    if batch.column_by_name(name).is_some() {
        return Some(name.to_string());
    }
    let schema = batch.schema();
    let found = schema
        .fields()
        .iter()
        .find(|field| field.name().eq_ignore_ascii_case(name))?;
    Some(found.name().clone())
}

/// A value as a readout writes it.
fn written(value: &ScalarValue) -> String {
    match value {
        ScalarValue::Float(n) => tip_number(*n),
        ScalarValue::Int(n) => n.to_string(),
        ScalarValue::RawNumber(text) | ScalarValue::Text(text) => text.clone(),
        ScalarValue::Bool(on) => on.to_string(),
        #[allow(clippy::cast_precision_loss)]
        ScalarValue::TimestampMicros(at) | ScalarValue::TimestampTzMicros(at) => {
            crate::chart_item::moment(*at as f64)
        }
    }
}

/// A tip's number: whole numbers without a fraction, others to two places, and a
/// small one to three figures, so that it is not written as nothing.
fn tip_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else if value.abs() < 0.1 && value != 0.0 {
        let places = 2.0 - value.abs().log10().floor();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let places = places.clamp(2.0, 12.0) as usize;
        format!("{value:.places$}")
    } else {
        format!("{value:.2}")
    }
}

/// **What the tip of the shape under `p` says**: its name, and the value its
/// fill was drawn from, as `count: 12`. `None` where no shape is drawn, on a layer that
/// asks for no tip, and for a shape with neither a name nor a value to show.
/// Read off the rows the layer drew, so it costs no query.
pub(crate) fn shape_tip(
    shapes: &ShapeLayer,
    rect: &brightfield_spec::layout::Rect,
    p: kurbo::Point,
) -> Option<Vec<String>> {
    if !shapes.tip {
        return None;
    }
    let row = shapes.row_at(rect, p)?;
    let mut lines = Vec::new();
    if let Some(name) = shapes.names.get(row).cloned().flatten() {
        lines.push(name);
    }
    if let Some(label) = &shapes.value_label {
        let value = shapes
            .values
            .get(row)
            .copied()
            .flatten()
            .map_or_else(|| "no rows".to_string(), tip_number);
        lines.push(format!("{label}: {value}"));
    }
    (!lines.is_empty()).then_some(lines)
}

/// Whether a mark of `kind` is drawn along the small charts of a plot, and not in
/// them.
fn names_panels(kind: MarkKind) -> bool {
    use MarkKind::{AxisFx, AxisFy, GridFx, GridFy};
    matches!(kind, AxisFx | AxisFy | GridFx | GridFy)
}

/// The notes for what a plot's marks ask to read out and cannot: on a chart split
/// into small charts, and where the rows a mark drew hold no such column.
/// `drawn` is each mark with the rows it drew.
pub(super) fn idle_readouts(
    chart: Option<&str>,
    drawn: &[(&Mark, &arrow::record_batch::RecordBatch)],
    plot: &TipPlot<'_>,
) -> Vec<ParseWarning> {
    let mut out: Vec<ParseWarning> = Vec::new();
    let mut idle = |attribute: &str, because: String| {
        let note = ParseWarning::FrameSettingUnused {
            attribute: attribute.to_string(),
            plot: chart.map(str::to_string),
            because,
        };
        if !out.contains(&note) {
            out.push(note);
        }
    };
    for (mark, batch) in drawn {
        let map = ChannelMap::from_mark_in_spec(mark, plot.node, plot.params);
        let points = mark_kind_works_out_points(mark.kind);
        let sorts = !points || sort_reads_a_point(batch, &map);
        if !(sorts && sort_reads_a_column(batch, &map)) {
            idle(
                "sort",
                "by a column the mark's rows do not hold".to_string(),
            );
        }
        let readout = MarkReadout::of(mark, plot.params);
        // The names of small charts stand outside them, in the plot's own pixels.
        if plot.scales.is_split() && !names_panels(mark.kind) {
            for (key, asks) in [
                ("title", readout.title.is_some()),
                ("tip", readout.tip.is_some()),
                ("channels", !readout.channels.is_empty()),
            ] {
                if asks {
                    idle(key, "on a chart split into small charts".to_string());
                }
            }
            continue;
        }
        let columns = readout
            .title
            .iter()
            .filter(|_| mark.kind != MarkKind::Frame)
            .map(|title| ("title", title))
            .chain(readout.channels.iter().map(|(_, c)| ("channels", c)));
        for (key, column) in columns {
            if spelt(batch, column).is_none() {
                let named = if column.starts_with("__bf_") {
                    "for what it works out".to_string()
                } else {
                    format!("for `{column}`")
                };
                let why = if (plot.lacks)(mark, column) {
                    "which the mark's table does not hold"
                } else {
                    "since the mark's rows were added up without it"
                };
                idle(key, format!("{named}, {why}"));
            }
        }
    }
    let radius = plot.radius_label().is_some();
    let sized = |mark: &Mark| {
        let readout = MarkReadout::of(mark, plot.params);
        let map = ChannelMap::from_mark_in_spec(mark, plot.node, plot.params);
        readout.title.is_none()
            && (readout.tip.is_some() || !readout.channels.is_empty())
            && (map.get(Channel::R).is_some() || map.get(Channel::Size).is_some())
    };
    let marks = plot.node.into_iter().flat_map(|node| &node.items);
    let named = marks
        .filter_map(|item| match item {
            Component::Mark(mark) => Some(mark),
            _ => None,
        })
        .any(sized);
    if radius && (!named || plot.scales.is_split()) {
        idle(
            "rLabel",
            "on a chart with no tip that lists a mark's `r`".to_string(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    /// A click on the empty part of a plot is on the space, though a frame with a
    /// title reads out there.
    #[test]
    fn a_titled_frame_is_not_something_in_the_plot() {
        let over = |mark: &str| {
            let text = format!(
                "data:\n  t:\n    - {{ a: 1, b: 2, c: 3, d: 4 }}\nplot:\n  \
                 - {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n  \
                 - {{ mark: {mark} }}\nwidth: 400\nheight: 300\n"
            );
            let composed = crate::pipeline::compose_spec_str(&text, None).expect("it composes");
            let plot = &composed.plots[0];
            let area = plot.data_area();
            let middle = kurbo::Point::new(
                area.x - plot.rect.x + area.width / 2.0,
                area.y - plot.rect.y + area.height / 2.0,
            );
            assert_eq!(plot.tips.len(), 1, "{mark}");
            plot.tips[0].is_over(middle)
        };
        assert!(!over("frame, title: hello"));
        assert!(over(
            "rect, data: { from: t }, x1: a, x2: c, y1: b, y2: d, title: a"
        ));
    }
}

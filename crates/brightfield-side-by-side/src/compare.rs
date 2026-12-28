//! Where Brightfield's side of an example differs from Mosaic's.

use std::collections::BTreeMap;

use arrow::compute::kernels::cast_utils::string_to_timestamp_nanos;
use brightfield_model::inputs::table::PageTableModel;
use brightfield_render::channel::parse_font_size_str;
use brightfield_render::mark::parse_colour_literal;
use brightfield_shell::pipeline::{Composed, LiveDashboard};
use brightfield_spec::layout::collect_input_nodes;
use brightfield_spec::support::exception_for;
use brightfield_spec::vocab::is_colour_literal;
use brightfield_spec::{InputKind, ParseWarning};
use brightfield_sql::ir::ScalarValue;
use indexmap::IndexMap;
use serde_json::{json, Value};

use crate::encode::{self, Encoded};
use crate::output::{
    self, describe, number, same_rows, same_value, text, Data, Grid, Kept, Mark, Output, Scale,
    Sides,
};

/// One thing the two sides do not agree on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Difference {
    /// 3 for what is encoded, 4 for what an interaction selects.
    pub layer: u8,
    /// Which plot, mark and channel, counted from one.
    pub at: String,
    pub mosaic: String,
    pub brightfield: String,
}

impl Difference {
    #[must_use]
    pub fn new(
        layer: u8,
        at: impl Into<String>,
        mosaic: impl Into<String>,
        ours: impl Into<String>,
    ) -> Self {
        Self {
            layer,
            at: at.into(),
            mosaic: mosaic.into(),
            brightfield: ours.into(),
        }
    }
}

/// Channel names the two sides give one thing.
const ALIASES: &[(&str, &[&str])] = &[
    ("fillOpacity", &["opacity"]),
    ("strokeOpacity", &["opacity"]),
    ("insetLeft", &["inset"]),
    ("insetRight", &["inset"]),
    ("insetTop", &["inset"]),
    ("insetBottom", &["inset"]),
];

fn aliased<'a, T>(map: &'a BTreeMap<String, T>, channel: &str) -> Option<&'a T> {
    map.get(channel).or_else(|| {
        let (_, others) = ALIASES.iter().find(|(name, _)| *name == channel)?;
        others.iter().find_map(|o| map.get(*o))
    })
}

/// Everything a composed example encodes, against Mosaic's file.
#[must_use]
pub fn encoding(
    dash: &mut LiveDashboard,
    composed: &Composed,
    warnings: &[ParseWarning],
    mosaic: &Output,
) -> Vec<Difference> {
    let mut out = Vec::new();
    let plots = encode::marks_by_plot(dash.spec());
    if plots.len() != mosaic.plots.len() {
        out.push(Difference::new(
            3,
            "plots",
            mosaic.plots.len().to_string(),
            plots.len().to_string(),
        ));
    }
    for (p, (theirs, (path, marks))) in mosaic.plots.iter().zip(&plots).enumerate() {
        let plot = format!("plot {}", p + 1);
        if theirs.marks.len() != marks.len() {
            out.push(Difference::new(
                3,
                format!("{plot}, marks"),
                theirs.marks.len().to_string(),
                marks.len().to_string(),
            ));
        }
        let mut drawn = false;
        let mut split: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        let scales_of = &theirs.scales;
        for (m, (theirs, index)) in theirs.marks.iter().zip(marks).enumerate() {
            let ours = encode::mark(dash, composed, *index);
            drawn |= ours.not_drawn.is_none();
            for side in ["fx", "fy"] {
                let column = ours.columns.get(side).into_iter().flatten();
                split.entry(side).or_default().extend(column.cloned());
            }
            mark(
                &format!("{plot}, mark {} ({})", m + 1, ours.kind),
                &over_its_scales(in_view(theirs, scales_of), scales_of),
                &ours,
                warnings,
                &mut out,
            );
        }
        // With no mark drawn, the marks above say so and there are no scales.
        if drawn || theirs.marks.is_empty() {
            let handle = composed.plots.iter().find(|h| h.path == *path);
            let mut ours = handle.map(encode::scales).unwrap_or_default();
            if handle.is_some_and(|h| h.scales.is_split()) {
                for (side, values) in split {
                    if let Some(scale) = panels(&values) {
                        ours.insert(side.to_string(), scale);
                    }
                }
            }
            scales(&plot, theirs, &ours, &mut out);
        }
    }
    tables(Some(dash), mosaic, &mut out);
    out
}

/// A split plot draws a panel for each value its marks hold, in ascending order
/// with the rows that have none last, and keeps no scale of its own for them.
fn panels(values: &[Value]) -> Option<Scale> {
    let mut domain: Vec<Value> = output::sorted(values).into_iter().cloned().collect();
    domain.dedup();
    let nothing = domain.len();
    domain.retain(|v| !v.is_null());
    if domain.len() < nothing {
        domain.push(Value::Null);
    }
    (!domain.is_empty()).then(|| Scale {
        kind: "band".to_string(),
        domain,
    })
}

/// The mark without the rows a band scale has no place for. Mosaic returns every
/// category of a bar sorted to its top ten and draws the ten.
fn in_view(mark: &Mark, scales: &IndexMap<String, Scale>) -> Mark {
    let mut mark = mark.clone();
    let Some(data) = mark.data.as_mut() else {
        return mark;
    };
    for axis in ["x", "y"] {
        let banded = scales
            .get(axis)
            .filter(|s| matches!(s.kind.as_str(), "band" | "point"));
        let column = mark.channels.get(axis).and_then(|c| c.column.as_ref());
        let (Some(scale), Some(column)) = (banded, column) else {
            continue;
        };
        let Some(held) = data.columns.get(column) else {
            continue;
        };
        let keep: Vec<bool> = held
            .values
            .iter()
            .map(|v| scale.domain.iter().any(|d| same_value(d, v)))
            .collect();
        for column in data.columns.values_mut() {
            let mut kept = keep.iter();
            column
                .values
                .retain(|_| kept.next().copied().unwrap_or(true));
        }
        data.rows = keep.iter().filter(|k| **k).count();
    }
    mark
}

/// The mark with the ends of its grid filled in. The capture writes none for a
/// dense line, which covers the plot's scales, and with no ends its cells could
/// not be compared (`a_dense_lines_cells_are_held_to_the_plots_scales`).
fn over_its_scales(mut mark: Mark, scales: &IndexMap<String, Scale>) -> Mark {
    let ends = |axis: &str| match scales.get(axis)?.domain.as_slice() {
        [lo, hi] => Some([lo.as_f64()?, hi.as_f64()?]),
        _ => None,
    };
    if let Some(grid) = mark.grid.as_mut() {
        grid.x = grid.x.or_else(|| ends("x"));
        grid.y = grid.y.or_else(|| ends("y"));
    }
    mark
}

/// An example Brightfield composes no page for because it holds no mark: what
/// Mosaic made of it, none of which Brightfield drew.
pub fn without_a_page(mosaic: &Output, out: &mut Vec<Difference>) {
    for (p, plot) in mosaic.plots.iter().enumerate() {
        for (name, scale) in &plot.scales {
            out.push(Difference::new(
                3,
                format!("plot {}, {name} scale", p + 1),
                described(scale),
                "none",
            ));
        }
    }
    tables(None, mosaic, out);
    let actions = mosaic
        .actions
        .iter()
        .filter(|a| a.left_out.is_none())
        .count();
    if actions > 0 {
        out.push(Difference::new(
            4,
            "example",
            format!("{actions} actions"),
            "not drawn",
        ));
    }
}

/// Compare captured `input: table` widgets against Brightfield's live
/// [`PageTableModel`] load (`tables_comparison_catches_mismatched_values_and_row_counts`).
fn tables(dash: Option<&LiveDashboard>, mosaic: &Output, out: &mut Vec<Difference>) {
    let nodes = dash
        .map(|d| collect_input_nodes(d.spec()))
        .unwrap_or_default();
    for (i, captured) in mosaic.inputs.iter().enumerate() {
        if captured.kind != "table" {
            continue;
        }
        let at = format!("input {} (table)", i + 1);
        let Some(dash) = dash else {
            out.push(Difference::new(3, at, "drawn", "not drawn"));
            continue;
        };
        let Some((path, inp)) = nodes.get(i).filter(|(_, n)| n.kind == InputKind::Table) else {
            out.push(Difference::new(3, at, "drawn", "missing input node"));
            continue;
        };
        let Some(mut model) = PageTableModel::from_input(dash.spec(), path, inp) else {
            out.push(Difference::new(
                3,
                at,
                "drawn",
                "failed to build table model",
            ));
            continue;
        };
        if let Err(err) = model.refresh(dash.session()) {
            out.push(Difference::new(3, at, "loaded", format!("error: {err}")));
            continue;
        }
        let Some(theirs) = captured.data.as_ref() else {
            continue;
        };
        if model.rows.len() != theirs.rows {
            out.push(Difference::new(
                3,
                format!("{at}, rows"),
                theirs.rows.to_string(),
                model.rows.len().to_string(),
            ));
            continue;
        }
        let mut ours_cols: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for (col_idx, col) in model.columns.iter().enumerate() {
            let vals: Vec<Value> = model
                .rows
                .iter()
                .map(|row| {
                    row.values
                        .get(col_idx)
                        .and_then(|v| v.as_ref())
                        .map_or(Value::Null, scalar_to_json)
                })
                .collect();
            ours_cols.insert(col.name.clone(), vals);
        }
        for col_name in theirs.columns.keys() {
            let Some(kept) = theirs.column(col_name) else {
                continue;
            };
            match ours_cols.get(col_name) {
                Some(values) if kept.holds(values) => {}
                Some(values) => out.push(Difference::new(
                    3,
                    format!("{at}, column {col_name}"),
                    kept.describe(),
                    describe(values),
                )),
                None => out.push(Difference::new(
                    3,
                    format!("{at}, column {col_name}"),
                    kept.describe(),
                    "missing",
                )),
            }
        }
    }
}

fn scalar_to_json(v: &ScalarValue) -> Value {
    match v {
        ScalarValue::Float(f) => json!(*f),
        ScalarValue::Int(i) => json!(*i),
        ScalarValue::RawNumber(s) => s
            .parse::<i64>()
            .map(|i| json!(i))
            .or_else(|_| s.parse::<f64>().map(|f| json!(f)))
            .unwrap_or_else(|_| json!(s)),
        ScalarValue::Text(s) => json!(s),
        ScalarValue::Bool(b) => json!(*b),
        ScalarValue::TimestampMicros(us) | ScalarValue::TimestampTzMicros(us) => {
            json!((*us as f64) / 1_000.0)
        }
    }
}

/// Compare one mark: whether it is drawn, then each channel, then how the
/// channels pair up into rows.
pub fn mark(
    at: &str,
    theirs: &Mark,
    ours: &Encoded,
    warnings: &[ParseWarning],
    out: &mut Vec<Difference>,
) {
    if let Some(why) = &ours.not_drawn {
        out.push(Difference::new(3, at, "drawn", format!("not drawn: {why}")));
        return;
    }
    for (channel, held) in &theirs.channels {
        let Some(value) = held.column.is_none().then_some(&held.value) else {
            continue;
        };
        if let Some((mosaic, ours)) = constant(channel, value, ours, warnings) {
            out.push(Difference::new(3, format!("{at}, {channel}"), mosaic, ours));
        }
    }
    let Some(data) = &theirs.data else { return };
    if let Some(grid) = &theirs.grid {
        cells(3, at, theirs, grid, data, ours, out);
        return;
    }
    let before = out.len();
    out.extend(columns(3, at, theirs, data, ours));
    if out.len() == before {
        pairs(3, at, theirs, data, ours, out);
    }
}

/// Each channel of `theirs` that reads a column, against ours.
#[must_use]
pub fn columns(layer: u8, at: &str, theirs: &Mark, data: &Data, ours: &Encoded) -> Vec<Difference> {
    let mut out = Vec::new();
    for (channel, held) in &theirs.channels {
        let Some(kept) = held.column.as_ref().and_then(|c| data.column(c)) else {
            continue;
        };
        match aliased(&ours.columns, channel) {
            Some(values) if kept.holds(values) => {}
            Some(values) => out.push(Difference::new(
                layer,
                format!("{at}, {channel}"),
                kept.describe(),
                describe(values),
            )),
            None => out.push(Difference::new(
                layer,
                format!("{at}, {channel}"),
                kept.describe(),
                "not read",
            )),
        }
    }
    out
}

/// Two marks can hold the same x values and the same y values and still pair
/// them differently.
pub(crate) fn pairs(
    layer: u8,
    at: &str,
    theirs: &Mark,
    data: &Data,
    ours: &Encoded,
    out: &mut Vec<Difference>,
) {
    let both: Vec<Sides<'_>> = theirs
        .channels
        .iter()
        .filter_map(
            |(channel, held)| match data.column(held.column.as_ref()?)? {
                Kept::Whole(values) => Some((values, aliased(&ours.columns, channel)?.as_slice())),
                Kept::Summed(..) => None,
            },
        )
        .collect();
    if !same_rows(&both) {
        out.push(Difference::new(
            layer,
            format!("{at}, rows"),
            "one pairing of its channels",
            "another pairing",
        ));
    }
}

/// A channel Mosaic holds at one value.
fn constant(
    channel: &str,
    theirs: &Value,
    ours: &Encoded,
    warnings: &[ParseWarning],
) -> Option<(String, String)> {
    if let Some(mine) = aliased(&ours.constants, channel) {
        let written = text(theirs);
        let same = same_value(theirs, mine)
            || parse_colour_literal(&written)
                .is_some_and(|c| json!(encode::hex(c.components)) == *mine)
            || (channel == "fontSize"
                && theirs
                    .as_str()
                    .and_then(parse_font_size_str)
                    .is_some_and(|px| same_value(&json!(f64::from(px)), mine)));
        return (!same).then(|| (written, text(mine)));
    }
    if let Some(column) = aliased(&ours.columns, channel) {
        return Some((text(theirs), describe(column)));
    }
    // No value of its own to compare: Brightfield says when it does not read one.
    let written = ours.written.iter().any(|w| w == channel);
    let ignored = warnings.iter().any(|w| match w {
        ParseWarning::UnconsumedMarkOption { mark, key } => *mark == ours.kind && key == channel,
        ParseWarning::UnconsumedSort { mark } => *mark == ours.kind && channel == "sort",
        _ => false,
    }) || exception_for(channel).is_some();
    // A sort that is read puts the names of a band scale in order, and the
    // order of those names is compared with the scale.
    if channel == "sort" && !ignored {
        return None;
    }
    let colour = matches!(channel, "fill" | "stroke");
    let said = if ignored {
        "not read"
    } else if !written {
        "nothing written, nothing set"
    } else if colour && theirs.as_str().is_some_and(is_colour_literal) {
        "the mark's default colour"
    } else {
        "read, value unknown"
    };
    Some((text(theirs), said.to_string()))
}

/// A mark that counts its rows in a grid of cells. The cells are the same only
/// when they are the same size, so a different size is one difference and the
/// total still has to agree. After an interaction, layer 4, only the rows are
/// compared: the size of a cell and a channel not read are already differences in
/// what is drawn.
pub(crate) fn cells(
    layer: u8,
    at: &str,
    theirs: &Mark,
    grid: &Grid,
    data: &Data,
    ours: &Encoded,
    out: &mut Vec<Difference>,
) {
    let drawn = layer == 3;
    let mut sizes_differ = false;
    let mut places = Vec::new();
    for (axis, name, extent, bins) in [
        ("x", "cell_x", grid.x, grid.bins[0]),
        ("y", "cell_y", grid.y, grid.bins[1]),
    ] {
        let Some(centres) = ours.columns.get(axis) else {
            if drawn {
                out.push(Difference::new(
                    3,
                    format!("{at}, {axis}"),
                    "read",
                    "not read",
                ));
            }
            continue;
        };
        let Some([lo, hi]) = extent else { continue };
        let width = (hi - lo) / bins;
        let Some(mine) = step(centres) else {
            // One place on this axis has no width to measure.
            if drawn && !data.column(name).is_some_and(|k| k.one_value()) {
                out.push(Difference::new(
                    3,
                    format!("{at}, {axis} cells"),
                    format!("{} wide", number(width)),
                    "no two cells",
                ));
            }
            sizes_differ = true;
            continue;
        };
        if (mine - width).abs() > 1e-6 * width.abs() {
            sizes_differ = true;
            if drawn {
                out.push(Difference::new(
                    3,
                    format!("{at}, {axis} cells"),
                    format!("{} wide", number(width)),
                    format!("{} wide", number(mine)),
                ));
            }
        } else if let Some(kept) = data.column(name) {
            let placed: Vec<Value> = centres
                .iter()
                .map(|c| {
                    c.as_f64()
                        .map_or(Value::Null, |c| json!(((c - lo) / width).floor()))
                })
                .collect();
            places.push((axis, kept, placed));
        }
    }
    // Which cells hold rows depends on the size of both sides of a cell.
    for (axis, kept, placed) in &places {
        if !sizes_differ && !kept.holds(placed) {
            out.push(Difference::new(
                layer,
                format!("{at}, {axis} cells"),
                kept.describe(),
                describe(placed),
            ));
        }
    }
    let theirs_counts = data.column("value");
    let theirs_total = theirs_counts.as_ref().and_then(total);
    // Only counts add up to the same total whatever the size of a cell. A dense
    // line's cells are shares of a line, and a mark that draws the largest value
    // in each cell holds no count in Mosaic.
    let ours_counts = ours
        .counts
        .as_ref()
        .filter(|_| grid.counts && ours.kind != "denseLine");
    let ours_total =
        ours_counts.and_then(|c| output::summary(c).sum.or(c.is_empty().then_some(0.0)));
    let at_total = format!("{at}, total");
    match (theirs_total, ours_total) {
        (Some(a), Some(b)) if (a - b).abs() > 1e-6 * a.abs().max(b.abs()) => {
            out.push(Difference::new(layer, at_total, number(a), number(b)));
        }
        (Some(_), Some(_)) if !sizes_differ => {
            if let (Some(kept), Some(mine)) = (theirs_counts, ours_counts) {
                if !kept.holds(mine) {
                    let at = format!("{at}, counts");
                    out.push(Difference::new(layer, at, kept.describe(), describe(mine)));
                }
                // The same cells and the same counts can still be paired
                // otherwise. A summary does not hold the pairs to compare.
                let both: Vec<Sides<'_>> = places
                    .iter()
                    .map(|(_, kept, placed)| (kept, placed.as_slice()))
                    .chain([(&kept, mine.as_slice())])
                    .filter_map(|(kept, mine)| match kept {
                        Kept::Whole(values) if values.len() == mine.len() => Some((*values, mine)),
                        _ => None,
                    })
                    .collect();
                if kept.holds(mine) && both.len() == places.len() + 1 && !same_rows(&both) {
                    out.push(Difference::new(
                        layer,
                        format!("{at}, rows"),
                        "one pairing of its cells and counts",
                        "another pairing",
                    ));
                }
            }
        }
        // What is drawn already differs in its colours. That it changed is not
        // enough to say it holds the rows selected.
        (Some(a), None) if !drawn => {
            out.push(Difference::new(
                layer,
                at_total,
                number(a),
                "no count to compare",
            ));
        }
        _ => {}
    }
    if !drawn {
        return;
    }
    for (channel, held) in &theirs.channels {
        let Some(kept) = held.column.as_ref().and_then(|c| data.column(c)) else {
            continue;
        };
        if !ours.columns.contains_key(channel) {
            out.push(Difference::new(
                3,
                format!("{at}, {channel}"),
                kept.describe(),
                "not read",
            ));
        }
    }
}

fn total(kept: &Kept<'_>) -> Option<f64> {
    match kept {
        Kept::Whole(values) => output::summary(values).sum,
        Kept::Summed(s, _) => s.sum,
    }
}

/// The smallest gap between two different values: the width of a cell when any
/// two cells that hold rows touch.
fn step(values: &[Value]) -> Option<f64> {
    let mut held: Vec<f64> = values.iter().filter_map(Value::as_f64).collect();
    held.sort_by(f64::total_cmp);
    let span = held.last()? - held.first()?;
    held.windows(2)
        .map(|w| w[1] - w[0])
        .filter(|d| *d > 1e-9 * span)
        .reduce(f64::min)
}

/// Each scale Mosaic made, against ours.
fn scales(
    plot: &str,
    theirs: &output::Plot,
    ours: &BTreeMap<String, Scale>,
    out: &mut Vec<Difference>,
) {
    for (name, scale) in &theirs.scales {
        let at = format!("{plot}, {name} scale");
        let Some(mine) = ours.get(name) else {
            out.push(Difference::new(3, at, described(scale), "none"));
            continue;
        };
        if !same_scale(scale, mine) {
            out.push(Difference::new(3, at, described(scale), described(mine)));
        }
    }
    for (name, scale) in ours {
        if !theirs.scales.contains_key(name) {
            out.push(Difference::new(
                3,
                format!("{plot}, {name} scale"),
                "none",
                described(scale),
            ));
        }
    }
}

/// Whether two scales are of one kind over one domain. Mosaic has two names for
/// a scale of instants and two for a scale of names.
#[must_use]
pub fn same_scale(a: &Scale, b: &Scale) -> bool {
    let kind = |k: &str| match k {
        "utc" => "time".to_string(),
        "point" => "band".to_string(),
        other => other.replace('-', ""),
    };
    kind(&a.kind) == kind(&b.kind)
        && a.domain.len() == b.domain.len()
        && a.domain
            .iter()
            .zip(&b.domain)
            .all(|(a, b)| same_value(a, b) || same_day(a, b) || same_number(a, b))
}

/// Whether Brightfield's name for a category is the day Mosaic holds as an
/// instant: a band scale of dates is written in text here.
fn same_day(theirs: &Value, ours: &Value) -> bool {
    let (Some(ms), Some(written)) = (theirs.as_i64(), ours.as_str()) else {
        return false;
    };
    string_to_timestamp_nanos(written).is_ok_and(|ns| ns / 1_000_000 == ms)
}

/// Whether Brightfield's name for a category is the number Mosaic holds: a band
/// scale of numbers is written in text here.
fn same_number(theirs: &Value, ours: &Value) -> bool {
    let (Some(number), Some(written)) = (theirs.as_f64(), ours.as_str()) else {
        return false;
    };
    written.parse::<f64>().is_ok_and(|ours| ours == number)
}

fn described(s: &Scale) -> String {
    if s.domain.len() > 3 {
        let digest = describe(&s.domain);
        let ends = [&s.domain[0], &s.domain[s.domain.len() - 1]].map(text);
        return format!("{}, {} first, {} last, {digest}", s.kind, ends[0], ends[1]);
    }
    format!(
        "{} {}",
        s.kind,
        s.domain.iter().map(text).collect::<Vec<_>>().join(" to ")
    )
    .trim_end()
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The differences of a grid of three cells one unit wide, Mosaic's holding
    /// 1, 2 and 3 and ours holding `counts`. `counted` says Mosaic's are counts.
    fn grid_with(counts: [f64; 3], counted: bool) -> Vec<String> {
        let column = |v: [f64; 3]| json!({ "type": "value", "values": v });
        let theirs: Mark = serde_json::from_value(json!({
            "type": "image",
            "channels": {},
            "grid": { "counts": counted, "bins": [3, 3], "x": [0, 3], "y": [0, 3] },
            "data": { "rows": 3, "columns": {
                "cell_x": column([0.0, 1.0, 2.0]),
                "cell_y": column([0.0, 1.0, 2.0]),
                "value": column([1.0, 2.0, 3.0]),
            } },
        }))
        .expect("a mark reads");
        let centres = vec![json!(0.5), json!(1.5), json!(2.5)];
        let ours = Encoded {
            kind: "raster".to_string(),
            rows: 3,
            columns: BTreeMap::from([
                ("x".to_string(), centres.clone()),
                ("y".to_string(), centres),
            ]),
            counts: Some(counts.map(|c| json!(c)).to_vec()),
            ..Encoded::default()
        };
        let (grid, data) = (theirs.grid.as_ref(), theirs.data.as_ref());
        let mut out = Vec::new();
        cells(
            3,
            "a mark",
            &theirs,
            grid.expect("a grid"),
            data.expect("its cells"),
            &ours,
            &mut out,
        );
        out.into_iter().map(|d| d.at).collect()
    }

    #[test]
    fn cells_of_one_size_are_held_to_the_count_in_each() {
        let none: [&str; 0] = [];
        assert_eq!(grid_with([1.0, 2.0, 3.0], true), none);
        assert_eq!(grid_with([2.0, 2.0, 2.0], true), ["a mark, counts"]);
        assert_eq!(grid_with([2.0, 1.0, 3.0], true), ["a mark, rows"]);
        assert_eq!(grid_with([1.0, 2.0, 4.0], true), ["a mark, total"]);
    }

    /// Mosaic's dense line has three cells a side over scales from 0 to 3, and
    /// ours has its cells' middles at `x`, on the same y.
    fn dense_line_at(x: [f64; 3]) -> Vec<String> {
        let cells = json!({ "type": "value", "values": [0.0, 1.0, 2.0] });
        let theirs: Mark = serde_json::from_value(json!({
            "type": "image",
            "channels": {},
            "grid": { "counts": true, "bins": [3, 3] },
            "data": { "rows": 3, "columns": { "cell_x": cells, "cell_y": cells, "value": cells } },
        }))
        .expect("a mark reads");
        let scale = Scale {
            kind: "linear".to_string(),
            domain: vec![json!(0.0), json!(3.0)],
        };
        let scales = IndexMap::from([("x".to_string(), scale.clone()), ("y".to_string(), scale)]);
        let ours = Encoded {
            kind: "denseLine".to_string(),
            rows: 3,
            columns: BTreeMap::from([
                ("x".to_string(), x.map(|v| json!(v)).to_vec()),
                ("y".to_string(), [0.5, 1.5, 2.5].map(|v| json!(v)).to_vec()),
            ]),
            ..Encoded::default()
        };
        let mut out = Vec::new();
        let theirs = over_its_scales(theirs, &scales);
        mark("a mark", &theirs, &ours, &[], &mut out);
        out.into_iter().map(|d| d.at).collect()
    }

    #[test]
    fn a_dense_lines_cells_are_held_to_the_plots_scales() {
        let none: [&str; 0] = [];
        assert_eq!(dense_line_at([0.5, 1.5, 2.5]), none);
        assert_eq!(dense_line_at([1.5, 2.5, 3.5]), ["a mark, x cells"]);
        assert_eq!(dense_line_at([0.25, 0.75, 1.25]), ["a mark, x cells"]);
    }

    #[test]
    fn a_band_of_dates_is_the_days_mosaic_holds() {
        let band = |domain| Scale {
            kind: "band".to_string(),
            domain,
        };
        let theirs = band(vec![json!(1_325_376_000_000_i64)]);
        assert!(same_scale(&theirs, &band(vec![json!("2012-01-01")])));
        assert!(!same_scale(&theirs, &band(vec![json!("2012-02-01")])));
        assert!(!same_scale(&theirs, &band(vec![json!("January")])));
    }

    #[test]
    fn a_band_of_numbers_is_the_numbers_mosaic_holds() {
        let band = |domain| Scale {
            kind: "band".to_string(),
            domain,
        };
        let theirs = band(vec![json!(1950), json!(1955.5)]);
        assert!(same_scale(
            &theirs,
            &band(vec![json!("1950"), json!("1955.5")])
        ));
        assert!(!same_scale(
            &theirs,
            &band(vec![json!("1955.5"), json!("1950")])
        ));
        assert!(!same_scale(
            &theirs,
            &band(vec![json!("1950"), json!("1956")])
        ));
        assert!(!same_scale(
            &theirs,
            &band(vec![json!("1950"), json!("late")])
        ));
    }

    #[test]
    fn a_grid_of_another_aggregate_is_not_held_to_a_count() {
        assert!(grid_with([9.0, 9.0, 9.0], false).is_empty());
    }

    #[test]
    fn tables_comparison_catches_mismatched_values_and_row_counts() {
        let yaml = r#"
data:
  t:
    - { a: 1, b: 10 }
    - { a: 2, b: 20 }
input: table
from: t
columns: [a, b]
"#;
        let dash = LiveDashboard::load_str(yaml, None).expect("loads");
        let matching: Output = serde_json::from_value(json!({
            "example": "t",
            "mosaic": "0.36.0",
            "plots": [],
            "inputs": [{
                "kind": "table",
                "as": null,
                "data": {
                    "rows": 2,
                    "columns": {
                        "a": { "type": "value", "values": [1, 2] },
                        "b": { "type": "value", "values": [10, 20] }
                    }
                }
            }],
            "actions": []
        }))
        .expect("matching output");
        let mut diffs = Vec::new();
        tables(Some(&dash), &matching, &mut diffs);
        assert!(diffs.is_empty(), "matching table has 0 diffs: {diffs:?}");

        let mismatched: Output = serde_json::from_value(json!({
            "example": "t",
            "mosaic": "0.36.0",
            "plots": [],
            "inputs": [{
                "kind": "table",
                "as": null,
                "data": {
                    "rows": 2,
                    "columns": {
                        "a": { "type": "value", "values": [1, 999] },
                        "b": { "type": "value", "values": [10, 20] }
                    }
                }
            }],
            "actions": []
        }))
        .expect("mismatched output");
        let mut bad = Vec::new();
        tables(Some(&dash), &mismatched, &mut bad);
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].at, "input 1 (table), column a");
    }
}

//! What Brightfield encodes for an example, read back from the marks, scales and
//! rows its own composition used.

use std::collections::BTreeMap;

use arrow::array::{Array, ArrayRef, AsArray, LargeBinaryArray};
use arrow::compute::cast;
use arrow::datatypes::{DataType, Float64Type, TimeUnit, TimestampMillisecondType};
use arrow::util::display::array_value_to_string;
use brightfield_engine::RecordBatch;
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::mark::Projection;
use brightfield_render::scale::Scale as Drawn;
use brightfield_shell::pipeline::{Composed, LiveDashboard, PlotHandle};
use brightfield_spec::ast::{Mark, ParamNode, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::{
    mark_kind_reads_out, paint_option_reads, MarkReadout, MarkStyle, NumberOrColumn, ScaleType,
    Series, SymbolOrColumn,
};
use brightfield_spec::vocab::{
    mark_option_is_consumed_by, MarkKind, LINE_OPTION_KEYS, PAINT_OPTION_KEYS,
};
use brightfield_spec::Spec;
use brightfield_sql::pixel_grid::{GRID_CELL, GRID_SIZE, GRID_X_ENDS, GRID_Y_ENDS};
use brightfield_sql::{collect_marks, collect_plot_groups, plot_of_each_mark};
use indexmap::IndexMap;
use serde_json::{json, Value};

use crate::output::Scale;

/// The column a `geo` mark's outlines are in.
const GEOMETRY: &str = brightfield_spec::layout::DEFAULT_GEOMETRY_COLUMN;

/// The column a mark that counts rows in cells returns its counts in.
const COUNT: &str = "__bf_count";

/// The columns of a regression's fit: Mosaic's name for each, then Brightfield's.
const FIT: [(&str, &str); 8] = [
    ("intercept", "intercept"),
    ("slope", "slope"),
    ("n", "n"),
    ("xm", "x_bar"),
    ("ssx", "sxx"),
    ("ssy", "syy"),
    ("x0", "x_min"),
    ("x1", "x_max"),
];

/// A mark as Brightfield drew it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Encoded {
    /// The spec's name for the mark.
    pub kind: String,
    /// Why it was not drawn, when it was not.
    pub not_drawn: Option<String>,
    pub rows: usize,
    /// Each channel that reads a column, with its values.
    pub columns: BTreeMap<String, Vec<Value>>,
    /// How many rows each cell holds, for a mark that counts them.
    pub counts: Option<Vec<Value>>,
    /// Each channel or option that holds one value.
    pub constants: BTreeMap<String, Value>,
    /// Every channel and option the spec writes on the mark.
    pub written: Vec<String>,
    /// Every column the mark's query returned, by its own name.
    pub returned: Vec<String>,
}

/// The marks of each plot, by the plot's place in the spec. A mark written
/// outside a plot is a plot of its own, as it is in Mosaic.
#[must_use]
pub fn marks_by_plot(spec: &Spec) -> Vec<(String, Vec<usize>)> {
    collect_plot_groups(spec)
        .into_iter()
        .map(|g| (g.plot_path, g.mark_indices))
        .collect()
}

/// Read one mark back under whatever the dashboard's selections now hold.
#[must_use]
pub fn mark(dash: &mut LiveDashboard, composed: &Composed, index: usize) -> Encoded {
    let spec = dash.spec().clone();
    let marks = collect_marks(&spec);
    let plot = plot_of_each_mark(&spec).get(index).copied().flatten();
    let path = marks_by_plot(&spec)
        .into_iter()
        .find_map(|(path, marks)| marks.contains(&index).then_some(path));
    let kind = marks[index].kind;
    let map = ChannelMap::from_mark_in_spec(marks[index], plot, &spec.params);
    let mut out = Encoded {
        kind: kind.wire_name().to_string(),
        written: marks[index].options.keys().cloned().collect(),
        ..Encoded::default()
    };
    if matches!(kind, MarkKind::Hexbin | MarkKind::Hexgrid) {
        // Both use twenty for want of a number. A hexgrid takes one from a
        // parameter too.
        let width = match marks[index].options.get("binWidth") {
            _ if kind == MarkKind::Hexgrid => map.style().bin_width.unwrap_or(20.0),
            Some(ValueOrParamRef::Value(SpecValue::Integer(i))) => *i as f64,
            Some(ValueOrParamRef::Value(SpecValue::Float(f))) => *f,
            _ => 20.0,
        };
        out.constants.insert("binWidth".to_string(), json!(width));
    }
    if let Some(fault) = composed.mark_faults.iter().find(|f| f.mark == index) {
        out.not_drawn = Some(first_line(&fault.message));
        return out;
    }
    constants(&map, &mut out);
    painted(marks[index], &spec.params, &mut out);
    let batches = match dash.coordinator().chart_rows(index) {
        Ok(b) => b,
        Err(e) => {
            out.not_drawn = Some(first_line(&e.to_string()));
            return out;
        }
    };
    if !composed
        .plots
        .iter()
        .any(|p| Some(&p.path) == path.as_ref() && p.marks.contains(&kind))
        && batches.iter().any(|b| b.num_rows() > 0)
    {
        out.not_drawn = Some("no plot draws it".to_string());
        return out;
    }
    out.rows = batches.iter().map(RecordBatch::num_rows).sum();
    if let Some(first) = batches.first() {
        out.returned = first
            .schema()
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect();
    }
    let mut names: Vec<(String, String)> = Channel::all()
        .iter()
        .filter_map(|c| Some((c.wire_name().to_string(), map.get(*c)?.to_string())))
        .collect();
    names.extend(
        map.opacity_column()
            .map(|c| ("opacity".to_string(), c.to_string())),
    );
    names.extend(
        painted_columns(kind, map.style())
            .into_iter()
            .map(|(option, column)| (option.to_string(), column.to_string())),
    );
    names.extend(
        map.filter_column()
            .map(|c| ("filter".to_string(), c.to_string())),
    );
    names.extend(
        map.facets()
            .fx
            .iter()
            .map(|c| ("fx".to_string(), c.clone())),
    );
    names.extend(
        map.facets()
            .fy
            .iter()
            .map(|c| ("fy".to_string(), c.clone())),
    );
    if mark_kind_reads_out(kind, "title") {
        let title = MarkReadout::of(marks[index], &spec.params).title;
        names.extend(title.map(|column| ("title".to_string(), column)));
    }
    if out.returned.iter().any(|c| c == GEOMETRY) {
        names.push(("geometry".to_string(), GEOMETRY.to_string()));
    }
    if kind.wire_name().starts_with("regression") {
        names.extend(FIT.map(|(theirs, ours)| (theirs.to_string(), ours.to_string())));
    }
    if matches!(kind, MarkKind::ErrorbarX | MarkKind::ErrorbarY) {
        names.push(("__avg__".to_string(), "__avg__".to_string()));
        names.push(("__se__".to_string(), "__se__".to_string()));
    }
    // A specialist mark names some of its columns in options of its own.
    names.extend(
        map.specialist()
            .written()
            .filter_map(|(key, value)| match value {
                SpecValue::String(column) => Some((key.to_string(), column.clone())),
                _ => None,
            }),
    );
    let held = |column: &str| -> Vec<Value> {
        batches
            .iter()
            .filter_map(|b| b.column_by_name(column))
            .flat_map(values)
            .collect()
    };
    for (channel, column) in names {
        if out.returned.contains(&column) {
            out.constants.remove(&channel);
            out.columns.insert(channel, held(&column));
        }
    }
    // A segment of a stack is drawn between two running totals. Mosaic returns
    // its length and leaves the stacking to Plot, so its length is compared.
    for (axis, column) in [("x", "__bf_stack_x2"), ("y", "__bf_stack_y2")] {
        let (low, high) = (format!("{axis}1"), format!("{axis}2"));
        let stacks = out.returned.iter().any(|c| c == column)
            && out.columns.get(axis) == out.columns.get(&high);
        if let (true, Some(lows), Some(highs)) =
            (stacks, out.columns.get(&low), out.columns.get(&high))
        {
            let lengths = highs
                .iter()
                .zip(lows)
                .map(|(high, low)| match (high.as_f64(), low.as_f64()) {
                    (Some(high), Some(low)) => json!(high - low),
                    _ => Value::Null,
                })
                .collect();
            out.columns.insert(axis.to_string(), lengths);
        }
    }
    // A pixel grid's query numbers its cells, and the capture places them.
    for (at, (axis, ends)) in [("x", GRID_X_ENDS), ("y", GRID_Y_ENDS)]
        .into_iter()
        .enumerate()
    {
        if out.returned.iter().any(|c| c == GRID_CELL[at]) {
            let centres = cell_centres(
                &held(GRID_CELL[at]),
                &held(GRID_SIZE[at]),
                [&held(ends[0]), &held(ends[1])],
            );
            out.columns.insert(axis.to_string(), centres);
        }
    }
    if out.returned.iter().any(|c| c == COUNT) {
        out.counts = Some(held(COUNT));
    }
    out
}

/// Where the middle of each cell is, from which cell it is, how many there are
/// and the two ends of the axis.
fn cell_centres(cells: &[Value], sizes: &[Value], ends: [&[Value]; 2]) -> Vec<Value> {
    let number = |held: &[Value], row: usize| held.get(row).and_then(Value::as_f64);
    (0..cells.len())
        .map(|row| {
            let middle = || {
                let (lo, hi) = (number(ends[0], row)?, number(ends[1], row)?);
                let of = number(sizes, row).filter(|n| *n > 0.0)?;
                Some(lo + (number(cells, row)? + 0.5) * (hi - lo) / of)
            };
            json!(middle())
        })
        .collect()
}

pub(crate) fn first_line(said: &str) -> String {
    said.lines().next().unwrap_or_default().to_string()
}

fn constants(map: &ChannelMap, out: &mut Encoded) {
    for (channel, value) in map.literals_iter() {
        out.constants
            .insert(channel.wire_name().to_string(), json!(value));
    }
    for channel in Channel::all() {
        if let Some(c) = map.colour(*channel) {
            out.constants.insert(
                channel.wire_name().to_string(),
                Value::String(hex(c.components)),
            );
        }
    }
    for (key, value) in map.specialist().written() {
        let held = match value {
            SpecValue::Integer(i) => json!(i),
            SpecValue::Float(f) => json!(f),
            SpecValue::Bool(b) => json!(b),
            SpecValue::String(s) => json!(s),
            _ => continue,
        };
        out.constants.insert(key.to_string(), held);
    }
    let options = [
        ("dx", map.dx()),
        ("dy", map.dy()),
        ("fontSize", map.font_size().map(f64::from)),
        ("inset", map.inset()),
        ("opacity", map.opacity()),
    ];
    for (name, value) in options {
        if let Some(v) = value {
            out.constants.insert(name.to_string(), json!(v));
        }
    }
    if let Some(anchor) = map.frame_anchor() {
        out.constants.insert(
            "frameAnchor".to_string(),
            Value::String(anchor.wire_name().to_string()),
        );
    }
    if let Some(texts) = map.literal_texts() {
        out.constants.insert("text".to_string(), json!(texts));
    }
}

/// Shape, inset, stack and arrow options resolved through `MarkStyle`.
const SHAPE_OPTION_KEYS: &[&str] = &[
    "insetTop",
    "insetRight",
    "insetBottom",
    "insetLeft",
    "insetStart",
    "insetEnd",
    "bend",
    "sweep",
    "headAngle",
    "headLength",
    "offset",
    "order",
    "reverse",
    "interval",
    "symbol",
    "rotate",
    "lineAnchor",
    "textAnchor",
    "lineHeight",
    "lineWidth",
    "textOverflow",
    "monospace",
    "fontWeight",
    "fontStyle",
    "ci",
    "precision",
    "select",
];

/// Options compared as the file writes them.
const WHOLE_OPTION_KEYS: &[&str] = &["tip", "clip"];

fn as_json(value: &SpecValue) -> Value {
    match value {
        SpecValue::Bool(on) => json!(on),
        SpecValue::Integer(number) => json!(number),
        SpecValue::Float(number) => json!(number),
        SpecValue::String(word) => json!(word),
        SpecValue::Array(held) => held.iter().map(as_json).collect(),
        SpecValue::Object(held) => held
            .iter()
            .map(|(key, value)| (key.clone(), as_json(value)))
            .collect(),
        _ => Value::Null,
    }
}

/// The paint, line and shape options `mark` sets to one value, where its
/// renderer reads them. `brightfield-render`'s option probe holds each to
/// changing what is drawn, so what is reported here is the value the mark was
/// given.
fn painted(mark: &Mark, params: &IndexMap<String, ParamNode>, out: &mut Encoded) {
    let resolve = |key: &str| match mark.options.get(key) {
        Some(ValueOrParamRef::Value(value)) => Some(value),
        Some(ValueOrParamRef::Param(param)) => match params.get(&param.0) {
            Some(ParamNode::Value(value)) => Some(value),
            _ => None,
        },
        None => None,
    };
    for key in PAINT_OPTION_KEYS
        .iter()
        .chain(LINE_OPTION_KEYS)
        .chain(SHAPE_OPTION_KEYS)
    {
        let Some(written) = resolve(key) else {
            continue;
        };
        if !mark_option_is_consumed_by(mark.kind.wire_name(), key)
            || paint_option_reads(key, written) != Some(true)
        {
            continue;
        }
        let takes_a_column = matches!(
            *key,
            "fillOpacity" | "strokeOpacity" | "strokeWidth" | "rotate"
        );
        let value = match written {
            _ if takes_a_column => match NumberOrColumn::read(written) {
                Some(NumberOrColumn::Number(number)) => json!(number),
                _ => continue,
            },
            _ if *key == "symbol" => match SymbolOrColumn::read(written) {
                Some(SymbolOrColumn::Constant(_)) => match written {
                    SpecValue::String(s) => json!(s),
                    _ => continue,
                },
                _ => continue,
            },
            SpecValue::Null => Value::Null,
            SpecValue::Bool(on) => json!(on),
            SpecValue::Integer(number) => json!(number),
            SpecValue::Float(number) => json!(number),
            // A word after `z` is a column.
            SpecValue::String(word) if *key != "z" => json!(word),
            _ => continue,
        };
        out.constants.insert((*key).to_string(), value);
    }
    // Options whose whole value is read, whatever shape it has.
    for key in WHOLE_OPTION_KEYS {
        if mark_option_is_consumed_by(mark.kind.wire_name(), key) {
            if let Some(value) = resolve(key) {
                out.constants.insert((*key).to_string(), as_json(value));
            }
        }
    }
    for key in ["rx", "ry"] {
        if !mark_option_is_consumed_by(mark.kind.wire_name(), key) {
            continue;
        }
        match resolve(key) {
            Some(SpecValue::Integer(n)) if *n >= 0 => {
                out.constants.insert(key.to_string(), json!(n));
            }
            Some(SpecValue::Float(f)) if f.is_finite() && *f >= 0.0 => {
                out.constants.insert(key.to_string(), json!(f));
            }
            _ => {}
        }
    }
    if mark.kind == MarkKind::Frame {
        if let Some(SpecValue::String(word)) = resolve("anchor") {
            if brightfield_spec::layout::FrameEdge::from_wire(word).is_some() {
                out.constants.insert("anchor".to_string(), json!(word));
            }
        }
    }
    if matches!(
        mark.kind,
        MarkKind::AxisX
            | MarkKind::AxisY
            | MarkKind::AxisFx
            | MarkKind::AxisFy
            | MarkKind::GridX
            | MarkKind::GridY
            | MarkKind::GridFx
            | MarkKind::GridFy
    ) {
        for key in [
            "anchor",
            "color",
            "frameAnchor",
            "inset",
            "insetTop",
            "insetBottom",
            "insetLeft",
            "insetRight",
            "ticks",
            "tickSpacing",
            "tickSize",
            "tickPadding",
            "tickRotate",
            "tickFormat",
            "label",
            "labelAnchor",
            "labelArrow",
            "labelOffset",
            "fontSize",
            "textStroke",
            "textStrokeOpacity",
            "textStrokeWidth",
        ] {
            if !mark_option_is_consumed_by(mark.kind.wire_name(), key) {
                continue;
            }
            if let Some(val) = resolve(key) {
                let encoded = match val {
                    SpecValue::Null => Value::Null,
                    SpecValue::Bool(b) => json!(b),
                    SpecValue::Integer(n) => json!(n),
                    SpecValue::Float(f) => json!(f),
                    SpecValue::String(s) => json!(s),
                    SpecValue::Array(items) => {
                        let arr: Vec<Value> = items
                            .iter()
                            .filter_map(|item| match item {
                                SpecValue::Integer(n) => Some(json!(n)),
                                SpecValue::Float(f) => Some(json!(f)),
                                SpecValue::String(s) => Some(json!(s)),
                                _ => None,
                            })
                            .collect();
                        Value::Array(arr)
                    }
                    _ => continue,
                };
                out.constants.insert(key.to_string(), encoded);
            }
        }
    }
}

/// The paint and line options read from a column, with the column.
fn painted_columns(kind: MarkKind, style: &MarkStyle) -> Vec<(&'static str, &str)> {
    let series = match &style.series {
        Series::Column(column) => Some(column.as_str()),
        _ => None,
    };
    let order_col = style
        .order
        .as_ref()
        .and_then(brightfield_spec::layout::StackOrder::column);
    [
        (
            "fillOpacity",
            style.fill_opacity.as_ref().and_then(NumberOrColumn::column),
        ),
        (
            "strokeOpacity",
            style
                .stroke_opacity
                .as_ref()
                .and_then(NumberOrColumn::column),
        ),
        (
            "strokeWidth",
            style.stroke_width.as_ref().and_then(NumberOrColumn::column),
        ),
        ("z", series),
        ("order", order_col),
        (
            "rotate",
            style.rotate.as_ref().and_then(NumberOrColumn::column),
        ),
        (
            "symbol",
            style.symbol.as_ref().and_then(SymbolOrColumn::column),
        ),
    ]
    .into_iter()
    .filter(|(option, _)| mark_option_is_consumed_by(kind.wire_name(), option))
    .filter_map(|(option, column)| Some((option, column?)))
    .collect()
}

/// A colour as `#rrggbb`, with its opacity when it is not solid.
#[must_use]
pub fn hex(c: [f32; 4]) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let solid = format!("#{:02x}{:02x}{:02x}", byte(c[0]), byte(c[1]), byte(c[2]));
    if byte(c[3]) == 255 {
        solid
    } else {
        format!("{solid}{:02x}", byte(c[3]))
    }
}

/// A column's values as the capture writes them: an instant in milliseconds, an
/// outline as the box round it.
#[must_use]
pub fn values(column: &ArrayRef) -> Vec<Value> {
    let each = |f: &dyn Fn(usize) -> Value| -> Vec<Value> {
        (0..column.len())
            .map(|i| if column.is_null(i) { Value::Null } else { f(i) })
            .collect()
    };
    match column.data_type() {
        DataType::Boolean => {
            let a = column.as_boolean();
            each(&|i| json!(a.value(i)))
        }
        DataType::Date32 | DataType::Date64 | DataType::Timestamp(_, _) => {
            match cast(column, &DataType::Timestamp(TimeUnit::Millisecond, None)) {
                Ok(a) => {
                    let a = a.as_primitive::<TimestampMillisecondType>().clone();
                    each(&|i| json!(a.value(i)))
                }
                Err(_) => each(&|i| shown(column, i)),
            }
        }
        t if t.is_numeric() => match cast(column, &DataType::Float64) {
            Ok(a) => {
                let a = a.as_primitive::<Float64Type>().clone();
                each(&|i| json!(a.value(i)))
            }
            Err(_) => each(&|i| shown(column, i)),
        },
        // An outline read as DuckDB stores it, in well-known binary.
        DataType::Binary | DataType::LargeBinary | DataType::BinaryView => {
            match cast(column, &DataType::LargeBinary) {
                Ok(a) => {
                    let a: LargeBinaryArray = a.as_binary::<i64>().clone();
                    each(&|i| {
                        binary_box(a.value(i)).map_or_else(|| shown(column, i), Value::String)
                    })
                }
                Err(_) => each(&|i| shown(column, i)),
            }
        }
        _ => each(&|i| shown(column, i)),
    }
}

fn shown(column: &ArrayRef, i: usize) -> Value {
    let text = array_value_to_string(column, i).unwrap_or_default();
    if text.starts_with('{') && text.contains("\"coordinates\"") {
        if let Some(b) = serde_json::from_str::<Value>(&text)
            .ok()
            .as_ref()
            .and_then(outline_box)
        {
            return Value::String(b);
        }
    }
    Value::String(text)
}

const NO_BOX: [f64; 4] = [
    f64::INFINITY,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
];

fn widen(b: &mut [f64; 4], x: f64, y: f64) {
    *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
}

/// A box as the capture writes one, an outline with no points included.
fn box_text(b: [f64; 4]) -> String {
    if b == NO_BOX {
        return "box Infinity Infinity -Infinity -Infinity".to_string();
    }
    format!("box {:.4} {:.4} {:.4} {:.4}", b[0], b[1], b[2], b[3])
}

/// The box round a GeoJSON geometry.
fn outline_box(geometry: &Value) -> Option<String> {
    fn visit(v: &Value, b: &mut [f64; 4]) {
        let Some(items) = v.as_array() else { return };
        if let (Some(x), Some(y)) = (
            items.first().and_then(Value::as_f64),
            items.get(1).and_then(Value::as_f64),
        ) {
            widen(b, x, y);
        } else {
            items.iter().for_each(|i| visit(i, b));
        }
    }
    let mut b = NO_BOX;
    visit(geometry.get("coordinates")?, &mut b);
    Some(box_text(b))
}

/// The box round a two-dimensional geometry in little-endian well-known binary,
/// the form DuckDB writes.
fn binary_box(bytes: &[u8]) -> Option<String> {
    fn count(at: &mut &[u8]) -> Option<u32> {
        let (head, rest) = at.split_first_chunk::<4>()?;
        *at = rest;
        Some(u32::from_le_bytes(*head))
    }
    fn number(at: &mut &[u8]) -> Option<f64> {
        let (head, rest) = at.split_first_chunk::<8>()?;
        *at = rest;
        Some(f64::from_le_bytes(*head))
    }
    fn points(at: &mut &[u8], n: u32, b: &mut [f64; 4]) -> Option<()> {
        for _ in 0..n {
            let (x, y) = (number(at)?, number(at)?);
            widen(b, x, y);
        }
        Some(())
    }
    fn geometry(at: &mut &[u8], b: &mut [f64; 4]) -> Option<()> {
        let (1, rest) = at.split_first()? else {
            return None;
        };
        *at = rest;
        match count(at)? {
            1 => points(at, 1, b)?,
            2 => {
                let n = count(at)?;
                points(at, n, b)?;
            }
            3 => {
                for _ in 0..count(at)? {
                    let n = count(at)?;
                    points(at, n, b)?;
                }
            }
            4..=7 => {
                for _ in 0..count(at)? {
                    geometry(at, b)?;
                }
            }
            _ => return None,
        }
        Some(())
    }
    let (mut at, mut b) = (bytes, NO_BOX);
    geometry(&mut at, &mut b)?;
    Some(box_text(b))
}

/// A plot's scales under the names Mosaic gives them.
#[must_use]
pub fn scales(plot: &PlotHandle) -> BTreeMap<String, Scale> {
    let mut out = BTreeMap::new();
    if let Some(p) = plot.scales.projection() {
        // A conic keeps its name whichever parallels it is cut at.
        let p = match p {
            Projection::Conic(conic) => conic.kind.named(),
            named => named,
        };
        out.insert(
            "projection".to_string(),
            Scale {
                kind: format!("{p:?}").to_lowercase(),
                domain: Vec::new(),
            },
        );
    }
    let named = [
        ("x", Channel::X),
        ("y", Channel::Y),
        ("r", Channel::R),
        ("color", Channel::Fill),
        ("color", Channel::Stroke),
        ("symbol", Channel::Symbol),
    ];
    for (name, channel) in named {
        if (name == "x" || name == "y") && plot.scales.projection().is_some() {
            continue;
        }
        if let Some(s) = plot.scales.get(channel) {
            out.entry(name.to_string()).or_insert_with(|| scale(s));
        }
    }
    out
}

fn scale(s: &Drawn) -> Scale {
    let ends = |lo: f64, hi: f64| vec![json!(lo), json!(hi)];
    let names = |c: &[String]| c.iter().map(|c| json!(c)).collect();
    let (kind, domain) = match s {
        Drawn::Linear {
            domain_min,
            domain_max,
            ..
        }
        | Drawn::Sequential {
            domain_min,
            domain_max,
            ..
        } => ("linear", ends(*domain_min, *domain_max)),
        Drawn::Log {
            domain_min,
            domain_max,
            ..
        }
        | Drawn::LogSequential {
            domain_min,
            domain_max,
            ..
        } => ("log", ends(*domain_min, *domain_max)),
        Drawn::Symlog {
            domain_min,
            domain_max,
            ..
        } => ("symlog", ends(*domain_min, *domain_max)),
        Drawn::Pow {
            domain_min,
            domain_max,
            ..
        } => ("pow", ends(*domain_min, *domain_max)),
        Drawn::Sqrt {
            domain_min,
            domain_max,
            bent,
            ..
        } => (
            bent.map_or("pow", |curve| curve_kind(curve.kind)),
            ends(*domain_min, *domain_max),
        ),
        Drawn::Ramp(ramp) => {
            let curve = &ramp.curve;
            let kind = match (curve.pivot.is_some(), curve_kind(curve.kind)) {
                (true, "log") => "diverging-log",
                (true, "symlog") => "diverging-symlog",
                (true, "pow") => "diverging-pow",
                (true, _) => "diverging",
                (false, kind) => kind,
            };
            (kind, ends(curve.min, curve.max))
        }
        Drawn::Band { categories, .. } => ("band", names(categories)),
        Drawn::Colour { categories, .. } | Drawn::Symbol { categories, .. } => {
            ("ordinal", names(categories))
        }
        Drawn::Time {
            domain_min_us,
            domain_max_us,
            ..
        } => (
            "time",
            [domain_min_us, domain_max_us]
                .map(|us| json!((*us as f64 / 1000.0).round() as i64))
                .to_vec(),
        ),
        Drawn::Diverging {
            domain_min,
            domain_max,
            ..
        } => ("diverging", ends(*domain_min, *domain_max)),
        Drawn::Quantized {
            domain_min,
            domain_max,
            ..
        } => ("quantize", ends(*domain_min, *domain_max)),
        // Mosaic turns quantiles into a threshold scale, whose domain is the
        // cuts between steps. Ours holds the lowest and highest value as well.
        Drawn::Quantile { thresholds, .. } => (
            "threshold",
            thresholds
                .iter()
                .skip(1)
                .take(thresholds.len().saturating_sub(2))
                .map(|t| json!(t))
                .collect(),
        ),
    };
    Scale {
        kind: kind.to_string(),
        domain,
    }
}

/// What Mosaic calls a scale along `curve`: a square root is a power.
fn curve_kind(curve: ScaleType) -> &'static str {
    match curve {
        ScaleType::Log => "log",
        ScaleType::Symlog => "symlog",
        ScaleType::Pow | ScaleType::Sqrt => "pow",
        _ => "linear",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_numbered_cell_is_placed_at_its_middle() {
        let row = |v: f64| vec![json!(v), json!(v)];
        let cells = [json!(0), json!(3)];
        assert_eq!(
            cell_centres(&cells, &row(4.0), [&row(10.0), &row(18.0)]),
            [json!(11.0), json!(17.0)]
        );
        assert_eq!(
            cell_centres(&cells, &row(0.0), [&row(10.0), &row(18.0)]),
            [Value::Null, Value::Null]
        );
    }
}

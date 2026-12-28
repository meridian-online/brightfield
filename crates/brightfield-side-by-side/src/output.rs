//! What a program encoded for one example: the shape `scripts/mosaic-capture`
//! writes for Mosaic, and the columns of values both sides are compared as.

use std::path::Path;

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Mosaic's side of one example.
#[derive(Debug, Clone, Deserialize)]
pub struct Output {
    pub example: String,
    pub plots: Vec<Plot>,
    #[serde(default)]
    pub inputs: Vec<Input>,
    #[serde(default)]
    pub actions: Vec<Action>,
}

/// One plot, in the order the spec writes them.
#[derive(Debug, Clone, Deserialize)]
pub struct Plot {
    pub marks: Vec<Mark>,
    pub scales: IndexMap<String, Scale>,
}

/// One mark, in the order its plot writes them.
#[derive(Debug, Clone, Deserialize)]
pub struct Mark {
    #[serde(rename = "type")]
    pub kind: String,
    pub channels: IndexMap<String, Channel>,
    pub grid: Option<Grid>,
    pub data: Option<Data>,
}

/// A channel reads a column of the mark's rows or holds one value.
#[derive(Debug, Clone, Deserialize)]
pub struct Channel {
    pub column: Option<String>,
    #[serde(default, deserialize_with = "plain_numbers")]
    pub value: Value,
}

/// The cells a raster, heatmap, contour or density mark counts its rows in.
#[derive(Debug, Clone, Deserialize)]
pub struct Grid {
    /// Whether a cell holds how many rows fall in it, not another aggregate.
    #[serde(default)]
    pub counts: bool,
    pub bins: [f64; 2],
    pub x: Option<[f64; 2]>,
    pub y: Option<[f64; 2]>,
}

/// A mark's rows: every value of a short result, a summary of a long one.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Data {
    pub rows: usize,
    #[serde(default)]
    pub columns: IndexMap<String, Column>,
    #[serde(default)]
    pub summary: IndexMap<String, Summary>,
}

/// A column's values. An instant is held as a whole number of milliseconds and
/// any other number as a float, which is how the two are told apart.
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "CapturedColumn")]
pub struct Column {
    pub values: Vec<Value>,
}

/// What a captured column holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Holds {
    #[default]
    Value,
    /// Instants, in milliseconds.
    Time,
}

#[derive(Deserialize)]
struct CapturedColumn {
    #[serde(rename = "type", default)]
    holds: Holds,
    values: Vec<Value>,
}

impl From<CapturedColumn> for Column {
    fn from(c: CapturedColumn) -> Self {
        let time = c.holds == Holds::Time;
        Self {
            values: c.values.into_iter().map(|v| numbered(v, time)).collect(),
        }
    }
}

/// The value with its numbers as instants or as floats. JSON writes both the
/// same way, so the capture's own type says which they are.
fn numbered(v: Value, time: bool) -> Value {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(f) if time => Value::from(f.round() as i64),
            Some(f) => Value::from(f),
            None => Value::Number(n),
        },
        Value::Array(a) => a.into_iter().map(|v| numbered(v, time)).collect(),
        other => other,
    }
}

fn plain_numbers<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    Value::deserialize(d).map(|v| numbered(v, false))
}

/// What a long column is compared by.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Summary {
    #[serde(rename = "type", default)]
    pub holds: Holds,
    pub nulls: usize,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub sum: Option<f64>,
    pub distinct: Option<usize>,
    #[serde(default)]
    pub common: IndexMap<String, usize>,
}

/// A scale's kind and domain. A projection has no domain.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "CapturedScale")]
pub struct Scale {
    pub kind: String,
    pub domain: Vec<Value>,
}

#[derive(Deserialize)]
struct CapturedScale {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    time: bool,
    #[serde(default)]
    domain: Vec<Value>,
}

impl From<CapturedScale> for Scale {
    fn from(s: CapturedScale) -> Self {
        Self {
            kind: s.kind,
            domain: s.domain.into_iter().map(|v| numbered(v, s.time)).collect(),
        }
    }
}

/// An input widget and the name it writes to, plus captured table data when
/// `kind == "table"`.
#[derive(Debug, Clone, Deserialize)]
pub struct Input {
    pub kind: String,
    #[serde(rename = "as")]
    pub writes: Option<String>,
    #[serde(default)]
    pub data: Option<Data>,
}

/// One thing a person would do, and what it changed.
#[derive(Debug, Clone, Deserialize)]
pub struct Action {
    pub plot: Option<usize>,
    pub interactor: Option<usize>,
    /// Which of the plot's legends, counted as Mosaic lists them: those in the
    /// plot's own list, then those that stand alone and name it.
    pub legend: Option<usize>,
    /// The channel of the legend acted on.
    pub channel: Option<String>,
    pub input: Option<usize>,
    /// Why the capture took no action here, when it took none.
    pub left_out: Option<String>,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub selections: Vec<Selection>,
    #[serde(default)]
    pub changed: Vec<Changed>,
}

/// The value an action gave a parameter or a selection.
#[derive(Debug, Clone, Deserialize)]
pub struct Selection {
    pub name: Option<String>,
    #[serde(default)]
    pub value: Value,
    pub predicate: Option<String>,
    /// How many rows of the plot's table the predicate keeps.
    pub rows: Option<u64>,
}

/// A mark an action changed: its new rows, its new constants, or both.
#[derive(Debug, Clone, Deserialize)]
pub struct Changed {
    pub plot: usize,
    pub mark: usize,
    #[serde(default)]
    pub channels: IndexMap<String, Channel>,
    pub grid: Option<Grid>,
    pub data: Option<Data>,
}

/// Read Mosaic's output for one example.
///
/// # Errors
///
/// When the file is missing or does not hold what the capture writes.
pub fn read(path: &Path) -> Result<Output, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------- values

/// Whether two numbers are the same to one part in a million. `scale` is the
/// size of the numbers they came from, so a sum near zero is not held to its own
/// size.
fn near(a: f64, b: f64, scale: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(scale) || a == b
}

/// Whether two numbers are the same to the ten figures the capture keeps, for an
/// instant one side holds as a plain number.
fn exact(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
}

/// Whether two values are the same: instants to a millisecond, other numbers
/// nearly, everything else exactly.
#[must_use]
pub fn same_value(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => match (a.is_i64(), b.is_i64()) {
            (true, true) => (x - y).abs() <= 1.0,
            (false, false) => near(x, y, 0.0),
            _ => exact(x, y),
        },
        (None, None) => a == b || text(a) == text(b),
        _ => false,
    }
}

/// A value as text: an instant in full, any other number to six figures.
#[must_use]
pub fn text(v: &Value) -> String {
    match v {
        Value::Null => "nothing".to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_i64() => n.to_string(),
        Value::Number(n) => n.as_f64().map_or_else(|| n.to_string(), number),
        Value::Array(a) => format!("[{}]", a.iter().map(text).collect::<Vec<_>>().join(", ")),
        other => other.to_string(),
    }
}

/// A number to six significant figures.
#[must_use]
pub fn number(v: f64) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    let digits = 5 - v.abs().log10().floor() as i32;
    let rounded = if digits >= 0 {
        format!("{v:.*}", digits as usize)
    } else {
        let unit = 10f64.powi(-digits);
        format!("{:.0}", (v / unit).round() * unit)
    };
    if rounded.contains('.') {
        rounded
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    } else {
        rounded
    }
}

/// Values in one order whatever order they arrived in.
pub(crate) fn sorted(values: &[Value]) -> Vec<&Value> {
    let mut out: Vec<&Value> = values.iter().collect();
    out.sort_by(|a, b| match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        _ => text(a).cmp(&text(b)),
    });
    out
}

/// The summary the capture writes of a long column.
#[must_use]
pub fn summary(values: &[Value]) -> Summary {
    let held: Vec<&Value> = values.iter().filter(|v| !v.is_null()).collect();
    let nulls = values.len() - held.len();
    let numbers: Vec<f64> = held.iter().filter_map(|v| v.as_f64()).collect();
    if !held.is_empty() && numbers.len() == held.len() {
        // A sum of instants is past what a float adds up exactly.
        let instants: Vec<i64> = held.iter().filter_map(|v| v.as_i64()).collect();
        let (holds, sum) = if instants.len() == held.len() {
            let sum: i128 = instants.iter().map(|i| i128::from(*i)).sum();
            (Holds::Time, sum as f64)
        } else {
            (Holds::Value, numbers.iter().sum())
        };
        return Summary {
            holds,
            nulls,
            min: numbers.iter().copied().reduce(f64::min),
            max: numbers.iter().copied().reduce(f64::max),
            sum: Some(sum),
            ..Summary::default()
        };
    }
    let mut counts: IndexMap<String, usize> = IndexMap::new();
    for v in held {
        *counts.entry(text(v)).or_default() += 1;
    }
    counts.sort_by(|a, m, b, n| n.cmp(m).then(a.cmp(b)));
    Summary {
        nulls,
        distinct: Some(counts.len()),
        common: counts.into_iter().take(5).collect(),
        ..Summary::default()
    }
}

fn same_summary(a: &Summary, b: &Summary, rows: usize) -> bool {
    let instants = [a, b].map(|s| s.holds == Holds::Time);
    // `of` is how many values a figure adds up: a millisecond for each.
    let close = |x: Option<f64>, y: Option<f64>, scale: f64, of: usize| match (x, y) {
        (Some(x), Some(y)) if instants == [true, true] => (x - y).abs() <= of as f64,
        (Some(x), Some(y)) if instants == [false, false] => near(x, y, scale),
        (Some(x), Some(y)) => exact(x, y),
        (None, None) => true,
        _ => false,
    };
    // A sum of large numbers that cancel is only as exact as those numbers.
    let size = a.min.unwrap_or(0.0).abs().max(a.max.unwrap_or(0.0).abs()) * (rows as f64).sqrt();
    a.nulls == b.nulls
        && close(a.min, b.min, 0.0, 1)
        && close(a.max, b.max, 0.0, 1)
        && close(a.sum, b.sum, size, rows)
        && a.distinct == b.distinct
        && a.common == b.common
}

/// One column of Mosaic's rows, in whichever form it was kept.
pub enum Kept<'a> {
    Whole(&'a [Value]),
    Summed(&'a Summary, usize),
}

impl Data {
    #[must_use]
    pub fn column(&self, name: &str) -> Option<Kept<'_>> {
        self.columns
            .get(name)
            .map(|c| Kept::Whole(&c.values))
            .or_else(|| self.summary.get(name).map(|s| Kept::Summed(s, self.rows)))
    }
}

impl Kept<'_> {
    /// Whether `values` are the same set of values.
    #[must_use]
    pub fn holds(&self, values: &[Value]) -> bool {
        match self {
            Self::Whole(mine) => {
                mine.len() == values.len()
                    && sorted(mine)
                        .iter()
                        .zip(sorted(values))
                        .all(|(a, b)| same_value(a, b))
            }
            Self::Summed(mine, rows) => {
                *rows == values.len() && same_summary(mine, &summary(values), *rows)
            }
        }
    }

    /// Whether every value is the same one.
    #[must_use]
    pub fn one_value(&self) -> bool {
        match self {
            Self::Whole(values) => values.windows(2).all(|w| same_value(&w[0], &w[1])),
            Self::Summed(s, _) => s.min.is_some() && s.min == s.max || s.distinct == Some(1),
        }
    }

    /// The column in a line of text.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Whole(values) => describe(values),
            Self::Summed(s, rows) => describe_summary(s, *rows),
        }
    }
}

/// A column in a line of text that changes when any of its values does.
#[must_use]
pub fn describe(values: &[Value]) -> String {
    let all = sorted(values).into_iter().map(text).collect::<Vec<_>>();
    if values.len() <= 3 {
        return all.join(", ");
    }
    let digest = Sha256::digest(all.join("\n").as_bytes());
    let short: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!(
        "{} (#{short})",
        describe_summary(&summary(values), values.len())
    )
}

fn describe_summary(s: &Summary, rows: usize) -> String {
    let nulls = if s.nulls > 0 {
        format!(", {} empty", s.nulls)
    } else {
        String::new()
    };
    let figure = |v: f64| match s.holds {
        Holds::Time => format!("{v:.0}"),
        Holds::Value => number(v),
    };
    match (s.min, s.max, s.sum) {
        (Some(min), Some(max), Some(sum)) => format!(
            "{rows} values, {} to {}, sum {}{nulls}",
            figure(min),
            figure(max),
            figure(sum)
        ),
        _ => {
            let common: Vec<String> = s
                .common
                .iter()
                .take(3)
                .map(|(v, n)| format!("{v} x{n}"))
                .collect();
            format!(
                "{rows} values, {} different: {}{nulls}",
                s.distinct.unwrap_or(0),
                common.join(", ")
            )
        }
    }
}

/// One column as each side holds it.
pub type Sides<'a> = (&'a [Value], &'a [Value]);

/// Whether two sets of rows pair their values the same way, given that each
/// column holds the same values. `columns` are the pairs to compare.
#[must_use]
pub fn same_rows(columns: &[Sides<'_>]) -> bool {
    let rows = |side: fn(&Sides<'_>, usize) -> String| {
        let n = columns.first().map_or(0, |c| c.0.len());
        let mut out: Vec<String> = (0..n)
            .map(|i| {
                columns
                    .iter()
                    .map(|c| side(c, i))
                    .collect::<Vec<_>>()
                    .join("\u{1f}")
            })
            .collect();
        out.sort_unstable();
        out
    };
    rows(|c, i| text(&c.0[i])) == rows(|c, i| text(&c.1[i]))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn instants_are_held_to_a_millisecond_and_numbers_to_a_millionth() {
        let at = 1_767_225_600_000_i64;
        assert!(same_value(&json!(at), &json!(at + 1)));
        assert!(!same_value(&json!(at), &json!(at + 600_000)));
        assert!(same_value(&json!(at as f64), &json!((at + 600_000) as f64)));
        assert!(!same_value(&json!(at), &json!((at + 600_000) as f64)));
    }

    #[test]
    fn a_long_column_of_instants_one_of_them_moved_is_another_column() {
        let at = 1_767_225_600_000_i64;
        let column = |last: i64| -> Vec<Value> {
            (0..1000)
                .map(|i| json!(at + i * 60_000))
                .chain([json!(at + last)])
                .collect()
        };
        let (kept, moved) = (summary(&column(30_000)), column(90_000));
        assert!(Kept::Summed(&kept, 1001).holds(&column(30_000)));
        assert!(!Kept::Summed(&kept, 1001).holds(&moved));
    }

    #[test]
    fn the_captured_type_says_whether_a_number_is_an_instant() {
        let read = |kind: &str| -> Column {
            serde_json::from_value(json!({ "type": kind, "values": [1000, null] }))
                .expect("a column reads")
        };
        assert!(read("time").values[0].is_i64());
        assert!(!read("value").values[0].is_i64());
    }
}

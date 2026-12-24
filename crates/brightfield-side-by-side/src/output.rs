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
    #[serde(default)]
    pub value: Value,
}

/// The cells a raster, heatmap, contour or density mark counts its rows in.
#[derive(Debug, Clone, Deserialize)]
pub struct Grid {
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

#[derive(Debug, Clone, Deserialize)]
pub struct Column {
    pub values: Vec<Value>,
}

/// What a long column is compared by.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Summary {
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
pub struct Scale {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub domain: Vec<Value>,
}

/// An input widget and the name it writes to.
#[derive(Debug, Clone, Deserialize)]
pub struct Input {
    pub kind: String,
    #[serde(rename = "as")]
    pub writes: Option<String>,
}

/// One thing a person would do, and what it changed.
#[derive(Debug, Clone, Deserialize)]
pub struct Action {
    pub plot: Option<usize>,
    pub interactor: Option<usize>,
    pub legend: Option<usize>,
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

/// Whether two values are the same: numbers nearly, everything else exactly.
#[must_use]
pub fn same_value(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => near(a, b, 0.0),
        (None, None) => a == b || text(a) == text(b),
        _ => false,
    }
}

/// A value as text, a number to six figures.
#[must_use]
pub fn text(v: &Value) -> String {
    match v {
        Value::Null => "nothing".to_string(),
        Value::String(s) => s.clone(),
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
        return Summary {
            nulls,
            min: numbers.iter().copied().reduce(f64::min),
            max: numbers.iter().copied().reduce(f64::max),
            sum: Some(numbers.iter().sum()),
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
    let close = |x: Option<f64>, y: Option<f64>, scale: f64| match (x, y) {
        (Some(x), Some(y)) => near(x, y, scale),
        (None, None) => true,
        _ => false,
    };
    // A sum of large numbers that cancel is only as exact as those numbers.
    let size = a.min.unwrap_or(0.0).abs().max(a.max.unwrap_or(0.0).abs()) * (rows as f64).sqrt();
    a.nulls == b.nulls
        && close(a.min, b.min, 0.0)
        && close(a.max, b.max, 0.0)
        && close(a.sum, b.sum, size)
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
    match (s.min, s.max, s.sum) {
        (Some(min), Some(max), Some(sum)) => format!(
            "{rows} values, {} to {}, sum {}{nulls}",
            number(min),
            number(max),
            number(sum)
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

/// Whether two sets of rows pair their values the same way, given that each
/// column holds the same values. `columns` are the pairs to compare.
#[must_use]
pub fn same_rows(columns: &[(&[Value], &[Value])]) -> bool {
    let rows = |side: fn(&(&[Value], &[Value]), usize) -> String| {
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

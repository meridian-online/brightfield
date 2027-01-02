//! The SQL of a `bin` with options: Mosaic's `binHistogram` over numbers and
//! its `binDate` over dates.
//!
//! Both cut by the column's whole extent, read from the table and not from the
//! rows a brush keeps, so bars do not re-bin while a brush is dragged.
//!
//! Where Mosaic's documentation and its code part, this follows the
//! documentation. `interval: number` and `interval: date` are documented, and
//! the code passes both on as units of time, which DuckDB refuses. Here
//! `number` cuts numbers, over a date column its time in milliseconds, and
//! `date` picks a unit from the extent.

use brightfield_spec::ast::{BinOperand, Mark, MarkData, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::ScaleCurve;
use brightfield_spec::transform::{utc_time, BinOptions};

use crate::ir::zoned_instant;
use crate::lower::{
    bin_edge, bin_spec_field, bin_step_layers, quoted_name, BinSpecField, SourceFacts,
};

/// Mosaic's `steps` hint for numbers and for dates.
const NUMBER_STEPS: f64 = 25.0;
const DATE_STEPS: f64 = 40.0;

/// A binned channel as SQL.
pub(crate) struct Bin {
    /// Columns worked out once beneath the edges, each `<expression> AS <name>`.
    pub scheme: Vec<String>,
    /// The low edge, moved along by the spec's `offset`.
    pub low: String,
    /// The low edge of the bin after it. `offset` does not move it: Mosaic
    /// writes this edge as offset 1 whatever the spec's own is.
    pub high: String,
}

/// What [`bin`] cuts.
pub(crate) struct Binned<'a> {
    /// The table the extent is read from.
    pub table: &'a str,
    /// The channel, which names the scheme's columns.
    pub channel: &'a str,
    /// The value over the table's rows.
    pub value: &'a str,
    /// The column the rows above the scheme hold that value in.
    pub column: &'a str,
    pub options: &'a BinOptions,
    /// Whether the value is a date or a time.
    pub is_date: bool,
    /// Whether the value is a time with a zone. It is cut in UTC, as its axis is
    /// drawn, and by way of a time without one: `time_bucket` over a time with a
    /// zone is a function of an extension, which DuckDB would have to download.
    pub is_zoned: bool,
    pub scale: ScaleCurve,
}

/// The two edges of the bin each row falls in.
pub(crate) fn bin(of: &Binned<'_>) -> Bin {
    let offset = of.options.offset.unwrap_or(0.0);
    let time = if of.is_zoned {
        utc_time(of.column)
    } else {
        of.column.to_string()
    };
    let edge = |sql: String| {
        if of.is_zoned {
            zoned_instant(&format!("epoch_us({sql})"))
        } else {
            sql
        }
    };
    match of.options.interval.as_deref() {
        Some("number") => numbers(of, offset),
        None if !of.is_date => numbers(of, offset),
        None | Some("date") => {
            let by = quoted_name(&format!("__bf_bin_step_{}", of.channel));
            let steps = of.options.steps.unwrap_or(DATE_STEPS);
            let low = format!("time_bucket({by}, {time})");
            Bin {
                scheme: vec![format!("{} AS {by}", date_step(of.table, of.value, steps))],
                high: edge(format!("({low} + {by})")),
                low: edge(if offset == 0.0 {
                    low
                } else {
                    format!("({low} + {by} * {offset})")
                }),
            }
        }
        Some(unit) => {
            let step = of.options.step.unwrap_or(1.0);
            let low = format!("time_bucket(INTERVAL '{step} {unit}', {time})");
            Bin {
                scheme: Vec::new(),
                high: edge(format!("({low} + INTERVAL '{step} {unit}')")),
                low: edge(if offset == 0.0 {
                    low
                } else {
                    format!("({low} + INTERVAL '{} {unit}')", offset * step)
                }),
            }
        }
    }
}

fn numbers(of: &Binned<'_>, offset: f64) -> Bin {
    let lo = quoted_name(&format!("__bf_bin_lo_{}", of.channel));
    let step = quoted_name(&format!("__bf_bin_step_{}", of.channel));
    let number = |value: &str| {
        // A log axis has no place for a value at or below zero.
        if of.scale.kind.drops_nonpositive() {
            format!("(CASE WHEN {value} > 0 THEN {value} END)")
        } else {
            value.to_string()
        }
    };
    let scheme = NumberScheme {
        steps: of.options.steps.unwrap_or(NUMBER_STEPS),
        step: of.options.step,
        minstep: of.options.minstep.unwrap_or(0.0),
        nice: of.options.nice.unwrap_or(true),
    };
    let field = |field| bin_spec_field(of.table, &number(of.value), &scheme, field, of.scale);
    let value = number(of.column);
    Bin {
        scheme: vec![
            format!("{} AS {lo}", field(BinSpecField::Min)),
            format!("{} AS {step}", field(BinSpecField::Alpha)),
        ],
        low: bin_edge(&value, &lo, &step, offset, of.scale),
        high: bin_edge(&value, &lo, &step, 1.0, of.scale),
    }
}

/// How a run of numbers is cut: `binSpec`'s options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NumberScheme {
    /// A hint at how many bins.
    pub steps: f64,
    /// The exact width of a bin.
    pub step: Option<f64>,
    /// The narrowest a bin may be.
    pub minstep: f64,
    /// Whether the edges fall on round numbers.
    pub nice: bool,
}

impl NumberScheme {
    /// The scheme of a bin with nothing but a `steps:` hint.
    pub(crate) fn hinted(steps: f64) -> Self {
        Self {
            steps,
            step: None,
            minstep: 0.0,
            nice: true,
        }
    }
}

const SECOND: f64 = 1000.0;
const MINUTE: f64 = SECOND * 60.0;
const HOUR: f64 = MINUTE * 60.0;
const DAY: f64 = HOUR * 24.0;
const YEAR: f64 = DAY * 365.0;

/// Mosaic's table of the lengths of time a date bin may take, each with its
/// length in milliseconds.
const DATE_UNITS: &[(&str, f64)] = &[
    ("1 second", SECOND),
    ("5 second", SECOND * 5.0),
    ("15 second", SECOND * 15.0),
    ("30 second", SECOND * 30.0),
    ("1 minute", MINUTE),
    ("5 minute", MINUTE * 5.0),
    ("15 minute", MINUTE * 15.0),
    ("30 minute", MINUTE * 30.0),
    ("1 hour", HOUR),
    ("3 hour", HOUR * 3.0),
    ("6 hour", HOUR * 6.0),
    ("12 hour", HOUR * 12.0),
    ("1 day", DAY),
    ("7 day", DAY * 7.0),
    ("1 month", DAY * 30.0),
    ("3 month", DAY * 90.0),
    ("1 year", YEAR),
];

/// Mosaic's `timeInterval` as a scalar subquery giving an `INTERVAL`: the
/// length nearest `span / steps` by ratio, a round count of years past the
/// table's end, and of milliseconds or microseconds before its start.
fn date_step(table: &str, value: &str, steps: f64) -> String {
    let span = |unit: f64| {
        format!(
            "SELECT lo, hi, nullif(hi - lo, 0) / {unit}::DOUBLE AS span FROM (\
             SELECT epoch_ms(min({value})) AS lo, epoch_ms(max({value})) AS hi FROM {}{}\
             ) AS _b0",
            quoted_name(table),
            crate::render::source_alias(value)
        )
    };
    let mut cases = String::new();
    for pair in DATE_UNITS.windows(2) {
        let [(unit, length), (_, next)] = pair else {
            continue;
        };
        cases.push_str(&format!(
            "WHEN target / {length} < {next} / target THEN INTERVAL '{unit}' "
        ));
    }
    format!(
        "(SELECT CASE WHEN span IS NULL THEN INTERVAL '1 day' \
         WHEN target < {SECOND} THEN CASE WHEN step >= 1 THEN to_milliseconds(step) \
         ELSE to_microseconds(CAST(step * 1000 AS BIGINT)) END \
         {cases}WHEN target < {YEAR} THEN INTERVAL '1 year' \
         ELSE to_years(CAST((SELECT step FROM ({years}) AS _by) AS INTEGER)) END \
         FROM (SELECT span, step, span / {steps} AS target FROM ({ms}) AS _bm) AS _bt)",
        ms = bin_step_layers(&span(1.0), steps, 0.0),
        years = bin_step_layers(&span(YEAR), steps, 0.0),
    )
}

/// Each binned value whose type decides how it is cut, as the table it is read
/// from and its SQL. The engine asks DuckDB which are dates and hands the
/// answer back as [`crate::lower::SourceFacts::dates`].
#[must_use]
pub fn binned_operands(spec: &Spec, facts: &SourceFacts) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for mark in crate::emit::collect_marks(spec) {
        let Some(MarkData::From { source, .. }) = &mark.data else {
            continue;
        };
        for value in mark.options.values() {
            let sql = match value {
                ValueOrParamRef::Value(SpecValue::Bin { operand, .. }) => Some(operand.sql()),
                ValueOrParamRef::Value(SpecValue::Transform(t)) => {
                    t.as_bin().and_then(|(operand, _)| operand.to_sql())
                }
                _ => None,
            };
            if let Some(sql) = sql {
                let operand = (facts.table(source, &spec.params).to_string(), sql);
                if !found.contains(&operand) {
                    found.push(operand);
                }
            }
        }
    }
    found
}

/// The bin the parser lifted on `channel`, when it cuts dates and so is not
/// for the rect's own lowerer.
pub(crate) fn lifted_date_bin<'a>(
    mark: &'a Mark,
    channel: &str,
    dates: &std::collections::BTreeSet<(String, String)>,
) -> Option<(&'a BinOperand, BinOptions)> {
    let Some(MarkData::From { source, .. }) = &mark.data else {
        return None;
    };
    lifted_bin(mark, channel)
        .filter(|(operand, _)| dates.contains(&(source.clone(), operand.sql())))
}

/// The bin the parser lifted on `channel`, over numbers or dates.
pub(crate) fn lifted_bin<'a>(
    mark: &'a Mark,
    channel: &str,
) -> Option<(&'a BinOperand, BinOptions)> {
    match mark.options.get(channel)? {
        ValueOrParamRef::Value(SpecValue::Bin { operand, steps }) => Some((
            operand,
            BinOptions {
                steps: steps.filter(|n| *n > 0).map(|n| n as f64),
                ..BinOptions::default()
            },
        )),
        _ => None,
    }
}

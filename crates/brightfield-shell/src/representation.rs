//! How a column's values are shown: the one rule a tile's axis, the grid and the tooltip share.
//!
//! The rule splits by who knows what. FineType's display block for the column's label says what
//! the label implies: money with two decimals, a fraction shown as a percentage, a year with no
//! grouping, a size in bytes. The column's profile says what only the data shows: the scale its
//! magnitude needs and the decimals a percentage's spread needs. The column's record says the
//! currency symbol the source wrote and how it wrote negatives, and holds the analyst's
//! preferred format, which wins over both.
//!
//! Only `$` reaches a tick format, since a chart file carries a d3-format specifier and no
//! locale. Any other symbol is named in the axis title and printed by the grid and the tooltip,
//! which are Brightfield's own surfaces. No symbol is ever made up: a column whose record names
//! none (its values mixed symbols, or it has no record yet) is shown with none.

use brightfield_engine::ColumnProfile;
use brightfield_protocol::display::Display;
use brightfield_spec::date_format::DateFormat;
use brightfield_spec::number_format::NumberFormat;

use crate::chart_kinds::is_temporal_type;
use crate::column_record::{FieldRecord, Negatives};
use crate::flat_cast::is_number_type;

/// Between a number and its unit word in the tooltip, so `2.4 bn` never wraps.
const NO_BREAK_SPACE: char = '\u{a0}';

/// En dash between a bin's low and high edges (`£2.0 bn–£2.5 bn`).
const EN_DASH: char = '\u{2013}';

/// The sign d3-format prints in front of a negative number.
const MINUS: char = '\u{2212}';

/// The magnitude at which money is scaled, and the scales, largest first.
const MONEY_SCALED_FROM: f64 = 1e4;
const MONEY_SCALES: [Scale; 3] = [
    Scale {
        divisor: 1e9,
        unit: "bn",
    },
    Scale {
        divisor: 1e6,
        unit: "m",
    },
    Scale {
        divisor: 1e3,
        unit: "k",
    },
];

/// The magnitude at which a size in bytes is scaled, and the binary scales, largest first.
const BYTES_SCALED_FROM: f64 = 1_048_576.0;
/// No `KiB`: scaling starts at a mebibyte, where `MiB` already fits.
const BYTE_SCALES: [Scale; 2] = [
    Scale {
        divisor: 1_073_741_824.0,
        unit: "GiB",
    },
    Scale {
        divisor: 1_048_576.0,
        unit: "MiB",
    },
];

/// The most decimals a percentage is given, and how many evenly spaced ticks across its spread
/// must print distinctly at the decimals it is given.
const MOST_PERCENT_DECIMALS: usize = 3;
const SPREAD_TICKS: u32 = 5;

/// How one column's values are shown on each surface.
///
/// A column the rule has nothing to say about (an unlabelled column, a label with no display
/// block, or a text column) gets [`Representation::default`], which each surface draws as it did
/// before; `unlabelled_column_has_no_representation` and
/// `a_text_column_under_a_fraction_label_stays_text` hold it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Representation {
    /// The d3-format or d3-time-format specifier a tile writes as `xTickFormat` / `yTickFormat`.
    /// For a scaled column it formats the scaled value.
    pub tick_format: Option<String>,
    /// The divisor a tile's bin applies, and the unit it leaves the values in.
    pub scale: Option<Scale>,
    /// What the axis title names: the currency symbol the ticks do not print, the scale's unit,
    /// both (`£bn`), or `%`. A label that fixes a currency, on a column with no recorded symbol,
    /// names the currency's ISO code here and nowhere else (`CHF bn`).
    pub title_unit: Option<String>,
    /// The specifier the grid prints a full value with. A money column's carries no currency
    /// symbol; [`format_cell`] adds [`Representation::symbol`].
    pub cell_format: Option<String>,
    /// The specifier the tooltip prints a value with; [`format_compact`] adds the symbol and the
    /// unit word, and on a scaled column raises the precision for a value that needs more.
    pub compact_format: Option<String>,
    /// The currency symbol the source wrote, which the grid and the tooltip print.
    pub symbol: Option<String>,
}

impl Representation {
    /// What the grid's column header names after the column: the currency symbol the source
    /// wrote, an ISO code for a fixed currency with no recorded symbol, or `%`. The grid shows
    /// full values, so it never names a scale (`bn`) or a byte unit: the header says the symbol
    /// even where a `$` tick prints it itself.
    #[must_use]
    pub fn grid_unit(&self) -> Option<String> {
        let title = self.title_unit.as_deref().unwrap_or("");
        let named = match self.scale {
            Some(scale) => title.strip_suffix(scale.unit).unwrap_or(title).trim_end(),
            None => title,
        };
        if !named.is_empty() {
            return Some(named.to_owned());
        }
        self.symbol.clone()
    }
}

/// A divisor and the unit word the divided values are in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub divisor: f64,
    /// `k`, `m` or `bn` for money; `MiB` or `GiB` for bytes.
    pub unit: &'static str,
}

/// How `column`'s values are shown, from FineType's `display` block for its label, its `record`,
/// and whether the label's cast ran on it (`cast`).
///
/// `cast` matters for a percentage: the percentage cast stores a fraction (12% is 0.12), while a
/// column DuckDB already stored as a number is never cast and holds 12. The first is printed
/// through d3-format's `%`, which multiplies by 100; the second through a plain number with the
/// sign attached.
///
/// A number format is given only to a column stored as a number, and a date format only to a
/// date, time or timestamp column. A label FineType types as text keeps its values text, so a
/// text column under a rate label gets nothing.
///
/// On a money column a `$` in the analyst's preferred format is dropped from the tick format
/// unless the record holds `$`, since only a recorded `$` reaches a tick; the grid and the
/// tooltip print the recorded symbol instead.
#[must_use]
pub fn representation_of(
    column: &ColumnProfile,
    display: Option<&Display>,
    record: Option<&FieldRecord>,
    cast: bool,
) -> Representation {
    if is_temporal_type(&column.type_name) {
        let preferred = record
            .and_then(|r| r.prefer.date_format.as_deref())
            .filter(|f| DateFormat::parse(f).is_ok());
        let labelled = display
            .and_then(|d| d.date_format.as_deref())
            .filter(|f| DateFormat::parse(f).is_ok());
        return preferred
            .or(labelled)
            .map_or_else(Representation::default, |f| Representation {
                tick_format: Some(f.to_owned()),
                cell_format: Some(f.to_owned()),
                compact_format: Some(f.to_owned()),
                ..Representation::default()
            });
    }
    if !is_number_type(&column.type_name) {
        return Representation::default();
    }
    number_representation(column, display, record, cast)
}

/// Smallest magnitude whose exponent reaches fixed-point precision in d3-format's
/// default `f` (`1e-6`); smaller magnitudes round to `"0"` under `decade_format`
/// on a log axis (`sub_micro_decimal_number_keeps_distinct_log_decades`).
const SUB_MICRO_FLOOR: f64 = 1e-6;

/// Smallest magnitude at which `to_precision` switches to positive-exponent
/// scientific notation (`1e+1`) under precision 1.
const POSITIVE_EXPONENT_FLOOR: f64 = 10.0;

/// A d3-format specifier safe for a linear axis's ticks.
///
/// With no type letter and no precision (such as `,`, which FineType assigns to
/// `decimal_number`), d3-scale's `tickFormat` infers significant digits via
/// `precisionRound` and formats as `g`, which prints ordinary tick values like
/// `-10` and `10` over `[-12, 14]` in scientific notation (`-1e+1` and `1e+1`).
/// Appending `~f` keeps the same grouping and flags while stepping by fixed
/// decimals in both Brightfield and Mosaic
/// (`decimal_number_axis_ticks_never_print_scientific_notation`).
///
/// When a column has non-zero values below `1e-6` and either never reaches `10`
/// or opens on a log axis, keeping the untyped specifier avoids rounding
/// sub-micro log decades (`1e-9`, `1e-8`, `1e-7`) to `"0"` under `f`'s default
/// six decimal places (`sub_micro_decimal_number_keeps_distinct_log_decades`).
fn axis_tick_specifier(spec: &str, column: &ColumnProfile, range: Option<(f64, f64)>) -> String {
    match NumberFormat::parse(spec) {
        Some(parsed) if !parsed.has_type() && !parsed.has_precision() => {
            let keep_general = range.is_some_and(|(lo, hi)| {
                let has_sub_micro = (lo != 0.0 && lo.abs() < SUB_MICRO_FLOOR)
                    || (hi != 0.0 && hi.abs() < SUB_MICRO_FLOOR);
                has_sub_micro
                    && (lo.abs().max(hi.abs()) < POSITIVE_EXPONENT_FLOOR
                        || crate::dashboard::opens_on_log(column))
            });
            if keep_general {
                spec.to_owned()
            } else if spec.ends_with('~') {
                format!("{spec}f")
            } else {
                format!("{spec}~f")
            }
        }
        _ => spec.to_owned(),
    }
}

/// The representation of a column stored as a number.
fn number_representation(
    column: &ColumnProfile,
    display: Option<&Display>,
    record: Option<&FieldRecord>,
    cast: bool,
) -> Representation {
    let preferred = record
        .and_then(|r| r.prefer.number_format.as_deref())
        .filter(|f| NumberFormat::parse(f).is_some());
    let labelled = display
        .and_then(|d| d.number_format.as_deref())
        .filter(|f| NumberFormat::parse(f).is_some());
    let block = labelled.and(display);
    let money = block.is_some_and(|d| d.money);
    let fraction = block.is_some_and(|d| d.fraction) && !money;
    let bytes = block.is_some_and(|d| d.bytes) && !money && !fraction;
    let symbol = record
        .and_then(|r| r.written.currency_symbol.clone())
        .filter(|s| money && !s.is_empty());
    let range = range_of(column);

    let (tick, cell, compact, scale) = if let Some(preferred) = preferred {
        let (tick, cell) = if money {
            let parts = Parts::of(preferred);
            (
                parts.with_dollar(symbol.as_deref() == Some("$") && parts.dollar),
                parts.with_dollar(false),
            )
        } else {
            (preferred.to_owned(), preferred.to_owned())
        };
        (
            axis_tick_specifier(&tick, column, range),
            cell.clone(),
            cell,
            None,
        )
    } else if let Some(labelled) = labelled {
        if fraction {
            let decimals = spread_decimals(range, if cast { 100.0 } else { 1.0 });
            let spec = if cast {
                format!(".{decimals}%")
            } else {
                format!(".{decimals}f")
            };
            (spec.clone(), spec.clone(), spec, None)
        } else if money || bytes {
            let scale = range.and_then(|r| {
                scale_of(
                    r,
                    if money {
                        &MONEY_SCALES[..]
                    } else {
                        &BYTE_SCALES[..]
                    },
                    if money {
                        MONEY_SCALED_FROM
                    } else {
                        BYTES_SCALED_FROM
                    },
                )
            });
            let mut parts = Parts::of(labelled);
            if money {
                match record.and_then(|r| r.written.negatives) {
                    Some(Negatives::Parentheses) => parts.sign = Some('('),
                    Some(Negatives::Minus) => parts.sign = None,
                    None => {}
                }
            }
            let comma = if parts.rest.contains(',') { "," } else { "" };
            let tick = Parts {
                rest: &format!("{comma}~f"),
                ..parts
            }
            .with_dollar(symbol.as_deref() == Some("$"));
            let cell = parts.with_dollar(false);
            let compact = if scale.is_some() {
                Parts {
                    rest: &format!("{comma}.1~f"),
                    ..parts
                }
                .with_dollar(false)
            } else {
                cell.clone()
            };
            (tick, cell, compact, scale)
        } else {
            (
                axis_tick_specifier(labelled, column, range),
                labelled.to_owned(),
                labelled.to_owned(),
                None,
            )
        }
    } else {
        return Representation::default();
    };

    let mut unit = String::new();
    if let Some(symbol) = &symbol {
        if !(symbol == "$" && Parts::of(&tick).dollar) {
            unit.push_str(symbol);
            // A symbol that ends in a letter or a point, `$US` or `Fr.`, is kept apart from the
            // scale word, as a currency code is.
            if scale.is_some() && symbol.ends_with(|c: char| c.is_alphabetic() || c == '.') {
                unit.push(' ');
            }
        }
    } else if let Some(code) = block.and_then(|d| d.currency.as_deref()).filter(|_| money) {
        unit.push_str(code);
        if scale.is_some() {
            unit.push(' ');
        }
    }
    if let Some(scale) = scale {
        unit.push_str(scale.unit);
    }
    // A preference is drawn as written, so the title says `%` only where its format prints one;
    // the rule's own formats print `%` for a fraction and attach it for percentage points.
    if fraction && preferred.is_none_or(|f| f.ends_with('%')) {
        unit.push('%');
    }
    Representation {
        tick_format: Some(tick),
        scale,
        title_unit: (!unit.is_empty()).then_some(unit),
        cell_format: Some(cell),
        compact_format: Some(compact),
        symbol,
    }
}

/// `value` printed in full, as the grid shows it: the cell format, the currency symbol, and a
/// percent sign attached where the format does not print one.
///
/// A representation with no number cell format, a date's among them, prints d3-format's grouped
/// default.
#[must_use]
pub fn format_cell(rep: &Representation, value: f64) -> String {
    finish(rep, rep.cell_format.as_deref(), value)
}

/// `value` printed compactly, as the tooltip shows it: divided by the scale, with the currency
/// symbol, a percent sign attached, and the unit word after a no-break space (`£2.4 bn`, or
/// `(£0.3 bn)` for an accounting negative).
///
/// The scale is the column's, which the tile's bin applies, so a value far below the column's
/// magnitude is printed with the decimals it needs for two significant digits: £40m on a column
/// in billions reads `£0.04 bn`, not `£0.0 bn`.
#[must_use]
pub fn format_compact(rep: &Representation, value: f64) -> String {
    let Some(scale) = rep.scale else {
        return finish(rep, rep.compact_format.as_deref(), value);
    };
    let scaled = value / scale.divisor;
    let spec = rep.compact_format.as_deref().map(|spec| {
        let parts = Parts::of(spec);
        let comma = if parts.rest.contains(',') { "," } else { "" };
        let decimals = significant_decimals(scaled);
        Parts {
            rest: &format!("{comma}.{decimals}~f"),
            ..parts
        }
        .with_dollar(parts.dollar)
    });
    let text = finish(rep, spec.as_deref(), scaled);
    with_unit(text, scale.unit)
}

/// Append `NO_BREAK_SPACE` + `unit` to `text`, keeping a closing parenthesis
/// on the outside for accounting negatives (`(£0.3 bn)`).
fn with_unit(mut text: String, unit: &str) -> String {
    let closing = text.ends_with(')');
    if closing {
        text.pop();
    }
    text.push(NO_BREAK_SPACE);
    text.push_str(unit);
    if closing {
        text.push(')');
    }
    text
}

/// The positive finite divisor when `expr` is a simple division of `column`
/// (plain identifier, double-quoted identifier, or dotted double-quoted struct
/// path), such as `"revenue" / 1e9`, `revenue / 1000000000`, or
/// `"category"."revenue" / 1e9`, with optional outer parentheses.
#[must_use]
pub fn scale_expression_divisor(expr: &str, column: &str) -> Option<f64> {
    let mut s = expr.trim();
    while s.starts_with('(') && s.ends_with(')') {
        let inner = &s[1..s.len() - 1];
        // Strip outer parentheses when they balance each other.
        let mut depth = 0i32;
        let mut balanced = true;
        for c in inner.chars() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth < 0 {
                        balanced = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if balanced && depth == 0 {
            s = inner.trim();
        } else {
            break;
        }
    }
    let rest = if s.starts_with('"') {
        // Parse a double-quoted SQL identifier, or a dotted sequence of
        // double-quoted identifiers for a struct leaf (`"category"."revenue"`),
        // unescaping `""` in each segment.
        let mut cursor = s;
        let mut segments = Vec::new();
        loop {
            let after_open = cursor.strip_prefix('"')?;
            let mut ident = String::new();
            let mut chars = after_open.char_indices().peekable();
            let mut end = None;
            while let Some((idx, c)) = chars.next() {
                if c == '"' {
                    if let Some(&(_, '"')) = chars.peek() {
                        chars.next();
                        ident.push('"');
                    } else {
                        end = Some(idx + 1);
                        break;
                    }
                } else {
                    ident.push(c);
                }
            }
            let end = end?;
            if ident.is_empty() {
                return None;
            }
            segments.push(ident);
            cursor = &after_open[end..];
            let trimmed = cursor.trim_start();
            if let Some(after_dot) = trimmed.strip_prefix('.') {
                cursor = after_dot.trim_start();
                if !cursor.starts_with('"') {
                    return None;
                }
            } else {
                break;
            }
        }
        if segments.join(".") != column {
            return None;
        }
        cursor
    } else if let Some(after) = s.strip_prefix(column) {
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            return None;
        }
        after
    } else {
        return None;
    };
    let rhs = rest.trim_start().strip_prefix('/')?;
    let parsed = rhs.trim().parse::<f64>().ok()?;
    (parsed.is_finite() && parsed > 0.0).then_some(parsed)
}

/// Whether `expr` is a simple division of `column` by `divisor`, such as
/// `"revenue" / 1e9` or `revenue / 1000000000` (with optional outer parentheses).
#[must_use]
pub fn matches_scale_expression(expr: &str, column: &str, divisor: f64) -> bool {
    if !divisor.is_finite() || divisor <= 0.0 {
        return false;
    }
    scale_expression_divisor(expr, column)
        .is_some_and(|parsed| (parsed - divisor).abs() <= divisor.abs() * 1e-9)
}

/// Format a histogram bin's `[low, high)` range at the bin `step`'s precision,
/// following the axis format the chart drew and the column's representation.
///
/// - When `scaled_bin` is true and `rep` carries a scale (for example a
///   generated histogram binning `"revenue" / 1e9`), `low`, `high` and `step`
///   are already in scaled units and each edge is printed with the currency
///   symbol and the scale unit after a no-break space (`£2.0\u{a0}bn\u{2013}£2.5\u{a0}bn`).
/// - Both edges share the bin step's precision with no trailing-zero trim, so
///   `2.0` beside `2.5` reads `£2.0 bn–£2.5 bn`, not `£2 bn–£2.5 bn`.
/// - On an unscaled column (or a custom written axis format), edges follow the
///   same axis rules as [`format_on_axis`], refined to the bin step's precision.
/// - When `nonlinear_bin` is true (`Log` or `Symlog` scales, where bin edges
///   sit on fractional powers of 10 rather than round linear steps), edge
///   precision uses the step's leading decimal order up to 6 decimal places,
///   switching to scientific notation for narrower steps so tiny log bins
///   never collapse to `0–0`
///   (`bin_range_formats_dollars_percentages_integers_bytes_and_unlabelled`).
#[must_use]
pub fn format_bin_range(
    rep: Option<&Representation>,
    axis: Option<&NumberFormat>,
    scaled_bin: bool,
    nonlinear_bin: bool,
    low: f64,
    high: f64,
    step: f64,
) -> String {
    let clean = |edge: f64| -> f64 {
        if edge == 0.0 || (step.is_finite() && step.abs() > 0.0 && edge.abs() <= step.abs() * 1e-9)
        {
            0.0
        } else {
            edge
        }
    };
    let low = clean(low);
    let high = clean(high);
    let clean_step = clean_bin_step(step, nonlinear_bin);
    let rep = rep.filter(|r| **r != Representation::default());

    let format_edge = |edge: f64| -> String {
        let Some(rep) = rep else {
            return match axis {
                Some(format) => format_edge_with_axis(*format, low, high, clean_step, edge),
                None => {
                    let spec = bin_edge_rest(",", low, high, clean_step, nonlinear_bin);
                    NumberFormat::parse(&spec)
                        .expect("a bin edge specifier")
                        .format(edge)
                }
            };
        };

        let stored_fraction = rep.tick_format.as_deref().is_some_and(|f| f.ends_with('%'));
        let points = rep.title_unit.as_deref() == Some("%") && !stored_fraction;
        let rule_format = rep.tick_format.as_deref().and_then(NumberFormat::parse);
        let uses_rule_format = axis.is_some() && axis.copied() == rule_format;
        let decorate = |mut text: String| {
            if let Some(symbol) = rep.symbol.as_deref().filter(|s| !text.contains(*s)) {
                text = with_symbol(&text, symbol);
            }
            if points && !text.ends_with('%') {
                text.push('%');
            }
            text
        };

        if scaled_bin {
            if let Some(scale) = rep.scale {
                if uses_rule_format || axis.is_none() {
                    let base = rep
                        .compact_format
                        .as_deref()
                        .or(rep.tick_format.as_deref())
                        .unwrap_or(",f");
                    let parts = Parts::of(base);
                    let comma = if parts.rest.contains(',') { "," } else { "" };
                    let rest = bin_edge_rest(comma, low, high, clean_step, nonlinear_bin);
                    let spec = Parts {
                        rest: &rest,
                        ..parts
                    }
                    .with_dollar(false);
                    return with_unit(finish(rep, Some(&spec), edge), scale.unit);
                }
                if let Some(format) = axis {
                    let text =
                        decorate(format_edge_with_axis(*format, low, high, clean_step, edge));
                    let has_unit_suffix =
                        text.ends_with('%') || format.format(1_000.0).contains('k');
                    return if has_unit_suffix {
                        text
                    } else {
                        with_unit(text, scale.unit)
                    };
                }
            }
        }

        if uses_rule_format {
            if let Some(rule_spec) = rep.tick_format.as_deref() {
                if rule_spec.ends_with('%') {
                    let parts = Parts::of(rule_spec);
                    let rest = bin_edge_rest(
                        "",
                        low * 100.0,
                        high * 100.0,
                        clean_step * 100.0,
                        nonlinear_bin,
                    );
                    if let Some(fixed) = rest.strip_suffix('f') {
                        let spec = Parts {
                            rest: &format!("{fixed}%"),
                            ..parts
                        }
                        .with_dollar(false);
                        return finish(rep, Some(&spec), edge);
                    }
                    let spec = Parts {
                        rest: &rest,
                        ..parts
                    }
                    .with_dollar(false);
                    return finish(rep, Some(&spec), edge * 100.0);
                }
                if rule_spec.ends_with('f')
                    || rule_spec.ends_with('d')
                    || rule_format.is_some_and(|f| !f.has_type() && !f.has_precision())
                {
                    let parts = Parts::of(rule_spec);
                    let comma = if parts.rest.contains(',') { "," } else { "" };
                    let rest = bin_edge_rest(comma, low, high, clean_step, nonlinear_bin);
                    let spec = Parts {
                        rest: &rest,
                        ..parts
                    }
                    .with_dollar(false);
                    return finish(rep, Some(&spec), edge);
                }
            }
            if let Some(format) = axis {
                return decorate(format_edge_with_axis(*format, low, high, clean_step, edge));
            }
        }

        match axis {
            Some(format) => decorate(format_edge_with_axis(*format, low, high, clean_step, edge)),
            None if stored_fraction => {
                let spec = bin_edge_rest(
                    ",",
                    low * 100.0,
                    high * 100.0,
                    clean_step * 100.0,
                    nonlinear_bin,
                );
                let text = NumberFormat::parse(&spec)
                    .expect("a bin edge specifier")
                    .format(edge * 100.0);
                format!("{text}%")
            }
            None => {
                let ungrouped = rep.tick_format.as_deref().is_some_and(|f| !f.contains(','));
                let parts = rep.tick_format.as_deref().map(Parts::of).unwrap_or(Parts {
                    align: "",
                    sign: None,
                    dollar: false,
                    rest: "",
                });
                let comma = if ungrouped { "" } else { "," };
                let rest = bin_edge_rest(comma, low, high, clean_step, nonlinear_bin);
                let spec = Parts {
                    rest: &rest,
                    ..parts
                }
                .with_dollar(false);
                decorate(
                    NumberFormat::parse(&spec)
                        .expect("a bin edge specifier")
                        .format(edge),
                )
            }
        }
    };

    format!("{}{EN_DASH}{}", format_edge(low), format_edge(high))
}

/// Format a histogram bar's row count, following an explicit non-percent,
/// non-currency precision on the count axis when written (such as `.2s` or
/// `,.0f`), and grouping thousands (`1,234`) otherwise.
#[must_use]
pub fn format_count(axis: Option<&NumberFormat>, count: u64) -> String {
    let value = count as f64;
    if let Some(format) = axis.filter(|f| {
        if !f.has_precision() {
            return false;
        }
        let sample = f.format(1.0);
        !sample.contains('%') && !sample.contains('$')
    }) {
        return format.format(value);
    }
    NumberFormat::parse(",d")
        .expect("`,d` is a d3-format specifier")
        .format(value)
}

/// Format `edge` through a written axis `format`, inferring precision from
/// `step` when the specifier names none.
fn format_edge_with_axis(
    format: NumberFormat,
    low: f64,
    high: f64,
    clean_step: f64,
    edge: f64,
) -> String {
    if clean_step > 0.0 {
        format
            .widened_for_step(clean_step)
            .unwrap_or(format)
            .tick_format(low, high, clean_step)
            .format(edge)
    } else {
        format.format(edge)
    }
}

/// The fewest decimal places (0..=12) at which `step` prints without rounding
/// error, immune to binary float subtraction dust such as `0.6 - 0.5`.
fn decimals_for_step(step: f64) -> usize {
    let step = step.abs();
    if !step.is_finite() || step == 0.0 {
        return 0;
    }
    for decimals in 0..=12 {
        let factor = 10f64.powi(decimals);
        let rounded = (step * factor).round() / factor;
        if (rounded - step).abs() <= step * 1e-9 {
            return usize::try_from(decimals).unwrap_or(0);
        }
    }
    12
}

/// The trailing `[comma].<precision><type>` specifier for a bin edge pair.
///
/// Linear bins use exact fixed-point decimals up to 12 places; non-linear
/// (`Log` / `Symlog`) bins use the step's leading decimal order up to 6 places.
/// When a positive step is narrower than that fixed-point ceiling (for example
/// a log bin from `1e-7` to `1.26e-7`), this switches to scientific notation
/// (`.<places>e`) sized to distinguish `low` and `high` rather than collapsing
/// them to `0–0`.
fn bin_edge_rest(comma: &str, low: f64, high: f64, step: f64, nonlinear_bin: bool) -> String {
    let step = step.abs();
    if !step.is_finite() || step == 0.0 {
        return format!("{comma}.0f");
    }
    let exp_step = step.log10().floor();
    let max_fixed = if nonlinear_bin { 6.0 } else { 12.0 };
    if -exp_step > max_fixed {
        let biggest = low.abs().max(high.abs());
        let exp_max = if biggest > 0.0 && biggest.is_finite() {
            biggest.log10().floor()
        } else {
            exp_step
        };
        let places = (exp_max - exp_step).clamp(0.0, 12.0) as usize;
        return format!(".{places}e");
    }
    let d = if nonlinear_bin {
        (-exp_step).clamp(0.0, 6.0) as usize
    } else {
        decimals_for_step(step)
    };
    format!("{comma}.{d}f")
}

/// `step` cleaned of IEEE 754 subtraction dust (such as `0.6 - 0.5`) on linear
/// bins, while preserving positive small steps intact so `clean_bin_step` does
/// not collapse a positive bin width to `0.0`.
fn clean_bin_step(step: f64, nonlinear_bin: bool) -> f64 {
    let step = step.abs();
    if !step.is_finite() || step == 0.0 {
        return 0.0;
    }
    if nonlinear_bin {
        return step;
    }
    let d = decimals_for_step(step);
    let factor = 10f64.powi(i32::try_from(d).unwrap_or(0));
    let rounded = (step * factor).round() / factor;
    if rounded > 0.0 && rounded.is_finite() {
        rounded
    } else {
        step
    }
}

/// `value` printed as a tooltip prints a number read on an axis that was drawn with `axis` (the
/// plot's written tick format, if any).
///
/// The tooltip follows the axis it sits beside.
///
/// - The format the rule would have written for an unscaled column
///   ([`Representation::tick_format`]) is the rule's own choice and prints compactly
///   ([`format_compact`]). On a scaled column the same format is drawn over the raw values on a
///   dot chart, so it prints as any other written format does.
/// - Any other written format prints as it is written, with the currency symbol added where it
///   printed none. A percent sign is attached only to a column of percentage points: a stored
///   fraction printed through a format with no `%` reads as that format reads it.
/// - An axis with no format prints the grouped default, unscaled, with the symbol; a stored
///   fraction is multiplied by 100 and given its `%`, and a column whose own tick format is not
///   grouped (a year's `d`) prints with that format.
///
/// `None` is the answer only for a default representation, which has nothing to say about the
/// column, so its line keeps the engine's text
/// (`a_percent_column_is_read_on_an_axis_with_its_sign_attached`).
#[must_use]
pub fn format_on_axis(
    rep: &Representation,
    axis: Option<&NumberFormat>,
    value: f64,
) -> Option<String> {
    if *rep == Representation::default() {
        return None;
    }
    // The rule's own formats print a stored fraction's `%` themselves.
    let stored_fraction = rep.tick_format.as_deref().is_some_and(|f| f.ends_with('%'));
    let points = rep.title_unit.as_deref() == Some("%") && !stored_fraction;
    let decorate = |mut text: String| {
        if let Some(symbol) = rep.symbol.as_deref().filter(|s| !text.contains(*s)) {
            text = with_symbol(&text, symbol);
        }
        if points && !text.ends_with('%') {
            text.push('%');
        }
        text
    };
    match axis {
        // Only an unscaled column's axis reads as the compact reading does: a scaled column's
        // rule format is drawn over the scaled bin, and the same format on the raw column prints
        // whole values, which the tooltip then prints as the axis does.
        Some(format)
            if rep.scale.is_none()
                && rep.tick_format.as_deref().and_then(NumberFormat::parse) == Some(*format) =>
        {
            Some(format_compact(rep, value))
        }
        Some(format) => Some(decorate(format.format(value))),
        None if stored_fraction => {
            let grouped = NumberFormat::parse(",").expect("`,` is a d3-format specifier");
            Some(format!("{}%", grouped.format(value * 100.0)))
        }
        None => {
            let own = rep
                .tick_format
                .as_deref()
                .filter(|f| !f.contains(','))
                .and_then(NumberFormat::parse);
            let format = own
                .unwrap_or_else(|| NumberFormat::parse(",").expect("`,` is a d3-format specifier"));
            Some(decorate(format.format(value)))
        }
    }
}

/// The decimals `value` needs to print at least two significant digits, and at least one.
// The clamp keeps the float within `1..=12` before the cast.
fn significant_decimals(value: f64) -> usize {
    if value == 0.0 || !value.is_finite() {
        return 1;
    }
    (1.0 - value.abs().log10().floor()).clamp(1.0, 12.0) as usize
}

/// `value` through `spec`, with the representation's symbol and percent sign.
///
/// The sign is attached only to a column of percentage points: its title says `%` and its format
/// does not print one. A fraction's format prints its own, and a preference that prints none
/// leaves `%` out of the title.
fn finish(rep: &Representation, spec: Option<&str>, value: f64) -> String {
    let format = spec
        .and_then(NumberFormat::parse)
        .or_else(|| NumberFormat::parse(","))
        .expect("`,` is a d3-format specifier");
    let mut text = format.format(value);
    if let Some(symbol) = &rep.symbol {
        text = with_symbol(&text, symbol);
    }
    let prints_percent = spec.is_some_and(|s| s.ends_with('%'));
    if rep.title_unit.as_deref() == Some("%") && !prints_percent {
        text.push('%');
    }
    text
}

/// `text` with `symbol` after its sign: `(£12.00)`, `−£12.00`, `£12.00`.
fn with_symbol(text: &str, symbol: &str) -> String {
    let sign_len = text
        .chars()
        .next()
        .filter(|c| matches!(*c, '(' | MINUS | '+' | '-' | ' '))
        .map_or(0, char::len_utf8);
    let (sign, digits) = text.split_at(sign_len);
    format!("{sign}{symbol}{digits}")
}

/// The column's least and greatest values, from its moments or the profile's rendering of them.
fn range_of(column: &ColumnProfile) -> Option<(f64, f64)> {
    if let Some(m) = &column.moments {
        return Some((m.min, m.max));
    }
    let min = column.min.as_deref()?.trim().parse::<f64>().ok()?;
    let max = column.max.as_deref()?.trim().parse::<f64>().ok()?;
    (min.is_finite() && max.is_finite()).then_some((min, max))
}

/// The largest of `scales` not above the column's magnitude, once the magnitude reaches `from`.
fn scale_of((min, max): (f64, f64), scales: &[Scale], from: f64) -> Option<Scale> {
    let magnitude = min.abs().max(max.abs());
    if magnitude < from {
        return None;
    }
    scales.iter().copied().find(|s| s.divisor <= magnitude)
}

/// The fewest decimals, up to [`MOST_PERCENT_DECIMALS`], at which [`SPREAD_TICKS`] evenly
/// spaced ticks across the range print distinctly as percentage points. `points` is what one unit
/// of the stored value is in percentage points: 100 for a fraction, 1 for a column that holds
/// percentage points already. A constant column gets the decimals its one value needs.
fn spread_decimals(range: Option<(f64, f64)>, points: f64) -> usize {
    let Some((min, max)) = range else {
        return 0;
    };
    let (lo, hi) = (min * points, max * points);
    (0..=MOST_PERCENT_DECIMALS)
        .find(|&decimals| {
            let format =
                NumberFormat::parse(&format!(".{decimals}f")).expect("a fixed-point specifier");
            if hi > lo {
                let ticks: Vec<String> = (0..SPREAD_TICKS)
                    .map(|i| {
                        let at = f64::from(i) / f64::from(SPREAD_TICKS - 1);
                        format.format(lo + (hi - lo) * at)
                    })
                    .collect();
                ticks.windows(2).all(|pair| pair[0] != pair[1])
            } else {
                let shift = 10f64.powi(i32::try_from(decimals).unwrap_or(0));
                ((lo * shift).round() / shift - lo).abs() <= 1e-9 * lo.abs().max(1.0)
            }
        })
        .unwrap_or(MOST_PERCENT_DECIMALS)
}

/// A d3-format specifier split around its sign and its `$`, so the rule can set the one and
/// drop or add the other: `[[fill]align]`, `[sign]`, `[$]`, and the rest.
#[derive(Debug, Clone, Copy)]
struct Parts<'a> {
    align: &'a str,
    sign: Option<char>,
    dollar: bool,
    rest: &'a str,
}

impl<'a> Parts<'a> {
    fn of(spec: &'a str) -> Self {
        let is_align = |c: char| "<>=^".contains(c);
        let mut chars = spec.char_indices();
        let first = chars.next();
        let second = chars.next();
        let mut at = match (first, second) {
            (Some(_), Some((i, c))) if is_align(c) => i + c.len_utf8(),
            (Some((_, c)), _) if is_align(c) => c.len_utf8(),
            _ => 0,
        };
        let align = &spec[..at];
        let sign = spec[at..].chars().next().filter(|c| "-+( ".contains(*c));
        at += sign.map_or(0, char::len_utf8);
        let dollar = spec[at..].starts_with('$');
        at += usize::from(dollar);
        Self {
            align,
            sign,
            dollar,
            rest: &spec[at..],
        }
    }

    /// The specifier, with a `$` when `dollar`.
    fn with_dollar(self, dollar: bool) -> String {
        let mut spec = self.align.to_owned();
        spec.extend(self.sign);
        if dollar {
            spec.push('$');
        }
        spec.push_str(self.rest);
        spec
    }
}

#[cfg(test)]
mod tests {
    use brightfield_engine::SemanticType;
    use brightfield_protocol::display::FinetypeDisplays;
    use brightfield_spec::number_format::NumberFormat;

    use super::*;
    use crate::column_record::{Negatives, Prefer, Written};

    #[test]
    fn a_percent_column_is_read_on_an_axis_with_its_sign_attached() {
        let rep = Representation {
            title_unit: Some("%".to_string()),
            ..Representation::default()
        };
        assert_eq!(format_on_axis(&rep, None, 12.0).as_deref(), Some("12%"));
        let written = NumberFormat::parse(".1f").expect("a format");
        assert_eq!(
            format_on_axis(&rep, Some(&written), 12.0).as_deref(),
            Some("12.0%")
        );
        assert_eq!(format_on_axis(&Representation::default(), None, 12.0), None);
    }

    #[test]
    fn a_stored_fraction_is_read_as_its_axis_reads_it() {
        let rep = Representation {
            tick_format: Some(".0%".to_string()),
            title_unit: Some("%".to_string()),
            ..Representation::default()
        };
        assert_eq!(format_on_axis(&rep, None, 0.45).as_deref(), Some("45%"));
        let plain = NumberFormat::parse(".1f").expect("a format");
        assert_eq!(
            format_on_axis(&rep, Some(&plain), 0.45).as_deref(),
            Some("0.5")
        );
        let percent = NumberFormat::parse(".1%").expect("a format");
        assert_eq!(
            format_on_axis(&rep, Some(&percent), 0.45).as_deref(),
            Some("45.0%")
        );
    }

    #[test]
    fn the_rules_format_reads_compactly_only_on_an_unscaled_column() {
        let rule = NumberFormat::parse(",~f").expect("a format");
        let unscaled = Representation {
            tick_format: Some(",~f".to_string()),
            compact_format: Some(",.1~f".to_string()),
            symbol: Some("£".to_string()),
            ..Representation::default()
        };
        assert_eq!(
            format_on_axis(&unscaled, Some(&rule), 2_412.5).as_deref(),
            Some("£2,412.5")
        );
        let scaled = Representation {
            scale: Some(Scale {
                divisor: 1e9,
                unit: "bn",
            }),
            ..unscaled
        };
        assert_eq!(
            format_on_axis(&scaled, Some(&rule), 2_412_345_000.0).as_deref(),
            Some("£2,412,345,000")
        );
    }

    /// A profiled column of `type_name` whose values run from `min` to `max`, as the profile
    /// renders them.
    fn column(type_name: &str, min: f64, max: f64) -> ColumnProfile {
        ColumnProfile {
            name: "value".to_string(),
            type_name: type_name.to_string(),
            non_null: 100,
            nulls: 0,
            distinct: 100,
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            semantic: SemanticType::NotAsked,
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    /// FineType's vendored display block for `label`.
    fn display(label: &str) -> Display {
        FinetypeDisplays::vendored()
            .get(label)
            .cloned()
            .unwrap_or_else(|| panic!("{label} has a display block"))
    }

    /// A record of a column the source wrote with `symbol`.
    fn written(symbol: &str) -> FieldRecord {
        FieldRecord {
            written: Written {
                currency_symbol: Some(symbol.to_string()),
                negatives: None,
            },
            ..FieldRecord::default()
        }
    }

    /// The text of the tick at `value` on an axis drawn with `rep`'s tick format from `start` to
    /// `stop` by `step`, as the renderer and d3-scale build it.
    fn tick(rep: &Representation, start: f64, stop: f64, step: f64, value: f64) -> String {
        let spec = rep.tick_format.as_deref().expect("a tick format");
        NumberFormat::parse(spec)
            .expect("the tick format parses")
            .tick_format(start, stop, step)
            .format(value)
    }

    fn formats(rep: &Representation) -> Vec<&str> {
        [&rep.tick_format, &rep.cell_format, &rep.compact_format]
            .into_iter()
            .filter_map(|f| f.as_deref())
            .collect()
    }

    /// The grid shows full values, so its header names the symbol or the percent sign and
    /// never the scale a tile's axis title carries.
    #[test]
    fn the_grid_unit_names_a_symbol_or_a_percent_sign_and_never_a_scale() {
        let rep = representation_of(
            &column("DOUBLE", 2e8, 3.1e9),
            Some(&display("finance.currency.amount")),
            Some(&written("£")),
            true,
        );
        assert_eq!(rep.title_unit.as_deref(), Some("£bn"));
        assert_eq!(rep.grid_unit().as_deref(), Some("£"));
        assert_eq!(Representation::default().grid_unit(), None);

        let percent = Representation {
            title_unit: Some("%".to_owned()),
            ..Representation::default()
        };
        assert_eq!(percent.grid_unit().as_deref(), Some("%"));

        let code = Representation {
            title_unit: Some("CHF bn".to_owned()),
            scale: Some(Scale {
                divisor: 1e9,
                unit: "bn",
            }),
            ..Representation::default()
        };
        assert_eq!(code.grid_unit().as_deref(), Some("CHF"));

        let bytes = Representation {
            title_unit: Some("MiB".to_owned()),
            scale: Some(Scale {
                divisor: 1_048_576.0,
                unit: "MiB",
            }),
            ..Representation::default()
        };
        assert_eq!(
            bytes.grid_unit(),
            None,
            "a byte scale is not a unit of the values"
        );

        // A `$` tick prints its own symbol, so the axis title omits it; the header still names it.
        let dollars = Representation {
            symbol: Some("$".to_owned()),
            ..Representation::default()
        };
        assert_eq!(dollars.grid_unit().as_deref(), Some("$"));
    }

    #[test]
    fn sterling_billions() {
        let rep = representation_of(
            &column("DOUBLE", 2e8, 3.1e9),
            Some(&display("finance.currency.amount")),
            Some(&written("£")),
            true,
        );
        assert_eq!(
            rep.scale,
            Some(Scale {
                divisor: 1e9,
                unit: "bn"
            })
        );
        assert_eq!(rep.title_unit.as_deref(), Some("£bn"));
        assert!(!rep.tick_format.as_deref().unwrap_or("$").contains('$'));
        assert_eq!(rep.symbol.as_deref(), Some("£"));
        assert_eq!(format_compact(&rep, 2.412e9), "£2.4\u{a0}bn");
        assert_eq!(format_cell(&rep, 2_412_345_000.0), "£2,412,345,000.00");
        assert_eq!(format_compact(&rep, 4e7), "£0.04\u{a0}bn");
        assert_eq!(format_compact(&rep, -3e7), "\u{2212}£0.03\u{a0}bn");
        assert_eq!(format_compact(&rep, 0.0), "£0\u{a0}bn");
    }

    #[test]
    fn a_scaled_accounting_tooltip_keeps_its_unit_inside_the_parentheses() {
        let record = FieldRecord {
            written: Written {
                currency_symbol: Some("£".to_string()),
                negatives: Some(Negatives::Parentheses),
            },
            ..FieldRecord::default()
        };
        let rep = representation_of(
            &column("DOUBLE", -3e8, 2.1e9),
            Some(&display("finance.currency.amount")),
            Some(&record),
            true,
        );
        assert_eq!(format_compact(&rep, -3e8), "(£0.3\u{a0}bn)");
        assert_eq!(format_compact(&rep, 2.1e9), "£2.1\u{a0}bn");
    }

    #[test]
    fn a_label_that_fixes_its_currency_names_it_only_in_the_title() {
        let rep = representation_of(
            &column("DOUBLE", 2e8, 3.1e9),
            Some(&display("finance.currency.amount_apostrophe")),
            None,
            true,
        );
        assert_eq!(rep.title_unit.as_deref(), Some("CHF bn"));
        assert_eq!(rep.symbol, None);
        for format in formats(&rep) {
            assert!(!format.contains("CHF"), "{format:?} names the currency");
        }
        assert_eq!(format_compact(&rep, 2.412e9), "2.4\u{a0}bn");
        assert_eq!(format_cell(&rep, 12.0), "12.00");
        let unscaled = representation_of(
            &column("DOUBLE", 1.0, 900.0),
            Some(&display("finance.currency.amount_apostrophe")),
            None,
            true,
        );
        assert_eq!(unscaled.title_unit.as_deref(), Some("CHF"));
        let recorded = representation_of(
            &column("DOUBLE", 1.0, 900.0),
            Some(&display("finance.currency.amount_apostrophe")),
            Some(&written("Fr.")),
            true,
        );
        assert_eq!(recorded.title_unit.as_deref(), Some("Fr."));
    }

    #[test]
    fn a_dollar_inside_a_longer_symbol_stays_in_the_title() {
        for (symbol, title) in [("A$", "A$bn"), ("US$", "US$bn"), ("$US", "$US bn")] {
            let rep = representation_of(
                &column("DOUBLE", 2e8, 3.1e9),
                Some(&display("finance.currency.amount")),
                Some(&written(symbol)),
                true,
            );
            assert!(
                !rep.tick_format.as_deref().unwrap_or("$").contains('$'),
                "{symbol}: only a bare `$` reaches a tick, {:?}",
                rep.tick_format
            );
            assert_eq!(rep.title_unit.as_deref(), Some(title));
        }
        let francs = representation_of(
            &column("DOUBLE", 2e8, 3.1e9),
            Some(&display("finance.currency.amount")),
            Some(&written("Fr.")),
            true,
        );
        assert_eq!(francs.title_unit.as_deref(), Some("Fr. bn"));
    }

    #[test]
    fn dollars_keep_their_symbol_on_ticks() {
        let rep = representation_of(
            &column("DOUBLE", 12.0, 980.0),
            Some(&display("finance.currency.amount")),
            Some(&written("$")),
            true,
        );
        assert!(rep
            .tick_format
            .as_deref()
            .is_some_and(|f| f.starts_with('$')));
        assert_eq!(rep.scale, None);
        assert_eq!(tick(&rep, 0.0, 1000.0, 200.0, 400.0), "$400");
        assert_eq!(rep.title_unit, None, "the ticks already say dollars");
        assert_eq!(format_cell(&rep, 1234.5), "$1,234.50");
    }

    #[test]
    fn accounting_negatives() {
        let record = FieldRecord {
            written: Written {
                currency_symbol: Some("£".to_string()),
                negatives: Some(Negatives::Parentheses),
            },
            ..FieldRecord::default()
        };
        let rep = representation_of(
            &column("DOUBLE", -40.0, 900.0),
            Some(&display("finance.currency.amount")),
            Some(&record),
            true,
        );
        assert_eq!(format_cell(&rep, -12.0), "(£12.00)");
        assert_eq!(format_cell(&rep, 12.0), "£12.00");
    }

    #[test]
    fn minus_negatives_override_an_accounting_label() {
        let record = FieldRecord {
            written: Written {
                currency_symbol: Some("£".to_string()),
                negatives: Some(Negatives::Minus),
            },
            ..FieldRecord::default()
        };
        let rep = representation_of(
            &column("DOUBLE", -40.0, 900.0),
            Some(&display("finance.currency.amount_accounting")),
            Some(&record),
            true,
        );
        assert_eq!(format_cell(&rep, -12.0), "\u{2212}£12.00");
    }

    #[test]
    fn negative_scaled_axis() {
        let rep = representation_of(
            &column("DOUBLE", -3e8, 2.1e9),
            Some(&display("finance.currency.amount")),
            Some(&written("£")),
            true,
        );
        assert_eq!(
            rep.scale,
            Some(Scale {
                divisor: 1e9,
                unit: "bn"
            })
        );
        assert_eq!(tick(&rep, -0.3, 2.1, 0.1, -0.3), "\u{2212}0.3");
        assert_eq!(tick(&rep, -0.3, 2.1, 0.1, 0.0), "0");
        assert_eq!(tick(&rep, -0.5, 2.0, 0.5, 0.0), "0");
        assert_eq!(tick(&rep, -0.5, 2.0, 0.5, 1.5), "1.5");
        assert_eq!(format_compact(&rep, -3e8), "\u{2212}£0.3\u{a0}bn");
    }

    #[test]
    fn percentage_precision_from_spread() {
        let percentage = display("representation.numeric.percentage");
        let wide = representation_of(&column("DOUBLE", 0.12, 0.78), Some(&percentage), None, true);
        assert_eq!(wide.tick_format.as_deref(), Some(".0%"));
        assert_eq!(wide.title_unit.as_deref(), Some("%"));
        assert_eq!(format_cell(&wide, 0.45), "45%");
        assert_eq!(format_compact(&wide, 0.45), "45%");
        let narrow = representation_of(
            &column("DOUBLE", 0.041, 0.046),
            Some(&percentage),
            None,
            true,
        );
        assert_eq!(narrow.tick_format.as_deref(), Some(".1%"));
        assert_eq!(format_cell(&narrow, 0.0442), "4.4%");
    }

    #[test]
    fn year_has_no_grouping() {
        let rep = representation_of(
            &column("BIGINT", 1990.0, 2024.0),
            Some(&display("datetime.component.year")),
            None,
            false,
        );
        assert_eq!(rep.tick_format.as_deref(), Some("d"));
        assert_eq!(rep.scale, None);
        assert_eq!(format_cell(&rep, 2024.0), "2024");
    }

    #[test]
    fn bytes_scale_binary() {
        let rep = representation_of(
            &column("BIGINT", 0.0, 5e9),
            Some(&display("representation.file.file_size")),
            None,
            false,
        );
        assert_eq!(
            rep.scale,
            Some(Scale {
                divisor: 1_073_741_824.0,
                unit: "GiB"
            })
        );
        assert_eq!(rep.title_unit.as_deref(), Some("GiB"));
        assert_eq!(format_compact(&rep, 2_684_354_560.0), "2.5\u{a0}GiB");
        assert_eq!(format_compact(&rep, 41_943_040.0), "0.039\u{a0}GiB");
        assert_eq!(format_cell(&rep, 5e9), "5,000,000,000");
    }

    #[test]
    fn bytes_below_a_mebibyte_are_not_scaled() {
        let rep = representation_of(
            &column("BIGINT", 0.0, 900_000.0),
            Some(&display("representation.file.file_size")),
            None,
            false,
        );
        assert_eq!(rep.scale, None);
    }

    #[test]
    fn money_below_ten_thousand_is_not_scaled() {
        let rep = representation_of(
            &column("DOUBLE", -9_999.0, 10.0),
            Some(&display("finance.currency.amount")),
            Some(&written("£")),
            true,
        );
        assert_eq!(rep.scale, None);
        assert_eq!(rep.title_unit.as_deref(), Some("£"));
        let thousands = representation_of(
            &column("DOUBLE", -10_000.0, 10.0),
            Some(&display("finance.currency.amount")),
            Some(&written("£")),
            true,
        );
        assert_eq!(
            thousands.scale,
            Some(Scale {
                divisor: 1e3,
                unit: "k"
            })
        );
    }

    #[test]
    fn preference_wins() {
        let record = FieldRecord {
            prefer: Prefer {
                number_format: Some(",.0f".to_string()),
                date_format: None,
            },
            ..written("£")
        };
        let rep = representation_of(
            &column("DOUBLE", 2e8, 3.1e9),
            Some(&display("finance.currency.amount")),
            Some(&record),
            true,
        );
        assert_eq!(rep.tick_format.as_deref(), Some(",.0f"));
        assert_eq!(rep.cell_format.as_deref(), Some(",.0f"));
        assert_eq!(rep.scale, None, "a preferred format is drawn as written");
        assert_eq!(format_cell(&rep, 2_412_345_000.4), "£2,412,345,000");
    }

    #[test]
    fn a_preferred_date_format_wins() {
        let record = FieldRecord {
            prefer: Prefer {
                number_format: None,
                date_format: Some("%d %b %Y".to_string()),
            },
            ..FieldRecord::default()
        };
        let mut date = column("DATE", 0.0, 0.0);
        date.min = Some("2024-01-01".to_string());
        date.max = Some("2024-12-31".to_string());
        let labelled = representation_of(&date, Some(&display("datetime.date.iso")), None, true);
        assert_eq!(labelled.tick_format.as_deref(), Some("%Y-%m-%d"));
        assert_eq!(labelled.cell_format.as_deref(), Some("%Y-%m-%d"));
        let preferred = representation_of(
            &date,
            Some(&display("datetime.date.iso")),
            Some(&record),
            true,
        );
        assert_eq!(preferred.tick_format.as_deref(), Some("%d %b %Y"));
        assert_eq!(preferred.cell_format.as_deref(), Some("%d %b %Y"));
    }

    #[test]
    fn unlabelled_column_has_no_representation() {
        let rep = representation_of(&column("BIGINT", 1.0, 1_234_567.0), None, None, false);
        assert_eq!(rep, Representation::default());
    }

    #[test]
    fn money_with_no_recorded_symbol_never_prints_dollars() {
        for record in [None, Some(FieldRecord::default())] {
            let rep = representation_of(
                &column("DOUBLE", 2e8, 3.1e9),
                Some(&display("finance.currency.amount")),
                record.as_ref(),
                true,
            );
            assert_eq!(rep.symbol, None);
            for format in formats(&rep) {
                assert!(!format.contains('$'), "{format:?} prints dollars");
            }
            assert_eq!(rep.title_unit.as_deref(), Some("bn"));
            assert_eq!(format_compact(&rep, 2.412e9), "2.4\u{a0}bn");
            assert_eq!(format_cell(&rep, 2_412_345_000.0), "2,412,345,000.00");
        }
    }

    #[test]
    fn a_symbol_other_than_dollars_stays_off_the_ticks() {
        for symbol in ["€", "¥", "CHF"] {
            let rep = representation_of(
                &column("DOUBLE", 1.0, 900.0),
                Some(&display("finance.currency.amount")),
                Some(&written(symbol)),
                true,
            );
            assert!(!rep.tick_format.as_deref().unwrap_or("$").contains('$'));
            assert_eq!(rep.title_unit.as_deref(), Some(symbol));
            assert_eq!(format_cell(&rep, 5.0), format!("{symbol}5.00"));
        }
    }

    #[test]
    fn uncast_percentage_is_not_multiplied() {
        let percentage = display("representation.numeric.percentage");
        let uncast = representation_of(
            &column("DOUBLE", 12.0, 78.0),
            Some(&percentage),
            None,
            false,
        );
        assert_eq!(uncast.tick_format.as_deref(), Some(".0f"));
        assert_eq!(uncast.title_unit.as_deref(), Some("%"));
        for format in formats(&uncast) {
            assert!(!format.ends_with('%'), "{format:?} multiplies by 100");
        }
        assert_eq!(format_cell(&uncast, 45.0), "45%");
        assert_eq!(format_compact(&uncast, 45.0), "45%");
        let narrow = representation_of(&column("DOUBLE", 4.1, 4.6), Some(&percentage), None, false);
        assert_eq!(narrow.tick_format.as_deref(), Some(".1f"));
        assert_eq!(format_cell(&narrow, 4.42), "4.4%");

        let cast = representation_of(&column("DOUBLE", 0.12, 0.78), Some(&percentage), None, true);
        assert_eq!(cast.cell_format.as_deref(), Some(".0%"));
        assert_eq!(format_cell(&cast, 0.45), "45%");
    }

    #[test]
    fn a_preference_on_a_fraction_attaches_no_percent_sign() {
        let prefer = |format: &str| FieldRecord {
            prefer: Prefer {
                number_format: Some(format.to_string()),
                date_format: None,
            },
            ..FieldRecord::default()
        };
        let percentage = display("representation.numeric.percentage");
        let plain = representation_of(
            &column("DOUBLE", 0.12, 0.78),
            Some(&percentage),
            Some(&prefer(",.2f")),
            true,
        );
        assert_eq!(plain.title_unit, None);
        assert_eq!(format_cell(&plain, 0.45), "0.45");
        assert_eq!(format_compact(&plain, 0.45), "0.45");
        let percent = representation_of(
            &column("DOUBLE", 0.12, 0.78),
            Some(&percentage),
            Some(&prefer(".1%")),
            true,
        );
        assert_eq!(percent.title_unit.as_deref(), Some("%"));
        assert_eq!(format_cell(&percent, 0.45), "45.0%");
        let points = representation_of(
            &column("DOUBLE", 12.0, 78.0),
            Some(&percentage),
            Some(&prefer(",.1f")),
            false,
        );
        assert_eq!(points.title_unit, None);
        assert_eq!(format_cell(&points, 45.0), "45.0");
    }

    #[test]
    fn a_text_column_under_a_fraction_label_stays_text() {
        let mut text = column("VARCHAR", 0.0, 0.0);
        text.min = None;
        text.max = None;
        for label in ["finance.rate.basis_points", "finance.rate.yield"] {
            let rep = representation_of(&text, Some(&display(label)), None, false);
            assert_eq!(rep, Representation::default(), "{label}");
        }
    }

    #[test]
    fn a_date_label_on_a_number_column_gives_no_format() {
        let rep = representation_of(
            &column("BIGINT", 1.0, 2.0),
            Some(&display("datetime.date.iso")),
            None,
            false,
        );
        assert_eq!(rep, Representation::default());
    }

    #[test]
    fn matches_scale_expression_recognises_scaled_column_division() {
        assert!(matches_scale_expression(
            "\"revenue\" / 1e9",
            "revenue",
            1e9
        ));
        assert!(matches_scale_expression(
            "(\"revenue\" / 1e9)",
            "revenue",
            1e9
        ));
        assert!(matches_scale_expression(
            "revenue / 1000000000",
            "revenue",
            1e9
        ));
        assert!(matches_scale_expression(
            "\"size\" / 1073741824",
            "size",
            1_073_741_824.0
        ));
        assert!(matches_scale_expression(
            "\"net \"\"rev\"\"\" / 1e6",
            "net \"rev\"",
            1e6
        ));
        assert!(!matches_scale_expression(
            "\"revenue\" / 1e6",
            "revenue",
            1e9
        ));
        assert!(!matches_scale_expression(
            "\"revenue\" + 1e9",
            "revenue",
            1e9
        ));
        assert!(!matches_scale_expression("\"other\" / 1e9", "revenue", 1e9));
        assert!(matches_scale_expression(
            "\"category\".\"revenue\" / 1e9",
            "category.revenue",
            1e9
        ));
        assert!(matches_scale_expression(
            "(\"category\".\"revenue\" / 1e9)",
            "category.revenue",
            1e9
        ));
        assert!(!matches_scale_expression(
            "\"category\".\"revenue\" / 1e9",
            "revenue",
            1e9
        ));
        assert!(!matches_scale_expression(
            "\"category\".\"revenue\" / 1e6",
            "category.revenue",
            1e9
        ));
        assert!(!matches_scale_expression(
            "\"category\".\"revenue\" * 2",
            "category.revenue",
            1e9
        ));
    }

    #[test]
    fn bin_range_formats_scaled_sterling_at_step_precision() {
        let record = FieldRecord {
            written: Written {
                currency_symbol: Some("£".to_string()),
                negatives: Some(Negatives::Parentheses),
            },
            ..FieldRecord::default()
        };
        let rep = representation_of(
            &column("DECIMAL(18,2)", -12.0, 3.1e9),
            Some(&display("finance.currency.amount")),
            Some(&record),
            true,
        );
        let axis = NumberFormat::parse(rep.tick_format.as_deref().unwrap()).unwrap();
        assert_eq!(
            format_bin_range(Some(&rep), Some(&axis), true, false, 2.0, 2.5, 0.5),
            "£2.0\u{a0}bn\u{2013}£2.5\u{a0}bn"
        );
        assert_eq!(
            format_bin_range(Some(&rep), Some(&axis), true, false, -0.2, -1e-17, 0.2),
            "(£0.2\u{a0}bn)\u{2013}£0.0\u{a0}bn"
        );
        // Same column binned WITHOUT the / 1e9 scale reads in raw units, never `bn`.
        assert_eq!(
            format_bin_range(
                Some(&rep),
                Some(&axis),
                false,
                false,
                2_000_000_000.0,
                2_500_000_000.0,
                500_000_000.0
            ),
            "£2,000,000,000\u{2013}£2,500,000,000"
        );
    }

    #[test]
    fn bin_range_formats_dollars_percentages_integers_bytes_and_unlabelled() {
        let dollars = representation_of(
            &column("DECIMAL(18,2)", 12.5, 980.0),
            Some(&display("finance.currency.amount")),
            Some(&written("$")),
            true,
        );
        let dollar_axis = NumberFormat::parse(dollars.tick_format.as_deref().unwrap()).unwrap();
        assert_eq!(
            format_bin_range(
                Some(&dollars),
                Some(&dollar_axis),
                false,
                false,
                200.0,
                250.0,
                50.0
            ),
            "$200\u{2013}$250"
        );
        assert_eq!(
            format_bin_range(
                Some(&dollars),
                Some(&dollar_axis),
                false,
                false,
                10.0,
                10.5,
                0.5
            ),
            "$10.0\u{2013}$10.5"
        );

        let pct = representation_of(
            &column("DOUBLE", 0.12, 0.78),
            Some(&display("representation.numeric.percentage")),
            None,
            true,
        );
        let pct_axis = NumberFormat::parse(pct.tick_format.as_deref().unwrap()).unwrap();
        assert_eq!(
            format_bin_range(Some(&pct), Some(&pct_axis), false, false, 0.20, 0.25, 0.05),
            "20%\u{2013}25%"
        );
        assert_eq!(
            format_bin_range(
                Some(&pct),
                Some(&pct_axis),
                false,
                false,
                0.040,
                0.045,
                0.005
            ),
            "4.0%\u{2013}4.5%"
        );

        let points = representation_of(
            &column("DOUBLE", 12.0, 78.0),
            Some(&display("representation.numeric.percentage")),
            None,
            false,
        );
        let points_axis = NumberFormat::parse(points.tick_format.as_deref().unwrap()).unwrap();
        assert_eq!(
            format_bin_range(
                Some(&points),
                Some(&points_axis),
                false,
                false,
                20.0,
                25.0,
                5.0
            ),
            "20%\u{2013}25%"
        );

        let downloads = representation_of(
            &column("BIGINT", 0.0, 4_000_000.0),
            Some(&display("representation.numeric.integer_number")),
            None,
            false,
        );
        let dl_axis = NumberFormat::parse(downloads.tick_format.as_deref().unwrap()).unwrap();
        assert_eq!(
            format_bin_range(
                Some(&downloads),
                Some(&dl_axis),
                false,
                false,
                1_000_000.0,
                1_200_000.0,
                200_000.0
            ),
            "1,000,000\u{2013}1,200,000"
        );

        let bytes = representation_of(
            &column("BIGINT", 0.0, 4.0 * 1_073_741_824.0),
            Some(&display("representation.file.file_size")),
            None,
            false,
        );
        let bytes_axis = NumberFormat::parse(bytes.tick_format.as_deref().unwrap()).unwrap();
        assert_eq!(
            format_bin_range(Some(&bytes), Some(&bytes_axis), true, false, 1.0, 1.5, 0.5),
            "1.0\u{a0}GiB\u{2013}1.5\u{a0}GiB"
        );

        // A whole-number axis format keeps the decimals a fractional bin needs
        // rather than printing 2–3, and both edges print the same number of them.
        let whole = NumberFormat::parse(",d").expect("valid");
        assert_eq!(
            format_bin_range(None, Some(&whole), false, false, 2.0, 2.5, 0.5),
            "2.0–2.5"
        );
        assert_eq!(
            format_bin_range(None, Some(&whole), false, false, 1000.0, 1500.0, 500.0),
            "1,000–1,500"
        );

        // Unlabelled column with float subtraction dust (0.6 - 0.5 = 0.09999999999999998).
        assert_eq!(
            format_bin_range(None, None, false, false, 0.5, 0.6, 0.6_f64 - 0.5_f64),
            "0.5\u{2013}0.6"
        );
        assert_eq!(
            format_bin_range(None, None, false, false, 200_000.0, 220_000.0, 20_000.0),
            "200,000\u{2013}220,000"
        );

        // Non-linear (log/symlog) bins with fractional-decade edges stay concise.
        let log_hi = 10f64.powf(0.1); // 1.2589254117941673
        assert_eq!(
            format_bin_range(None, None, false, true, 1.0, log_hi, log_hi - 1.0),
            "1.0\u{2013}1.3"
        );
        let big_lo = 1_000_000.0;
        let big_hi = big_lo * log_hi;
        assert_eq!(
            format_bin_range(
                Some(&downloads),
                Some(&dl_axis),
                false,
                true,
                big_lo,
                big_hi,
                big_hi - big_lo
            ),
            "1,000,000\u{2013}1,258,925"
        );

        // Narrow log bins below 1e-6 switch to scientific notation instead of
        // rounding to 0–0.
        let tiny_lo = 1e-7;
        let tiny_hi = tiny_lo * log_hi;
        assert_eq!(
            format_bin_range(None, None, false, true, tiny_lo, tiny_hi, tiny_hi - tiny_lo),
            "1.0e-7\u{2013}1.3e-7"
        );
        let ultra_lo = 1e-15;
        let ultra_hi = ultra_lo * log_hi;
        assert_eq!(
            format_bin_range(
                None,
                None,
                false,
                true,
                ultra_lo,
                ultra_hi,
                ultra_hi - ultra_lo
            ),
            "1.0e-15\u{2013}1.3e-15"
        );
        assert_eq!(
            format_bin_range(
                Some(&pct),
                Some(&pct_axis),
                false,
                true,
                1e-9,
                1e-9 * log_hi,
                1e-9 * (log_hi - 1.0)
            ),
            "1.0e-7%\u{2013}1.3e-7%"
        );

        // Count formatting groups thousands by default, honours plain/SI
        // precision, and ignores percent/currency specifiers on raw counts.
        assert_eq!(format_count(None, 13), "13");
        assert_eq!(format_count(None, 1234), "1,234");
        let si = NumberFormat::parse(".2s").unwrap();
        assert_eq!(format_count(Some(&si), 1234), "1.2k");
        let pct_fmt = NumberFormat::parse(".0%").unwrap();
        assert_eq!(format_count(Some(&pct_fmt), 13), "13");
        let usd_fmt = NumberFormat::parse("$,.2f").unwrap();
        assert_eq!(format_count(Some(&usd_fmt), 13), "13");
    }

    #[test]
    fn decimal_number_axis_ticks_never_print_scientific_notation() {
        // `representation.numeric.decimal_number` carries `,` in FineType's
        // displays. Passing `,` straight to `tick_format` over [-12, 14] by 5
        // would infer precision 1 in `g` notation and print `-1e+1` and `1e+1`.
        for label in [
            "representation.numeric.decimal_number",
            "representation.numeric.decimal_number_comma",
        ] {
            let rep = representation_of(
                &column("DOUBLE", -12.0, 14.0),
                Some(&display(label)),
                None,
                false,
            );
            assert_eq!(rep.tick_format.as_deref(), Some(",~f"), "{label}");
            assert_eq!(rep.cell_format.as_deref(), Some(","), "{label}");
            assert_eq!(tick(&rep, -12.0, 14.0, 5.0, -10.0), "\u{2212}10");
            assert_eq!(tick(&rep, -12.0, 14.0, 5.0, 10.0), "10");
            assert_eq!(tick(&rep, 0.0, 100.0, 20.0, 100.0), "100");
            assert_eq!(tick(&rep, 0.0, 1000.0, 200.0, 1000.0), "1,000");

            // Bin hover edges follow the same fixed-point rule rather than
            // printing `-1e+1` or `1e+1`.
            let axis = NumberFormat::parse(rep.tick_format.as_deref().unwrap()).unwrap();
            assert_eq!(
                format_bin_range(Some(&rep), Some(&axis), false, false, -10.0, -5.0, 5.0),
                "\u{2212}10\u{2013}\u{2212}5"
            );
            assert_eq!(
                format_bin_range(Some(&rep), Some(&axis), false, false, 5.0, 10.0, 5.0),
                "5\u{2013}10"
            );
        }

        // A recorded preference of `,` (the inspector's "grouped" choice) gets
        // `,~f` on linear axes while keeping `,` (.12~g) in cells and tooltips
        // so sub-micro values and >6 decimal places are not truncated.
        let legacy = FieldRecord {
            prefer: Prefer {
                number_format: Some(",".to_string()),
                date_format: None,
            },
            ..FieldRecord::default()
        };
        let rep = representation_of(&column("DOUBLE", -12.0, 14.0), None, Some(&legacy), false);
        assert_eq!(rep.tick_format.as_deref(), Some(",~f"));
        assert_eq!(rep.cell_format.as_deref(), Some(","));
        assert_eq!(rep.compact_format.as_deref(), Some(","));
        assert_eq!(tick(&rep, -12.0, 14.0, 5.0, -10.0), "\u{2212}10");
        assert_eq!(tick(&rep, -12.0, 14.0, 5.0, 10.0), "10");
        assert_eq!(format_cell(&rep, 1e-7), "1e-7");
        assert_eq!(format_cell(&rep, 0.12345678), "0.12345678");
        assert_eq!(format_compact(&rep, 1e-7), "1e-7");
        assert_eq!(format_compact(&rep, 0.12345678), "0.12345678");
    }

    #[test]
    fn sub_micro_decimal_number_keeps_distinct_log_decades() {
        let dec = display("representation.numeric.decimal_number");
        let small = representation_of(&column("DOUBLE", 1e-9, 1e-4), Some(&dec), None, false);
        assert_eq!(small.tick_format.as_deref(), Some(","));
        let log_small = brightfield_render::scale::Scale::Log {
            domain_min: 1e-9,
            domain_max: 1e-4,
            range_start: 0.0,
            range_end: 400.0,
            tuning: Default::default(),
        };
        let fmt = brightfield_spec::layout::AxisFormat::Number(
            NumberFormat::parse(small.tick_format.as_deref().unwrap()).unwrap(),
        );
        let labels: Vec<String> =
            brightfield_render::axis::compute_ticks_formatted(&log_small, 5, Some(&fmt))
                .into_iter()
                .map(|t| t.label)
                .collect();
        assert_eq!(
            labels,
            ["1e-9", "1e-8", "1e-7", "0.000001", "0.00001", "0.0001"]
        );

        // A skewed positive column that opens on a log axis also keeps `,`
        // even when its upper end reaches past 10.
        let mut skewed = column("DOUBLE", 1e-9, 100.0);
        skewed.moments = Some(brightfield_engine::ColumnMoments {
            mean: 1.0,
            median: 1e-6,
            upper_quartile: Some(1e-3),
            p5: Some(1e-9),
            lower_quartile: Some(1e-8),
            p95: Some(10.0),
            skew: Some(8.0),
            sd: Some(5.0),
            distinct: 100,
            min: 1e-9,
            max: 100.0,
            distribution: brightfield_engine::Distribution::Values(vec![(1e-9, 1)]),
        });
        assert!(crate::dashboard::opens_on_log(&skewed));
        let rep = representation_of(&skewed, Some(&dec), None, false);
        assert_eq!(rep.tick_format.as_deref(), Some(","));
        let log_wide = brightfield_render::scale::Scale::Log {
            domain_min: 1e-9,
            domain_max: 100.0,
            range_start: 0.0,
            range_end: 400.0,
            tuning: Default::default(),
        };
        let fmt = brightfield_spec::layout::AxisFormat::Number(
            NumberFormat::parse(rep.tick_format.as_deref().unwrap()).unwrap(),
        );
        let labels: Vec<String> =
            brightfield_render::axis::compute_ticks_formatted(&log_wide, 5, Some(&fmt))
                .into_iter()
                .map(|t| t.label)
                .collect();
        assert!(
            labels.iter().all(|l| l != "0"),
            "sub-micro log decades must not collapse to 0: {labels:?}"
        );
        assert_eq!(labels.first().map(String::as_str), Some("1e-9"));
        assert_eq!(labels.last().map(String::as_str), Some("100"));

        // Bin hover tooltips on that log column keep scientific notation for
        // sub-micro bins and grouped fixed-point for upper bins (not `6e+1–1e+2`).
        let axis = NumberFormat::parse(rep.tick_format.as_deref().unwrap()).unwrap();
        let log_hi = 10f64.powf(0.1);
        assert_eq!(
            format_bin_range(
                Some(&rep),
                Some(&axis),
                false,
                true,
                1e-9,
                1e-9 * log_hi,
                1e-9 * (log_hi - 1.0),
            ),
            "1.0e-9\u{2013}1.3e-9"
        );
        assert_eq!(
            format_bin_range(Some(&rep), Some(&axis), false, true, 63.1, 100.0, 36.9),
            "63\u{2013}100"
        );
    }

    #[test]
    fn every_non_scientific_finetype_display_prints_plain_ten_over_utc_offset_range() {
        let displays = FinetypeDisplays::vendored();
        let col = column("DOUBLE", -12.0, 14.0);
        for (label, block) in displays.iter() {
            if block.number_format.is_none()
                || label == "representation.numeric.scientific_notation"
            {
                continue;
            }
            for cast in [false, true] {
                let rep = representation_of(&col, Some(block), None, cast);
                let Some(spec) = rep.tick_format.as_deref() else {
                    continue;
                };
                let nf = NumberFormat::parse(spec)
                    .unwrap_or_else(|| panic!("{label}: `{spec}` must parse"));
                let linear = nf.tick_format(-12.0, 14.0, 5.0);
                let decade = nf.decade_format();
                for value in [-10.0, 10.0] {
                    let lin_text = linear.format(value);
                    let dec_text = decade.format(value);
                    assert!(
                        !lin_text.contains('e') && !lin_text.contains('E'),
                        "{label} (cast={cast}, spec={spec:?}) linear tick for {value} printed {lin_text:?}"
                    );
                    assert!(
                        !dec_text.contains('e') && !dec_text.contains('E'),
                        "{label} (cast={cast}, spec={spec:?}) decade tick for {value} printed {dec_text:?}"
                    );
                }
            }
        }
    }
}

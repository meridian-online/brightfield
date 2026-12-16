//! The words and figures the column explorer prints: compact counts and
//! ranges, a value's label, the share of rows not valid, a span of time, and
//! which literal strings stand for a missing value.

use crate::column_header::thousands;
use crate::receipt::share_text;
use crate::representation::{format_compact, Representation};

/// The literal strings a source writes in place of a missing value, which the
/// explorer tints so they are not read as data.
const SENTINELS: [&str; 9] = ["\\N", "NA", "N/A", "NULL", "null", "None", "NaN", "-", ""];

/// What the share column prints for a column whose every row is valid.
pub const ALL_VALID: &str = "-";

/// What a value row prints for the empty string, which has no ink of its own.
pub const EMPTY_LABEL: &str = "(empty)";

/// The label of the row counting SQL NULLs in a categorical card.
pub const NULL_LABEL: &str = "NULL";

/// `text` with the receipt's long dash for a missing bound or quantile
/// written as [`ALL_VALID`]'s plain dash
/// (`a_missing_bound_or_quantile_reads_as_a_plain_dash`).
pub fn plain_dashes(text: &str) -> String {
    text.replace('\u{2014}', ALL_VALID)
}

/// Whether `value` is a literal string sources commonly write for a missing
/// value: `\N`, `NA`, `N/A`, `NULL`, `null`, `None`, `NaN`, `-` or the empty
/// string. Matched exactly, so `none` or `n/a` are data.
#[must_use]
pub fn is_known_sentinel(value: &str) -> bool {
    SENTINELS.contains(&value)
}

/// A count in at most three significant figures: digits below a thousand,
/// then `K`, `M`, `B` and `T` (`7.68K`), with `~` before it when the count
/// is an estimate.
#[must_use]
pub fn compact_count(n: u64, approximate: bool) -> String {
    let tilde = if approximate { "~" } else { "" };
    if n < 1000 {
        return format!("{tilde}{n}");
    }
    #[allow(clippy::cast_precision_loss)]
    let text = scaled(n as f64, 3, &["K", "M", "B", "T"]);
    format!("{tilde}{text}")
}

/// A number in two significant figures from a thousand up (`-1.3k`, `14k`,
/// `2.4M`), and in at most three below it (`0.5`, `12.3`, `999`), with an
/// exponent for a magnitude under a thousandth.
#[must_use]
pub fn compact_number(v: f64) -> String {
    if !v.is_finite() {
        return ALL_VALID.to_owned();
    }
    let magnitude = v.abs();
    if magnitude >= 1000.0 {
        let sign = if v < 0.0 { "-" } else { "" };
        return format!("{sign}{}", scaled(magnitude, 2, &["k", "M", "B", "T"]));
    }
    if magnitude > 0.0 && magnitude < 1e-3 {
        return format!("{v:.1e}");
    }
    significant(v, 3)
}

/// `v` at `figures` significant figures with trailing zeros dropped, for a
/// magnitude under a thousand.
fn significant(v: f64, figures: i32) -> String {
    if v == 0.0 {
        return "0".to_owned();
    }
    #[allow(clippy::cast_possible_truncation)]
    let order = v.abs().log10().floor() as i32;
    let decimals = usize::try_from((figures - 1 - order).max(0)).unwrap_or(0);
    let text = format!("{v:.decimals$}");
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    };
    // Adding nothing turns `-0` into `0`.
    if text == "-0" {
        "0".to_owned()
    } else {
        text
    }
}

/// A magnitude of at least a thousand divided into `units` (thousands first)
/// at `figures` significant figures, carried to the next unit where rounding
/// reaches a thousand of the one before.
fn scaled(magnitude: f64, figures: i32, units: &[&str]) -> String {
    let mut value = magnitude / 1000.0;
    let mut unit = 0;
    loop {
        let text = significant(value, figures);
        let reached = text.parse::<f64>().is_ok_and(|t| t >= 1000.0);
        if reached && unit + 1 < units.len() {
            value /= 1000.0;
            unit += 1;
            continue;
        }
        return format!("{text}{}", units[unit]);
    }
}

/// A column's least and greatest values as the closed row's summary prints
/// them, `lo..hi`: through the column's representation where it has one, so
/// a money column keeps its symbol, and compactly otherwise.
#[must_use]
pub fn range_summary(min: f64, max: f64, representation: &Representation) -> String {
    let one = |v: f64| {
        if *representation == Representation::default() {
            compact_number(v)
        } else {
            format_compact(representation, v)
        }
    };
    format!("{}..{}", one(min), one(max))
}

/// How a value is labelled in a row or a card: the empty string as
/// [`EMPTY_LABEL`], a string that reads as SQL's NULL in quotes so it is not
/// taken for the [`NULL_LABEL`] row, and line breaks and tabs as spaces.
#[must_use]
pub fn value_label(value: &str) -> String {
    if value.is_empty() {
        return EMPTY_LABEL.to_owned();
    }
    if value.eq_ignore_ascii_case(NULL_LABEL) {
        return format!("\"{value}\"");
    }
    if value.contains(['\n', '\r', '\t']) {
        return value
            .chars()
            .map(|c| {
                if matches!(c, '\n' | '\r' | '\t') {
                    ' '
                } else {
                    c
                }
            })
            .collect();
    }
    value.to_owned()
}

/// The share of `rows` that are not valid, `nulls` and `invalid` of them:
/// [`ALL_VALID`] when none, else a percentage by [`share_text`]'s rounding,
/// which `the_share_not_valid_is_a_dash_when_none_and_never_rounds_to_an_end`
/// holds to never printing `0%` or `100%` unless it is exactly that.
#[must_use]
pub fn not_valid_share(rows: u64, nulls: u64, invalid: u64) -> String {
    let bad = nulls.saturating_add(invalid).min(rows);
    if rows == 0 || bad == 0 {
        return ALL_VALID.to_owned();
    }
    share_text(bad, rows)
}

/// A span of time in microseconds, in the largest unit it reaches: `3.2
/// years`, `14 days`, `5 hours`, `12 minutes`, `40 seconds`.
#[must_use]
pub fn span_words(micros: i128) -> String {
    const SECOND: f64 = 1e6;
    const MINUTE: f64 = 60.0 * SECOND;
    const HOUR: f64 = 60.0 * MINUTE;
    const DAY: f64 = 24.0 * HOUR;
    const YEAR: f64 = 365.25 * DAY;
    #[allow(clippy::cast_precision_loss)]
    let us = micros.max(0) as f64;
    let (amount, one, many) = if us >= YEAR {
        (us / YEAR, "year", "years")
    } else if us >= DAY {
        (us / DAY, "day", "days")
    } else if us >= HOUR {
        (us / HOUR, "hour", "hours")
    } else if us >= MINUTE {
        (us / MINUTE, "minute", "minutes")
    } else {
        (us / SECOND, "second", "seconds")
    };
    let text = if amount >= 10.0 {
        format!("{amount:.0}")
    } else {
        significant(amount, 2)
    };
    let unit = if text == "1" { one } else { many };
    format!("{text} {unit}")
}

/// `count` with thousands separators and `~` before it when it is an
/// estimate, as a card prints an exact or clamped distinct count.
#[must_use]
pub fn count_text(count: u64, approximate: bool) -> String {
    let tilde = if approximate { "~" } else { "" };
    format!("{tilde}{}", thousands(count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sentinels_are_the_listed_strings_and_nothing_near_them() {
        for s in ["\\N", "NA", "N/A", "NULL", "null", "None", "NaN", "-", ""] {
            assert!(is_known_sentinel(s), "{s:?} is a sentinel");
        }
        for s in ["none", "n/a", "Null", " ", "--", "nan ", "N"] {
            assert!(!is_known_sentinel(s), "{s:?} is data");
        }
    }

    #[test]
    fn a_count_reads_in_three_figures_with_a_tilde_when_estimated() {
        assert_eq!(compact_count(0, false), "0");
        assert_eq!(compact_count(999, false), "999");
        assert_eq!(compact_count(1000, false), "1K");
        assert_eq!(compact_count(7680, false), "7.68K");
        assert_eq!(compact_count(7680, true), "~7.68K");
        assert_eq!(compact_count(12_345, false), "12.3K");
        assert_eq!(compact_count(999_999, false), "1M");
        assert_eq!(compact_count(2_500_000_000, false), "2.5B");
    }

    #[test]
    fn a_number_reads_compactly_on_both_sides_of_zero() {
        assert_eq!(compact_number(-1300.0), "-1.3k");
        assert_eq!(compact_number(14_000.0), "14k");
        assert_eq!(compact_number(2_400_000.0), "2.4M");
        assert_eq!(compact_number(0.5), "0.5");
        assert_eq!(compact_number(12.345), "12.3");
        assert_eq!(compact_number(999.4), "999");
        assert_eq!(compact_number(0.0), "0");
        assert_eq!(compact_number(-0.0), "0");
        assert_eq!(compact_number(0.000_12), "1.2e-4");
    }

    #[test]
    fn an_unshown_column_s_range_is_compact_and_a_shown_one_keeps_its_symbol() {
        assert_eq!(
            range_summary(-1300.0, 14_000.0, &Representation::default()),
            "-1.3k..14k"
        );
        let money = Representation {
            compact_format: Some(",.0f".to_owned()),
            symbol: Some("£".to_owned()),
            ..Representation::default()
        };
        let text = range_summary(5.0, 900.0, &money);
        assert!(text.starts_with('£') && text.contains("..£"), "{text}");
    }

    #[test]
    fn a_literal_null_is_quoted_and_the_empty_string_named() {
        assert_eq!(value_label(""), EMPTY_LABEL);
        assert_eq!(value_label("NULL"), "\"NULL\"");
        assert_eq!(value_label("null"), "\"null\"");
        assert_ne!(value_label("NULL"), NULL_LABEL);
        assert_eq!(value_label("\\N"), "\\N");
        assert_eq!(value_label("a\nb"), "a b");
    }

    #[test]
    fn the_share_not_valid_is_a_dash_when_none_and_never_rounds_to_an_end() {
        assert_eq!(not_valid_share(100, 0, 0), ALL_VALID);
        assert_eq!(not_valid_share(0, 0, 0), ALL_VALID);
        assert_eq!(not_valid_share(100, 21, 0), "21%");
        assert_eq!(not_valid_share(100, 1, 3), "4%");
        assert_eq!(not_valid_share(10_000, 1, 0), "0.1%");
        assert_eq!(not_valid_share(10_000, 9_999, 0), "99.9%");
        assert_eq!(not_valid_share(10, 10, 0), "100%");
    }

    #[test]
    fn a_span_reads_in_the_largest_unit_it_reaches() {
        let day = 86_400_000_000_i128;
        assert_eq!(span_words(0), "0 seconds");
        assert_eq!(span_words(40_000_000), "40 seconds");
        assert_eq!(span_words(day), "1 day");
        assert_eq!(span_words(14 * day), "14 days");
        assert_eq!(span_words(1169 * day), "3.2 years");
    }

    #[test]
    fn a_card_count_is_separated_and_marked_when_estimated() {
        assert_eq!(count_text(7680, false), "7,680");
        assert_eq!(count_text(7680, true), "~7,680");
    }
}

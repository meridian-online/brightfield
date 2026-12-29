//! A column's **numbers receipt**: its quantiles, centre, spread, distinct
//! count and valid share, as the lines a column card states, and the share
//! and range words the card and the header band print.

use brightfield_engine::{ColumnProfile, SemanticType, ValueCheck};

use crate::column_header::{format_bound, format_statistic, format_value, thousands};
use crate::resample::{span_between, span_micros};

const US_PER_HOUR: i128 = 3_600 * 1_000_000;
const TWO_HOURS_US: i128 = 2 * US_PER_HOUR;
const TWO_DAYS_US: i128 = 48 * US_PER_HOUR;

/// How finely a temporal column's values should be printed given its span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TemporalResolution {
    DateOnly,
    DateAndMinutes,
    Full,
}

fn temporal_resolution(profile: &ColumnProfile) -> TemporalResolution {
    resolution_for(span_micros(profile))
}

fn resolution_for(span: Option<i128>) -> TemporalResolution {
    match span {
        Some(span) if span > TWO_DAYS_US => TemporalResolution::DateOnly,
        Some(span) if span > TWO_HOURS_US => TemporalResolution::DateAndMinutes,
        _ => TemporalResolution::Full,
    }
}

/// A temporal column's two bounds printed at the resolution their span fits,
/// the rule the receipt's `min` and `max` follow: dates for a span over two
/// days, date and minutes for one over two hours, and the engine's whole text
/// otherwise. The grid header's range row prints its bounds through this, so
/// a year of timestamps reads `2024-01-01` and `2024-12-30` there rather than
/// two 26-character stamps fitted into one row.
#[must_use]
pub fn fitted_temporal_bounds(min: &str, max: &str) -> (String, String) {
    let res = resolution_for(span_between(min, max));
    (format_temporal(min, res), format_temporal(max, res))
}

fn format_temporal(rendered: &str, resolution: TemporalResolution) -> String {
    let trimmed = rendered.trim();
    if trimmed.is_empty() {
        return "\u{2014}".to_owned();
    }
    let split = trimmed.split_once(' ').or_else(|| trimmed.split_once('T'));
    match resolution {
        TemporalResolution::DateOnly => match split {
            Some((date, _)) => date.to_owned(),
            None => trimmed.to_owned(),
        },
        TemporalResolution::DateAndMinutes => match split {
            Some((date, time)) => {
                let mut parts = time.split(':');
                match (parts.next(), parts.next()) {
                    (Some(hh), Some(mm)) => {
                        let mm_digits: String =
                            mm.chars().take_while(char::is_ascii_digit).collect();
                        if hh.is_empty() || mm_digits.is_empty() {
                            trimmed.to_owned()
                        } else {
                            format!("{date} {hh}:{mm_digits}")
                        }
                    }
                    _ => trimmed.to_owned(),
                }
            }
            None => trimmed.to_owned(),
        },
        TemporalResolution::Full => trimmed.to_owned(),
    }
}

/// The single type label the receipt displays for `profile`: the usable FineType
/// leaf when one was established, else DuckDB's storage type.
#[must_use]
pub fn type_label(profile: &ColumnProfile) -> &str {
    match &profile.semantic {
        SemanticType::Labelled { label, .. } => label.rsplit('.').next().unwrap_or(label),
        _ => &profile.type_name,
    }
}

/// How many of `profile`'s values fail its accepted FineType type.
///
/// FineType checks a bounded sample of a labelled column's values against the
/// type's own constraint ([`brightfield_engine::semantic::FinetypeBundle::CHECK_ROWS`]),
/// so the count is that sample's failure rate carried over to the column's
/// non-null values, and at least one when any checked value failed. When a
/// column carries no accepted FineType type (unlabelled, unchecked, a label
/// given rather than asked, or [`SemanticType::Unusable`] where Brightfield
/// rejected the classifier's guess and fell back to the storage type), this
/// returns `0` (`the_valid_share_counts_values_that_fail_the_type_against_it`)
/// so populated storage-typed values are not scored invalid against a discarded
/// label.
#[must_use]
pub fn invalid_values(profile: &ColumnProfile) -> u64 {
    let (checked, failed) = match &profile.semantic {
        SemanticType::Labelled {
            check: ValueCheck::Checked { checked, failed },
            ..
        } => (*checked, *failed),
        _ => return 0,
    };
    if checked == 0 || failed == 0 {
        return 0;
    }
    let scaled =
        (profile.non_null as f64 * failed.min(checked) as f64 / checked as f64).round() as u64;
    scaled.max(1).min(profile.non_null)
}

/// How many of `profile`'s rows hold a value valid for its FineType type: a
/// value that is present and does not fail the type's check. A null is not a
/// valid value, so a column's nulls and its failed values both count against it.
#[must_use]
pub fn valid_values(profile: &ColumnProfile) -> u64 {
    profile.non_null.saturating_sub(invalid_values(profile))
}

/// The share of `profile`'s rows that hold a valid value (see
/// [`valid_values`]), formatted as a single percentage string.
#[must_use]
pub fn valid_share_text(profile: &ColumnProfile) -> String {
    share_text(
        valid_values(profile),
        profile.non_null.saturating_add(profile.nulls),
    )
}

/// `valid` out of `rows` as a percentage: whole when it is whole, else to one
/// place, and never `0%` or `100%` unless it is exactly that. A dash for no rows.
#[must_use]
pub fn share_text(valid: u64, rows: u64) -> String {
    if rows == 0 {
        return "\u{2014}".to_owned();
    }
    if valid >= rows {
        return "100%".to_owned();
    }
    if valid == 0 {
        return "0%".to_owned();
    }
    let pct = ((valid as f64 / rows as f64) * 100.0).clamp(0.1, 99.9);
    let rounded = pct.round();
    if (pct - rounded).abs() < 0.05 && (1.0..=99.0).contains(&rounded) {
        format!("{rounded:.0}%")
    } else {
        format!("{pct:.1}%")
    }
}

fn dash() -> String {
    "\u{2014}".to_owned()
}

fn opt_value(v: Option<f64>) -> String {
    v.map_or_else(dash, format_value)
}

fn opt_stat(v: Option<f64>) -> String {
    v.map_or_else(dash, format_statistic)
}

fn distinct_text(non_null: u64, distinct: u64, approximate: bool) -> String {
    if distinct == 0 && non_null > 0 {
        dash()
    } else {
        let clamped = distinct.min(non_null);
        let prefix = if approximate { "~" } else { "" };
        format!("{prefix}{}", thousands(clamped))
    }
}

pub(crate) fn is_temporal_type(duckdb_type: &str) -> bool {
    let upper = duckdb_type.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or(&upper).trim();
    base.starts_with("TIMESTAMP")
        || base.starts_with("DATETIME")
        || base.starts_with("TIME")
        || base.starts_with("DATE")
}

/// The lower and upper bounds of `profile`, formatted at the resolution its span fits.
#[must_use]
pub fn range_text(profile: &ColumnProfile) -> (String, String) {
    if profile.temporal.is_some()
        || (profile.moments.is_none() && is_temporal_type(&profile.type_name))
    {
        let res = temporal_resolution(profile);
        let lo = profile
            .min
            .as_deref()
            .map_or_else(dash, |s| format_temporal(s, res));
        let hi = profile
            .max
            .as_deref()
            .map_or_else(dash, |s| format_temporal(s, res));
        return (lo, hi);
    }
    match (profile.min.as_deref(), profile.max.as_deref()) {
        (Some(lo), Some(hi)) => (
            format_bound(&profile.type_name, lo),
            format_bound(&profile.type_name, hi),
        ),
        _ => match &profile.moments {
            Some(m) => (format_value(m.min), format_value(m.max)),
            None => (String::new(), String::new()),
        },
    }
}

/// The lines a column's receipt states, in display order.
#[must_use]
pub fn receipt_lines(profile: &ColumnProfile) -> Vec<(&'static str, String)> {
    let valid = valid_share_text(profile);
    if let Some(moments) = &profile.moments {
        let (lo, hi) = range_text(profile);
        return vec![
            ("min", lo),
            ("max", hi),
            ("p5", opt_value(moments.p5)),
            ("p95", opt_value(moments.p95)),
            ("p25", opt_value(moments.lower_quartile)),
            ("p75", opt_value(moments.upper_quartile)),
            ("median", format_value(moments.median)),
            ("mean", format_statistic(moments.mean)),
            ("sd", opt_stat(moments.sd)),
            (
                "distinct",
                distinct_text(
                    profile.non_null,
                    moments.distinct,
                    profile.distinct_approximate,
                ),
            ),
            ("valid", valid),
        ];
    }
    if let Some(temporal) = &profile.temporal {
        let res = temporal_resolution(profile);
        let (lo, hi) = range_text(profile);
        return vec![
            ("min", lo),
            ("max", hi),
            ("p5", format_temporal(&temporal.p5, res)),
            ("p95", format_temporal(&temporal.p95, res)),
            ("p25", format_temporal(&temporal.p25, res)),
            ("p75", format_temporal(&temporal.p75, res)),
            ("median", format_temporal(&temporal.median, res)),
            (
                "distinct",
                distinct_text(
                    profile.non_null,
                    profile.distinct,
                    profile.distinct_approximate,
                ),
            ),
            ("valid", valid),
        ];
    }
    vec![
        (
            "distinct",
            distinct_text(
                profile.non_null,
                profile.distinct,
                profile.distinct_approximate,
            ),
        ),
        ("top", profile.top.clone().unwrap_or_else(dash)),
        ("valid", valid),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::profile::TemporalQuantiles;
    use brightfield_engine::{ColumnMoments, Distribution, SemanticType};

    fn numeric_profile(
        name: &str,
        type_name: &str,
        bounds: (f64, f64),
        stats: (f64, f64, f64),
        distinct: u64,
    ) -> ColumnProfile {
        let (min, max) = bounds;
        let (median, mean, sd) = stats;
        ColumnProfile {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            non_null: 240,
            nulls: 0,
            distinct,
            min: Some(min.to_string()),
            max: Some(max.to_string()),
            semantic: SemanticType::NotAsked,
            moments: Some(ColumnMoments {
                mean,
                median,
                upper_quartile: Some(median + (max - median) * 0.5),
                p5: Some(min + (median - min) * 0.1),
                lower_quartile: Some(min + (median - min) * 0.5),
                p95: Some(median + (max - median) * 0.9),
                skew: Some(0.2),
                sd: Some(sd),
                distinct,
                min,
                max,
                distribution: Distribution::Bins(Vec::new()),
            }),
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    fn temporal_profile(min: &str, max: &str, quantiles: TemporalQuantiles) -> ColumnProfile {
        ColumnProfile {
            name: "recorded_at".to_owned(),
            type_name: "TIMESTAMP".to_owned(),
            non_null: 100,
            nulls: 0,
            distinct: 90,
            min: Some(min.to_owned()),
            max: Some(max.to_owned()),
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: Some(quantiles),
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        }
    }

    #[test]
    fn a_numeric_receipt_lists_the_spec_fields_in_order() {
        let profile = numeric_profile(
            "median_income",
            "DOUBLE",
            (0.9302, 9.4127),
            (3.534, 3.8707, 1.902),
            238,
        );
        let lines = receipt_lines(&profile);
        let labels: Vec<&str> = lines.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            vec![
                "min", "max", "p5", "p95", "p25", "p75", "median", "mean", "sd", "distinct",
                "valid",
            ]
        );
        assert_eq!(lines[0], ("min", "0.93".to_owned()));
        assert_eq!(lines[1], ("max", "9.41".to_owned()));
        assert_eq!(lines[6], ("median", "3.53".to_owned()));
        assert_eq!(lines[7], ("mean", "3.87".to_owned()));
        assert_eq!(lines[8], ("sd", "1.90".to_owned()));
        assert_eq!(lines[9], ("distinct", "238".to_owned()));
        assert_eq!(lines[10], ("valid", "100%".to_owned()));
    }

    #[test]
    fn one_valid_share_replaces_missing_and_nulls() {
        let mut num = numeric_profile("age", "DOUBLE", (1.0, 52.0), (29.0, 28.5, 12.5), 52);
        num.non_null = 80;
        num.nulls = 20;

        let mut temp = temporal_profile(
            "2024-01-01 00:00:00",
            "2024-12-31 23:59:59",
            TemporalQuantiles {
                p5: "2024-01-19 00:00:00".to_owned(),
                p25: "2024-04-01 00:00:00".to_owned(),
                median: "2024-07-01 00:00:00".to_owned(),
                p75: "2024-10-01 00:00:00".to_owned(),
                p95: "2024-12-13 00:00:00".to_owned(),
                distribution: None,
            },
        );
        temp.non_null = 999;
        temp.nulls = 1;

        let text = ColumnProfile {
            name: "city".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 100,
            nulls: 0,
            distinct: 12,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: Some("Oakland".to_owned()),
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };

        for (profile, expected_valid) in [(&num, "80%"), (&temp, "99.9%"), (&text, "100%")] {
            let lines = receipt_lines(profile);
            assert!(
                !lines
                    .iter()
                    .any(|(label, _)| *label == "missing" || *label == "nulls"),
                "receipt for {} kept missing/nulls: {lines:?}",
                profile.name
            );
            let valid: Vec<&str> = lines
                .iter()
                .filter(|(label, _)| *label == "valid")
                .map(|(_, v)| v.as_str())
                .collect();
            assert_eq!(valid, vec![expected_valid], "for {}", profile.name);
        }
    }

    #[test]
    fn the_valid_share_counts_values_that_fail_the_type_against_it() {
        let mut p = numeric_profile("nst", "VARCHAR", (1.0, 10.0), (5.0, 5.0, 2.0), 10);
        p.non_null = 949;
        p.nulls = 51;

        // Nothing checked the values: the share is the rows that carry one.
        assert_eq!(invalid_values(&p), 0);
        assert_eq!(valid_share_text(&p), "94.9%");

        // A type whose check found one value in ten wrong: a tenth of the
        // present values count against the share as the nulls do.
        p.semantic = SemanticType::Labelled {
            label: "representation.numeric.integer_number".to_owned(),
            confidence: 0.9,
            check: ValueCheck::Checked {
                checked: 500,
                failed: 50,
            },
        };
        assert_eq!(invalid_values(&p), 95);
        assert_eq!(valid_values(&p), 854);
        assert_eq!(valid_share_text(&p), "85.4%");

        // One failure in a sample far smaller than the column still counts.
        p.semantic = SemanticType::Labelled {
            label: "representation.numeric.integer_number".to_owned(),
            confidence: 0.9,
            check: ValueCheck::Checked {
                checked: 5_000_000,
                failed: 1,
            },
        };
        assert_eq!(invalid_values(&p), 1);
        assert_eq!(valid_share_text(&p), "94.8%");

        // A column whose guessed label was rejected as unusable falls back to
        // its storage type, so its populated values are not scored invalid
        // against the discarded guess.
        p.semantic = SemanticType::Unusable {
            label: "datetime.date.iso".to_owned(),
            confidence: 0.9,
            checked: 500,
            failed: 500,
            first_failure: None,
        };
        assert_eq!(invalid_values(&p), 0);
        assert_eq!(valid_share_text(&p), "94.9%");

        let text_col = ColumnProfile {
            name: "dst".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 353,
            nulls: 0,
            distinct: 8,
            min: None,
            max: None,
            semantic: SemanticType::Unusable {
                label: "geography.location.country_code".to_owned(),
                confidence: 0.8,
                checked: 353,
                failed: 353,
                first_failure: Some("not a country code".to_owned()),
            },
            moments: None,
            temporal: None,
            top: Some("U".to_owned()),
            example: Some("U".to_owned()),
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        assert_eq!(invalid_values(&text_col), 0);
        assert_eq!(valid_share_text(&text_col), "100%");

        // A label given rather than checked says nothing against the values.
        p.semantic = SemanticType::Labelled {
            label: "representation.numeric.integer_number".to_owned(),
            confidence: 1.0,
            check: ValueCheck::Given,
        };
        assert_eq!(invalid_values(&p), 0);
    }

    #[test]
    fn a_year_long_timestamp_range_prints_dates() {
        let year = temporal_profile(
            "2024-01-01 08:15:30",
            "2024-12-31 19:45:10",
            TemporalQuantiles {
                p5: "2024-01-19 03:00:00".to_owned(),
                p25: "2024-04-01 12:00:00".to_owned(),
                median: "2024-07-01 15:20:00".to_owned(),
                p75: "2024-10-01 09:10:00".to_owned(),
                p95: "2024-12-13 21:00:00".to_owned(),
                distribution: None,
            },
        );
        assert_eq!(
            range_text(&year),
            ("2024-01-01".to_owned(), "2024-12-31".to_owned())
        );
        let lines = receipt_lines(&year);
        let labels: Vec<&str> = lines.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            vec!["min", "max", "p5", "p95", "p25", "p75", "median", "distinct", "valid"]
        );
        assert_eq!(lines[6], ("median", "2024-07-01".to_owned()));

        let hours = temporal_profile(
            "2024-05-10 08:15:30",
            "2024-05-10 14:45:10",
            TemporalQuantiles {
                p5: "2024-05-10 08:30:00".to_owned(),
                p25: "2024-05-10 09:45:00".to_owned(),
                median: "2024-05-10 11:30:00".to_owned(),
                p75: "2024-05-10 13:15:00".to_owned(),
                p95: "2024-05-10 14:30:00".to_owned(),
                distribution: None,
            },
        );
        assert_eq!(
            range_text(&hours),
            ("2024-05-10 08:15".to_owned(), "2024-05-10 14:45".to_owned())
        );

        let minutes = temporal_profile(
            "2024-05-10 14:00:05",
            "2024-05-10 14:45:10",
            TemporalQuantiles {
                p5: "2024-05-10 14:02:00".to_owned(),
                p25: "2024-05-10 14:11:00".to_owned(),
                median: "2024-05-10 14:22:30".to_owned(),
                p75: "2024-05-10 14:33:00".to_owned(),
                p95: "2024-05-10 14:43:00".to_owned(),
                distribution: None,
            },
        );
        assert_eq!(
            range_text(&minutes),
            (
                "2024-05-10 14:00:05".to_owned(),
                "2024-05-10 14:45:10".to_owned()
            )
        );
    }

    #[test]
    fn a_text_receipt_shows_distinct_and_top() {
        let profile = ColumnProfile {
            name: "station_name".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 95,
            nulls: 5,
            distinct: 42,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: Some("harbour-north".to_owned()),
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        assert_eq!(
            receipt_lines(&profile),
            vec![
                ("distinct", "42".to_owned()),
                ("top", "harbour-north".to_owned()),
                ("valid", "95%".to_owned()),
            ]
        );
    }

    #[test]
    fn all_null_and_empty_columns_render_valid_share_without_panicking() {
        let all_null = ColumnProfile {
            name: "empty_col".to_owned(),
            type_name: "DOUBLE".to_owned(),
            non_null: 0,
            nulls: 50,
            distinct: 0,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        assert_eq!(
            receipt_lines(&all_null),
            vec![
                ("distinct", "0".to_owned()),
                ("top", "\u{2014}".to_owned()),
                ("valid", "0%".to_owned()),
            ]
        );

        let zero_rows = ColumnProfile {
            non_null: 0,
            nulls: 0,
            ..all_null
        };
        assert_eq!(valid_share_text(&zero_rows), "\u{2014}");
    }

    #[test]
    fn is_temporal_type_includes_datetime_and_unknown_distinct_renders_dash() {
        assert!(is_temporal_type("DATETIME"));
        assert!(is_temporal_type("datetime64"));

        let dt = ColumnProfile {
            name: "created_at".to_owned(),
            type_name: "DATETIME".to_owned(),
            non_null: 20,
            nulls: 0,
            distinct: 20,
            min: Some("2024-01-01 08:15:30".to_owned()),
            max: Some("2024-12-31 19:45:10".to_owned()),
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        assert_eq!(
            range_text(&dt),
            ("2024-01-01".to_owned(), "2024-12-31".to_owned())
        );

        let fallback_text = ColumnProfile {
            name: "note".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 40,
            nulls: 0,
            distinct: 0,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        assert_eq!(
            receipt_lines(&fallback_text),
            vec![
                ("distinct", "\u{2014}".to_owned()),
                ("top", "\u{2014}".to_owned()),
                ("valid", "100%".to_owned()),
            ]
        );
    }

    #[test]
    fn approximate_distinct_count_is_clamped_and_carries_a_tilde() {
        let mut approx_text = ColumnProfile {
            name: "name".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 7_698,
            nulls: 0,
            distinct: 7_871,
            min: None,
            max: None,
            semantic: SemanticType::NotAsked,
            moments: None,
            temporal: None,
            top: Some("Springfield".to_owned()),
            example: None,
            distinct_approximate: true,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        let distinct = |p: &ColumnProfile| {
            receipt_lines(p)
                .into_iter()
                .find(|(k, _)| *k == "distinct")
                .expect("distinct line")
                .1
        };
        assert_eq!(distinct(&approx_text), "~7,698");

        approx_text.distinct = 5;
        approx_text.distinct_approximate = false;
        assert_eq!(distinct(&approx_text), "5");

        approx_text.distinct = 0;
        approx_text.distinct_approximate = true;
        assert_eq!(distinct(&approx_text), "\u{2014}");

        let mut approx_temporal = temporal_profile(
            "2024-01-01",
            "2024-12-31",
            TemporalQuantiles {
                p5: "2024-01-15".to_owned(),
                p25: "2024-04-01".to_owned(),
                median: "2024-07-01".to_owned(),
                p75: "2024-10-01".to_owned(),
                p95: "2024-12-15".to_owned(),
                distribution: None,
            },
        );
        approx_temporal.non_null = 5_000;
        approx_temporal.nulls = 10;
        approx_temporal.distinct = 5_120;
        approx_temporal.distinct_approximate = true;
        assert_eq!(distinct(&approx_temporal), "~5,000");
    }
}

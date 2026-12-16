//! A column's **numbers receipt**: its type once, then its quantiles, centre,
//! spread, distinct count and valid share in a compact two-column layout.
//!
//! Figures are set in the proportional UI face (Inter) with
//! [`crate::data_grid::NUMERIC_FEATURES`] (`tnum` + `zero`) declared at receipt
//! scope so columns of values align without switching to monospace.

use brightfield_engine::{ColumnProfile, SemanticType, ValueCheck};
use brightfield_workbench::chrome;
use meridian_design::typography::{self, FontFeature};
use meridian_design::{control, semantic, spacing};

use crate::column_header::{format_bound, format_statistic, format_value, thousands};
use crate::design::Mode;
use crate::resample::{span_between, span_micros};
use crate::text_ink;
use crate::type_glyph::Glyph;

/// OpenType features declared on receipt values — the same table-scope tabular
/// numerals and slashed zero [`crate::data_grid::NUMERIC_FEATURES`] declares.
pub const NUMERIC_FEATURES: [FontFeature; 2] = crate::data_grid::NUMERIC_FEATURES;

/// Width of the compact numbers receipt in logical points.
///
/// Sized so two label-value columns in Inter hold California Housing's widest
/// figures and date-and-minute bounds unelided with a gap, while keeping a
/// compact column beside each row's chart.
pub const RECEIPT_WIDTH: f32 = 248.0;

const INSET_X: f32 = spacing::SPACE_4;
const INSET_Y: f32 = spacing::SPACE_2;
const COL_GAP: f32 = spacing::SPACE_4;
const LABEL_VALUE_GAP: f32 = spacing::SPACE_2;
const GLYPH_GAP: f32 = spacing::SPACE_2;
const SECTION_GAP: f32 = spacing::SPACE_1;

const HEADER_ROW: f32 = 16.0;
const TYPE_ROW: f32 = 13.0;
const STAT_ROW: f32 = 14.0;
const STAT_FONT_SIZE: f32 = typography::UI_SIZE - 2.0;

const NUMERIC_LINE_COUNT: usize = 11;
#[allow(clippy::cast_precision_loss)]
const MAX_STAT_ROWS: f32 = NUMERIC_LINE_COUNT.div_ceil(2) as f32;

/// Vertical extent of the tallest compact receipt (numeric: 11 entries across
/// 6 two-column rows) plus both vertical insets, in logical points.
#[must_use]
pub const fn receipt_extent() -> f32 {
    2.0 * INSET_Y + HEADER_ROW + TYPE_ROW + SECTION_GAP + MAX_STAT_ROWS * STAT_ROW
}

const US_PER_HOUR: i128 = 3_600 * 1_000_000;
const TWO_HOURS_US: i128 = 2 * US_PER_HOUR;
const TWO_DAYS_US: i128 = 48 * US_PER_HOUR;

/// What [`draw_receipt`] and [`draw_receipt_titled`] painted, in window-space
/// logical points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReceiptDrawn {
    /// Where the type glyph icon was painted.
    pub glyph_rect: Option<egui::Rect>,
    /// Where the column's heading was painted.
    pub name_rect: Option<egui::Rect>,
    /// Where the single type string was painted.
    pub type_rect: Option<egui::Rect>,
    /// Where the lower and upper range values (`min` and `max`) were painted.
    pub range_rects: Option<(egui::Rect, egui::Rect)>,
    /// Each `(label, value, label_rect, value_rect)` drawn in the two-column grid.
    pub entries: Vec<(&'static str, String, egui::Rect, egui::Rect)>,
    /// Vertical distance painted inside the content box from `inner.top()` to
    /// the cursor after the last painted row.
    pub stacked: f32,
}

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
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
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
    #[allow(clippy::cast_precision_loss)]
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

fn distinct_text(non_null: u64, distinct: u64) -> String {
    if distinct == 0 && non_null > 0 {
        dash()
    } else {
        thousands(distinct)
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
                distinct_text(profile.non_null, moments.distinct),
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
                distinct_text(profile.non_null, profile.distinct),
            ),
            ("valid", valid),
        ];
    }
    vec![
        (
            "distinct",
            distinct_text(profile.non_null, profile.distinct),
        ),
        ("top", profile.top.clone().unwrap_or_else(dash)),
        ("valid", valid),
    ]
}

/// One-line `(valid_share, median_or_top, range_or_distinct)` summary for a
/// column list line, reusing the same temporal resolution, numeric rounding,
/// and text fallbacks as [`receipt_lines`].
#[must_use]
pub fn list_summary(profile: &ColumnProfile) -> (String, String, String) {
    let valid = valid_share_text(profile);
    if let Some(moments) = &profile.moments {
        let median = if moments.median.is_nan() {
            dash()
        } else {
            format_value(moments.median)
        };
        let (lo, hi) = range_text(profile);
        let range = if lo.is_empty() || hi.is_empty() {
            dash()
        } else {
            format!("{lo} to {hi}")
        };
        return (valid, median, range);
    }
    if let Some(temporal) = &profile.temporal {
        let res = temporal_resolution(profile);
        let median = format_temporal(&temporal.median, res);
        let (lo, hi) = range_text(profile);
        let range = if lo.is_empty() || hi.is_empty() {
            dash()
        } else {
            format!("{lo} to {hi}")
        };
        return (valid, median, range);
    }
    let top = profile
        .top
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(dash, single_line);
    let distinct = distinct_text(profile.non_null, profile.distinct);
    (valid, top, distinct)
}

fn name_font() -> egui::FontId {
    egui::FontId::proportional(typography::UI_SIZE)
}

fn type_font() -> egui::FontId {
    egui::FontId::proportional(STAT_FONT_SIZE)
}

fn receipt_font() -> egui::FontId {
    egui::FontId::proportional(STAT_FONT_SIZE)
}

/// Flatten newlines and tabs so a multi-line `top` value stays on its row.
fn single_line(text: &str) -> String {
    if text.contains(['\n', '\r', '\t']) {
        text.chars()
            .map(|c| {
                if matches!(c, '\n' | '\r' | '\t') {
                    ' '
                } else {
                    c
                }
            })
            .collect()
    } else {
        text.to_owned()
    }
}

/// Paint `profile`'s compact receipt into `rect` and record where its text landed.
pub fn draw_receipt(
    painter: &egui::Painter,
    rect: egui::Rect,
    profile: &ColumnProfile,
    glyph: Glyph,
    mode: Mode,
) -> ReceiptDrawn {
    draw_receipt_titled(painter, rect, profile, &profile.name, glyph, mode)
}

/// Paint `profile`'s compact receipt into `rect` with `heading` (such as a
/// representation-qualified `ColumnFacts::header_name`) on the first line.
pub fn draw_receipt_titled(
    painter: &egui::Painter,
    rect: egui::Rect,
    profile: &ColumnProfile,
    heading: &str,
    glyph: Glyph,
    mode: Mode,
) -> ReceiptDrawn {
    let mut drawn = ReceiptDrawn::default();
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return drawn;
    }

    let sem = semantic(mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let muted = chrome::colour(sem.text.muted);

    let inner = rect.shrink2(egui::vec2(INSET_X, INSET_Y));
    if inner.width() <= 0.0 || inner.height() <= 0.0 {
        return drawn;
    }
    let mut y = inner.top();

    // 1. Header row: glyph + column heading.
    let icon_size = control::ICON_XS.min(inner.width().max(0.0));
    let mut name_left = inner.left();
    if icon_size > 0.0 {
        let glyph_rect = egui::Rect::from_min_size(
            egui::pos2(inner.left(), y + (HEADER_ROW - icon_size) / 2.0),
            egui::vec2(icon_size, icon_size),
        );
        glyph.paint(painter, glyph_rect, muted);
        drawn.glyph_rect = Some(glyph_rect);
        name_left = glyph_rect.right() + GLYPH_GAP;
    }
    let name_room = (inner.right() - name_left).max(0.0);
    if name_room > 0.0 {
        let name_galley = text_ink::fit(painter, heading, name_font(), name_room, primary);
        let name_pos = egui::pos2(name_left, y + (HEADER_ROW - name_galley.size().y) / 2.0);
        let name_rect = egui::Rect::from_min_size(name_pos, name_galley.size());
        painter.galley(name_pos, name_galley, primary);
        drawn.name_rect = Some(name_rect);
    }
    y += HEADER_ROW;

    // 2. Type row: stated once.
    let type_galley = text_ink::fit(
        painter,
        type_label(profile),
        type_font(),
        inner.width(),
        secondary,
    );
    let type_pos = egui::pos2(inner.left(), y + (TYPE_ROW - type_galley.size().y) / 2.0);
    let type_rect = egui::Rect::from_min_size(type_pos, type_galley.size());
    painter.galley(type_pos, type_galley, secondary);
    drawn.type_rect = Some(type_rect);
    y += TYPE_ROW + SECTION_GAP;

    // 3. Receipt lines in two columns, labels to the left of their values.
    let col_w = ((inner.width() - COL_GAP) / 2.0).max(0.0);
    let lines = receipt_lines(profile);
    let font = receipt_font();

    for pair in lines.chunks(2) {
        if y + STAT_ROW > inner.bottom() + 0.5 {
            break;
        }
        let row_center = y + STAT_ROW / 2.0;
        for (col_idx, (label, raw_value)) in pair.iter().enumerate() {
            let col_left = if col_idx == 0 {
                inner.left()
            } else {
                inner.left() + col_w + COL_GAP
            };
            let col_right = col_left + col_w;
            if col_w <= 0.0 {
                continue;
            }
            let label_galley = text_ink::fit(painter, label, font.clone(), col_w, secondary);
            let label_pos = egui::pos2(col_left, row_center - label_galley.size().y / 2.0);
            let label_rect = egui::Rect::from_min_size(label_pos, label_galley.size());
            painter.galley(label_pos, label_galley, secondary);

            let value_room = (col_right - (label_rect.right() + LABEL_VALUE_GAP)).max(0.0);
            let display_value = single_line(raw_value);
            let value_rect = if value_room > 0.0 {
                let value_galley =
                    text_ink::fit(painter, &display_value, font.clone(), value_room, primary);
                let value_pos = egui::pos2(
                    col_right - value_galley.size().x,
                    row_center - value_galley.size().y / 2.0,
                );
                let vrect = egui::Rect::from_min_size(value_pos, value_galley.size());
                painter.galley(value_pos, value_galley, primary);
                vrect
            } else {
                egui::Rect::NOTHING
            };

            drawn
                .entries
                .push((*label, raw_value.clone(), label_rect, value_rect));
        }
        y += STAT_ROW;
    }

    drawn.stacked = y - inner.top();

    let min_rect = drawn
        .entries
        .iter()
        .find(|(label, ..)| *label == "min")
        .map(|(_, _, _, vrect)| *vrect);
    let max_rect = drawn
        .entries
        .iter()
        .find(|(label, ..)| *label == "max")
        .map(|(_, _, _, vrect)| *vrect);
    if let (Some(lo), Some(hi)) = (min_rect, max_rect) {
        drawn.range_rects = Some((lo, hi));
    }

    drawn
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
    fn the_two_range_ends_never_overlap_at_receipt_width() {
        let ctx = egui::Context::default();
        crate::design::apply(&ctx, Mode::Light);

        let housing_coords = numeric_profile(
            "longitude",
            "DOUBLE",
            (-123.17, -117.13),
            (-118.49, -119.57, 2.0),
            844,
        );
        let housing_value = numeric_profile(
            "median_house_value",
            "DOUBLE",
            (14_999.0, 500_001.0),
            (179_700.0, 206_856.0, 115_396.0),
            3_842,
        );
        let housing_pop = numeric_profile(
            "population",
            "BIGINT",
            (7.0, 35_682.0),
            (1_166.0, 1_425.0, 1_132.0),
            3_888,
        );
        let housing_large_dollars = numeric_profile(
            "median_house_value",
            "DOUBLE",
            (14_999.0, 500_001.0),
            (859_702.0, 206_856.0, 5_634_890.0),
            3_842,
        );
        let date_minutes = temporal_profile(
            "2026-02-07 08:15:30",
            "2026-02-07 14:45:10",
            TemporalQuantiles {
                p5: "2026-02-07 08:30:00".to_owned(),
                p25: "2026-02-07 09:45:00".to_owned(),
                median: "2026-02-07 11:30:00".to_owned(),
                p75: "2026-02-07 13:15:00".to_owned(),
                p95: "2026-02-07 14:30:00".to_owned(),
                distribution: None,
            },
        );
        let full_timestamp = temporal_profile(
            "2026-02-07 14:32:05",
            "2026-02-07 14:45:10",
            TemporalQuantiles {
                p5: "2026-02-07 14:32:45".to_owned(),
                p25: "2026-02-07 14:35:20".to_owned(),
                median: "2026-02-07 14:38:30".to_owned(),
                p75: "2026-02-07 14:41:50".to_owned(),
                p95: "2026-02-07 14:44:25".to_owned(),
                distribution: None,
            },
        );

        let box_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(RECEIPT_WIDTH, 128.0));
        for (expect_all_unelided, expect_range_unelided, profile) in [
            (true, true, &housing_coords),
            (true, true, &housing_value),
            (true, true, &housing_pop),
            (true, true, &housing_large_dollars),
            (false, true, &date_minutes),
            (false, false, &full_timestamp),
        ] {
            let mut drawn = ReceiptDrawn::default();
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(box_rect),
                    ..Default::default()
                },
                |ui| {
                    let painter = ui.painter().with_clip_rect(box_rect);
                    drawn = draw_receipt(
                        &painter,
                        box_rect,
                        profile,
                        Glyph::Icon(meridian_egui::icons::HASH),
                        Mode::Light,
                    );
                },
            );
            let (lo_rect, hi_rect) = drawn
                .range_rects
                .unwrap_or_else(|| panic!("{} drew no range rects", profile.name));
            assert!(
                lo_rect.right() + text_ink::MIN_OVERLAP <= hi_rect.left(),
                "{}: range ends lack gap at RECEIPT_WIDTH={RECEIPT_WIDTH}: lo={lo_rect:?}, hi={hi_rect:?}",
                profile.name
            );
            let painted_texts = text_ink::flattened_text(&out.shapes);
            let collisions = text_ink::collisions(&painted_texts);
            assert!(
                collisions.is_empty(),
                "{}: receipt text overlapped at RECEIPT_WIDTH={RECEIPT_WIDTH}: {collisions:?}",
                profile.name
            );
            if expect_range_unelided {
                for dt in &painted_texts {
                    if lo_rect.intersects(dt.ink) || hi_rect.intersects(dt.ink) {
                        assert!(
                            !dt.elided && !dt.text.contains('\u{2026}'),
                            "{}: range text {:?} was elided at RECEIPT_WIDTH={RECEIPT_WIDTH}",
                            profile.name,
                            dt.text
                        );
                    }
                }
            }
            if expect_all_unelided {
                for dt in &painted_texts {
                    assert!(
                        !dt.elided && !dt.text.contains('\u{2026}'),
                        "{}: receipt text {:?} was elided at RECEIPT_WIDTH={RECEIPT_WIDTH}",
                        profile.name,
                        dt.text
                    );
                }
            }
        }
    }

    #[test]
    fn type_label_and_tabular_inter_font_are_consistent() {
        assert_eq!(NUMERIC_FEATURES, [typography::TNUM, typography::ZERO]);
        assert_eq!(receipt_font().family, egui::FontFamily::Proportional);

        let mut p = numeric_profile("price", "DOUBLE", (1.0, 10.0), (5.0, 5.0, 2.0), 10);
        assert_eq!(type_label(&p), "DOUBLE");

        p.semantic = SemanticType::Labelled {
            label: "finance.currency.amount".to_owned(),
            confidence: 0.99,
            check: brightfield_engine::semantic::ValueCheck::NoConstraint,
        };
        assert_eq!(type_label(&p), "amount");

        p.semantic = SemanticType::Unusable {
            label: "finance.currency.amount".to_owned(),
            confidence: 0.99,
            checked: 10,
            failed: 8,
            first_failure: None,
        };
        assert_eq!(type_label(&p), "DOUBLE");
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
    fn titled_receipt_paints_representation_unit_suffix() {
        let ctx = egui::Context::default();
        crate::design::apply(&ctx, Mode::Light);

        let profile = numeric_profile("price", "DOUBLE", (10.0, 250.0), (85.0, 92.4, 41.2), 64);
        let box_rect = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(RECEIPT_WIDTH, receipt_extent()),
        );
        let mut drawn = ReceiptDrawn::default();
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(box_rect),
                ..Default::default()
            },
            |ui| {
                let painter = ui.painter().with_clip_rect(box_rect);
                drawn = draw_receipt_titled(
                    &painter,
                    box_rect,
                    &profile,
                    "price · $",
                    Glyph::Icon(meridian_egui::icons::HASH),
                    Mode::Light,
                );
            },
        );
        let name_rect = drawn.name_rect.expect("titled receipt drew a heading");
        let texts = text_ink::flattened_text(&out.shapes);
        assert!(
            texts
                .iter()
                .any(|dt| name_rect.intersects(dt.ink) && dt.text == "price · $"),
            "titled receipt heading omitted unit suffix: {texts:?}"
        );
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
    fn receipt_extent_matches_tallest_receipt_stacked_height() {
        let ctx = egui::Context::default();
        crate::design::apply(&ctx, Mode::Light);

        let extent = receipt_extent();
        assert!(
            crate::dashboard::MIN_ROW_HEIGHT >= extent,
            "MIN_ROW_HEIGHT ({}) must clear receipt_extent ({extent})",
            crate::dashboard::MIN_ROW_HEIGHT
        );

        let profile = numeric_profile(
            "median_income",
            "DOUBLE",
            (0.93, 9.41),
            (3.53, 3.87, 1.90),
            238,
        );
        let box_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(RECEIPT_WIDTH, extent));
        let mut drawn = ReceiptDrawn::default();
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(box_rect),
                ..Default::default()
            },
            |ui| {
                let painter = ui.painter().with_clip_rect(box_rect);
                drawn = draw_receipt(
                    &painter,
                    box_rect,
                    &profile,
                    Glyph::Icon(meridian_egui::icons::HASH),
                    Mode::Light,
                );
            },
        );
        let expected_stacked = extent - 2.0 * INSET_Y;
        assert!(
            (drawn.stacked - expected_stacked).abs() < 0.01,
            "drawn.stacked ({}) did not match receipt_extent() - 2*INSET_Y ({expected_stacked})",
            drawn.stacked
        );
        let glyph_rect = drawn
            .glyph_rect
            .expect("receipt recorded painted glyph rect");
        let name_rect = drawn.name_rect.expect("receipt recorded name rect");
        assert!(name_rect.left() > glyph_rect.right());
    }
}

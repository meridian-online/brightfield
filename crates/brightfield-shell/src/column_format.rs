//! The analyst's own number or date format for a column, chosen in the inspector's Column
//! section and kept in the column's record as its `prefer`, over FineType's default.
//!
//! The representation rule ([`crate::representation::representation_of`]) already reads a
//! recorded preference for a generated tile's axis, the grid's cells and the tooltip. This module
//! is the control that writes one. The section's drop-down lists a few formats for the column's
//! kind of value, each printed on the column's own greatest value so the analyst sees what they
//! are choosing, and *FineType's default*, which clears the preference. The window writes the
//! choice into the record the open file is read with ([`crate::data_file::set_preference`]) and
//! reads the file again, so the tiles, the grid and the tooltip are drawn from the record as it
//! now stands (`a_chosen_format_is_kept_and_every_surface_follows_it_until_the_default_is_chosen_again`
//! in `tests/column_format.rs`).

use std::cell::RefCell;
use std::rc::Rc;

use brightfield_spec::date_format::{iso_date_micros, DateFormat};
use brightfield_spec::number_format::NumberFormat;

use crate::chart_kinds::is_temporal_type;
use crate::column_record::Prefer;
use crate::flat_cast::is_number_type;
use crate::one_step::ColumnFacts;

/// The words of the choice that clears the preference.
pub const DEFAULT_WORDS: &str = "FineType's default";

/// The number formats offered, each a d3-format specifier and its words.
const NUMBER_FORMATS: [(&str, &str); 5] = [
    (",", "grouped"),
    (",.2f", "two places"),
    ("d", "whole, ungrouped"),
    (".1%", "percentage"),
    (".3~s", "compact"),
];

/// The date formats offered, each a d3-time-format specifier and its words.
const DATE_FORMATS: [(&str, &str); 4] = [
    ("%Y-%m-%d", "ISO date"),
    ("%d %b %Y", "day month year"),
    ("%b %Y", "month and year"),
    ("%Y", "year"),
];

/// Which of a record's two preferences a column's format is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatKind {
    /// A d3-format specifier, `prefer.number_format`.
    Number,
    /// A d3-time-format specifier, `prefer.date_format`.
    Date,
}

impl FormatKind {
    /// The kind of format a column stored as `storage` takes: none for a column stored as text,
    /// which the representation rule gives no format.
    #[must_use]
    pub fn of_storage(storage: &str) -> Option<Self> {
        if is_temporal_type(storage) {
            Some(Self::Date)
        } else if is_number_type(storage) {
            Some(Self::Number)
        } else {
            None
        }
    }

    /// `prefer` with this kind's format set to `format`, the other kind's left as it was.
    #[must_use]
    pub fn put(self, prefer: &Prefer, format: Option<String>) -> Prefer {
        let mut prefer = prefer.clone();
        match self {
            Self::Number => prefer.number_format = format,
            Self::Date => prefer.date_format = format,
        }
        prefer
    }

    /// This kind's format in `prefer`.
    #[must_use]
    pub fn of(self, prefer: &Prefer) -> Option<&str> {
        match self {
            Self::Number => prefer.number_format.as_deref(),
            Self::Date => prefer.date_format.as_deref(),
        }
    }

    /// Whether `specifier` parses as a format of this kind under the spec's own reader: a
    /// non-empty number format whose type letter is one d3-format names, or a date format carrying
    /// at least one directive.
    #[must_use]
    pub fn accepts(self, specifier: &str) -> bool {
        use brightfield_spec::ast::SpecValue;
        use brightfield_spec::layout::{read_tick_format, AxisFormat, TickFormatReading};
        if specifier.is_empty() {
            return false;
        }
        match (
            self,
            read_tick_format(&SpecValue::String(specifier.to_string())),
        ) {
            (Self::Number, TickFormatReading::Format(AxisFormat::Number(format))) => {
                format.names_its_type()
            }
            (Self::Date, TickFormatReading::Format(AxisFormat::Date(_))) => true,
            _ => false,
        }
    }
}

/// One row of the section's format drop-down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatChoice {
    /// The specifier it records, or `None` for FineType's default, which clears the preference.
    pub format: Option<String>,
    /// What the row says: the column's greatest value printed in the format, then its words
    /// (`1,234,567 · grouped`), or [`DEFAULT_WORDS`].
    pub words: String,
    /// Whether it is the column's format now.
    pub current: bool,
}

/// What the section offers for the selected column: its kind and the rows to choose from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatOffer {
    /// The column it is for.
    pub column: String,
    pub kind: FormatKind,
    /// FineType's default first, then the formats of the column's kind.
    pub choices: Vec<FormatChoice>,
}

/// The offer for `column`, whose record now holds `prefer`: `None` for a column stored as text.
///
/// A preference the list does not hold (one written by hand) is listed after the others, printed
/// as it is, so the row that is checked is always the one that is drawn.
#[must_use]
pub fn offer_for(column: &ColumnFacts, prefer: &Prefer) -> Option<FormatOffer> {
    let kind = FormatKind::of_storage(&column.storage)?;
    let now = kind.of(prefer);
    let example = column
        .moments
        .as_ref()
        .map(|m| m.max.to_string())
        .or_else(|| column.max.clone());
    let is_time_only = matches!(
        crate::chart_kinds::type_base(&column.storage).as_str(),
        "TIME" | "TIMETZ"
    );
    let temporal_max_us = (!is_time_only)
        .then(|| {
            column
                .temporal
                .as_ref()
                .and_then(|t| t.distribution.as_ref())
                .map(|d| d.max_us)
        })
        .flatten();
    let offered: &[(&str, &str)] = match kind {
        FormatKind::Number => &NUMBER_FORMATS,
        FormatKind::Date => &DATE_FORMATS,
    };
    let mut choices = vec![FormatChoice {
        format: None,
        words: DEFAULT_WORDS.to_string(),
        current: now.is_none(),
    }];
    for (spec, words) in offered {
        choices.push(choice(
            kind,
            spec,
            words,
            example.as_deref(),
            temporal_max_us,
            now,
        ));
    }
    if let Some(own) = now.filter(|own| !offered.iter().any(|(spec, _)| spec == own)) {
        choices.push(choice(
            kind,
            own,
            "your own",
            example.as_deref(),
            temporal_max_us,
            now,
        ));
    }
    Some(FormatOffer {
        column: column.column.clone(),
        kind,
        choices,
    })
}

fn choice(
    kind: FormatKind,
    spec: &str,
    words: &str,
    example: Option<&str>,
    temporal_max_us: Option<i64>,
    now: Option<&str>,
) -> FormatChoice {
    let printed = match (kind, temporal_max_us) {
        (FormatKind::Date, Some(us)) => DateFormat::parse(spec).ok().map(|f| f.format(us)),
        _ => example.and_then(|value| print(kind, spec, value)),
    };
    FormatChoice {
        format: Some(spec.to_string()),
        words: match printed {
            Some(printed) => format!("{printed} · {words}"),
            None => format!("{spec} · {words}"),
        },
        current: now == Some(spec),
    }
}

/// `value`, as the profile renders it, printed in `spec`: `None` when either does not parse.
#[must_use]
pub fn print(kind: FormatKind, spec: &str, value: &str) -> Option<String> {
    match kind {
        FormatKind::Number => {
            let number: f64 = value.trim().parse().ok()?;
            Some(NumberFormat::parse(spec)?.format(number))
        }
        FormatKind::Date => {
            let format = DateFormat::parse(spec).ok()?;
            Some(format.format(iso_instant_micros(value.trim())?))
        }
    }
}

/// Parse an ISO date (`YYYY-MM-DD`) or timestamp (`YYYY-MM-DD[ T]HH:MM[:SS[.ffffff]][Z]`) into
/// epoch microseconds. Returns `None` for strings carrying an unparsed timezone offset or
/// malformed time fields so timestamp formats fall back to the literal specifier instead of a
/// fabricated `00:00` (`timestamp_preference_examples_keep_time_of_day`).
fn iso_instant_micros(value: &str) -> Option<i64> {
    if value.len() == 10 {
        return iso_date_micros(value);
    }
    let day = iso_date_micros(value.get(..10)?)?;
    let sep = value.as_bytes().get(10).copied()?;
    if sep != b' ' && sep != b'T' {
        return None;
    }
    let rest = value
        .get(11..)?
        .strip_suffix('Z')
        .unwrap_or(value.get(11..)?);
    let (hms, frac) = match rest.split_once('.') {
        Some((hms, frac)) => (hms, Some(frac)),
        None => (rest, None),
    };
    let mut parts = hms.split(':');
    let hour: i64 = parts.next()?.parse().ok()?;
    let minute: i64 = parts.next()?.parse().ok()?;
    let second: i64 = match parts.next() {
        Some(s) => s.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let micros: i64 = match frac {
        None => 0,
        Some(digits) => {
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let take = digits.len().min(6);
            let mut scaled: i64 = digits[..take].parse().ok()?;
            for _ in take..6 {
                scaled *= 10;
            }
            scaled
        }
    };
    let time_us = ((hour * 3600 + minute * 60 + second) * 1_000_000) + micros;
    day.checked_add(time_us)
}

/// The window's handle on the format drop-down the Column section draws: the offer it declares
/// for the selected column before the dock draws, and the choice a click made, which the window takes
/// after.
#[derive(Clone, Default)]
pub struct FormatHandle(Rc<RefCell<FormatState>>);

#[derive(Default)]
struct FormatState {
    offer: Option<FormatOffer>,
    chosen: Option<(String, FormatKind, Option<String>)>,
}

impl FormatHandle {
    /// Declare this frame's offer: `None` draws no format drop-down.
    pub fn set(&self, offer: Option<FormatOffer>) {
        self.0.borrow_mut().offer = offer;
    }

    /// What was last declared.
    #[must_use]
    pub fn get(&self) -> Option<FormatOffer> {
        self.0.borrow().offer.clone()
    }

    /// Choose `choice` of the declared offer, as a click on its row does. A choice of a column
    /// other than the one declared is not taken.
    pub fn choose(&self, column: &str, choice: &FormatChoice) {
        let mut state = self.0.borrow_mut();
        let Some(kind) = state
            .offer
            .as_ref()
            .filter(|o| o.column == column)
            .map(|o| o.kind)
        else {
            return;
        };
        state.chosen = Some((column.to_string(), kind, choice.format.clone()));
    }

    /// The column, its kind and the format chosen since the last take: `None` in the format
    /// clears the preference.
    pub fn take_chosen(&self) -> Option<(String, FormatKind, Option<String>)> {
        self.0.borrow_mut().chosen.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::representation::Representation;

    fn facts(storage: &str, max: &str) -> ColumnFacts {
        ColumnFacts {
            column: "amount".into(),
            label: None,
            leaf: storage.into(),
            storage: storage.into(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 3,
            nulls: 0,
            invalid: 0,
            min: None,
            max: Some(max.into()),
            moments: None,
            distinct: 0,
            distinct_approximate: false,
            top_values: Vec::new(),
            temporal: None,
            title: None,
            icon: None,
            representation: Representation::default(),

            struct_path: Vec::new(),
        }
    }

    #[test]
    fn a_number_column_is_offered_number_formats_printed_on_its_greatest_value() {
        let offer = offer_for(&facts("DOUBLE", "1234567.891"), &Prefer::default()).unwrap();
        assert_eq!(offer.kind, FormatKind::Number);
        let words: Vec<&str> = offer.choices.iter().map(|c| c.words.as_str()).collect();
        assert_eq!(
            words,
            [
                DEFAULT_WORDS,
                "1,234,567.891 · grouped",
                "1,234,567.89 · two places",
                "1234568 · whole, ungrouped",
                "123456789.1% · percentage",
                "1.23M · compact",
            ]
        );
        assert!(
            offer.choices[0].current,
            "no preference reads as the default"
        );
        assert_eq!(offer.choices.iter().filter(|c| c.current).count(), 1);
    }

    #[test]
    fn the_recorded_preference_is_the_checked_row() {
        let prefer = Prefer {
            number_format: Some(",.2f".into()),
            date_format: Some("%Y".into()),
        };
        let offer = offer_for(&facts("BIGINT", "12"), &prefer).unwrap();
        let current: Vec<_> = offer.choices.iter().filter(|c| c.current).collect();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].format.as_deref(), Some(",.2f"));
    }

    #[test]
    fn a_hand_written_preference_is_listed_and_checked() {
        let prefer = Prefer {
            number_format: Some("+.4f".into()),
            date_format: None,
        };
        let offer = offer_for(&facts("DOUBLE", "2.5"), &prefer).unwrap();
        let last = offer.choices.last().unwrap();
        assert_eq!(last.format.as_deref(), Some("+.4f"));
        assert_eq!(last.words, "+2.5000 · your own");
        assert!(last.current);
        assert!(!offer.choices[0].current);
    }

    #[test]
    fn a_date_column_is_offered_date_formats() {
        let offer = offer_for(
            &facts("TIMESTAMP", "2024-03-05 10:00:00"),
            &Prefer::default(),
        )
        .unwrap();
        assert_eq!(offer.kind, FormatKind::Date);
        let words: Vec<&str> = offer.choices.iter().map(|c| c.words.as_str()).collect();
        assert_eq!(
            words,
            [
                DEFAULT_WORDS,
                "2024-03-05 · ISO date",
                "05 Mar 2024 · day month year",
                "Mar 2024 · month and year",
                "2024 · year",
            ]
        );
    }

    #[test]
    fn a_text_column_is_offered_nothing() {
        assert_eq!(offer_for(&facts("VARCHAR", "x"), &Prefer::default()), None);
    }

    #[test]
    fn choosing_sets_one_kind_and_leaves_the_other() {
        let prefer = Prefer {
            number_format: Some(",".into()),
            date_format: Some("%Y".into()),
        };
        let cleared = FormatKind::Number.put(&prefer, None);
        assert_eq!(cleared.number_format, None);
        assert_eq!(cleared.date_format.as_deref(), Some("%Y"));
    }

    #[test]
    fn a_choice_is_taken_only_for_the_declared_column() {
        let handle = FormatHandle::default();
        let offer = offer_for(&facts("DOUBLE", "1"), &Prefer::default()).unwrap();
        handle.set(Some(offer.clone()));
        handle.choose("other", &offer.choices[1]);
        assert_eq!(handle.take_chosen(), None);
        handle.choose("amount", &offer.choices[1]);
        assert_eq!(
            handle.take_chosen(),
            Some(("amount".into(), FormatKind::Number, Some(",".into())))
        );
        assert_eq!(handle.take_chosen(), None, "a choice is taken once");
    }

    #[test]
    fn grouped_preserves_sub_micro_and_fine_decimals_and_matches_recorded_comma() {
        let prefer = Prefer {
            number_format: Some(",".into()),
            date_format: None,
        };
        let offer = offer_for(&facts("DOUBLE", "0.12345678"), &prefer).unwrap();
        assert_eq!(
            offer.choices.len(),
            1 + NUMBER_FORMATS.len(),
            "recorded `,` must match grouped rather than adding a duplicate `your own` row"
        );
        assert!(offer.choices[1].current);
        assert_eq!(offer.choices[1].words, "0.12345678 · grouped");
        assert_eq!(
            print(FormatKind::Number, ",", "0.0000001").as_deref(),
            Some("1e-7")
        );
    }

    #[test]
    fn format_kind_accepts_only_valid_specifiers_of_its_kind() {
        for valid in [",", ",f", ",.2f", "~s", "%", "$,f", "$,.2f", "d"] {
            assert!(
                FormatKind::Number.accepts(valid),
                "{valid} is a number format"
            );
            assert!(
                !FormatKind::Date.accepts(valid),
                "{valid} is not a date format"
            );
        }
        assert!(
            !FormatKind::Number.accepts(".2q"),
            "unknown type letters are rejected"
        );
        assert!(!FormatKind::Number.accepts("~~"));
        assert!(
            !FormatKind::Number.accepts(""),
            "empty specifier is rejected"
        );
        assert!(!FormatKind::Date.accepts(""), "empty specifier is rejected");
        for valid in ["%Y-%m-%d", "%d %b %Y", "%b %Y", "%Y"] {
            assert!(FormatKind::Date.accepts(valid), "{valid} is a date format");
            assert!(
                !FormatKind::Number.accepts(valid),
                "{valid} is not a number format"
            );
        }
    }

    #[test]
    fn timestamp_preference_examples_keep_time_of_day() {
        let prefer = Prefer {
            number_format: None,
            date_format: Some("%H:%M".into()),
        };
        let offer = offer_for(&facts("TIMESTAMP", "2024-03-01 14:05:00"), &prefer).unwrap();
        let own = offer.choices.last().unwrap();
        assert_eq!(own.words, "14:05 · your own");
        assert!(own.current);

        // With an unparseable timezone suffix and no temporal max_us, falls back to the literal
        // specifier rather than fabricating 00:00.
        let tz_offer =
            offer_for(&facts("TIMESTAMPTZ", "2024-03-01 14:05:00+02:00"), &prefer).unwrap();
        assert_eq!(tz_offer.choices.last().unwrap().words, "%H:%M · your own");
    }

    #[test]
    fn time_column_with_temporal_distribution_does_not_fabricate_1970_dates() {
        let mut col = facts("TIME", "14:05:00");
        col.temporal = Some(brightfield_engine::profile::TemporalQuantiles {
            p5: "08:00:00".into(),
            p25: "10:00:00".into(),
            median: "12:00:00".into(),
            p75: "13:00:00".into(),
            p95: "14:05:00".into(),
            distribution: Some(brightfield_engine::profile::TemporalDistribution {
                min_us: 0,
                max_us: 50_700_000_000, // 14:05:00 since midnight, not Unix epoch
                bins: [0; brightfield_engine::profile::DISPLAY_BINS],
            }),
        });
        let offer = offer_for(&col, &Prefer::default()).unwrap();
        for choice in &offer.choices[1..] {
            assert!(
                !choice.words.contains("1970"),
                "TIME column must not format midnight microseconds as 1970: {}",
                choice.words
            );
        }
        assert_eq!(offer.choices[1].words, "%Y-%m-%d · ISO date");
    }
}

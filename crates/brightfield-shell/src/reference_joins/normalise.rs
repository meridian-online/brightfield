//! Deterministic key normalisation and postcode tidying shared between local
//! Rust matching and generated DuckDB join SQL.

use serde::{Deserialize, Serialize};

/// Canonicalisation applied to a column's values before matching against a
/// reference dataset key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalisationRule {
    /// Great Britain postcode tidying: strips spaces and hyphens, uppercases,
    /// and inserts a single space before the 3-character inward code
    /// (`sw1a1aa`, `SW1A  1AA`, `sw1a-1aa` -> `SW1A 1AA`).
    GbPostcode,
    /// US 5-digit ZIP / ZCTA tidying: zero-pads 1 to 5 digit numbers (`2139` ->
    /// `02139`) and coarsens hyphenated ZIP+4 (`02139-1234`, `2139-1234`) or
    /// 8 to 9 digit unhyphenated strings (`021391234`) to 5 digits.
    UsZip5,
    /// Australian 4-digit Postal Area tidying: zero-pads 1 to 4 digit numbers
    /// (`800` -> `0800`).
    AuPostcode4,
    /// US FIPS tidying: zero-pads 3 to 5 digit county codes to 5 digits and
    /// 1 to 2 digit state codes to 2 digits.
    FipsCode,
    /// Fixed-width 4-digit zero-padded code (for example UK SOC 2020).
    #[serde(rename = "fixed_width_4")]
    FixedWidth4,
    /// Trim whitespace and uppercase (`upper(trim(CAST(col AS VARCHAR)))`).
    UpperTrim,
    /// Lowercase, trim, and accent-fold country names
    /// (`strip_accents(lower(trim(CAST(col AS VARCHAR))))`).
    CountryNameFold,
    /// Trim leading and trailing whitespace without changing case.
    PlainTrim,
}

/// Result of applying a [`NormalisationRule`] to one raw value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalisedValue {
    /// Canonicalised key string used for pattern checks and membership tests.
    pub value: String,
    /// True when the rule coarsened a finer input (such as US ZIP+4 -> 5-digit
    /// ZCTA), so stricter coarsened grading thresholds apply.
    pub coarsened: bool,
    /// True when the value changed from the trimmed raw text.
    pub changed: bool,
}

impl NormalisationRule {
    /// Apply this rule deterministically to a raw value in Rust, agreeing with
    /// [`Self::duckdb_sql`].
    #[must_use]
    pub fn apply(self, raw: &str) -> NormalisedValue {
        let trimmed = raw.trim();
        match self {
            Self::GbPostcode => {
                let compact: String = trimmed
                    .chars()
                    .filter(|c| !c.is_whitespace() && *c != '-')
                    .flat_map(char::to_uppercase)
                    .collect();
                let value = if (5..=7).contains(&compact.len()) && compact.is_ascii() {
                    let split = compact.len() - 3;
                    format!("{} {}", &compact[..split], &compact[split..])
                } else {
                    trimmed.to_uppercase()
                };
                let changed = value != trimmed;
                NormalisedValue {
                    value,
                    coarsened: false,
                    changed,
                }
            }
            Self::UsZip5 => {
                if let Some((left, right)) = trimmed.split_once('-') {
                    let left_t = left.trim();
                    let right_t = right.trim();
                    if !left_t.is_empty()
                        && left_t.len() <= 5
                        && left_t.bytes().all(|b| b.is_ascii_digit())
                        && right_t.len() == 4
                        && right_t.bytes().all(|b| b.is_ascii_digit())
                    {
                        let value = format!("{left_t:0>5}");
                        NormalisedValue {
                            value,
                            coarsened: true,
                            changed: true,
                        }
                    } else {
                        NormalisedValue {
                            value: trimmed.to_string(),
                            coarsened: false,
                            changed: trimmed != raw,
                        }
                    }
                } else if (8..=9).contains(&trimmed.len())
                    && trimmed.bytes().all(|b| b.is_ascii_digit())
                {
                    let padded = format!("{trimmed:0>9}");
                    let value = padded[..5].to_string();
                    NormalisedValue {
                        value,
                        coarsened: true,
                        changed: true,
                    }
                } else if !trimmed.is_empty()
                    && trimmed.len() <= 5
                    && trimmed.bytes().all(|b| b.is_ascii_digit())
                {
                    let value = format!("{trimmed:0>5}");
                    let changed = value != trimmed;
                    NormalisedValue {
                        value,
                        coarsened: false,
                        changed,
                    }
                } else {
                    NormalisedValue {
                        value: trimmed.to_string(),
                        coarsened: false,
                        changed: trimmed != raw,
                    }
                }
            }
            Self::AuPostcode4 => {
                let value = if !trimmed.is_empty()
                    && trimmed.len() <= 4
                    && trimmed.bytes().all(|b| b.is_ascii_digit())
                {
                    format!("{trimmed:0>4}")
                } else {
                    trimmed.to_string()
                };
                let changed = value != trimmed;
                NormalisedValue {
                    value,
                    coarsened: false,
                    changed,
                }
            }
            Self::FipsCode => {
                let value = if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
                    if (3..=5).contains(&trimmed.len()) {
                        format!("{trimmed:0>5}")
                    } else if (1..=2).contains(&trimmed.len()) {
                        format!("{trimmed:0>2}")
                    } else {
                        trimmed.to_string()
                    }
                } else {
                    trimmed.to_string()
                };
                let changed = value != trimmed;
                NormalisedValue {
                    value,
                    coarsened: false,
                    changed,
                }
            }
            Self::FixedWidth4 => {
                let value = if !trimmed.is_empty()
                    && trimmed.len() <= 4
                    && trimmed.bytes().all(|b| b.is_ascii_digit())
                {
                    format!("{trimmed:0>4}")
                } else {
                    trimmed.to_string()
                };
                let changed = value != trimmed;
                NormalisedValue {
                    value,
                    coarsened: false,
                    changed,
                }
            }
            Self::UpperTrim => {
                let value = trimmed.to_uppercase();
                let changed = value != trimmed;
                NormalisedValue {
                    value,
                    coarsened: false,
                    changed,
                }
            }
            Self::CountryNameFold => {
                let value = fold_accents_lowercase(trimmed);
                let changed = value != trimmed;
                NormalisedValue {
                    value,
                    coarsened: false,
                    changed,
                }
            }
            Self::PlainTrim => NormalisedValue {
                value: trimmed.to_string(),
                coarsened: false,
                changed: trimmed != raw,
            },
        }
    }

    /// Emit the DuckDB SQL expression implementing this rule over `expr`
    /// (already quoted/qualified, such as `t."postcode"`).
    #[must_use]
    pub fn duckdb_sql(self, expr: &str) -> String {
        let as_text = format!("trim(CAST({expr} AS VARCHAR))");
        match self {
            Self::GbPostcode => {
                let compact = format!("regexp_replace(upper({as_text}), '[\\s-]+', '', 'g')");
                format!(
                    "CASE WHEN length({compact}) BETWEEN 5 AND 7 \
                     THEN left({compact}, length({compact}) - 3) || ' ' || right({compact}, 3) \
                     ELSE upper({as_text}) END"
                )
            }
            Self::UsZip5 => {
                let left_part = format!("trim(split_part({as_text}, '-', 1))");
                format!(
                    "CASE \
                     WHEN regexp_matches({as_text}, '^[0-9]{{1,5}}\\s*-\\s*[0-9]{{4}}$') THEN \
                       lpad({left_part}, 5, '0') \
                     WHEN regexp_matches({as_text}, '^[0-9]{{8,9}}$') \
                       THEN left(lpad({as_text}, 9, '0'), 5) \
                     WHEN regexp_matches({as_text}, '^[0-9]{{1,5}}$') \
                       THEN lpad({as_text}, 5, '0') \
                     ELSE {as_text} END"
                )
            }
            Self::AuPostcode4 => format!(
                "CASE WHEN regexp_matches({as_text}, '^[0-9]{{1,4}}$') \
                 THEN lpad({as_text}, 4, '0') ELSE {as_text} END"
            ),
            Self::FipsCode => format!(
                "CASE \
                 WHEN regexp_matches({as_text}, '^[0-9]{{3,5}}$') THEN lpad({as_text}, 5, '0') \
                 WHEN regexp_matches({as_text}, '^[0-9]{{1,2}}$') THEN lpad({as_text}, 2, '0') \
                 ELSE {as_text} END"
            ),
            Self::FixedWidth4 => format!(
                "CASE WHEN regexp_matches({as_text}, '^[0-9]{{1,4}}$') \
                 THEN lpad({as_text}, 4, '0') ELSE {as_text} END"
            ),
            Self::UpperTrim => format!("upper({as_text})"),
            Self::CountryNameFold => format!("strip_accents(lower({as_text}))"),
            Self::PlainTrim => as_text,
        }
    }

    /// Plain-English note describing the tidying applied, shown in inspectors
    /// when normalisation or coarsening modified any sampled value.
    #[must_use]
    pub const fn tidying_note(self, coarsened: bool) -> Option<&'static str> {
        match self {
            Self::GbPostcode => Some("tidies postcode spacing and case"),
            Self::UsZip5 if coarsened => Some("tidies ZIP+4 to 5-digit ZCTA"),
            Self::UsZip5 => Some("pads 5-digit ZIP codes"),
            Self::AuPostcode4 => Some("pads 4-digit postcodes"),
            Self::FipsCode => Some("pads FIPS leading zeros"),
            Self::FixedWidth4 => Some("pads 4-digit codes"),
            Self::CountryNameFold => Some("ignores case and accents"),
            Self::UpperTrim => Some("ignores case and spaces"),
            Self::PlainTrim => None,
        }
    }
}

/// Accent-folding lowercase matching DuckDB's `strip_accents(lower(x))` for
/// Latin country names in `naturalearth/country_names`.
fn fold_accents_lowercase(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars().flat_map(char::to_lowercase) {
        let folded = match ch {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ĥ' | 'ħ' => 'h',
            'í' | 'ì' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
            'ĵ' => 'j',
            'ķ' => 'k',
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' => 's',
            'ţ' | 'ť' | 'ŧ' => 't',
            'ú' | 'ù' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ŵ' => 'w',
            'ý' | 'ÿ' | 'ŷ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            other => other,
        };
        out.push(folded);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_duckdb(rule: NormalisationRule, input: &str) -> String {
        let conn = duckdb::Connection::open_in_memory().expect("duckdb opens");
        let escaped = input.replace('\'', "''");
        let sql = format!("SELECT {}", rule.duckdb_sql(&format!("'{escaped}'")));
        conn.query_row(&sql, [], |row| row.get(0))
            .expect("duckdb evaluates normalisation SQL")
    }

    #[test]
    fn rust_and_duckdb_agree_on_gb_postcodes() {
        for (raw, want) in [
            ("sw1a1aa", "SW1A 1AA"),
            ("SW1A  1AA", "SW1A 1AA"),
            (" sw1a-1aa ", "SW1A 1AA"),
            ("m11ae", "M1 1AE"),
            ("EC1A 1BB", "EC1A 1BB"),
            ("BT1 1AA", "BT1 1AA"),
        ] {
            let rust_val = NormalisationRule::GbPostcode.apply(raw);
            let duck_val = eval_duckdb(NormalisationRule::GbPostcode, raw);
            assert_eq!(rust_val.value, want, "raw={raw}");
            assert_eq!(duck_val, want, "duckdb raw={raw}");
            assert!(!rust_val.coarsened);
        }
    }

    #[test]
    fn rust_and_duckdb_agree_on_us_zip5_and_zip_plus_4() {
        for (raw, want, want_coarsened) in [
            ("2139", "02139", false),
            ("02139", "02139", false),
            ("02139-1234", "02139", true),
            ("2139-1234", "02139", true),
            ("021391234", "02139", true),
            ("21391234", "02139", true),
            ("2024-01-15", "2024-01-15", false),
            ("2139-AB", "2139-AB", false),
            ("-1234", "-1234", false),
            ("555-123", "555-123", false),
        ] {
            let rust_val = NormalisationRule::UsZip5.apply(raw);
            let duck_val = eval_duckdb(NormalisationRule::UsZip5, raw);
            assert_eq!(rust_val.value, want, "raw={raw}");
            assert_eq!(rust_val.coarsened, want_coarsened, "coarsened raw={raw}");
            assert_eq!(duck_val, want, "duckdb raw={raw}");
        }
    }

    #[test]
    fn rust_and_duckdb_agree_on_au_fips_soc_and_country_names() {
        for (rule, raw, want) in [
            (NormalisationRule::AuPostcode4, "800", "0800"),
            (NormalisationRule::AuPostcode4, "2000", "2000"),
            (NormalisationRule::FipsCode, "6037", "06037"),
            (NormalisationRule::FipsCode, "6", "06"),
            (NormalisationRule::FixedWidth4, "111", "0111"),
            (NormalisationRule::UpperTrim, " gbr ", "GBR"),
            (
                NormalisationRule::CountryNameFold,
                " Côte d'Ivoire ",
                "cote d'ivoire",
            ),
            (NormalisationRule::PlainTrim, " 0002-1433 ", "0002-1433"),
        ] {
            let rust_val = rule.apply(raw);
            let duck_val = eval_duckdb(rule, raw);
            assert_eq!(rust_val.value, want, "rule={rule:?} raw={raw}");
            assert_eq!(duck_val, want, "duckdb rule={rule:?} raw={raw}");
        }
    }
}

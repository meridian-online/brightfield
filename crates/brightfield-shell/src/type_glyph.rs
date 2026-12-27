//! FineType glyphs: maps a column's semantic type, catalogue entry, or
//! storage type to an icon from the design system's Tabler set.

use brightfield_engine::semantic::{SchemaCatalogue, SemanticType};
use meridian_egui::icons::{self, Icon};

/// A column's type glyph, drawn from the design system's Tabler icon set.
#[derive(Debug, Clone, Copy)]
pub enum Glyph {
    /// A Tabler outline icon from `meridian-egui`.
    Icon(Icon),
}

impl PartialEq for Glyph {
    fn eq(&self, other: &Self) -> bool {
        self.icon().name == other.icon().name
    }
}

impl Eq for Glyph {}

impl Glyph {
    /// The underlying Tabler [`Icon`].
    #[must_use]
    pub const fn icon(self) -> Icon {
        match self {
            Self::Icon(icon) => icon,
        }
    }

    /// The Tabler icon's kebab-case name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.icon().name
    }

    /// Paint this glyph into `rect` in `colour`.
    pub fn paint(self, painter: &egui::Painter, rect: egui::Rect, colour: egui::Color32) {
        self.icon().paint(painter, rect, colour);
    }
}

/// Choose the column glyph from its coordinate status, trusted FineType label,
/// optional [`SchemaCatalogue`] icon override, and DuckDB storage type.
#[must_use]
pub fn glyph_for(
    semantic: &SemanticType,
    storage: &str,
    catalogue: Option<&SchemaCatalogue>,
    coordinate: bool,
) -> Glyph {
    let label = match semantic {
        SemanticType::Labelled { label, .. } => Some(label.as_str()),
        _ => None,
    };
    let icon_name = label.and_then(|l| catalogue.and_then(|cat| cat.icon(l)));
    glyph_for_resolved(label, icon_name, storage, coordinate)
}

/// The glyph a column of `profile` draws in a column list, the one the grid's
/// header draws: by the label and icon the column's `facts` hold, else by the
/// profile's own label and the catalogue's icon for it.
///
/// The facts lead because a profile of the rows a `where` keeps, or of a typed
/// statement's, carries no FineType type of its own.
#[must_use]
pub fn glyph_for_column(
    profile: &brightfield_engine::ColumnProfile,
    facts: Option<&crate::one_step::ColumnFacts>,
    catalogue: Option<&SchemaCatalogue>,
) -> Glyph {
    let label = facts
        .and_then(|f| f.label.as_deref())
        .or(match &profile.semantic {
            SemanticType::Labelled { label, .. } => Some(label.as_str()),
            _ => None,
        });
    let icon = facts
        .and_then(|f| f.icon.as_deref())
        .or_else(|| catalogue?.icon(label?));
    glyph_for_resolved(
        label,
        icon,
        &profile.type_name,
        facts.is_some_and(|f| f.coordinate),
    )
}

/// Choose the column glyph when an already-resolved usable label and optional
/// catalogue icon name are on hand.
#[must_use]
pub(crate) fn glyph_for_resolved(
    label: Option<&str>,
    icon_name: Option<&str>,
    storage: &str,
    coordinate: bool,
) -> Glyph {
    if coordinate {
        return Glyph::Icon(icons::CURRENT_LOCATION);
    }
    if let Some(label) = label {
        if let Some(icon) = icon_name.and_then(Icon::by_name) {
            return Glyph::Icon(icon);
        }
        if let Some(icon) = family_of(label).and_then(family_icon) {
            return Glyph::Icon(icon);
        }
    }
    Glyph::Icon(storage_fallback(storage))
}

fn family_of(label: &str) -> Option<&str> {
    let dot1 = label.find('.')?;
    let rest = &label[dot1 + 1..];
    match rest.find('.') {
        Some(dot2) => Some(&label[..dot1 + 1 + dot2]),
        None => Some(label),
    }
}

const fn family_icon(family: &str) -> Option<Icon> {
    let bytes = family.as_bytes();
    let icon = match bytes {
        b"datetime.date" => icons::CALENDAR,
        b"datetime.timestamp" => icons::CLOCK,
        b"datetime.time" => icons::CLOCK_HOUR_4,
        b"datetime.component" => icons::CALENDAR_EVENT,
        b"datetime.offset" => icons::WORLD_LONGITUDE,
        b"datetime.epoch" => icons::HASH,
        b"datetime.period" => icons::CALENDAR_STATS,
        b"datetime.duration" => icons::HOURGLASS,
        b"geography.coordinate" => icons::CURRENT_LOCATION,
        b"geography.location" => icons::MAP_PIN,
        b"geography.address" => icons::MAILBOX,
        b"geography.transportation" => icons::PLANE,
        b"geography.index" => icons::GRID_DOTS,
        b"geography.format" => icons::MAP,
        b"geography.contact" => icons::PHONE,
        b"finance.currency" => icons::COIN,
        b"finance.securities" => icons::CHART_CANDLE,
        b"finance.banking" => icons::BUILDING_BANK,
        b"finance.rate" => icons::PERCENTAGE,
        b"finance.crypto" => icons::CURRENCY_BITCOIN,
        b"finance.payment" => icons::CREDIT_CARD,
        b"identity.person" => icons::USER,
        b"identity.medical" => icons::STETHOSCOPE,
        b"identity.government" => icons::ID,
        b"identity.commerce" => icons::BARCODE,
        b"identity.industry" => icons::BUILDING_FACTORY,
        b"identity.occupation" => icons::BUILDING_FACTORY,
        b"identity.academic" => icons::SCHOOL,
        b"representation.numeric" => icons::HASH,
        b"representation.scientific" => icons::FLASK,
        b"representation.text" => icons::LETTER_CASE,
        b"representation.identifier" => icons::KEY,
        b"representation.file" => icons::FILE,
        b"representation.format" => icons::CODE_DOTS,
        b"representation.boolean" => icons::TOGGLE_LEFT,
        b"representation.discrete" => icons::LIST_NUMBERS,
        b"technology.internet" => icons::WORLD_WWW,
        b"technology.code" => icons::CODE,
        b"technology.identifier" => icons::FINGERPRINT,
        b"technology.development" => icons::GIT_BRANCH,
        b"technology.cryptographic" => icons::LOCK,
        b"technology.filesystem" => icons::FOLDER,
        b"technology.cloud" => icons::CLOUD,
        b"container.object" => icons::BRACES,
        b"container.array" => icons::BRACKETS,
        b"container.key_value" => icons::LIST_DETAILS,
        _ => return None,
    };
    Some(icon)
}

fn storage_fallback(storage: &str) -> Icon {
    if storage.trim_end().ends_with(']') {
        return icons::QUESTION_MARK;
    }
    let base = crate::chart_kinds::type_base(storage);
    let b = base.as_str();
    if matches!(
        b,
        "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "INT"
            | "INT1"
            | "INT2"
            | "INT4"
            | "INT8"
            | "INT16"
            | "INT32"
            | "INT64"
            | "INT128"
            | "BIGINT"
            | "HUGEINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
            | "UHUGEINT"
            | "UINT8"
            | "UINT16"
            | "UINT32"
            | "UINT64"
            | "UINT128"
            | "SIGNED"
            | "SHORT"
            | "LONG"
            | "FLOAT"
            | "FLOAT4"
            | "FLOAT8"
            | "REAL"
            | "DOUBLE"
            | "DOUBLE PRECISION"
            | "DECIMAL"
            | "NUMERIC"
            | "DEC"
    ) {
        return icons::HASH;
    }
    if b.starts_with("DATE") || b.starts_with("TIME") || b == "INTERVAL" {
        return icons::CLOCK;
    }
    if matches!(
        b,
        "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR" | "NVARCHAR" | "NCHAR" | "UUID" | "ENUM"
    ) {
        return icons::LETTER_CASE;
    }
    if matches!(b, "BOOLEAN" | "BOOL") {
        return icons::TOGGLE_LEFT;
    }
    icons::QUESTION_MARK
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use brightfield_engine::semantic::{parse_schema_catalogue, ValueCheck};
    use brightfield_protocol::silver::FinetypeTransforms;

    use super::*;

    fn labelled(label: &str) -> SemanticType {
        SemanticType::Labelled {
            label: label.to_owned(),
            confidence: 0.99,
            check: ValueCheck::NoConstraint,
        }
    }

    #[test]
    fn a_date_label_draws_a_calendar() {
        let g = glyph_for(&labelled("datetime.date.iso"), "VARCHAR", None, false);
        assert_eq!(g, Glyph::Icon(icons::CALENDAR));
    }

    #[test]
    fn a_coordinate_label_draws_the_coordinate_glyph() {
        let g = glyph_for(
            &labelled("geography.coordinate.latitude"),
            "DOUBLE",
            None,
            false,
        );
        assert_eq!(g, Glyph::Icon(icons::CURRENT_LOCATION));
    }

    #[test]
    fn a_paired_coordinate_keeps_its_glyph_whatever_its_label() {
        let unlabelled = glyph_for(&SemanticType::Unlabelled, "DOUBLE", None, true);
        assert_eq!(unlabelled, Glyph::Icon(icons::CURRENT_LOCATION));

        let numeric = glyph_for(
            &labelled("representation.numeric.decimal_number"),
            "DOUBLE",
            None,
            true,
        );
        assert_eq!(numeric, Glyph::Icon(icons::CURRENT_LOCATION));

        let catalogue = parse_schema_catalogue(
            r#"[
              {"x-finetype-label": "identity.person.email", "pattern": "^.+@.+$", "x-finetype-icon": "mail"}
            ]"#,
        )
        .expect("catalogue parses");
        let overridden = glyph_for(
            &labelled("identity.person.email"),
            "VARCHAR",
            Some(&catalogue),
            true,
        );
        assert_eq!(overridden, Glyph::Icon(icons::CURRENT_LOCATION));
    }

    #[test]
    fn a_catalogue_icon_wins_over_the_family() {
        let catalogue = parse_schema_catalogue(
            r#"[
              {"x-finetype-label": "identity.person.email", "pattern": "^.+@.+$", "x-finetype-icon": "mail"},
              {"x-finetype-label": "identity.person.full_name", "pattern": ".+", "x-finetype-icon": "not-in-manifest"}
            ]"#,
        )
        .expect("catalogue parses");

        let g = glyph_for(
            &labelled("identity.person.email"),
            "VARCHAR",
            Some(&catalogue),
            false,
        );
        assert_eq!(g, Glyph::Icon(icons::MAIL));

        let unknown_icon = glyph_for(
            &labelled("identity.person.full_name"),
            "VARCHAR",
            Some(&catalogue),
            false,
        );
        assert_eq!(unknown_icon, Glyph::Icon(icons::USER));
    }

    #[test]
    fn an_unlabelled_varchar_draws_the_text_fallback() {
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "VARCHAR", None, false),
            Glyph::Icon(icons::LETTER_CASE)
        );
        assert_eq!(
            glyph_for(&SemanticType::NotAsked, "VARCHAR", None, false),
            Glyph::Icon(icons::LETTER_CASE)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "DOUBLE", None, false),
            Glyph::Icon(icons::HASH)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "DECIMAL(18,3)", None, false),
            Glyph::Icon(icons::HASH)
        );
        assert_eq!(
            glyph_for(
                &SemanticType::Unlabelled,
                "TIMESTAMP WITH TIME ZONE",
                None,
                false
            ),
            Glyph::Icon(icons::CLOCK)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "BOOLEAN", None, false),
            Glyph::Icon(icons::TOGGLE_LEFT)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "UUID", None, false),
            Glyph::Icon(icons::LETTER_CASE)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "ENUM", None, false),
            Glyph::Icon(icons::LETTER_CASE)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "BLOB", None, false),
            Glyph::Icon(icons::QUESTION_MARK)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "VARCHAR[]", None, false),
            Glyph::Icon(icons::QUESTION_MARK)
        );
    }

    #[test]
    fn parameterised_array_types_fall_back_to_question_mark() {
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "DECIMAL(18,3)[]", None, false),
            Glyph::Icon(icons::QUESTION_MARK)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "VARCHAR(10)[]", None, false),
            Glyph::Icon(icons::QUESTION_MARK)
        );
        assert_eq!(
            glyph_for(&SemanticType::Unlabelled, "INT[3]", None, false),
            Glyph::Icon(icons::QUESTION_MARK)
        );
    }

    #[test]
    fn an_unusable_label_takes_the_storage_fallback() {
        let catalogue = parse_schema_catalogue(
            r#"[
              {"x-finetype-label": "datetime.date.iso", "pattern": "^\\d{4}-\\d{2}-\\d{2}$", "x-finetype-icon": "calendar"}
            ]"#,
        )
        .expect("catalogue parses");
        let unusable = SemanticType::Unusable {
            label: "datetime.date.iso".to_owned(),
            confidence: 0.95,
            checked: 10,
            failed: 8,
            first_failure: Some("not a date".to_owned()),
        };
        assert_eq!(
            glyph_for(&unusable, "VARCHAR", Some(&catalogue), false),
            Glyph::Icon(icons::LETTER_CASE)
        );
        assert_eq!(
            glyph_for(&unusable, "BIGINT", Some(&catalogue), false),
            Glyph::Icon(icons::HASH)
        );
    }

    #[test]
    fn every_finetype_family_has_a_glyph() {
        let transforms = FinetypeTransforms::vendored();
        let mut seen_families = BTreeSet::new();
        for label in transforms.labels() {
            let mut parts = label.split('.');
            let domain = parts.next().expect("domain");
            let family = parts.next().expect("family");
            let key = format!("{domain}.{family}");
            seen_families.insert(key.clone());

            // Use "BLOB" storage so any missing family falls through to
            // `question-mark` instead of accidentally matching a fallback.
            let g = glyph_for(&labelled(label), "BLOB", None, false);
            assert_ne!(
                g.name(),
                icons::QUESTION_MARK.name,
                "label {label} (family {key}) fell through to question-mark"
            );
        }
        assert!(
            !seen_families.is_empty(),
            "vendored transforms produced no families"
        );
    }
}

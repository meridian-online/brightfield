//! `geocode-address` in the window: look up written addresses in a supplied
//! address table to get their points, or find the nearest address to each
//! point.

use super::map_shapes::{form as draw_fields, Field, FieldKind, FieldNote, When};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MODES: [(&str, &str); 2] = [
    ("forward", "Address to point"),
    ("reverse", "Point to address"),
];

/// Fields drawn for `geocode-address` in the inspector's Operation section.
pub static FIELDS: [Field; 11] = [
    Field {
        key: "mode",
        caption: "MODE",
        kind: FieldKind::Choice {
            options: &MODES,
            default: Some("forward"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "address",
        caption: "ADDRESS COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: Some(When {
            key: "mode",
            values: &["forward"],
        }),
        note: None,
    },
    Field {
        key: "geometry",
        caption: "POINT COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: Some(When {
            key: "mode",
            values: &["reverse"],
        }),
        note: None,
    },
    Field {
        key: "address_columns",
        caption: "REFERENCE ADDRESS COLUMNS",
        kind: FieldKind::RoleColumnList {
            role: "addresses",
            hint: "comma-separated address columns",
        },
        when: None,
        note: None,
    },
    Field {
        key: "address_geometry",
        caption: "REFERENCE POINT COLUMN",
        kind: FieldKind::RoleColumn {
            role: "addresses",
            optional: None,
            hint: "point column in addresses table",
        },
        when: None,
        note: None,
    },
    Field {
        key: "postcode_column",
        caption: "REFERENCE POSTCODE COLUMN (OPTIONAL)",
        kind: FieldKind::RoleColumn {
            role: "addresses",
            optional: Some("None"),
            hint: "optional postcode column",
        },
        when: Some(When {
            key: "mode",
            values: &["forward"],
        }),
        note: None,
    },
    Field {
        key: "max_distance",
        caption: "MAXIMUM DISTANCE (OPTIONAL)",
        kind: FieldKind::Number { hint: "100" },
        when: Some(When {
            key: "mode",
            values: &["reverse"],
        }),
        note: Some(FieldNote::Static("In metres.")),
    },
    Field {
        key: "into",
        caption: "RESULT COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn {
            hint: "geometry (forward) or address (reverse)",
        },
        when: None,
        note: None,
    },
    Field {
        key: "matched_on_column",
        caption: "MATCHED-ON COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn { hint: "matched_on" },
        when: Some(When {
            key: "mode",
            values: &["forward"],
        }),
        note: None,
    },
    Field {
        key: "match_count_column",
        caption: "MATCH-COUNT COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn {
            hint: "match_count",
        },
        when: Some(When {
            key: "mode",
            values: &["forward"],
        }),
        note: None,
    },
    Field {
        key: "distance_column",
        caption: "DISTANCE COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn { hint: "distance" },
        when: Some(When {
            key: "mode",
            values: &["reverse"],
        }),
        note: None,
    },
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("geocode-address");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let Some((addresses, _)) = b.taken.first() else {
        return Err(format!("{title} needs a second table of known addresses."));
    };
    let address = b
        .column
        .or_else(|| b.columns.first().map(String::as_str))
        .ok_or_else(|| format!("{title} needs a column."))?;
    let mut draft = Draft::empty("geocode-address");
    draft.on = Some(table.to_string());
    draft.reads = vec![("addresses".to_string(), addresses.clone())];
    draft.set("address", address.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draw_fields(draft, ui, cx, &FIELDS)
}

static UI: OperationUi = OperationUi {
    long_name: "geocode-address",
    verb: "geocode-address",
    stage: Stage::Model,
    icon: "mailbox",
    starts: &[
        Start::Spine { role: "addresses" },
        Start::Cell,
        Start::Header(HeaderPart::Menu),
    ],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "geocoded",
        from: By::Nothing,
        with_by: false,
    },
};

/// Brightfield's slot for `geocode-address`.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::empty_description;
    use crate::operation_ui::map_shapes::switch;
    use brightfield_protocol::silver::FinetypeTransforms;

    #[test]
    fn begin_opens_forward_without_guessing_reference_columns_and_switches_clear() {
        let cols = vec!["id".into(), "raw_address".into(), "pt".into()];
        let taken = vec![(
            "known".into(),
            vec!["street".into(), "postcode".into(), "geom".into()],
        )];
        let desc = empty_description("geocode-address");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Spine { role: "addresses" },
            table: Some("orders"),
            column: Some("raw_address"),
            columns: &cols,
            facts: &[],
            description: &desc,
            taken: &taken,
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins forward");
        assert_eq!(draft.value("address"), Some("raw_address"));
        assert_eq!(draft.value("address_columns"), None);
        assert_eq!(draft.value("address_geometry"), None);

        draft.set("postcode_column", "postcode".into());
        draft.set("matched_on_column", "m_on".into());
        draft.set("match_count_column", "m_cnt".into());
        switch(&mut draft, &FIELDS, "mode", "reverse");
        assert_eq!(draft.value("address"), Some(""));
        assert_eq!(draft.value("postcode_column"), Some(""));
        assert_eq!(draft.value("matched_on_column"), Some(""));
        assert_eq!(draft.value("match_count_column"), Some(""));

        draft.set("geometry", "pt".into());
        draft.set("max_distance", "250".into());
        draft.set("distance_column", "dist".into());
        switch(&mut draft, &FIELDS, "mode", "forward");
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("geometry"), Some(""));
        assert_eq!(draft.value("max_distance"), Some(""));
        assert_eq!(draft.value("distance_column"), Some(""));
    }
}

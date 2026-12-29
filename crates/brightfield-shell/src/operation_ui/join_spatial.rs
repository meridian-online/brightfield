//! `join-spatial` in the window: join two tables where their shapes intersect,
//! contain, lie within, touch, or lie within a distance.

use super::map_shapes::{
    form as draw_fields, other_shape_default, shape_or_refuse, Field, FieldKind, FieldNote, When,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const RELATIONS: [(&str, &str); 5] = [
    ("intersects", "Intersects"),
    ("contains", "Contains"),
    ("within", "Within"),
    ("touches", "Touches"),
    ("within_distance", "Within distance"),
];

const SURFACES: [(&str, &str); 2] = [("plane", "Flat plane"), ("earth", "Earth (metres)")];

const KINDS: [(&str, &str); 2] = [
    ("left", "Left (keep all rows)"),
    ("inner", "Inner (matched only)"),
];

/// Fields drawn for `join-spatial` in the inspector's Operation section.
pub static FIELDS: [Field; 7] = [
    Field {
        key: "geometry",
        caption: "SHAPE COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: None,
        note: None,
    },
    Field {
        key: "other_geometry",
        caption: "OTHER TABLE SHAPE COLUMN",
        kind: FieldKind::RoleColumn {
            role: "other",
            optional: Some("Same name as geometry"),
            hint: "same name as geometry",
        },
        when: None,
        note: None,
    },
    Field {
        key: "relation",
        caption: "RELATION",
        kind: FieldKind::Choice {
            options: &RELATIONS,
            default: Some("intersects"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "distance",
        caption: "DISTANCE",
        kind: FieldKind::Number { hint: "100" },
        when: Some(When {
            key: "relation",
            values: &["within_distance"],
        }),
        note: Some(FieldNote::BySurface {
            plane: "In the unit of the coordinates.",
            earth: "In metres (longitude and latitude in degrees).",
        }),
    },
    Field {
        key: "surface",
        caption: "SURFACE",
        kind: FieldKind::Choice {
            options: &SURFACES,
            default: Some("plane"),
        },
        when: Some(When {
            key: "relation",
            values: &["within_distance"],
        }),
        note: None,
    },
    Field {
        key: "kind",
        caption: "JOIN KIND",
        kind: FieldKind::Choice {
            options: &KINDS,
            default: Some("left"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "prefix",
        caption: "OTHER COLUMNS PREFIX (OPTIONAL)",
        kind: FieldKind::Text {
            hint: "other table name",
        },
        when: None,
        note: None,
    },
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("join-spatial");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let Some((other, other_cols)) = b.taken.first() else {
        return Err(format!("{title} needs a second table."));
    };
    let geometry = shape_or_refuse(b, &title)?;
    let other_geometry = other_shape_default(&geometry, other_cols);
    let mut draft = Draft::empty("join-spatial");
    draft.on = Some(table.to_string());
    draft.reads = vec![("other".to_string(), other.clone())];
    draft.set("geometry", geometry);
    if !other_geometry.is_empty() {
        draft.set("other_geometry", other_geometry);
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draw_fields(draft, ui, cx, &FIELDS)
}

static UI: OperationUi = OperationUi {
    long_name: "join-spatial",
    verb: "join-spatial",
    stage: Stage::Model,
    icon: "arrows-join",
    starts: &[
        Start::Spine { role: "other" },
        Start::Cell,
        Start::Header(HeaderPart::Menu),
    ],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "joined_by_place",
        from: By::Read("other"),
        with_by: false,
    },
};

/// Brightfield's slot for `join-spatial`.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::{empty_description, test_fact};
    use crate::operation_ui::map_shapes::switch;
    use brightfield_protocol::silver::FinetypeTransforms;

    #[test]
    fn begin_defaults_and_switching_relation_clears_distance_and_surface() {
        let cols = vec!["id".into(), "geom".into()];
        let facts = vec![test_fact("id", "BIGINT"), test_fact("geom", "GEOMETRY")];
        let taken = vec![("zones".into(), vec!["id".into(), "geom".into()])];
        let desc = empty_description("join-spatial");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Spine { role: "other" },
            table: Some("sites"),
            column: Some("id"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &taken,
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins with same-name default");
        assert_eq!(draft.value("geometry"), Some("geom"));
        assert_eq!(draft.value("other_geometry"), None);

        switch(&mut draft, &FIELDS, "relation", "within_distance");
        draft.set("distance", "250".into());
        switch(&mut draft, &FIELDS, "surface", "earth");
        switch(&mut draft, &FIELDS, "relation", "intersects");
        assert_eq!(draft.value("relation"), Some(""));
        assert_eq!(draft.value("distance"), Some(""));
        assert_eq!(draft.value("surface"), Some(""));
    }
}

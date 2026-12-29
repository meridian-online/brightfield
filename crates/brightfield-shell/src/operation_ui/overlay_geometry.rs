//! `overlay-geometry` in the window: cut the shapes of one table by another
//! table's shapes (intersection, clip, difference, or union).

use super::map_shapes::{
    form as draw_fields, other_shape_default, shape_or_refuse, Field, FieldKind, When,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const KINDS: [(&str, &str); 4] = [
    ("intersection", "Intersection"),
    ("clip", "Clip"),
    ("difference", "Difference"),
    ("union", "Union"),
];

/// Fields drawn for `overlay-geometry` in the inspector's Operation section.
pub static FIELDS: [Field; 4] = [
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
        key: "kind",
        caption: "OVERLAY KIND",
        kind: FieldKind::Choice {
            options: &KINDS,
            default: Some("intersection"),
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
        when: Some(When {
            key: "kind",
            values: &["intersection", "union"],
        }),
        note: None,
    },
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("overlay-geometry");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let Some((other, other_cols)) = b.taken.first() else {
        return Err(format!("{title} needs a second table."));
    };
    let geometry = shape_or_refuse(b, &title)?;
    let other_geometry = other_shape_default(&geometry, other_cols);
    let mut draft = Draft::empty("overlay-geometry");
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
    long_name: "overlay-geometry",
    verb: "overlay-geometry",
    stage: Stage::Model,
    icon: "git-branch",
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
        word: "overlaid",
        from: By::Read("other"),
        with_by: false,
    },
};

/// Brightfield's slot for `overlay-geometry`.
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
    fn begin_defaults_and_clip_clears_prefix() {
        let cols = vec!["id".into(), "parcel".into()];
        let facts = vec![test_fact("id", "BIGINT"), test_fact("parcel", "GEOMETRY")];
        let taken = vec![("mask".into(), vec!["id".into(), "geom".into()])];
        let desc = empty_description("overlay-geometry");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Spine { role: "other" },
            table: Some("parcels"),
            column: Some("id"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &taken,
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins with mask's geom");
        assert_eq!(draft.value("geometry"), Some("parcel"));
        assert_eq!(draft.value("other_geometry"), Some("geom"));

        draft.set("prefix", "m_".into());
        switch(&mut draft, &FIELDS, "kind", "clip");
        assert_eq!(draft.value("kind"), Some("clip"));
        assert_eq!(draft.value("prefix"), Some(""));
    }
}

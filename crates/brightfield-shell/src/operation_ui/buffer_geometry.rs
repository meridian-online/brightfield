//! `buffer-geometry` in the window: grow each shape outward by a distance, or
//! shrink an area inward.

use super::map_shapes::{form as draw_fields, shape_or_refuse, Field, FieldKind, FieldNote};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// Fields drawn for `buffer-geometry` in the inspector's Operation section.
pub static FIELDS: [Field; 4] = [
    Field {
        key: "geometry",
        caption: "SHAPE COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: None,
        note: None,
    },
    Field {
        key: "distance",
        caption: "DISTANCE",
        kind: FieldKind::Number { hint: "1" },
        when: None,
        note: Some(FieldNote::Static(
            "In the unit of the coordinates. Negative shrinks an area.",
        )),
    },
    Field {
        key: "segments",
        caption: "SEGMENTS PER QUARTER CIRCLE (OPTIONAL)",
        kind: FieldKind::Number { hint: "8" },
        when: None,
        note: None,
    },
    Field {
        key: "into",
        caption: "NEW COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn {
            hint: "replace shape column",
        },
        when: None,
        note: None,
    },
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("buffer-geometry");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let geometry = shape_or_refuse(b, &title)?;
    let mut draft = Draft::empty("buffer-geometry");
    draft.on = Some(table.to_string());
    draft.set("geometry", geometry);
    draft.set("distance", "1".to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draw_fields(draft, ui, cx, &FIELDS)
}

static UI: OperationUi = OperationUi {
    long_name: "buffer-geometry",
    verb: "buffer-geometry",
    stage: Stage::Model,
    icon: "world",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "buffered",
        from: By::Name("geometry"),
        with_by: false,
    },
};

/// Brightfield's slot for `buffer-geometry`.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::{empty_description, test_fact};
    use brightfield_protocol::silver::FinetypeTransforms;

    #[test]
    fn begin_opens_with_distance_one_on_shape_column() {
        let cols = vec!["id".into(), "geom".into()];
        let facts = vec![test_fact("id", "BIGINT"), test_fact("geom", "GEOMETRY")];
        let desc = empty_description("buffer-geometry");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("zones"),
            column: Some("id"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let draft = begin(&b).expect("begins with distance 1");
        assert_eq!(draft.value("geometry"), Some("geom"));
        assert_eq!(draft.value("distance"), Some("1"));
    }
}

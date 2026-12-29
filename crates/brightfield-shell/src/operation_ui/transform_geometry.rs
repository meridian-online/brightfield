//! `transform-geometry` in the window: reproject, simplify, repair, flip, or
//! take the centroid or bounding box of each shape.

use super::map_shapes::{form as draw_fields, shape_or_refuse, Field, FieldKind, FieldNote, When};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const CHANGES: [(&str, &str); 6] = [
    ("centroid", "Centroid"),
    ("envelope", "Bounding box"),
    ("reproject", "Reproject"),
    ("simplify", "Simplify"),
    ("repair", "Repair"),
    ("flip", "Flip x and y"),
];

/// Fields drawn for `transform-geometry` in the inspector's Operation section.
pub static FIELDS: [Field; 6] = [
    Field {
        key: "geometry",
        caption: "SHAPE COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: None,
        note: None,
    },
    Field {
        key: "change",
        caption: "CHANGE",
        kind: FieldKind::Choice {
            options: &CHANGES,
            default: None,
        },
        when: None,
        note: None,
    },
    Field {
        key: "to_crs",
        caption: "TO COORDINATE SYSTEM",
        kind: FieldKind::Text { hint: "EPSG:3857" },
        when: Some(When {
            key: "change",
            values: &["reproject"],
        }),
        note: None,
    },
    Field {
        key: "from_crs",
        caption: "FROM COORDINATE SYSTEM (OPTIONAL)",
        kind: FieldKind::Text {
            hint: "from column CRS",
        },
        when: Some(When {
            key: "change",
            values: &["reproject"],
        }),
        note: None,
    },
    Field {
        key: "tolerance",
        caption: "TOLERANCE",
        kind: FieldKind::Number { hint: "0.01" },
        when: Some(When {
            key: "change",
            values: &["simplify"],
        }),
        note: Some(FieldNote::Static("In the unit of the coordinates.")),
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
    let title = super::title("transform-geometry");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let geometry = shape_or_refuse(b, &title)?;
    let mut draft = Draft::empty("transform-geometry");
    draft.on = Some(table.to_string());
    draft.set("geometry", geometry);
    draft.set("change", "centroid".to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draw_fields(draft, ui, cx, &FIELDS)
}

static UI: OperationUi = OperationUi {
    long_name: "transform-geometry",
    verb: "transform-geometry",
    stage: Stage::Model,
    icon: "transform",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "changed",
        from: By::Name("geometry"),
        with_by: false,
    },
};

/// Brightfield's slot for `transform-geometry`.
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
    fn begin_opens_on_centroid_and_switches_clear_forbidden_fields() {
        let cols = vec!["geom".into()];
        let facts = vec![test_fact("geom", "GEOMETRY('EPSG:4326')")];
        let desc = empty_description("transform-geometry");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("zones"),
            column: Some("geom"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins on centroid");
        assert_eq!(draft.value("change"), Some("centroid"));

        switch(&mut draft, &FIELDS, "change", "reproject");
        draft.set("to_crs", "EPSG:3857".into());
        draft.set("from_crs", "EPSG:4326".into());

        switch(&mut draft, &FIELDS, "change", "simplify");
        assert_eq!(draft.value("to_crs"), Some(""));
        assert_eq!(draft.value("from_crs"), Some(""));
        draft.set("tolerance", "0.1".into());

        switch(&mut draft, &FIELDS, "change", "envelope");
        assert_eq!(draft.value("tolerance"), Some(""));
    }
}

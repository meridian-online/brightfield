//! `measure-geometry` in the window: add the area, length, perimeter, or
//! distance between two shapes, on a flat plane or in metres on the earth.

use super::map_shapes::{
    effective_value, form as draw_fields, shape_columns, shape_or_refuse, Field, FieldKind, When,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MEASURES: [(&str, &str); 4] = [
    ("area", "Area"),
    ("length", "Length"),
    ("perimeter", "Perimeter"),
    ("distance", "Distance"),
];

const SURFACES: [(&str, &str); 2] = [("plane", "Flat plane"), ("earth", "Earth (metres)")];

/// Fields drawn for `measure-geometry` in the inspector's Operation section.
pub static FIELDS: [Field; 5] = [
    Field {
        key: "geometry",
        caption: "SHAPE COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: None,
        note: None,
    },
    Field {
        key: "measure",
        caption: "MEASURE",
        kind: FieldKind::Choice {
            options: &MEASURES,
            default: Some("area"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "surface",
        caption: "SURFACE",
        kind: FieldKind::Choice {
            options: &SURFACES,
            default: Some("plane"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "other_geometry",
        caption: "SECOND SHAPE COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: Some(When {
            key: "measure",
            values: &["distance"],
        }),
        note: None,
    },
    Field {
        key: "into",
        caption: "NEW COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn {
            hint: "named after measure",
        },
        when: None,
        note: None,
    },
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("measure-geometry");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let geometry = shape_or_refuse(b, &title)?;
    let mut draft = Draft::empty("measure-geometry");
    draft.on = Some(table.to_string());
    draft.set("geometry", geometry);
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let before = effective_value(draft, &FIELDS, "measure").to_string();
    let ev = draw_fields(draft, ui, cx, &FIELDS);
    if ev == FormEvent::Changed
        && before != "distance"
        && effective_value(draft, &FIELDS, "measure") == "distance"
        && draft
            .value("other_geometry")
            .is_none_or(|v| v.trim().is_empty())
    {
        let geom = draft.value("geometry").unwrap_or_default();
        let shapes = shape_columns(cx.begin);
        if let Some(other) = shapes
            .iter()
            .find(|c| !c.eq_ignore_ascii_case(geom))
            .cloned()
        {
            draft.set("other_geometry", other);
        }
    }
    ev
}

static UI: OperationUi = OperationUi {
    long_name: "measure-geometry",
    verb: "measure-geometry",
    stage: Stage::Model,
    icon: "map",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "measured",
        from: By::Name("geometry"),
        with_by: false,
    },
};

/// Brightfield's slot for `measure-geometry`.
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
    fn begin_defaults_and_switch_clears_other_geometry() {
        let cols = vec!["id".into(), "geom_a".into(), "geom_b".into()];
        let facts = vec![
            test_fact("id", "BIGINT"),
            test_fact("geom_a", "GEOMETRY('EPSG:4326')"),
            test_fact("geom_b", "GEOMETRY"),
        ];
        let desc = empty_description("measure-geometry");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("places"),
            column: Some("id"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins on first shape column");
        assert_eq!(draft.value("geometry"), Some("geom_a"));
        assert_eq!(effective_value(&draft, &FIELDS, "measure"), "area");
        assert_eq!(effective_value(&draft, &FIELDS, "surface"), "plane");

        switch(&mut draft, &FIELDS, "measure", "distance");
        draft.set("other_geometry", "geom_b".into());
        assert_eq!(draft.value("measure"), Some("distance"));
        assert_eq!(draft.value("other_geometry"), Some("geom_b"));

        switch(&mut draft, &FIELDS, "measure", "area");
        assert_eq!(draft.value("measure"), Some(""));
        assert_eq!(draft.value("other_geometry"), Some(""));
    }
}

//! `grid-cell` in the window: assign each point to a hexagonal H3 grid cell,
//! and optionally add the cell's outline as a shape column.

use super::map_shapes::{form as draw_fields, shape_or_refuse, Field, FieldKind, FieldNote};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// Fields drawn for `grid-cell` in the inspector's Operation section.
pub static FIELDS: [Field; 4] = [
    Field {
        key: "geometry",
        caption: "POINT COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: None,
        note: None,
    },
    Field {
        key: "resolution",
        caption: "RESOLUTION",
        kind: FieldKind::Number { hint: "7" },
        when: None,
        note: Some(FieldNote::Static(
            "0 (coarsest) to 15 (finest); 7 is about 5 square km.",
        )),
    },
    Field {
        key: "into",
        caption: "CELL COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn { hint: "cell" },
        when: None,
        note: None,
    },
    Field {
        key: "boundary_column",
        caption: "CELL OUTLINE COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn {
            hint: "leave blank to omit",
        },
        when: None,
        note: None,
    },
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("grid-cell");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let geometry = shape_or_refuse(b, &title)?;
    let mut draft = Draft::empty("grid-cell");
    draft.on = Some(table.to_string());
    draft.set("geometry", geometry);
    draft.set("resolution", "7".to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draw_fields(draft, ui, cx, &FIELDS)
}

static UI: OperationUi = OperationUi {
    long_name: "grid-cell",
    verb: "grid-cell",
    stage: Stage::Model,
    icon: "grid-dots",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "gridded",
        from: By::Name("geometry"),
        with_by: false,
    },
};

/// Brightfield's slot for `grid-cell`.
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
    fn begin_opens_at_resolution_seven_on_shape_column() {
        let cols = vec!["id".into(), "pt".into()];
        let facts = vec![
            test_fact("id", "BIGINT"),
            test_fact("pt", "GEOMETRY('EPSG:4326')"),
        ];
        let desc = empty_description("grid-cell");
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
        let draft = begin(&b).expect("begins at resolution 7");
        assert_eq!(draft.value("geometry"), Some("pt"));
        assert_eq!(draft.value("resolution"), Some("7"));
    }
}

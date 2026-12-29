//! `test-geometry-relation` in the window: flag whether two shapes in the same
//! row intersect, contain, lie within, touch, or lie within a distance.

use super::map_shapes::{
    form as draw_fields, named_like_a_shape, shape_columns, storage_known, Field, FieldKind,
    FieldNote, When,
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

/// Fields drawn for `test-geometry-relation` in the inspector's Operation section.
pub static FIELDS: [Field; 6] = [
    Field {
        key: "geometry",
        caption: "FIRST SHAPE COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: None,
        note: None,
    },
    Field {
        key: "other_geometry",
        caption: "SECOND SHAPE COLUMN",
        kind: FieldKind::TableColumn { optional: None },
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
        key: "into",
        caption: "NEW COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn {
            hint: "named after relation",
        },
        when: None,
        note: None,
    },
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("test-geometry-relation");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let shapes = shape_columns(b);
    let (geometry, other_geometry) = if shapes.len() >= 2 {
        let first = b
            .column
            .and_then(|c| shapes.iter().find(|s| s.eq_ignore_ascii_case(c)).cloned())
            .unwrap_or_else(|| shapes[0].clone());
        let second = shapes
            .iter()
            .find(|s| !s.eq_ignore_ascii_case(&first))
            .cloned()
            .unwrap_or_default();
        (first, second)
    } else if storage_known(b) {
        return Err(format!(
            "{title} needs two columns of map shapes in the same row. To compare shapes in two tables, use {}.",
            super::title("join-spatial")
        ));
    } else {
        let Some(first) = b
            .column
            .or_else(|| b.columns.first().map(String::as_str))
            .map(str::to_string)
        else {
            return Err(format!(
                "{title} needs two columns of map shapes in the same row. To compare shapes in two tables, use {}.",
                super::title("join-spatial")
            ));
        };
        let others: Vec<String> = b
            .columns
            .iter()
            .filter(|c| !c.eq_ignore_ascii_case(&first))
            .cloned()
            .collect();
        let second = named_like_a_shape(&others).unwrap_or_default();
        (first, second)
    };
    let mut draft = Draft::empty("test-geometry-relation");
    draft.on = Some(table.to_string());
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
    long_name: "test-geometry-relation",
    verb: "test-geometry-relation",
    stage: Stage::Model,
    icon: "link",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "related",
        from: By::Name("geometry"),
        with_by: false,
    },
};

/// Brightfield's slot for `test-geometry-relation`.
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
    fn begin_requires_two_known_shapes_or_opens_when_storage_unknown() {
        let desc = empty_description("test-geometry-relation");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();

        // Known storage with only one shape column -> refuses naming join-spatial.
        let one_cols = vec!["id".into(), "geom_a".into()];
        let one_facts = vec![test_fact("id", "BIGINT"), test_fact("geom_a", "GEOMETRY")];
        let b_one = Begin {
            start: Start::Cell,
            table: Some("t"),
            column: Some("geom_a"),
            columns: &one_cols,
            facts: &one_facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let err = begin(&b_one).expect_err("one known shape must refuse");
        assert!(err.starts_with(&super::super::title("test-geometry-relation")));
        assert!(err.contains(&super::super::title("join-spatial")));

        // Unknown storage -> opens on cursor column and picks another shape-named column if present.
        let unk_cols = vec!["a".into(), "geometry".into(), "other".into()];
        let b_unk = Begin {
            column: Some("a"),
            columns: &unk_cols,
            facts: &[],
            ..b_one
        };
        let draft_unk = begin(&b_unk).expect("unknown storage opens");
        assert_eq!(draft_unk.value("geometry"), Some("a"));
        assert_eq!(draft_unk.value("other_geometry"), Some("geometry"));

        // Two known shapes -> opens on both and switches clear distance/surface.
        let two_cols = vec!["id".into(), "geom_a".into(), "geom_b".into()];
        let two_facts = vec![
            test_fact("id", "BIGINT"),
            test_fact("geom_a", "GEOMETRY"),
            test_fact("geom_b", "GEOMETRY('EPSG:4326')"),
        ];
        let b_two = Begin {
            column: Some("geom_b"),
            columns: &two_cols,
            facts: &two_facts,
            ..b_one
        };
        let mut draft = begin(&b_two).expect("two shapes open");
        assert_eq!(draft.value("geometry"), Some("geom_b"));
        assert_eq!(draft.value("other_geometry"), Some("geom_a"));

        switch(&mut draft, &FIELDS, "relation", "within_distance");
        draft.set("distance", "50".into());
        switch(&mut draft, &FIELDS, "surface", "earth");
        switch(&mut draft, &FIELDS, "relation", "intersects");
        assert_eq!(draft.value("relation"), Some(""));
        assert_eq!(draft.value("distance"), Some(""));
        assert_eq!(draft.value("surface"), Some(""));
    }
}

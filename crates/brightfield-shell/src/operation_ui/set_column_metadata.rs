//! `set-column-metadata` in the window: attach an analytical role,
//! description, display format, or unit to a column without changing its
//! values, asked in a form in the inspector's Operation section.
//!
//! It starts from `shift-i` on a cell, from "Set column metadata or role" on a
//! column header's menu, or from the palette. It opens on the cursor's column
//! with a default analytical role (`measure` for numeric columns, `dimension`
//! otherwise), so the preview renders at once and Enter keeps the step
//! (`<table>_annotated_<column>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_single_select, is_numeric_column, note, scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const ROLES: [(&str, &str); 10] = [
    ("", "none"),
    ("key", "key"),
    ("dimension", "dimension"),
    ("measure", "measure"),
    ("label", "label"),
    ("identifier", "identifier"),
    ("timestamp", "timestamp"),
    ("feature", "feature"),
    ("target", "target"),
    ("ignore", "ignore"),
];

/// The id of the form's `description` text field.
pub const DESCRIPTION_FIELD: &str = "set-column-metadata-description";

/// The id of the form's `format` text field.
pub const FORMAT_FIELD: &str = "set-column-metadata-format";

/// The id of the form's `unit` text field.
pub const UNIT_FIELD: &str = "set-column-metadata-unit";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("set-column-metadata")))?;
    let role = if is_numeric_column(b, column) {
        "measure"
    } else {
        "dimension"
    };
    let mut draft = Draft::empty("set-column-metadata");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    draft.set("role", role.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "set-column-metadata-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "set-column-metadata-column",
            cx.begin.columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ANALYTICAL ROLE");
        let role = draft.value("role").map(str::trim).unwrap_or("").to_string();
        if let Some(chosen) = choice_row(ui, &ROLES, &role) {
            draft.set("role", chosen.to_string());
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DESCRIPTION");
        if let Some(text) = text_field(
            ui,
            draft,
            "description",
            DESCRIPTION_FIELD,
            "optional single-line description",
        ) {
            draft.set("description", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "DISPLAY FORMAT");
        if let Some(text) = text_field(
            ui,
            draft,
            "format",
            FORMAT_FIELD,
            "optional, e.g. currency, percent, 0.00",
        ) {
            draft.set("format", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "UNIT");
        if let Some(text) = text_field(ui, draft, "unit", UNIT_FIELD, "optional, e.g. USD, kg, ms")
        {
            draft.set("unit", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Stored as JSON on COMMENT ON COLUMN. Set at least one field.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "set-column-metadata",
    verb: "set-column-metadata",
    stage: Stage::Shape,
    icon: "tag",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "annotated",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `set-column-metadata`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::test_fact;
    use super::*;
    use crate::operation::OperationDescription;

    fn desc() -> OperationDescription {
        OperationDescription {
            long_name: "set-column-metadata".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    #[test]
    fn begin_picks_measure_for_numbers_and_dimension_for_text() {
        let cols: Vec<String> = ["city", "house_age"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "BIGINT"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();

        let num = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("house_age"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("numeric begins");
        assert_eq!(num.value("role"), Some("measure"));

        let text = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("text begins");
        assert_eq!(text.value("role"), Some("dimension"));
    }
}

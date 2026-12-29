//! `embed-text` in the window: turn a text column into 256-number semantic
//! vectors (`FLOAT[]`) using the vetted `subtoken` DuckDB extension, asked in
//! a form in the inspector's Operation section.
//!
//! It has no key. It starts from "Turn text into vectors" on a column header's
//! menu, from the Model ribbon tab, from the Data menu, or from the palette.
//! It opens on the cursor's column with arc's defaults (`into = embedding`,
//! `model_column` unset), so its preview is an answer as it opens.

use meridian_design::spacing;

use super::form::{
    available_columns, caption, column_single_select, free_column_name, list_contains, note,
    scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's `into` output vector column text field.
pub const INTO_FIELD: &str = "embed-text-into";
/// The id of the form's optional `model_column` text field.
pub const MODEL_COLUMN_FIELD: &str = "embed-text-model-column";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("embed-text")))?;
    let mut draft = Draft::empty("embed-text");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    if list_contains(b.columns, "embedding") {
        draft.set("into", free_column_name("embedding", b.columns));
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let columns = available_columns(cx);
    scroll_form(ui, "embed-text-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TEXT COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "embed-text-column",
            &columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }
        note(
            ui,
            cx,
            "Adds a 256-number vector column (FLOAT[]) for similarity, clustering or a map. \
             Uses the subtoken DuckDB extension (loaded before preview locks); runs locally \
             with no model download.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "VECTOR COLUMN");
        if let Some(next) = text_field(ui, draft, "into", INTO_FIELD, "embedding (default)") {
            draft.set("into", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODEL ID COLUMN (OPTIONAL)");
        if let Some(next) = text_field(
            ui,
            draft,
            "model_column",
            MODEL_COLUMN_FIELD,
            "leave blank to omit",
        ) {
            draft.set("model_column", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Records which embedding model made each vector; keep when vectors outlive this \
             Protocol.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "embed-text",
    verb: "embed-text",
    stage: Stage::Model,
    icon: "chart-dots",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "embedded",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `embed-text`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;

    fn desc() -> OperationDescription {
        OperationDescription {
            long_name: "embed-text".to_string(),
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
    fn begin_uses_cursor_column_and_avoids_clashing_embedding_column() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let cols = vec!["id".to_string(), "body".to_string()];
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("articles"),
            column: Some("body"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("column"), Some("body"));
        assert_eq!(draft.value("into"), None);
        assert_eq!(draft.value("model_column"), None);

        let clashing = vec![
            "id".to_string(),
            "body".to_string(),
            "embedding".to_string(),
        ];
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("articles"),
            column: Some("body"),
            columns: &clashing,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins with clashing embedding");
        assert_eq!(draft.value("into"), Some("embedding_2"));
    }
}

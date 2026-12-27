//! `read-yaml` in the window: read the documents or the items of a list in a
//! YAML file into a table, asked in a form in the inspector's Operation
//! section.
//!
//! It starts from `ctrl-y` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. It opens with no path, so Enter says
//! what arc needs until one is typed. A local file or glob previews live on a
//! fresh bounded connection with the `yaml` extension verified and loaded
//! before locking; a URL or `~` path is checked through arc and read on Run.
//! Enter keeps the step (`table_yaml`).

use meridian_design::spacing;

use super::form::{caption, note, scroll_form, text_field, typed_columns};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};

/// The id of the form's `path` text field.
pub const PATH_FIELD: &str = "read-yaml-path";
/// The id of the form's `records` text field.
pub const RECORDS_FIELD: &str = "read-yaml-records";

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("read-yaml");
    draft.focus = Some("path");
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "read-yaml-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FILE, GLOB, OR URL");
        if let Some(next) = text_field(ui, draft, "path", PATH_FIELD, "./data.yaml") {
            draft.set("path", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Local files and globs preview live; URLs and ~ paths run on Run.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "LIST TO READ (OPTIONAL)");
        if let Some(next) = text_field(ui, draft, "records", RECORDS_FIELD, "spec.services") {
            draft.set("records", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "The dotted path to the list whose items become rows. Left empty, each document is a row, and a document that is a list gives a row for each item.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMN TYPES (OPTIONAL)");
        if let Some(next) = typed_columns(ui, cx, draft, "columns", "read-yaml") {
            draft.set("columns", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "A column not listed keeps the type detected. Uses the yaml DuckDB extension.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-yaml",
    verb: "read-yaml",
    stage: Stage::Connect,
    icon: "list-details",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "yaml",
        from: By::Nothing,
        with_by: false,
    },
};

/// `read-yaml`'s slot.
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
            long_name: "read-yaml".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    fn begun() -> Draft {
        let d = desc();
        let q = |s: &str| s.to_string();
        begin(&Begin {
            start: Start::Cell,
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins without a cursor table")
    }

    #[test]
    fn begin_opens_on_an_empty_path_with_no_cursor_table() {
        let draft = begun();
        assert_eq!(draft.long_name, "read-yaml");
        assert_eq!(draft.on, None);
        assert!(draft.values.is_empty());
        assert_eq!(draft.focus, Some("path"));
        assert!(draft.request().args.is_empty());
    }
}

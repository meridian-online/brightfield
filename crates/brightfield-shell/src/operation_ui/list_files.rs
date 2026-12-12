//! `list-files` in the window: list files matching a local path or glob with
//! size, modification timestamp, and optional raw bytes, asked in a form in the
//! inspector's Operation section.
//!
//! It starts from `ctrl-d` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. It opens with `path = "*"` so the grid
//! previews files in the Protocol folder at once and Enter keeps the step
//! (`table_files`).

use meridian_design::spacing;

use super::form::{caption, choice_row, note, scroll_form, text_field};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};

const INCLUDE_CONTENT_OPTIONS: [(&str, &str); 2] =
    [("false", "metadata only"), ("true", "include raw bytes")];

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("list-files");
    draft.set("path", "*".to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "list-files-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PATH OR GLOB");
        if let Some(next) = text_field(
            ui,
            draft,
            "path",
            "list-files-path",
            "*.csv or data/**/*.parquet",
        ) {
            draft.set("path", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SIZE FILTER (BYTES)");
        if let Some(next) = text_field(
            ui,
            draft,
            "min_size",
            "list-files-min-size",
            "min bytes (optional)",
        ) {
            draft.set("min_size", next);
            changed = true;
        }
        ui.add_space(spacing::SPACE_2);
        if let Some(next) = text_field(
            ui,
            draft,
            "max_size",
            "list-files-max-size",
            "max bytes (optional)",
        ) {
            draft.set("max_size", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FILE CONTENT");
        let include = match draft.value("include_content").map(str::trim) {
            Some("true") => "true",
            _ => "false",
        };
        if let Some(choice) = choice_row(ui, &INCLUDE_CONTENT_OPTIONS, include) {
            draft.set(
                "include_content",
                if choice == "true" {
                    "true".to_string()
                } else {
                    String::new()
                },
            );
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Relative globs resolve against the Protocol folder. Remote paths run on Run.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "list-files",
    verb: "list-files",
    stage: Stage::Connect,
    icon: "folder",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "files",
        from: By::Nothing,
        with_by: false,
    },
};

/// `list-files`'s slot.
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
            long_name: "list-files".to_string(),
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
    fn begin_seeds_star_glob_with_no_cursor_table() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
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
        .expect("begins without a cursor table");
        assert_eq!(draft.long_name, "list-files");
        assert_eq!(draft.on, None);
        assert_eq!(draft.value("path"), Some("*"));
    }
}

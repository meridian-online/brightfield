//! `read-ods` in the window: read one sheet of an OpenDocument spreadsheet
//! into a table, asked in a form in the inspector's Operation section.
//!
//! It starts from `ctrl-u` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. It opens with no path, so Enter says
//! what arc needs until one is typed. A local file previews live on a fresh
//! bounded connection with the `rusty_sheet` extension verified and loaded
//! before locking; a URL or `~` path is checked through arc and read on Run.
//! Enter keeps the step (`table_ods`).

use meridian_design::spacing;

use super::form::{bool_toggle, caption, note, scroll_form, text_field, typed_columns};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};

/// The id of the form's `path` text field.
pub const PATH_FIELD: &str = "read-ods-path";
/// The id of the form's `sheet` text field.
pub const SHEET_FIELD: &str = "read-ods-sheet";
/// The id of the form's `range` text field.
pub const RANGE_FIELD: &str = "read-ods-range";

/// Whether the first row read holds the column names: arc's default, unless
/// the draft says `false`.
fn header_on(draft: &Draft) -> bool {
    draft.value("header").map(str::trim) != Some("false")
}

/// The draft's value for `header`: no value when on, which is arc's default,
/// and `false` when off.
fn header_value(on: bool) -> String {
    if on {
        String::new()
    } else {
        "false".to_string()
    }
}

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("read-ods");
    draft.focus = Some("path");
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "read-ods-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FILE OR URL");
        if let Some(next) = text_field(ui, draft, "path", PATH_FIELD, "./book.ods") {
            draft.set("path", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "A local file previews live; a URL or ~ path runs on Run.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SHEET (OPTIONAL)");
        if let Some(next) = text_field(ui, draft, "sheet", SHEET_FIELD, "the first sheet") {
            draft.set("sheet", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "CELLS TO READ (OPTIONAL)");
        if let Some(next) = text_field(ui, draft, "range", RANGE_FIELD, "A2:E100") {
            draft.set("range", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "HEADER ROW");
        if let Some(next) =
            bool_toggle(ui, cx, "First row holds the column names", header_on(draft))
        {
            draft.set("header", header_value(next));
            changed = true;
        }
        if !header_on(draft) {
            note(ui, cx, "Columns take the sheet's letters: A, B, C.");
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMN TYPES (OPTIONAL)");
        if let Some(next) = typed_columns(ui, cx, draft, "columns", "read-ods") {
            draft.set("columns", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "A column not listed keeps the type detected from its first rows. Read a code with leading zeros as VARCHAR. Uses the rusty_sheet DuckDB extension.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-ods",
    verb: "read-ods",
    stage: Stage::Connect,
    icon: "table",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "ods",
        from: By::Nothing,
        with_by: false,
    },
};

/// `read-ods`'s slot.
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
            long_name: "read-ods".to_string(),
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
        assert_eq!(draft.long_name, "read-ods");
        assert_eq!(draft.on, None);
        assert!(draft.values.is_empty());
        assert_eq!(draft.focus, Some("path"));
    }

    #[test]
    fn the_header_row_is_on_until_the_draft_says_false() {
        let mut draft = Draft::empty("read-ods");
        assert!(header_on(&draft));
        draft.set("header", header_value(false));
        assert!(!header_on(&draft));
        assert_eq!(
            draft.request().args,
            [("header".to_string(), "false".to_string())]
        );
        draft.set("header", header_value(true));
        assert!(header_on(&draft));
        assert!(draft.request().args.is_empty());
    }
}

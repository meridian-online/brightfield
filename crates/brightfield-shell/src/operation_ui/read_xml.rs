//! `read-xml` in the window: read the repeating records of an XML file into a
//! table, asked in a form in the inspector's Operation section.
//!
//! It starts from `ctrl-i` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. It opens with no path, so Enter says
//! what arc needs until one is typed. A local file or glob previews live on a
//! fresh bounded connection with the `webbed` extension verified and loaded
//! before locking; a URL or `~` path is checked through arc and read on Run.
//! arc takes typed columns or everything as text and never both, so choosing
//! one clears the other. Enter keeps the step (`table_xml`).

use meridian_design::spacing;

use super::form::{bool_toggle, caption, note, scroll_form, text_field, typed_columns};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};

/// The id of the form's `path` text field.
pub const PATH_FIELD: &str = "read-xml-path";
/// The id of the form's `record` text field.
pub const RECORD_FIELD: &str = "read-xml-record";

/// The draft's value for a switch that is off unless set: `true` when on, and
/// no value when off, which leaves arc's own default.
fn on_or_unset(on: bool) -> String {
    if on {
        "true".to_string()
    } else {
        String::new()
    }
}

/// Set `columns`, clearing `all_varchar` when a column is listed: arc refuses
/// the two together.
fn set_columns(draft: &mut Draft, columns: String) {
    if !columns.trim().is_empty() {
        draft.set("all_varchar", String::new());
    }
    draft.set("columns", columns);
}

/// Turn `all_varchar` on or off, clearing `columns` when it goes on: arc
/// refuses the two together.
fn set_all_varchar(draft: &mut Draft, on: bool) {
    if on {
        draft.set("columns", String::new());
    }
    draft.set("all_varchar", on_or_unset(on));
}

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("read-xml");
    draft.focus = Some("path");
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "read-xml-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FILE, GLOB, OR URL");
        if let Some(next) = text_field(ui, draft, "path", PATH_FIELD, "./books.xml") {
            draft.set("path", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Local files and globs preview live; URLs and ~ paths run on Run.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "RECORD ELEMENT (OPTIONAL)");
        if let Some(next) = text_field(ui, draft, "record", RECORD_FIELD, "book") {
            draft.set("record", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "The element that repeats, one row each. Left empty, each child of the root element is a row.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMNS (OPTIONAL)");
        if let Some(next) = typed_columns(ui, cx, draft, "columns", "read-xml") {
            set_columns(draft, next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Each column is a child element or an attribute of the record. With none listed, every one found is read.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "READER OPTIONS");
        let all_varchar_on = draft.value("all_varchar").map(str::trim) == Some("true");
        if let Some(next) = bool_toggle(ui, cx, "Read every column as text", all_varchar_on) {
            set_all_varchar(draft, next);
            changed = true;
        }
        let filename_on = draft.value("filename").map(str::trim) == Some("true");
        if let Some(next) = bool_toggle(ui, cx, "Add a filename column", filename_on) {
            draft.set("filename", on_or_unset(next));
            changed = true;
        }
        note(ui, cx, "Uses the webbed DuckDB extension.");
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-xml",
    verb: "read-xml",
    stage: Stage::Connect,
    icon: "hierarchy",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "xml",
        from: By::Nothing,
        with_by: false,
    },
};

/// `read-xml`'s slot.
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
            long_name: "read-xml".to_string(),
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
        assert_eq!(draft.long_name, "read-xml");
        assert_eq!(draft.on, None);
        assert!(draft.values.is_empty());
        assert_eq!(draft.focus, Some("path"));
    }

    #[test]
    fn typed_columns_and_everything_as_text_clear_each_other() {
        let columns = r#"[{"name":"title","type":"VARCHAR"}]"#;
        let mut draft = Draft::empty("read-xml");
        draft.set("path", "books.xml".to_string());

        set_all_varchar(&mut draft, true);
        assert_eq!(draft.value("all_varchar"), Some("true"));

        // Listing a column turns everything-as-text off.
        set_columns(&mut draft, columns.to_string());
        assert_eq!(draft.value("columns"), Some(columns));
        assert_eq!(draft.value("all_varchar"), Some(""));

        // Everything as text drops the listed columns.
        set_all_varchar(&mut draft, true);
        assert_eq!(draft.value("columns"), Some(""));
        assert_eq!(draft.value("all_varchar"), Some("true"));

        // Taking the last column off leaves everything-as-text as it was.
        set_columns(&mut draft, String::new());
        assert_eq!(draft.value("all_varchar"), Some("true"));
        set_all_varchar(&mut draft, false);
        assert_eq!(
            draft.request().args,
            [("path".to_string(), "books.xml".to_string())]
        );
    }
}

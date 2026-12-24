//! `read-html-table` in the window: read one table of an HTML page into a
//! table, asked in a form in the inspector's Operation section.
//!
//! It starts from `ctrl-f` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. It opens with no path, so Enter says
//! what arc needs until one is typed. arc's model reads the page in one
//! statement and makes the table in another, which is not the one read of one
//! file a preview admits, so Brightfield does not preview it: arc checks the
//! draft as it is typed, the grid stays empty, and the status band says Run
//! reads it. Enter keeps the step (`table_html`).

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, note, scroll_form, stepped_int_field, text_field, SteppedIntField,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};

/// The id of the form's `path` text field.
pub const PATH_FIELD: &str = "read-html-table-path";
/// The id of the form's `table_number` stepped integer field.
pub const TABLE_NUMBER_FIELD: &str = "read-html-table-number";

/// The draft's value for a switch that is off unless set: `true` when on, and
/// no value when off, which leaves arc's own default.
fn on_or_unset(on: bool) -> String {
    if on {
        "true".to_string()
    } else {
        String::new()
    }
}

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("read-html-table");
    draft.focus = Some("path");
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "read-html-table-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PAGE FILE OR URL");
        if let Some(next) = text_field(
            ui,
            draft,
            "path",
            PATH_FIELD,
            "./page.html or https://example.com/page",
        ) {
            draft.set("path", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Brightfield reads the page on Run, not as you type.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "WHICH TABLE");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "table_number",
                id: TABLE_NUMBER_FIELD,
                prefix: "Table",
                suffix: "on the page",
                hint: "1",
                bounds: (1, 1_000_000),
            },
        ) {
            draft.set("table_number", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Tables are counted from 1 in the order they open, passing over any with no cells.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "HEADER ROW");
        let header_row_on = draft.value("header_row").map(str::trim) == Some("true");
        if let Some(next) = bool_toggle(ui, cx, "First row holds the column names", header_row_on) {
            draft.set("header_row", on_or_unset(next));
            changed = true;
        }
        note(
            ui,
            cx,
            "Turn this on for a table that does not mark its header cells. Uses the webbed DuckDB extension.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-html-table",
    verb: "read-html-table",
    stage: Stage::Connect,
    icon: "layout-columns",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "html",
        from: By::Nothing,
        with_by: false,
    },
};

/// `read-html-table`'s slot.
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
            long_name: "read-html-table".to_string(),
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
        assert_eq!(draft.long_name, "read-html-table");
        assert_eq!(draft.on, None);
        assert!(draft.values.is_empty());
        assert_eq!(draft.focus, Some("path"));
    }

    #[test]
    fn the_header_row_switch_is_left_out_of_the_request_when_off() {
        let mut draft = Draft::empty("read-html-table");
        draft.set("header_row", on_or_unset(true));
        assert_eq!(
            draft.request().args,
            [("header_row".to_string(), "true".to_string())]
        );
        draft.set("header_row", on_or_unset(false));
        assert!(draft.request().args.is_empty());
    }
}

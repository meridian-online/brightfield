//! `read-google-sheet` in the window: read one tab of a Google Sheet into a
//! table, asked in a form in the inspector's Operation section.
//!
//! It starts from `ctrl-h` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. It opens with no address, so Enter says
//! what arc needs until one is typed. The sheet is read from the web, so
//! Brightfield does not preview it: arc checks the address as it is typed, the
//! grid stays empty, and the status band says Run reads it. Enter keeps the
//! step (`table_sheet`). A sheet that is not shared by link takes its
//! credential from a secret on the step, set after Save; the form asks for
//! none.

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, note, scroll_form, stepped_int_field, text_field, SteppedIntField,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};

/// The id of the form's `sheet` text field.
pub const SHEET_FIELD: &str = "read-google-sheet-sheet";
/// The id of the form's `gid` stepped integer field.
pub const GID_FIELD: &str = "read-google-sheet-gid";

/// Whether the first row holds the column names: arc's default, unless the
/// draft says `false`.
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
    let mut draft = Draft::empty("read-google-sheet");
    draft.focus = Some("sheet");
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "read-google-sheet-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SHEET ADDRESS");
        if let Some(next) = text_field(
            ui,
            draft,
            "sheet",
            SHEET_FIELD,
            "https://docs.google.com/spreadsheets/d/...",
        ) {
            draft.set("sheet", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Paste the address your browser shows for the sheet. Brightfield reads the sheet on Run, not as you type.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TAB (OPTIONAL)");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "gid",
                id: GID_FIELD,
                prefix: "Tab id",
                suffix: "",
                hint: "auto",
                bounds: (0, i64::MAX),
            },
        ) {
            draft.set("gid", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "The number after gid= in the address while the tab is open. Left empty, Run reads the tab the address names, or else the first.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "READER OPTIONS");
        if let Some(next) =
            bool_toggle(ui, cx, "First row holds the column names", header_on(draft))
        {
            draft.set("header", header_value(next));
            changed = true;
        }
        let all_varchar_on = draft.value("all_varchar").map(str::trim) == Some("true");
        if let Some(next) = bool_toggle(ui, cx, "Read every column as text", all_varchar_on) {
            draft.set("all_varchar", on_or_unset(next));
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "A sheet that is not shared by link needs a secret on its step, which you add after Save.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-google-sheet",
    verb: "read-google-sheet",
    stage: Stage::Connect,
    icon: "grid-dots",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "sheet",
        from: By::Nothing,
        with_by: false,
    },
};

/// `read-google-sheet`'s slot.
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
            long_name: "read-google-sheet".to_string(),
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
    fn begin_opens_on_an_empty_address_with_no_cursor_table() {
        let draft = begun();
        assert_eq!(draft.long_name, "read-google-sheet");
        assert_eq!(draft.on, None);
        assert!(draft.values.is_empty());
        assert_eq!(draft.focus, Some("sheet"));
    }

    #[test]
    fn switches_at_arcs_defaults_are_left_out_of_the_request() {
        let mut draft = Draft::empty("read-google-sheet");
        draft.set("header", header_value(false));
        draft.set("all_varchar", on_or_unset(true));
        assert!(!header_on(&draft));
        assert_eq!(
            draft.request().args,
            [
                ("header".to_string(), "false".to_string()),
                ("all_varchar".to_string(), "true".to_string()),
            ]
        );
        draft.set("header", header_value(true));
        draft.set("all_varchar", on_or_unset(false));
        assert!(header_on(&draft));
        assert!(draft.request().args.is_empty());
    }
}

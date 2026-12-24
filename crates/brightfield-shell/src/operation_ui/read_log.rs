//! `read-log` in the window: read a web server's access log or a syslog file
//! into a table with a row for each line, asked in a form in the inspector's
//! Operation section.
//!
//! It starts from `ctrl-e` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. It opens as an access log with no path,
//! so Enter says what arc needs until one is typed. A local file or glob
//! previews live on a fresh bounded connection, with no extension to load; a
//! URL or `~` path is checked through arc and read on Run. Enter keeps the
//! step (`table_log`).

use meridian_design::spacing;

use super::form::{bool_toggle, caption, choice_row, note, scroll_form, text_field};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};

const FORMATS: [(&str, &str); 2] = [("access", "access log"), ("syslog", "syslog")];

/// The id of the form's `path` text field.
pub const PATH_FIELD: &str = "read-log-path";

fn active_format(draft: &Draft) -> &'static str {
    match draft.value("format").map(str::trim) {
        Some("syslog") => "syslog",
        _ => "access",
    }
}

fn path_hint(format: &str) -> &'static str {
    if format == "syslog" {
        "./syslog.log or logs/*.log"
    } else {
        "./access.log or logs/*.log"
    }
}

fn format_note(format: &str) -> &'static str {
    if format == "syslog" {
        "Syslog messages in the RFC 5424 form or the older BSD form."
    } else {
        "Apache and nginx access logs, in the Common or Combined Log Format."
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
    let mut draft = Draft::empty("read-log");
    draft.set("format", "access".to_string());
    draft.focus = Some("path");
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "read-log-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "LINE FORMAT");
        let format = active_format(draft);
        if let Some(chosen) = choice_row(ui, &FORMATS, format) {
            draft.set("format", chosen.to_string());
            changed = true;
        }
        let format = active_format(draft);
        note(ui, cx, format_note(format));

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FILE, GLOB, OR URL");
        if let Some(next) = text_field(ui, draft, "path", PATH_FIELD, path_hint(format)) {
            draft.set("path", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Local files and globs preview live; URLs and ~ paths run on Run. The file must not be compressed.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "READER OPTIONS");
        let filename_on = draft.value("filename").map(str::trim) == Some("true");
        if let Some(next) = bool_toggle(ui, cx, "Add a filename column", filename_on) {
            draft.set("filename", on_or_unset(next));
            changed = true;
        }
        note(
            ui,
            cx,
            "A line that does not fit the format is kept, with its text in the line column.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-log",
    verb: "read-log",
    stage: Stage::Connect,
    icon: "list-numbers",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "log",
        from: By::Nothing,
        with_by: false,
    },
};

/// `read-log`'s slot.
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
            long_name: "read-log".to_string(),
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
    fn begin_opens_as_an_access_log_with_an_empty_path() {
        let draft = begun();
        assert_eq!(draft.long_name, "read-log");
        assert_eq!(draft.on, None);
        assert_eq!(draft.value("format"), Some("access"));
        assert_eq!(draft.value("path"), None);
        assert_eq!(draft.focus, Some("path"));
    }

    #[test]
    fn a_format_arc_does_not_list_reads_as_an_access_log() {
        let mut draft = Draft::empty("read-log");
        assert_eq!(active_format(&draft), "access");
        draft.set("format", "syslog".to_string());
        assert_eq!(active_format(&draft), "syslog");
        draft.set("format", "iis".to_string());
        assert_eq!(active_format(&draft), "access");
    }

    #[test]
    fn a_switch_turned_off_is_left_out_of_the_request() {
        let mut draft = Draft::empty("read-log");
        draft.set("filename", on_or_unset(true));
        assert_eq!(draft.value("filename"), Some("true"));
        draft.set("filename", on_or_unset(false));
        assert!(draft.request().args.is_empty());
    }
}

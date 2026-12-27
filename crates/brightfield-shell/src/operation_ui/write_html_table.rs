//! `write-html-table`: write a table as an HTML table, either as a complete
//! web page or as a bare `<table>` fragment, using DuckDB's vetted `webbed`
//! extension.

use meridian_design::spacing;

use super::form::{bool_toggle, caption, note, scroll_form, text_field};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{draft_field, DestinationOptions};

/// Widget id for the optional table caption and page title field.
pub const TITLE_FIELD: &str = "op-write-html-table-title";

const DEST_OPTIONS: DestinationOptions = DestinationOptions {
    default_ext: "html",
    allow_directory: false,
    allow_remote: true,
    inside_only: false,
};

fn page_on(draft: &Draft) -> bool {
    draft.value("page").map(str::trim) != Some("false")
}

fn page_value(on: bool) -> String {
    if on {
        String::new()
    } else {
        "false".to_string()
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table.", super::title("write-html-table")))?;
    let mut draft = Draft::empty("write-html-table");
    draft.on = Some(table.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut event = FormEvent::None;
    scroll_form(ui, "op-write-html-table", |ui| {
        caption(ui, cx, "DESTINATION");
        let dest_ev = draft_field(ui, draft, "path", false, DEST_OPTIONS, cx.protocol_dir);
        if dest_ev != FormEvent::None {
            event = dest_ev;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "TITLE AND CAPTION (OPTIONAL)");
        if let Some(title) = text_field(ui, draft, "title", TITLE_FIELD, "Table title") {
            draft.set("title", title);
            event = FormEvent::Changed;
        }
        note(
            ui,
            cx,
            "Shown as the table caption and page title. Leave empty for no caption.",
        );

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "OUTPUT");
        if let Some(on) = bool_toggle(ui, cx, "Write a complete web page", page_on(draft)) {
            draft.set("page", page_value(on));
            event = FormEvent::Changed;
        }
        note(
            ui,
            cx,
            "Turn off to write only the <table> fragment. Uses the webbed extension.",
        );
    });
    event
}

/// The `write-html-table` operation in the window.
pub static UI: OperationUi = OperationUi {
    long_name: "write-html-table",
    verb: "write-html-table",
    stage: Stage::Publish,
    icon: "world-www",
    starts: &[Start::DestinationModal {
        default_ext: "html",
        allow_directory: false,
        allow_remote: true,
    }],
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

/// Slot reader for [`super::OPERATIONS`].
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_protocol::silver::FinetypeTransforms;

    fn begin_on(table: Option<&str>) -> Result<Draft, String> {
        let cols = vec!["region".to_string(), "sales".to_string()];
        let desc = crate::operation_ui::form::empty_description("write-html-table");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        begin(&Begin {
            start: UI.starts[0],
            table,
            column: Some("region"),
            columns: &cols,
            facts: &[],
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        })
    }

    #[test]
    fn page_toggle_omits_default_and_writes_fragment_when_false() {
        let mut draft = begin_on(Some("sales")).expect("begins on table");
        assert!(page_on(&draft));
        draft.set("path", "exports/sales.html".to_string());
        draft.set("title", "Quarterly Sales".to_string());
        draft.set("page", page_value(false));
        assert!(!page_on(&draft));

        let args: serde_json::Map<String, serde_json::Value> = draft
            .request()
            .args
            .into_iter()
            .map(|(k, v)| {
                let val = if k == "page" && v == "false" {
                    serde_json::Value::Bool(false)
                } else {
                    serde_json::Value::String(v)
                };
                (k, val)
            })
            .collect();
        let built = arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: "write-html-table",
            on: draft.on.as_deref(),
            reads: &serde_json::Map::new(),
            name: "sales_html",
            arguments: &args,
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
            connection: None,
        })
        .expect("arc accepts write-html-table request");
        assert!(crate::generated::is_sink_model(&built.model));
        assert!(built.model.contains("Quarterly Sales"));
        assert!(!built.model.contains("<!DOCTYPE html>"));
        assert_eq!(built.extensions, vec!["webbed"]);
    }

    #[test]
    fn begin_refuses_without_table() {
        let err = begin_on(None).unwrap_err();
        assert!(err.starts_with(&crate::operation_ui::title("write-html-table")));
    }
}

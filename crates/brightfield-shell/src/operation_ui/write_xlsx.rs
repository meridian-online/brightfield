//! `write-xlsx`: write a table to one sheet of a new local Excel workbook
//! (`.xlsx`), using DuckDB's `excel` extension.

use meridian_design::spacing;

use super::form::{bool_toggle, caption, header_on, header_value, note, scroll_form, text_field};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{draft_field, DestinationOptions};

/// Widget id for the Excel sheet-name field.
pub const SHEET_FIELD: &str = "op-write-xlsx-sheet";

const DEST_OPTIONS: DestinationOptions = DestinationOptions {
    default_ext: "xlsx",
    allow_directory: false,
    allow_remote: false,
    inside_only: false,
};

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table.", super::title("write-xlsx")))?;
    let mut draft = Draft::empty("write-xlsx");
    draft.on = Some(table.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut event = FormEvent::None;
    scroll_form(ui, "op-write-xlsx", |ui| {
        caption(ui, cx, "DESTINATION");
        let dest_ev = draft_field(ui, draft, "path", false, DEST_OPTIONS, cx.protocol_dir);
        if dest_ev != FormEvent::None {
            event = dest_ev;
        }
        note(
            ui,
            cx,
            "Local .xlsx file. Replacing an existing workbook overwrites every sheet in it.",
        );

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "SHEET NAME");
        if let Some(sheet) = text_field(ui, draft, "sheet", SHEET_FIELD, "Sheet1") {
            draft.set("sheet", sheet);
            event = FormEvent::Changed;
        }
        note(
            ui,
            cx,
            "Up to 31 characters; cannot contain [ ] : * ? / \\ or be named History.",
        );

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "HEADER ROW");
        if let Some(on) = bool_toggle(
            ui,
            cx,
            "Write column names in the first row",
            header_on(draft),
        ) {
            draft.set("header", header_value(on));
            event = FormEvent::Changed;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Excel keeps 15 significant digits on numbers; cast longer identifiers to text first.",
        );
    });
    event
}

/// The `write-xlsx` operation in the window.
pub static UI: OperationUi = OperationUi {
    long_name: "write-xlsx",
    verb: "write-xlsx",
    stage: Stage::Publish,
    icon: "table",
    starts: &[Start::DestinationModal {
        default_ext: "xlsx",
        allow_directory: false,
        allow_remote: false,
    }],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "xlsx",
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
        let cols = vec!["id".to_string(), "amount".to_string()];
        let desc = crate::operation_ui::form::empty_description("write-xlsx");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        begin(&Begin {
            start: UI.starts[0],
            table,
            column: Some("id"),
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
    fn begin_sets_table_and_arc_accepts_default_xlsx_path() {
        let mut draft = begin_on(Some("orders")).expect("begins on table");
        assert_eq!(draft.on.as_deref(), Some("orders"));
        assert!(header_on(&draft));
        draft.set("path", "exports/orders.xlsx".to_string());
        let args: serde_json::Map<String, serde_json::Value> = draft
            .request()
            .args
            .into_iter()
            .map(|(k, v)| (k, serde_json::Value::String(v)))
            .collect();
        let built = arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: "write-xlsx",
            on: draft.on.as_deref(),
            reads: &serde_json::Map::new(),
            name: "orders_xlsx",
            arguments: &args,
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
            connection: None,
        })
        .expect("arc accepts write-xlsx request");
        assert!(crate::generated::is_sink_model(&built.model));
        assert!(built.model.contains("FORMAT xlsx"));
        assert!(built.model.contains("SHEET 'Sheet1'"));
        assert!(built.model.contains("HEADER true"));
    }

    #[test]
    fn begin_refuses_without_table() {
        let err = begin_on(None).unwrap_err();
        assert!(err.starts_with(&crate::operation_ui::title("write-xlsx")));
    }
}

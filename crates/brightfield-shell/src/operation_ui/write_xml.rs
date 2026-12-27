//! `write-xml`: write a table to a local or remote XML file, one element per
//! row, using DuckDB's vetted `webbed` extension.

use meridian_design::spacing;

use super::form::{caption, note, scroll_form, text_field};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{draft_field, DestinationOptions};

/// Widget id for the outer root-element name field.
pub const ROOT_FIELD: &str = "op-write-xml-root";

/// Widget id for the per-row element name field.
pub const ROW_FIELD: &str = "op-write-xml-row";

const DEST_OPTIONS: DestinationOptions = DestinationOptions {
    default_ext: "xml",
    allow_directory: false,
    allow_remote: true,
    inside_only: false,
};

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table.", super::title("write-xml")))?;
    let mut draft = Draft::empty("write-xml");
    draft.on = Some(table.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut event = FormEvent::None;
    scroll_form(ui, "op-write-xml", |ui| {
        caption(ui, cx, "DESTINATION");
        let dest_ev = draft_field(ui, draft, "path", false, DEST_OPTIONS, cx.protocol_dir);
        if dest_ev != FormEvent::None {
            event = dest_ev;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "ROOT ELEMENT");
        if let Some(root) = text_field(ui, draft, "root", ROOT_FIELD, "rows") {
            draft.set("root", root);
            event = FormEvent::Changed;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "ROW ELEMENT");
        if let Some(row) = text_field(ui, draft, "row", ROW_FIELD, "row") {
            draft.set("row", row);
            event = FormEvent::Changed;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Element names start with a letter or _ (not xml) and use letters, digits, _, - or . \
             Each column becomes a child element; uses the webbed extension.",
        );
    });
    event
}

/// The `write-xml` operation in the window.
pub static UI: OperationUi = OperationUi {
    long_name: "write-xml",
    verb: "write-xml",
    stage: Stage::Publish,
    icon: "hierarchy",
    starts: &[Start::DestinationModal {
        default_ext: "xml",
        allow_directory: false,
        allow_remote: true,
    }],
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
        let cols = vec!["id".to_string(), "title".to_string()];
        let desc = crate::operation_ui::form::empty_description("write-xml");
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
    fn begin_and_custom_elements_produce_valid_xml_sink_model() {
        let mut draft = begin_on(Some("books")).expect("begins on table");
        draft.set("path", "exports/books.xml".to_string());
        draft.set("root", "catalogue".to_string());
        draft.set("row", "book".to_string());
        let args: serde_json::Map<String, serde_json::Value> = draft
            .request()
            .args
            .into_iter()
            .map(|(k, v)| (k, serde_json::Value::String(v)))
            .collect();
        let built = arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: "write-xml",
            on: draft.on.as_deref(),
            reads: &serde_json::Map::new(),
            name: "books_xml",
            arguments: &args,
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
            connection: None,
        })
        .expect("arc accepts write-xml request");
        assert!(crate::generated::is_sink_model(&built.model));
        assert!(built.model.contains("<catalogue>"));
        assert!(built.model.contains("'book'"));
        assert_eq!(built.extensions, vec!["webbed"]);
    }

    #[test]
    fn begin_refuses_without_table() {
        let err = begin_on(None).unwrap_err();
        assert!(err.starts_with(&crate::operation_ui::title("write-xml")));
    }
}

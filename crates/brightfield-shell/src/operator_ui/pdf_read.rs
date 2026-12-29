//! Declarative window slot for `pdf_read@1`: loads the text of a PDF into a
//! table of the Protocol's database, a row for each page. The table's name
//! follows the file's until the reader types one.

use std::collections::BTreeMap;

use super::{
    file_stem_slug, output_from_file, slug_step_name, OperatorBegin, OperatorDraft, OperatorStart,
    OperatorUi, Stage,
};

/// The table the step writes until a file is named.
pub const DEFAULT_OUTPUT: &str = "pdf_pages";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "output".to_string(),
        serde_json::Value::String(DEFAULT_OUTPUT.to_string()),
    )])
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("path")
        .and_then(serde_json::Value::as_str)
        .and_then(file_stem_slug)
        .map_or_else(
            || "read_pdf".to_string(),
            |stem| slug_step_name(&format!("read_{stem}")),
        )
}

fn follow(draft: &OperatorDraft) -> Option<(&'static str, String)> {
    Some(("output", output_from_file(draft, "path", DEFAULT_OUTPUT)))
}

/// The `pdf_read@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "pdf_read",
    op_ref: "pdf_read@1",
    verb: "op-pdf-read",
    stage: Stage::Connect,
    icon: "file-import",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: None,
    check: None,
    full_edition: false,
    name_rule: step_name,
    follow: Some(follow),
    notes: None,
};

/// Slot reader registered in [`super::OPERATORS`].
#[must_use]
pub fn slot() -> Option<&'static OperatorUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperatorDescription;

    fn empty_desc() -> OperatorDescription {
        OperatorDescription {
            long_name: "pdf_read".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Read the text of a PDF".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        }
    }

    fn begun() -> OperatorDraft {
        let desc = empty_desc();
        let begin = OperatorBegin {
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft.with = defaults(&begin);
        draft
    }

    #[test]
    fn a_fresh_draft_names_the_default_table_and_waits_for_a_file() {
        let draft = begun();
        assert_eq!(
            draft.with.get("output").and_then(serde_json::Value::as_str),
            Some("pdf_pages")
        );
        assert_eq!(step_name(&draft), "read_pdf");
        assert_eq!(follow(&draft), Some(("output", "pdf_pages".to_string())));
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("pdf_read@1 is in arc's catalogue");
        assert!(!checked.valid, "a draft with no PDF is not kept");
    }

    #[test]
    fn a_named_file_gives_the_step_and_the_table_their_names_and_passes_arcs_check() {
        let mut draft = begun();
        draft.with.insert(
            "path".to_string(),
            serde_json::json!("raw/Annual Report.pdf"),
        );
        assert_eq!(step_name(&draft), "read_annual_report");
        let (key, table) = follow(&draft).expect("a reader's output follows its file");
        assert_eq!((key, table.as_str()), ("output", "annual_report"));
        draft
            .with
            .insert(key.to_string(), serde_json::Value::String(table));
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("pdf_read@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }
}

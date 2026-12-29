//! Declarative window slot for `describe_write@1`: writes a table's data
//! dictionary (`.csv`, `.json`, or `.md`), a FineType-profiled JSON Schema
//! (`.json`), and/or the Protocol's lineage (`.json`) inside the Protocol's
//! folder.

use std::collections::BTreeMap;

use crate::destination_picker;

use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi, Stage,
};

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    if let Some(table) = begin.table.map(str::trim).filter(|s| !s.is_empty()) {
        let slug = slug_step_name(table);
        let dictionary = destination_picker::default_destination(&slug, "md", false);
        BTreeMap::from([
            (
                "input".to_string(),
                serde_json::Value::String(table.to_string()),
            ),
            (
                "dictionary".to_string(),
                serde_json::Value::String(dictionary),
            ),
        ])
    } else {
        BTreeMap::from([(
            "lineage".to_string(),
            serde_json::Value::String(destination_picker::default_destination(
                "lineage", "json", false,
            )),
        )])
    }
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "dictionary" => destination_picker::operator_field(key, cx, ui, "md", false),
        "schema" | "lineage" => destination_picker::operator_field(key, cx, ui, "json", false),
        _ => false,
    }
}

fn step_name(draft: &OperatorDraft) -> String {
    if let Some(input) = draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return slug_step_name(&format!("describe_{input}"));
    }
    if draft
        .with
        .get("lineage")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        return "describe_lineage".to_string();
    }
    "describe".to_string()
}

/// The `describe_write@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "describe_write",
    op_ref: "describe_write@1",
    verb: "op-describe-write",
    stage: Stage::Publish,
    icon: "file",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    check: None,
    full_edition: false,
    name_rule: step_name,
    follow: None,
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
            long_name: "describe_write".to_string(),
            kind: "operator".to_string(),
            stage: "publish".to_string(),
            version: "1".to_string(),
            title: "Write a data dictionary, schema or lineage".to_string(),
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

    fn begun(table: Option<&str>) -> OperatorDraft {
        let desc = empty_desc();
        let begin = OperatorBegin {
            table,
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
    fn table_start_seeds_input_and_dictionary_and_passes_arcs_check() {
        let draft = begun(Some("Orders"));
        assert_eq!(
            draft.with.get("input").and_then(serde_json::Value::as_str),
            Some("Orders")
        );
        assert_eq!(
            draft
                .with
                .get("dictionary")
                .and_then(serde_json::Value::as_str),
            Some("exports/orders.md")
        );
        assert_eq!(step_name(&draft), "describe_orders");
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("describe_write@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }

    #[test]
    fn protocol_start_without_table_seeds_lineage_and_passes_arcs_check() {
        let draft = begun(None);
        assert!(!draft.with.contains_key("input"));
        assert_eq!(
            draft
                .with
                .get("lineage")
                .and_then(serde_json::Value::as_str),
            Some("exports/lineage.json")
        );
        assert_eq!(step_name(&draft), "describe_lineage");
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("describe_write@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }

    #[test]
    fn all_three_outputs_pass_and_bad_combinations_are_refused() {
        let mut draft = begun(Some("sales"));
        draft.with.insert(
            "schema".to_string(),
            serde_json::json!("exports/sales.schema.json"),
        );
        draft.with.insert(
            "lineage".to_string(),
            serde_json::json!("exports/lineage.json"),
        );
        draft.with.insert(
            "descriptions".to_string(),
            serde_json::json!({ "amount": "Net sale amount in AUD" }),
        );
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("describe_write@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);

        // `input` with only `lineage` is refused by arc.
        let mut lineage_with_input = begun(None);
        lineage_with_input
            .with
            .insert("input".to_string(), serde_json::json!("sales"));
        let refused = arc::spec::check_operator_with(UI.op_ref, &lineage_with_input.with_object())
            .expect("describe_write@1 is in arc's catalogue");
        assert!(!refused.valid, "lineage-only step must reject input");
    }
}

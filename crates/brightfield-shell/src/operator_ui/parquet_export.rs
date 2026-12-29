//! Declarative window slot for `parquet_export@1` (`publish.file.columnar`):
//! writes a table or view of the pipeline database to a Parquet file inside the
//! Protocol directory with optional codec, row-group size, ordering, footer
//! metadata, and Data Package descriptor handling.

use std::collections::BTreeMap;

use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi, Stage,
};
use crate::destination_picker;

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let table = begin.table.unwrap_or("table");
    let slug = slug_step_name(table);
    let dest = destination_picker::default_destination(&slug, "parquet", false);
    BTreeMap::from([("dest".to_string(), serde_json::Value::String(dest))])
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "dest" => destination_picker::operator_field(key, cx, ui, "parquet", false),
        "descriptor_out" => destination_picker::operator_field(key, cx, ui, "json", false),
        _ => false,
    }
}

fn step_name(draft: &OperatorDraft) -> String {
    let table = draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("table");
    slug_step_name(&format!("export_{table}"))
}

/// The `parquet_export@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "parquet_export",
    op_ref: "parquet_export@1",
    verb: "op-parquet-export",
    stage: Stage::Publish,
    icon: "download",
    start: OperatorStart::Table { role: "input" },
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
            long_name: "parquet_export".to_string(),
            kind: "operator".to_string(),
            stage: "publish".to_string(),
            version: "1".to_string(),
            title: "Export to Parquet".to_string(),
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

    #[test]
    fn defaults_seed_exports_parquet_destination_and_pass_arcs_check() {
        let desc = empty_desc();
        let begin = OperatorBegin {
            table: Some("Orders"),
            column: None,
            columns: &[],
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let mut with = defaults(&begin);
        with.insert("input".to_string(), serde_json::json!("Orders"));
        assert_eq!(
            with.get("dest").and_then(serde_json::Value::as_str),
            Some("exports/orders.parquet")
        );
        let with_obj = serde_json::Value::Object(with.into_iter().collect());
        let checked = arc::spec::check_operator_with(UI.op_ref, &with_obj)
            .expect("parquet_export@1 is in arc's catalogue");
        assert!(
            checked.valid,
            "seeded defaults must pass check_operator_with: {:?}",
            checked.faults
        );
    }

    #[test]
    fn step_name_follows_input_table_slugged() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        assert_eq!(step_name(&draft), "export_table");
        draft
            .with
            .insert("input".to_string(), serde_json::json!("Sales Summary"));
        assert_eq!(step_name(&draft), "export_sales_summary");
    }
}

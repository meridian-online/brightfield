//! Declarative window slot for `datapackage_describe@1`: writes a Frictionless
//! Data Package descriptor (`datapackage.json`) for a Parquet file using
//! FineType profiling overlaid with a curated overrides file.

use std::collections::BTreeMap;

use crate::destination_picker;

use super::{
    file_stem_slug, slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart,
    OperatorUi, Stage,
};

/// Default descriptor path written inside the Protocol's folder.
pub const DEFAULT_OUT: &str = "datapackage.json";

fn defaults(_begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "out".to_string(),
        serde_json::Value::String(DEFAULT_OUT.to_string()),
    )])
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "out" => destination_picker::operator_field(key, cx, ui, "json", false),
        _ => false,
    }
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("parquet")
        .and_then(serde_json::Value::as_str)
        .and_then(file_stem_slug)
        .map_or_else(
            || "describe_datapackage".to_string(),
            |stem| slug_step_name(&format!("describe_{stem}_datapackage")),
        )
}

/// The `datapackage_describe@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "datapackage_describe",
    op_ref: "datapackage_describe@1",
    verb: "op-datapackage-describe",
    stage: Stage::Publish,
    icon: "package",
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
            long_name: "datapackage_describe".to_string(),
            kind: "operator".to_string(),
            stage: "publish".to_string(),
            version: "1".to_string(),
            title: "Describe a Data Package".to_string(),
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
            table: Some("orders"),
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
    fn defaults_seed_out_and_wait_for_parquet_and_overrides() {
        let mut draft = begun();
        assert_eq!(
            draft.with.get("out").and_then(serde_json::Value::as_str),
            Some(DEFAULT_OUT)
        );
        assert_eq!(step_name(&draft), "describe_datapackage");
        let incomplete = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("datapackage_describe@1 is in arc's catalogue");
        assert!(
            !incomplete.valid,
            "parquet and overrides are required before Keep"
        );

        draft.with.insert(
            "parquet".to_string(),
            serde_json::json!("exports/orders.parquet"),
        );
        draft.with.insert(
            "overrides".to_string(),
            serde_json::json!("datapackage.overrides.json"),
        );
        assert_eq!(step_name(&draft), "describe_orders_datapackage");
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("datapackage_describe@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }
}

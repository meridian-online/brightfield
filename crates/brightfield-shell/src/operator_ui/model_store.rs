//! Declarative window slot for `model_store@1`: saves a trained linear model
//! table (`train-linear-model` or `sklearn_linear`) to a folder inside the
//! Protocol, or loads a saved model folder back into a table while checking
//! the library and version it was trained with.
//!
//! Loading a saved model reads no table in front, so the slot starts on any
//! editable Protocol (`OperatorStart::Protocol`) and runs natively inside arc
//! in both editions (`full_edition: false`). When opened over a table whose
//! columns match the trained-model layout, `defaults` pre-fills `table` and
//! `store` for saving; otherwise it opens empty so the analyst can fill either
//! Save or Load fields.

use std::collections::BTreeMap;

use super::{slug_step_name, OperatorBegin, OperatorDraft, OperatorStart, OperatorUi, Stage};

/// The nine columns carried by a model table written by `train-linear-model`
/// or `sklearn_linear`.
pub const MODEL_TABLE_COLUMNS: &[&str] = &[
    "algorithm",
    "target",
    "target_type",
    "class",
    "feature",
    "parameter",
    "value",
    "library",
    "library_version",
];

/// Whether `columns` holds every column of a trained model table (compared
/// without ASCII case as DuckDB folds identifiers).
#[must_use]
pub fn is_model_table_columns(columns: &[String]) -> bool {
    MODEL_TABLE_COLUMNS.iter().all(|need| {
        columns
            .iter()
            .any(|column| column.eq_ignore_ascii_case(need))
    })
}

fn defaults(b: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    if let Some(table) = b.table {
        if is_model_table_columns(b.columns) {
            with.insert(
                "table".to_string(),
                serde_json::Value::String(table.to_string()),
            );
            with.insert(
                "store".to_string(),
                serde_json::Value::String(format!("models/{}", slug_step_name(table))),
            );
        }
    }
    with
}

fn step_name(draft: &OperatorDraft) -> String {
    if let Some(table) = draft
        .with
        .get("table")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return format!("save_{}", slug_step_name(table));
    }
    if let Some(into) = draft
        .with
        .get("into")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return format!("load_{}", slug_step_name(into));
    }
    "model_store".to_string()
}

fn notes(_: &OperatorDraft) -> Vec<String> {
    vec![
        "Set table and store to save a model table, or from, into, library and library_version to load one."
            .to_string(),
    ]
}

/// The `model_store@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "model_store",
    op_ref: "model_store@1",
    verb: "op-model-store",
    stage: Stage::Model,
    icon: "database",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: None,
    check: None,
    full_edition: false,
    name_rule: step_name,
    notes: Some(notes),
    follow: None,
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

    fn desc() -> OperatorDescription {
        OperatorDescription {
            long_name: "model_store".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Save or load a model".to_string(),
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

    fn check(with: &BTreeMap<String, serde_json::Value>) -> arc::spec::CheckWithResult {
        let object = serde_json::Value::Object(with.clone().into_iter().collect());
        arc::spec::check_operator_with("model_store@1", &object)
            .expect("model_store@1 is in arc's catalogue")
    }

    #[test]
    fn defaults_prefill_save_only_on_model_tables_and_pass_arc_check() {
        let d = desc();
        let plain_cols = vec!["id".to_string(), "price".to_string()];
        let plain = defaults(&OperatorBegin {
            table: Some("housing"),
            column: Some("price"),
            columns: &plain_cols,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &d,
        });
        assert!(plain.is_empty(), "{plain:?}");
        assert!(!check(&plain).valid, "empty model_store must not keep");

        let model_cols: Vec<String> = MODEL_TABLE_COLUMNS
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let saved = defaults(&OperatorBegin {
            table: Some("housing_model_price"),
            column: Some("value"),
            columns: &model_cols,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &d,
        });
        assert_eq!(
            saved.get("table").and_then(serde_json::Value::as_str),
            Some("housing_model_price")
        );
        assert_eq!(
            saved.get("store").and_then(serde_json::Value::as_str),
            Some("models/housing_model_price")
        );
        let checked = check(&saved);
        assert!(checked.valid, "{:?}", checked.faults);
    }

    #[test]
    fn load_draft_passes_and_partial_load_is_refused() {
        let mut with = BTreeMap::new();
        with.insert("from".to_string(), serde_json::json!("models/churn"));
        with.insert("into".to_string(), serde_json::json!("churn_model"));
        assert!(!check(&with).valid, "missing library/version must not keep");

        with.insert("library".to_string(), serde_json::json!("duckdb"));
        with.insert("library_version".to_string(), serde_json::json!("v2.0.1"));
        let checked = check(&with);
        assert!(checked.valid, "{:?}", checked.faults);
    }
}

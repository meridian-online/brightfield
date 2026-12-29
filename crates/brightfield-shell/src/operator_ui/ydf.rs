//! Declarative window slot for `ydf@1`: trains a gradient boosted trees,
//! random forest, or CART decision-forest model on a Parquet file with YDF,
//! writes predictions to a Parquet file, and saves the model directory when
//! asked.
//!
//! It reads Parquet files, not DuckDB tables, so it starts on any editable
//! Protocol and runs under `uv` (full edition only).

use std::collections::BTreeMap;

use super::{OperatorBegin, OperatorDraft, OperatorStart, OperatorUi, Stage};

/// Where the form proposes predictions are written.
pub const DEFAULT_OUT: &str = "build/predictions.parquet";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    with.insert(
        "out".to_string(),
        serde_json::Value::String(DEFAULT_OUT.to_string()),
    );
    with
}

fn step_name(_: &OperatorDraft) -> String {
    "train_forest".to_string()
}

/// The `ydf@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "ydf",
    op_ref: "ydf@1",
    verb: "op-ydf",
    stage: Stage::Model,
    icon: "hierarchy",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: None,
    check: None,
    full_edition: true,
    name_rule: step_name,
    notes: None,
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

    fn seeded() -> BTreeMap<String, serde_json::Value> {
        let desc = OperatorDescription {
            long_name: "ydf".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Train and apply a decision forest with YDF".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        };
        let begin = OperatorBegin {
            table: Some("customers"),
            column: Some("churned"),
            columns: &[],
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        defaults(&begin)
    }

    fn check(with: &BTreeMap<String, serde_json::Value>) -> arc::spec::CheckWithResult {
        let object = serde_json::Value::Object(with.clone().into_iter().collect());
        arc::spec::check_operator_with("ydf@1", &object).expect("ydf@1 is in arc's catalogue")
    }

    #[test]
    fn defaults_set_output_path_and_incomplete_draft_is_refused() {
        let with = seeded();
        assert_eq!(
            with.get("out").and_then(serde_json::Value::as_str),
            Some(DEFAULT_OUT)
        );
        assert_eq!(with.len(), 1, "{with:?}");
        assert!(
            !check(&with).valid,
            "a draft with no train file or label must not keep"
        );
    }

    #[test]
    fn filled_draft_passes_and_cart_with_num_trees_is_refused() {
        let mut with = seeded();
        with.insert(
            "train".to_string(),
            serde_json::json!("build/train.parquet"),
        );
        with.insert("label".to_string(), serde_json::json!("species"));
        with.insert(
            "features".to_string(),
            serde_json::json!(["petal_len", "sepal_len"]),
        );
        with.insert("model".to_string(), serde_json::json!("build/forest_model"));
        let checked = check(&with);
        assert!(checked.valid, "{:?}", checked.faults);

        with.insert("learner".to_string(), serde_json::json!("cart"));
        with.insert("num_trees".to_string(), serde_json::json!(10));
        assert!(
            !check(&with).valid,
            "cart learner with num_trees must be refused"
        );
    }
}

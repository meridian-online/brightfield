//! Declarative window slot for `sklearn_linear@1`: trains a softmax regression
//! or a linear SVM on a DuckDB table with scikit-learn, writing the fitted
//! model into a table with the same layout `train-linear-model` writes so
//! `apply-model` scores it and `model_store@1` saves and loads it.
//!
//! It reads a table in front (`OperatorStart::Table { role: "table" }`) and
//! runs Python under `uv` (full edition only).

use std::collections::BTreeMap;

use super::{slug_step_name, OperatorBegin, OperatorDraft, OperatorStart, OperatorUi, Stage};

const INITIAL_FEATURE_CAP: usize = 4;

fn model_beside_table(draft: &OperatorDraft) -> Option<(&'static str, String)> {
    let table = draft
        .with
        .get("table")
        .and_then(serde_json::Value::as_str)?;
    Some(("model", slug_step_name(&format!("{table}_model"))))
}

fn defaults(b: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    if let Some(table) = b.table {
        with.insert(
            "table".to_string(),
            serde_json::Value::String(table.to_string()),
        );
        with.insert(
            "model".to_string(),
            serde_json::Value::String(slug_step_name(&format!("{table}_model"))),
        );
    }
    with.insert(
        "algorithm".to_string(),
        serde_json::Value::String("softmax_regression".to_string()),
    );
    let target = b
        .column
        .map(str::to_string)
        .or_else(|| b.columns.first().cloned());
    if let Some(target_col) = target {
        with.insert(
            "target_column".to_string(),
            serde_json::Value::String(target_col.clone()),
        );
        let has_known_types = b.facts.iter().any(|f| !f.storage.trim().is_empty());
        let features: Vec<serde_json::Value> = b
            .columns
            .iter()
            .filter(|c| !c.eq_ignore_ascii_case(&target_col))
            .filter(|c| {
                !has_known_types
                    || b.facts
                        .iter()
                        .find(|f| f.column.eq_ignore_ascii_case(c))
                        .is_some_and(|f| crate::operation_ui::form::is_numeric_storage(&f.storage))
            })
            .take(INITIAL_FEATURE_CAP)
            .map(|c| serde_json::Value::String(c.clone()))
            .collect();
        if !features.is_empty() {
            with.insert("features".to_string(), serde_json::Value::Array(features));
        }
    }
    with
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("model")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map_or_else(|| "train_sklearn_linear".to_string(), slug_step_name)
}

/// The `sklearn_linear@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "sklearn_linear",
    op_ref: "sklearn_linear@1",
    verb: "op-sklearn-linear",
    stage: Stage::Model,
    icon: "chart-line",
    start: OperatorStart::Table { role: "table" },
    binding_specs: &[],
    defaults,
    field_widget: None,
    check: None,
    full_edition: true,
    name_rule: step_name,
    notes: None,
    follow: Some(model_beside_table),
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
            long_name: "sklearn_linear".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Train a softmax regression or linear SVM with scikit-learn".to_string(),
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
        arc::spec::check_operator_with("sklearn_linear@1", &object)
            .expect("sklearn_linear@1 is in arc's catalogue")
    }

    #[test]
    fn defaults_pass_arc_check_and_refuse_target_in_features() {
        let d = desc();
        let cols: Vec<String> = ["species", "sepal_len", "petal_len"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let mut with = defaults(&OperatorBegin {
            table: Some("iris"),
            column: Some("species"),
            columns: &cols,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &d,
        });
        assert_eq!(
            with.get("table").and_then(serde_json::Value::as_str),
            Some("iris")
        );
        assert_eq!(
            with.get("model").and_then(serde_json::Value::as_str),
            Some("iris_model")
        );
        assert_eq!(
            with.get("algorithm").and_then(serde_json::Value::as_str),
            Some("softmax_regression")
        );
        let checked = check(&with);
        assert!(checked.valid, "{:?}", checked.faults);

        with.insert("algorithm".to_string(), serde_json::json!("linear_svm"));
        assert!(check(&with).valid);

        with.insert("features".to_string(), serde_json::json!(["species"]));
        assert!(
            !check(&with).valid,
            "target column listed as a feature must be refused"
        );
    }

    #[test]
    fn defaults_seed_numeric_features_only_when_facts_are_known() {
        let d = desc();
        let fact = crate::operation_ui::form::test_fact;
        let cols: Vec<String> = ["name", "city", "plan", "age", "score", "churned"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            fact("name", "VARCHAR"),
            fact("city", "VARCHAR"),
            fact("plan", "VARCHAR"),
            fact("age", "INTEGER"),
            fact("score", "DOUBLE"),
            fact("churned", "VARCHAR"),
        ];
        let with = defaults(&OperatorBegin {
            table: Some("customers"),
            column: Some("churned"),
            columns: &cols,
            facts: &facts,
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &d,
        });
        assert_eq!(
            with.get("features"),
            Some(&serde_json::json!(["age", "score"])),
            "text columns ahead of numeric columns must not be seeded as features"
        );
        assert!(check(&with).valid);

        // When no numeric column exists beside the target, leave features unset so
        // the form refuses Keep until the analyst chooses columns.
        let text_cols: Vec<String> = ["name", "city", "churned"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let text_facts = vec![
            fact("name", "VARCHAR"),
            fact("city", "VARCHAR"),
            fact("churned", "VARCHAR"),
        ];
        let no_num = defaults(&OperatorBegin {
            table: Some("customers"),
            column: Some("churned"),
            columns: &text_cols,
            facts: &text_facts,
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &d,
        });
        assert!(
            !no_num.contains_key("features"),
            "no numeric features must leave features unset: {no_num:?}"
        );
        assert!(!check(&no_num).valid);
    }
}

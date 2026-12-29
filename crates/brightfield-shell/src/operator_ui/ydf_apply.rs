//! Declarative window slot for `ydf_apply@1`: scores a Parquet file with a
//! decision forest previously saved by `ydf@1`, without its training data.
//!
//! It reads a saved model directory and a Parquet file, so it starts on any
//! editable Protocol and runs under `uv` (full edition only).

use std::collections::BTreeMap;

use super::{OperatorBegin, OperatorDraft, OperatorStart, OperatorUi, Stage};

/// Where the form proposes scored predictions are written.
pub const DEFAULT_OUT: &str = "build/scored.parquet";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    with.insert(
        "out".to_string(),
        serde_json::Value::String(DEFAULT_OUT.to_string()),
    );
    with
}

fn step_name(_: &OperatorDraft) -> String {
    "apply_forest".to_string()
}

/// The `ydf_apply@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "ydf_apply",
    op_ref: "ydf_apply@1",
    verb: "op-ydf-apply",
    stage: Stage::Model,
    icon: "transform",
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
            long_name: "ydf_apply".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Apply a saved decision forest".to_string(),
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
            table: None,
            column: None,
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
        arc::spec::check_operator_with("ydf_apply@1", &object)
            .expect("ydf_apply@1 is in arc's catalogue")
    }

    #[test]
    fn defaults_set_output_path_and_filled_draft_passes() {
        let mut with = seeded();
        assert_eq!(
            with.get("out").and_then(serde_json::Value::as_str),
            Some(DEFAULT_OUT)
        );
        assert!(!check(&with).valid, "missing model and score must not keep");

        with.insert("model".to_string(), serde_json::json!("build/forest_model"));
        with.insert("score".to_string(), serde_json::json!("build/new.parquet"));
        let checked = check(&with);
        assert!(checked.valid, "{:?}", checked.faults);

        with.insert("out".to_string(), serde_json::json!("build/new.parquet"));
        assert!(
            !check(&with).valid,
            "writing over the scored file must be refused"
        );
    }
}

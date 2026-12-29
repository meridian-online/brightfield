//! Declarative window slot for `splink@1`: scores record pairs across one or
//! more Parquet files with a Splink model the analyst supplies.
//!
//! It reads files, not tables, so it starts on any editable Protocol and the
//! form asks for each input's role and path, the model's settings file and a
//! threshold.

use std::collections::BTreeMap;

use super::{OperatorBegin, OperatorDraft, OperatorStart, OperatorUi, Stage};

/// Where the form proposes Splink's predictions are written.
pub const DEFAULT_OUT: &str = "build/matches.parquet";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    // One empty card, so the form opens on the first thing it needs: a role and a path.
    with.insert(
        "inputs".to_string(),
        serde_json::json!([{ "role": "", "path": "" }]),
    );
    with.insert(
        "out".to_string(),
        serde_json::Value::String(DEFAULT_OUT.to_string()),
    );
    with
}

fn step_name(_: &OperatorDraft) -> String {
    "score_pairs".to_string()
}

/// The `splink@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "splink",
    op_ref: "splink@1",
    verb: "op-splink",
    stage: Stage::Model,
    icon: "arrows-join",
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

    fn empty_desc() -> OperatorDescription {
        OperatorDescription {
            long_name: "splink".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Score record pairs with Splink".to_string(),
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

    fn seeded() -> BTreeMap<String, serde_json::Value> {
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
        defaults(&begin)
    }

    fn check(with: &BTreeMap<String, serde_json::Value>) -> arc::spec::CheckWithResult {
        let object = serde_json::Value::Object(with.clone().into_iter().collect());
        arc::spec::check_operator_with("splink@1", &object).expect("splink@1 is in arc's catalogue")
    }

    #[test]
    fn defaults_give_one_input_card_and_where_the_matches_go() {
        let with = seeded();
        assert_eq!(
            with.get("inputs"),
            Some(&serde_json::json!([{ "role": "", "path": "" }]))
        );
        assert_eq!(
            with.get("out").and_then(serde_json::Value::as_str),
            Some(DEFAULT_OUT)
        );
        assert!(!with.contains_key("model"));
        assert!(
            !check(&with).valid,
            "an input with no path and no model must not keep"
        );
    }

    #[test]
    fn a_filled_draft_passes_and_both_thresholds_are_refused() {
        let mut with = seeded();
        with.insert(
            "inputs".to_string(),
            serde_json::json!([
                { "role": "left", "path": "build/left.parquet" },
                { "role": "right", "path": "build/right.parquet" },
            ]),
        );
        with.insert("model".to_string(), serde_json::json!("models/match.json"));
        with.insert(
            "threshold_match_probability".to_string(),
            serde_json::json!(0.9),
        );
        let checked = check(&with);
        assert!(checked.valid, "{:?}", checked.faults);

        with.insert("threshold_match_weight".to_string(), serde_json::json!(2.0));
        let checked = check(&with);
        assert!(!checked.valid, "both thresholds set must be refused");
        assert!(
            checked
                .faults
                .iter()
                .any(|fault| fault.message.contains("threshold")),
            "{:?}",
            checked.faults
        );
    }
}

//! Declarative window slot for `statsforecast@1`: forecasts the next periods of
//! each time series in a Parquet file, with prediction intervals.
//!
//! It reads a file, not a table, so it starts on any editable Protocol and the
//! form asks for the file, its series, time and value columns, and how many
//! periods ahead to forecast.

use std::collections::BTreeMap;

use super::{OperatorBegin, OperatorDraft, OperatorStart, OperatorUi, Stage};

/// Where the form proposes the forecasts are written.
pub const DEFAULT_OUT: &str = "build/forecast.parquet";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    with.insert(
        "out".to_string(),
        serde_json::Value::String(DEFAULT_OUT.to_string()),
    );
    with
}

fn step_name(_: &OperatorDraft) -> String {
    "forecast".to_string()
}

/// The `statsforecast@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "statsforecast",
    op_ref: "statsforecast@1",
    verb: "op-statsforecast",
    stage: Stage::Model,
    icon: "chart-line",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: None,
    name_rule: step_name,
    follow: None,
    notes: None,
    check: None,
    full_edition: true,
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
            long_name: "statsforecast".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Forecast a time series with statsforecast".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        };
        // A table in front is not the Parquet file the step reads, so nothing is taken from it.
        let columns = vec!["month".to_string(), "sales".to_string()];
        let begin = OperatorBegin {
            table: Some("sales"),
            column: Some("sales"),
            columns: &columns,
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
        arc::spec::check_operator_with("statsforecast@1", &object)
            .expect("statsforecast@1 is in arc's catalogue")
    }

    #[test]
    fn defaults_say_where_the_forecasts_go_and_nothing_else() {
        let with = seeded();
        assert_eq!(
            with.get("out").and_then(serde_json::Value::as_str),
            Some(DEFAULT_OUT)
        );
        assert_eq!(with.len(), 1, "{with:?}");
        assert!(
            !check(&with).valid,
            "a draft with no file, columns or horizon must not keep"
        );
    }

    #[test]
    fn a_filled_draft_passes_and_levels_are_integers() {
        let mut with = seeded();
        with.insert(
            "input".to_string(),
            serde_json::json!("build/sales.parquet"),
        );
        with.insert("time".to_string(), serde_json::json!("month"));
        with.insert("value".to_string(), serde_json::json!("sales"));
        with.insert("horizon".to_string(), serde_json::json!(12));
        with.insert("levels".to_string(), serde_json::json!([90]));
        let checked = check(&with);
        assert!(checked.valid, "{:?}", checked.faults);

        with.insert("levels".to_string(), serde_json::json!(["90"]));
        assert!(
            !check(&with).valid,
            "a level written as text must be refused"
        );
    }
}

//! Declarative window slot for `convert_charset@1` (`shape.columns.binary`):
//! transcodes one column of a table between named WHATWG character encodings
//! while keeping untouched columns intact.

use std::collections::BTreeMap;

use super::{slug_step_name, OperatorBegin, OperatorDraft, OperatorStart, OperatorUi, Stage};

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    let table = begin.table.unwrap_or("table");
    with.insert(
        "output".to_string(),
        serde_json::Value::String(slug_step_name(&format!("{table}_charset"))),
    );
    if let Some(column) = begin
        .column
        .or_else(|| begin.columns.first().map(String::as_str))
    {
        if !column.is_empty() {
            with.insert(
                "column".to_string(),
                serde_json::Value::String(column.to_string()),
            );
        }
    }
    with
}

fn step_name(draft: &OperatorDraft) -> String {
    let table = draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("table");
    let column = draft
        .with
        .get("column")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match column {
        Some(col) => slug_step_name(&format!("{table}_charset_{col}")),
        None => slug_step_name(&format!("{table}_charset")),
    }
}

/// The `convert_charset@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "convert_charset",
    op_ref: "convert_charset@1",
    verb: "op-convert-charset",
    stage: Stage::Shape,
    icon: "letter-case",
    start: OperatorStart::Table { role: "input" },
    binding_specs: &[],
    defaults,
    field_widget: None,
    check: None,
    full_edition: false,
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
            long_name: "convert_charset".to_string(),
            kind: "operator".to_string(),
            stage: "shape".to_string(),
            version: "1".to_string(),
            title: "Convert a column's character set".to_string(),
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
    fn defaults_seed_distinct_output_and_cursor_or_first_column_and_pass_check() {
        let desc = empty_desc();
        let columns = vec!["id".to_string(), "raw_note".to_string()];
        let begin = OperatorBegin {
            table: Some("orders"),
            column: Some("raw_note"),
            columns: &columns,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let mut with = defaults(&begin);
        with.insert("input".to_string(), serde_json::json!("orders"));
        assert_eq!(
            with.get("output").and_then(serde_json::Value::as_str),
            Some("orders_charset")
        );
        assert_eq!(
            with.get("column").and_then(serde_json::Value::as_str),
            Some("raw_note")
        );
        let with_obj = serde_json::Value::Object(with.into_iter().collect());
        let checked = arc::spec::check_operator_with("convert_charset@1", &with_obj)
            .expect("convert_charset@1 is in arc's catalogue");
        assert!(
            checked.valid,
            "seeded defaults must pass check_operator_with: {:?}",
            checked.faults
        );
    }

    #[test]
    fn defaults_fall_back_to_first_column_when_no_cursor_column() {
        let desc = empty_desc();
        let columns = vec!["note".to_string(), "other".to_string()];
        let begin = OperatorBegin {
            table: Some("records"),
            column: None,
            columns: &columns,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let with = defaults(&begin);
        assert_eq!(
            with.get("column").and_then(serde_json::Value::as_str),
            Some("note")
        );
    }

    #[test]
    fn step_name_includes_table_and_column_slugged() {
        let mut draft = OperatorDraft::empty("convert_charset", "convert_charset@1");
        draft
            .with
            .insert("input".to_string(), serde_json::json!("Orders"));
        draft
            .with
            .insert("column".to_string(), serde_json::json!("Raw Note"));
        assert_eq!(step_name(&draft), "orders_charset_raw_note");
    }
}

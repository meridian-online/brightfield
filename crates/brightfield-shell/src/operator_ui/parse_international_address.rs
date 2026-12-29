//! Declarative window slot for `parse_international_address@1`: splits
//! addresses from any country into house number, road, city, postcode and
//! other parts with libpostal, whose model is a downloaded asset pack.

use std::collections::BTreeMap;

use super::{
    output_beside_input, slug_step_name, OperatorBegin, OperatorDraft, OperatorStart, OperatorUi,
    Stage,
};

fn follow(draft: &OperatorDraft) -> Option<(&'static str, String)> {
    output_beside_input(draft, "_addressed")
}

/// What the form says about the model the step reads. The pack's size is said where arc's
/// catalogue is read: by the band over the canvas once the step is saved, and by the sheet
/// a Run raises.
pub const MODEL_NOTE: &str = "Needs the libpostal address model, downloaded once for this \
     computer. Run shows its size and asks before downloading.";

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    let table = begin.table.unwrap_or("table");
    with.insert(
        "output".to_string(),
        serde_json::Value::String(slug_step_name(&format!("{table}_addressed"))),
    );
    let column = begin
        .column
        .filter(|column| !column.is_empty())
        .or_else(|| {
            begin
                .columns
                .iter()
                .map(String::as_str)
                .find(|column| column.to_lowercase().contains("address"))
        })
        .or_else(|| begin.columns.first().map(String::as_str));
    if let Some(column) = column {
        with.insert(
            "column".to_string(),
            serde_json::Value::String(column.to_string()),
        );
    }
    with
}

fn step_name(draft: &OperatorDraft) -> String {
    let text = |key: &str| {
        draft
            .with
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let table = text("input").unwrap_or("table");
    match text("column") {
        Some(column) => slug_step_name(&format!("{table}_addressed_{column}")),
        None => slug_step_name(&format!("{table}_addressed")),
    }
}

fn notes(_: &OperatorDraft) -> Vec<String> {
    vec![MODEL_NOTE.to_string()]
}

/// The `parse_international_address@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "parse_international_address",
    op_ref: "parse_international_address@1",
    verb: "op-parse-international-address",
    stage: Stage::Shape,
    icon: "mailbox",
    start: OperatorStart::Table { role: "input" },
    binding_specs: &[],
    defaults,
    field_widget: None,
    check: None,
    full_edition: false,
    name_rule: step_name,
    notes: Some(notes),
    follow: Some(follow),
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
            long_name: "parse_international_address".to_string(),
            kind: "operator".to_string(),
            stage: "shape".to_string(),
            version: "1".to_string(),
            title: "Split international addresses".to_string(),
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

    fn seeded(columns: &[&str], cursor: Option<&str>) -> BTreeMap<String, serde_json::Value> {
        let desc = empty_desc();
        let columns: Vec<String> = columns.iter().map(|c| (*c).to_string()).collect();
        let begin = OperatorBegin {
            table: Some("suppliers"),
            column: cursor,
            columns: &columns,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        defaults(&begin)
    }

    fn column(with: &BTreeMap<String, serde_json::Value>) -> Option<&str> {
        with.get("column").and_then(serde_json::Value::as_str)
    }

    #[test]
    fn defaults_take_the_cursors_column_and_pass_arcs_check() {
        let mut with = seeded(&["id", "site", "Postal Address"], Some("site"));
        assert_eq!(column(&with), Some("site"));
        assert_eq!(
            with.get("output").and_then(serde_json::Value::as_str),
            Some("suppliers_addressed")
        );
        with.insert("input".to_string(), serde_json::json!("suppliers"));
        let with_obj = serde_json::Value::Object(with.into_iter().collect());
        let checked = arc::spec::check_operator_with("parse_international_address@1", &with_obj)
            .expect("parse_international_address@1 is in arc's catalogue");
        assert!(
            checked.valid,
            "seeded defaults must pass check_operator_with: {:?}",
            checked.faults
        );
    }

    #[test]
    fn with_no_cursor_the_first_address_column_then_the_first_column() {
        assert_eq!(
            column(&seeded(&["id", "site", "Postal Address"], None)),
            Some("Postal Address")
        );
        assert_eq!(column(&seeded(&["id", "site"], None)), Some("id"));
        assert_eq!(column(&seeded(&[], None)), None);
    }

    #[test]
    fn step_name_holds_the_table_and_the_column() {
        let mut draft = OperatorDraft::empty(
            "parse_international_address",
            "parse_international_address@1",
        );
        draft
            .with
            .insert("input".to_string(), serde_json::json!("Suppliers"));
        assert_eq!(step_name(&draft), "suppliers_addressed");
        draft
            .with
            .insert("column".to_string(), serde_json::json!("Postal Address"));
        assert_eq!(step_name(&draft), "suppliers_addressed_postal_address");
    }

    #[test]
    fn the_note_names_the_model_and_that_run_asks() {
        let draft = OperatorDraft::empty(
            "parse_international_address",
            "parse_international_address@1",
        );
        let said = (UI.notes.expect("the slot has notes"))(&draft);
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("libpostal"), "{said:?}");
        assert!(said[0].contains("asks before downloading"), "{said:?}");
    }
}

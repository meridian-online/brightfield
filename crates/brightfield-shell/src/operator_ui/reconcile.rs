//! Declarative window slot for `reconcile@1`: looks up each value of a column
//! in a reference service over the Reconciliation Service API and writes the
//! best match, its score and whether it needs review.
//!
//! The column's values leave the machine, so the slot proposes no service and
//! its note says where they go.

use std::collections::BTreeMap;

use super::{
    output_beside_input, slug_step_name, OperatorBegin, OperatorDraft, OperatorStart, OperatorUi,
    Stage,
};

fn follow(draft: &OperatorDraft) -> Option<(&'static str, String)> {
    output_beside_input(draft, "_matched")
}

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    let table = begin.table.unwrap_or("table");
    with.insert(
        "output".to_string(),
        serde_json::Value::String(slug_step_name(&format!("{table}_matched"))),
    );
    if let Some(column) = begin
        .column
        .filter(|column| !column.is_empty())
        .or_else(|| begin.columns.first().map(String::as_str))
    {
        with.insert(
            "column".to_string(),
            serde_json::Value::String(column.to_string()),
        );
    }
    with
}

/// The draft's text value under `key`, trimmed, when it holds any.
fn text<'a>(draft: &'a OperatorDraft, key: &str) -> Option<&'a str> {
    draft
        .with
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn step_name(draft: &OperatorDraft) -> String {
    let table = text(draft, "input").unwrap_or("table");
    match text(draft, "column") {
        Some(column) => slug_step_name(&format!("{table}_matched_{column}")),
        None => slug_step_name(&format!("{table}_matched")),
    }
}

/// The host a service address names (`wikidata-reconciliation.wmcloud.org` for
/// `https://wikidata-reconciliation.wmcloud.org/en/api`), with its port when it gives one.
/// `None` until the address parses as an http or https address with a host. It is read with
/// the parser arc checks the address with, so the note names the host the step sends to
/// where an address is written to look like another's
/// (`the_host_is_the_one_the_address_parses_to`).
fn host(service: &str) -> Option<String> {
    let url = url::Url::parse(service.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str().filter(|host| !host.is_empty())?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

fn notes(draft: &OperatorDraft) -> Vec<String> {
    let whose = match text(draft, "column") {
        Some(column) => format!("the values of {column}"),
        None => "the column's values".to_string(),
    };
    let to = text(draft, "service")
        .and_then(host)
        .unwrap_or_else(|| "the service named below".to_string());
    vec![format!("Sends {whose} to {to}.")]
}

/// The `reconcile@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "reconcile",
    op_ref: "reconcile@1",
    verb: "op-reconcile",
    stage: Stage::Model,
    icon: "link",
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
            long_name: "reconcile".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Match names to a reference service".to_string(),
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

    fn draft_with(pairs: &[(&str, serde_json::Value)]) -> OperatorDraft {
        let mut draft = OperatorDraft::empty("reconcile", "reconcile@1");
        for (key, value) in pairs {
            draft.with.insert((*key).to_string(), value.clone());
        }
        draft
    }

    #[test]
    fn defaults_name_no_service_and_no_threshold() {
        let desc = empty_desc();
        let columns = vec!["id".to_string(), "bank_name".to_string()];
        let begin = OperatorBegin {
            table: Some("banks"),
            column: Some("bank_name"),
            columns: &columns,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let mut with = defaults(&begin);
        assert_eq!(
            with.get("output").and_then(serde_json::Value::as_str),
            Some("banks_matched")
        );
        assert_eq!(
            with.get("column").and_then(serde_json::Value::as_str),
            Some("bank_name")
        );
        assert!(!with.contains_key("service"));
        assert!(!with.contains_key("threshold"));

        // As seeded the draft does not pass: arc asks for the service and the threshold.
        with.insert("input".to_string(), serde_json::json!("banks"));
        let seeded = serde_json::Value::Object(with.clone().into_iter().collect());
        let checked = arc::spec::check_operator_with("reconcile@1", &seeded)
            .expect("reconcile@1 is in arc's catalogue");
        assert!(!checked.valid, "a draft with no service must not keep");

        // With the two given, it does.
        with.insert(
            "service".to_string(),
            serde_json::json!("https://wikidata-reconciliation.wmcloud.org/en/api"),
        );
        with.insert("threshold".to_string(), serde_json::json!(90));
        let filled = serde_json::Value::Object(with.into_iter().collect());
        let checked = arc::spec::check_operator_with("reconcile@1", &filled)
            .expect("reconcile@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }

    #[test]
    fn the_note_says_which_values_go_where() {
        assert_eq!(
            notes(&draft_with(&[])),
            ["Sends the column's values to the service named below."]
        );
        assert_eq!(
            notes(&draft_with(&[("column", serde_json::json!("bank_name"))])),
            ["Sends the values of bank_name to the service named below."]
        );
        assert_eq!(
            notes(&draft_with(&[
                ("column", serde_json::json!("bank_name")),
                (
                    "service",
                    serde_json::json!("https://wikidata-reconciliation.wmcloud.org/en/api")
                ),
            ])),
            ["Sends the values of bank_name to wikidata-reconciliation.wmcloud.org."]
        );
    }

    #[test]
    fn a_service_with_no_host_yet_prints_no_empty_host() {
        for partial in [
            "",
            "   ",
            "https",
            "https://",
            "wikidata",
            "ftp://files.example/api",
        ] {
            let said = notes(&draft_with(&[
                ("column", serde_json::json!("bank_name")),
                ("service", serde_json::json!(partial)),
            ]));
            assert_eq!(
                said,
                ["Sends the values of bank_name to the service named below."],
                "{partial:?}"
            );
        }
    }

    #[test]
    fn the_host_keeps_its_port_and_drops_a_users_name() {
        assert_eq!(
            host("http://127.0.0.1:8123/reconcile").as_deref(),
            Some("127.0.0.1:8123")
        );
        assert_eq!(
            host("https://user:pw@example.org/api?x=1").as_deref(),
            Some("example.org")
        );
        assert_eq!(host("https://example.org").as_deref(), Some("example.org"));
    }

    #[test]
    fn the_host_is_the_one_the_address_parses_to() {
        // A backslash ends the host in an http address, so what follows the `@` is a path.
        assert_eq!(
            host("https://collector.example\\@wikidata-reconciliation.wmcloud.org/en/api")
                .as_deref(),
            Some("collector.example")
        );
        // Slashes after the scheme are skipped, as arc's parser skips them.
        assert_eq!(host("https:///en/api").as_deref(), Some("en"));
    }

    #[test]
    fn step_name_holds_the_table_and_the_column() {
        assert_eq!(
            step_name(&draft_with(&[
                ("input", serde_json::json!("Banks")),
                ("column", serde_json::json!("Bank Name")),
            ])),
            "banks_matched_bank_name"
        );
        assert_eq!(
            step_name(&draft_with(&[("input", serde_json::json!("banks"))])),
            "banks_matched"
        );
    }
}

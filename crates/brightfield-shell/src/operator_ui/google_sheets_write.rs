//! Declarative window slot for `google_sheets_write@1`: publishes a table to a
//! sheet (tab) of a Google Sheets spreadsheet using a local Keychain credential
//! referenced by logical environment-variable name (`with.credentials_env`).

use std::collections::BTreeMap;

use super::secret_env::{self, SecretEnvField, GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV};
use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi, Stage,
};

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let sheet = begin
        .table
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Sheet1");
    BTreeMap::from([
        (
            "sheet".to_string(),
            serde_json::Value::String(sheet.to_string()),
        ),
        (
            "credentials_env".to_string(),
            serde_json::Value::String(GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV.to_string()),
        ),
    ])
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "credentials_env" => {
            secret_env::draw_secret_env_widget(
                SecretEnvField {
                    key: "credentials_env",
                    default_env: GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV,
                    hint: "Environment variable name (e.g. GOOGLE_SHEETS_KEY)",
                    scroll_id: "google-sheets-write-secret-chips",
                },
                cx,
                ui,
            );
            true
        }
        _ => false,
    }
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || "publish_sheet".to_string(),
            |input| slug_step_name(&format!("publish_{input}_sheet")),
        )
}

/// The `google_sheets_write@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "google_sheets_write",
    op_ref: "google_sheets_write@1",
    verb: "op-google-sheets-write",
    stage: Stage::Publish,
    icon: "grid-dots",
    start: OperatorStart::Table { role: "input" },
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
            long_name: "google_sheets_write".to_string(),
            kind: "operator".to_string(),
            stage: "publish".to_string(),
            version: "1".to_string(),
            title: "Write to Google Sheets".to_string(),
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

    fn begun(table: Option<&str>) -> OperatorDraft {
        let desc = empty_desc();
        let begin = OperatorBegin {
            table,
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
        if let Some(table) = table {
            draft
                .with
                .insert("input".to_string(), serde_json::json!(table));
        }
        draft
    }

    #[test]
    fn fresh_draft_seeds_sheet_and_credentials_env_and_requires_spreadsheet() {
        let mut draft = begun(Some("orders"));
        assert_eq!(
            draft.with.get("sheet").and_then(serde_json::Value::as_str),
            Some("orders")
        );
        assert_eq!(
            draft
                .with
                .get("credentials_env")
                .and_then(serde_json::Value::as_str),
            Some(GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV)
        );
        assert!(!draft.with.contains_key("spreadsheet"));
        assert_eq!(step_name(&draft), "publish_orders_sheet");

        let incomplete = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("google_sheets_write@1 is in arc's catalogue");
        assert!(
            !incomplete.valid,
            "spreadsheet is required before Keep can succeed"
        );

        draft.with.insert(
            "spreadsheet".to_string(),
            serde_json::json!(
                "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOpQrStUvWxYz/edit#gid=0"
            ),
        );
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("google_sheets_write@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }

    #[test]
    fn fallback_sheet_and_step_name_without_table() {
        let draft = begun(None);
        assert_eq!(
            draft.with.get("sheet").and_then(serde_json::Value::as_str),
            Some("Sheet1")
        );
        assert_eq!(step_name(&draft), "publish_sheet");
    }
}

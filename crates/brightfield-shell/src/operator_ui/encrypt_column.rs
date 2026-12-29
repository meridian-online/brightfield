//! Declarative window slot for `encrypt_column@1` (`shape.columns.hash_mask`):
//! deterministically encrypts or decrypts one column of a table with
//! AES-256-SIV using a secret key supplied through local secrets management.
//!
//! Writes only the logical environment-variable name (`with.key_env`) into
//! `arcform.yaml` and binds the chosen saved Keychain credential explicitly in
//! `credentials.json` after Save succeeds (never reading Keychain values while
//! drawing the form).

use std::collections::BTreeMap;

use crate::secrets_picker::SecretPick;

use super::secret_env::{self, SecretEnvField};
use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi,
    SecretCandidate, Stage,
};

/// Default logical environment-variable name seeded for `with.key_env` on a
/// fresh `encrypt_column@1` draft.
pub const DEFAULT_KEY_ENV: &str = "ENCRYPTION_KEY";

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    let table = begin.table.unwrap_or("table");
    with.insert(
        "output".to_string(),
        serde_json::Value::String(slug_step_name(&format!("{table}_encrypted"))),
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
    with.insert(
        "key_env".to_string(),
        serde_json::Value::String(DEFAULT_KEY_ENV.to_string()),
    );
    with
}

fn step_name(draft: &OperatorDraft) -> String {
    let table = draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("table");
    let action = match draft.with.get("mode").and_then(serde_json::Value::as_str) {
        Some("decrypt") => "decrypted",
        _ => "encrypted",
    };
    let column = draft
        .with
        .get("column")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match column {
        Some(col) => slug_step_name(&format!("{table}_{action}_{col}")),
        None => slug_step_name(&format!("{table}_{action}")),
    }
}

/// Apply selecting a saved single credential `candidate` for `key_env`: adopts
/// `candidate.suggested_env` when `key_env` is blank or still holds
/// [`DEFAULT_KEY_ENV`], otherwise keeps the analyst's custom `key_env` and
/// stages an explicit binding for it.
pub fn select_secret_candidate(
    draft: &mut OperatorDraft,
    secret_picks: &mut BTreeMap<String, SecretPick>,
    candidate: &SecretCandidate,
) {
    secret_env::select_secret_candidate_for(
        "key_env",
        DEFAULT_KEY_ENV,
        draft,
        secret_picks,
        candidate,
    );
}

/// Sort saved single-secret candidates with an exact `suggested_env` match for
/// `current_env` first, then alphabetically by label (matching
/// `SecretPicker::candidates`).
#[must_use]
pub fn ordered_candidates<'a>(
    candidates: &'a [SecretCandidate],
    current_env: &str,
) -> Vec<&'a SecretCandidate> {
    secret_env::ordered_candidates(candidates, current_env)
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "key_env" => {
            secret_env::draw_secret_env_widget(
                SecretEnvField {
                    key: "key_env",
                    default_env: DEFAULT_KEY_ENV,
                    hint: "Environment variable name (e.g. PII_ENCRYPTION_KEY)",
                    scroll_id: "encrypt-column-secret-chips",
                },
                cx,
                ui,
            );
            true
        }
        "plaintext_type" => {
            let mode = cx
                .draft
                .with
                .get("mode")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("encrypt");
            // `plaintext_type` is ignored when `mode` is `encrypt`. Hide it in
            // encrypt mode unless already explicitly set on an edited step (or
            // carrying a validation fault).
            mode == "encrypt" && !cx.draft.with.contains_key("plaintext_type") && cx.fault.is_none()
        }
        _ => false,
    }
}

/// The `encrypt_column@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "encrypt_column",
    op_ref: "encrypt_column@1",
    verb: "op-encrypt-column",
    stage: Stage::Shape,
    icon: "shield-lock",
    start: OperatorStart::Table { role: "input" },
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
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
            long_name: "encrypt_column".to_string(),
            kind: "operator".to_string(),
            stage: "shape".to_string(),
            version: "1".to_string(),
            title: "Encrypt or decrypt a column".to_string(),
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
    fn defaults_seed_valid_encrypt_column_with_distinct_output_and_key_env() {
        let desc = empty_desc();
        let columns = vec!["id".to_string(), "email".to_string()];
        let begin = OperatorBegin {
            table: Some("customers"),
            column: Some("email"),
            columns: &columns,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let mut with = defaults(&begin);
        with.insert("input".to_string(), serde_json::json!("customers"));
        assert_eq!(
            with.get("output").and_then(serde_json::Value::as_str),
            Some("customers_encrypted")
        );
        assert_eq!(
            with.get("column").and_then(serde_json::Value::as_str),
            Some("email")
        );
        assert_eq!(
            with.get("key_env").and_then(serde_json::Value::as_str),
            Some(DEFAULT_KEY_ENV)
        );
        let with_obj = serde_json::Value::Object(with.into_iter().collect());
        let checked = arc::spec::check_operator_with("encrypt_column@1", &with_obj)
            .expect("encrypt_column@1 is in arc's catalogue");
        assert!(
            checked.valid,
            "seeded defaults must pass check_operator_with: {:?}",
            checked.faults
        );
    }

    #[test]
    fn select_secret_candidate_adopts_suggested_env_over_default_and_preserves_custom_env() {
        let candidate = SecretCandidate {
            id: "entry-1".to_string(),
            label: "PII Key".to_string(),
            suggested_env: Some("PII_ENCRYPTION_KEY".to_string()),
        };

        // Untouched default adopts suggested_env and stages binding.
        let mut draft = OperatorDraft::empty("encrypt_column", "encrypt_column@1");
        draft
            .with
            .insert("key_env".to_string(), serde_json::json!(DEFAULT_KEY_ENV));
        let mut picks = BTreeMap::new();
        select_secret_candidate(&mut draft, &mut picks, &candidate);
        assert_eq!(
            draft
                .with
                .get("key_env")
                .and_then(serde_json::Value::as_str),
            Some("PII_ENCRYPTION_KEY")
        );
        assert_eq!(
            picks.get("key_env"),
            Some(&SecretPick {
                env_var: "PII_ENCRYPTION_KEY".to_string(),
                entry_id: "entry-1".to_string(),
                slot: None,
            })
        );

        // Custom user-typed key_env is preserved and bound to the picked entry.
        draft
            .with
            .insert("key_env".to_string(), serde_json::json!("CUSTOM_KEY"));
        picks.clear();
        select_secret_candidate(&mut draft, &mut picks, &candidate);
        assert_eq!(
            draft
                .with
                .get("key_env")
                .and_then(serde_json::Value::as_str),
            Some("CUSTOM_KEY")
        );
        assert_eq!(
            picks.get("key_env"),
            Some(&SecretPick {
                env_var: "CUSTOM_KEY".to_string(),
                entry_id: "entry-1".to_string(),
                slot: None,
            })
        );

        // Candidate without suggested_env recovers from an invalid key_env and trims whitespace.
        let no_hint = SecretCandidate {
            id: "entry-2".to_string(),
            label: "Unnamed Key".to_string(),
            suggested_env: None,
        };
        draft.with.insert(
            "key_env".to_string(),
            serde_json::json!("sk-invalid-literal"),
        );
        picks.clear();
        select_secret_candidate(&mut draft, &mut picks, &no_hint);
        assert_eq!(
            draft
                .with
                .get("key_env")
                .and_then(serde_json::Value::as_str),
            Some(DEFAULT_KEY_ENV)
        );
        assert_eq!(
            picks.get("key_env"),
            Some(&SecretPick {
                env_var: DEFAULT_KEY_ENV.to_string(),
                entry_id: "entry-2".to_string(),
                slot: None,
            })
        );

        draft.with.insert(
            "key_env".to_string(),
            serde_json::json!("  MY_TRIMMED_KEY  "),
        );
        picks.clear();
        select_secret_candidate(&mut draft, &mut picks, &no_hint);
        assert_eq!(
            draft
                .with
                .get("key_env")
                .and_then(serde_json::Value::as_str),
            Some("MY_TRIMMED_KEY")
        );
        assert_eq!(
            picks.get("key_env"),
            Some(&SecretPick {
                env_var: "MY_TRIMMED_KEY".to_string(),
                entry_id: "entry-2".to_string(),
                slot: None,
            })
        );
    }

    #[test]
    fn ordered_candidates_places_matching_suggested_env_first() {
        let all = vec![
            SecretCandidate {
                id: "b".to_string(),
                label: "Alpha Key".to_string(),
                suggested_env: Some("OTHER_KEY".to_string()),
            },
            SecretCandidate {
                id: "a".to_string(),
                label: "Zeta Key".to_string(),
                suggested_env: Some("PII_KEY".to_string()),
            },
            SecretCandidate {
                id: "c".to_string(),
                label: "Beta Key".to_string(),
                suggested_env: None,
            },
        ];
        let ordered = ordered_candidates(&all, "PII_KEY");
        let ids: Vec<&str> = ordered.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
    }

    #[test]
    fn step_name_reflects_encrypt_or_decrypt_mode() {
        let mut draft = OperatorDraft::empty("encrypt_column", "encrypt_column@1");
        draft
            .with
            .insert("input".to_string(), serde_json::json!("customers"));
        draft
            .with
            .insert("column".to_string(), serde_json::json!("email"));
        assert_eq!(step_name(&draft), "customers_encrypted_email");

        draft
            .with
            .insert("mode".to_string(), serde_json::json!("decrypt"));
        assert_eq!(step_name(&draft), "customers_decrypted_email");
    }
}

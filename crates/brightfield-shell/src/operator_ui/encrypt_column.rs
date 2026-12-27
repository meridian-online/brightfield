//! Declarative window slot for `encrypt_column@1` (`shape.columns.hash_mask`):
//! deterministically encrypts or decrypts one column of a table with
//! AES-256-SIV using a secret key supplied through local secrets management.
//!
//! Writes only the logical environment-variable name (`with.key_env`) into
//! `arcform.yaml` and binds the chosen saved Keychain credential explicitly in
//! `credentials.json` after Save succeeds (never reading Keychain values while
//! drawing the form).

use std::collections::BTreeMap;

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};
use meridian_egui::{button, Button, Weight};

use crate::operator_form::field_id;
use crate::protocol::{mono_font, ui_font};
use crate::secrets::is_valid_env_var_name;
use crate::secrets_picker::{PickerAction, SecretPick, MANAGE_CREDENTIALS, NEW_SECRET};

use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi,
    SecretCandidate, Stage,
};

/// Default logical environment-variable name seeded for `with.key_env` on a
/// fresh `encrypt_column@1` draft.
pub const DEFAULT_KEY_ENV: &str = "ENCRYPTION_KEY";

/// Maximum height of the scrollable saved-secret chip list inside the form so
/// narrow or short rails keep lower controls reachable.
const SECRET_LIST_MAX_HEIGHT: f32 = 96.0;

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
    let raw = draft
        .with
        .get("key_env")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let current = raw.trim().to_string();
    let env_var = match candidate
        .suggested_env
        .as_deref()
        .filter(|s| is_valid_env_var_name(s))
    {
        Some(suggested)
            if current.is_empty()
                || current == DEFAULT_KEY_ENV
                || !is_valid_env_var_name(&current) =>
        {
            draft.with.insert(
                "key_env".to_string(),
                serde_json::Value::String(suggested.to_string()),
            );
            suggested.to_string()
        }
        _ if current.is_empty() || !is_valid_env_var_name(&current) => {
            draft.with.insert(
                "key_env".to_string(),
                serde_json::Value::String(DEFAULT_KEY_ENV.to_string()),
            );
            DEFAULT_KEY_ENV.to_string()
        }
        _ => {
            if raw != current {
                draft.with.insert(
                    "key_env".to_string(),
                    serde_json::Value::String(current.clone()),
                );
            }
            current
        }
    };
    if is_valid_env_var_name(&env_var) {
        secret_picks.insert(
            "key_env".to_string(),
            SecretPick {
                env_var,
                entry_id: candidate.id.clone(),
                slot: None,
            },
        );
    }
}

/// Sort saved single-secret candidates with an exact `suggested_env` match for
/// `current_env` first, then alphabetically by label (matching
/// `SecretPicker::candidates`).
#[must_use]
pub fn ordered_candidates<'a>(
    candidates: &'a [SecretCandidate],
    current_env: &str,
) -> Vec<&'a SecretCandidate> {
    let mut out: Vec<(u8, &'a SecretCandidate)> = candidates
        .iter()
        .map(|c| {
            let rank =
                u8::from(current_env.is_empty() || c.suggested_env.as_deref() != Some(current_env));
            (rank, c)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.label.cmp(&b.1.label)));
    out.into_iter().map(|(_, c)| c).collect()
}

fn draw_key_env_widget(cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let code_font = mono_font();
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);
    let good = chrome::tone_colour(Tone::Good, cx.mode);

    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("key_env")
                .font(font.clone())
                .color(primary),
        );
        if cx.required {
            ui.label(
                egui::RichText::new("required")
                    .font(font.clone())
                    .color(muted),
            );
        }
    });
    if let Some(desc) = cx
        .schema
        .get("description")
        .and_then(serde_json::Value::as_str)
    {
        if !desc.trim().is_empty() {
            ui.label(
                egui::RichText::new(desc.trim())
                    .font(font.clone())
                    .color(muted),
            );
        }
    }

    let mut env_text = cx
        .draft
        .with
        .get("key_env")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let before = env_text.clone();
    egui::TextEdit::singleline(&mut env_text)
        .id(field_id("key_env"))
        .font(code_font.clone())
        .text_color(primary)
        .hint_text("Environment variable name (e.g. PII_ENCRYPTION_KEY)")
        .desired_width(f32::INFINITY)
        .show(ui);
    if env_text != before {
        cx.changed = true;
        if env_text.is_empty() {
            cx.draft.with.remove("key_env");
        } else {
            cx.draft.with.insert(
                "key_env".to_string(),
                serde_json::Value::String(env_text.clone()),
            );
        }
        // Changing the variable name manually drops any pending pick staged
        // for a different variable (explicit bindings only).
        if cx
            .secret_picks
            .get("key_env")
            .is_some_and(|pick| pick.env_var != env_text)
        {
            cx.secret_picks.remove("key_env");
        }
    }

    let current_env = cx
        .draft
        .with
        .get("key_env")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    let pending_entry_id = cx
        .secret_picks
        .get("key_env")
        .filter(|pick| pick.env_var == current_env)
        .map(|pick| pick.entry_id.as_str());
    let bound_entry = cx.protocol_bindings.get(&current_env);
    let env_supplied = !current_env.is_empty()
        && std::env::var_os(&current_env).is_some_and(|v| !v.to_string_lossy().trim().is_empty());

    // Concise binding status line (never reads Keychain values).
    if let Some(entry_id) = pending_entry_id {
        let label = cx
            .secret_candidates
            .iter()
            .find(|c| c.id == entry_id)
            .map_or(entry_id, |c| c.label.as_str());
        ui.label(
            egui::RichText::new(format!("Will bind to Keychain: {label} on save"))
                .font(font.clone())
                .color(good),
        );
    } else if let Some((_, label)) = bound_entry {
        let status = if env_supplied {
            format!("Bound to Keychain: {label} (environment overrides)")
        } else {
            format!("Bound to Keychain: {label}")
        };
        ui.label(egui::RichText::new(status).font(font.clone()).color(good));
    } else if env_supplied {
        ui.label(
            egui::RichText::new("Supplied by environment")
                .font(font.clone())
                .color(secondary),
        );
    } else if !current_env.is_empty() {
        ui.label(
            egui::RichText::new("Not bound yet: pick a saved secret below or provide on Run")
                .font(font.clone())
                .color(muted),
        );
    }

    // Saved single credentials from CredentialsVault + New secret / Manage actions.
    let active_entry_id = pending_entry_id.or_else(|| bound_entry.map(|(id, _)| id.as_str()));
    let ordered = ordered_candidates(cx.secret_candidates, &current_env);
    let mut clicked_candidate: Option<SecretCandidate> = None;

    ui.add_space(spacing::SPACE_1);
    if ordered.is_empty() {
        ui.label(
            egui::RichText::new("No saved secrets in Keychain")
                .font(font.clone())
                .color(muted),
        );
    } else {
        let draw_chips = |ui: &mut egui::Ui, clicked: &mut Option<SecretCandidate>| {
            ui.horizontal_wrapped(|ui| {
                for candidate in &ordered {
                    let selected = active_entry_id == Some(candidate.id.as_str());
                    let label_text = match candidate.suggested_env.as_deref() {
                        Some(env) if !env.is_empty() => format!("{} ({env})", candidate.label),
                        _ => candidate.label.clone(),
                    };
                    let label = egui::RichText::new(label_text).font(font.clone());
                    if chrome::selectable_row(ui, selected, label).clicked() {
                        *clicked = Some((*candidate).clone());
                    }
                }
            });
        };
        if ordered.len() > 6 {
            egui::ScrollArea::vertical()
                .id_salt("encrypt-column-secret-chips")
                .max_height(SECRET_LIST_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| draw_chips(ui, &mut clicked_candidate));
        } else {
            draw_chips(ui, &mut clicked_candidate);
        }
    }

    if let Some(candidate) = clicked_candidate {
        select_secret_candidate(cx.draft, cx.secret_picks, &candidate);
        cx.changed = true;
    }

    ui.add_space(spacing::SPACE_1);
    ui.horizontal_wrapped(|ui| {
        if button(ui, Button::new(NEW_SECRET).weight(Weight::Quiet).dense()).clicked {
            *cx.picker_action = Some(PickerAction::NewSecret {
                env_var: current_env.clone(),
            });
        }
        if button(
            ui,
            Button::new(MANAGE_CREDENTIALS)
                .weight(Weight::Quiet)
                .dense(),
        )
        .clicked
        {
            *cx.picker_action = Some(PickerAction::ManageCredentials);
        }
    });

    if let Some(fault) = cx.fault {
        ui.label(egui::RichText::new(fault).font(font).color(critical));
        if let Some(pattern) = cx.schema.get("pattern").and_then(serde_json::Value::as_str) {
            ui.label(
                egui::RichText::new(format!("Expected pattern: {pattern}"))
                    .font(code_font)
                    .color(muted),
            );
        }
    }
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "key_env" => {
            draw_key_env_widget(cx, ui);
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

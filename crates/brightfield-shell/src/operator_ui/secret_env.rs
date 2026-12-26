//! Shared single-secret environment-variable picker for operator slots whose
//! `with:` names a logical environment variable (such as `encrypt_column`'s
//! `key_env` and `google_sheets_write`'s `credentials_env`).
//!
//! Writes the logical environment-variable name into `arcform.yaml` and stages
//! explicit per-Protocol Keychain bindings in memory (`OperatorFieldCx::secret_picks`),
//! persisted to `credentials.json` after `arc operator record` or
//! `arc operator update` succeeds
//! (`encrypt_column_new_secret_does_not_bind_before_save_and_cancels_cleanly`
//! in `tests/operator_column_forms.rs`). Keychain secret values are not read
//! while drawing the form.

use std::collections::BTreeMap;

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};
use meridian_egui::{button, Button, Weight};

use crate::operator_form::{field_id, MakingOperator};
use crate::protocol::{mono_font, ui_font};
use crate::secrets::is_valid_env_var_name;
use crate::secrets_picker::{PickerAction, SecretPick, MANAGE_CREDENTIALS, NEW_SECRET};

use super::{OperatorDraft, OperatorFieldCx, SecretCandidate};

/// Default logical environment-variable name for `google_sheets_write@1`'s
/// `with.credentials_env`.
pub const GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV: &str = "GOOGLE_SHEETS_KEY";

/// Maximum height of the scrollable saved-secret chip list inside the form so
/// narrow or short rails keep lower controls reachable.
const SECRET_LIST_MAX_HEIGHT: f32 = 96.0;

/// Configuration for one operator's single-secret environment-variable field.
#[derive(Clone, Copy, Debug)]
pub struct SecretEnvField<'a> {
    /// The `with:` key holding the environment-variable name (e.g. `"key_env"`).
    pub key: &'a str,
    /// Default environment-variable name seeded on fresh drafts.
    pub default_env: &'a str,
    /// Placeholder hint shown when the input is empty.
    pub hint: &'a str,
    /// Scroll-area salt keeping the chip list ID unique per operator.
    pub scroll_id: &'a str,
}

/// Apply selecting a saved single credential `candidate` for `field_key`:
/// adopts `candidate.suggested_env` when `field_key` is blank, invalid, or still
/// holds `default_env`, otherwise keeps the analyst's custom variable name and
/// stages an explicit binding for it.
pub fn select_secret_candidate_for(
    field_key: &str,
    default_env: &str,
    draft: &mut OperatorDraft,
    secret_picks: &mut BTreeMap<String, SecretPick>,
    candidate: &SecretCandidate,
) {
    let raw = draft
        .with
        .get(field_key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let current = raw.trim().to_string();
    let env_var = match candidate
        .suggested_env
        .as_deref()
        .filter(|s| is_valid_env_var_name(s))
    {
        Some(suggested)
            if current.is_empty() || current == default_env || !is_valid_env_var_name(&current) =>
        {
            draft.with.insert(
                field_key.to_string(),
                serde_json::Value::String(suggested.to_string()),
            );
            suggested.to_string()
        }
        _ if current.is_empty() || !is_valid_env_var_name(&current) => {
            draft.with.insert(
                field_key.to_string(),
                serde_json::Value::String(default_env.to_string()),
            );
            default_env.to_string()
        }
        _ => {
            if raw != current {
                draft.with.insert(
                    field_key.to_string(),
                    serde_json::Value::String(current.clone()),
                );
            }
            current
        }
    };
    if is_valid_env_var_name(&env_var) {
        secret_picks.insert(
            field_key.to_string(),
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

/// Stage a newly created single Keychain secret on the open operator form when
/// its operator uses this shared single-secret picker (`encrypt_column` or
/// `google_sheets_write`), and revalidate the draft.
pub fn stage_new_secret_for_operator(making: &mut MakingOperator, candidate: &SecretCandidate) {
    let target = match making.draft.op_name.as_str() {
        "encrypt_column" => Some(("key_env", super::encrypt_column::DEFAULT_KEY_ENV)),
        "google_sheets_write" => Some(("credentials_env", GOOGLE_SHEETS_DEFAULT_CREDENTIALS_ENV)),
        _ => None,
    };
    if let Some((field_key, default_env)) = target {
        select_secret_candidate_for(
            field_key,
            default_env,
            &mut making.draft,
            &mut making.secret_picks,
            candidate,
        );
        making.revalidate();
    }
}

/// Draw the single-secret environment-variable widget for `spec` inside an
/// operator form (`OperatorUi::field_widget`).
pub fn draw_secret_env_widget(
    spec: SecretEnvField<'_>,
    cx: &mut OperatorFieldCx<'_>,
    ui: &mut egui::Ui,
) {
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
            egui::RichText::new(spec.key)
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
        .get(spec.key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let before = env_text.clone();
    egui::TextEdit::singleline(&mut env_text)
        .id(field_id(spec.key))
        .font(code_font.clone())
        .text_color(primary)
        .hint_text(spec.hint)
        .desired_width(f32::INFINITY)
        .show(ui);
    if env_text != before {
        cx.changed = true;
        if env_text.is_empty() {
            cx.draft.with.remove(spec.key);
        } else {
            cx.draft.with.insert(
                spec.key.to_string(),
                serde_json::Value::String(env_text.clone()),
            );
        }
        // Changing the variable name manually drops any pending pick staged
        // for a different variable (explicit bindings only).
        if cx
            .secret_picks
            .get(spec.key)
            .is_some_and(|pick| pick.env_var != env_text)
        {
            cx.secret_picks.remove(spec.key);
        }
    }

    let current_env = cx
        .draft
        .with
        .get(spec.key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    let pending_entry_id = cx
        .secret_picks
        .get(spec.key)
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
                .id_salt(spec.scroll_id)
                .max_height(SECRET_LIST_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| draw_chips(ui, &mut clicked_candidate));
        } else {
            draw_chips(ui, &mut clicked_candidate);
        }
    }

    if let Some(candidate) = clicked_candidate {
        select_secret_candidate_for(
            spec.key,
            spec.default_env,
            cx.draft,
            cx.secret_picks,
            &candidate,
        );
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

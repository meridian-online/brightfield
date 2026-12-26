//! Shared credential and secret-header widgets for web, API, and cloud-storage
//! operator forms (`http_fetch`, `html_link_discover`, `dlt`, `opendal_fetch`,
//! `opendal_list`, and `opendal_put`).
//!
//! These controls read non-secret index metadata (`SecretCandidate`,
//! `GroupCandidate`, `protocol_bindings`) and never read macOS Keychain values
//! while drawing (`making_operator_sync_vault_retains_group_picks_and_reads_zero_keychain_values`).
//! Logical environment-variable names are written into `draft.with`, and
//! explicit per-Protocol bindings are staged in `secret_picks` to be persisted
//! into `credentials.json` after Save writes `arcform.yaml`.

use std::collections::{BTreeMap, BTreeSet};

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};
use meridian_egui::{button, Button, Weight};

use crate::operator_form::field_id;
use crate::protocol::{mono_font, ui_font};
use crate::secrets::{is_valid_env_var_name, GroupTemplate};
use crate::secrets_picker::{PickerAction, SecretPick, MANAGE_CREDENTIALS, NEW_SECRET};

use super::{GroupCandidate, OperatorDraft, OperatorFieldCx, SecretCandidate};

/// Action label for adding a new grouped credential set in the Credentials sheet.
pub const NEW_CREDENTIAL_SET: &str = "New credential set\u{2026}";

/// Maximum scroll height for the repeatable `headers_env` rows inside a form.
const HEADERS_ENV_MAX_HEIGHT: f32 = 180.0;

/// Maximum scroll height for saved credential chips inside a form.
pub(crate) const CHIPS_MAX_HEIGHT: f32 = 88.0;

/// Convert a credential label into an uppercase environment-variable prefix
/// matching `[A-Z][A-Z0-9_]*`, falling back to `fallback` when empty.
#[must_use]
pub fn slug_env_prefix(label: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_end_matches('_');
    if trimmed.starts_with(|c: char| c.is_ascii_uppercase()) {
        trimmed.to_string()
    } else if trimmed.is_empty() {
        fallback.to_ascii_uppercase()
    } else {
        format!("{}_{trimmed}", fallback.to_ascii_uppercase())
    }
}

/// Collect logical environment-variable names referenced in `with`: top-level
/// string fields (such as `encrypt_column.key_env`), `auth.*_env` (`dlt`),
/// `credential.env.*` (`opendal_*`), and `headers_env.*` (`http_fetch`,
/// `opendal_fetch`, `html_link_discover`)
/// (`referenced_env_vars_collects_nested_auth_credential_and_header_vars`).
#[must_use]
pub fn referenced_env_vars(with: &BTreeMap<String, serde_json::Value>) -> BTreeSet<String> {
    let mut vars = BTreeSet::new();
    for val in with.values() {
        if let Some(s) = val.as_str() {
            if is_valid_env_var_name(s) {
                vars.insert(s.to_string());
            }
        }
    }
    if let Some(auth) = with.get("auth").and_then(serde_json::Value::as_object) {
        for key in [
            "token_env",
            "api_key_env",
            "username_env",
            "password_env",
            "client_id_env",
            "client_secret_env",
        ] {
            if let Some(s) = auth.get(key).and_then(serde_json::Value::as_str) {
                if is_valid_env_var_name(s) {
                    vars.insert(s.to_string());
                }
            }
        }
    }
    if let Some(env_map) = with
        .get("credential")
        .and_then(|c| c.get("env"))
        .and_then(serde_json::Value::as_object)
    {
        for val in env_map.values() {
            if let Some(s) = val.as_str() {
                if is_valid_env_var_name(s) {
                    vars.insert(s.to_string());
                }
            }
        }
    }
    if let Some(headers) = with
        .get("headers_env")
        .and_then(serde_json::Value::as_object)
    {
        for val in headers.values() {
            let env = val
                .as_str()
                .or_else(|| val.get("env").and_then(serde_json::Value::as_str));
            if let Some(s) = env {
                if is_valid_env_var_name(s) {
                    vars.insert(s.to_string());
                }
            }
        }
    }
    vars
}

/// Map a remote URI scheme to its `arc` `credential.type` word.
#[must_use]
pub fn scheme_to_credential_type(uri: &str, allow_http: bool) -> Option<&'static str> {
    let (scheme, _) = uri.trim().split_once("://")?;
    match scheme.to_ascii_lowercase().as_str() {
        "s3" => Some("s3"),
        "r2" => Some("r2"),
        "gcs" | "gs" => Some("gcs"),
        "az" | "azure" | "azblob" => Some("azure"),
        "ftp" => Some("ftp"),
        "sftp" => Some("sftp"),
        "webhdfs" | "swebhdfs" => Some("webhdfs"),
        "http" | "https" if allow_http => Some("http"),
        _ => None,
    }
}

/// Non-secret setting keys supported on `credential` for `kind`.
#[must_use]
pub fn store_setting_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "s3" => &["region", "endpoint"],
        "r2" => &["account_id", "region", "endpoint"],
        "gcs" | "http" => &["endpoint"],
        "azure" => &["account_name", "endpoint"],
        "sftp" => &["host_key"],
        _ => &[],
    }
}

/// Logical secret slot keys supported inside `credential.env` for `kind`.
#[must_use]
pub fn store_env_slots(kind: &str) -> &'static [&'static str] {
    match kind {
        "s3" => &["key_id", "secret", "session_token", "region", "endpoint"],
        "r2" => &["key_id", "secret", "account_id", "endpoint", "region"],
        "gcs" => &[
            "key_id",
            "secret",
            "credential",
            "credential_path",
            "token",
            "endpoint",
        ],
        "azure" => &[
            "connection_string",
            "account_name",
            "account_key",
            "sas_token",
            "endpoint",
        ],
        "ftp" => &["username", "password"],
        "sftp" => &[
            "username",
            "password",
            "private_key",
            "private_key_path",
            "passphrase",
        ],
        "webhdfs" => &["username", "token"],
        "http" => &["token", "username", "password"],
        _ => &[],
    }
}

/// Default `GroupTemplate` offered when clicking **New credential set...** for `kind`.
#[must_use]
pub fn store_group_template(kind: &str) -> GroupTemplate {
    match kind {
        "s3" | "r2" => GroupTemplate::S3R2,
        "gcs" => GroupTemplate::Gcs,
        "azure" => GroupTemplate::AzureBlob,
        "http" | "ftp" => GroupTemplate::HttpBasic,
        _ => GroupTemplate::Custom,
    }
}

/// Whether `group` can supply credentials for store `kind`.
#[must_use]
pub fn group_fits_store(group: &GroupCandidate, kind: &str) -> bool {
    let has = |slot: &str| group.slots.iter().any(|s| s == slot);
    let template_ok = match kind {
        "s3" | "r2" => matches!(group.template, GroupTemplate::S3R2 | GroupTemplate::Custom),
        "gcs" => matches!(
            group.template,
            GroupTemplate::Gcs | GroupTemplate::S3R2 | GroupTemplate::Custom
        ),
        "azure" => matches!(
            group.template,
            GroupTemplate::AzureBlob | GroupTemplate::Custom
        ),
        "ftp" | "http" => matches!(
            group.template,
            GroupTemplate::HttpBasic | GroupTemplate::Custom
        ),
        "sftp" | "webhdfs" => group.template == GroupTemplate::Custom,
        _ => false,
    };
    if !template_ok {
        return false;
    }
    match kind {
        "s3" | "r2" => has("key_id") && has("secret"),
        "gcs" => {
            (has("key_id") && has("secret"))
                || has("credential")
                || has("credential_path")
                || has("token")
        }
        "azure" => {
            has("connection_string")
                || (has("account_name") && (has("account_key") || has("sas_token")))
        }
        "ftp" => has("username") && has("password"),
        "sftp" => has("username"),
        "webhdfs" => has("username") || has("token"),
        "http" => has("token") || (has("username") && has("password")),
        _ => false,
    }
}

/// Apply a saved credential group `group` to `draft.with["credential"]` for
/// store `kind`, writing logical env-var names into `credential.env` and
/// staging explicit per-slot `SecretPick` bindings. Never reads Keychain values.
pub fn apply_store_credential_group(
    draft: &mut OperatorDraft,
    secret_picks: &mut BTreeMap<String, SecretPick>,
    kind: &str,
    group: &GroupCandidate,
) {
    let prefix = slug_env_prefix(&group.label, kind);
    let has = |slot: &str| group.slots.iter().any(|s| s == slot);
    let azure_by_conn = kind == "azure" && has("connection_string");

    let mut env_obj = serde_json::Map::new();
    secret_picks.retain(|k, _| !k.starts_with("credential.env."));

    for &slot in store_env_slots(kind) {
        if !has(slot) {
            continue;
        }
        if azure_by_conn
            && matches!(
                slot,
                "account_name" | "account_key" | "sas_token" | "endpoint"
            )
        {
            continue;
        }
        let env_var = format!("{prefix}_{}", slot.to_ascii_uppercase());
        env_obj.insert(slot.to_string(), serde_json::Value::String(env_var.clone()));
        secret_picks.insert(
            format!("credential.env.{slot}"),
            SecretPick {
                env_var,
                entry_id: group.id.clone(),
                slot: Some(slot.to_string()),
            },
        );
    }

    // Preserve any non-secret settings (such as endpoint or region) when keeping
    // the same credential type.
    let mut cred = match draft
        .with
        .get("credential")
        .and_then(serde_json::Value::as_object)
    {
        Some(existing)
            if existing.get("type").and_then(serde_json::Value::as_str) == Some(kind) =>
        {
            let mut kept = serde_json::Map::new();
            for &setting in store_setting_keys(kind) {
                if let Some(v) = existing.get(setting) {
                    kept.insert(setting.to_string(), v.clone());
                }
            }
            kept
        }
        _ => serde_json::Map::new(),
    };
    cred.insert(
        "type".to_string(),
        serde_json::Value::String(kind.to_string()),
    );
    cred.insert("env".to_string(), serde_json::Value::Object(env_obj));
    draft
        .with
        .insert("credential".to_string(), serde_json::Value::Object(cred));
}

/// Resolve the currently selected credential-group ID for `draft.with["credential"]`
/// from staged `secret_picks` or existing `protocol_bindings`, so reopening
/// **Browse remote...** keeps the chosen credential selected.
#[must_use]
pub fn active_store_credential_id(
    draft: &OperatorDraft,
    secret_picks: &BTreeMap<String, SecretPick>,
    protocol_bindings: &BTreeMap<String, (String, String)>,
) -> Option<String> {
    let env_map = draft
        .with
        .get("credential")
        .and_then(|c| c.get("env"))
        .and_then(serde_json::Value::as_object)?;
    if env_map.is_empty() {
        return None;
    }
    let mut resolved_id: Option<String> = None;
    for (slot, val) in env_map {
        let env_var = val.as_str()?;
        let pick_key = format!("credential.env.{slot}");
        let entry_id = secret_picks
            .get(&pick_key)
            .filter(|p| p.env_var == env_var)
            .map(|p| p.entry_id.as_str())
            .or_else(|| protocol_bindings.get(env_var).map(|(id, _)| id.as_str()))?;
        match &resolved_id {
            None => resolved_id = Some(entry_id.to_string()),
            Some(prev) if prev == entry_id => {}
            Some(_) => return None,
        }
    }
    resolved_id
}

/// Sort saved single-secret candidates with an exact `suggested_env` match first,
/// then alphabetically by label.
#[must_use]
pub fn ordered_single_candidates<'a>(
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

/// Draw concise binding status text for one logical env-var name without reading
/// any Keychain value, reading the staged pick from `cx.secret_picks[pick_key]`.
pub fn draw_env_binding_status(
    ui: &mut egui::Ui,
    cx: &OperatorFieldCx<'_>,
    pick_key: &str,
    env_var: &str,
) {
    draw_env_binding_status_with_pending(ui, cx, cx.secret_picks.get(pick_key), env_var);
}

/// Draw concise binding status text for one logical env-var name using an
/// explicit per-row `pending` pick (never reading Keychain values).
fn draw_env_binding_status_with_pending(
    ui: &mut egui::Ui,
    cx: &OperatorFieldCx<'_>,
    pending: Option<&SecretPick>,
    env_var: &str,
) {
    if env_var.trim().is_empty() {
        return;
    }
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let secondary = chrome::colour(sem.text.secondary);
    let muted = chrome::colour(sem.text.muted);
    let good = chrome::tone_colour(Tone::Good, cx.mode);

    let pending = pending.filter(|pick| pick.env_var == env_var);
    let bound = cx.protocol_bindings.get(env_var);
    let env_supplied =
        std::env::var_os(env_var).is_some_and(|v| !v.to_string_lossy().trim().is_empty());

    if let Some(pick) = pending {
        let label = if let Some(slot) = pick.slot.as_deref() {
            cx.group_candidates
                .iter()
                .find(|g| g.id == pick.entry_id)
                .map_or_else(
                    || format!("{} ({slot})", pick.entry_id),
                    |g| format!("{} ({slot})", g.label),
                )
        } else {
            cx.secret_candidates
                .iter()
                .find(|c| c.id == pick.entry_id)
                .map_or_else(|| pick.entry_id.clone(), |c| c.label.clone())
        };
        ui.label(
            egui::RichText::new(format!("Will bind to Keychain: {label} on save"))
                .font(font)
                .color(good),
        );
    } else if let Some((_, label)) = bound {
        let status = if env_supplied {
            format!("Bound to Keychain: {label} (environment overrides)")
        } else {
            format!("Bound to Keychain: {label}")
        };
        ui.label(egui::RichText::new(status).font(font).color(good));
    } else if env_supplied {
        ui.label(
            egui::RichText::new("Supplied by environment")
                .font(font)
                .color(secondary),
        );
    } else {
        ui.label(
            egui::RichText::new("Not bound yet: pick a saved secret or provide on Run")
                .font(font)
                .color(muted),
        );
    }
}

/// Draw saved single-secret chips and New secret / Manage credentials buttons
/// for one env-var field, returning `Some((env_var, entry_id))` when clicked.
pub fn draw_single_secret_chips(
    ui: &mut egui::Ui,
    cx: &OperatorFieldCx<'_>,
    id_salt: &str,
    pick_key: &str,
    current_env: &str,
    default_env: &str,
) -> (Option<(String, String)>, Option<PickerAction>) {
    draw_single_secret_chips_with_pending(
        ui,
        cx,
        id_salt,
        cx.secret_picks.get(pick_key),
        current_env,
        default_env,
    )
}

fn draw_single_secret_chips_with_pending(
    ui: &mut egui::Ui,
    cx: &OperatorFieldCx<'_>,
    id_salt: &str,
    pending: Option<&SecretPick>,
    current_env: &str,
    default_env: &str,
) -> (Option<(String, String)>, Option<PickerAction>) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let muted = chrome::colour(sem.text.muted);
    let ordered = ordered_single_candidates(cx.secret_candidates, current_env);

    let active_id = pending
        .filter(|p| p.env_var == current_env && p.slot.is_none())
        .map(|p| p.entry_id.as_str())
        .or_else(|| {
            cx.protocol_bindings
                .get(current_env)
                .map(|(id, _)| id.as_str())
        });

    let mut chosen: Option<(String, String)> = None;
    let mut action: Option<PickerAction> = None;

    if ordered.is_empty() {
        ui.label(
            egui::RichText::new("No saved secrets in Keychain")
                .font(font.clone())
                .color(muted),
        );
    } else {
        let draw_list = |ui: &mut egui::Ui, chosen: &mut Option<(String, String)>| {
            ui.horizontal_wrapped(|ui| {
                for candidate in &ordered {
                    let selected = active_id == Some(candidate.id.as_str());
                    let text = match candidate.suggested_env.as_deref() {
                        Some(env) if !env.is_empty() => format!("{} ({env})", candidate.label),
                        _ => candidate.label.clone(),
                    };
                    if chrome::selectable_row(
                        ui,
                        selected,
                        egui::RichText::new(text).font(font.clone()),
                    )
                    .clicked()
                    {
                        let trimmed = current_env.trim();
                        let next_env = match candidate
                            .suggested_env
                            .as_deref()
                            .filter(|s| is_valid_env_var_name(s))
                        {
                            Some(suggested)
                                if trimmed.is_empty()
                                    || trimmed == default_env
                                    || !is_valid_env_var_name(trimmed) =>
                            {
                                suggested.to_string()
                            }
                            _ if trimmed.is_empty() || !is_valid_env_var_name(trimmed) => {
                                default_env.to_string()
                            }
                            _ => trimmed.to_string(),
                        };
                        *chosen = Some((next_env, candidate.id.clone()));
                    }
                }
            });
        };
        if ordered.len() > 6 {
            egui::ScrollArea::vertical()
                .id_salt(id_salt)
                .max_height(CHIPS_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| draw_list(ui, &mut chosen));
        } else {
            draw_list(ui, &mut chosen);
        }
    }

    ui.horizontal_wrapped(|ui| {
        if button(ui, Button::new(NEW_SECRET).weight(Weight::Quiet).dense()).clicked {
            action = Some(PickerAction::NewSecret {
                env_var: if current_env.trim().is_empty() {
                    default_env.to_string()
                } else {
                    current_env.trim().to_string()
                },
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
            action = Some(PickerAction::ManageCredentials);
        }
    });

    (chosen, action)
}

/// One buffered row in a `headers_env` editor, kept with a stable `id` and its
/// own `pending_pick` so clearing, renaming, or duplicating a header name stays
/// visible with an inline fault without dropping focus or touching another
/// row's staged Keychain binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderEnvRow {
    /// Stable widget ID counter for this row while the form stays open.
    pub id: u64,
    /// HTTP header name (for example `"Authorization"` or `"X-API-Key"`).
    pub header: String,
    /// Logical environment-variable name holding the secret.
    pub env: String,
    /// Optional prefix prepended to the resolved secret (for example `"Bearer "`).
    pub prefix: String,
    /// Optional suffix preserved from saved steps.
    pub suffix: Option<String>,
    /// Per-row staged Keychain binding owned by this row.
    pub pending_pick: Option<SecretPick>,
}

fn read_headers_env_rows(
    draft: &OperatorDraft,
    secret_picks: &BTreeMap<String, SecretPick>,
) -> Vec<HeaderEnvRow> {
    let Some(obj) = draft
        .with
        .get("headers_env")
        .and_then(serde_json::Value::as_object)
    else {
        return Vec::new();
    };
    obj.iter()
        .enumerate()
        .map(|(idx, (header, val))| {
            let pick_key = format!("headers_env.{}", header.trim());
            let (env, prefix, suffix) = match val {
                serde_json::Value::String(env) => (env.clone(), String::new(), None),
                serde_json::Value::Object(map) => (
                    map.get("env")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    map.get("prefix")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    map.get("suffix")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                ),
                _ => (String::new(), String::new(), None),
            };
            let pending_pick = secret_picks
                .get(&pick_key)
                .filter(|p| p.env_var == env)
                .cloned();
            HeaderEnvRow {
                id: (idx as u64) + 1,
                header: header.clone(),
                env,
                prefix,
                suffix,
                pending_pick,
            }
        })
        .collect()
}

/// Synchronise buffered `headers_env` rows into `draft.with["headers_env"]`,
/// `parse_errors["with.headers_env"]`, and `secret_picks` (`headers_env.*`),
/// preserving blank or duplicate rows in the buffer with an inline fault and
/// keeping each row's staged `SecretPick` isolated from other rows
/// (`headers_env_buffer_preserves_blank_and_duplicate_rows_with_fault`).
pub fn sync_headers_env_rows(
    draft: &mut OperatorDraft,
    parse_errors: &mut BTreeMap<String, String>,
    secret_picks: &mut BTreeMap<String, SecretPick>,
    rows: &[HeaderEnvRow],
) {
    secret_picks.retain(|k, _| !k.starts_with("headers_env."));
    if rows.is_empty() {
        draft.with.remove("headers_env");
        parse_errors.remove("with.headers_env");
        return;
    }

    let mut seen_lower = BTreeSet::new();
    let mut map = serde_json::Map::new();
    let mut fault: Option<String> = None;

    for row in rows {
        let header = row.header.trim();
        if header.is_empty() {
            if fault.is_none() {
                fault = Some("Name every secret header or remove blank rows.".to_string());
            }
            continue;
        }
        let lower = header.to_ascii_lowercase();
        if !seen_lower.insert(lower) {
            if fault.is_none() {
                fault = Some(format!("Duplicate secret header `{header}`."));
            }
            continue;
        }
        let value = if row.prefix.is_empty() && row.suffix.is_none() {
            serde_json::Value::String(row.env.clone())
        } else {
            let mut obj = serde_json::Map::new();
            obj.insert(
                "env".to_string(),
                serde_json::Value::String(row.env.clone()),
            );
            if !row.prefix.is_empty() {
                obj.insert(
                    "prefix".to_string(),
                    serde_json::Value::String(row.prefix.clone()),
                );
            }
            if let Some(suffix) = &row.suffix {
                if !suffix.is_empty() {
                    obj.insert(
                        "suffix".to_string(),
                        serde_json::Value::String(suffix.clone()),
                    );
                }
            }
            serde_json::Value::Object(obj)
        };
        map.insert(header.to_string(), value);
        if let Some(pick) = &row.pending_pick {
            if pick.env_var == row.env {
                secret_picks.insert(format!("headers_env.{header}"), pick.clone());
            }
        }
    }

    if let Some(msg) = fault {
        parse_errors.insert("with.headers_env".to_string(), msg);
    } else {
        parse_errors.remove("with.headers_env");
    }

    if map.is_empty() {
        draft.with.remove("headers_env");
    } else {
        draft
            .with
            .insert("headers_env".to_string(), serde_json::Value::Object(map));
    }
}

fn default_env_for_header(header: &str) -> &'static str {
    if header.trim().eq_ignore_ascii_case("Authorization") {
        "API_TOKEN"
    } else {
        "API_KEY"
    }
}

/// Choose the next unused default secret-header name (`Authorization` first,
/// then the lowest free `X-Api-Key-{n}` from `2` upward).
fn next_secret_header_name(rows: &[HeaderEnvRow]) -> String {
    let taken = |candidate: &str| {
        rows.iter()
            .any(|r| r.header.trim().eq_ignore_ascii_case(candidate))
    };
    if !taken("Authorization") {
        return "Authorization".to_string();
    }
    (2..)
        .map(|n| format!("X-Api-Key-{n}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| "X-Api-Key-2".to_string())
}

/// Structured editor for `headers_env` (used by `http_fetch`, `opendal_fetch`,
/// and `html_link_discover`), pairing each header with an env-var name,
/// optional prefix (e.g. `"Bearer "`), and saved Keychain secret chips.
pub fn draw_headers_env_widget(cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let code_font = mono_font();
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);

    ui.label(
        egui::RichText::new("Secret headers (headers_env)")
            .font(font.clone())
            .color(primary),
    );
    ui.label(
        egui::RichText::new(
            "Send API tokens or auth headers from Keychain or environment variables without storing values in the Protocol.",
        )
        .font(font.clone())
        .color(muted),
    );

    let mut rows = cx
        .headers_env_rows
        .take()
        .unwrap_or_else(|| read_headers_env_rows(cx.draft, cx.secret_picks));
    let mut mutated = false;
    let mut remove_idx: Option<usize> = None;
    let mut raised_action: Option<PickerAction> = None;

    if !rows.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt("headers-env-rows")
            .max_height(HEADERS_ENV_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (idx, row) in rows.iter_mut().enumerate() {
                    let row_id = row.id;
                    let default_env = default_env_for_header(&row.header);

                    // Line 1: header name + remove button sized from available width.
                    let header_w = (ui.available_width() - spacing::SPACE_6).max(80.0);
                    ui.horizontal(|ui| {
                        let before_h = row.header.clone();
                        egui::TextEdit::singleline(&mut row.header)
                            .id(field_id(&format!("headers_env[{row_id}].header")))
                            .font(code_font.clone())
                            .text_color(primary)
                            .hint_text("Authorization")
                            .desired_width(header_w)
                            .show(ui);
                        if row.header != before_h {
                            mutated = true;
                        }

                        if ui.small_button("\u{00d7}").clicked() {
                            remove_idx = Some(idx);
                        }
                    });

                    // Line 2: env var name + optional prefix, split proportionally to fit rail width.
                    let half_w = ((ui.available_width() - spacing::SPACE_2) * 0.5).max(60.0);
                    ui.horizontal(|ui| {
                        let before_e = row.env.clone();
                        egui::TextEdit::singleline(&mut row.env)
                            .id(field_id(&format!("headers_env[{row_id}].env")))
                            .font(code_font.clone())
                            .text_color(primary)
                            .hint_text(default_env)
                            .desired_width(half_w)
                            .show(ui);
                        if row.env != before_e {
                            row.pending_pick = None;
                            mutated = true;
                        }

                        let before_p = row.prefix.clone();
                        egui::TextEdit::singleline(&mut row.prefix)
                            .id(field_id(&format!("headers_env[{row_id}].prefix")))
                            .font(code_font.clone())
                            .text_color(primary)
                            .hint_text("prefix (e.g. Bearer )")
                            .desired_width(half_w)
                            .show(ui);
                        if row.prefix != before_p {
                            mutated = true;
                        }
                    });

                    draw_env_binding_status_with_pending(
                        ui,
                        cx,
                        row.pending_pick.as_ref(),
                        &row.env,
                    );
                    let (chosen, action) = draw_single_secret_chips_with_pending(
                        ui,
                        cx,
                        &format!("headers-env-chips-{row_id}"),
                        row.pending_pick.as_ref(),
                        &row.env,
                        default_env,
                    );
                    if let Some((env_var, entry_id)) = chosen {
                        row.env = env_var.clone();
                        row.pending_pick = Some(SecretPick {
                            env_var,
                            entry_id,
                            slot: None,
                        });
                        mutated = true;
                    }
                    if action.is_some() {
                        raised_action = action;
                    }
                    ui.add_space(spacing::SPACE_1);
                }
            });
    }

    if let Some(idx) = remove_idx {
        rows.remove(idx);
        mutated = true;
    }

    if button(
        ui,
        Button::new("+ Add secret header")
            .weight(Weight::Quiet)
            .dense(),
    )
    .clicked
    {
        let next_id = rows.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        let next_header = next_secret_header_name(&rows);
        let (env, prefix) = if next_header == "Authorization" {
            ("API_TOKEN".to_string(), "Bearer ".to_string())
        } else {
            ("API_KEY".to_string(), String::new())
        };
        rows.push(HeaderEnvRow {
            id: next_id,
            header: next_header,
            env,
            prefix,
            suffix: None,
            pending_pick: None,
        });
        mutated = true;
    }

    if let Some(action) = raised_action {
        *cx.picker_action = Some(action);
    }
    if mutated {
        sync_headers_env_rows(cx.draft, cx.parse_errors, cx.secret_picks, &rows);
        cx.changed = true;
    }
    *cx.headers_env_rows = Some(rows);

    for (_, msg) in &cx.nested_faults {
        ui.label(egui::RichText::new(msg).font(font.clone()).color(critical));
    }
}

/// Set or clear one slot inside `draft.with["credential"]["env"]`, creating
/// the `"env"` map on demand when a saved step held only non-secret settings
/// (`set_store_credential_env_slot_creates_missing_env_map`).
pub fn set_store_credential_env_slot(draft: &mut OperatorDraft, slot: &str, value: &str) {
    let Some(cred_obj) = draft
        .with
        .get_mut("credential")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        if let Some(env_obj) = cred_obj
            .get_mut("env")
            .and_then(serde_json::Value::as_object_mut)
        {
            env_obj.remove(slot);
        }
    } else {
        let env_obj = cred_obj
            .entry("env".to_string())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        if let Some(map) = env_obj.as_object_mut() {
            map.insert(
                slot.to_string(),
                serde_json::Value::String(trimmed.to_string()),
            );
        }
    }
}

/// Structured editor for `credential` on `opendal_fetch`, `opendal_list`, and
/// `opendal_put`, pairing store-type selection with saved Keychain credential
/// groups, per-slot env-var inputs, and non-secret store settings.
pub fn draw_store_credential_widget(
    cx: &mut OperatorFieldCx<'_>,
    ui: &mut egui::Ui,
    uri_key: &str,
    allow_http: bool,
) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let code_font = mono_font();
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);

    ui.label(
        egui::RichText::new("Store credentials (credential)")
            .font(font.clone())
            .color(primary),
    );
    ui.label(
        egui::RichText::new(
            "Required for Cloudflare R2, Azure Blob, and SFTP. Pick a saved credential set or name environment variables.",
        )
        .font(font.clone())
        .color(muted),
    );

    let current_type = cx
        .draft
        .with
        .get("credential")
        .and_then(|c| c.get("type"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);

    let suggested_type = cx
        .draft
        .with
        .get(uri_key)
        .and_then(serde_json::Value::as_str)
        .and_then(|uri| scheme_to_credential_type(uri, allow_http));

    let all_types: &[(&str, &str)] = if allow_http {
        &[
            ("s3", "S3"),
            ("r2", "R2"),
            ("gcs", "GCS"),
            ("azure", "Azure"),
            ("ftp", "FTP"),
            ("sftp", "SFTP"),
            ("webhdfs", "WebHDFS"),
            ("http", "HTTP"),
        ]
    } else {
        &[
            ("s3", "S3"),
            ("r2", "R2"),
            ("gcs", "GCS"),
            ("azure", "Azure"),
            ("ftp", "FTP"),
            ("sftp", "SFTP"),
            ("webhdfs", "WebHDFS"),
        ]
    };

    let mut switch_to: Option<Option<&'static str>> = None;
    ui.horizontal_wrapped(|ui| {
        let is_none = current_type.is_none();
        if chrome::selectable_row(ui, is_none, egui::RichText::new("None").font(font.clone()))
            .clicked()
            && !is_none
        {
            switch_to = Some(None);
        }
        for &(kind, label) in all_types {
            let selected = current_type.as_deref() == Some(kind);
            let display = if current_type.is_none() && suggested_type == Some(kind) {
                format!("{label} *")
            } else {
                label.to_string()
            };
            if chrome::selectable_row(
                ui,
                selected,
                egui::RichText::new(display).font(font.clone()),
            )
            .clicked()
                && !selected
            {
                switch_to = Some(Some(kind));
            }
        }
    });

    if let Some(target) = switch_to {
        cx.secret_picks
            .retain(|k, _| !k.starts_with("credential.env."));
        match target {
            None => {
                cx.draft.with.remove("credential");
            }
            Some(kind) => {
                let mut env = serde_json::Map::new();
                // Seed required env slots so validation hints are immediately clear.
                let seed_slots: &[&str] = match kind {
                    "s3" | "r2" => &["key_id", "secret"],
                    "ftp" => &["username", "password"],
                    "sftp" => &["username"],
                    _ => &[],
                };
                for &slot in seed_slots {
                    env.insert(
                        slot.to_string(),
                        serde_json::Value::String(format!(
                            "{}_{}",
                            kind.to_ascii_uppercase(),
                            slot.to_ascii_uppercase()
                        )),
                    );
                }
                let mut cred = serde_json::Map::new();
                cred.insert(
                    "type".to_string(),
                    serde_json::Value::String(kind.to_string()),
                );
                cred.insert("env".to_string(), serde_json::Value::Object(env));
                cx.draft
                    .with
                    .insert("credential".to_string(), serde_json::Value::Object(cred));
            }
        }
        cx.changed = true;
    }

    if let Some(kind) = cx
        .draft
        .with
        .get("credential")
        .and_then(|c| c.get("type"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
    {
        ui.add_space(spacing::SPACE_1);
        let matching_groups: Vec<GroupCandidate> = cx
            .group_candidates
            .iter()
            .filter(|g| group_fits_store(g, &kind))
            .cloned()
            .collect();
        let active_group_id =
            active_store_credential_id(cx.draft, cx.secret_picks, cx.protocol_bindings);
        let mut clicked_group: Option<GroupCandidate> = None;

        if !matching_groups.is_empty() {
            ui.label(
                egui::RichText::new("Saved credential sets")
                    .font(font.clone())
                    .color(muted),
            );
            let mut draw_groups = |ui: &mut egui::Ui| {
                ui.horizontal_wrapped(|ui| {
                    for group in &matching_groups {
                        let selected = active_group_id.as_deref() == Some(group.id.as_str());
                        if chrome::selectable_row(
                            ui,
                            selected,
                            egui::RichText::new(&group.label).font(font.clone()),
                        )
                        .clicked()
                        {
                            clicked_group = Some(group.clone());
                        }
                    }
                });
            };
            if matching_groups.len() > 6 {
                egui::ScrollArea::vertical()
                    .id_salt(("store-cred-groups", kind.as_str()))
                    .max_height(CHIPS_MAX_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, draw_groups);
            } else {
                draw_groups(ui);
            }
        }
        if let Some(group) = clicked_group {
            apply_store_credential_group(cx.draft, cx.secret_picks, &kind, &group);
            cx.changed = true;
        }

        ui.horizontal_wrapped(|ui| {
            if button(
                ui,
                Button::new(NEW_CREDENTIAL_SET)
                    .weight(Weight::Quiet)
                    .dense(),
            )
            .clicked
            {
                *cx.picker_action = Some(PickerAction::NewSet {
                    template: store_group_template(&kind),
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

        // Non-secret settings for this store kind.
        let settings = store_setting_keys(&kind);
        if !settings.is_empty() {
            ui.add_space(spacing::SPACE_1);
            for &setting in settings {
                let mut text = cx
                    .draft
                    .with
                    .get("credential")
                    .and_then(|c| c.get(setting))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let before = text.clone();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(setting).font(font.clone()).color(muted));
                    egui::TextEdit::singleline(&mut text)
                        .id(field_id(&format!("credential.{setting}")))
                        .font(code_font.clone())
                        .text_color(primary)
                        .hint_text("optional")
                        .desired_width(f32::INFINITY)
                        .show(ui);
                });
                if text != before {
                    if let Some(obj) = cx
                        .draft
                        .with
                        .get_mut("credential")
                        .and_then(serde_json::Value::as_object_mut)
                    {
                        if text.trim().is_empty() {
                            obj.remove(setting);
                        } else {
                            obj.insert(
                                setting.to_string(),
                                serde_json::Value::String(text.trim().to_string()),
                            );
                        }
                    }
                    cx.changed = true;
                }
            }
        }

        // Environment variable slots for this store kind.
        ui.add_space(spacing::SPACE_1);
        for &slot in store_env_slots(&kind) {
            let mut env_text = cx
                .draft
                .with
                .get("credential")
                .and_then(|c| c.get("env"))
                .and_then(|e| e.get(slot))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let before = env_text.clone();
            let pick_key = format!("credential.env.{slot}");
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("env.{slot}"))
                        .font(font.clone())
                        .color(muted),
                );
                egui::TextEdit::singleline(&mut env_text)
                    .id(field_id(&pick_key))
                    .font(code_font.clone())
                    .text_color(primary)
                    .hint_text(format!(
                        "{}_{}",
                        kind.to_ascii_uppercase(),
                        slot.to_ascii_uppercase()
                    ))
                    .desired_width(f32::INFINITY)
                    .show(ui);
            });
            if env_text != before {
                set_store_credential_env_slot(cx.draft, slot, &env_text);
                if cx
                    .secret_picks
                    .get(&pick_key)
                    .is_some_and(|p| p.env_var != env_text.trim())
                {
                    cx.secret_picks.remove(&pick_key);
                }
                cx.changed = true;
            }
            if !env_text.trim().is_empty() {
                draw_env_binding_status(ui, cx, &pick_key, env_text.trim());
            }
        }
    }

    for (path, msg) in &cx.nested_faults {
        let line = match path {
            Some(p) if p != "with.credential" => format!("{p}: {msg}"),
            _ => msg.clone(),
        };
        ui.label(egui::RichText::new(line).font(font.clone()).color(critical));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_env_prefix_produces_valid_uppercase_env_names() {
        assert_eq!(slug_env_prefix("Prod S3", "s3"), "PROD_S3");
        assert_eq!(slug_env_prefix("2026 Archive", "r2"), "R2_2026_ARCHIVE");
        assert_eq!(slug_env_prefix("!!!", "azure"), "AZURE");
    }

    #[test]
    fn apply_store_credential_group_writes_valid_s3_and_azure_credentials() {
        let s3_group = GroupCandidate {
            id: "g-s3".to_string(),
            label: "Team Bucket".to_string(),
            template: GroupTemplate::S3R2,
            slots: vec![
                "key_id".to_string(),
                "secret".to_string(),
                "region".to_string(),
                "endpoint".to_string(),
            ],
        };
        let mut draft = OperatorDraft::empty("opendal_fetch", "opendal_fetch@1");
        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://example-bucket/raw/data.csv"),
        );
        draft
            .with
            .insert("to".to_string(), serde_json::json!("raw/data.csv"));
        let mut picks = BTreeMap::new();
        apply_store_credential_group(&mut draft, &mut picks, "s3", &s3_group);
        assert_eq!(picks.len(), 4);
        assert_eq!(
            picks.get("credential.env.key_id"),
            Some(&SecretPick {
                env_var: "TEAM_BUCKET_KEY_ID".to_string(),
                entry_id: "g-s3".to_string(),
                slot: Some("key_id".to_string()),
            })
        );
        let checked = arc::spec::check_operator_with("opendal_fetch@1", &draft.with_object())
            .expect("opendal_fetch@1 checks");
        assert!(checked.valid, "{:?}", checked.faults);
        assert_eq!(
            active_store_credential_id(&draft, &picks, &BTreeMap::new()).as_deref(),
            Some("g-s3")
        );

        // Azure with connection_string declares connection_string alone so arc does not
        // reject overlapping account_key/endpoint slots.
        let az_group = GroupCandidate {
            id: "g-az".to_string(),
            label: "Corp Blob".to_string(),
            template: GroupTemplate::AzureBlob,
            slots: vec![
                "connection_string".to_string(),
                "account_name".to_string(),
                "account_key".to_string(),
                "endpoint".to_string(),
            ],
        };
        let mut az_draft = OperatorDraft::empty("opendal_put", "opendal_put@1");
        az_draft
            .with
            .insert("from".to_string(), serde_json::json!("build/out.csv"));
        az_draft.with.insert(
            "to".to_string(),
            serde_json::json!("az://container/out.csv"),
        );
        let mut az_picks = BTreeMap::new();
        apply_store_credential_group(&mut az_draft, &mut az_picks, "azure", &az_group);
        assert_eq!(az_picks.len(), 1);
        assert!(az_picks.contains_key("credential.env.connection_string"));
        let checked = arc::spec::check_operator_with("opendal_put@1", &az_draft.with_object())
            .expect("opendal_put@1 checks");
        assert!(checked.valid, "{:?}", checked.faults);
    }

    #[test]
    fn referenced_env_vars_collects_nested_auth_credential_and_header_vars() {
        let mut with = BTreeMap::new();
        with.insert("key_env".to_string(), serde_json::json!("TOP_KEY"));
        with.insert(
            "auth".to_string(),
            serde_json::json!({
                "type": "oauth2_client_credentials",
                "access_token_url": "https://auth.example/token",
                "client_id_env": "OAUTH_ID",
                "client_secret_env": "OAUTH_SECRET"
            }),
        );
        with.insert(
            "credential".to_string(),
            serde_json::json!({
                "type": "s3",
                "env": { "key_id": "S3_KEY", "secret": "S3_SEC" }
            }),
        );
        with.insert(
            "headers_env".to_string(),
            serde_json::json!({
                "X-Api-Key": "PLAIN_KEY",
                "Authorization": { "env": "BEARER_TOK", "prefix": "Bearer " }
            }),
        );
        let vars = referenced_env_vars(&with);
        for expected in [
            "TOP_KEY",
            "OAUTH_ID",
            "OAUTH_SECRET",
            "S3_KEY",
            "S3_SEC",
            "PLAIN_KEY",
            "BEARER_TOK",
        ] {
            assert!(vars.contains(expected), "missing {expected} in {vars:?}");
        }
    }

    #[test]
    fn remote_only_destination_modal_handles_existing_folders_and_file_servers() {
        use std::sync::Arc;

        use crate::destination_picker::{
            DestinationModal, DestinationOptions, StorageLayer, DIRECT_URI_ONLY, SOURCE_TITLE,
        };
        use crate::secrets::{CredentialsVault, MemorySecretStore};
        use crate::storage_browser::{
            StorageCancel, StorageFailure, StorageLister, StorageListing, StorageRequest,
        };

        struct FailIfCalled;
        impl StorageLister for FailIfCalled {
            fn list(
                &self,
                _: &StorageRequest,
                _: &StorageCancel,
            ) -> Result<StorageListing, StorageFailure> {
                panic!("arc storage ls must not be called for file-server or HTTP addresses");
            }
        }

        let opts = DestinationOptions {
            default_ext: "",
            allow_directory: true,
            allow_remote: true,
            inside_only: false,
        };

        // 1. Existing-folder picker opens on Remote, hides Local, accepts bucket root
        // without requiring a subfolder name.
        let mut folder =
            DestinationModal::new(opts, "list_stored_files", true, Arc::new(FailIfCalled))
                .remote_only(true, true, Some(SOURCE_TITLE))
                .holding(
                    "s3://example-bucket/raw/",
                    Some("g1".into()),
                    StorageLayer::Local,
                );
        assert_eq!(folder.layer(), StorageLayer::Remote);
        assert_eq!(folder.title(), SOURCE_TITLE);
        let chosen = folder.destination(None).expect("existing folder resolves");
        assert_eq!(chosen.path, "s3://example-bucket/raw/");
        assert_eq!(chosen.credential.as_deref(), Some("g1"));
        // Trying to switch to Local is ignored on remote-only modal.
        folder.show_layer(StorageLayer::Local);
        assert_eq!(folder.layer(), StorageLayer::Remote);

        // 2. Holding an sftp:// or ftp:// URI keeps it on the Remote layer and skips
        // `arc storage ls` when Browse is invoked.
        let mut sftp = DestinationModal::new(opts, "send", false, Arc::new(FailIfCalled))
            .remote_only(true, false, None)
            .holding(
                "sftp://files.example/out/report.csv",
                Some("ignored".into()),
                StorageLayer::Remote,
            );
        let chosen = sftp.destination(None).expect("sftp file resolves");
        assert_eq!(chosen.path, "sftp://files.example/out/report.csv");
        assert_eq!(chosen.credential, None);
        let vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
        let ctx = egui::Context::default();
        sftp.browse_remote(&vault, &ctx);
        assert_eq!(sftp.failure(), Some((DIRECT_URI_ONLY, "")));
    }

    #[test]
    fn making_operator_sync_vault_retains_group_picks_and_reads_zero_keychain_values() {
        use std::sync::Arc;

        use crate::operator_form::{MakingOperator, OperatorFormInit, OperatorFormMode};
        use crate::secrets::{CredentialsVault, MemorySecretStore};

        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::in_memory(store.clone());
        let slots = [
            ("key_id".to_string(), "AKIA_TEST".to_string()),
            ("secret".to_string(), "SECRET_TEST".to_string()),
        ]
        .into_iter()
        .collect();
        let entry = vault
            .add_group("Prod S3", GroupTemplate::S3R2, &slots)
            .expect("add group");
        store.reset_get_count();

        let desc = crate::operation::OperatorDescription {
            long_name: "opendal_fetch".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Fetch from a store or file server".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        };
        let mut draft = OperatorDraft::empty("opendal_fetch", "opendal_fetch@1");
        draft.step_name = "fetch_items".to_string();
        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://bucket/raw/items.csv"),
        );
        draft
            .with
            .insert("to".to_string(), serde_json::json!("raw/items.csv"));
        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: None,
            description: desc,
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: Vec::new(),
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        });

        making.take_remote_destination(
            "from",
            &crate::destination_picker::ChosenDestination {
                path: "s3://bucket/raw/items.csv".to_string(),
                credential: Some(entry.id.clone()),
            },
            &vault,
        );
        making.sync_vault(&vault, None);
        assert_eq!(
            store.get_count(),
            0,
            "sync_vault and take_remote_destination must never read Keychain values"
        );
        assert_eq!(making.group_candidates.len(), 1);
        assert_eq!(making.secret_picks.len(), 2);

        let step = making.to_operator_step().expect("valid opendal_fetch step");
        assert_eq!(step.secret_picks.len(), 2);
        assert_eq!(
            step.secret_picks.get("credential.env.key_id"),
            Some(&SecretPick {
                env_var: "PROD_S3_KEY_ID".to_string(),
                entry_id: entry.id.clone(),
                slot: Some("key_id".to_string()),
            })
        );
    }

    #[test]
    fn headers_env_buffer_preserves_blank_and_duplicate_rows_with_fault() {
        let mut draft = OperatorDraft::empty("http_fetch", "http_fetch@1");
        let mut parse_errors = BTreeMap::new();
        let mut secret_picks = BTreeMap::new();
        let pick_one = SecretPick {
            env_var: "KEY_ONE".to_string(),
            entry_id: "entry-1".to_string(),
            slot: None,
        };
        let mut rows = vec![
            HeaderEnvRow {
                id: 1,
                header: String::new(),
                env: "API_TOKEN".to_string(),
                prefix: "Bearer ".to_string(),
                suffix: None,
                pending_pick: Some(SecretPick {
                    env_var: "API_TOKEN".to_string(),
                    entry_id: "entry-auth".to_string(),
                    slot: None,
                }),
            },
            HeaderEnvRow {
                id: 2,
                header: "X-Key".to_string(),
                env: "KEY_ONE".to_string(),
                prefix: String::new(),
                suffix: None,
                pending_pick: Some(pick_one.clone()),
            },
        ];
        sync_headers_env_rows(&mut draft, &mut parse_errors, &mut secret_picks, &rows);
        assert!(parse_errors.contains_key("with.headers_env"));
        assert_eq!(
            draft
                .with
                .get("headers_env")
                .and_then(|h| h.get("X-Key"))
                .and_then(serde_json::Value::as_str),
            Some("KEY_ONE")
        );
        assert_eq!(secret_picks.get("headers_env.X-Key"), Some(&pick_one));

        // Retyping the blank header name restores its own staged Keychain binding and writes its object form.
        rows[0].header = "Authorization".to_string();
        sync_headers_env_rows(&mut draft, &mut parse_errors, &mut secret_picks, &rows);
        assert!(!parse_errors.contains_key("with.headers_env"));
        assert_eq!(
            draft
                .with
                .get("headers_env")
                .and_then(|h| h.get("Authorization")),
            Some(&serde_json::json!({ "env": "API_TOKEN", "prefix": "Bearer " }))
        );
        assert!(secret_picks.contains_key("headers_env.Authorization"));
        assert_eq!(secret_picks.get("headers_env.X-Key"), Some(&pick_one));

        // A duplicate row flags a fault; editing or removing the duplicate preserves row 1's pick.
        let mut dup_rows = vec![
            HeaderEnvRow {
                id: 1,
                header: "X-Key".to_string(),
                env: "KEY_ONE".to_string(),
                prefix: String::new(),
                suffix: None,
                pending_pick: Some(pick_one.clone()),
            },
            HeaderEnvRow {
                id: 2,
                header: "x-key".to_string(),
                env: "KEY_TWO".to_string(),
                prefix: String::new(),
                suffix: None,
                pending_pick: None,
            },
        ];
        sync_headers_env_rows(&mut draft, &mut parse_errors, &mut secret_picks, &dup_rows);
        assert!(parse_errors
            .get("with.headers_env")
            .is_some_and(|m| m.contains("Duplicate")));
        assert_eq!(secret_picks.get("headers_env.X-Key"), Some(&pick_one));

        dup_rows.remove(1);
        sync_headers_env_rows(&mut draft, &mut parse_errors, &mut secret_picks, &dup_rows);
        assert!(!parse_errors.contains_key("with.headers_env"));
        assert_eq!(secret_picks.get("headers_env.X-Key"), Some(&pick_one));

        assert_eq!(default_env_for_header("Authorization"), "API_TOKEN");
        assert_eq!(default_env_for_header("X-Api-Key-2"), "API_KEY");

        // Lowest free X-Api-Key-N is picked when a gap exists after deletion.
        let gap_rows = vec![
            HeaderEnvRow {
                id: 1,
                header: "Authorization".to_string(),
                env: "API_TOKEN".to_string(),
                prefix: String::new(),
                suffix: None,
                pending_pick: None,
            },
            HeaderEnvRow {
                id: 3,
                header: "X-Api-Key-3".to_string(),
                env: "API_KEY".to_string(),
                prefix: String::new(),
                suffix: None,
                pending_pick: None,
            },
        ];
        assert_eq!(next_secret_header_name(&gap_rows), "X-Api-Key-2");
    }

    #[test]
    fn non_file_server_modal_rejects_http_browse_without_calling_lister() {
        use crate::destination_picker::{DestinationModal, DestinationOptions};
        use crate::secrets::{CredentialsVault, MemorySecretStore};
        use crate::storage_browser::{
            StorageCancel, StorageFailure, StorageLister, StorageListing, StorageRequest,
        };
        use std::sync::Arc;

        struct PanicLister;
        impl StorageLister for PanicLister {
            fn list(
                &self,
                _request: &StorageRequest,
                _cancel: &StorageCancel,
            ) -> Result<StorageListing, StorageFailure> {
                panic!("lister must not be invoked for unsupported scheme");
            }
        }

        let store = Arc::new(MemorySecretStore::new());
        let vault = CredentialsVault::in_memory(store.clone());
        let ctx = egui::Context::default();
        let mut modal = DestinationModal::new(
            DestinationOptions {
                default_ext: "csv",
                allow_directory: false,
                allow_remote: true,
                inside_only: false,
            },
            "orders",
            false,
            Arc::new(PanicLister),
        );
        modal.set_remote("https://example.com/exports/", "orders.csv");
        modal.browse_remote(&vault, &ctx);
        assert!(
            modal
                .failure()
                .is_some_and(|(said, _)| said.contains("s3://")),
            "expected supported-schemes refusal, got {:?}",
            modal.failure()
        );
        assert_eq!(store.get_count(), 0);
    }

    #[test]
    fn set_store_credential_env_slot_creates_missing_env_map() {
        let mut draft = OperatorDraft::empty("opendal_fetch", "opendal_fetch@1");
        draft.with.insert(
            "credential".to_string(),
            serde_json::json!({ "type": "s3", "region": "ap-southeast-2" }),
        );
        set_store_credential_env_slot(&mut draft, "key_id", "MY_S3_KEY");
        assert_eq!(
            draft
                .with
                .get("credential")
                .and_then(|c| c.get("env"))
                .and_then(|e| e.get("key_id"))
                .and_then(serde_json::Value::as_str),
            Some("MY_S3_KEY")
        );
        assert_eq!(
            draft
                .with
                .get("credential")
                .and_then(|c| c.get("region"))
                .and_then(serde_json::Value::as_str),
            Some("ap-southeast-2")
        );
    }

    #[test]
    fn take_remote_destination_clears_stale_credentials_and_refreshes_step_name() {
        use crate::operator_form::{MakingOperator, OperatorFormInit, OperatorFormMode};
        use crate::secrets::{CredentialsVault, MemorySecretStore};
        use std::sync::Arc;

        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::in_memory(store.clone());
        let entry = vault
            .add_group(
                "Prod S3",
                GroupTemplate::S3R2,
                &BTreeMap::from([
                    ("key_id".to_string(), "AKIA".to_string()),
                    ("secret".to_string(), "SEC".to_string()),
                ]),
            )
            .expect("add group");
        store.reset_get_count();

        let slot = crate::operator_ui::opendal_fetch::slot().expect("opendal_fetch slot");
        let desc = crate::operation::OperatorDescription {
            long_name: "opendal_fetch".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Fetch from a store or file server".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "credential": { "type": "object" }
                },
                "required": ["from", "to"]
            }),
            wraps: Vec::new(),
        };
        let mut draft = OperatorDraft::empty("opendal_fetch", "opendal_fetch@1");
        draft.step_name = "fetch_store".to_string();
        draft
            .with
            .insert("to".to_string(), serde_json::json!("raw/fetched"));

        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: Some(slot),
            description: desc,
            draft,
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: Vec::new(),
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        });

        making.take_remote_destination(
            "from",
            &crate::destination_picker::ChosenDestination {
                path: "s3://bucket/raw/orders.parquet".to_string(),
                credential: Some(entry.id.clone()),
            },
            &vault,
        );
        assert_eq!(making.draft.step_name, "fetch_orders");
        assert!(making.draft.with.contains_key("credential"));
        assert_eq!(making.secret_picks.len(), 2);

        // Choosing "No saved credentials" clears the previous credential block and picks.
        making.take_remote_destination(
            "from",
            &crate::destination_picker::ChosenDestination {
                path: "s3://bucket/raw/prices.parquet".to_string(),
                credential: None,
            },
            &vault,
        );
        assert_eq!(making.draft.step_name, "fetch_prices");
        assert!(!making.draft.with.contains_key("credential"));
        assert!(making.secret_picks.is_empty());
        assert_eq!(store.get_count(), 0);
    }

    #[test]
    fn sync_vault_prunes_deleted_credentials_from_headers_env_rows() {
        use crate::operator_form::{MakingOperator, OperatorFormInit, OperatorFormMode};
        use crate::secrets::{CredentialsVault, MemorySecretStore};
        use std::sync::Arc;

        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::in_memory(store.clone());
        let entry = vault
            .add_single("Temp Token", Some("API_TOKEN".to_string()), "secret-val")
            .expect("add single secret");
        let desc = crate::operation::OperatorDescription {
            long_name: "http_fetch".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Fetch a file over HTTP".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        };
        let mut making = MakingOperator::new(OperatorFormInit {
            mode: OperatorFormMode::Create,
            slot: None,
            description: desc,
            draft: OperatorDraft::empty("http_fetch", "http_fetch@1"),
            corrects: None,
            original_description: None,
            protocol_dir: None,
            tables: Vec::new(),
            columns: Vec::new(),
            assets: Vec::new(),
            existing_step_names: Vec::new(),
        });
        let pick = SecretPick {
            env_var: "API_TOKEN".to_string(),
            entry_id: entry.id.clone(),
            slot: None,
        };
        making.headers_env_rows = Some(vec![HeaderEnvRow {
            id: 1,
            header: "Authorization".to_string(),
            env: "API_TOKEN".to_string(),
            prefix: "Bearer ".to_string(),
            suffix: None,
            pending_pick: Some(pick.clone()),
        }]);
        making
            .secret_picks
            .insert("headers_env.Authorization".to_string(), pick);

        // Deleting the credential and syncing prunes both `secret_picks` and `headers_env_rows`.
        vault.delete(&entry.id).expect("delete secret");
        making.sync_vault(&vault, None);
        assert!(making.secret_picks.is_empty());
        let rows = making.headers_env_rows.as_ref().expect("rows kept");
        assert!(rows[0].pending_pick.is_none());

        // Subsequent edits in `headers_env` must not resurrect the deleted `entry_id`.
        sync_headers_env_rows(
            &mut making.draft,
            &mut making.parse_errors,
            &mut making.secret_picks,
            rows,
        );
        assert!(making.secret_picks.is_empty());
    }

    #[test]
    fn remote_only_modal_hides_cloud_credentials_on_direct_uri_and_switches_back_to_s3() {
        use crate::destination_picker::{
            DestinationModal, DestinationOptions, StorageLayer, SOURCE_TITLE,
        };
        use crate::secrets::{CredentialsVault, MemorySecretStore};
        use crate::storage_browser::{
            StorageCancel, StorageFailure, StorageLister, StorageListing, StorageRequest,
        };
        use std::sync::Arc;

        struct NoopLister;
        impl StorageLister for NoopLister {
            fn list(
                &self,
                _request: &StorageRequest,
                _cancel: &StorageCancel,
            ) -> Result<StorageListing, StorageFailure> {
                Ok(StorageListing {
                    uri: String::new(),
                    entries: Vec::new(),
                    truncated: false,
                    next_cursor: None,
                })
            }
        }

        fn collect(shape: &egui::epaint::Shape, out: &mut Vec<(egui::Pos2, String)>) {
            match shape {
                egui::epaint::Shape::Text(t) => out.push((t.pos, t.galley.text().to_string())),
                egui::epaint::Shape::Vec(v) => {
                    for s in v {
                        collect(s, out);
                    }
                }
                _ => {}
            }
        }

        let vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
        let mut modal = DestinationModal::new(
            DestinationOptions {
                default_ext: "",
                allow_directory: false,
                allow_remote: true,
                inside_only: false,
            },
            "file",
            false,
            Arc::new(NoopLister),
        )
        .remote_only(true, false, Some(SOURCE_TITLE))
        .holding("sftp://files.example/raw/a.csv", None, StorageLayer::Remote);

        let ctx = egui::Context::default();
        let draw_frame = |modal: &mut DestinationModal, events: Vec<egui::Event>| {
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 640.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = modal.show(ui, &vault, None);
                    });
                },
            );
            let mut texts = Vec::new();
            for c in &out.shapes {
                collect(&c.shape, &mut texts);
            }
            texts
        };

        let texts = draw_frame(&mut modal, Vec::new());
        assert!(
            !texts.iter().any(|(_, t)| t == "Credentials"),
            "object-store Credentials section must be hidden on sftp:// direct URI: {texts:?}"
        );

        let s3_pos = texts
            .iter()
            .find(|(_, t)| t == "Amazon S3")
            .map(|(p, _)| *p + egui::vec2(12.0, 6.0))
            .expect("Amazon S3 tab drawn");
        let click_events = vec![
            egui::Event::PointerMoved(s3_pos),
            egui::Event::PointerButton {
                pos: s3_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            },
            egui::Event::PointerButton {
                pos: s3_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            },
        ];
        let _ = draw_frame(&mut modal, click_events);
        let after = draw_frame(&mut modal, Vec::new());
        assert!(
            after.iter().any(|(_, t)| t == "Credentials"),
            "clicking Amazon S3 must switch back from sftp:// and restore Credentials: {after:?}"
        );
        let chosen = modal
            .destination(None)
            .expect("switched S3 destination valid");
        assert!(
            chosen.path.starts_with("s3://"),
            "expected s3:// after clicking Amazon S3 tab, got {:?}",
            chosen.path
        );
    }
}

//! Declarative window slot for `dlt@1`: pages a REST or application API
//! resource with `dlt` and writes sorted JSON Lines inside the Protocol folder,
//! with a structured `auth` picker binding credentials from macOS Keychain.

use std::collections::BTreeMap;

use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};
use meridian_egui::{button, Button, Weight};

use crate::destination_picker;
use crate::operator_form::field_id;
use crate::protocol::{mono_font, ui_font};
use crate::secrets::GroupTemplate;
use crate::secrets_picker::{PickerAction, SecretPick, MANAGE_CREDENTIALS};

use super::web_creds::{
    draw_env_binding_status, draw_single_secret_chips, slug_env_prefix, NEW_CREDENTIAL_SET,
};
use super::{
    file_stem_slug, slug_step_name, GroupCandidate, OperatorBegin, OperatorDraft, OperatorFieldCx,
    OperatorStart, OperatorUi, Stage,
};

/// Default JSON Lines destination inside the Protocol folder.
pub const DEFAULT_OUT: &str = "raw/api_records.jsonl";

const AUTH_MODES: &[(&str, &str)] = &[
    ("bearer", "Bearer"),
    ("api_key", "API key"),
    ("http_basic", "HTTP Basic"),
    ("oauth2_client_credentials", "OAuth2"),
];

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "out".to_string(),
        serde_json::Value::String(DEFAULT_OUT.to_string()),
    )])
}

fn step_name(draft: &OperatorDraft) -> String {
    let resource_name = draft
        .with
        .get("source")
        .and_then(|s| s.get("resources"))
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|r| r.get("name"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty());
    if let Some(name) = resource_name {
        return slug_step_name(&format!("fetch_{name}"));
    }
    draft
        .with
        .get("out")
        .and_then(serde_json::Value::as_str)
        .filter(|s| *s != DEFAULT_OUT)
        .and_then(file_stem_slug)
        .map_or_else(
            || "fetch_api".to_string(),
            |stem| slug_step_name(&format!("fetch_{stem}")),
        )
}

/// Switch `dlt`'s `with.auth` mode cleanly, dropping stale `auth.*` secret picks.
pub fn set_auth_mode(
    draft: &mut OperatorDraft,
    secret_picks: &mut BTreeMap<String, SecretPick>,
    mode: Option<&str>,
) {
    secret_picks.retain(|k, _| !k.starts_with("auth."));
    match mode {
        None => {
            draft.with.remove("auth");
        }
        Some("bearer") => {
            draft.with.insert(
                "auth".to_string(),
                serde_json::json!({
                    "type": "bearer",
                    "token_env": "API_TOKEN"
                }),
            );
        }
        Some("api_key") => {
            draft.with.insert(
                "auth".to_string(),
                serde_json::json!({
                    "type": "api_key",
                    "api_key_env": "API_KEY",
                    "name": "X-API-Key",
                    "location": "header"
                }),
            );
        }
        Some("http_basic") => {
            draft.with.insert(
                "auth".to_string(),
                serde_json::json!({
                    "type": "http_basic",
                    "username_env": "API_USERNAME",
                    "password_env": "API_PASSWORD"
                }),
            );
        }
        Some("oauth2_client_credentials") => {
            draft.with.insert(
                "auth".to_string(),
                serde_json::json!({
                    "type": "oauth2_client_credentials",
                    "access_token_url": "",
                    "client_id_env": "OAUTH_CLIENT_ID",
                    "client_secret_env": "OAUTH_CLIENT_SECRET"
                }),
            );
        }
        Some(_) => {}
    }
}

/// Bind a saved grouped credential set to `dlt`'s `http_basic` or
/// `oauth2_client_credentials` auth fields, deriving clean uppercase env-var
/// names and staging explicit per-slot bindings.
pub fn apply_auth_group(
    draft: &mut OperatorDraft,
    secret_picks: &mut BTreeMap<String, SecretPick>,
    auth_type: &str,
    group: &GroupCandidate,
) {
    let prefix = slug_env_prefix(&group.label, "api");
    secret_picks.retain(|k, _| !k.starts_with("auth."));
    match auth_type {
        "http_basic" => {
            let user_env = format!("{prefix}_USERNAME");
            let pass_env = format!("{prefix}_PASSWORD");
            draft.with.insert(
                "auth".to_string(),
                serde_json::json!({
                    "type": "http_basic",
                    "username_env": user_env,
                    "password_env": pass_env,
                }),
            );
            secret_picks.insert(
                "auth.username_env".to_string(),
                SecretPick {
                    env_var: user_env,
                    entry_id: group.id.clone(),
                    slot: Some("username".to_string()),
                },
            );
            secret_picks.insert(
                "auth.password_env".to_string(),
                SecretPick {
                    env_var: pass_env,
                    entry_id: group.id.clone(),
                    slot: Some("password".to_string()),
                },
            );
        }
        "oauth2_client_credentials" => {
            let id_env = format!("{prefix}_CLIENT_ID");
            let sec_env = format!("{prefix}_CLIENT_SECRET");
            let existing_url = draft
                .with
                .get("auth")
                .and_then(|a| a.get("access_token_url"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let existing_scope = draft
                .with
                .get("auth")
                .and_then(|a| a.get("scope"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let mut obj = serde_json::Map::new();
            obj.insert(
                "type".to_string(),
                serde_json::Value::String("oauth2_client_credentials".to_string()),
            );
            obj.insert(
                "access_token_url".to_string(),
                serde_json::Value::String(existing_url),
            );
            obj.insert(
                "client_id_env".to_string(),
                serde_json::Value::String(id_env.clone()),
            );
            obj.insert(
                "client_secret_env".to_string(),
                serde_json::Value::String(sec_env.clone()),
            );
            if let Some(scope) = existing_scope.filter(|s| !s.trim().is_empty()) {
                obj.insert("scope".to_string(), serde_json::Value::String(scope));
            }
            draft
                .with
                .insert("auth".to_string(), serde_json::Value::Object(obj));
            secret_picks.insert(
                "auth.client_id_env".to_string(),
                SecretPick {
                    env_var: id_env,
                    entry_id: group.id.clone(),
                    slot: Some("client_id".to_string()),
                },
            );
            secret_picks.insert(
                "auth.client_secret_env".to_string(),
                SecretPick {
                    env_var: sec_env,
                    entry_id: group.id.clone(),
                    slot: Some("client_secret".to_string()),
                },
            );
        }
        _ => {}
    }
}

fn auth_str(draft: &OperatorDraft, key: &str) -> String {
    draft
        .with
        .get("auth")
        .and_then(|a| a.get(key))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn set_auth_str(draft: &mut OperatorDraft, key: &str, value: &str, remove_if_empty: bool) {
    if let Some(obj) = draft
        .with
        .get_mut("auth")
        .and_then(serde_json::Value::as_object_mut)
    {
        if remove_if_empty && value.trim().is_empty() {
            obj.remove(key);
        } else {
            obj.insert(
                key.to_string(),
                serde_json::Value::String(value.to_string()),
            );
        }
    }
}

fn draw_auth_env_input(
    ui: &mut egui::Ui,
    cx: &mut OperatorFieldCx<'_>,
    key: &str,
    hint: &str,
    default_env: &str,
    show_single_chips: bool,
) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let code_font = mono_font();
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);

    let pick_key = format!("auth.{key}");
    let mut text = auth_str(cx.draft, key);
    let before = text.clone();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(key).font(font.clone()).color(muted));
        egui::TextEdit::singleline(&mut text)
            .id(field_id(&pick_key))
            .font(code_font)
            .text_color(primary)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .show(ui);
    });
    if text != before {
        set_auth_str(cx.draft, key, text.trim(), false);
        if cx
            .secret_picks
            .get(&pick_key)
            .is_some_and(|p| p.env_var != text.trim())
        {
            cx.secret_picks.remove(&pick_key);
        }
        cx.changed = true;
    }
    let current_env = auth_str(cx.draft, key);
    draw_env_binding_status(ui, cx, &pick_key, &current_env);
    if show_single_chips {
        let (chosen, action) = draw_single_secret_chips(
            ui,
            cx,
            &format!("dlt-auth-chips-{key}"),
            &pick_key,
            &current_env,
            default_env,
        );
        if let Some((env_var, entry_id)) = chosen {
            set_auth_str(cx.draft, key, &env_var, false);
            cx.secret_picks.insert(
                pick_key,
                SecretPick {
                    env_var,
                    entry_id,
                    slot: None,
                },
            );
            cx.changed = true;
        }
        if let Some(action) = action {
            *cx.picker_action = Some(action);
        }
    }
}

fn draw_auth_group_picker(
    ui: &mut egui::Ui,
    cx: &mut OperatorFieldCx<'_>,
    auth_type: &str,
    template: GroupTemplate,
    req_slots: (&str, &str),
) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let muted = chrome::colour(sem.text.muted);

    let groups: Vec<GroupCandidate> = cx
        .group_candidates
        .iter()
        .filter(|g| {
            (g.template == template || g.template == GroupTemplate::Custom)
                && g.slots.iter().any(|s| s == req_slots.0)
                && g.slots.iter().any(|s| s == req_slots.1)
        })
        .cloned()
        .collect();
    let resolve_slot = |slot_name: &str| -> Option<&str> {
        let field = format!("{slot_name}_env");
        let env_var = cx
            .draft
            .with
            .get("auth")
            .and_then(|a| a.get(&field))
            .and_then(serde_json::Value::as_str)?;
        if env_var.trim().is_empty() {
            return None;
        }
        let pick_key = format!("auth.{field}");
        cx.secret_picks
            .get(&pick_key)
            .filter(|p| p.env_var == env_var)
            .map(|p| p.entry_id.as_str())
            .or_else(|| cx.protocol_bindings.get(env_var).map(|(id, _)| id.as_str()))
    };
    let active_id = match (resolve_slot(req_slots.0), resolve_slot(req_slots.1)) {
        (Some(a), Some(b)) if a == b => Some(a),
        _ => None,
    };
    let mut clicked: Option<GroupCandidate> = None;

    if !groups.is_empty() {
        ui.label(
            egui::RichText::new("Saved credential sets")
                .font(font.clone())
                .color(muted),
        );
        let mut draw_groups = |ui: &mut egui::Ui| {
            ui.horizontal_wrapped(|ui| {
                for group in &groups {
                    let selected = active_id == Some(group.id.as_str());
                    if chrome::selectable_row(
                        ui,
                        selected,
                        egui::RichText::new(&group.label).font(font.clone()),
                    )
                    .clicked()
                    {
                        clicked = Some(group.clone());
                    }
                }
            });
        };
        if groups.len() > 6 {
            egui::ScrollArea::vertical()
                .id_salt(("dlt-auth-groups", auth_type))
                .max_height(super::web_creds::CHIPS_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, draw_groups);
        } else {
            draw_groups(ui);
        }
    }
    if let Some(group) = clicked {
        apply_auth_group(cx.draft, cx.secret_picks, auth_type, &group);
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
            *cx.picker_action = Some(PickerAction::NewSet { template });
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
}

fn draw_auth_widget(cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let code_font = mono_font();
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);

    ui.label(
        egui::RichText::new("Authentication (auth)")
            .font(font.clone())
            .color(primary),
    );
    ui.label(
        egui::RichText::new(
            "Bind a saved Keychain secret or credential set; secret values never enter arcform.yaml.",
        )
        .font(font.clone())
        .color(muted),
    );

    let current_mode = cx
        .draft
        .with
        .get("auth")
        .and_then(|a| a.get("type"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);

    let mut switch_to: Option<Option<&'static str>> = None;
    ui.horizontal_wrapped(|ui| {
        let is_none = current_mode.is_none();
        if chrome::selectable_row(ui, is_none, egui::RichText::new("None").font(font.clone()))
            .clicked()
            && !is_none
        {
            switch_to = Some(None);
        }
        for &(mode, label) in AUTH_MODES {
            let selected = current_mode.as_deref() == Some(mode);
            if chrome::selectable_row(ui, selected, egui::RichText::new(label).font(font.clone()))
                .clicked()
                && !selected
            {
                switch_to = Some(Some(mode));
            }
        }
    });
    if let Some(next) = switch_to {
        set_auth_mode(cx.draft, cx.secret_picks, next);
        cx.changed = true;
    }

    let mode_now = cx
        .draft
        .with
        .get("auth")
        .and_then(|a| a.get("type"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);

    match mode_now.as_deref() {
        Some("bearer") => {
            ui.add_space(spacing::SPACE_1);
            draw_auth_env_input(ui, cx, "token_env", "API_TOKEN", "API_TOKEN", true);
        }
        Some("api_key") => {
            ui.add_space(spacing::SPACE_1);
            let mut header_name = auth_str(cx.draft, "name");
            let before = header_name.clone();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("name").font(font.clone()).color(muted));
                egui::TextEdit::singleline(&mut header_name)
                    .id(field_id("auth.name"))
                    .font(code_font.clone())
                    .text_color(primary)
                    .hint_text("X-API-Key")
                    .desired_width(f32::INFINITY)
                    .show(ui);
            });
            if header_name != before {
                set_auth_str(cx.draft, "name", header_name.trim(), false);
                cx.changed = true;
            }
            let loc = auth_str(cx.draft, "location");
            let loc = if loc.is_empty() {
                "header"
            } else {
                loc.as_str()
            };
            let mut next_loc: Option<&str> = None;
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("location")
                        .font(font.clone())
                        .color(muted),
                );
                for choice in ["header", "query"] {
                    if chrome::selectable_row(
                        ui,
                        loc == choice,
                        egui::RichText::new(choice).font(font.clone()),
                    )
                    .clicked()
                        && loc != choice
                    {
                        next_loc = Some(choice);
                    }
                }
            });
            if let Some(choice) = next_loc {
                set_auth_str(cx.draft, "location", choice, false);
                cx.changed = true;
            }
            draw_auth_env_input(ui, cx, "api_key_env", "API_KEY", "API_KEY", true);
        }
        Some("http_basic") => {
            ui.add_space(spacing::SPACE_1);
            draw_auth_group_picker(
                ui,
                cx,
                "http_basic",
                GroupTemplate::HttpBasic,
                ("username", "password"),
            );
            draw_auth_env_input(
                ui,
                cx,
                "username_env",
                "API_USERNAME",
                "API_USERNAME",
                false,
            );
            draw_auth_env_input(
                ui,
                cx,
                "password_env",
                "API_PASSWORD",
                "API_PASSWORD",
                false,
            );
        }
        Some("oauth2_client_credentials") => {
            ui.add_space(spacing::SPACE_1);
            let mut token_url = auth_str(cx.draft, "access_token_url");
            let before_url = token_url.clone();
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("access_token_url")
                        .font(font.clone())
                        .color(muted),
                );
                egui::TextEdit::singleline(&mut token_url)
                    .id(field_id("auth.access_token_url"))
                    .font(code_font.clone())
                    .text_color(primary)
                    .hint_text("https://auth.example.org/oauth/token")
                    .desired_width(f32::INFINITY)
                    .show(ui);
            });
            if token_url != before_url {
                set_auth_str(cx.draft, "access_token_url", token_url.trim(), false);
                cx.changed = true;
            }
            let mut scope = auth_str(cx.draft, "scope");
            let before_scope = scope.clone();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("scope").font(font.clone()).color(muted));
                egui::TextEdit::singleline(&mut scope)
                    .id(field_id("auth.scope"))
                    .font(code_font)
                    .text_color(primary)
                    .hint_text("optional (e.g. read:records)")
                    .desired_width(f32::INFINITY)
                    .show(ui);
            });
            if scope != before_scope {
                set_auth_str(cx.draft, "scope", &scope, true);
                cx.changed = true;
            }
            draw_auth_group_picker(
                ui,
                cx,
                "oauth2_client_credentials",
                GroupTemplate::OAuth2ClientCredentials,
                ("client_id", "client_secret"),
            );
            draw_auth_env_input(
                ui,
                cx,
                "client_id_env",
                "OAUTH_CLIENT_ID",
                "OAUTH_CLIENT_ID",
                false,
            );
            draw_auth_env_input(
                ui,
                cx,
                "client_secret_env",
                "OAUTH_CLIENT_SECRET",
                "OAUTH_CLIENT_SECRET",
                false,
            );
        }
        _ => {}
    }

    for (path, msg) in &cx.nested_faults {
        let line = match path {
            Some(p) if p != "with.auth" => format!("{p}: {msg}"),
            _ => msg.clone(),
        };
        ui.label(egui::RichText::new(line).font(font.clone()).color(critical));
    }
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "out" => destination_picker::operator_field("out", cx, ui, "jsonl", false),
        "auth" => {
            draw_auth_widget(cx, ui);
            true
        }
        _ => false,
    }
}

/// The `dlt@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "dlt",
    op_ref: "dlt@1",
    verb: "op-dlt",
    stage: Stage::Connect,
    icon: "braces",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    check: None,
    full_edition: true,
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

    fn sample_source() -> serde_json::Value {
        serde_json::json!({
            "client": { "base_url": "https://api.example.org/v1/" },
            "resources": [{
                "name": "orders",
                "endpoint": { "path": "orders", "data_selector": "data" }
            }]
        })
    }

    #[test]
    fn all_four_auth_modes_pass_arcs_check_and_stage_group_bindings() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft.with.insert("source".to_string(), sample_source());
        draft
            .with
            .insert("out".to_string(), serde_json::json!(DEFAULT_OUT));
        assert_eq!(step_name(&draft), "fetch_orders");

        let mut picks = BTreeMap::new();
        for mode in ["bearer", "api_key", "http_basic"] {
            set_auth_mode(&mut draft, &mut picks, Some(mode));
            let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
                .expect("dlt checks");
            assert!(checked.valid, "{mode}: {:?}", checked.faults);
        }

        // OAuth2 group pick populates env vars and stages both slot bindings.
        let oauth_group = GroupCandidate {
            id: "g-oauth".to_string(),
            label: "CRM OAuth".to_string(),
            template: GroupTemplate::OAuth2ClientCredentials,
            slots: vec!["client_id".to_string(), "client_secret".to_string()],
        };
        set_auth_mode(&mut draft, &mut picks, Some("oauth2_client_credentials"));
        set_auth_str(
            &mut draft,
            "access_token_url",
            "https://auth.example.org/token",
            false,
        );
        apply_auth_group(
            &mut draft,
            &mut picks,
            "oauth2_client_credentials",
            &oauth_group,
        );
        assert_eq!(picks.len(), 2);
        assert_eq!(
            picks.get("auth.client_id_env"),
            Some(&SecretPick {
                env_var: "CRM_OAUTH_CLIENT_ID".to_string(),
                entry_id: "g-oauth".to_string(),
                slot: Some("client_id".to_string()),
            })
        );
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("dlt oauth2 checks");
        assert!(checked.valid, "{:?}", checked.faults);
        let vars = super::super::web_creds::referenced_env_vars(&draft.with);
        assert!(vars.contains("CRM_OAUTH_CLIENT_ID"));
        assert!(vars.contains("CRM_OAUTH_CLIENT_SECRET"));
    }
}

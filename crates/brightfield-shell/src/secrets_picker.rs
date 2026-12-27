//! **Picking a secret inside an operation's form.** [`SecretPicker`] picks one saved secret for a
//! single environment-variable slot (an API key, a header's token); [`CredentialGroupPicker`]
//! picks one saved credential set for several slots at once (an R2 bucket's key id, secret and
//! account). Either offers **New secret…** and **Manage credentials…**, which the form's host
//! answers by opening the Credentials sheet.
//!
//! A pick is kept by [`record_picks`]: the form's edits, which write the logical
//! environment-variable names into `arcform.yaml`, go through `arc`'s history-keeping spec write,
//! and each name is then bound explicitly to the picked credential for this Protocol in
//! `credentials.json`, without reading or writing a secret value
//! (`secret_picker_writes_env_var_name_to_yaml_and_records_explicit_binding`).

use std::path::Path;

use brightfield_workbench::chrome;
use meridian_design::semantic;
use meridian_egui::{button, Button, Weight};

use crate::secrets::{is_valid_env_var_name, CredentialKind, CredentialsVault, GroupTemplate};

/// The picker's action that starts a new saved secret.
pub const NEW_SECRET: &str = "New secret\u{2026}";

/// The picker's action that opens the Credentials sheet.
pub const MANAGE_CREDENTIALS: &str = "Manage credentials\u{2026}";

/// One environment variable bound to a saved credential by a pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretPick {
    /// The logical name written into `arcform.yaml`.
    pub env_var: String,
    pub entry_id: String,
    /// The slot of a credential set, or `None` for a single secret.
    pub slot: Option<String>,
}

/// What a picker asks its host for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerAction {
    /// Keep these picks ([`record_picks`]).
    Picked(Vec<SecretPick>),
    /// Start a new saved secret for `env_var` (the Credentials sheet's Add secret).
    NewSecret { env_var: String },
    /// Start a new credential set of `template`.
    NewSet { template: GroupTemplate },
    /// Open the Credentials sheet.
    ManageCredentials,
}

/// A picker of one saved secret for the slot an environment variable fills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretPicker {
    /// The name the pick writes into `arcform.yaml`.
    pub env_var: String,
    /// The saved secret picked, by entry id, as the form last kept it.
    pub picked: Option<String>,
}

impl SecretPicker {
    /// A picker writing `env_var`, with `picked` already chosen when the form had one.
    #[must_use]
    pub fn new(env_var: impl Into<String>, picked: Option<String>) -> Self {
        Self {
            env_var: env_var.into(),
            picked,
        }
    }

    /// The saved single secrets this picker offers, the one whose suggested name is its
    /// variable first.
    #[must_use]
    pub fn candidates<'a>(&self, vault: &'a CredentialsVault) -> Vec<(&'a str, &'a str)> {
        let mut out: Vec<(u8, &str, &str)> = vault
            .entries()
            .iter()
            .filter_map(|entry| match &entry.kind {
                CredentialKind::Single { suggested_env, .. } => Some((
                    u8::from(suggested_env.as_deref() != Some(self.env_var.as_str())),
                    entry.id.as_str(),
                    entry.label.as_str(),
                )),
                CredentialKind::Group { .. } => None,
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(b.2)));
        out.into_iter().map(|(_, id, label)| (id, label)).collect()
    }

    /// Pick the saved secret `entry_id`, as a click on it does.
    pub fn pick(&mut self, entry_id: &str) -> PickerAction {
        self.picked = Some(entry_id.to_string());
        PickerAction::Picked(vec![SecretPick {
            env_var: self.env_var.clone(),
            entry_id: entry_id.to_string(),
            slot: None,
        }])
    }

    /// Draw the picker: its variable, the saved secrets to pick from, and its two actions.
    pub fn show(&mut self, ui: &mut egui::Ui, vault: &CredentialsVault) -> Option<PickerAction> {
        let secondary = chrome::colour(semantic(ui.visuals().dark_mode).text.secondary);
        let mut action = None;
        ui.push_id(("secret-picker", self.env_var.clone()), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(&self.env_var).monospace());
                let candidates = self.candidates(vault);
                if candidates.is_empty() {
                    ui.label(
                        egui::RichText::new("No saved secrets")
                            .small()
                            .color(secondary),
                    );
                }
                for (id, label) in candidates {
                    let selected = self.picked.as_deref() == Some(id);
                    if ui.selectable_label(selected, label).clicked() {
                        action = Some(self.pick(id));
                    }
                }
                if button(ui, Button::new(NEW_SECRET).weight(Weight::Quiet).dense()).clicked {
                    action = Some(PickerAction::NewSecret {
                        env_var: self.env_var.clone(),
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
        });
        action
    }
}

/// A picker of one saved credential set for several slots, each written as its own
/// environment variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialGroupPicker {
    pub template: GroupTemplate,
    /// Each slot the form fills, with the name written for it.
    pub slots: Vec<(String, String)>,
    /// The saved set picked, by entry id.
    pub picked: Option<String>,
}

impl CredentialGroupPicker {
    /// A picker of a `template` set filling `slots` (slot, environment variable).
    #[must_use]
    pub fn new(template: GroupTemplate, slots: Vec<(String, String)>) -> Self {
        Self {
            template,
            slots,
            picked: None,
        }
    }

    /// The saved sets of this picker's kind that hold every slot it fills.
    #[must_use]
    pub fn candidates<'a>(&self, vault: &'a CredentialsVault) -> Vec<(&'a str, &'a str)> {
        vault
            .entries()
            .iter()
            .filter_map(|entry| match &entry.kind {
                CredentialKind::Group { template, slots }
                    if *template == self.template
                        && self.slots.iter().all(|(slot, _)| slots.contains_key(slot)) =>
                {
                    Some((entry.id.as_str(), entry.label.as_str()))
                }
                _ => None,
            })
            .collect()
    }

    /// Pick the saved set `entry_id`, as a click on it does: one pick per slot.
    pub fn pick(&mut self, entry_id: &str) -> PickerAction {
        self.picked = Some(entry_id.to_string());
        PickerAction::Picked(
            self.slots
                .iter()
                .map(|(slot, env_var)| SecretPick {
                    env_var: env_var.clone(),
                    entry_id: entry_id.to_string(),
                    slot: Some(slot.clone()),
                })
                .collect(),
        )
    }

    /// Draw the picker: its slots and names, the saved sets to pick from, and its two actions.
    pub fn show(&mut self, ui: &mut egui::Ui, vault: &CredentialsVault) -> Option<PickerAction> {
        let secondary = chrome::colour(semantic(ui.visuals().dark_mode).text.secondary);
        let mut action = None;
        ui.push_id(("credential-group-picker", self.template.label()), |ui| {
            ui.label(
                egui::RichText::new(
                    self.slots
                        .iter()
                        .map(|(slot, env)| format!("{slot} \u{2192} {env}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                )
                .small()
                .color(secondary),
            );
            ui.horizontal_wrapped(|ui| {
                let candidates = self.candidates(vault);
                if candidates.is_empty() {
                    ui.label(
                        egui::RichText::new(format!("No saved {} sets", self.template.label()))
                            .small()
                            .color(secondary),
                    );
                }
                for (id, label) in candidates {
                    let selected = self.picked.as_deref() == Some(id);
                    if ui.selectable_label(selected, label).clicked() {
                        action = Some(self.pick(id));
                    }
                }
                if button(ui, Button::new(NEW_SECRET).weight(Weight::Quiet).dense()).clicked {
                    action = Some(PickerAction::NewSet {
                        template: self.template,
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
        });
        action
    }
}

/// **Keep `picks` for the Protocol in `dir`**: write the form's `edits`, which name each pick's
/// environment variable, through `arc`'s history-keeping spec write, then bind each name to its
/// credential for this Protocol. The spec is written first, so a manifest that would not load
/// records no binding.
///
/// # Errors
///
/// A name that is not an environment-variable name, an edit `arc` refuses, or a binding that
/// does not save.
pub fn record_picks(
    dir: &Path,
    history: &arc::spec::LocalHistory,
    edits: &[arc::spec::SpecEdit],
    picks: &[SecretPick],
    vault: &mut CredentialsVault,
) -> Result<(), String> {
    if let Some(bad) = picks.iter().find(|p| !is_valid_env_var_name(&p.env_var)) {
        return Err(format!(
            "'{}' is not an environment variable name",
            bad.env_var
        ));
    }
    if !edits.is_empty() {
        let store = brightfield_protocol::HistoryStore::At(history.root().to_path_buf());
        let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(&store, dir);
        arc::spec::edit_spec_with_history(dir, edits, history).map_err(|e| e.to_string())?;
        snap.finish();
    }
    for pick in picks {
        vault
            .bind_protocol_var(dir, &pick.env_var, &pick.entry_id, pick.slot.clone())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

//! Window-side state, Keychain vault integration, and action handlers for the Credentials sheet
//! ([`crate::credentials_sheet`]).
//!
//! Opening or refreshing the sheet reads only non-secret metadata (`credentials.json`, process
//! environment variable presence, and declared `.env` key names) and never calls
//! [`crate::secrets::SecretStore::get`] until the user explicitly clicks Reveal on a field while
//! editing (`credentials_sheet_manages_single_and_grouped_entries_and_explicit_bindings`).
//! Mutating credentials or Protocol bindings leaves open `arcform.yaml` files untouched;
//! [`CredentialsAction::UseDatabaseInProtocol`] splices the chosen saved database's `connections:`
//! entry into the open Protocol's `arcform.yaml`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use meridian_egui::{ModalChrome, ModalLayer};

use crate::credentials_sheet::{
    AddSingleTarget, CredentialsAction, CredentialsSheet, DeleteConfirmation, ProtocolSecretRow,
    ProtocolSecretStatus, ProtocolSecretsContext,
};
use crate::secrets::{
    default_index_path, default_secret_store, dotenv_defined_keys, CredentialUpdate,
    CredentialsVault, MemorySecretStore,
};

use super::{display_name, MeridianApp, Overlay};

/// Load Brightfield's production credentials vault (`credentials.json` + macOS Keychain).
///
/// Fails closed on a corrupt or unreadable `credentials.json`: returns an in-memory vault (with
/// no disk path so it cannot overwrite the unreadable file) alongside the error message for the
/// Credentials sheet to surface.
#[must_use]
pub fn load_production_credentials_vault() -> (CredentialsVault, Option<String>) {
    let store = default_secret_store();
    let Some(path) = default_index_path() else {
        return (
            CredentialsVault::in_memory(store),
            Some("Could not locate Brightfield's config directory for credentials.json.".into()),
        );
    };
    match CredentialsVault::load(path, Arc::clone(&store)) {
        Ok(vault) => (vault, None),
        Err(err) => (CredentialsVault::in_memory(store), Some(err.to_string())),
    }
}

/// Build an isolated in-memory vault for headless windows and test harnesses so tests never touch
/// the developer's macOS Keychain or config directory.
pub(super) fn default_headless_vault() -> CredentialsVault {
    CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()))
}

/// Draw the Credentials modal out-of-line so `MeridianApp::overlay_ui`'s stack frame stays
/// compact in debug builds.
#[inline(never)]
pub(super) fn draw_credentials_overlay(
    ctx: &egui::Context,
    sheet: &mut CredentialsSheet,
    vault: &CredentialsVault,
    databases: &crate::databases::SavedDatabases,
    databases_load_error: Option<&str>,
) -> (Option<CredentialsAction>, bool) {
    let chrome = ModalChrome::new()
        .title(crate::credentials_sheet::TITLE)
        .esc_hint("close");
    let shown = ModalLayer::show(ctx, "bf-overlay-credentials", &chrome, |ui| {
        crate::credentials_sheet::body_with_databases(
            ui,
            sheet,
            vault,
            databases,
            databases_load_error,
        )
    });
    (shown.inner, shown.dismissed)
}

/// Inspect the Protocol at `dir` and build its **This Protocol** rows without reading any secret
/// values from Keychain or storing `.env` values in UI state.
fn build_protocol_context(
    dir: &Path,
    editable: bool,
    vault: &CredentialsVault,
    databases: &crate::databases::SavedDatabases,
) -> ProtocolSecretsContext {
    let manifest = match arc::spec::Manifest::load(dir) {
        Ok(m) => m,
        Err(err) => {
            return ProtocolSecretsContext {
                protocol_dir: dir.to_path_buf(),
                protocol_name: display_name(dir),
                rows: Vec::new(),
                manifest_error: Some(err.to_string()),
                editable,
            };
        }
    };
    let declared = match arc::spec::required_secrets(&manifest) {
        Ok(list) => list,
        Err(err) => {
            return ProtocolSecretsContext {
                protocol_dir: dir.to_path_buf(),
                protocol_name: manifest.name,
                rows: Vec::new(),
                manifest_error: Some(err.to_string()),
                editable,
            };
        }
    };
    let bindings = vault.bindings_for_protocol(dir);
    let dotenv_keys = dotenv_defined_keys(dir, &manifest.dotenv);

    let rows = declared
        .into_iter()
        .map(|secret| {
            let env_present = std::env::var_os(&secret.env_var)
                .is_some_and(|v| !v.to_string_lossy().trim().is_empty());
            let bound = bindings
                .and_then(|map| map.get(&secret.env_var))
                .and_then(|binding| {
                    if crate::secrets::withheld(binding, &manifest, &secret.env_var, databases)
                        .is_some()
                    {
                        return None;
                    }
                    let entry = vault.entry(&binding.entry_id)?;
                    // Confirm the referenced slot still exists on the entry.
                    entry.item_id_for_slot(binding.slot.as_deref())?;
                    Some((entry, binding.slot.clone()))
                });

            let status = if let Some((entry, slot)) = bound {
                ProtocolSecretStatus::Keychain {
                    entry_id: entry.id.clone(),
                    label: entry.label.clone(),
                    slot,
                    env_overrides: env_present,
                }
            } else if env_present {
                ProtocolSecretStatus::Environment
            } else if dotenv_keys.contains(&secret.env_var) {
                ProtocolSecretStatus::Dotenv
            } else {
                ProtocolSecretStatus::Missing
            };

            ProtocolSecretRow {
                env_var: secret.env_var,
                required: secret.required,
                consumers: secret.consumers,
                status,
            }
        })
        .collect();

    ProtocolSecretsContext {
        protocol_dir: dir.to_path_buf(),
        protocol_name: manifest.name,
        rows,
        manifest_error: None,
        editable,
    }
}

impl MeridianApp {
    /// Inject a custom [`CredentialsVault`] (production Keychain vault in `main.rs`, or a
    /// [`MemorySecretStore`]-backed vault in tests).
    #[must_use]
    pub fn with_credentials_vault(mut self, vault: CredentialsVault) -> Self {
        self.credentials_vault = vault;
        self.credentials_load_error = None;
        self
    }

    /// Record a startup load error for `credentials.json` so the Credentials sheet surfaces it
    /// rather than hiding a failed load as an empty vault.
    #[must_use]
    pub fn with_credentials_load_error(mut self, error: Option<String>) -> Self {
        self.credentials_load_error = error;
        self
    }

    /// Borrow this window's [`CredentialsVault`].
    #[must_use]
    pub fn credentials_vault(&self) -> &CredentialsVault {
        &self.credentials_vault
    }

    /// Inject a custom [`crate::databases::SavedDatabases`] store (production
    /// `databases.json` in `main.rs`, or an isolated store in tests).
    #[must_use]
    pub fn with_saved_databases(mut self, databases: crate::databases::SavedDatabases) -> Self {
        self.saved_databases = databases;
        self.saved_databases_load_error = None;
        self
    }

    /// Record a startup load error for `databases.json`.
    #[must_use]
    pub fn with_saved_databases_load_error(mut self, error: Option<String>) -> Self {
        self.saved_databases.set_degraded(error.is_some());
        self.saved_databases_load_error = error;
        self
    }

    /// Borrow this window's [`crate::databases::SavedDatabases`].
    #[must_use]
    pub fn saved_databases(&self) -> &crate::databases::SavedDatabases {
        &self.saved_databases
    }

    /// Mutably borrow this window's [`crate::databases::SavedDatabases`].
    pub fn saved_databases_mut(&mut self) -> &mut crate::databases::SavedDatabases {
        &mut self.saved_databases
    }

    /// Open the **Add database** form modal.
    pub fn open_add_database(&mut self, ctx: &egui::Context) {
        let form = crate::database_form::DatabaseForm::new(crate::edition::current());
        self.overlay = Some(Overlay::AddDatabase(Box::new(form)));
        ctx.request_repaint();
    }

    /// Open the **Edit database** form modal for saved database `id`, if present.
    pub fn open_edit_database(&mut self, ctx: &egui::Context, id: &str) {
        if let Some(saved) = self.saved_databases.get(id) {
            let form =
                crate::database_form::DatabaseForm::editing(saved, crate::edition::current());
            self.overlay = Some(Overlay::AddDatabase(Box::new(form)));
            ctx.request_repaint();
        }
    }

    /// Borrow the open Add / Edit database form, when it is active.
    #[must_use]
    pub fn database_form(&self) -> Option<&crate::database_form::DatabaseForm> {
        match &self.overlay {
            Some(Overlay::AddDatabase(form)) => Some(form),
            _ => None,
        }
    }

    /// Mutably borrow the open Add / Edit database form, when it is active.
    pub fn database_form_mut(&mut self) -> Option<&mut crate::database_form::DatabaseForm> {
        match &mut self.overlay {
            Some(Overlay::AddDatabase(form)) => Some(form),
            _ => None,
        }
    }

    /// Handle an action raised by the Add / Edit database form modal.
    pub fn answer_database_form(
        &mut self,
        ctx: &egui::Context,
        action: crate::database_form::DatabaseFormAction,
    ) {
        self.answer_database_form_inner(ctx, action, true);
    }

    /// Resume a database-form Test connection or Save once the managed-edition
    /// folder grant prompt has completed.
    pub(super) fn resume_database_form_after_grant(
        &mut self,
        ctx: &egui::Context,
        action: crate::database_form::DatabaseFormAction,
    ) {
        self.answer_database_form_inner(ctx, action, false);
    }

    fn answer_database_form_inner(
        &mut self,
        ctx: &egui::Context,
        action: crate::database_form::DatabaseFormAction,
        may_ask_grant: bool,
    ) {
        let Some(Overlay::AddDatabase(mut form)) = self.overlay.take() else {
            return;
        };
        ctx.request_repaint();
        // In the managed edition, request access to ungranted local SQLite / DuckDB
        // folders before testing or saving so DatabaseSession can open the file.
        if matches!(
            action,
            crate::database_form::DatabaseFormAction::TestConnection
                | crate::database_form::DatabaseFormAction::Save
        ) && matches!(
            form.kind,
            arc::spec::ConnectionType::Sqlite | arc::spec::ConnectionType::Duckdb
        ) {
            if let Ok((conn, _)) = form.build_connection() {
                if let Some(local_path) = conn.path.as_deref() {
                    let needed =
                        crate::grants::store().needs(&[std::path::PathBuf::from(local_path)]);
                    if !needed.is_empty() {
                        if may_ask_grant {
                            self.overlay = Some(Overlay::AddDatabase(form));
                            self.hold_for_grants(
                                ctx,
                                needed,
                                crate::ask_grant::why_open,
                                super::grants::GrantThen::DatabaseForm(action),
                            );
                            return;
                        }
                        form.error = Some(
                            "Brightfield still needs access to that database's folder. Allow \
                             access to the folder and try again."
                                .to_string(),
                        );
                        self.overlay = Some(Overlay::AddDatabase(form));
                        return;
                    }
                }
            }
        }
        match action {
            crate::database_form::DatabaseFormAction::Cancel => {
                // Dropping `form` closes any in-flight Test connection session.
            }
            crate::database_form::DatabaseFormAction::TestConnection => {
                if let Some(runner) = self.runner.clone() {
                    let wake = ctx.clone();
                    form.begin_test_connection(&runner, &self.credentials_vault, move || {
                        wake.request_repaint();
                    });
                } else {
                    form.test_status = crate::database_form::TestStatus::Failed(
                        "Brightfield cannot test database connections in this window.".to_string(),
                    );
                }
                self.overlay = Some(Overlay::AddDatabase(form));
            }
            crate::database_form::DatabaseFormAction::Save => {
                if let Some(err) = self.saved_databases_load_error.clone() {
                    form.error = Some(err);
                    self.overlay = Some(Overlay::AddDatabase(form));
                    return;
                }
                if let Some(err) = self.credentials_load_error.clone() {
                    form.error = Some(err);
                    self.overlay = Some(Overlay::AddDatabase(form));
                    return;
                }
                match form.save_into(&mut self.saved_databases, &mut self.credentials_vault) {
                    Ok(saved) => {
                        self.invalidate_open_secrets();
                        self.toasts.push(meridian_egui::Toast::new(
                            meridian_egui::Severity::Info,
                            format!("Saved {}", saved.name),
                        ));
                    }
                    Err(err) => {
                        form.error = Some(err);
                        self.overlay = Some(Overlay::AddDatabase(form));
                    }
                }
            }
        }
    }

    /// Trusted, writable Protocol directory that may receive a saved database
    /// connection via **Use in this Protocol**: extends [`Self::editable_protocol_dir`]
    /// to cover an empty New Protocol or own-files model Protocol while refusing
    /// restricted, untrusted, front-door, and read-only Protocol folders.
    pub(super) fn database_target_protocol_dir(&self) -> Option<std::path::PathBuf> {
        if self.front_door_is_live() || self.restricted.is_some() || self.held_untrusted().is_some()
        {
            return None;
        }
        self.editable_protocol_dir().or_else(|| {
            let dir = self
                .empty_protocol
                .as_ref()
                .map(|p| p.dir.clone())
                .or_else(|| self.model.as_ref().map(|m| m.doc.protocol.dir.clone()))
                .or_else(|| self.own_protocol.as_ref().map(|p| p.dir.clone()))?;
            std::fs::metadata(&dir)
                .ok()
                .is_some_and(|m| m.is_dir() && !m.permissions().readonly())
                .then_some(dir)
        })
    }

    /// Refresh `databases.json` from disk under lock, recording any error in
    /// `saved_databases_load_error` and clearing a transient error once a
    /// previously loaded store reads cleanly again.
    pub(super) fn refresh_saved_databases(&mut self) {
        match self.saved_databases.refresh() {
            Ok(()) => {
                if !self.saved_databases.is_degraded() {
                    self.saved_databases_load_error = None;
                }
            }
            Err(err) => {
                self.saved_databases_load_error = Some(err);
            }
        }
    }

    /// Open the Credentials sheet modal, populating **This Protocol** from the currently held
    /// Protocol (if any) without reading Keychain values.
    pub fn open_credentials(&mut self, ctx: &egui::Context) {
        self.refresh_saved_databases();
        let editable_dir = self.database_target_protocol_dir();
        let protocol = self.held_protocol_dir().map(|dir| {
            let editable = editable_dir.as_deref() == Some(dir.as_path());
            build_protocol_context(
                &dir,
                editable,
                &self.credentials_vault,
                &self.saved_databases,
            )
        });
        let mut sheet = CredentialsSheet::opening(protocol);
        sheet.load_error.clone_from(&self.credentials_load_error);
        self.overlay = Some(Overlay::Credentials(Box::new(sheet)));
        ctx.request_repaint();
    }

    /// Open the Credentials sheet with the **Add secret** form active and pre-seeded with
    /// `suggested_env` (binding to the currently open Protocol on save when one is held).
    pub fn open_credentials_adding_single(
        &mut self,
        ctx: &egui::Context,
        suggested_env: Option<String>,
    ) {
        self.open_credentials(ctx);
        if self.credentials_load_error.is_some() {
            return;
        }
        let bind_to = suggested_env
            .as_ref()
            .and_then(|env| self.held_protocol_dir().map(|dir| (dir, env.clone())));
        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
            sheet.begin_add_single(suggested_env, bind_to);
        }
        ctx.request_repaint();
    }

    /// Open the Credentials sheet with the **Add secret** form active and pre-seeded with
    /// `suggested_env`, without auto-binding to the held Protocol on save (used by unsaved
    /// operator forms so `credentials.json` receives an explicit Protocol binding once
    /// Save writes `arcform.yaml`;
    /// `encrypt_column_new_secret_does_not_bind_before_save_and_cancels_cleanly` in
    /// `tests/operator_column_forms.rs`).
    pub fn open_credentials_adding_single_unbound(
        &mut self,
        ctx: &egui::Context,
        suggested_env: Option<String>,
    ) {
        self.open_credentials(ctx);
        if self.credentials_load_error.is_some() {
            return;
        }
        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
            sheet.begin_add_single_for_operator(suggested_env);
        }
        ctx.request_repaint();
    }

    /// Open the Credentials sheet with the **Add credential set** form active and
    /// pre-seeded with `template`'s default slots (used by operator forms).
    pub fn open_credentials_adding_group(
        &mut self,
        ctx: &egui::Context,
        template: crate::secrets::GroupTemplate,
    ) {
        self.open_credentials(ctx);
        if self.credentials_load_error.is_some() {
            return;
        }
        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
            sheet.begin_add_group(template);
        }
        ctx.request_repaint();
    }

    /// Borrow the open Credentials sheet, when it is active.
    #[must_use]
    pub fn credentials_sheet(&self) -> Option<&CredentialsSheet> {
        match &self.overlay {
            Some(Overlay::Credentials(sheet)) => Some(sheet),
            _ => None,
        }
    }

    /// Mutably borrow the open Credentials sheet, when it is active.
    pub fn credentials_sheet_mut(&mut self) -> Option<&mut CredentialsSheet> {
        match &mut self.overlay {
            Some(Overlay::Credentials(sheet)) => Some(sheet),
            _ => None,
        }
    }

    /// Refresh the **This Protocol** snapshot on an open Credentials sheet after a mutation or
    /// document swap, clearing Protocol-scoped picker and auto-bind targets when the held Protocol
    /// changes.
    pub(super) fn refresh_credentials_protocol_context(&mut self) {
        if !matches!(self.overlay, Some(Overlay::Credentials(_))) {
            return;
        }
        let editable_dir = self.database_target_protocol_dir();
        let protocol = self.held_protocol_dir().map(|dir| {
            let editable = editable_dir.as_deref() == Some(dir.as_path());
            build_protocol_context(
                &dir,
                editable,
                &self.credentials_vault,
                &self.saved_databases,
            )
        });
        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
            let prev_dir = sheet.protocol.as_ref().map(|p| p.protocol_dir.clone());
            let next_dir = protocol.as_ref().map(|p| p.protocol_dir.clone());
            if prev_dir != next_dir {
                sheet.binding_picker_for = None;
                if let Some(crate::credentials_sheet::CredentialEditor::AddSingle {
                    target, ..
                }) = sheet.editor.as_mut()
                {
                    if let AddSingleTarget::BindProtocol(dir, _) = target {
                        if next_dir.as_ref() != Some(dir) {
                            *target = AddSingleTarget::None;
                        }
                    }
                }
            }
            sheet.protocol = protocol;
        }
    }

    /// Execute one [`CredentialsAction`] raised by the Credentials sheet against
    /// [`Self::credentials_vault`] or [`Self::saved_databases`]. Credential and binding mutations
    /// leave open `arcform.yaml` files untouched; [`CredentialsAction::UseDatabaseInProtocol`]
    /// splices the chosen saved database's `connections:` entry into `arcform.yaml`.
    pub fn perform_credentials_action(&mut self, ctx: &egui::Context, action: CredentialsAction) {
        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
            sheet.error = None;
        }
        // Toggling Allow writing updates `databases.json` without touching the vault, so it stays
        // available when `credentials.json` failed to load (matching `draw_saved_databases_section`,
        // `renamed_connection_withholds_as_no_grant_and_command_secret_cannot_bind_db_credential`).
        if let CredentialsAction::SetDatabaseAllowWriting { id, allow_writing } = action {
            if let Some(err) = self.saved_databases_load_error.clone() {
                self.set_credentials_error(err);
            } else if let Err(err) = self.saved_databases.set_allow_writing(&id, allow_writing) {
                self.set_credentials_error(err);
            }
            ctx.request_repaint();
            return;
        }
        if let Some(load_err) = self.credentials_load_error.clone() {
            if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
                sheet.load_error = Some(load_err);
                sheet.error = Some(crate::credentials_sheet::DEGRADED_VAULT_REASON.to_string());
            }
            ctx.request_repaint();
            return;
        }
        match action {
            CredentialsAction::AddSingle {
                label,
                suggested_env,
                value,
                target,
            } => match self
                .credentials_vault
                .add_single(label, suggested_env, value.as_str())
            {
                Ok(entry) => {
                    match target {
                        AddSingleTarget::BindProtocol(dir, env_var) => {
                            if let Err(err) = self
                                .credentials_vault
                                .bind_protocol_var(&dir, env_var, &entry.id, None)
                            {
                                self.set_credentials_error(err.to_string());
                            }
                        }
                        AddSingleTarget::StageOperatorPick => {
                            if let Some(making) = self.charts.doc.making_operator_mut() {
                                let suggested_env = match &entry.kind {
                                    crate::secrets::CredentialKind::Single {
                                        suggested_env,
                                        ..
                                    } => suggested_env.clone(),
                                    crate::secrets::CredentialKind::Group { .. } => None,
                                };
                                let candidate = crate::operator_ui::SecretCandidate {
                                    id: entry.id.clone(),
                                    label: entry.label.clone(),
                                    suggested_env,
                                };
                                crate::operator_ui::secret_env::stage_new_secret_for_operator(
                                    making, &candidate,
                                );
                            }
                        }
                        AddSingleTarget::None => {}
                    }
                    if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
                        sheet.clear_editor();
                    }
                    self.refresh_credentials_protocol_context();
                }
                Err(err) => self.set_credentials_error(err.to_string()),
            },
            CredentialsAction::AddGroup {
                label,
                template,
                slot_values,
            } => {
                use zeroize::Zeroize as _;
                let mut raw_map: BTreeMap<String, String> = slot_values
                    .iter()
                    .map(|(k, v)| (k.clone(), v.as_str().to_string()))
                    .collect();
                let res = self.credentials_vault.add_group(label, template, &raw_map);
                for val in raw_map.values_mut() {
                    val.zeroize();
                }
                match res {
                    Ok(_) => {
                        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
                            sheet.clear_editor();
                        }
                        self.refresh_credentials_protocol_context();
                    }
                    Err(err) => self.set_credentials_error(err.to_string()),
                }
            }
            CredentialsAction::Update { entry_id, update } => {
                match self.credentials_vault.update(&entry_id, update) {
                    Ok(_) => {
                        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
                            sheet.clear_editor();
                        }
                        self.refresh_credentials_protocol_context();
                    }
                    Err(err) => self.set_credentials_error(err.to_string()),
                }
            }
            CredentialsAction::Rename { entry_id, label } => {
                let update = CredentialUpdate {
                    label: Some(label),
                    ..CredentialUpdate::default()
                };
                match self.credentials_vault.update(&entry_id, update) {
                    Ok(_) => {
                        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
                            sheet.clear_editor();
                        }
                        self.refresh_credentials_protocol_context();
                    }
                    Err(err) => self.set_credentials_error(err.to_string()),
                }
            }
            CredentialsAction::RequestDelete { entry_id } => {
                if self.saved_databases_load_error.is_some() {
                    self.set_credentials_error(
                        "Saved databases could not be loaded, so database-owned credentials \
                         cannot be identified safely. Fix or remove databases.json before \
                         deleting saved credentials."
                            .to_string(),
                    );
                } else if self.saved_databases.owns_credential(&entry_id) {
                    self.set_credentials_error(
                        "This credential belongs to a saved database. Delete or edit the database \
                         under Saved databases instead."
                            .to_string(),
                    );
                } else {
                    let bound = self.credentials_vault.protocols_binding_entry(&entry_id);
                    if bound.is_empty() {
                        if let Err(err) = self.credentials_vault.delete(&entry_id) {
                            self.set_credentials_error(err.to_string());
                        } else {
                            self.clear_deleted_entry_ui_state(&entry_id);
                            self.refresh_credentials_protocol_context();
                        }
                    } else {
                        let label = self
                            .credentials_vault
                            .entry(&entry_id)
                            .map_or_else(|| entry_id.clone(), |e| e.label.clone());
                        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
                            sheet.clear_editor();
                            sheet.confirm_delete = Some(DeleteConfirmation {
                                entry_id,
                                label,
                                bound_protocols: bound,
                            });
                        }
                    }
                }
            }
            CredentialsAction::ConfirmDelete { entry_id } => {
                if self.saved_databases_load_error.is_some() {
                    self.set_credentials_error(
                        "Saved databases could not be loaded, so database-owned credentials \
                         cannot be identified safely. Fix or remove databases.json before \
                         deleting saved credentials."
                            .to_string(),
                    );
                } else if self.saved_databases.owns_credential(&entry_id) {
                    self.set_credentials_error(
                        "This credential belongs to a saved database. Delete or edit the database \
                         under Saved databases instead."
                            .to_string(),
                    );
                } else {
                    match self.credentials_vault.delete(&entry_id) {
                        Ok(_) => {
                            self.clear_deleted_entry_ui_state(&entry_id);
                            self.refresh_credentials_protocol_context();
                        }
                        Err(err) => self.set_credentials_error(err.to_string()),
                    }
                }
            }
            CredentialsAction::RevealSecret { entry_id, slot } => {
                match self
                    .credentials_vault
                    .read_secret_value(&entry_id, slot.as_deref())
                {
                    Ok(Some(value)) => {
                        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
                            sheet.apply_revealed_value(&entry_id, slot.as_deref(), value);
                        }
                    }
                    Ok(None) => {
                        self.set_credentials_error(
                            "No stored value was found in Keychain for this credential.".into(),
                        );
                    }
                    Err(err) => self.set_credentials_error(err.to_string()),
                }
            }
            CredentialsAction::BindProtocolVar {
                protocol_dir,
                env_var,
                entry_id,
                slot,
            } => {
                let is_connection_var = arc::spec::Manifest::load(&protocol_dir)
                    .ok()
                    .and_then(|m| arc::spec::required_secrets(&m).ok())
                    .is_some_and(|declared| {
                        declared.iter().any(|d| {
                            d.env_var == env_var
                                && d.consumers.iter().any(|c| c.kind == "connection")
                        })
                    });
                if self.saved_databases_load_error.is_some() || self.saved_databases.is_degraded() {
                    self.set_credentials_error(
                        "Saved databases could not be loaded, so database-owned credentials \
                         cannot be identified safely. Fix or remove databases.json before \
                         binding saved credentials."
                            .to_string(),
                    );
                } else if is_connection_var || self.saved_databases.owns_credential(&entry_id) {
                    self.set_credentials_error(
                        "Database passwords must be linked through a saved database so they stay \
                         pinned to its address."
                            .to_string(),
                    );
                } else {
                    match self.credentials_vault.bind_protocol_var(
                        &protocol_dir,
                        env_var,
                        entry_id,
                        slot,
                    ) {
                        Ok(()) => self.refresh_credentials_protocol_context(),
                        Err(err) => self.set_credentials_error(err.to_string()),
                    }
                }
            }
            CredentialsAction::UnbindProtocolVar {
                protocol_dir,
                env_var,
            } => {
                match self
                    .credentials_vault
                    .unbind_protocol_var(&protocol_dir, &env_var)
                {
                    Ok(_) => self.refresh_credentials_protocol_context(),
                    Err(err) => self.set_credentials_error(err.to_string()),
                }
            }
            CredentialsAction::OpenAddDatabase => {
                if let Some(err) = self.saved_databases_load_error.clone() {
                    self.set_credentials_error(err);
                } else {
                    self.open_add_database(ctx);
                }
            }
            CredentialsAction::EditDatabase { id } => {
                if let Some(err) = self.saved_databases_load_error.clone() {
                    self.set_credentials_error(err);
                } else {
                    self.open_edit_database(ctx, &id);
                }
            }
            CredentialsAction::DeleteDatabase { id } => {
                if let Some(err) = self.saved_databases_load_error.clone() {
                    self.set_credentials_error(err);
                } else {
                    let cred_id = self
                        .saved_databases
                        .get(&id)
                        .and_then(|d| d.credential.clone());
                    match self.saved_databases.remove(&id) {
                        Err(err) => self.set_credentials_error(err),
                        Ok(removed) => {
                            if removed {
                                if let Some(cid) = cred_id {
                                    if !self.saved_databases.owns_credential(&cid) {
                                        if let Err(err) = self.credentials_vault.delete(&cid) {
                                            self.set_credentials_error(format!(
                                                "Removed the database, but could not remove its \
                                                 saved credential: {err}"
                                            ));
                                        }
                                    }
                                }
                            }
                            self.invalidate_open_secrets();
                            self.refresh_credentials_protocol_context();
                        }
                    }
                }
            }
            CredentialsAction::SetDatabaseAllowWriting { .. } => unreachable!(),
            CredentialsAction::UseDatabaseInProtocol { id, protocol_dir } => {
                self.use_database_in_protocol_inner(ctx, id, protocol_dir, true);
            }
        }
        ctx.request_repaint();
    }

    /// Resume attaching a saved local database to `protocol_dir` after the
    /// managed-edition folder grant prompt finishes.
    pub(super) fn resume_use_database_after_grant(
        &mut self,
        ctx: &egui::Context,
        id: String,
        protocol_dir: std::path::PathBuf,
    ) {
        self.use_database_in_protocol_inner(ctx, id, protocol_dir, false);
        ctx.request_repaint();
    }

    fn use_database_in_protocol_inner(
        &mut self,
        ctx: &egui::Context,
        id: String,
        protocol_dir: std::path::PathBuf,
        may_ask_grant: bool,
    ) {
        if let Some(err) = self.saved_databases_load_error.clone() {
            self.set_credentials_error(err);
            return;
        }
        if self.database_target_protocol_dir().as_deref() != Some(protocol_dir.as_path()) {
            self.set_credentials_error(
                "Trust this Protocol before adding a database to it.".to_string(),
            );
            return;
        }
        if let Some(saved) = self.saved_databases.get(&id) {
            if matches!(
                saved.connection.r#type,
                arc::spec::ConnectionType::Sqlite | arc::spec::ConnectionType::Duckdb
            ) {
                if let Some(local_path) = saved.connection.path.as_deref() {
                    let needed =
                        crate::grants::store().needs(&[std::path::PathBuf::from(local_path)]);
                    if !needed.is_empty() {
                        if may_ask_grant {
                            self.hold_for_grants(
                                ctx,
                                needed,
                                crate::ask_grant::why_open,
                                super::grants::GrantThen::UseDatabaseInProtocol {
                                    id,
                                    protocol_dir,
                                },
                            );
                            return;
                        }
                        self.set_credentials_error(
                            "Brightfield still needs access to that database's folder. Allow \
                             access to the folder and try again."
                                .to_string(),
                        );
                        return;
                    }
                }
            }
        }
        match self.saved_databases.use_in_with_history_store(
            &id,
            &protocol_dir,
            &mut self.credentials_vault,
            self.history.as_ref(),
        ) {
            Ok(conn_name) => {
                self.invalidate_open_secrets();
                self.refresh_credentials_protocol_context();
                self.toasts.push(meridian_egui::Toast::new(
                    meridian_egui::Severity::Info,
                    format!("Added {conn_name} to this Protocol"),
                ));
            }
            Err(err) => self.set_credentials_error(err),
        }
    }

    /// Relocate explicit local-secrets bindings and saved-database links from
    /// `from_dirs` (a Protocol's previous path and pre-move canonical path) to
    /// `to_dir`, surfacing any persistence error as a warning banner rather
    /// than failing silently. If moving saved-database links fails, marks
    /// `to_dir` read-only and skips migrating credential bindings so no
    /// connection runs writable or with an unlinked grant.
    pub(super) fn repoint_protocol_secret_bindings(&mut self, from_dirs: &[&Path], to_dir: &Path) {
        if let Err(err) = self
            .saved_databases
            .repoint_protocol_uses(from_dirs, to_dir)
        {
            self.saved_databases.mark_repoint_failed(to_dir);
            self.invalidate_open_secrets();
            self.notifications.raise(
                meridian_egui::Notification::new(
                    meridian_egui::NotificationId::new("database-link-repoint"),
                    meridian_egui::Severity::Warning,
                    "Saved databases did not follow the moved Protocol",
                )
                .body(format!(
                    "The saved database links for the Protocol now in {} could not be pointed at \
                     it: {err}. Its connections will stay read-only and its saved credentials \
                     were not moved; choose them again in Credentials before the next run.",
                    to_dir.display()
                )),
            );
            return;
        }
        match self
            .credentials_vault
            .repoint_protocol_bindings(from_dirs, to_dir)
        {
            Ok(true) => {
                self.refresh_credentials_protocol_context();
                self.check_secrets_on_open();
            }
            Ok(false) => {}
            Err(err) => {
                self.notifications.raise(
                    meridian_egui::Notification::new(
                        meridian_egui::NotificationId::new("operator-secret-bind"),
                        meridian_egui::Severity::Warning,
                        "Credentials did not follow the moved Protocol",
                    )
                    .body(format!(
                        "The credentials saved on this computer for the Protocol now in {} could \
                         not be pointed at it: {err}. Choose them again in Credentials before \
                         the next run.",
                        to_dir.display()
                    )),
                );
            }
        }
    }

    fn set_credentials_error(&mut self, msg: String) {
        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
            sheet.error = Some(msg);
        }
    }

    fn clear_deleted_entry_ui_state(&mut self, entry_id: &str) {
        if let Some(Overlay::Credentials(sheet)) = self.overlay.as_mut() {
            sheet.expanded_groups.remove(entry_id);
            if sheet
                .confirm_delete
                .as_ref()
                .is_some_and(|c| c.entry_id == entry_id)
            {
                sheet.confirm_delete = None;
            }
            let editing_deleted = match &sheet.editor {
                Some(
                    crate::credentials_sheet::CredentialEditor::EditSingle { entry_id: id, .. }
                    | crate::credentials_sheet::CredentialEditor::EditGroup { entry_id: id, .. }
                    | crate::credentials_sheet::CredentialEditor::Rename { entry_id: id, .. },
                ) => id == entry_id,
                _ => false,
            };
            if editing_deleted {
                sheet.clear_editor();
            }
        }
    }
}

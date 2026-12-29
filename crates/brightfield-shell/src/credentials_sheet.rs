//! The Credentials sheet: a calm manager for machine-wide Keychain credentials and explicit
//! per-Protocol secret bindings.
//!
//! Two sections keep secret storage separate from Protocol grants:
//!
//! - **This Protocol** (shown when an open Protocol declares at least one secret via
//!   `arc::spec::required_secrets`): lists each declared environment variable, its consumer(s),
//!   its live status (`Keychain: <label>`, `Keychain: <label> (<slot>)`, `.env`, `Environment`,
//!   or `Missing`), and explicit **Bind / Change / Unbind** controls. Opening or drawing this
//!   section reads non-secret metadata (`credentials.json`, process env existence, and declared
//!   dotenv key names) without reading macOS Keychain values
//!   (`credentials_sheet_manages_single_and_grouped_entries_and_explicit_bindings`).
//! - **Saved credentials** (always shown): lists single secrets and grouped credential sets
//!   (expandable to show slot names, never values), with **Add secret**, **Add credential set**,
//!   **Edit** (masked by default with explicit **Reveal** per field), **Rename**, and **Delete**
//!   (asking inline confirmation when any Protocol currently binds the entry).
//!
//! Mutating credentials or bindings updates Keychain and `credentials.json` only and never edits
//! any open Protocol's `arcform.yaml`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use brightfield_workbench::chrome;
use meridian_design::semantic;
use meridian_egui::{button, Button, Callout, CalloutTone, MeridianUi as _, Weight};
use zeroize::Zeroizing;

use crate::secrets::{
    is_valid_env_var_name, is_valid_slot_name, CredentialEntry, CredentialKind, CredentialUpdate,
    CredentialsVault, GroupTemplate,
};

/// Modal title for the Credentials sheet.
pub const TITLE: &str = "Credentials";

/// Button label for secondary controls that open the Credentials sheet.
pub const MANAGE_LABEL: &str = "Manage credentials";

/// Button label inside Preferences' Credentials section.
pub const PREFERENCES_MANAGE_LABEL: &str = "Manage\u{2026}";

/// Reason shown on mutating controls when `credentials.json` failed to load at startup.
pub const DEGRADED_VAULT_REASON: &str =
    "Fix or remove the unreadable credentials.json before changing saved credentials.";

/// How one declared environment variable of the open Protocol is currently supplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolSecretStatus {
    /// Explicitly bound to a saved Keychain credential (and slot, for grouped entries).
    Keychain {
        entry_id: String,
        label: String,
        slot: Option<String>,
        /// True when the process environment also defines a non-empty value (which wins at run).
        env_overrides: bool,
    },
    /// Supplied by the calling process environment (not explicitly bound in Keychain).
    Environment,
    /// Supplied by one of the Protocol's declared `dotenv:` files (not explicitly bound).
    Dotenv,
    /// Neither explicitly bound nor present in environment or declared `.env` files.
    Missing,
}

impl ProtocolSecretStatus {
    /// Short user-facing status label drawn beside the variable name.
    #[must_use]
    pub fn display_label(&self) -> String {
        match self {
            Self::Keychain {
                label,
                slot: Some(slot),
                env_overrides: false,
                ..
            } => format!("Keychain: {label} ({slot})"),
            Self::Keychain {
                label,
                slot: Some(slot),
                env_overrides: true,
                ..
            } => format!("Keychain: {label} ({slot}) \u{00b7} Environment overrides"),
            Self::Keychain {
                label,
                slot: None,
                env_overrides: false,
                ..
            } => format!("Keychain: {label}"),
            Self::Keychain {
                label,
                slot: None,
                env_overrides: true,
                ..
            } => format!("Keychain: {label} \u{00b7} Environment overrides"),
            Self::Environment => "Environment".to_string(),
            Self::Dotenv => ".env".to_string(),
            Self::Missing => "Missing".to_string(),
        }
    }

    /// Whether this variable currently has an explicit Keychain binding.
    #[must_use]
    pub const fn is_bound(&self) -> bool {
        matches!(self, Self::Keychain { .. })
    }
}

/// One declared secret row shown in the **This Protocol** section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolSecretRow {
    pub env_var: String,
    pub required: bool,
    pub consumers: Vec<arc::spec::SecretConsumer>,
    pub status: ProtocolSecretStatus,
}

impl ProtocolSecretRow {
    /// Concise summary of which steps or operators reference this variable.
    #[must_use]
    pub fn consumers_summary(&self) -> String {
        if self.consumers.is_empty() {
            return String::new();
        }
        let parts: Vec<String> = self
            .consumers
            .iter()
            .map(|c| {
                if c.slot.is_empty() || c.slot == "env" {
                    c.step_name.clone()
                } else {
                    format!("{} ({})", c.step_name, c.slot)
                }
            })
            .collect();
        let suffix = if self.required {
            ""
        } else {
            " \u{00b7} optional"
        };
        format!("{}{suffix}", parts.join(", "))
    }

    /// Group hints declared by any consumer of this variable.
    #[must_use]
    pub fn group_hints(&self) -> Vec<&str> {
        self.consumers
            .iter()
            .filter_map(|c| c.group_hint.as_deref())
            .collect()
    }

    /// Logical slot names requested by consumers of this variable.
    #[must_use]
    pub fn requested_slots(&self) -> Vec<&str> {
        self.consumers.iter().map(|c| c.slot.as_str()).collect()
    }
}

/// Snapshot of the open Protocol's declared secrets for the **This Protocol** section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolSecretsContext {
    pub protocol_dir: PathBuf,
    pub protocol_name: String,
    pub rows: Vec<ProtocolSecretRow>,
    pub manifest_error: Option<String>,
    /// Whether the held Protocol is trusted and writable (matching
    /// `MeridianApp::editable_protocol_dir`).
    pub editable: bool,
}

/// Inline confirmation state when deleting a credential bound by one or more Protocols.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteConfirmation {
    pub entry_id: String,
    pub label: String,
    pub bound_protocols: Vec<PathBuf>,
}

/// One editable slot row inside the Add or Edit credential set form.
pub struct SlotDraft {
    pub name: String,
    pub value: Zeroizing<String>,
    pub revealed: bool,
    /// True for an existing slot on an edited entry whose current value stays unchanged when blank.
    pub existing: bool,
    /// True once the user has typed into this slot's value field (so Hide masks without wiping it).
    pub edited: bool,
    /// True when the user marked an existing slot for removal on save.
    pub removed: bool,
}

impl fmt::Debug for SlotDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotDraft")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .field("revealed", &self.revealed)
            .field("existing", &self.existing)
            .field("edited", &self.edited)
            .field("removed", &self.removed)
            .finish()
    }
}

/// Where a newly created single secret binds once saved from the Credentials sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddSingleTarget {
    /// Save the credential to Keychain without binding or staging it anywhere.
    None,
    /// Bind the credential immediately to `(protocol_dir, env_var)` in `credentials.json`.
    BindProtocol(PathBuf, String),
    /// Stage the credential in memory on the open operator form (written to
    /// `credentials.json` only after Save writes `arcform.yaml`).
    StageOperatorPick,
}

/// Active inline form inside the Credentials sheet.
pub enum CredentialEditor {
    AddSingle {
        label: String,
        suggested_env: String,
        value: Zeroizing<String>,
        revealed: bool,
        target: AddSingleTarget,
    },
    AddGroup {
        label: String,
        template: GroupTemplate,
        slots: Vec<SlotDraft>,
        new_slot_name: String,
    },
    EditSingle {
        entry_id: String,
        label: String,
        suggested_env: String,
        value: Zeroizing<String>,
        revealed: bool,
        /// Whether the user has edited the value field since opening or revealing.
        edited: bool,
    },
    EditGroup {
        entry_id: String,
        label: String,
        template: GroupTemplate,
        slots: Vec<SlotDraft>,
        new_slot_name: String,
    },
    Rename {
        entry_id: String,
        label: String,
    },
}

impl fmt::Debug for CredentialEditor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AddSingle {
                label,
                suggested_env,
                revealed,
                target,
                ..
            } => f
                .debug_struct("AddSingle")
                .field("label", label)
                .field("suggested_env", suggested_env)
                .field("value", &"<redacted>")
                .field("revealed", revealed)
                .field("target", target)
                .finish(),
            Self::AddGroup {
                label,
                template,
                slots,
                new_slot_name,
            } => f
                .debug_struct("AddGroup")
                .field("label", label)
                .field("template", template)
                .field("slots", slots)
                .field("new_slot_name", new_slot_name)
                .finish(),
            Self::EditSingle {
                entry_id,
                label,
                suggested_env,
                revealed,
                edited,
                ..
            } => f
                .debug_struct("EditSingle")
                .field("entry_id", entry_id)
                .field("label", label)
                .field("suggested_env", suggested_env)
                .field("value", &"<redacted>")
                .field("revealed", revealed)
                .field("edited", edited)
                .finish(),
            Self::EditGroup {
                entry_id,
                label,
                template,
                slots,
                new_slot_name,
            } => f
                .debug_struct("EditGroup")
                .field("entry_id", entry_id)
                .field("label", label)
                .field("template", template)
                .field("slots", slots)
                .field("new_slot_name", new_slot_name)
                .finish(),
            Self::Rename { entry_id, label } => f
                .debug_struct("Rename")
                .field("entry_id", entry_id)
                .field("label", label)
                .finish(),
        }
    }
}

/// Actions raised by controls on the Credentials sheet and handled by `MeridianApp`.
pub enum CredentialsAction {
    /// Save a new single secret in Keychain and optionally bind or stage it.
    AddSingle {
        label: String,
        suggested_env: Option<String>,
        value: Zeroizing<String>,
        target: AddSingleTarget,
    },
    /// Save a new grouped credential set in Keychain.
    AddGroup {
        label: String,
        template: GroupTemplate,
        slot_values: BTreeMap<String, Zeroizing<String>>,
    },
    /// Apply label, hint, or secret value updates to an existing entry.
    Update {
        entry_id: String,
        update: CredentialUpdate,
    },
    /// Rename an existing entry without touching its Keychain values.
    Rename { entry_id: String, label: String },
    /// Request deletion of an entry (deletes immediately if unbound; arms confirmation if bound).
    RequestDelete { entry_id: String },
    /// Confirm deletion of a bound entry, cleaning up its Keychain items and dangling bindings.
    ConfirmDelete { entry_id: String },
    /// Read one secret value from `SecretStore` because the user explicitly clicked Reveal.
    RevealSecret {
        entry_id: String,
        slot: Option<String>,
    },
    /// Record an explicit binding for one declared env var of `protocol_dir`.
    BindProtocolVar {
        protocol_dir: PathBuf,
        env_var: String,
        entry_id: String,
        slot: Option<String>,
    },
    /// Remove an explicit binding for one declared env var of `protocol_dir`.
    UnbindProtocolVar {
        protocol_dir: PathBuf,
        env_var: String,
    },
    /// Open the Add database form modal.
    OpenAddDatabase,
    /// Open the Edit database form modal for saved database `id`.
    EditDatabase { id: String },
    /// Remove saved database `id` from `databases.json`.
    DeleteDatabase { id: String },
    /// Toggle `allow_writing` on saved database `id`.
    SetDatabaseAllowWriting { id: String, allow_writing: bool },
    /// Add saved database `id` to the currently open Protocol at `protocol_dir`.
    UseDatabaseInProtocol { id: String, protocol_dir: PathBuf },
}

impl fmt::Debug for CredentialsAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AddSingle {
                label,
                suggested_env,
                target,
                ..
            } => f
                .debug_struct("AddSingle")
                .field("label", label)
                .field("suggested_env", suggested_env)
                .field("value", &"<redacted>")
                .field("target", target)
                .finish(),
            Self::AddGroup {
                label,
                template,
                slot_values,
            } => f
                .debug_struct("AddGroup")
                .field("label", label)
                .field("template", template)
                .field("slots", &slot_values.keys().collect::<Vec<_>>())
                .finish(),
            Self::Update { entry_id, update } => f
                .debug_struct("Update")
                .field("entry_id", entry_id)
                .field("update", update)
                .finish(),
            Self::Rename { entry_id, label } => f
                .debug_struct("Rename")
                .field("entry_id", entry_id)
                .field("label", label)
                .finish(),
            Self::RequestDelete { entry_id } => f
                .debug_struct("RequestDelete")
                .field("entry_id", entry_id)
                .finish(),
            Self::ConfirmDelete { entry_id } => f
                .debug_struct("ConfirmDelete")
                .field("entry_id", entry_id)
                .finish(),
            Self::RevealSecret { entry_id, slot } => f
                .debug_struct("RevealSecret")
                .field("entry_id", entry_id)
                .field("slot", slot)
                .finish(),
            Self::BindProtocolVar {
                protocol_dir,
                env_var,
                entry_id,
                slot,
            } => f
                .debug_struct("BindProtocolVar")
                .field("protocol_dir", protocol_dir)
                .field("env_var", env_var)
                .field("entry_id", entry_id)
                .field("slot", slot)
                .finish(),
            Self::UnbindProtocolVar {
                protocol_dir,
                env_var,
            } => f
                .debug_struct("UnbindProtocolVar")
                .field("protocol_dir", protocol_dir)
                .field("env_var", env_var)
                .finish(),
            Self::OpenAddDatabase => f.write_str("OpenAddDatabase"),
            Self::EditDatabase { id } => f.debug_struct("EditDatabase").field("id", id).finish(),
            Self::DeleteDatabase { id } => {
                f.debug_struct("DeleteDatabase").field("id", id).finish()
            }
            Self::SetDatabaseAllowWriting { id, allow_writing } => f
                .debug_struct("SetDatabaseAllowWriting")
                .field("id", id)
                .field("allow_writing", allow_writing)
                .finish(),
            Self::UseDatabaseInProtocol { id, protocol_dir } => f
                .debug_struct("UseDatabaseInProtocol")
                .field("id", id)
                .field("protocol_dir", protocol_dir)
                .finish(),
        }
    }
}

/// Live UI state for the Credentials sheet.
#[derive(Debug, Default)]
pub struct CredentialsSheet {
    /// Declared secrets of the currently open Protocol, when one is open.
    pub protocol: Option<ProtocolSecretsContext>,
    /// Persistent startup load error when `credentials.json` could not be read or parsed; kept
    /// separate from per-action errors so it stays visible while the vault is read-only.
    pub load_error: Option<String>,
    /// Last vault or validation error displayed inline (never silently hidden).
    pub error: Option<String>,
    /// Grouped entry IDs whose slot-name lists are expanded.
    pub expanded_groups: BTreeSet<String>,
    /// Environment variable in **This Protocol** whose inline Bind/Change chooser is open.
    pub binding_picker_for: Option<String>,
    /// Pending inline confirmation before deleting an entry currently bound by Protocols.
    pub confirm_delete: Option<DeleteConfirmation>,
    /// Active inline Add, Edit, or Rename form, if any.
    pub editor: Option<CredentialEditor>,
}

impl CredentialsSheet {
    /// Construct a fresh sheet over `protocol` (if a Protocol is open).
    #[must_use]
    pub fn opening(protocol: Option<ProtocolSecretsContext>) -> Self {
        Self {
            protocol,
            ..Self::default()
        }
    }

    /// Open the inline **Add secret** form, optionally pre-seeding `suggested_env` and auto-binding
    /// on save.
    pub fn begin_add_single(
        &mut self,
        suggested_env: Option<String>,
        bind_to: Option<(PathBuf, String)>,
    ) {
        self.error = None;
        self.confirm_delete = None;
        self.binding_picker_for = None;
        let target = match bind_to {
            Some((dir, env)) => AddSingleTarget::BindProtocol(dir, env),
            None => AddSingleTarget::None,
        };
        self.editor = Some(CredentialEditor::AddSingle {
            label: String::new(),
            suggested_env: suggested_env.unwrap_or_default(),
            value: Zeroizing::new(String::new()),
            revealed: false,
            target,
        });
    }

    /// Open the **Add secret** inline form targeting an open operator form's
    /// in-memory secret picker rather than writing a Protocol binding immediately.
    pub fn begin_add_single_for_operator(&mut self, suggested_env: Option<String>) {
        self.error = None;
        self.confirm_delete = None;
        self.binding_picker_for = None;
        self.editor = Some(CredentialEditor::AddSingle {
            label: String::new(),
            suggested_env: suggested_env.unwrap_or_default(),
            value: Zeroizing::new(String::new()),
            revealed: false,
            target: AddSingleTarget::StageOperatorPick,
        });
    }

    /// Open the inline **Add credential set** form seeded with `template`'s default slots.
    pub fn begin_add_group(&mut self, template: GroupTemplate) {
        self.error = None;
        self.confirm_delete = None;
        self.binding_picker_for = None;
        self.editor = Some(CredentialEditor::AddGroup {
            label: String::new(),
            template,
            slots: default_slot_drafts(template),
            new_slot_name: String::new(),
        });
    }

    /// Open the inline **Edit** form for `entry` with all values masked by default (zero Keychain
    /// reads until the user explicitly clicks Reveal).
    pub fn begin_edit(&mut self, entry: &CredentialEntry) {
        self.error = None;
        self.confirm_delete = None;
        self.binding_picker_for = None;
        match &entry.kind {
            CredentialKind::Single { suggested_env, .. } => {
                self.editor = Some(CredentialEditor::EditSingle {
                    entry_id: entry.id.clone(),
                    label: entry.label.clone(),
                    suggested_env: suggested_env.clone().unwrap_or_default(),
                    value: Zeroizing::new(String::new()),
                    revealed: false,
                    edited: false,
                });
            }
            CredentialKind::Group { template, slots } => {
                let drafts = slots
                    .keys()
                    .map(|slot_name| SlotDraft {
                        name: slot_name.clone(),
                        value: Zeroizing::new(String::new()),
                        revealed: false,
                        existing: true,
                        edited: false,
                        removed: false,
                    })
                    .collect();
                self.editor = Some(CredentialEditor::EditGroup {
                    entry_id: entry.id.clone(),
                    label: entry.label.clone(),
                    template: *template,
                    slots: drafts,
                    new_slot_name: String::new(),
                });
            }
        }
    }

    /// Open the inline **Rename** form for `entry`.
    pub fn begin_rename(&mut self, entry: &CredentialEntry) {
        self.error = None;
        self.confirm_delete = None;
        self.binding_picker_for = None;
        self.editor = Some(CredentialEditor::Rename {
            entry_id: entry.id.clone(),
            label: entry.label.clone(),
        });
    }

    /// Close any open inline form, zeroising its draft secret buffers.
    pub fn clear_editor(&mut self) {
        self.editor = None;
    }

    /// Populate a revealed secret value into the active Edit form after an explicit Reveal click.
    pub fn apply_revealed_value(
        &mut self,
        entry_id: &str,
        slot: Option<&str>,
        value: Zeroizing<String>,
    ) {
        match &mut self.editor {
            Some(CredentialEditor::EditSingle {
                entry_id: id,
                value: draft_val,
                revealed,
                edited,
                ..
            }) if id == entry_id && slot.is_none() => {
                *draft_val = value;
                *revealed = true;
                *edited = false;
            }
            Some(CredentialEditor::EditGroup {
                entry_id: id,
                slots,
                ..
            }) if id == entry_id => {
                if let Some(target_slot) = slot {
                    if let Some(draft) = slots.iter_mut().find(|s| s.name == target_slot) {
                        draft.value = value;
                        draft.revealed = true;
                        draft.edited = false;
                    }
                }
            }
            _ => {}
        }
    }
}

fn default_slot_drafts(template: GroupTemplate) -> Vec<SlotDraft> {
    let defaults = template.default_slots();
    if defaults.is_empty() {
        return vec![SlotDraft {
            name: String::new(),
            value: Zeroizing::new(String::new()),
            revealed: false,
            existing: false,
            edited: false,
            removed: false,
        }];
    }
    defaults
        .iter()
        .map(|slot| SlotDraft {
            name: (*slot).to_string(),
            value: Zeroizing::new(String::new()),
            revealed: false,
            existing: false,
            edited: false,
            removed: false,
        })
        .collect()
}

/// Candidate credential target offered in the **This Protocol** Bind/Change chooser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindCandidate {
    pub entry_id: String,
    pub label: String,
    pub slot: Option<String>,
    pub detail: String,
    /// Lower rank sorts first (exact suggested env or matching group hint/slot).
    pub rank: u8,
}

/// List every saved credential target that can be bound to `row`, sorted with the best matches
/// first.
#[must_use]
pub fn bind_candidates_for_row(
    entries: &[CredentialEntry],
    row: &ProtocolSecretRow,
) -> Vec<BindCandidate> {
    let hints = row.group_hints();
    let slots_wanted = row.requested_slots();
    let mut out = Vec::new();
    for entry in entries {
        match &entry.kind {
            CredentialKind::Single { suggested_env, .. } => {
                let exact_env = suggested_env.as_deref() == Some(row.env_var.as_str());
                let detail = suggested_env.as_deref().map_or_else(
                    || "Single secret".to_string(),
                    |env| format!("Single secret \u{00b7} {env}"),
                );
                out.push(BindCandidate {
                    entry_id: entry.id.clone(),
                    label: entry.label.clone(),
                    slot: None,
                    detail,
                    rank: if exact_env { 0 } else { 2 },
                });
            }
            CredentialKind::Group { template, slots } => {
                let group_matches = hints.iter().any(|h| template.matches_group_hint(h));
                for slot_name in slots.keys() {
                    let slot_matches = slots_wanted.contains(&slot_name.as_str());
                    let rank = match (group_matches, slot_matches) {
                        (true, true) => 0,
                        (false, true) => 1,
                        (true, false) => 2,
                        (false, false) => 3,
                    };
                    out.push(BindCandidate {
                        entry_id: entry.id.clone(),
                        label: format!("{} ({slot_name})", entry.label),
                        slot: Some(slot_name.clone()),
                        detail: format!("{} \u{00b7} slot {slot_name}", template.label()),
                        rank,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.label.cmp(&b.label)));
    out
}

/// Draw the Credentials sheet body inside the window's modal layer.
#[must_use]
pub fn body(
    ui: &mut egui::Ui,
    sheet: &mut CredentialsSheet,
    vault: &CredentialsVault,
) -> Option<CredentialsAction> {
    body_with_databases(
        ui,
        sheet,
        vault,
        &crate::databases::SavedDatabases::in_memory(),
        None,
    )
}

/// Draw the Credentials sheet body with access to `databases` and any startup
/// `databases_load_error`.
#[must_use]
pub fn body_with_databases(
    ui: &mut egui::Ui,
    sheet: &mut CredentialsSheet,
    vault: &CredentialsVault,
    databases: &crate::databases::SavedDatabases,
    databases_load_error: Option<&str>,
) -> Option<CredentialsAction> {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let mut action: Option<CredentialsAction> = None;

    if let Some(load_err) = sheet.load_error.clone() {
        Callout::new(
            CalloutTone::Warning,
            "Credentials index could not be loaded",
        )
        .body(&format!(
            "{load_err} Changes are disabled so existing Keychain items and your index file are \
             not lost."
        ))
        .show(ui);
        ui.add_space(t.section_gap);
    }

    if let Some(err) = sheet.error.clone() {
        Callout::new(CalloutTone::Warning, "Could not update credentials")
            .body(&err)
            .show(ui);
        ui.add_space(t.section_gap);
    }

    // Inline delete confirmation pinned above the scroll area so it is always visible without
    // scrolling when deleting a bound credential.
    if let Some(confirm) = sheet.confirm_delete.clone() {
        let count = confirm.bound_protocols.len();
        let noun = if count == 1 { "Protocol" } else { "Protocols" };
        let names: Vec<String> = confirm
            .bound_protocols
            .iter()
            .map(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map_or_else(|| p.display().to_string(), str::to_string)
            })
            .collect();
        let body = format!(
            "Deleting '{}' will unbind it from {count} {noun} ({}). Secret values will be removed \
             from Keychain.",
            confirm.label,
            names.join(", ")
        );
        Callout::new(CalloutTone::Warning, "Delete bound credential?")
            .body(&body)
            .show(ui);
        ui.add_space(t.space[2]);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t.control_gap;
            if button(
                ui,
                Button::new("Delete anyway").weight(Weight::Primary).dense(),
            )
            .clicked
            {
                sheet.confirm_delete = None;
                action = Some(CredentialsAction::ConfirmDelete {
                    entry_id: confirm.entry_id,
                });
            }
            if button(ui, Button::new("Cancel").weight(Weight::Quiet).dense()).clicked {
                sheet.confirm_delete = None;
            }
        });
        ui.add_space(t.section_gap);
    }

    // Bounded scroll region so long credential lists or expanded forms never overflow narrow
    // viewports or starve ModalLayer's footer.
    let viewport_h = ui.ctx().content_rect().height();
    let max_h = (viewport_h * 0.65).clamp(220.0, 540.0);
    egui::ScrollArea::vertical()
        .id_salt("credentials-sheet-body")
        .max_height(max_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let show_protocol = sheet
                .protocol
                .as_ref()
                .is_some_and(|p| !p.rows.is_empty() || p.manifest_error.is_some());
            if show_protocol {
                draw_this_protocol_section(
                    ui,
                    sheet,
                    vault,
                    databases,
                    databases_load_error,
                    &mut action,
                );
                ui.add_space(t.section_gap);
                ui.separator();
                ui.add_space(t.section_gap);
            }

            let open_protocol = sheet
                .protocol
                .as_ref()
                .map(|p| (p.protocol_dir.as_path(), p.editable));
            draw_saved_databases_section(
                ui,
                databases,
                databases_load_error,
                sheet.load_error.as_deref(),
                open_protocol,
                &mut action,
            );
            ui.add_space(t.section_gap);
            ui.separator();
            ui.add_space(t.section_gap);

            draw_saved_credentials_section(
                ui,
                sheet,
                vault,
                databases,
                databases_load_error,
                &mut action,
            );
            ui.add_space(t.space[2]);
            ui.label(
                egui::RichText::new(
                    "Values stay in your Keychain on this Mac. Only environment-variable names \
                     are written to arcform.yaml.",
                )
                .small()
                .color(secondary),
            );
        });

    action
}

fn draw_this_protocol_section(
    ui: &mut egui::Ui,
    sheet: &mut CredentialsSheet,
    vault: &CredentialsVault,
    databases: &crate::databases::SavedDatabases,
    databases_load_error: Option<&str>,
    action: &mut Option<CredentialsAction>,
) {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let warn_ink = chrome::colour(meridian_design::viz::STATUS.warning);

    let Some(proto) = sheet.protocol.clone() else {
        return;
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("This Protocol").strong());
        ui.label(egui::RichText::new(&proto.protocol_name).color(secondary));
    });
    ui.add_space(t.space[1]);

    if let Some(err) = proto.manifest_error.as_deref() {
        Callout::new(CalloutTone::Warning, "Could not inspect Protocol secrets")
            .body(err)
            .show(ui);
        return;
    }

    ui.label(
        egui::RichText::new(
            "Bind each declared variable explicitly. Brightfield never injects Keychain items \
             by name match alone.",
        )
        .small()
        .color(secondary),
    );
    ui.add_space(t.space[2]);

    for row in &proto.rows {
        ui.push_id(&row.env_var, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(&row.env_var).monospace().strong());
                        let status_ink = match row.status {
                            ProtocolSecretStatus::Missing if row.required => warn_ink,
                            _ => secondary,
                        };
                        ui.label(
                            egui::RichText::new(row.status.display_label())
                                .small()
                                .color(status_ink),
                        );
                    });
                    let consumers = row.consumers_summary();
                    if !consumers.is_empty() {
                        ui.label(egui::RichText::new(consumers).small().color(secondary));
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = t.control_gap;
                    let degraded = sheet.load_error.is_some();
                    if row.status.is_bound() {
                        let mut unbind_btn = Button::new("Unbind").weight(Weight::Quiet).dense();
                        if degraded {
                            unbind_btn = unbind_btn.unavailable(DEGRADED_VAULT_REASON);
                        }
                        if button(ui, unbind_btn).clicked {
                            sheet.binding_picker_for = None;
                            *action = Some(CredentialsAction::UnbindProtocolVar {
                                protocol_dir: proto.protocol_dir.clone(),
                                env_var: row.env_var.clone(),
                            });
                        }
                    }
                    let is_connection_var = row.consumers.iter().any(|c| c.kind == "connection");
                    if !is_connection_var {
                        let pick_label = if row.status.is_bound() {
                            "Change"
                        } else {
                            "Bind"
                        };
                        let db_degraded = databases_load_error.is_some() || databases.is_degraded();
                        let mut pick_btn = Button::new(pick_label).dense();
                        if degraded {
                            pick_btn = pick_btn.unavailable(DEGRADED_VAULT_REASON);
                        } else if db_degraded {
                            pick_btn = pick_btn.unavailable(
                                "Saved databases could not be loaded, so database-owned \
                                 credentials cannot be identified safely.",
                            );
                        }
                        if button(ui, pick_btn).clicked && !degraded && !db_degraded {
                            if sheet.binding_picker_for.as_deref() == Some(row.env_var.as_str()) {
                                sheet.binding_picker_for = None;
                            } else {
                                sheet.binding_picker_for = Some(row.env_var.clone());
                            }
                        }
                    } else {
                        let add_db_reason = databases_load_error
                            .map(|_| "Saved databases could not be loaded.")
                            .or_else(|| sheet.load_error.as_deref().map(|_| DEGRADED_VAULT_REASON));
                        let mut add_db_btn = Button::new("Add database\u{2026}")
                            .weight(Weight::Quiet)
                            .dense();
                        if let Some(reason) = add_db_reason {
                            add_db_btn = add_db_btn.unavailable(reason);
                        }
                        if button(ui, add_db_btn).clicked && add_db_reason.is_none() {
                            *action = Some(CredentialsAction::OpenAddDatabase);
                        }
                    }
                });
            });

            if sheet.binding_picker_for.as_deref() == Some(row.env_var.as_str()) {
                ui.add_space(t.space[1]);
                ui.indent("bind-chooser", |ui| {
                    let mut candidates = bind_candidates_for_row(vault.entries(), row);
                    candidates.retain(|c| !databases.owns_credential(&c.entry_id));
                    if candidates.is_empty() {
                        ui.label(
                            egui::RichText::new("No saved credentials yet.")
                                .small()
                                .color(secondary),
                        );
                    } else {
                        for cand in candidates {
                            ui.horizontal_wrapped(|ui| {
                                if button(ui, Button::new(&cand.label).dense()).clicked {
                                    sheet.binding_picker_for = None;
                                    *action = Some(CredentialsAction::BindProtocolVar {
                                        protocol_dir: proto.protocol_dir.clone(),
                                        env_var: row.env_var.clone(),
                                        entry_id: cand.entry_id,
                                        slot: cand.slot,
                                    });
                                }
                                ui.label(
                                    egui::RichText::new(&cand.detail).small().color(secondary),
                                );
                            });
                        }
                    }
                    ui.add_space(t.space[1]);
                    ui.horizontal(|ui| {
                        if button(
                            ui,
                            Button::new("New secret\u{2026}")
                                .weight(Weight::Quiet)
                                .dense(),
                        )
                        .clicked
                        {
                            sheet.begin_add_single(
                                Some(row.env_var.clone()),
                                Some((proto.protocol_dir.clone(), row.env_var.clone())),
                            );
                        }
                        if button(ui, Button::new("Cancel").weight(Weight::Quiet).dense()).clicked {
                            sheet.binding_picker_for = None;
                        }
                    });
                });
            }
            ui.add_space(t.space[2]);
        });
    }
}

fn draw_saved_databases_section(
    ui: &mut egui::Ui,
    databases: &crate::databases::SavedDatabases,
    databases_load_error: Option<&str>,
    vault_load_error: Option<&str>,
    open_protocol: Option<(&Path, bool)>,
    action: &mut Option<CredentialsAction>,
) {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let add_db_reason = databases_load_error
        .map(|_| "Saved databases could not be loaded.")
        .or_else(|| vault_load_error.map(|_| DEGRADED_VAULT_REASON));

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Saved databases").strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut add_btn = Button::new("Add database\u{2026}").dense();
            if let Some(reason) = add_db_reason {
                add_btn = add_btn.unavailable(reason);
            }
            if button(ui, add_btn).clicked && add_db_reason.is_none() {
                *action = Some(CredentialsAction::OpenAddDatabase);
            }
        });
    });
    ui.add_space(t.space[1]);

    if let Some(err) = databases_load_error {
        Callout::new(CalloutTone::Warning, "Saved databases could not be loaded")
            .body(err)
            .show(ui);
        return;
    }

    if databases.entries().is_empty() {
        ui.label(
            egui::RichText::new(
                "No saved databases yet. Add a database to keep its password in Keychain and \
                 pin it to its address.",
            )
            .small()
            .color(secondary),
        );
        return;
    }

    let vault_degraded = vault_load_error.is_some();
    for db in databases.entries() {
        ui.push_id(("saved-db", &db.id), |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(&db.name).strong());
                    ui.label(
                        egui::RichText::new(crate::secrets::Address::of(&db.connection).summary())
                            .small()
                            .color(secondary),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = t.control_gap;
                    let mut delete_btn = Button::new("Delete").weight(Weight::Quiet).dense();
                    let mut edit_btn = Button::new("Edit").weight(Weight::Quiet).dense();
                    if vault_degraded {
                        delete_btn = delete_btn.unavailable(DEGRADED_VAULT_REASON);
                        edit_btn = edit_btn.unavailable(DEGRADED_VAULT_REASON);
                    }
                    if button(ui, delete_btn).clicked && !vault_degraded {
                        *action = Some(CredentialsAction::DeleteDatabase { id: db.id.clone() });
                    }
                    if button(ui, edit_btn).clicked && !vault_degraded {
                        *action = Some(CredentialsAction::EditDatabase { id: db.id.clone() });
                    }
                    if let Some((dir, editable)) = open_protocol {
                        let use_reason = if vault_degraded {
                            Some(DEGRADED_VAULT_REASON)
                        } else if !editable {
                            Some("Trust this Protocol before adding a database to it.")
                        } else {
                            None
                        };
                        let mut use_btn = Button::new("Use in this Protocol").dense();
                        if let Some(reason) = use_reason {
                            use_btn = use_btn.unavailable(reason);
                        }
                        if button(ui, use_btn).clicked && use_reason.is_none() {
                            *action = Some(CredentialsAction::UseDatabaseInProtocol {
                                id: db.id.clone(),
                                protocol_dir: dir.to_path_buf(),
                            });
                        }
                    }
                    let mut allow = db.allow_writing;
                    if ui.checkbox(&mut allow, "Allow writing").changed() {
                        *action = Some(CredentialsAction::SetDatabaseAllowWriting {
                            id: db.id.clone(),
                            allow_writing: allow,
                        });
                    }
                });
            });
            ui.add_space(t.space[1]);
        });
    }
}

fn draw_saved_credentials_section(
    ui: &mut egui::Ui,
    sheet: &mut CredentialsSheet,
    vault: &CredentialsVault,
    databases: &crate::databases::SavedDatabases,
    databases_load_error: Option<&str>,
    action: &mut Option<CredentialsAction>,
) {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Saved credentials").strong());
        let count_label = match vault.entries().len() {
            0 => "none".to_string(),
            1 => "1 saved".to_string(),
            n => format!("{n} saved"),
        };
        ui.label(egui::RichText::new(count_label).color(secondary));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t.control_gap;
            let degraded = sheet.load_error.is_some();
            let mut add_group_btn = Button::new("Add credential set").dense();
            let mut add_single_btn = Button::new("Add secret").dense();
            if degraded {
                add_group_btn = add_group_btn.unavailable(DEGRADED_VAULT_REASON);
                add_single_btn = add_single_btn.unavailable(DEGRADED_VAULT_REASON);
            }
            if button(ui, add_group_btn).clicked {
                sheet.begin_add_group(GroupTemplate::S3R2);
            }
            if button(ui, add_single_btn).clicked {
                sheet.begin_add_single(None, None);
            }
        });
    });
    ui.add_space(t.space[2]);

    // Active inline Add / Edit / Rename form.
    if sheet.editor.is_some() {
        draw_active_editor(ui, sheet, action);
        ui.add_space(t.section_gap);
    }

    if vault.entries().is_empty() {
        ui.label(
            egui::RichText::new(
                "No saved credentials yet. Add a single secret or a grouped credential set to \
                 store it in macOS Keychain.",
            )
            .color(secondary),
        );
        return;
    }

    for entry in vault.entries() {
        let bound_count = vault.protocols_binding_entry(&entry.id).len();
        ui.push_id(&entry.id, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(&entry.label).strong());
                        match &entry.kind {
                            CredentialKind::Single { suggested_env, .. } => {
                                if let Some(env) = suggested_env {
                                    ui.label(
                                        egui::RichText::new(env)
                                            .monospace()
                                            .small()
                                            .color(secondary),
                                    );
                                }
                            }
                            CredentialKind::Group { template, slots } => {
                                let slot_noun = if slots.len() == 1 { "slot" } else { "slots" };
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} \u{00b7} {} {slot_noun}",
                                        template.label(),
                                        slots.len()
                                    ))
                                    .small()
                                    .color(secondary),
                                );
                            }
                        }
                    });

                    let mut meta_parts = Vec::new();
                    match &entry.kind {
                        CredentialKind::Single { .. } => {
                            meta_parts.push("Single secret".to_string())
                        }
                        CredentialKind::Group { .. } => {
                            meta_parts.push("Credential set".to_string())
                        }
                    }
                    if bound_count > 0 {
                        let noun = if bound_count == 1 {
                            "Protocol"
                        } else {
                            "Protocols"
                        };
                        meta_parts.push(format!("Bound to {bound_count} {noun}"));
                    }
                    ui.label(
                        egui::RichText::new(meta_parts.join(" \u{00b7} "))
                            .small()
                            .color(secondary),
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = t.control_gap;
                    let degraded = sheet.load_error.is_some();
                    let db_degraded = databases_load_error.is_some();
                    let owned_by_db = databases.owns_credential(&entry.id);
                    let mut delete_btn = Button::new("Delete").weight(Weight::Quiet).dense();
                    let mut rename_btn = Button::new("Rename").weight(Weight::Quiet).dense();
                    let mut edit_btn = Button::new("Edit").dense();
                    if degraded {
                        delete_btn = delete_btn.unavailable(DEGRADED_VAULT_REASON);
                        rename_btn = rename_btn.unavailable(DEGRADED_VAULT_REASON);
                        edit_btn = edit_btn.unavailable(DEGRADED_VAULT_REASON);
                    } else if db_degraded {
                        delete_btn = delete_btn.unavailable(
                            "Saved databases could not be loaded, so database-owned credentials \
                             cannot be identified safely.",
                        );
                    } else if owned_by_db {
                        delete_btn = delete_btn.unavailable(
                            "Delete or edit this credential under Saved databases above.",
                        );
                    }
                    if button(ui, delete_btn).clicked && !degraded && !db_degraded && !owned_by_db {
                        *action = Some(CredentialsAction::RequestDelete {
                            entry_id: entry.id.clone(),
                        });
                    }
                    if button(ui, rename_btn).clicked && !degraded {
                        sheet.begin_rename(entry);
                    }
                    if button(ui, edit_btn).clicked && !degraded {
                        sheet.begin_edit(entry);
                    }
                    if matches!(entry.kind, CredentialKind::Group { .. }) {
                        let expanded = sheet.expanded_groups.contains(&entry.id);
                        let toggle_label = if expanded { "Hide slots" } else { "Show slots" };
                        if button(ui, Button::new(toggle_label).weight(Weight::Quiet).dense())
                            .clicked
                        {
                            if expanded {
                                sheet.expanded_groups.remove(&entry.id);
                            } else {
                                sheet.expanded_groups.insert(entry.id.clone());
                            }
                        }
                    }
                });
            });

            if let CredentialKind::Group { slots, .. } = &entry.kind {
                if sheet.expanded_groups.contains(&entry.id) {
                    ui.indent("group-slots", |ui| {
                        let names: Vec<&str> = slots.keys().map(String::as_str).collect();
                        ui.label(
                            egui::RichText::new(format!("Slots: {}", names.join(", ")))
                                .monospace()
                                .small()
                                .color(secondary),
                        );
                    });
                }
            }
            ui.add_space(t.space[2]);
        });
    }
}

fn draw_active_editor(
    ui: &mut egui::Ui,
    sheet: &mut CredentialsSheet,
    action: &mut Option<CredentialsAction>,
) {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let mut close_editor = false;
    let mut local_error: Option<String> = None;

    let Some(editor) = sheet.editor.as_mut() else {
        return;
    };

    match editor {
        CredentialEditor::AddSingle {
            label,
            suggested_env,
            value,
            revealed,
            target,
        } => {
            ui.label(egui::RichText::new("Add secret").strong());
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.label("Label");
                ui.add(
                    egui::TextEdit::singleline(label)
                        .hint_text("e.g. OpenAI personal")
                        .desired_width(240.0),
                );
            });
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.label("Env var hint");
                ui.add(
                    egui::TextEdit::singleline(suggested_env)
                        .hint_text("Optional, e.g. OPENAI_API_KEY")
                        .desired_width(240.0),
                );
            });
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.label("Value");
                ui.add(
                    egui::TextEdit::singleline(&mut **value)
                        .password(!*revealed)
                        .hint_text("Secret value (stored in Keychain)")
                        .desired_width(240.0),
                );
                let toggle = if *revealed { "Hide" } else { "Reveal" };
                if button(ui, Button::new(toggle).weight(Weight::Quiet).dense()).clicked {
                    *revealed = !*revealed;
                }
            });
            ui.add_space(t.space[2]);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.control_gap;
                if button(
                    ui,
                    Button::new("Save secret").weight(Weight::Primary).dense(),
                )
                .clicked
                {
                    let trimmed_env = suggested_env.trim();
                    if label.trim().is_empty() {
                        local_error = Some("Enter a label for this credential.".to_string());
                    } else if !trimmed_env.is_empty() && !is_valid_env_var_name(trimmed_env) {
                        local_error = Some(format!(
                            "'{trimmed_env}' is not a valid environment variable name."
                        ));
                    } else if value.trim().is_empty() {
                        local_error = Some("Enter a secret value.".to_string());
                    } else {
                        let env_opt = (!trimmed_env.is_empty()).then(|| trimmed_env.to_string());
                        *action = Some(CredentialsAction::AddSingle {
                            label: label.trim().to_string(),
                            suggested_env: env_opt,
                            value: value.clone(),
                            target: target.clone(),
                        });
                    }
                }
                if button(ui, Button::new("Cancel").weight(Weight::Quiet).dense()).clicked {
                    close_editor = true;
                }
            });
        }
        CredentialEditor::AddGroup {
            label,
            template,
            slots,
            new_slot_name,
        } => {
            ui.label(egui::RichText::new("Add credential set").strong());
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.label("Label");
                ui.add(
                    egui::TextEdit::singleline(label)
                        .hint_text("e.g. Work R2")
                        .desired_width(240.0),
                );
            });
            ui.add_space(t.space[1]);

            ui.horizontal_wrapped(|ui| {
                ui.label("Template");
                for &candidate in GroupTemplate::ALL {
                    let weight = if *template == candidate {
                        Weight::Primary
                    } else {
                        Weight::Quiet
                    };
                    if button(ui, Button::new(candidate.label()).weight(weight).dense()).clicked
                        && *template != candidate
                    {
                        *template = candidate;
                        *slots = default_slot_drafts(candidate);
                    }
                }
            });
            ui.add_space(t.space[1]);

            for (idx, slot) in slots.iter_mut().enumerate() {
                ui.push_id(idx, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut slot.name)
                                .hint_text("slot name")
                                .desired_width(120.0),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut *slot.value)
                                .password(!slot.revealed)
                                .hint_text("value")
                                .desired_width(180.0),
                        );
                        let toggle = if slot.revealed { "Hide" } else { "Reveal" };
                        if button(ui, Button::new(toggle).weight(Weight::Quiet).dense()).clicked {
                            slot.revealed = !slot.revealed;
                        }
                    });
                });
            }
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(new_slot_name)
                        .hint_text("Add custom slot")
                        .desired_width(140.0),
                );
                if button(ui, Button::new("Add slot").weight(Weight::Quiet).dense()).clicked {
                    let trimmed = new_slot_name.trim();
                    if is_valid_slot_name(trimmed) && !slots.iter().any(|s| s.name == trimmed) {
                        slots.push(SlotDraft {
                            name: trimmed.to_string(),
                            value: Zeroizing::new(String::new()),
                            revealed: false,
                            existing: false,
                            edited: false,
                            removed: false,
                        });
                        new_slot_name.clear();
                    } else {
                        local_error =
                            Some("Enter a unique slot name (letters, digits, _, -).".to_string());
                    }
                }
            });
            ui.add_space(t.space[2]);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.control_gap;
                if button(
                    ui,
                    Button::new("Save credential set")
                        .weight(Weight::Primary)
                        .dense(),
                )
                .clicked
                {
                    if label.trim().is_empty() {
                        local_error = Some("Enter a label for this credential set.".to_string());
                    } else {
                        match collect_valid_group_slots(slots) {
                            Ok(map) => {
                                *action = Some(CredentialsAction::AddGroup {
                                    label: label.trim().to_string(),
                                    template: *template,
                                    slot_values: map,
                                });
                            }
                            Err(msg) => {
                                local_error = Some(msg);
                            }
                        }
                    }
                }
                if button(ui, Button::new("Cancel").weight(Weight::Quiet).dense()).clicked {
                    close_editor = true;
                }
            });
        }
        CredentialEditor::EditSingle {
            entry_id,
            label,
            suggested_env,
            value,
            revealed,
            edited,
        } => {
            ui.label(egui::RichText::new("Edit secret").strong());
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.label("Label");
                ui.add(egui::TextEdit::singleline(label).desired_width(240.0));
            });
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.label("Env var hint");
                ui.add(
                    egui::TextEdit::singleline(suggested_env)
                        .hint_text("Optional, e.g. OPENAI_API_KEY")
                        .desired_width(240.0),
                );
            });
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.label("Value");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut **value)
                        .password(!*revealed)
                        .hint_text("Leave blank to keep stored value")
                        .desired_width(240.0),
                );
                if resp.changed() {
                    *edited = true;
                }
                if *revealed {
                    if button(ui, Button::new("Hide").weight(Weight::Quiet).dense()).clicked {
                        *revealed = false;
                        // Keep any user-edited value masked so Save changes still saves it; clear
                        // only an unedited value loaded by Reveal.
                        if !*edited {
                            *value = Zeroizing::new(String::new());
                        }
                    }
                } else if button(ui, Button::new("Reveal").weight(Weight::Quiet).dense()).clicked {
                    if *edited {
                        *revealed = true;
                    } else {
                        *action = Some(CredentialsAction::RevealSecret {
                            entry_id: entry_id.clone(),
                            slot: None,
                        });
                    }
                }
            });
            ui.add_space(t.space[2]);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.control_gap;
                if button(
                    ui,
                    Button::new("Save changes").weight(Weight::Primary).dense(),
                )
                .clicked
                {
                    let trimmed_env = suggested_env.trim();
                    if label.trim().is_empty() {
                        local_error = Some("Credential label must not be empty.".to_string());
                    } else if !trimmed_env.is_empty() && !is_valid_env_var_name(trimmed_env) {
                        local_error = Some(format!(
                            "'{trimmed_env}' is not a valid environment variable name."
                        ));
                    } else {
                        let single_value =
                            (*edited && !value.trim().is_empty()).then(|| value.clone());
                        let env_opt = (!trimmed_env.is_empty()).then(|| trimmed_env.to_string());
                        *action = Some(CredentialsAction::Update {
                            entry_id: entry_id.clone(),
                            update: CredentialUpdate {
                                label: Some(label.trim().to_string()),
                                suggested_env: Some(env_opt),
                                single_value,
                                group_slots: BTreeMap::new(),
                            },
                        });
                    }
                }
                if button(ui, Button::new("Cancel").weight(Weight::Quiet).dense()).clicked {
                    close_editor = true;
                }
            });
        }
        CredentialEditor::EditGroup {
            entry_id,
            label,
            template,
            slots,
            new_slot_name,
        } => {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Edit credential set").strong());
                ui.label(egui::RichText::new(template.label()).color(secondary));
            });
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.label("Label");
                ui.add(egui::TextEdit::singleline(label).desired_width(240.0));
            });
            ui.add_space(t.space[1]);

            let active_slot_count = slots.iter().filter(|s| !s.removed).count();
            for (idx, slot) in slots.iter_mut().enumerate() {
                if slot.removed {
                    continue;
                }
                ui.push_id(idx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&slot.name).monospace());
                        let hint = if slot.existing {
                            "Leave blank to keep stored value"
                        } else {
                            "New slot value"
                        };
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut *slot.value)
                                .password(!slot.revealed)
                                .hint_text(hint)
                                .desired_width(180.0),
                        );
                        if resp.changed() {
                            slot.edited = true;
                        }
                        if slot.revealed {
                            if button(ui, Button::new("Hide").weight(Weight::Quiet).dense()).clicked
                            {
                                slot.revealed = false;
                                if slot.existing && !slot.edited {
                                    slot.value = Zeroizing::new(String::new());
                                }
                            }
                        } else if button(ui, Button::new("Reveal").weight(Weight::Quiet).dense())
                            .clicked
                        {
                            if slot.existing && !slot.edited {
                                *action = Some(CredentialsAction::RevealSecret {
                                    entry_id: entry_id.clone(),
                                    slot: Some(slot.name.clone()),
                                });
                            } else {
                                slot.revealed = true;
                            }
                        }
                        if active_slot_count > 1
                            && button(ui, Button::new("Remove").weight(Weight::Quiet).dense())
                                .clicked
                        {
                            slot.removed = true;
                            slot.value = Zeroizing::new(String::new());
                        }
                    });
                });
            }
            ui.add_space(t.space[1]);

            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(new_slot_name)
                        .hint_text("Add slot")
                        .desired_width(140.0),
                );
                if button(ui, Button::new("Add slot").weight(Weight::Quiet).dense()).clicked {
                    let trimmed = new_slot_name.trim();
                    if is_valid_slot_name(trimmed)
                        && !slots.iter().any(|s| !s.removed && s.name == trimmed)
                    {
                        slots.push(SlotDraft {
                            name: trimmed.to_string(),
                            value: Zeroizing::new(String::new()),
                            revealed: false,
                            existing: false,
                            edited: false,
                            removed: false,
                        });
                        new_slot_name.clear();
                    } else {
                        local_error =
                            Some("Enter a unique slot name (letters, digits, _, -).".to_string());
                    }
                }
            });
            ui.add_space(t.space[2]);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.control_gap;
                if button(
                    ui,
                    Button::new("Save changes").weight(Weight::Primary).dense(),
                )
                .clicked
                {
                    if label.trim().is_empty() {
                        local_error = Some("Credential label must not be empty.".to_string());
                    } else {
                        let mut group_slots = BTreeMap::new();
                        for slot in slots.iter() {
                            if slot.removed {
                                if slot.existing {
                                    group_slots.insert(slot.name.clone(), None);
                                }
                            } else if (!slot.existing || slot.edited)
                                && !slot.value.trim().is_empty()
                            {
                                group_slots.insert(slot.name.clone(), Some(slot.value.clone()));
                            }
                        }
                        *action = Some(CredentialsAction::Update {
                            entry_id: entry_id.clone(),
                            update: CredentialUpdate {
                                label: Some(label.trim().to_string()),
                                suggested_env: None,
                                single_value: None,
                                group_slots,
                            },
                        });
                    }
                }
                if button(ui, Button::new("Cancel").weight(Weight::Quiet).dense()).clicked {
                    close_editor = true;
                }
            });
        }
        CredentialEditor::Rename { entry_id, label } => {
            ui.label(egui::RichText::new("Rename credential").strong());
            ui.add_space(t.space[1]);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(label).desired_width(240.0));
                if button(ui, Button::new("Save").weight(Weight::Primary).dense()).clicked {
                    if label.trim().is_empty() {
                        local_error = Some("Credential label must not be empty.".to_string());
                    } else {
                        *action = Some(CredentialsAction::Rename {
                            entry_id: entry_id.clone(),
                            label: label.trim().to_string(),
                        });
                    }
                }
                if button(ui, Button::new("Cancel").weight(Weight::Quiet).dense()).clicked {
                    close_editor = true;
                }
            });
        }
    }

    if let Some(err) = local_error {
        sheet.error = Some(err);
    }
    if close_editor {
        sheet.editor = None;
    }
}

/// Validate every non-empty slot draft (name syntax and uniqueness) before cloning values into the
/// map so a validation error leaves the user's typed values intact.
fn collect_valid_group_slots(
    slots: &[SlotDraft],
) -> Result<BTreeMap<String, Zeroizing<String>>, String> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut non_empty = Vec::new();
    for slot in slots {
        if slot.value.trim().is_empty() {
            continue;
        }
        let name = slot.name.trim();
        if !is_valid_slot_name(name) {
            return Err(format!("Invalid slot name '{name}'."));
        }
        if !seen.insert(name) {
            return Err(format!("Duplicate slot name '{name}'."));
        }
        non_empty.push((name, &slot.value));
    }
    if non_empty.is_empty() {
        return Err("Enter at least one non-empty slot value.".to_string());
    }
    Ok(non_empty
        .into_iter()
        .map(|(name, val)| (name.to_string(), val.clone()))
        .collect())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::secrets::MemorySecretStore;

    #[test]
    fn bind_candidates_rank_exact_env_and_matching_group_slot_first() {
        let store = Arc::new(MemorySecretStore::new());
        let mut vault = CredentialsVault::in_memory(store);
        vault
            .add_single("Other key", Some("OTHER_KEY".into()), "val-1")
            .expect("add other");
        vault
            .add_single("OpenAI key", Some("OPENAI_API_KEY".into()), "val-2")
            .expect("add openai");
        let mut r2_slots = BTreeMap::new();
        r2_slots.insert("key_id".into(), "id-1".into());
        r2_slots.insert("secret".into(), "sec-1".into());
        vault
            .add_group("Work R2", GroupTemplate::S3R2, &r2_slots)
            .expect("add r2");

        let openai_row = ProtocolSecretRow {
            env_var: "OPENAI_API_KEY".into(),
            required: true,
            consumers: vec![arc::spec::SecretConsumer {
                step_name: "summarise".into(),
                kind: "step".into(),
                slot: "api_key".into(),
                group_hint: Some("ai".into()),
            }],
            status: ProtocolSecretStatus::Missing,
        };
        let cands = bind_candidates_for_row(vault.entries(), &openai_row);
        assert_eq!(cands[0].label, "OpenAI key");

        let r2_row = ProtocolSecretRow {
            env_var: "LAKE_SECRET".into(),
            required: true,
            consumers: vec![arc::spec::SecretConsumer {
                step_name: "fetch".into(),
                kind: "step".into(),
                slot: "secret".into(),
                group_hint: Some("s3_r2".into()),
            }],
            status: ProtocolSecretStatus::Missing,
        };
        let r2_cands = bind_candidates_for_row(vault.entries(), &r2_row);
        assert_eq!(r2_cands[0].label, "Work R2 (secret)");
        assert_eq!(r2_cands[0].slot.as_deref(), Some("secret"));
    }

    #[test]
    fn status_display_labels_match_expected_copy() {
        assert_eq!(
            ProtocolSecretStatus::Keychain {
                entry_id: "1".into(),
                label: "Work R2".into(),
                slot: Some("secret".into()),
                env_overrides: false,
            }
            .display_label(),
            "Keychain: Work R2 (secret)"
        );
        assert_eq!(
            ProtocolSecretStatus::Keychain {
                entry_id: "2".into(),
                label: "OpenAI".into(),
                slot: None,
                env_overrides: false,
            }
            .display_label(),
            "Keychain: OpenAI"
        );
        assert_eq!(ProtocolSecretStatus::Dotenv.display_label(), ".env");
        assert_eq!(
            ProtocolSecretStatus::Environment.display_label(),
            "Environment"
        );
        assert_eq!(ProtocolSecretStatus::Missing.display_label(), "Missing");
    }

    #[test]
    fn collect_valid_group_slots_rejects_invalid_and_duplicate_names_without_clearing_drafts() {
        let drafts = vec![
            SlotDraft {
                name: "key_id".into(),
                value: Zeroizing::new("AKIA123".into()),
                revealed: false,
                existing: false,
                edited: true,
                removed: false,
            },
            SlotDraft {
                name: "bad slot".into(),
                value: Zeroizing::new("secret-val".into()),
                revealed: false,
                existing: false,
                edited: true,
                removed: false,
            },
        ];
        let err = collect_valid_group_slots(&drafts).expect_err("invalid slot name must fail");
        assert!(err.contains("bad slot"), "{err}");
        assert_eq!(drafts[0].value.as_str(), "AKIA123");
        assert_eq!(drafts[1].value.as_str(), "secret-val");

        let dup_drafts = vec![
            SlotDraft {
                name: "key_id".into(),
                value: Zeroizing::new("AKIA123".into()),
                revealed: false,
                existing: false,
                edited: true,
                removed: false,
            },
            SlotDraft {
                name: "key_id".into(),
                value: Zeroizing::new("AKIA456".into()),
                revealed: false,
                existing: false,
                edited: true,
                removed: false,
            },
        ];
        let dup_err = collect_valid_group_slots(&dup_drafts).expect_err("duplicate slot must fail");
        assert!(dup_err.contains("Duplicate slot name"), "{dup_err}");
    }
}

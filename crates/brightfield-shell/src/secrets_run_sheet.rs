//! **Secrets for this run**: the sheet a Run raises when a step it would execute reads a secret
//! that nothing supplies.
//!
//! It lists each missing secret, the steps that read it, and three ways to supply it:
//!
//! - **Bind saved**: pick a saved credential, recorded as an explicit binding of this Protocol in
//!   `credentials.json`, so later runs use it without asking.
//! - **Save new**: type a value and a label; it is saved to the Keychain and bound.
//! - **Use once**: type a value held in memory for this run only, handed to `arc` over stdin and
//!   wiped once written.
//!
//! Secrets whose consumers share a `group_hint` (the key id, secret and account of one R2 bucket,
//! say) are drawn together, and a saved credential set of that kind binds the group in one click
//! (`run_gate_groups_sibling_slots_and_binds_a_saved_set_in_one_click`). **Continue & run** goes
//! on once each secret has an answer; **Cancel** and Esc leave the Protocol unrun, writing
//! nothing to the Keychain or `credentials.json` beyond what a failed Continue & run had already
//! saved, which the sheet then shows as bound.

use std::path::PathBuf;

use brightfield_workbench::chrome;
use meridian_design::semantic;
use meridian_egui::{button, Button, Callout, CalloutTone, MeridianUi as _, Weight};
use zeroize::Zeroizing;

use crate::credentials_sheet::{bind_candidates_for_row, ProtocolSecretRow, ProtocolSecretStatus};
use crate::databases::SavedDatabases;
use crate::secret_check::CheckEntry;
use crate::secrets::{
    unallowed_readers, withheld, Address, CredentialKind, CredentialsVault, GroupTemplate, Withheld,
};

/// The sheet's title.
pub const TITLE: &str = "Secrets for this run";

/// The sheet's button that supplies the secrets and runs.
pub const CONTINUE_AND_RUN: &str = "Continue & run";

/// The canvas banner's button that runs, asking for the missing secrets first.
pub const CONFIGURE_AND_RUN: &str = "Configure & run";

/// Why **Continue & run** is greyed while a secret has no answer.
pub const INCOMPLETE_REASON: &str = "Supply every secret first: bind a saved one, save a new \
     one, or enter one for this run.";

/// The longest the sheet's list grows before it scrolls, so the footer stays on a short window.
const LIST_HEIGHT_BUDGET: f32 = 360.0;

/// How one secret is supplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Bind a saved credential.
    Bind,
    /// Save a new single secret to the Keychain and bind it.
    SaveNew,
    /// Use a value for this run only.
    Once,
    /// Allow the named additional readers on this database password's existing grant.
    AllowReaders,
    /// Use a saved database for this connection, recording a fresh address-pinned grant.
    UseDatabase,
}

/// A saved credential picked for a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub entry_id: String,
    pub slot: Option<String>,
    pub label: String,
}

/// One missing secret on the sheet. Values are zeroised when the row drops.
pub struct SecretRow {
    pub env_var: String,
    /// Where it is read, as `arc` says it (`step:fetch`).
    pub consumers: Vec<String>,
    /// The slot its first consumer fills (`secret`, `api_key`).
    pub slot: Option<String>,
    pub group_hint: Option<String>,
    pub mode: Mode,
    pub picked: Option<Picked>,
    /// The label a new saved secret takes.
    pub label: String,
    /// A typed value, for Save new or Use once.
    pub value: Zeroizing<String>,
    pub revealed: bool,
    /// Why an existing database binding was withheld, when one was.
    pub withheld: Option<Withheld>,
    /// Unallowed readers to add to the grant when [`Mode::AllowReaders`] is chosen.
    pub unallowed_readers: Vec<String>,
    /// Explicit confirmation required before [`Mode::AllowReaders`] marks the row answered.
    pub allow_confirmed: bool,
    /// Connection name in `arcform.yaml` if this variable belongs to one.
    pub connection_name: Option<String>,
    /// Current normalised address of `connection_name` in `arcform.yaml`, if present.
    pub connection_address: Option<Address>,
    /// Saved database ID chosen under [`Mode::UseDatabase`].
    pub picked_database: Option<String>,
}

impl std::fmt::Debug for SecretRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretRow")
            .field("env_var", &self.env_var)
            .field("mode", &self.mode)
            .field("picked", &self.picked)
            .field("value", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl SecretRow {
    fn from_entry(entry: &CheckEntry) -> Self {
        // The consumer that groups the row gives its slot and hint, so a variable also read by a
        // lone step still binds as the slot of its credential set.
        let first = entry
            .consumers
            .iter()
            .find(|c| c.group_hint.as_deref().is_some_and(|h| h != "single"))
            .or_else(|| entry.consumers.first());
        let connection_name = entry.consumers.iter().find_map(|c| {
            c.where_used
                .strip_prefix("connection:")
                .or_else(|| c.where_used.strip_prefix("connections."))
                .map(str::to_string)
        });
        let initial_mode = if connection_name.is_some() {
            Mode::Once
        } else {
            Mode::Bind
        };
        Self {
            env_var: entry.env_var.clone(),
            consumers: entry
                .consumers
                .iter()
                .map(|c| c.where_used.clone())
                .collect(),
            slot: first.map(|c| c.slot.clone()).filter(|s| !s.is_empty()),
            group_hint: first.and_then(|c| c.group_hint.clone()),
            mode: initial_mode,
            picked: None,
            label: entry.env_var.clone(),
            value: Zeroizing::new(String::new()),
            revealed: false,
            withheld: None,
            unallowed_readers: Vec::new(),
            allow_confirmed: false,
            connection_name,
            connection_address: None,
            picked_database: None,
        }
    }

    /// Whether this row has an answer for the mode it is in.
    #[must_use]
    pub fn is_answered(&self) -> bool {
        match self.mode {
            Mode::Bind => self.connection_name.is_none() && self.picked.is_some(),
            Mode::SaveNew => {
                self.connection_name.is_none()
                    && !self.value.trim().is_empty()
                    && !self.label.trim().is_empty()
            }
            Mode::Once => !self.value.trim().is_empty(),
            Mode::AllowReaders => self.allow_confirmed && !self.unallowed_readers.is_empty(),
            Mode::UseDatabase => self.picked_database.is_some(),
        }
    }

    /// The row as the Credentials sheet's binding chooser reads one.
    fn as_protocol_row(&self) -> ProtocolSecretRow {
        ProtocolSecretRow {
            env_var: self.env_var.clone(),
            required: true,
            consumers: vec![arc::spec::SecretConsumer {
                step_name: self.consumers.join(", "),
                kind: "step".to_string(),
                slot: self.slot.clone().unwrap_or_default(),
                group_hint: self.group_hint.clone(),
            }],
            status: ProtocolSecretStatus::Missing,
        }
    }
}

/// Missing secrets drawn together: those sharing a `group_hint`, or one alone.
#[derive(Debug)]
pub struct SecretGroup {
    /// The hint the rows share, when two or more do.
    pub hint: Option<String>,
    /// Where the rows are read and the hint they share: the slots of one credential set.
    key: Option<(String, String)>,
    pub rows: Vec<SecretRow>,
}

/// What groups `entry` with its siblings: the place of its first consumer that carries a
/// credential-set hint, and that hint. The `single` hint arc gives a lone variable groups
/// nothing, and two sets of one kind read in different places stay apart.
fn group_key(entry: &CheckEntry) -> Option<(String, String)> {
    entry.consumers.iter().find_map(|c| {
        c.group_hint
            .as_deref()
            .filter(|hint| *hint != "single")
            .map(|hint| (c.where_used.clone(), hint.to_string()))
    })
}

/// What the sheet's buttons ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretsRunAction {
    ContinueAndRun,
    Cancel,
    ManageCredentials,
    AddDatabase,
}

/// The sheet's state.
#[derive(Debug)]
pub struct SecretsRunSheet {
    pub protocol_dir: PathBuf,
    pub groups: Vec<SecretGroup>,
    /// Why the last Continue & run did not go on (a Keychain or index write that failed).
    pub error: Option<String>,
}

impl SecretsRunSheet {
    /// The sheet for a run of the Protocol in `dir` missing `missing`, grouping secrets whose
    /// consumers share a hint, in the order `arc` reported them.
    #[must_use]
    pub fn new(protocol_dir: PathBuf, missing: &[&CheckEntry]) -> Self {
        let mut groups: Vec<SecretGroup> = Vec::new();
        for entry in missing {
            let row = SecretRow::from_entry(entry);
            let key = group_key(entry);
            let shares = key.is_some()
                && missing
                    .iter()
                    .filter(|other| group_key(other) == key)
                    .count()
                    > 1;
            if shares {
                if let Some(group) = groups.iter_mut().find(|g| g.key == key) {
                    group.rows.push(row);
                    continue;
                }
                groups.push(SecretGroup {
                    hint: key.as_ref().map(|(_, hint)| hint.clone()),
                    key,
                    rows: vec![row],
                });
            } else {
                groups.push(SecretGroup {
                    hint: None,
                    key: None,
                    rows: vec![row],
                });
            }
        }
        Self {
            protocol_dir,
            groups,
            error: None,
        }
    }

    /// Like [`Self::new`], also annotating rows whose existing database binding
    /// was withheld by [`crate::secrets::withheld`] so the sheet explains why
    /// and offers allowing the reader or picking a saved database.
    #[must_use]
    pub fn with_context(
        protocol_dir: PathBuf,
        missing: &[&CheckEntry],
        vault: &CredentialsVault,
        databases: &SavedDatabases,
    ) -> Self {
        let mut sheet = Self::new(protocol_dir.clone(), missing);
        let Ok(manifest) = arc::spec::Manifest::load(&protocol_dir) else {
            return sheet;
        };
        let bindings = vault.bindings_for_protocol(&protocol_dir);
        for row in sheet.groups.iter_mut().flat_map(|g| &mut g.rows) {
            if let Some(conn_name) = row.connection_name.as_deref() {
                row.connection_address = manifest.connections.get(conn_name).map(Address::of);
            }
            if let Some(binding) = bindings.and_then(|m| m.get(&row.env_var)) {
                let reason = withheld(binding, &manifest, &row.env_var, databases);
                if matches!(reason, Some(Withheld::AlsoReadBy { .. })) {
                    row.unallowed_readers = unallowed_readers(binding, &manifest, &row.env_var);
                }
                row.withheld = reason;
            }
            if databases.is_degraded() {
                row.mode = Mode::Once;
            } else if row.connection_name.is_some() {
                let has_matching_db = row.connection_address.as_ref().is_some_and(|addr| {
                    databases
                        .entries()
                        .iter()
                        .any(|db| db_matches_row_slot(db, row, vault, Some(addr)))
                });
                row.mode = if matches!(row.withheld, Some(Withheld::AlsoReadBy { .. }))
                    && !row.unallowed_readers.is_empty()
                {
                    Mode::AllowReaders
                } else if has_matching_db {
                    Mode::UseDatabase
                } else {
                    Mode::Once
                };
            }
        }
        sheet
    }

    /// Every row, group by group.
    pub fn rows(&self) -> impl Iterator<Item = &SecretRow> {
        self.groups.iter().flat_map(|g| &g.rows)
    }

    /// The row for `env_var`, to answer it.
    pub fn row_mut(&mut self, env_var: &str) -> Option<&mut SecretRow> {
        self.groups
            .iter_mut()
            .flat_map(|g| &mut g.rows)
            .find(|row| row.env_var == env_var)
    }

    /// The names of the secrets the sheet asks for, in its order.
    #[must_use]
    pub fn env_vars(&self) -> Vec<String> {
        self.rows().map(|r| r.env_var.clone()).collect()
    }

    /// Whether every secret has an answer: what lets Continue & run go on.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.rows().all(SecretRow::is_answered)
    }
}

/// The saved credential sets that can bind every row of `group` at once: a set of the group's
/// kind holding a slot for each row, excluding credentials owned by a saved database.
fn group_candidates<'a>(
    vault: &'a CredentialsVault,
    databases: &SavedDatabases,
    group: &SecretGroup,
) -> Vec<(&'a str, &'a str, GroupTemplate)> {
    let Some(hint) = group.hint.as_deref() else {
        return Vec::new();
    };
    vault
        .entries()
        .iter()
        .filter(|entry| !databases.owns_credential(&entry.id))
        .filter_map(|entry| match &entry.kind {
            CredentialKind::Group { template, slots }
                if *template != GroupTemplate::Custom
                    && template.matches_group_hint(hint)
                    && group.rows.iter().all(|row| {
                        row.slot
                            .as_ref()
                            .is_some_and(|slot| slots.contains_key(slot))
                    }) =>
            {
                Some((entry.id.as_str(), entry.label.as_str(), *template))
            }
            _ => None,
        })
        .collect()
}

/// Bind each row of `group` to the slot of the saved set `entry_id` it fills.
fn bind_group(group: &mut SecretGroup, entry_id: &str, label: &str) {
    for row in &mut group.rows {
        row.mode = Mode::Bind;
        row.picked = Some(Picked {
            entry_id: entry_id.to_string(),
            slot: row.slot.clone(),
            label: format!("{label} ({})", row.slot.as_deref().unwrap_or_default()),
        });
    }
}

impl SecretsRunSheet {
    /// Bind the rows of the group sharing `hint` to the saved set `entry_id`, as its one-click
    /// button does. Answers whether a group took it.
    pub fn bind_group_to(&mut self, vault: &CredentialsVault, hint: &str, entry_id: &str) -> bool {
        self.bind_group_to_with_databases(vault, &SavedDatabases::in_memory(), hint, entry_id)
    }

    /// Like [`Self::bind_group_to`], also excluding credentials owned by a saved database.
    pub fn bind_group_to_with_databases(
        &mut self,
        vault: &CredentialsVault,
        databases: &SavedDatabases,
        hint: &str,
        entry_id: &str,
    ) -> bool {
        let Some(group) = self
            .groups
            .iter_mut()
            .find(|g| g.hint.as_deref() == Some(hint))
        else {
            return false;
        };
        if group.rows.iter().any(|r| r.connection_name.is_some()) {
            return false;
        }
        let Some((id, label, _)) = group_candidates(vault, databases, group)
            .into_iter()
            .find(|(id, _, _)| *id == entry_id)
        else {
            return false;
        };
        let (id, label) = (id.to_string(), label.to_string());
        bind_group(group, &id, &label);
        true
    }
}

/// Draw the sheet's body.
#[must_use]
pub fn body(
    ui: &mut egui::Ui,
    sheet: &mut SecretsRunSheet,
    vault: &CredentialsVault,
) -> Option<SecretsRunAction> {
    body_with_databases(ui, sheet, vault, &SavedDatabases::in_memory())
}

/// Draw the sheet's body with access to `databases` so withheld database
/// passwords can offer choosing a saved database or allowing a reader.
#[must_use]
pub fn body_with_databases(
    ui: &mut egui::Ui,
    sheet: &mut SecretsRunSheet,
    vault: &CredentialsVault,
    databases: &SavedDatabases,
) -> Option<SecretsRunAction> {
    let t = ui.tokens();
    let sem = semantic(ui.visuals().dark_mode);
    let secondary = chrome::colour(sem.text.secondary);
    let mut action = None;

    ui.label(
        "Steps this run executes read secrets nothing supplies yet. Values stay in your \
         Keychain or in memory for this run; arcform.yaml keeps only their names.",
    );
    ui.add_space(t.section_gap);
    if let Some(err) = sheet.error.clone() {
        Callout::new(CalloutTone::Warning, "Could not save these secrets")
            .body(&err)
            .show(ui);
        ui.add_space(t.section_gap);
    }

    egui::ScrollArea::vertical()
        .max_height(LIST_HEIGHT_BUDGET)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (gi, group) in sheet.groups.iter_mut().enumerate() {
                ui.push_id(("secret-group", gi), |ui| {
                    let is_connection_group =
                        group.rows.iter().any(|r| r.connection_name.is_some());
                    if group.hint.is_some() && !is_connection_group {
                        let sets = group_candidates(vault, databases, group);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Credential set \u{b7} {}",
                                    group.hint.as_deref().unwrap_or_default()
                                ))
                                .strong(),
                            );
                        });
                        let mut chosen = None;
                        ui.horizontal_wrapped(|ui| {
                            for (id, label, template) in &sets {
                                if button(
                                    ui,
                                    Button::new(&format!("Bind {label} ({})", template.label()))
                                        .dense(),
                                )
                                .clicked
                                {
                                    chosen = Some(((*id).to_string(), (*label).to_string()));
                                }
                            }
                        });
                        if let Some((id, label)) = chosen {
                            bind_group(group, &id, &label);
                        }
                        ui.add_space(t.space[1]);
                    }
                    let mut synced_db_pick: Option<(String, String)> = None;
                    for (ri, row) in group.rows.iter_mut().enumerate() {
                        let prev_pick = row.picked_database.clone();
                        ui.push_id(ri, |ui| {
                            if let Some(row_action) = row_ui(ui, row, vault, databases, secondary) {
                                action = Some(row_action);
                            }
                        });
                        if row.picked_database != prev_pick {
                            if let (Some(conn), Some(db_id)) =
                                (row.connection_name.as_ref(), row.picked_database.as_ref())
                            {
                                synced_db_pick = Some((conn.clone(), db_id.clone()));
                            }
                        }
                        ui.add_space(t.space[2]);
                    }
                    if let Some((conn_name, db_id)) = synced_db_pick {
                        if let Some(db) = databases.get(&db_id) {
                            for row in &mut group.rows {
                                if row.mode == Mode::UseDatabase
                                    && row.connection_name.as_deref() == Some(conn_name.as_str())
                                    && db_matches_row_slot(
                                        db,
                                        row,
                                        vault,
                                        row.connection_address.as_ref(),
                                    )
                                {
                                    row.picked_database = Some(db_id.clone());
                                }
                            }
                        }
                    }
                });
                ui.separator();
            }
        });

    ui.add_space(t.section_gap);
    let complete = sheet.is_complete();
    ui.horizontal(|ui| {
        if button(ui, Button::new("Cancel").weight(Weight::Quiet)).clicked {
            action = Some(SecretsRunAction::Cancel);
        }
        if button(
            ui,
            Button::new(crate::credentials_sheet::MANAGE_LABEL).weight(Weight::Quiet),
        )
        .clicked
        {
            action = Some(SecretsRunAction::ManageCredentials);
        }
        let mut go = Button::new(CONTINUE_AND_RUN).weight(Weight::Primary);
        if !complete {
            go = go.unavailable(INCOMPLETE_REASON);
        }
        let drawn = button(ui, go);
        if let (Some(anchor), false) = (drawn.pointed_unavailable, complete) {
            let _ = meridian_egui::Popover::show_reason(
                ui.ctx(),
                "secrets-run-continue-reason",
                anchor,
                INCOMPLETE_REASON,
                None,
            );
        }
        if drawn.clicked && complete {
            action = Some(SecretsRunAction::ContinueAndRun);
        }
    });
    action
}

/// One secret's row: its name, where it is read, and the ways to supply it.
fn row_ui(
    ui: &mut egui::Ui,
    row: &mut SecretRow,
    vault: &CredentialsVault,
    databases: &SavedDatabases,
    secondary: egui::Color32,
) -> Option<SecretsRunAction> {
    let mut row_action = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(&row.env_var).monospace().strong());
        if !row.consumers.is_empty() {
            ui.label(
                egui::RichText::new(row.consumers.join(", "))
                    .small()
                    .color(secondary),
            );
        }
    });
    let db_degraded = databases.is_degraded();
    if !db_degraded {
        if let Some(reason) = &row.withheld {
            Callout::new(CalloutTone::Warning, "Saved password withheld")
                .body(&reason.description())
                .show(ui);
        }
    }
    let can_allow_readers = !db_degraded
        && matches!(row.withheld, Some(Withheld::AlsoReadBy { .. }))
        && !row.unallowed_readers.is_empty();
    let can_use_database = !db_degraded && row.connection_name.is_some();
    let mut modes: Vec<(Mode, String)> = Vec::new();
    if can_allow_readers {
        let label = format!("Allow {}", row.unallowed_readers.join(", "));
        modes.push((Mode::AllowReaders, label));
    }
    if can_use_database {
        modes.push((Mode::UseDatabase, "Use saved database".to_string()));
    }
    if !db_degraded && row.connection_name.is_none() {
        modes.push((Mode::Bind, "Bind saved".to_string()));
        modes.push((Mode::SaveNew, "Save new".to_string()));
    }
    modes.push((Mode::Once, "Use once".to_string()));
    if db_degraded {
        ui.label(
            egui::RichText::new(
                "Saved databases could not be loaded; enter a value for this run instead.",
            )
            .small()
            .color(secondary),
        );
    }

    // Ensure a connection row never stays on a hidden mode.
    if !modes.iter().any(|(m, _)| *m == row.mode) {
        row.mode = modes[0].0;
    }

    ui.horizontal_wrapped(|ui| {
        for (mode, name) in &modes {
            if ui.selectable_label(row.mode == *mode, name).clicked() && row.mode != *mode {
                row.mode = *mode;
                row.value = Zeroizing::new(String::new());
                row.revealed = false;
            }
        }
    });
    match row.mode {
        Mode::AllowReaders => {
            ui.checkbox(
                &mut row.allow_confirmed,
                format!(
                    "Allow {} to read {} on this Protocol",
                    row.unallowed_readers.join(", "),
                    row.env_var
                ),
            );
        }
        Mode::UseDatabase => {
            let matching: Vec<_> = databases
                .entries()
                .iter()
                .filter(|db| db_matches_row_slot(db, row, vault, row.connection_address.as_ref()))
                .collect();
            if matching.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "No saved database matches this address. Add a database for this address \
                         or enter a value for this run.",
                    )
                    .small()
                    .color(secondary),
                );
                if button(
                    ui,
                    Button::new("Add database\u{2026}")
                        .weight(Weight::Quiet)
                        .dense(),
                )
                .clicked
                {
                    row_action = Some(SecretsRunAction::AddDatabase);
                }
            } else {
                for db in matching {
                    let picked = row.picked_database.as_deref() == Some(db.id.as_str());
                    let detail = Address::of(&db.connection).summary();
                    ui.horizontal_wrapped(|ui| {
                        if ui.selectable_label(picked, &db.name).clicked() {
                            row.picked_database = Some(db.id.clone());
                        }
                        ui.label(egui::RichText::new(detail).small().color(secondary));
                    });
                }
            }
        }
        Mode::Bind => {
            let mut candidates = bind_candidates_for_row(vault.entries(), &row.as_protocol_row());
            candidates.retain(|c| !databases.owns_credential(&c.entry_id));
            if candidates.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "No saved credentials yet. Save a new one, or use one for this run.",
                    )
                    .small()
                    .color(secondary),
                );
            }
            for cand in candidates {
                let picked = row
                    .picked
                    .as_ref()
                    .is_some_and(|p| p.entry_id == cand.entry_id && p.slot == cand.slot);
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(picked, &cand.label).clicked() {
                        row.picked = Some(Picked {
                            entry_id: cand.entry_id.clone(),
                            slot: cand.slot.clone(),
                            label: cand.label.clone(),
                        });
                    }
                    ui.label(egui::RichText::new(&cand.detail).small().color(secondary));
                });
            }
        }
        Mode::SaveNew => {
            ui.horizontal(|ui| {
                ui.label("Label");
                ui.add(egui::TextEdit::singleline(&mut row.label).desired_width(200.0));
            });
            value_field(ui, row, "Value saved to your Keychain");
        }
        Mode::Once => value_field(ui, row, "Value for this run only"),
    }
    row_action
}

/// Whether saved database `db` matches `expected_addr` (when known) and holds
/// the Keychain slot required by `row`.
fn db_matches_row_slot(
    db: &crate::databases::SavedDatabase,
    row: &SecretRow,
    vault: &CredentialsVault,
    expected_addr: Option<&Address>,
) -> bool {
    if expected_addr.is_some_and(|addr| Address::of(&db.connection) != *addr) {
        return false;
    }
    let Some(cid) = db.credential.as_deref() else {
        return false;
    };
    let Some(entry) = vault.entry(cid) else {
        return false;
    };
    let target_slot = row.slot.as_deref().unwrap_or("password");
    crate::databases::credential_slots_for_type(db.connection.r#type, entry)
        .into_iter()
        .any(|(arc_slot, _)| arc_slot == target_slot)
}

/// A masked value field with its Reveal switch.
fn value_field(ui: &mut egui::Ui, row: &mut SecretRow, hint: &str) {
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut *row.value)
                .password(!row.revealed)
                .hint_text(hint)
                .desired_width(240.0),
        );
        let label = if row.revealed { "Hide" } else { "Reveal" };
        if button(ui, Button::new(label).weight(Weight::Quiet).dense()).clicked {
            row.revealed = !row.revealed;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use crate::secret_check::CheckConsumer;
    use crate::secrets::MemorySecretStore;

    fn entry(env: &str, slot: &str, hint: Option<&str>) -> CheckEntry {
        CheckEntry {
            env_var: env.to_string(),
            required: true,
            sensitive: true,
            present: false,
            consumers: vec![CheckConsumer {
                where_used: "step:fetch".to_string(),
                slot: slot.to_string(),
                group_hint: hint.map(str::to_string),
            }],
        }
    }

    fn entry_at(env: &str, slot: &str, hint: &str, at: &str) -> CheckEntry {
        let mut e = entry(env, slot, Some(hint));
        e.consumers[0].where_used = at.to_string();
        e
    }

    #[test]
    fn lone_variables_and_two_sets_of_one_kind_do_not_group_together() {
        let a = entry_at("TOKEN_A", "env", "single", "step:a");
        let b = entry_at("TOKEN_B", "env", "single", "step:b");
        let k1 = entry_at("LAKE1_KEY", "key_id", "s3_r2", "secret:lake1");
        let s1 = entry_at("LAKE1_SECRET", "secret", "s3_r2", "secret:lake1");
        let k2 = entry_at("LAKE2_KEY", "key_id", "s3_r2", "secret:lake2");
        let s2 = entry_at("LAKE2_SECRET", "secret", "s3_r2", "secret:lake2");
        let sheet = SecretsRunSheet::new(PathBuf::from("/p"), &[&a, &b, &k1, &s1, &k2, &s2]);
        let shapes: Vec<(Option<&str>, usize)> = sheet
            .groups
            .iter()
            .map(|g| (g.hint.as_deref(), g.rows.len()))
            .collect();
        assert_eq!(
            shapes,
            vec![(None, 1), (None, 1), (Some("s3_r2"), 2), (Some("s3_r2"), 2)]
        );
    }

    #[test]
    fn a_variable_also_read_by_a_lone_step_binds_as_its_sets_slot() {
        let mut shared = entry_at("LAKE_KEY", "env", "single", "step:a");
        shared.consumers.push(CheckConsumer {
            where_used: "secret:lake".to_string(),
            slot: "key_id".to_string(),
            group_hint: Some("s3_r2".to_string()),
        });
        let secret = entry_at("LAKE_SECRET", "secret", "s3_r2", "secret:lake");
        let mut sheet = SecretsRunSheet::new(PathBuf::from("/p"), &[&shared, &secret]);
        assert_eq!(sheet.groups.len(), 1);
        let mut vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
        let set = vault
            .add_group(
                "Lake",
                GroupTemplate::S3R2,
                &BTreeMap::from([
                    ("key_id".to_string(), "lake-key-0001".to_string()),
                    ("secret".to_string(), "lake-secret-0001".to_string()),
                ]),
            )
            .unwrap();
        assert!(sheet.bind_group_to(&vault, "s3_r2", &set.id));
        assert_eq!(
            sheet
                .row_mut("LAKE_KEY")
                .unwrap()
                .picked
                .as_ref()
                .unwrap()
                .slot
                .as_deref(),
            Some("key_id")
        );
    }

    #[test]
    fn sibling_slots_sharing_a_hint_group_and_bind_in_one_click() {
        let key = entry("R2_KEY", "key_id", Some("s3_r2"));
        let secret = entry("R2_SECRET", "secret", Some("s3_r2"));
        let alone = entry("TOKEN", "token", Some("http"));
        let mut sheet = SecretsRunSheet::new(PathBuf::from("/p"), &[&key, &secret, &alone]);
        assert_eq!(sheet.groups.len(), 2);
        assert_eq!(sheet.groups[0].hint.as_deref(), Some("s3_r2"));
        assert_eq!(sheet.groups[0].rows.len(), 2);
        assert_eq!(
            sheet.groups[1].hint, None,
            "a hint no sibling shares draws alone"
        );

        let mut vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
        let set = vault
            .add_group(
                "Work R2",
                GroupTemplate::S3R2,
                &BTreeMap::from([
                    ("key_id".to_string(), "AKIA-EXAMPLE-1".to_string()),
                    ("secret".to_string(), "s3cr3t-example-1".to_string()),
                ]),
            )
            .unwrap();
        assert!(!sheet.is_complete());
        assert!(sheet.bind_group_to(&vault, "s3_r2", &set.id));
        let picked: Vec<_> = sheet.groups[0]
            .rows
            .iter()
            .map(|r| r.picked.as_ref().unwrap().slot.clone().unwrap())
            .collect();
        assert_eq!(picked, vec!["key_id", "secret"]);
        assert!(!sheet.is_complete(), "TOKEN still has no answer");
        let token = sheet.row_mut("TOKEN").unwrap();
        token.mode = Mode::Once;
        token.value = Zeroizing::new("tok-123456".to_string());
        assert!(sheet.is_complete());
    }
}

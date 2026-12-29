//! **A run waits for the secrets its steps read**, ahead of the packs they read
//! ([`super::asset_gate`]), and the window says calmly on open what a Protocol is missing.
//!
//! 1. **On open**, and whenever the window holds another folder, the manifest changes on disk or
//!    the Protocol's bindings change, [`crate::secret_check::open_status`] reads which required
//!    secrets are unsupplied: in-process, from the manifest, the environment, the `.env` keys and
//!    `credentials.json`'s index, reading no Keychain value and opening no sheet
//!    (`calm_open_shows_banner_without_reading_keychain_or_popping_modal`). The canvas
//!    banner names them, in the band that names missing packs, with **Configure & run** and
//!    **Manage credentials**. A restricted Protocol is not checked until it is trusted.
//! 2. **On Run** ([`MeridianApp::gate_run`]), a Protocol that declares no secret goes straight to
//!    the pack gate. One that does is checked with `arc secrets check --runnable --json` on a
//!    worker, so a secret of a fresh step `arc` would skip asks nothing. A required secret of a
//!    step that would run, unsupplied by the environment, a `.env` file or a binding, raises
//!    **Secrets for this run** ([`crate::secrets_run_sheet`]).
//! 3. **Continue & run** records each binding and new saved secret, holds each one-time value
//!    with the held run, and hands the run to the pack gate, then to `launch_run`, which resolves
//!    the bound values from the Keychain as the run starts. **Cancel** and Esc let the run go
//!    unrun.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use zeroize::Zeroizing;

use crate::secret_check::{CheckReport, RunnableCheck};
use crate::secrets::SecretBinding;
use crate::secrets_run_sheet::{Mode, SecretsRunAction, SecretsRunSheet};

use super::asset_gate::RunKind;
use super::{MeridianApp, Overlay};

/// Values given for one run only, by name: wiped when dropped.
pub(super) type OnceSecrets = BTreeMap<String, Zeroizing<String>>;

/// A run held back while its secrets are checked or asked for.
pub(super) struct SecretGatedRun {
    dir: PathBuf,
    protocol: String,
    kind: RunKind,
    stage: Stage,
}

enum Stage {
    /// `arc secrets check --runnable --json` is answering.
    Checking(RunnableCheck),
    /// The sheet asks, or will once the modal slot is free.
    Asking { report: CheckReport, shown: bool },
}

/// What one open-time check read: the folder, its manifest's modification time and length, its
/// bindings and whether it was restricted, so a change to any asks again.
#[derive(Clone, PartialEq, Eq)]
struct OpenKey {
    dir: PathBuf,
    manifest: Option<(SystemTime, u64)>,
    bindings: Option<BTreeMap<String, SecretBinding>>,
    entries: usize,
    databases_revision: u64,
    databases_degraded: bool,
    restricted: bool,
    /// The modification time and length of each `.env` file the manifest names, as the last
    /// check found them: a key added to one changes what is supplied.
    dotenv: Vec<Option<(SystemTime, u64)>>,
}

/// The modification time and length of the file at `path`, when it is there.
fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    std::fs::metadata(path)
        .ok()
        .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()))
}

/// The open-time check of the Protocol the window holds.
#[derive(Default)]
pub(super) struct OpenSecrets {
    key: Option<OpenKey>,
    /// The `.env` files the manifest named when last read, whose stamps the key carries.
    dotenv_files: Vec<PathBuf>,
    /// The required secrets nothing supplies, by name.
    missing: Vec<String>,
}

/// What a cached model-pane runnable-secrets check tracks per manifest revision.
struct ManifestWatch {
    dir: PathBuf,
    manifest: Option<(SystemTime, u64)>,
    declares_secrets: bool,
    db: Option<PathBuf>,
    watched_files: Vec<PathBuf>,
}

/// Every input that can alter what `arc secrets check --runnable --json` answers for the model
/// pane's Protocol: the folder, manifest, DuckDB database (and WAL), run records, manifest-named
/// files, active run parameters, model generation, last run id, and an explicit invalidation
/// revision.
#[derive(Clone, PartialEq, Eq)]
struct ModelSecretsKey {
    dir: PathBuf,
    manifest: Option<(SystemTime, u64)>,
    db: Option<(SystemTime, u64)>,
    db_wal: Option<(SystemTime, u64)>,
    runs: Option<(usize, Option<SystemTime>)>,
    watched: Vec<Option<(SystemTime, u64)>>,
    params: BTreeMap<String, String>,
    model_generation: u64,
    last_run_id: Option<String>,
    revision: u64,
}

impl ModelSecretsKey {
    fn of(
        dir: &Path,
        manifest: Option<(SystemTime, u64)>,
        watch: &ManifestWatch,
        model_generation: u64,
        last_run_id: Option<String>,
        revision: u64,
    ) -> Self {
        let db = watch.db.as_deref().and_then(stamp);
        let db_wal = watch.db.as_deref().map(wal_path).as_deref().and_then(stamp);
        let watched = watch.watched_files.iter().map(|p| stamp(p)).collect();
        Self {
            dir: dir.to_path_buf(),
            manifest,
            db,
            db_wal,
            runs: runs_mark(dir),
            watched,
            params: crate::run_params::given(dir),
            model_generation,
            last_run_id,
            revision,
        }
    }
}

fn wal_path(db: &Path) -> PathBuf {
    let mut os = db.as_os_str().to_os_string();
    os.push(".wal");
    PathBuf::from(os)
}

fn runs_mark(dir: &Path) -> Option<(usize, Option<SystemTime>)> {
    let entries = std::fs::read_dir(crate::run::runs_dir(dir)).ok()?;
    let mut count = 0;
    let mut newest: Option<SystemTime> = None;
    for entry in entries.flatten() {
        count += 1;
        let modified = entry.metadata().and_then(|m| m.modified()).ok();
        newest = newest.max(modified);
    }
    Some((count, newest))
}

/// Cached answer to [`crate::secret_check::whole_run_needs_secrets`] for the model pane's
/// Protocol, checked on a worker while the model pane is shown and the manifest declares a
/// secret.
#[derive(Default)]
pub(super) struct ModelRunSecrets {
    watch: Option<ManifestWatch>,
    job: Option<(ModelSecretsKey, RunnableCheck)>,
    done: Option<(ModelSecretsKey, bool)>,
    revision: u64,
}

impl ModelRunSecrets {
    /// Drop any in-flight check, cancelling its `arc` child.
    pub(super) fn cancel(&mut self) {
        self.job = None;
    }

    /// Forget the cached answer and cancel any in-flight check, forcing a fresh check on the next
    /// model-pane frame.
    pub(super) fn invalidate(&mut self) {
        self.job = None;
        self.done = None;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Clear all cached state, including the watched-file list, on document change.
    pub(super) fn reset(&mut self) {
        self.watch = None;
        self.invalidate();
    }
}

impl MeridianApp {
    /// **Start the Run of the Protocol `protocol` in `dir`**, held first for its secrets and then
    /// for its packs. Answers `true`: a run is under way or held, as a second press finds it.
    pub(super) fn gate_run(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        protocol: String,
        kind: RunKind,
    ) -> bool {
        // Before either, in an edition that needs it: access to each folder a step writes to.
        if let Some(held) = self.hold_run_for_destinations(ctx, &dir, &protocol, kind) {
            return held;
        }
        self.gate_run_with_access(ctx, dir, protocol, kind)
    }

    /// [`Self::gate_run`] past the folders its steps write to: allowed already, or just now.
    pub(super) fn gate_run_with_access(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        protocol: String,
        kind: RunKind,
    ) -> bool {
        self.cancel_model_run_secrets();
        if self.secret_runs.iter().any(|held| held.dir == dir) {
            return true;
        }
        let Some(runner) = self.runner.clone() else {
            return false;
        };
        // A Protocol that declares no secret starts no check: the same run as before secrets.
        if !crate::secret_check::declares_secrets(&dir) {
            return self.gate_run_for_packs(ctx, dir, protocol, kind, OnceSecrets::new());
        }
        let wake = ctx.clone();
        let job = RunnableCheck::begin(&runner, &dir, move || wake.request_repaint());
        self.secret_runs.push(SecretGatedRun {
            dir,
            protocol,
            kind,
            stage: Stage::Checking(job),
        });
        ctx.request_repaint();
        true
    }

    /// Move each run held for its secrets on: to the pack gate once nothing is missing, to the
    /// sheet when something is.
    pub(super) fn poll_secret_runs(&mut self, ctx: &egui::Context) {
        let mut at = 0;
        while at < self.secret_runs.len() {
            if self.step_secret_run(ctx, at) {
                at += 1;
            }
        }
    }

    /// Move the held run at `at` on. Answers whether it is still held at `at`.
    fn step_secret_run(&mut self, ctx: &egui::Context, at: usize) -> bool {
        let held = self.step_values_dir();
        let held_run = &mut self.secret_runs[at];
        match &mut held_run.stage {
            Stage::Checking(job) => {
                let Some(answer) = job.take() else {
                    return true;
                };
                let held_run = self.secret_runs.remove(at);
                self.refresh_saved_databases();
                match answer {
                    Ok(report)
                        if !report
                            .unsupplied(
                                &self.credentials_vault,
                                &self.saved_databases,
                                &held_run.dir,
                            )
                            .is_empty() =>
                    {
                        self.secret_runs.insert(
                            at,
                            SecretGatedRun {
                                stage: Stage::Asking {
                                    report,
                                    shown: false,
                                },
                                ..held_run
                            },
                        );
                        ctx.request_repaint();
                        // Asked on this frame when the modal slot is free.
                        return self.step_secret_run(ctx, at);
                    }
                    Ok(_) => {}
                    // `arc` says what is wrong in its own words when the run starts.
                    Err(why) => {
                        eprintln!(
                            "the secrets check of {} failed: {why}",
                            held_run.dir.display()
                        );
                    }
                }
                self.gate_run_for_packs(
                    ctx,
                    held_run.dir,
                    held_run.protocol,
                    held_run.kind,
                    OnceSecrets::new(),
                );
                false
            }
            Stage::Asking { report, shown } => {
                // Asked over the Protocol it is of: one the window left is let go unrun.
                if held.as_deref() != Some(held_run.dir.as_path()) {
                    let held_run = self.secret_runs.remove(at);
                    self.close_secrets_sheet_of(&held_run.dir);
                    return false;
                }
                if *shown {
                    // A sheet something else replaced was not answered: let go, as by Cancel.
                    let still_asking = matches!(
                        &self.overlay,
                        Some(Overlay::SecretsForRun(sheet)) if sheet.protocol_dir == held_run.dir
                    );
                    if !still_asking {
                        self.secret_runs.remove(at);
                        self.node_preview.stop_waiting();
                        return false;
                    }
                    return true;
                }
                if self.overlay.is_none() {
                    let missing = report.unsupplied(
                        &self.credentials_vault,
                        &self.saved_databases,
                        &held_run.dir,
                    );
                    let sheet = SecretsRunSheet::with_context(
                        held_run.dir.clone(),
                        &missing,
                        &self.credentials_vault,
                        &self.saved_databases,
                    );
                    *shown = true;
                    self.overlay = Some(Overlay::SecretsForRun(Box::new(sheet)));
                    ctx.request_repaint();
                }
                true
            }
        }
    }

    /// **Answer Secrets for this run.** Continue & run records the bindings and new saved
    /// secrets, then hands the run on with the values given for it alone; a write that fails
    /// keeps the sheet open, saying why. Cancel and Manage credentials let the run go unrun.
    pub fn answer_secrets_for_run(&mut self, ctx: &egui::Context, action: SecretsRunAction) {
        let Some(Overlay::SecretsForRun(mut sheet)) = self.overlay.take() else {
            return;
        };
        ctx.request_repaint();
        let at = self.secret_runs.iter().position(|held| {
            held.dir == sheet.protocol_dir && matches!(held.stage, Stage::Asking { .. })
        });
        match action {
            SecretsRunAction::Cancel => {
                if let Some(at) = at {
                    self.secret_runs.remove(at);
                }
                self.node_preview.stop_waiting();
            }
            SecretsRunAction::ManageCredentials => {
                if let Some(at) = at {
                    self.secret_runs.remove(at);
                }
                self.node_preview.stop_waiting();
                self.open_credentials(ctx);
            }
            SecretsRunAction::AddDatabase => {
                if let Some(at) = at {
                    self.secret_runs.remove(at);
                }
                self.node_preview.stop_waiting();
                self.open_add_database(ctx);
            }
            SecretsRunAction::ContinueAndRun => {
                if !sheet.is_complete() {
                    self.overlay = Some(Overlay::SecretsForRun(sheet));
                    return;
                }
                match self.supply_secrets(&mut sheet) {
                    Ok(once) => {
                        let Some(at) = at else {
                            return;
                        };
                        let held_run = self.secret_runs.remove(at);
                        self.invalidate_open_secrets();
                        self.gate_run_for_packs(
                            ctx,
                            held_run.dir,
                            held_run.protocol,
                            held_run.kind,
                            once,
                        );
                    }
                    Err(why) => {
                        sheet.error = Some(why);
                        self.overlay = Some(Overlay::SecretsForRun(sheet));
                    }
                }
            }
        }
    }

    /// Record what `sheet` was given: each saved credential picked as a binding of its
    /// Protocol, each new value saved to the Keychain and bound, and each value for this run
    /// alone handed back. Stops at the first write that fails.
    fn supply_secrets(&mut self, sheet: &mut SecretsRunSheet) -> Result<OnceSecrets, String> {
        if let Some(err) = &self.credentials_load_error {
            // Values for this run alone need no saved credential.
            if !sheet.rows().all(|row| row.mode == Mode::Once) {
                return Err(format!(
                    "{err} Saved credentials cannot be changed; use a value for this run instead."
                ));
            }
        }
        if (self.saved_databases_load_error.is_some() || self.saved_databases.is_degraded())
            && !sheet.rows().all(|row| row.mode == Mode::Once)
        {
            return Err(
                "Saved databases could not be loaded, so saved credentials cannot be bound \
                 safely; use a value for this run instead."
                    .to_string(),
            );
        }
        let dir = sheet.protocol_dir.clone();
        let dir = dir.as_path();

        // Pre-validate non-`UseDatabase` rows before mutating `databases.json`
        // or `credentials.json` so a validation error on a later row leaves
        // existing database links untouched.
        for row in sheet.rows() {
            match row.mode {
                Mode::Bind => {
                    if row.connection_name.is_some() {
                        return Err(
                            "Database passwords must use a saved database for this address or a \
                             value for this run."
                                .to_string(),
                        );
                    }
                    let picked = row
                        .picked
                        .as_ref()
                        .ok_or("a secret has no saved credential")?;
                    if self.saved_databases.owns_credential(&picked.entry_id) {
                        return Err(
                            "Database passwords cannot be bound to a non-database secret. Choose \
                             another saved credential or enter a value for this run."
                                .to_string(),
                        );
                    }
                }
                Mode::SaveNew => {
                    if row.connection_name.is_some() {
                        return Err(
                            "Database passwords must use a saved database for this address or a \
                             value for this run."
                                .to_string(),
                        );
                    }
                }
                Mode::AllowReaders => {
                    if !row.allow_confirmed {
                        return Err(format!(
                            "Confirm allowing {} to read {} first.",
                            row.unallowed_readers.join(", "),
                            row.env_var
                        ));
                    }
                }
                Mode::UseDatabase | Mode::Once => {}
            }
        }

        // Pre-validate `Mode::UseDatabase` rows together before mutating
        // `databases.json` or `credentials.json`: one saved database per
        // connection (rejecting conflicting selections across rows or with
        // existing grants on other slots of the same connection), and each
        // requested slot must exist on that saved database
        // (`security_hardening_atomic_sheet_links_concurrent_index_manifest_toctou_and_form_rules`).
        #[derive(Clone)]
        struct PlannedUseDb {
            saved_id: String,
            conn_name: String,
            conn_addr: crate::secrets::Address,
            cred_id: String,
            vault_slot: Option<String>,
        }
        let use_db_rows_present = sheet.rows().any(|r| r.mode == Mode::UseDatabase);
        let mut planned_use_db: BTreeMap<String, PlannedUseDb> = BTreeMap::new();
        let mut planned_links: BTreeMap<String, (String, crate::secrets::Address)> =
            BTreeMap::new();
        if use_db_rows_present {
            let manifest = arc::spec::Manifest::load(dir).map_err(|e| e.to_string())?;
            let existing_bindings = self
                .credentials_vault
                .bindings_for_protocol(dir)
                .cloned()
                .unwrap_or_default();
            let updating_vars: std::collections::BTreeSet<String> = sheet
                .rows()
                .filter(|r| r.mode == Mode::UseDatabase)
                .map(|r| r.env_var.clone())
                .collect();

            for row in sheet.rows().filter(|r| r.mode == Mode::UseDatabase) {
                let db_id = row
                    .picked_database
                    .as_deref()
                    .ok_or("Choose a saved database first.")?;
                let conn_name = row
                    .connection_name
                    .as_deref()
                    .ok_or("This secret does not belong to a database connection.")?;
                let conn = manifest
                    .connections
                    .get(conn_name)
                    .ok_or_else(|| format!("Unknown connection '{conn_name}'."))?;
                let saved = self
                    .saved_databases
                    .get(db_id)
                    .cloned()
                    .ok_or_else(|| format!("Unknown saved database '{db_id}'."))?;
                let conn_addr = crate::secrets::Address::of(conn);
                let saved_addr = crate::secrets::Address::of(&saved.connection);
                if conn_addr != saved_addr {
                    return Err(format!(
                        "Saved database '{}' is for {}, not {}. Choose a saved database that \
                         matches this address, or enter a value for this run.",
                        saved.name,
                        saved_addr.summary(),
                        conn_addr.summary()
                    ));
                }
                if let Some((prev_db_id, _)) = planned_links.get(conn_name) {
                    if prev_db_id != &saved.id {
                        return Err(format!(
                            "Connection '{conn_name}' can use only one saved database at a time. \
                             Choose the same saved database for all of its credentials."
                        ));
                    }
                }
                // Reject conflicting with an existing valid grant on another slot of the same
                // connection that is not being updated in this sheet.
                for (other_var, other_binding) in &existing_bindings {
                    if updating_vars.contains(other_var) {
                        continue;
                    }
                    if let Some(other_grant) = other_binding.grant.as_ref() {
                        if other_grant.connection == conn_name
                            && other_grant.address == conn_addr
                            && other_grant.database != saved.id
                            && self.saved_databases.get(&other_grant.database).is_some()
                        {
                            return Err(format!(
                                "Connection '{conn_name}' already uses another saved database for \
                                 {other_var}. Choose that saved database or update all of its \
                                 credentials together."
                            ));
                        }
                    }
                }
                let cred_id = saved
                    .credential
                    .as_deref()
                    .ok_or("That saved database has no saved credentials.")?;
                let entry = self
                    .credentials_vault
                    .entry(cred_id)
                    .ok_or("Saved credentials for that database could not be found.")?;
                let target_slot = row.slot.as_deref().unwrap_or("password");
                let vault_slot = crate::databases::credential_slots_for_type(conn.r#type, entry)
                    .into_iter()
                    .find(|(arc_slot, _)| *arc_slot == target_slot)
                    .map(|(_, vs)| vs)
                    .ok_or_else(|| {
                        format!(
                            "Saved database '{}' does not hold a '{target_slot}' value.",
                            saved.name
                        )
                    })?;
                // Reject unapprovable withheld reasons (such as a second connection
                // reading the same variable) before mutating `databases.json` or
                // `credentials.json`.
                let proposed_binding = SecretBinding {
                    entry_id: cred_id.to_string(),
                    slot: vault_slot.clone(),
                    grant: Some(crate::secrets::Grant {
                        database: saved.id.clone(),
                        connection: conn_name.to_string(),
                        address: conn_addr.clone(),
                        allowed_steps: std::collections::BTreeSet::new(),
                    }),
                };
                if let Some(reason) = crate::secrets::withheld(
                    &proposed_binding,
                    &manifest,
                    &row.env_var,
                    &self.saved_databases,
                ) {
                    let approvable = matches!(reason, crate::secrets::Withheld::AlsoReadBy { .. })
                        && !crate::secrets::unallowed_readers(
                            &proposed_binding,
                            &manifest,
                            &row.env_var,
                        )
                        .is_empty();
                    if !approvable {
                        return Err(reason.description());
                    }
                }
                planned_links.insert(conn_name.to_string(), (saved.id.clone(), conn_addr.clone()));
                planned_use_db.insert(
                    row.env_var.clone(),
                    PlannedUseDb {
                        saved_id: saved.id.clone(),
                        conn_name: conn_name.to_string(),
                        conn_addr,
                        cred_id: cred_id.to_string(),
                        vault_slot,
                    },
                );
            }
        }

        let existing_bindings_snapshot = self
            .credentials_vault
            .bindings_for_protocol(dir)
            .cloned()
            .unwrap_or_default();
        let mut recorded_links: BTreeMap<String, Option<crate::databases::ProtocolDatabaseUse>> =
            BTreeMap::new();
        let mut bound_use_db_vars: Vec<String> = Vec::new();
        for row in sheet.groups.iter_mut().flat_map(|g| &mut g.rows) {
            match row.mode {
                Mode::Bind => {
                    let picked = row
                        .picked
                        .as_ref()
                        .ok_or("a secret has no saved credential")?;
                    if let Err(err) = self.credentials_vault.bind_protocol_var(
                        dir,
                        &row.env_var,
                        &picked.entry_id,
                        picked.slot.clone(),
                    ) {
                        for prev_var in &bound_use_db_vars {
                            self.credentials_vault.restore_protocol_binding(
                                dir,
                                prev_var,
                                existing_bindings_snapshot.get(prev_var).cloned(),
                            );
                        }
                        self.saved_databases
                            .restore_protocol_uses(dir, &recorded_links);
                        return Err(err.to_string());
                    }
                }
                Mode::SaveNew => {
                    let entry = match self.credentials_vault.add_single(
                        row.label.trim(),
                        Some(row.env_var.clone()),
                        &row.value,
                    ) {
                        Ok(entry) => entry,
                        Err(err) => {
                            for prev_var in &bound_use_db_vars {
                                self.credentials_vault.restore_protocol_binding(
                                    dir,
                                    prev_var,
                                    existing_bindings_snapshot.get(prev_var).cloned(),
                                );
                            }
                            self.saved_databases
                                .restore_protocol_uses(dir, &recorded_links);
                            return Err(err.to_string());
                        }
                    };
                    // Saved now: the row binds it from here, so a retry after a later row fails
                    // binds again rather than saving a second copy
                    // (`a_failed_continue_keeps_saved_rows_as_bindings_and_retries_without_duplicates`).
                    row.mode = Mode::Bind;
                    row.picked = Some(crate::secrets_run_sheet::Picked {
                        entry_id: entry.id.clone(),
                        slot: None,
                        label: entry.label.clone(),
                    });
                    row.value = Zeroizing::new(String::new());
                    if let Err(err) =
                        self.credentials_vault
                            .bind_protocol_var(dir, &row.env_var, &entry.id, None)
                    {
                        for prev_var in &bound_use_db_vars {
                            self.credentials_vault.restore_protocol_binding(
                                dir,
                                prev_var,
                                existing_bindings_snapshot.get(prev_var).cloned(),
                            );
                        }
                        self.saved_databases
                            .restore_protocol_uses(dir, &recorded_links);
                        return Err(err.to_string());
                    }
                }
                Mode::AllowReaders => {
                    for reader in &row.unallowed_readers {
                        if let Err(err) =
                            self.credentials_vault
                                .allow_grant_reader(dir, &row.env_var, reader)
                        {
                            for prev_var in &bound_use_db_vars {
                                self.credentials_vault.restore_protocol_binding(
                                    dir,
                                    prev_var,
                                    existing_bindings_snapshot.get(prev_var).cloned(),
                                );
                            }
                            self.saved_databases
                                .restore_protocol_uses(dir, &recorded_links);
                            return Err(err.to_string());
                        }
                    }
                }
                Mode::UseDatabase => {
                    let PlannedUseDb {
                        saved_id,
                        conn_name,
                        conn_addr,
                        cred_id,
                        vault_slot,
                    } = planned_use_db
                        .get(&row.env_var)
                        .cloned()
                        .ok_or("Choose a saved database first.")?;
                    let manifest = match arc::spec::Manifest::load(dir) {
                        Ok(m) => m,
                        Err(err) => {
                            for prev_var in &bound_use_db_vars {
                                self.credentials_vault.restore_protocol_binding(
                                    dir,
                                    prev_var,
                                    existing_bindings_snapshot.get(prev_var).cloned(),
                                );
                            }
                            self.saved_databases
                                .restore_protocol_uses(dir, &recorded_links);
                            return Err(err.to_string());
                        }
                    };
                    // Record this connection's `databases.json` link right before binding its
                    // grant, so a failed `databases.json` save leaves no unlinked grant and an
                    // early `AllowReaders` stop on an earlier row does not link later connections.
                    if !recorded_links.contains_key(&conn_name) {
                        let prior = self.saved_databases.protocol_use_entry(dir, &conn_name);
                        if let Err(err) = self.saved_databases.record_protocol_use(
                            dir,
                            &conn_name,
                            &saved_id,
                            conn_addr.clone(),
                        ) {
                            for prev_var in &bound_use_db_vars {
                                self.credentials_vault.restore_protocol_binding(
                                    dir,
                                    prev_var,
                                    existing_bindings_snapshot.get(prev_var).cloned(),
                                );
                            }
                            self.saved_databases
                                .restore_protocol_uses(dir, &recorded_links);
                            return Err(err);
                        }
                        recorded_links.insert(conn_name.clone(), prior);
                    }
                    let grant = crate::secrets::Grant {
                        database: saved_id,
                        connection: conn_name,
                        address: conn_addr,
                        allowed_steps: std::collections::BTreeSet::new(),
                    };
                    if let Err(err) = self.credentials_vault.bind_protocol_var_with_grant(
                        dir,
                        &row.env_var,
                        cred_id,
                        vault_slot,
                        grant,
                    ) {
                        for prev_var in &bound_use_db_vars {
                            self.credentials_vault.restore_protocol_binding(
                                dir,
                                prev_var,
                                existing_bindings_snapshot.get(prev_var).cloned(),
                            );
                        }
                        self.saved_databases
                            .restore_protocol_uses(dir, &recorded_links);
                        return Err(err.to_string());
                    }
                    bound_use_db_vars.push(row.env_var.clone());
                    if let Some(binding) = self
                        .credentials_vault
                        .bindings_for_protocol(dir)
                        .and_then(|m| m.get(&row.env_var))
                    {
                        if let Some(reason) = crate::secrets::withheld(
                            binding,
                            &manifest,
                            &row.env_var,
                            &self.saved_databases,
                        ) {
                            if matches!(reason, crate::secrets::Withheld::AlsoReadBy { .. }) {
                                let readers = crate::secrets::unallowed_readers(
                                    binding,
                                    &manifest,
                                    &row.env_var,
                                );
                                row.withheld = Some(reason.clone());
                                if readers.is_empty() {
                                    for prev_var in &bound_use_db_vars {
                                        self.credentials_vault.restore_protocol_binding(
                                            dir,
                                            prev_var,
                                            existing_bindings_snapshot.get(prev_var).cloned(),
                                        );
                                    }
                                    self.saved_databases
                                        .restore_protocol_uses(dir, &recorded_links);
                                    return Err(reason.description());
                                }
                                row.unallowed_readers.clone_from(&readers);
                                row.mode = Mode::AllowReaders;
                                row.allow_confirmed = false;
                                return Err(format!(
                                    "{} is also read by {}. Confirm allowing it before running.",
                                    row.env_var,
                                    readers.join(", ")
                                ));
                            }
                            let msg = reason.description();
                            row.withheld = Some(reason);
                            for prev_var in &bound_use_db_vars {
                                self.credentials_vault.restore_protocol_binding(
                                    dir,
                                    prev_var,
                                    existing_bindings_snapshot.get(prev_var).cloned(),
                                );
                            }
                            self.saved_databases
                                .restore_protocol_uses(dir, &recorded_links);
                            return Err(msg);
                        }
                    }
                }
                Mode::Once => {}
            }
        }
        Ok(once_values(sheet))
    }

    /// Close Secrets for this run when it asks about the Protocol in `dir`.
    fn close_secrets_sheet_of(&mut self, dir: &Path) {
        if matches!(&self.overlay, Some(Overlay::SecretsForRun(sheet)) if sheet.protocol_dir == dir)
        {
            self.overlay = None;
        }
    }

    /// Secrets for this run, while it is open: a test hook, like [`Self::open_overlay`].
    #[must_use]
    pub fn secrets_run_sheet(&self) -> Option<&SecretsRunSheet> {
        match self.overlay.as_ref() {
            Some(Overlay::SecretsForRun(sheet)) => Some(sheet),
            _ => None,
        }
    }

    /// Open Secrets for this run over `dir` asking for `missing`, without a run behind it: a test
    /// hook, for a harness that draws the sheet and has no Protocol to run.
    pub fn show_secrets_run_sheet(
        &mut self,
        dir: PathBuf,
        missing: &[&crate::secret_check::CheckEntry],
    ) {
        self.overlay = Some(Overlay::SecretsForRun(Box::new(SecretsRunSheet::new(
            dir, missing,
        ))));
    }

    /// Secrets for this run, mutably, to answer its rows: a test hook.
    pub fn secrets_run_sheet_mut(&mut self) -> Option<&mut SecretsRunSheet> {
        match self.overlay.as_mut() {
            Some(Overlay::SecretsForRun(sheet)) => Some(sheet),
            _ => None,
        }
    }

    /// Bind the secrets Secrets for this run draws under `hint` to the saved set `entry_id`,
    /// as the set's one-click button does: a test hook. Answers whether a group took it.
    pub fn bind_secrets_run_group(&mut self, hint: &str, entry_id: &str) -> bool {
        let vault = &self.credentials_vault;
        let databases = &self.saved_databases;
        match self.overlay.as_mut() {
            Some(Overlay::SecretsForRun(sheet)) => {
                sheet.bind_group_to_with_databases(vault, databases, hint, entry_id)
            }
            _ => false,
        }
    }

    /// Whether a secrets check a Run started has yet to answer: what a test settles on.
    #[must_use]
    pub fn secret_work_pending(&self) -> bool {
        self.secret_runs
            .iter()
            .any(|held| matches!(held.stage, Stage::Checking(_)))
    }

    /// Whether a run of the Protocol the window holds is held while its secrets are checked: a
    /// run under way, as far as Run is concerned.
    pub(super) fn secret_run_here(&self) -> bool {
        self.step_values_dir()
            .is_some_and(|held| self.secret_runs_folder(&held))
    }

    /// Whether a run of the Protocol in `dir` is held while its secrets are checked: a run of
    /// that folder under way, as far as a second Run is concerned.
    pub(super) fn secret_runs_folder(&self, dir: &Path) -> bool {
        self.secret_runs
            .iter()
            .any(|held| held.dir == dir && matches!(held.stage, Stage::Checking(_)))
    }

    /// Read again which secrets the Protocol the window holds is missing, when it is another
    /// folder, its manifest changed on disk, its bindings changed or its trust did.
    pub(super) fn check_secrets_on_open(&mut self) {
        let Some(dir) = self.step_values_dir() else {
            self.open_secrets = OpenSecrets::default();
            return;
        };
        let manifest = stamp(&dir.join(arc::spec::MANIFEST_FILENAME));
        // Another folder or another manifest may name other `.env` files.
        let same_manifest = self
            .open_secrets
            .key
            .as_ref()
            .is_some_and(|key| key.dir == dir && key.manifest == manifest);
        if !same_manifest {
            self.open_secrets.dotenv_files = crate::secret_check::dotenv_files(&dir);
        }
        let key = OpenKey {
            manifest,
            bindings: self.credentials_vault.bindings_for_protocol(&dir).cloned(),
            entries: self.credentials_vault.entries().len(),
            databases_revision: self.saved_databases.revision(),
            databases_degraded: self.saved_databases.is_degraded(),
            restricted: self.restricted.is_some(),
            dotenv: self
                .open_secrets
                .dotenv_files
                .iter()
                .map(|path| stamp(path))
                .collect(),
            dir,
        };
        if self.open_secrets.key.as_ref() == Some(&key) {
            return;
        }
        // A restricted Protocol is not checked until it is trusted.
        self.open_secrets.missing = if key.restricted {
            Vec::new()
        } else {
            crate::secret_check::open_status(
                &key.dir,
                &self.credentials_vault,
                &self.saved_databases,
            )
        };
        self.open_secrets.key = Some(key);
    }

    /// Forget the open-time check so the next frame reads it again.
    pub(super) fn invalidate_open_secrets(&mut self) {
        self.open_secrets.key = None;
    }

    /// The secrets the canvas banner names now: those the Protocol the window holds needs and
    /// nothing supplies, while it is trusted.
    pub(super) fn missing_secrets_shown(&self) -> Option<&[String]> {
        let key = self.open_secrets.key.as_ref()?;
        if self.open_secrets.missing.is_empty()
            || self.restricted.is_some()
            || self.step_values_dir().as_ref() != Some(&key.dir)
        {
            return None;
        }
        Some(self.open_secrets.missing.as_slice())
    }

    /// The canvas banner's headline about missing secrets, while it names any:
    /// `Needs 2 secrets (A, B)`.
    #[must_use]
    pub fn missing_secrets_banner(&self) -> Option<String> {
        self.missing_secrets_shown()
            .map(crate::asset_confirm::secrets_headline)
    }

    /// Keep the cached runnable-secrets answer up to date while the model pane is shown on a
    /// trusted Protocol that declares secrets. Never starts a subprocess on normal Protocols or
    /// on model Protocols that declare no secrets, and never reads a Keychain value.
    pub(super) fn check_model_run_secrets(&mut self, ctx: &egui::Context) {
        let Some(model) = self.model.as_ref() else {
            self.model_run_secrets.reset();
            return;
        };
        if !self.runs_through_model_pane()
            || self.restricted.is_some()
            || self.held_untrusted().is_some()
        {
            self.model_run_secrets.cancel();
            return;
        }
        if let Some((job_key, job)) = &mut self.model_run_secrets.job {
            if let Some(answer) = job.take() {
                let job_key = job_key.clone();
                // Fail closed on error, matching `whole_run_needs_secrets`.
                let needs_secrets = answer.map_or(true, |report| !report.secrets.is_empty());
                self.model_run_secrets.done = Some((job_key, needs_secrets));
                self.model_run_secrets.job = None;
                ctx.request_repaint();
            }
        }
        let dir = model.doc.protocol.dir.clone();
        let model_generation = model.doc.generation();
        let last_run_id = model.last_run_id().map(str::to_string);
        let manifest = stamp(&dir.join(arc::spec::MANIFEST_FILENAME));
        let same_watch = self
            .model_run_secrets
            .watch
            .as_ref()
            .is_some_and(|w| w.dir == dir && w.manifest == manifest);
        if !same_watch {
            let loaded = crate::secret_check::manifest_secret_watch(&dir);
            self.model_run_secrets.watch = Some(ManifestWatch {
                dir: dir.clone(),
                manifest,
                declares_secrets: loaded.declares_secrets,
                db: loaded.db,
                watched_files: loaded.watched_files,
            });
        }
        let watch = self
            .model_run_secrets
            .watch
            .as_ref()
            .expect("populated above");
        if !watch.declares_secrets {
            self.model_run_secrets.job = None;
            self.model_run_secrets.done = None;
            return;
        }
        // Wait for an active run of this folder to land before querying `_arcform_state`.
        if self.runs_folder(&dir) {
            self.model_run_secrets.cancel();
            return;
        }
        let key = ModelSecretsKey::of(
            &dir,
            manifest,
            watch,
            model_generation,
            last_run_id,
            self.model_run_secrets.revision,
        );
        if self
            .model_run_secrets
            .done
            .as_ref()
            .is_some_and(|(done_key, _)| *done_key == key)
            || self
                .model_run_secrets
                .job
                .as_ref()
                .is_some_and(|(job_key, _)| *job_key == key)
        {
            return;
        }
        let runner = self
            .runner
            .clone()
            .or_else(|| self.model.as_ref().map(|m| m.doc.runner().clone()));
        let Some(runner) = runner else {
            return;
        };
        let wake = ctx.clone();
        let job = RunnableCheck::begin_with_db_lock(&runner, &dir, move || wake.request_repaint());
        self.model_run_secrets.job = Some((key, job));
    }

    /// Whether the model pane's Run would refuse the Protocol now because a step that would run
    /// reads a secret (supplied or not), read from the cached worker check without starting `arc`
    /// on the UI thread. Fails closed while a check over a secret-declaring Protocol is in flight.
    pub(super) fn model_run_needs_secrets(&self) -> bool {
        if !self.runs_through_model_pane()
            || self.restricted.is_some()
            || self.held_untrusted().is_some()
        {
            return false;
        }
        let Some(model) = self.model.as_ref() else {
            return false;
        };
        let dir = &model.doc.protocol.dir;
        let Some(watch) = self.model_run_secrets.watch.as_ref() else {
            return crate::secret_check::declares_secrets(dir);
        };
        if watch.dir != *dir {
            return crate::secret_check::declares_secrets(dir);
        }
        if !watch.declares_secrets {
            return false;
        }
        if self.model_run_secrets.job.is_some() {
            return true;
        }
        match &self.model_run_secrets.done {
            Some((done_key, needs))
                if done_key.dir == *dir
                    && done_key.revision == self.model_run_secrets.revision
                    && done_key.model_generation == model.doc.generation()
                    && done_key.last_run_id.as_deref() == model.last_run_id()
                    && done_key.params == crate::run_params::given(dir) =>
            {
                *needs
            }
            _ => true,
        }
    }

    /// Whether a background runnable-secrets check for the model pane has yet to answer: what a
    /// test settles on, alongside [`Self::asset_work_pending`].
    #[must_use]
    pub fn model_secrets_check_pending(&self) -> bool {
        self.model_run_secrets.job.is_some()
    }

    /// Forget the cached model runnable-secrets check so the next model-pane frame checks again.
    pub(super) fn invalidate_model_run_secrets(&mut self) {
        self.model_run_secrets.invalidate();
    }

    /// Clear all cached model runnable-secrets state on document change.
    pub(super) fn reset_model_run_secrets(&mut self) {
        self.model_run_secrets.reset();
    }

    /// Cancel any in-flight model runnable-secrets worker before starting a run.
    pub(super) fn cancel_model_run_secrets(&mut self) {
        self.model_run_secrets.cancel();
    }
}

/// The values `sheet` was given for this run alone.
fn once_values(sheet: &SecretsRunSheet) -> OnceSecrets {
    sheet
        .rows()
        .filter(|row| row.mode == Mode::Once)
        .map(|row| {
            (
                row.env_var.clone(),
                Zeroizing::new(row.value.as_str().to_string()),
            )
        })
        .collect()
}

//! **A Protocol's own versions**: what changed in its steps between two of
//! them, recording the SQL each step held (and `model.ossie.yaml` when
//! present) beside each version, and putting the folder back to one.
//!
//! arc keeps each version of `arcform.yaml` in the same store as a chart's, so
//! [`HistoryStore::versions`] lists them; this module says what a version did to
//! the steps ([`steps_changed`]), records each version's step SQL and model
//! file beside the store entry ([`ProtocolSnapshot`]), and steps the Protocol
//! back ([`HistoryStore::stage_step_protocol_back`] and
//! [`HistoryStore::step_protocol_back`]).
//!
//! **Each version carries its own recorded step SQL.** `arcform.yaml` names a
//! step's SQL file and does not hold it, and arc's per-file history prunes
//! after 50 writes and records no SQL snapshots for manifest edits. Instead of
//! inferring SQL from file timestamps, Brightfield records a [`ProtocolState`]
//! bundle keyed to the version id, stored outside the Protocol folder under the
//! history store's key directory (`protocol-state/<id>.json`). A version with
//! no such record (one made by `arc` outside Brightfield, or saved before this
//! change) is refused before anything is written.
//!
//! **Model joins stay in lockstep.** When the Protocol folder holds a
//! `model.ossie.yaml`, each recorded [`ProtocolState`] holds its text too, so
//! stepping back across a join materialisation, rewrite, or drop restores
//! `model.ossie.yaml` alongside `arcform.yaml` and the step SQL files.
//!
//! **Two-phase step back.** [`HistoryStore::stage_step_protocol_back`] writes
//! the target version's files and returns a [`StagedStepBack`] handle so the
//! window can run the preview reopen before committing history entries
//! ([`StagedStepBack::commit`]), or put modified and removed files back
//! untouched ([`StagedStepBack::rollback`],
//! `rollback_puts_manifest_sql_and_model_back_without_recording_history`) when
//! reopening fails.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use arc::spec::MANIFEST_FILENAME;
use serde::{Deserialize, Serialize};
use serde_yaml::Value;

use crate::chart_history::{
    canonical_file_path, logged_for, store_key_dir, write_atomic, HistoryStore, SPEC_PATH_FILE,
};

/// The semantic model file kept beside `arcform.yaml` in multi-table Protocols.
pub const MODEL_FILENAME: &str = "model.ossie.yaml";

/// Subdirectory inside each manifest's history key directory holding per-version
/// [`ProtocolState`] JSON files (`<version_id>.json`).
const STATE_DIR_NAME: &str = "protocol-state";

/// Refusal sentence when a version has no recorded step SQL bundle.
pub const NO_RECORDED_SQL_REASON: &str =
    "This version has no recorded step SQL, so the Protocol cannot step back to it. Versions saved \
     outside Brightfield or before this update do not record step SQL.";

/// How a step changed between two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepMove {
    /// It is in the newer only.
    Added,
    /// It is in the older only.
    Removed,
    /// It is in both and reads differently.
    Changed,
}

/// What changed from the Protocol text `before` to `after`: each step added or
/// changed in the newer's order, then those removed, and whether anything else
/// in the file reads differently. `None` when either text does not read.
#[must_use]
pub fn steps_changed(before: &str, after: &str) -> Option<(Vec<(String, StepMove)>, bool)> {
    let mut old: Value = serde_yaml::from_str(before).ok()?;
    let mut new: Value = serde_yaml::from_str(after).ok()?;
    let (was, is) = (take_steps(&mut old), take_steps(&mut new));
    let mut moves = Vec::new();
    for (name, block, step) in &is {
        match was.iter().find(|(n, _, _)| n == name) {
            None => moves.push((name.clone(), StepMove::Added)),
            Some((_, old_block, old_step)) if old_block != block || old_step != step => {
                moves.push((name.clone(), StepMove::Changed));
            }
            Some(_) => {}
        }
    }
    for (name, _, _) in &was {
        if !is.iter().any(|(n, _, _)| n == name) {
            moves.push((name.clone(), StepMove::Removed));
        }
    }
    let kept = |of: &[(String, Option<String>, Value)],
                among: &[(String, Option<String>, Value)]|
     -> Vec<String> {
        of.iter()
            .map(|(name, _, _)| name.clone())
            .filter(|name| among.iter().any(|(n, _, _)| n == name))
            .collect()
    };
    let reordered = kept(&was, &is) != kept(&is, &was);
    Some((moves, old != new || reordered))
}

/// `manifest`'s steps by name with their enclosing block (when inside one),
/// taken out of it in run order, including steps nested inside blocks.
fn take_steps(manifest: &mut Value) -> Vec<(String, Option<String>, Value)> {
    let steps = manifest
        .as_mapping_mut()
        .and_then(|map| map.remove("steps"))
        .and_then(|steps| steps.as_sequence().cloned())
        .unwrap_or_default();
    let mut out = Vec::new();
    for mut step in steps {
        let name = step
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let inner = step
            .as_mapping_mut()
            .and_then(|map| map.remove("steps"))
            .and_then(|steps| steps.as_sequence().cloned());
        out.push((name.clone(), None, step));
        if let Some(inner) = inner {
            for child in inner {
                let child_name = child
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                out.push((child_name, Some(name.clone()), child));
            }
        }
    }
    out
}

/// The names of the steps in the Protocol text `text`, in order, or `None` when
/// it does not read.
#[must_use]
pub fn step_names(text: &str) -> Option<Vec<String>> {
    let mut manifest: Value = serde_yaml::from_str(text).ok()?;
    Some(
        take_steps(&mut manifest)
            .into_iter()
            .map(|(name, _, _)| name)
            .collect(),
    )
}

/// Each step's SQL file in the Protocol text `text`, with the step's name: only
/// relative files inside the folder, normalised to `/`-separated paths without
/// leading `./`.
fn sql_files(text: &str) -> Vec<(String, String)> {
    let Ok(mut manifest) = serde_yaml::from_str::<Value>(text) else {
        return Vec::new();
    };
    take_steps(&mut manifest)
        .into_iter()
        .flat_map(|(name, _, step)| {
            ["sql", "check", "measure"]
                .into_iter()
                .filter_map(|key| step.get(key).and_then(Value::as_str))
                .filter_map(normalise_inside_path)
                .map(|file| (name.clone(), file))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Normalise `raw` into a `/`-separated relative path inside the Protocol
/// folder, or `None` if it is empty, absolute, or escapes via `..`.
fn normalise_inside_path(raw: &str) -> Option<String> {
    let mut parts = Vec::new();
    for component in Path::new(raw).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_str()?.to_owned()),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Convert a normalised `/`-separated path inside `dir` back to an OS path.
fn join_inside_path(dir: &Path, rel: &str) -> PathBuf {
    let mut path = dir.to_path_buf();
    for part in rel.split('/') {
        path.push(part);
    }
    path
}

/// The step SQL files and optional `model.ossie.yaml` text recorded for one
/// version of a Protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolState {
    /// Relative `/`-separated path inside the Protocol folder -> exact SQL text
    /// for each `sql:`, `check:`, and `measure:` file named by that version's
    /// manifest.
    pub sql: BTreeMap<String, String>,
    /// The Protocol folder's `model.ossie.yaml` text at that version, if the
    /// folder held one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Capture the current step SQL files referenced by `manifest_text` and the
/// folder's `model.ossie.yaml` (if present).
#[must_use]
pub fn capture_protocol_state(dir: &Path, manifest_text: &str) -> ProtocolState {
    let mut sql = BTreeMap::new();
    for (_, rel) in sql_files(manifest_text) {
        if sql.contains_key(&rel) {
            continue;
        }
        let path = join_inside_path(dir, &rel);
        if let Ok(text) = std::fs::read_to_string(&path) {
            sql.insert(rel, text);
        }
    }
    let model = read_model_file(dir);
    ProtocolState { sql, model }
}

fn read_model_file(dir: &Path) -> Option<String> {
    let path = dir.join(MODEL_FILENAME);
    path.is_file()
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()
}

/// State file path for `version_id` under `key_dir`.
fn state_file_path(key_dir: &Path, version_id: &str) -> Option<PathBuf> {
    // Entry ids are `<millis>-<seq>-<kind>`; refuse any path-shaped string.
    if version_id.is_empty()
        || !version_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(
        key_dir
            .join(STATE_DIR_NAME)
            .join(format!("{version_id}.json")),
    )
}

/// Write `state` atomically under `key_dir/protocol-state/<version_id>.json`.
fn write_protocol_state(
    key_dir: &Path,
    version_id: &str,
    state: &ProtocolState,
) -> Result<(), String> {
    let path = state_file_path(key_dir, version_id)
        .ok_or_else(|| format!("invalid version id: {version_id}"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("{} cannot be created: {e}", parent.display()))?;
    }
    let bytes = serde_json::to_vec(state)
        .map_err(|e| format!("could not serialise recorded step SQL: {e}"))?;
    write_atomic(&path, &bytes).map_err(|e| e.reason().to_owned())
}

/// Read `ProtocolState` for `version_id` from `key_dir`, adopting it from an
/// older key directory when the Protocol folder was renamed, moved, or copied
/// (mirroring `arc`'s `LocalHistory::adopt`).
fn read_protocol_state(
    root: &Path,
    manifest_path: &Path,
    version_id: &str,
) -> Result<Option<ProtocolState>, String> {
    let canonical = canonical_file_path(manifest_path).map_err(|e| e.reason().to_owned())?;
    let key_dir = store_key_dir(root, &canonical);
    if let Some(state) = read_state_in(&key_dir, version_id)? {
        return Ok(Some(state));
    }
    // Check if the folder's version log names `version_id` and another key in
    // the same history root holds its `ProtocolState` (after a rename/move/copy).
    let logged_ids: Vec<String> = logged_for(manifest_path)
        .into_iter()
        .map(|line| line.version)
        .collect();
    if !logged_ids.iter().any(|id| id == version_id) {
        return Ok(None);
    }
    let Some(adopted) = find_state_in_holders(root, &key_dir, version_id, &logged_ids) else {
        return Ok(None);
    };
    // Best-effort copy into this folder's key dir so future reads are local.
    let _ = write_protocol_state(&key_dir, version_id, &adopted);
    Ok(Some(adopted))
}

fn read_state_in(key_dir: &Path, version_id: &str) -> Result<Option<ProtocolState>, String> {
    let Some(path) = state_file_path(key_dir, version_id) else {
        return Ok(None);
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{} cannot be read: {e}", path.display())),
    };
    let state = serde_json::from_slice::<ProtocolState>(&bytes)
        .map_err(|e| format!("{} could not be read as step SQL: {e}", path.display()))?;
    Ok(Some(state))
}

/// Search other `arcform.yaml` key directories under `root` for `version_id`'s
/// `ProtocolState`, preferring the key holding the most versions named by
/// `logged_ids` (matching `arc`'s `LocalHistory::holders`).
fn find_state_in_holders(
    root: &Path,
    skip_key: &Path,
    version_id: &str,
    logged_ids: &[String],
) -> Option<ProtocolState> {
    let listing = std::fs::read_dir(root).ok()?;
    let mut keys: Vec<PathBuf> = listing.flatten().map(|e| e.path()).collect();
    keys.sort();
    let mut candidates: Vec<(usize, PathBuf)> = Vec::new();
    for key in keys {
        if key == skip_key || !key.is_dir() {
            continue;
        }
        let Ok(spec_path) = std::fs::read_to_string(key.join(SPEC_PATH_FILE)) else {
            continue;
        };
        let spec_path = spec_path.strip_suffix('\n').unwrap_or(&spec_path);
        if !Path::new(spec_path).ends_with(MANIFEST_FILENAME) {
            continue;
        }
        if state_file_path(&key, version_id).is_none_or(|p| !p.is_file()) {
            continue;
        }
        let overlap = logged_ids
            .iter()
            .filter(|id| state_file_path(&key, id).is_some_and(|p| p.is_file()))
            .count();
        candidates.push((overlap, key));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (_, key) in candidates {
        if let Ok(Some(state)) = read_state_in(&key, version_id) {
            return Some(state);
        }
    }
    None
}

/// Remove any `protocol-state/<id>.json` whose `id` is no longer kept in
/// `kept_ids`. Best-effort.
fn prune_protocol_states(key_dir: &Path, kept_ids: &BTreeSet<&str>) {
    let dir = key_dir.join(STATE_DIR_NAME);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        if !kept_ids.contains(stem) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Write `text` as `file`, whole or not at all.
fn write_whole(file: &Path, text: &str) -> Result<(), String> {
    let said = |e: std::io::Error| format!("{} cannot be written: {e}", file.display());
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(said)?;
    }
    write_atomic(file, text.as_bytes()).map_err(|e| e.reason().to_owned())
}

fn remove_if_exists(file: &Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{} cannot be removed: {e}", file.display())),
    }
}

/// **One Protocol write's capture of step SQL and `model.ossie.yaml`**: begun
/// before `arc` mutates `arcform.yaml` and finished after the mutation lands.
///
/// Any new version entry `arc` created whose manifest bytes match the pre-write
/// manifest receives the pre-write [`ProtocolState`], and any new entry whose
/// manifest bytes match the post-write manifest receives the post-write
/// [`ProtocolState`]. Existing entries already recorded are never overwritten,
/// so a SQL rewrite that runs ahead of removing an obsolete clean step does not
/// disturb the earlier version's SQL.
#[derive(Debug)]
pub struct ProtocolSnapshot {
    store: HistoryStore,
    dir: PathBuf,
    entries_before: Option<BTreeSet<String>>,
    manifest_before: Option<String>,
    state_before: Option<ProtocolState>,
}

impl ProtocolSnapshot {
    /// Capture the Protocol folder's current manifest, step SQL, model file,
    /// and existing history entry ids ahead of a mutation.
    #[must_use]
    pub fn begin(store: &HistoryStore, dir: &Path) -> Self {
        let entries_before = store
            .open()
            .ok()
            .and_then(|history| history.entries(dir).ok())
            .map(|entries| entries.into_iter().map(|e| e.id).collect());
        let manifest_before = std::fs::read_to_string(dir.join(MANIFEST_FILENAME)).ok();
        let state_before = manifest_before
            .as_deref()
            .map(|text| capture_protocol_state(dir, text));
        Self {
            store: store.clone(),
            dir: dir.to_path_buf(),
            entries_before,
            manifest_before,
            state_before,
        }
    }

    /// Record [`ProtocolState`] for each new version entry created in `store`
    /// since [`Self::begin`]. Best-effort: a recording failure never blocks a
    /// write that already succeeded.
    pub fn finish(self) {
        let Some(entries_before) = self.entries_before else {
            return;
        };
        let Ok(history) = self.store.open() else {
            return;
        };
        let Ok(entries_after) = history.entries(&self.dir) else {
            return;
        };
        let manifest_path = self.dir.join(MANIFEST_FILENAME);
        let Ok(canonical) = canonical_file_path(&manifest_path) else {
            return;
        };
        let key_dir = store_key_dir(history.root(), &canonical);
        let manifest_after = std::fs::read_to_string(&manifest_path).ok();
        let state_after = manifest_after
            .as_deref()
            .map(|text| capture_protocol_state(&self.dir, text));

        for entry in &entries_after {
            if entries_before.contains(&entry.id) {
                continue;
            }
            if state_file_path(&key_dir, &entry.id).is_some_and(|p| p.exists()) {
                continue;
            }
            let Ok(entry_text) = history.read(&self.dir, &entry.id) else {
                continue;
            };
            if manifest_after.as_deref() == Some(entry_text.as_str()) {
                if let Some(state) = &state_after {
                    let _ = write_protocol_state(&key_dir, &entry.id, state);
                }
            } else if self.manifest_before.as_deref() == Some(entry_text.as_str()) {
                if let Some(state) = &self.state_before {
                    let _ = write_protocol_state(&key_dir, &entry.id, state);
                }
            }
        }

        let kept: BTreeSet<&str> = entries_after.iter().map(|e| e.id.as_str()).collect();
        prune_protocol_states(&key_dir, &kept);
    }
}

/// Files written to `dir` by [`HistoryStore::stage_step_protocol_back`], ready
/// to be committed into history once the Protocol reopens cleanly or rolled
/// back if reopening fails.
#[derive(Debug)]
pub struct StagedStepBack {
    store: HistoryStore,
    dir: PathBuf,
    replaced_manifest: String,
    replaced_state: ProtocolState,
    target_manifest: String,
    target_state: ProtocolState,
    /// `(abs_path, previous_bytes)` for each SQL file written or created.
    sql_writes: Vec<(PathBuf, Option<String>)>,
    /// `(abs_path, previous_bytes)` for each SQL file removed because the
    /// target version no longer names it.
    sql_drops: Vec<(PathBuf, String)>,
    /// `(abs_path, previous_bytes)` when `model.ossie.yaml` was modified.
    model_write: Option<(PathBuf, Option<String>)>,
    /// Existing `models/02_silver_*.sql` and `models/02_failed_*.sql` files
    /// before staging so rollback can remove any newly generated silver files
    /// written during a failed multi-table reopen.
    silver_files_before: BTreeSet<PathBuf>,
}

impl StagedStepBack {
    /// **Commit the staged step back into history**: checkpoint the replaced
    /// manifest with its on-disk SQL and model (updating the newest entry if
    /// `arc` deduplicated the checkpoint onto it), then record the restored
    /// manifest as an unmerged save with its SQL and model.
    ///
    /// # Errors
    ///
    /// Why the history store could not be opened or written.
    pub fn commit(self) -> Result<(), String> {
        let history = self.store.open().map_err(|e| e.reason().to_owned())?;
        let said = |e: arc::spec::Error| e.to_string();
        let manifest_path = self.dir.join(MANIFEST_FILENAME);
        let canonical = canonical_file_path(&manifest_path).map_err(|e| e.reason().to_owned())?;
        let key_dir = store_key_dir(history.root(), &canonical);

        // 1. Checkpoint the replaced state. If `arc` deduplicates because the
        //    newest entry already has the exact replaced manifest bytes (for
        //    example after standalone SQL rewrites), record the replaced
        //    on-disk SQL/model against that newest entry so stepping forward
        //    restores what was actually replaced.
        let checkpoint = history
            .record_checkpoint(&self.dir, &self.replaced_manifest)
            .map_err(said)?;
        let replaced_id = match checkpoint {
            Some(entry) => Some(entry.id),
            None => history
                .entries(&self.dir)
                .map_err(said)?
                .last()
                .filter(|entry| {
                    history.read(&self.dir, &entry.id).ok().as_deref()
                        == Some(self.replaced_manifest.as_str())
                })
                .map(|entry| entry.id.clone()),
        };
        if let Some(id) = replaced_id {
            write_protocol_state(&key_dir, &id, &self.replaced_state)?;
        }

        // 2. Record the restored manifest as a Save. If reopening regenerated
        //    silver steps in `arcform.yaml` (multi-table Protocols), record the
        //    on-disk manifest and state so the new Save matches disk.
        let disk_manifest = std::fs::read_to_string(&manifest_path).ok();
        let (final_manifest, final_state) = match disk_manifest {
            Some(ref disk) if disk != &self.target_manifest => {
                let state = capture_protocol_state(&self.dir, disk);
                (disk.clone(), state)
            }
            _ => (self.target_manifest, self.target_state),
        };
        if let Some(entry) = history
            .record_save_unmerged(&self.dir, &final_manifest)
            .map_err(said)?
        {
            write_protocol_state(&key_dir, &entry.id, &final_state)?;
        }

        if let Ok(entries) = history.entries(&self.dir) {
            let kept: BTreeSet<&str> = entries.iter().map(|e| e.id.as_str()).collect();
            prune_protocol_states(&key_dir, &kept);
        }
        Ok(())
    }

    /// **Put the Protocol folder back** to the exact bytes it held before
    /// [`HistoryStore::stage_step_protocol_back`], leaving history untouched.
    ///
    /// # Errors
    ///
    /// Every file that could not be restored, joined into one sentence.
    pub fn rollback(self) -> Result<(), String> {
        let mut errors = Vec::new();
        // Restore the step SQL files the replaced version held (including
        // silver/failed files rewritten or removed during a failed multi-table
        // reopen; `rollback_restores_overwritten_and_cleans_extra_silver_sql_files`).
        for (rel, old) in &self.replaced_state.sql {
            let path = join_inside_path(&self.dir, rel);
            if let Err(e) = write_whole(&path, old) {
                errors.push(e);
            }
        }
        for (path, old) in &self.sql_drops {
            if let Err(e) = write_whole(path, old) {
                errors.push(e);
            }
        }
        for (path, old) in &self.sql_writes {
            let res = match old {
                Some(text) => write_whole(path, text),
                None => remove_if_exists(path),
            };
            if let Err(e) = res {
                errors.push(e);
            }
        }
        for path in silver_sql_files(&self.dir) {
            if !self.silver_files_before.contains(&path) {
                if let Err(e) = remove_if_exists(&path) {
                    errors.push(e);
                }
            }
        }
        if let Some((path, old)) = &self.model_write {
            let res = match old {
                Some(text) => write_whole(path, text),
                None => remove_if_exists(path),
            };
            if let Err(e) = res {
                errors.push(e);
            }
        }
        if let Err(e) = write_whole(&self.dir.join(MANIFEST_FILENAME), &self.replaced_manifest) {
            errors.push(e);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

/// Existing `models/02_silver_*.sql` and `models/02_failed_*.sql` files in
/// `dir`.
fn silver_sql_files(dir: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(dir.join("models")) else {
        return found;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.ends_with(".sql")
            && (name.starts_with("02_silver_") || name.starts_with("02_failed_"))
        {
            found.insert(entry.path());
        }
    }
    found
}

impl HistoryStore {
    /// Whether this store holds a recorded [`ProtocolState`] for version `id`
    /// of the Protocol in `dir`.
    #[must_use]
    pub fn has_protocol_state(&self, dir: &Path, id: &str) -> bool {
        let Ok(history) = self.open() else {
            return false;
        };
        read_protocol_state(history.root(), &dir.join(MANIFEST_FILENAME), id)
            .ok()
            .flatten()
            .is_some()
    }

    /// Read the recorded [`ProtocolState`] for version `id` of the Protocol in
    /// `dir`, if one was recorded.
    ///
    /// # Errors
    ///
    /// Why the store could not be opened or the state file could not be read.
    pub fn read_protocol_state(
        &self,
        dir: &Path,
        id: &str,
    ) -> Result<Option<ProtocolState>, String> {
        let history = self.open().map_err(|e| e.reason().to_owned())?;
        read_protocol_state(history.root(), &dir.join(MANIFEST_FILENAME), id)
    }

    /// **Record a [`ProtocolState`] for the newest version of `dir`** after a
    /// save that wrote `arcform.yaml` directly through `LocalHistory`, or when
    /// a test seeds a version. Best-effort when called with no error handling.
    ///
    /// # Errors
    ///
    /// Why the store could not be opened or the state could not be written.
    pub fn record_protocol_state_for(
        &self,
        dir: &Path,
        version_id: &str,
        state: &ProtocolState,
    ) -> Result<(), String> {
        let history = self.open().map_err(|e| e.reason().to_owned())?;
        let manifest_path = dir.join(MANIFEST_FILENAME);
        let canonical = canonical_file_path(&manifest_path).map_err(|e| e.reason().to_owned())?;
        let key_dir = store_key_dir(history.root(), &canonical);
        write_protocol_state(&key_dir, version_id, state)
    }

    /// **Refresh the recorded [`ProtocolState`] (step SQL and `model.ossie.yaml`)**
    /// of the newest version of `dir` when that version already has a recorded
    /// state and its manifest matches `dir/arcform.yaml`.
    ///
    /// Called after a join materialisation, rewrite, or drop finishes updating
    /// step SQL and `model.ossie.yaml` following its `arc` manifest mutation, so
    /// the version recorded by that action keeps step SQL and model metadata in
    /// lockstep. Versions without an existing [`ProtocolState`] are left
    /// untouched.
    pub fn refresh_latest_model(&self, dir: &Path) {
        let Ok(history) = self.open() else {
            return;
        };
        let Ok(entries) = history.entries(dir) else {
            return;
        };
        let Some(last) = entries.last() else {
            return;
        };
        let manifest_path = dir.join(MANIFEST_FILENAME);
        let Ok(manifest_now) = std::fs::read_to_string(&manifest_path) else {
            return;
        };
        if history.read(dir, &last.id).ok().as_deref() != Some(manifest_now.as_str()) {
            return;
        }
        let Ok(canonical) = canonical_file_path(&manifest_path) else {
            return;
        };
        let key_dir = store_key_dir(history.root(), &canonical);
        let Ok(Some(state)) = read_state_in(&key_dir, &last.id) else {
            return;
        };
        let state_now = capture_protocol_state(dir, &manifest_now);
        if state != state_now {
            let _ = write_protocol_state(&key_dir, &last.id, &state_now);
        }
    }

    /// **Write the files of version `id` into `dir`** and return a
    /// [`StagedStepBack`] handle to either [`StagedStepBack::commit`] into
    /// history or [`StagedStepBack::rollback`] if reopening fails.
    ///
    /// Everything is read and validated before a single file is touched.
    ///
    /// # Errors
    ///
    /// Why it was not stepped back, in a sentence: the version is not on this
    /// machine, its manifest no longer parses, it has no recorded step SQL, a
    /// step's SQL is missing from its record, the folder is already at this
    /// version, only the SQL/model differs from now, or a file cannot be
    /// written.
    pub fn stage_step_protocol_back(&self, dir: &Path, id: &str) -> Result<StagedStepBack, String> {
        let history = self.open().map_err(|e| e.reason().to_owned())?;
        let said = |e: arc::spec::Error| e.to_string();
        let entries = history.entries(dir).map_err(said)?;
        if !entries.iter().any(|entry| entry.id == id) {
            return Err("This version's text is not kept on this machine.".to_owned());
        }
        let target_manifest = history.read(dir, id).map_err(said)?;
        if step_names(&target_manifest).is_none() {
            return Err("This version's steps can no longer be read.".to_owned());
        }

        let manifest_path = dir.join(MANIFEST_FILENAME);
        let target_state = read_protocol_state(history.root(), &manifest_path, id)?
            .ok_or_else(|| NO_RECORDED_SQL_REASON.to_owned())?;

        // Every relative SQL/check/measure file named by the target version
        // must be present in its recorded state.
        let target_files = sql_files(&target_manifest);
        let mut target_sql_set: BTreeSet<String> = BTreeSet::new();
        let mut planned_writes: Vec<(PathBuf, Option<String>, String)> = Vec::new();
        for (step, rel) in &target_files {
            if !target_sql_set.insert(rel.clone()) {
                continue;
            }
            let then = target_state.sql.get(rel).ok_or_else(|| {
                format!(
                    "This version has no recorded SQL for step {step} ({rel}), so the Protocol \
                     cannot step back to it."
                )
            })?;
            let abs = join_inside_path(dir, rel);
            let now = std::fs::read_to_string(&abs).ok();
            if now.as_deref() != Some(then.as_str()) {
                planned_writes.push((abs, now, then.clone()));
            }
        }

        let replaced_manifest = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("{} cannot be read: {e}", manifest_path.display()))?;
        let replaced_state = capture_protocol_state(dir, &replaced_manifest);

        // SQL files named only by the replaced version are removed after the
        // manifest changes, and kept in memory for rollback.
        let mut planned_drops: Vec<(PathBuf, String)> = Vec::new();
        let mut seen_drops: BTreeSet<String> = BTreeSet::new();
        for (_, rel) in sql_files(&replaced_manifest) {
            if target_sql_set.contains(&rel) || !seen_drops.insert(rel.clone()) {
                continue;
            }
            let abs = join_inside_path(dir, &rel);
            if let Ok(now) = std::fs::read_to_string(&abs) {
                planned_drops.push((abs, now));
            }
        }

        // Restore or remove `model.ossie.yaml` so it matches the target
        // version's recorded model state (including removing it when stepping
        // back to a version recorded before `model.ossie.yaml` existed).
        let model_path = dir.join(MODEL_FILENAME);
        let now_model = read_model_file(dir);
        let planned_model = (now_model != target_state.model)
            .then(|| (model_path, now_model, target_state.model.clone()));

        let silver_files_before = silver_sql_files(dir);

        if target_manifest == replaced_manifest {
            if planned_writes.is_empty() && planned_drops.is_empty() && planned_model.is_none() {
                return Err("The Protocol is already at this version.".to_owned());
            }
            return Err(
                "Only the step SQL or model differs between this version and now, so stepping \
                 back to it could not be undone."
                    .to_owned(),
            );
        }

        // Apply all writes; roll back on the first I/O failure.
        let mut applied_writes: Vec<(PathBuf, Option<String>)> =
            Vec::with_capacity(planned_writes.len());
        let undo_writes = |writes: &[(PathBuf, Option<String>)]| {
            for (path, old) in writes {
                let _ = match old {
                    Some(text) => write_whole(path, text),
                    None => remove_if_exists(path),
                };
            }
        };
        for (abs, now, then) in planned_writes {
            if let Err(why) = write_whole(&abs, &then) {
                undo_writes(&applied_writes);
                return Err(why);
            }
            applied_writes.push((abs, now));
        }

        let applied_model = if let Some((model_path, now_model, then_model)) = planned_model {
            let res = match &then_model {
                Some(text) => write_whole(&model_path, text),
                None => remove_if_exists(&model_path),
            };
            if let Err(why) = res {
                undo_writes(&applied_writes);
                return Err(why);
            }
            Some((model_path, now_model))
        } else {
            None
        };

        if let Err(why) = write_whole(&manifest_path, &target_manifest) {
            if let Some((model_path, old_model)) = &applied_model {
                let _ = match old_model {
                    Some(text) => write_whole(model_path, text),
                    None => remove_if_exists(model_path),
                };
            }
            undo_writes(&applied_writes);
            return Err(why);
        }

        let mut removed_drops: Vec<(PathBuf, String)> = Vec::with_capacity(planned_drops.len());
        for (abs, old) in planned_drops {
            if remove_if_exists(&abs).is_ok() {
                removed_drops.push((abs, old));
            }
        }

        Ok(StagedStepBack {
            store: self.clone(),
            dir: dir.to_path_buf(),
            replaced_manifest,
            replaced_state,
            target_manifest,
            target_state,
            sql_writes: applied_writes,
            sql_drops: removed_drops,
            model_write: applied_model,
            silver_files_before,
        })
    }

    /// **Step the Protocol in `dir` back to its version `id`**: write its
    /// manifest, recorded step SQL, and recorded `model.ossie.yaml`, and commit
    /// the replaced and restored versions into history.
    ///
    /// # Errors
    ///
    /// As [`Self::stage_step_protocol_back`] and [`StagedStepBack::commit`].
    pub fn step_protocol_back(&self, dir: &Path, id: &str) -> Result<(), String> {
        let staged = self.stage_step_protocol_back(dir, id)?;
        staged.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "bf-protocol-history-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("p/models")).unwrap();
            Self(dir)
        }

        fn dir(&self) -> PathBuf {
            self.0.join("p")
        }

        fn store(&self) -> HistoryStore {
            HistoryStore::At(self.0.join("history"))
        }

        /// Write `steps` into `arcform.yaml`, record a save, and record its
        /// `ProtocolState` through `ProtocolSnapshot`.
        fn save(&self, steps: &[&str]) -> String {
            let snap = ProtocolSnapshot::begin(&self.store(), &self.dir());
            let text = manifest(steps);
            std::fs::write(self.dir().join(MANIFEST_FILENAME), &text).unwrap();
            let history = self.store().open().unwrap();
            let entry = history
                .record_save_unmerged(&self.dir(), &text)
                .unwrap()
                .expect("a version");
            snap.finish();
            entry.id
        }

        /// Record a save directly through `LocalHistory` WITHOUT recording
        /// step SQL (as `arc` outside Brightfield or an older Brightfield does).
        fn save_without_sql_record(&self, steps: &[&str]) -> String {
            let text = manifest(steps);
            std::fs::write(self.dir().join(MANIFEST_FILENAME), &text).unwrap();
            let history = self.store().open().unwrap();
            history
                .record_save_unmerged(&self.dir(), &text)
                .unwrap()
                .expect("a version")
                .id
        }

        /// Simulate `arc` editing `arcform.yaml` (checkpoint + save) inside
        /// Brightfield via `ProtocolSnapshot`.
        fn edit_via_arc(&self, next_steps: &[&str], mutate_sql: impl FnOnce()) -> String {
            let snap = ProtocolSnapshot::begin(&self.store(), &self.dir());
            let before = std::fs::read_to_string(self.dir().join(MANIFEST_FILENAME)).ok();
            let history = self.store().open().unwrap();
            if let Some(before) = before {
                let _ = history.record_checkpoint(&self.dir(), &before).unwrap();
            }
            mutate_sql();
            let text = manifest(next_steps);
            std::fs::write(self.dir().join(MANIFEST_FILENAME), &text).unwrap();
            let entry = history
                .record_save_unmerged(&self.dir(), &text)
                .unwrap()
                .expect("a version");
            snap.finish();
            entry.id
        }

        fn sql(&self, step: &str) -> PathBuf {
            self.dir().join(format!("models/{step}.sql"))
        }

        fn model_path(&self) -> PathBuf {
            self.dir().join(MODEL_FILENAME)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn manifest(steps: &[&str]) -> String {
        let mut text = "name: orders\nengine: duckdb\nsteps:\n".to_owned();
        for step in steps {
            text.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
        }
        text
    }

    fn read(path: PathBuf) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn rewrite(s: &Scratch, step: &str, sql: &str) {
        let file = s.sql(step);
        let history = s.store().open().unwrap();
        if let Ok(before) = std::fs::read_to_string(&file) {
            history.record_checkpoint_for_file(&file, &before).unwrap();
        }
        std::fs::write(&file, sql).unwrap();
        history.record_save_unmerged_for_file(&file, sql).unwrap();
    }

    #[test]
    fn a_change_names_the_steps_added_changed_and_removed() {
        let (moves, beyond) =
            steps_changed(&manifest(&["a", "b"]), &manifest(&["a", "c"])).unwrap();
        assert_eq!(
            moves,
            [
                ("c".to_owned(), StepMove::Added),
                ("b".to_owned(), StepMove::Removed)
            ]
        );
        assert!(!beyond);
        let edited = manifest(&["a"]).replace("models/a.sql", "models/z.sql");
        let (moves, _) = steps_changed(&manifest(&["a"]), &edited).unwrap();
        assert_eq!(moves, [("a".to_owned(), StepMove::Changed)]);
        let (moves, beyond) =
            steps_changed(&manifest(&["a", "b"]), &manifest(&["b", "a"])).unwrap();
        assert!(moves.is_empty() && beyond, "a new order is a change");
    }

    #[test]
    fn version_without_recorded_sql_is_refused_and_nothing_is_written() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        let external = s.save_without_sql_record(&["a"]);
        assert!(!s.store().has_protocol_state(&s.dir(), &external));
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let _later = s.save(&["a", "b"]);

        let why = s
            .store()
            .step_protocol_back(&s.dir(), &external)
            .unwrap_err();
        assert_eq!(why, NO_RECORDED_SQL_REASON);
        assert_eq!(read(s.dir().join(MANIFEST_FILENAME)), manifest(&["a", "b"]));
        assert!(s.sql("b").is_file());
    }

    #[test]
    fn step_back_and_forward_survives_more_than_fifty_rewrites_of_one_step() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        let v1 = s.save(&["a"]);
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let v2 = s.save(&["a", "b"]);

        // Rewrite step `a` 65 times (> HISTORY_MAX_ENTRIES = 50), so arc's
        // per-file history for `models/a.sql` has completely pruned `SELECT 1`.
        for n in 2..=66 {
            rewrite(&s, "a", &format!("SELECT {n}"));
        }
        assert_eq!(read(s.sql("a")), "SELECT 66");

        for _ in 0..3 {
            s.store().step_protocol_back(&s.dir(), &v1).unwrap();
            assert_eq!(read(s.sql("a")), "SELECT 1");
            assert!(!s.sql("b").exists());

            s.store().step_protocol_back(&s.dir(), &v2).unwrap();
            assert_eq!(read(s.sql("a")), "SELECT 66");
            assert_eq!(read(s.sql("b")), "SELECT 2");
        }
    }

    #[test]
    fn dropped_clean_step_with_join_rewrite_keeps_both_versions_exact() {
        let s = Scratch::new();
        std::fs::write(s.sql("clean"), "SELECT trim(k) FROM raw").unwrap();
        std::fs::write(s.sql("joined"), "FROM clean JOIN raw_2").unwrap();
        std::fs::write(s.model_path(), "version: 1\n# with clean step\n").unwrap();
        let with_clean = s.save(&["clean", "joined"]);

        // Simulate `rewrite_committed_join`: rewrite `joined` first, then
        // remove `clean`, then update `model.ossie.yaml`.
        rewrite(&s, "joined", "FROM raw JOIN raw_2");
        let without_clean = s.edit_via_arc(&["joined"], || {
            std::fs::remove_file(s.sql("clean")).unwrap();
        });
        std::fs::write(s.model_path(), "version: 1\n# without clean step\n").unwrap();
        s.store().refresh_latest_model(&s.dir());

        for _ in 0..3 {
            s.store().step_protocol_back(&s.dir(), &with_clean).unwrap();
            assert_eq!(read(s.sql("clean")), "SELECT trim(k) FROM raw");
            assert_eq!(read(s.sql("joined")), "FROM clean JOIN raw_2");
            assert_eq!(read(s.model_path()), "version: 1\n# with clean step\n");

            s.store()
                .step_protocol_back(&s.dir(), &without_clean)
                .unwrap();
            assert!(!s.sql("clean").exists());
            assert_eq!(read(s.sql("joined")), "FROM raw JOIN raw_2");
            assert_eq!(read(s.model_path()), "version: 1\n# without clean step\n");
        }
    }

    #[test]
    fn removal_made_by_arc_leaving_sql_behind_steps_back_and_forward() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let both = s.save(&["a", "b"]);

        // External `arc edit-protocol delete` removes `b` from the manifest and
        // leaves `models/b.sql` on disk, with no recorded `ProtocolState`.
        let arc_removed = s.save_without_sql_record(&["a"]);
        assert!(s.sql("b").is_file());
        assert!(!s.store().has_protocol_state(&s.dir(), &arc_removed));

        // Stepping back to `both` succeeds and checkpoints the replaced state
        // (`[a]`) with its current SQL so undoing the step back works too.
        s.store().step_protocol_back(&s.dir(), &both).unwrap();
        assert_eq!(read(s.sql("a")), "SELECT 1");
        assert_eq!(read(s.sql("b")), "SELECT 2");

        // Stepping forward to the replaced `[a]` removes `b` cleanly.
        s.store()
            .step_protocol_back(&s.dir(), &arc_removed)
            .unwrap();
        assert_eq!(read(s.sql("a")), "SELECT 1");
        assert!(!s.sql("b").exists());
    }

    #[test]
    fn rollback_puts_manifest_sql_and_model_back_without_recording_history() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        std::fs::write(s.model_path(), "model-v1\n").unwrap();
        let v1 = s.save(&["a"]);

        std::fs::write(s.sql("a"), "SELECT 2").unwrap();
        std::fs::write(s.sql("b"), "SELECT 3").unwrap();
        std::fs::write(s.model_path(), "model-v2\n").unwrap();
        let _v2 = s.save(&["a", "b"]);

        let entries_before = s.store().open().unwrap().entries(&s.dir()).unwrap();
        let staged = s.store().stage_step_protocol_back(&s.dir(), &v1).unwrap();
        assert_eq!(read(s.sql("a")), "SELECT 1");
        assert!(!s.sql("b").exists());
        assert_eq!(read(s.model_path()), "model-v1\n");

        staged.rollback().unwrap();
        assert_eq!(read(s.sql("a")), "SELECT 2");
        assert_eq!(read(s.sql("b")), "SELECT 3");
        assert_eq!(read(s.model_path()), "model-v2\n");
        assert_eq!(read(s.dir().join(MANIFEST_FILENAME)), manifest(&["a", "b"]));
        let entries_after = s.store().open().unwrap().entries(&s.dir()).unwrap();
        assert_eq!(entries_after, entries_before);
    }

    #[test]
    fn renamed_folder_adopts_recorded_protocol_state() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        let v1 = s.save(&["a"]);
        std::fs::write(s.sql("b"), "SELECT 2").unwrap();
        let _v2 = s.save(&["a", "b"]);

        let moved = s.0.join("p_moved");
        std::fs::rename(s.dir(), &moved).unwrap();

        s.store().step_protocol_back(&moved, &v1).unwrap();
        assert_eq!(read(moved.join("models/a.sql")), "SELECT 1");
        assert!(!moved.join("models/b.sql").exists());
    }

    #[test]
    fn sql_only_diff_from_current_manifest_is_refused() {
        let s = Scratch::new();
        std::fs::write(s.sql("a"), "SELECT 1").unwrap();
        let v1 = s.save(&["a"]);
        rewrite(&s, "a", "SELECT 2");

        let why = s.store().step_protocol_back(&s.dir(), &v1).unwrap_err();
        assert!(why.contains("could not be undone"), "{why}");
        assert_eq!(read(s.sql("a")), "SELECT 2");
    }

    #[test]
    fn first_checkpoint_before_first_edit_receives_pre_edit_sql() {
        let s = Scratch::new();
        std::fs::write(s.dir().join(MANIFEST_FILENAME), manifest(&["load"])).unwrap();
        std::fs::write(s.sql("load"), "SELECT 42").unwrap();

        // No versions exist yet; the first `arc` edit checkpoints `[load]` and
        // saves `[load, added]`.
        let _v_added = s.edit_via_arc(&["load", "added"], || {
            std::fs::write(s.sql("added"), "SELECT 99").unwrap();
        });

        let entries = s.store().open().unwrap().entries(&s.dir()).unwrap();
        assert_eq!(entries.len(), 2);
        let v_initial = &entries[0].id;
        assert!(s.store().has_protocol_state(&s.dir(), v_initial));

        s.store().step_protocol_back(&s.dir(), v_initial).unwrap();
        assert_eq!(read(s.sql("load")), "SELECT 42");
        assert!(!s.sql("added").exists());
    }

    #[test]
    fn stepping_back_before_model_existed_removes_model_and_forward_restores_it() {
        let s = Scratch::new();
        std::fs::write(s.sql("load"), "SELECT 1").unwrap();
        let v_no_model = s.save(&["load"]);
        assert!(!s.model_path().exists());

        std::fs::write(s.sql("countries"), "SELECT 'AU' AS code").unwrap();
        std::fs::write(s.model_path(), "version: 0.2.0.dev0\nname: countries\n").unwrap();
        let v_with_model = s.save(&["load", "countries"]);

        // Stepping back removes `model.ossie.yaml`.
        s.store().step_protocol_back(&s.dir(), &v_no_model).unwrap();
        assert!(!s.model_path().exists());

        // Stepping forward brings `model.ossie.yaml` back.
        s.store()
            .step_protocol_back(&s.dir(), &v_with_model)
            .unwrap();
        assert_eq!(
            read(s.model_path()),
            "version: 0.2.0.dev0\nname: countries\n"
        );

        // Rolling back a staged removal puts `model.ossie.yaml` back.
        let staged = s
            .store()
            .stage_step_protocol_back(&s.dir(), &v_no_model)
            .unwrap();
        assert!(!s.model_path().exists());
        staged.rollback().unwrap();
        assert_eq!(
            read(s.model_path()),
            "version: 0.2.0.dev0\nname: countries\n"
        );
    }

    #[test]
    fn rollback_restores_overwritten_and_cleans_extra_silver_sql_files() {
        let s = Scratch::new();
        std::fs::write(s.dir().join("models/02_silver_a.sql"), "SELECT 1").unwrap();
        std::fs::write(s.sql("extra"), "SELECT 2").unwrap();
        let v1 = s.save(&["02_silver_a"]);
        let _v2 = s.save(&["02_silver_a", "extra"]);

        let staged = s.store().stage_step_protocol_back(&s.dir(), &v1).unwrap();
        // Simulate `write_silver` during a failed reopen overwriting an existing
        // silver file and creating a new one that did not exist before staging.
        std::fs::write(s.dir().join("models/02_silver_a.sql"), "SELECT 999").unwrap();
        let created = s.dir().join("models/02_silver_created_during_reopen.sql");
        std::fs::write(&created, "SELECT 888").unwrap();

        staged.rollback().unwrap();
        assert_eq!(read(s.dir().join("models/02_silver_a.sql")), "SELECT 1");
        assert!(!created.exists());
    }

    #[test]
    fn rewrite_committed_join_adding_clean_step_keeps_model_and_sql_in_lockstep() {
        let s = Scratch::new();
        std::fs::write(s.sql("load"), "SELECT 1").unwrap();
        std::fs::write(s.sql("joined"), "SELECT * FROM load -- plain join").unwrap();
        std::fs::write(s.model_path(), "version: 0.2.0.dev0\n# plain model\n").unwrap();
        let v1_plain = s.save(&["load", "joined"]);

        // Simulate `rewrite_committed_join` adding key cleaning:
        // 1) `prepare_clean_side` records `clean_l` and reorders it before
        //    `joined` while `joined.sql` still holds the pre-rewrite plain SQL.
        let v2_cleaned = s.edit_via_arc(&["load", "clean_l", "joined"], || {
            std::fs::write(s.sql("clean_l"), "SELECT trim(id) AS id FROM load").unwrap();
        });
        // 2) `rewrite_sql` updates `joined.sql` without changing `arcform.yaml`,
        //    then `write_updated_model` updates `model.ossie.yaml` and calls
        //    `refresh_latest_model`.
        std::fs::write(s.sql("joined"), "SELECT * FROM clean_l -- cleaned join").unwrap();
        std::fs::write(
            s.model_path(),
            "version: 0.2.0.dev0\n# cleaned model: clean_l\n",
        )
        .unwrap();
        s.store().refresh_latest_model(&s.dir());

        // 3) A later manifest edit moves HEAD past `v2_cleaned`.
        let _v3_extra = s.edit_via_arc(&["load", "clean_l", "joined", "extra"], || {
            std::fs::write(s.sql("extra"), "SELECT * FROM joined").unwrap();
        });

        // Stepping back to `v2_cleaned` restores BOTH the cleaned model AND the
        // rewritten join SQL referencing `clean_l`.
        s.store().step_protocol_back(&s.dir(), &v2_cleaned).unwrap();
        assert_eq!(
            read(s.sql("joined")),
            "SELECT * FROM clean_l -- cleaned join"
        );
        assert_eq!(
            read(s.model_path()),
            "version: 0.2.0.dev0\n# cleaned model: clean_l\n"
        );
        assert!(!s.sql("extra").exists());

        // Stepping back further to `v1_plain` restores the plain join SQL and
        // plain model and removes `clean_l`.
        s.store().step_protocol_back(&s.dir(), &v1_plain).unwrap();
        assert_eq!(read(s.sql("joined")), "SELECT * FROM load -- plain join");
        assert_eq!(read(s.model_path()), "version: 0.2.0.dev0\n# plain model\n");
        assert!(!s.sql("clean_l").exists());
    }

    #[test]
    fn moving_a_step_out_of_a_block_reports_it_as_changed() {
        let before = "\
name: p
steps:
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: a
        sql: models/a.sql
      - name: b
        sql: models/b.sql
  - name: c
    sql: models/c.sql
";
        let after = "\
name: p
steps:
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: a
        sql: models/a.sql
  - name: b
    sql: models/b.sql
  - name: c
    sql: models/c.sql
";
        let (moves, beyond) = steps_changed(before, after).expect("manifests read");
        assert!(
            moves.contains(&("b".to_string(), StepMove::Changed)),
            "moving step `b` out of block `gate` must report it changed: {moves:?}, beyond={beyond}"
        );
    }
}

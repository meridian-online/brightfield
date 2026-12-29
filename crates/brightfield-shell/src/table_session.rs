//! In-memory table sessions for step tables of a Protocol run.
//!
//! When a canvas grid opens any table produced by a Protocol run, the rows and
//! tiles come from the same [`LiveDashboard`] and [`crate::dashboard::Dashboard`]
//! machinery as the opening data file. Rather than writing specs, charts or snapshots inside the
//! Protocol folder or re-profiling the same step on a click back and forth,
//! [`TableSessions`] profiles each snapshotted table once into an 8-entry
//! in-memory cache keyed by [`ProfileKey`] and keeps its temporary Parquet
//! snapshots inside a per-process scratch directory outside Protocol folders.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

use brightfield_engine::semantic::{catalogue_in, SchemaCatalogue, TypeSourceSpec};
use brightfield_engine::{ColumnProfile, LoadOptions};
use brightfield_spec::analysis::ComponentPath;

use crate::app::Authored;
use crate::column_profiles::ProfileKey;
use crate::data_file::{columns_of, dashboard_for, OpenOptions, MATERIALISE_BUDGET_BYTES, SOURCE};
use crate::node_rows::NodeRows;
use crate::one_step::{facts, tiles_in_plot_order, ColumnFacts};
use crate::pipeline::{Composed, LiveDashboard};

/// The most table sessions kept in memory at once. Matches the 8-profile
/// ceiling on [`crate::column_profiles::ColumnProfiles`] so switching between
/// steps reuses already-profiled tables without growing unboundedly.
pub const MAX_SESSIONS: usize = 8;

static NEXT_DIR_ID: AtomicUsize = AtomicUsize::new(1);
static NEXT_GEN_ID: AtomicUsize = AtomicUsize::new(1);

type FileStamp = (Option<SystemTime>, u64);

/// Outcome of probing whether a Protocol's last run produced a table.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ProbeOutcome {
    Ready(PathBuf),
    NotReached(Option<String>),
    Error(String),
}

/// Cached result of checking whether a Protocol's last run produced a table.
#[derive(Clone, Debug)]
struct RunProbe {
    manifest: Option<FileStamp>,
    db_path: Option<PathBuf>,
    db: Option<FileStamp>,
    outcome: ProbeOutcome,
}

/// One cached table session: its live engine dashboard, first composition,
/// chosen per-column tiles, column metadata and committed selection handles.
pub(crate) struct SessionEntry {
    key: ProfileKey,
    spec: String,
    snapshot: PathBuf,
    profiles: Vec<ColumnProfile>,
    columns: Vec<ColumnFacts>,
    tiles: Vec<ColumnFacts>,
    authored: Option<Authored>,
    stacked_tiles: Option<usize>,
    composed: Option<Composed>,
    live: Option<LiveDashboard>,
    active_selections: Vec<(String, ComponentPath)>,
}

/// Everything the window checks out when moving the canvas onto a ran step's
/// table.
pub(crate) struct CheckedOutSession {
    pub(crate) spec: String,
    pub(crate) live: LiveDashboard,
    pub(crate) composed: Composed,
    pub(crate) profiles: Vec<ColumnProfile>,
    pub(crate) columns: Vec<ColumnFacts>,
    pub(crate) tiles: Vec<ColumnFacts>,
    pub(crate) authored: Option<Authored>,
    pub(crate) stacked_tiles: Option<usize>,
    pub(crate) active_selections: Vec<(String, ComponentPath)>,
}

/// Session state taken back out of cache to roll back an aborted transition.
pub(crate) struct ParkedSession {
    pub(crate) live: LiveDashboard,
    pub(crate) composed: Option<Composed>,
    pub(crate) active_selections: Vec<(String, ComponentPath)>,
}

/// Cached [`LiveDashboard`] sessions for ran step tables, plus the temporary
/// directory holding their exported Parquet snapshots outside Protocol
/// folders.
pub struct TableSessions {
    entries: Vec<SessionEntry>,
    type_source: Option<TypeSourceSpec>,
    extension_directory: Option<PathBuf>,
    catalogue: Option<Arc<SchemaCatalogue>>,
    catalogue_bundle: Option<PathBuf>,
    snapshot_root: RefCell<Option<PathBuf>>,
    run_probes: RefCell<BTreeMap<(PathBuf, String, bool), RunProbe>>,
    #[cfg(test)]
    manifest_loads: Cell<usize>,
    export_calls: Cell<usize>,
}

impl Default for TableSessions {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TableSessions {
    fn drop(&mut self) {
        // Drop parked LiveDashboards (stopping and joining their dense-region
        // workers) before removing the Parquet snapshot directory they may
        // read from
        // (`dropping_table_sessions_joins_parked_region_worker_before_deleting_snapshots`).
        self.entries.clear();
        self.clear_temp_snapshots();
    }
}

fn load_catalogue(
    type_source: &Option<TypeSourceSpec>,
) -> (Option<PathBuf>, Option<Arc<SchemaCatalogue>>) {
    match type_source {
        Some(TypeSourceSpec::Bundle(dir)) => (Some(dir.clone()), catalogue_in(dir).map(Arc::new)),
        _ => (None, None),
    }
}

impl TableSessions {
    /// An empty cache seeded with the packaged build's type source when present.
    #[must_use]
    pub fn new() -> Self {
        let type_source = LoadOptions::packaged().type_source;
        let (catalogue_bundle, catalogue) = load_catalogue(&type_source);
        Self {
            entries: Vec::new(),
            type_source,
            extension_directory: None,
            catalogue,
            catalogue_bundle,
            snapshot_root: RefCell::new(None),
            run_probes: RefCell::new(BTreeMap::new()),
            #[cfg(test)]
            manifest_loads: Cell::new(0),
            export_calls: Cell::new(0),
        }
    }

    /// Signal dense-region workers on parked table sessions to stop without
    /// waiting for their threads.
    pub(crate) fn stop_regions(&mut self) {
        for entry in &mut self.entries {
            if let Some(live) = &mut entry.live {
                live.regions_mut().stop_all();
            }
        }
    }

    /// Return the live dashboard for `(key, snapshot)`, profiling and loading
    /// `snapshot` on a miss and keeping at most [`MAX_SESSIONS`] entries in
    /// least-recently-used order.
    ///
    /// # Errors
    ///
    /// Propagates any schema-profiling, dashboard-selection or engine-load
    /// error with `snapshot`'s path.
    pub fn session_for(
        &mut self,
        key: &ProfileKey,
        snapshot: &Path,
    ) -> Result<&mut LiveDashboard, String> {
        let index = self.ensure_entry(key, snapshot)?;
        if self.entries[index].live.is_none() {
            let entry = &mut self.entries[index];
            let (live, _) = load_live_dashboard(
                &entry.snapshot,
                &entry.spec,
                &entry.profiles,
                &entry.columns,
                entry.tiles.len(),
            )?;
            entry.live = Some(live);
        }
        Ok(self.entries[index]
            .live
            .as_mut()
            .expect("live dashboard ensured above"))
    }

    /// Drop every cached session, run probe and temporary Parquet snapshot.
    pub fn drop_all(&mut self) {
        self.drop_except(None);
    }

    /// Drop cached sessions and run probes and delete temporary snapshots under
    /// the scratch root except `keep_snapshot` when it points inside that root.
    pub(crate) fn drop_except(&mut self, keep_snapshot: Option<&Path>) {
        self.entries.clear();
        self.run_probes.borrow_mut().clear();
        let Some(keep_path) = keep_snapshot else {
            self.clear_temp_snapshots();
            return;
        };
        let keep = std::fs::canonicalize(keep_path).unwrap_or_else(|_| keep_path.to_path_buf());
        let root_opt = self.snapshot_root.borrow().clone();
        let Some(root) = root_opt else {
            return;
        };
        let canon_root = std::fs::canonicalize(&root).unwrap_or(root);
        if !keep.starts_with(&canon_root) {
            self.clear_temp_snapshots();
            return;
        }
        prune_dir_except(&canon_root, &keep);
    }

    /// Remove `snapshot`'s generation folder when it belongs to this cache's
    /// scratch root and nothing live references it anymore.
    pub(crate) fn remove_snapshot_if_managed(&self, snapshot: &Path) {
        let Some(root) = self.snapshot_root.borrow().clone() else {
            return;
        };
        let canon_root = std::fs::canonicalize(&root).unwrap_or(root);
        let canon_snap = std::fs::canonicalize(snapshot).unwrap_or_else(|_| snapshot.to_path_buf());
        if !canon_snap.starts_with(&canon_root) {
            return;
        }
        if let Some(parent) = canon_snap.parent() {
            let is_gen = parent
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("gen-"));
            if is_gen && parent.starts_with(&canon_root) && parent != canon_root {
                let _ = std::fs::remove_dir_all(parent);
                return;
            }
        }
        let _ = std::fs::remove_file(canon_snap);
    }

    /// Update the type source and DuckDB extension directory inherited from the
    /// currently open file.
    pub(crate) fn set_type_source(
        &mut self,
        type_source: Option<TypeSourceSpec>,
        extension_directory: Option<PathBuf>,
    ) {
        let next_bundle = match &type_source {
            Some(TypeSourceSpec::Bundle(dir)) => Some(dir.as_path()),
            _ => None,
        };
        if next_bundle != self.catalogue_bundle.as_deref() {
            let (bundle, catalogue) = load_catalogue(&type_source);
            self.catalogue_bundle = bundle;
            self.catalogue = catalogue;
        }
        self.type_source = type_source;
        self.extension_directory = extension_directory;
    }

    /// Cached FineType schema catalogue for the active bundle, when present.
    pub(crate) fn catalogue_arc(&self) -> Option<Arc<SchemaCatalogue>> {
        self.catalogue.clone()
    }

    /// The active type source and extension directory.
    pub(crate) fn load_options(&self) -> (Option<TypeSourceSpec>, Option<PathBuf>) {
        (self.type_source.clone(), self.extension_directory.clone())
    }

    /// Check out a session for the window, reusing an existing cached entry if
    /// present and otherwise building one from `snapshot`.
    pub(crate) fn checkout_for(
        &mut self,
        key: &ProfileKey,
        snapshot: &Path,
    ) -> Result<CheckedOutSession, String> {
        let index = self.ensure_entry(key, snapshot)?;
        let entry = &mut self.entries[index];
        let (live, composed) = match (entry.live.take(), entry.composed.take()) {
            (Some(mut live), None) => {
                let composed = live
                    .present()
                    .map_err(|e| format!("{}: {e}", entry.snapshot.display()))?;
                (live, composed)
            }
            (Some(live), Some(composed)) => (live, composed),
            (None, _) => load_live_dashboard(
                &entry.snapshot,
                &entry.spec,
                &entry.profiles,
                &entry.columns,
                entry.tiles.len(),
            )?,
        };
        let active_selections = std::mem::take(&mut entry.active_selections);
        Ok(CheckedOutSession {
            spec: entry.spec.clone(),
            live,
            composed,
            profiles: entry.profiles.clone(),
            columns: entry.columns.clone(),
            tiles: entry.tiles.clone(),
            authored: entry.authored.clone(),
            stacked_tiles: entry.stacked_tiles,
            active_selections,
        })
    }

    /// Return a checked-out [`LiveDashboard`] to the cache entry matching `key`
    /// if that entry has not been evicted, promoting it to most recently used.
    pub(crate) fn park_live(
        &mut self,
        key: &ProfileKey,
        live: LiveDashboard,
        composed: Option<Composed>,
        active_selections: Vec<(String, ComponentPath)>,
    ) {
        if let Some(pos) = self.entries.iter().position(|entry| entry.key == *key) {
            let mut entry = self.entries.remove(pos);
            entry.live = Some(live);
            entry.composed = composed;
            entry.active_selections = active_selections;
            self.entries.push(entry);
        }
    }

    /// Take back a session that was just parked via [`Self::park_live`] (e.g.
    /// to roll back if the incoming checkout fails).
    pub(crate) fn restore_parked(&mut self, key: &ProfileKey) -> Option<ParkedSession> {
        let entry = self.entries.iter_mut().find(|entry| entry.key == *key)?;
        let live = entry.live.take()?;
        let composed = entry.composed.take();
        let active_selections = std::mem::take(&mut entry.active_selections);
        Some(ParkedSession {
            live,
            composed,
            active_selections,
        })
    }

    /// Whether the Protocol's last run produced `table` in its database.
    ///
    /// Cached per `(dir, table, confined)` against the manifest and run database
    /// metadata so steady-state frames avoid manifest parsing and DuckDB reads.
    /// While `run_in_flight` is set, cached ready probes are checked without
    /// opening DuckDB or parsing the manifest mid-run, as held by
    /// `has_run_table_skips_probing_while_a_run_is_in_flight`.
    pub(crate) fn has_run_table(
        &self,
        dir: &Path,
        table: &str,
        confined: bool,
        run_in_flight: bool,
        keep_snapshot: Option<&Path>,
    ) -> bool {
        if run_in_flight {
            let lower = table.to_lowercase();
            return matches!(
                self.run_probes
                    .borrow()
                    .get(&(dir.to_path_buf(), lower, confined))
                    .map(|probe| &probe.outcome),
                Some(ProbeOutcome::Ready(path)) if path.is_file()
            );
        }
        matches!(
            self.probe_run_table_full(dir, table, confined, keep_snapshot),
            ProbeOutcome::Ready(_)
        )
    }

    /// Export `table` from the Protocol's last run in `dir` into a fresh temp
    /// generation folder, reusing an up-to-date cached outcome when unchanged.
    pub(crate) fn snapshot_for(
        &self,
        dir: &Path,
        table: &str,
        confined: bool,
        keep_snapshot: Option<&Path>,
    ) -> Result<NodeRows, String> {
        match self.probe_run_table_full(dir, table, confined, keep_snapshot) {
            ProbeOutcome::Ready(path) => Ok(NodeRows::Ready {
                tables: vec![(table.to_string(), path)],
                sample: false,
            }),
            ProbeOutcome::NotReached(reason) => {
                let mut reasons = BTreeMap::new();
                if let Some(reason) = reason {
                    reasons.insert(table.to_string(), reason);
                }
                Ok(NodeRows::NotReached {
                    tables: vec![table.to_string()],
                    reasons,
                })
            }
            ProbeOutcome::Error(err) => Err(err),
        }
    }

    /// How many times a table was copied out of a Protocol's database.
    pub(crate) fn exports(&self) -> usize {
        self.export_calls.get()
    }

    #[cfg(test)]
    pub(crate) fn entries_len(&self) -> usize {
        self.entries.len()
    }

    fn ensure_entry(&mut self, key: &ProfileKey, snapshot: &Path) -> Result<usize, String> {
        if let Some(pos) = self.entries.iter().position(|entry| entry.key == *key) {
            if same_snapshot_path(&self.entries[pos].snapshot, snapshot) {
                let last = self.entries.len() - 1;
                if pos != last {
                    let entry = self.entries.remove(pos);
                    self.entries.push(entry);
                }
                return Ok(last);
            }
            let built = build_entry(
                key,
                snapshot,
                &self.type_source,
                &self.extension_directory,
                self.catalogue.as_deref(),
            )?;
            let stale = self.entries.remove(pos);
            let stale_snapshot = stale.snapshot.clone();
            drop(stale);
            self.entries.push(built);
            if !self.snapshot_in_use(&stale_snapshot, None)
                && !self.probe_references_snapshot(&stale_snapshot)
            {
                self.remove_snapshot_if_managed(&stale_snapshot);
            }
            return Ok(self.entries.len() - 1);
        }
        let built = build_entry(
            key,
            snapshot,
            &self.type_source,
            &self.extension_directory,
            self.catalogue.as_deref(),
        )?;
        if self.entries.len() >= MAX_SESSIONS {
            self.entries.remove(0);
        }
        self.entries.push(built);
        Ok(self.entries.len() - 1)
    }

    fn probe_references_snapshot(&self, snapshot: &Path) -> bool {
        self.run_probes.borrow().values().any(|probe| {
            matches!(
                &probe.outcome,
                ProbeOutcome::Ready(path) if same_snapshot_path(path, snapshot)
            )
        })
    }

    fn snapshot_in_use(&self, snapshot: &Path, keep_snapshot: Option<&Path>) -> bool {
        if keep_snapshot.is_some_and(|keep| same_snapshot_path(keep, snapshot)) {
            return true;
        }
        self.entries
            .iter()
            .any(|entry| same_snapshot_path(&entry.snapshot, snapshot))
    }

    fn store_probe(
        &self,
        key: (PathBuf, String, bool),
        probe: RunProbe,
        keep_snapshot: Option<&Path>,
    ) -> ProbeOutcome {
        let next = probe.outcome.clone();
        let prev = self.run_probes.borrow_mut().insert(key, probe);
        if let Some(RunProbe {
            outcome: ProbeOutcome::Ready(old_path),
            ..
        }) = prev
        {
            let same = matches!(
                &next,
                ProbeOutcome::Ready(new_path) if same_snapshot_path(new_path, &old_path)
            );
            if !same && !self.snapshot_in_use(&old_path, keep_snapshot) {
                self.remove_snapshot_if_managed(&old_path);
            }
        }
        next
    }

    fn probe_run_table_full(
        &self,
        dir: &Path,
        table: &str,
        confined: bool,
        keep_snapshot: Option<&Path>,
    ) -> ProbeOutcome {
        let lower = table.to_lowercase();
        let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
        let manifest_stamp = stamp_of(&manifest_path);
        let probe_key = (dir.to_path_buf(), lower.clone(), confined);

        if let Some(probe) = self.run_probes.borrow().get(&probe_key) {
            if probe.manifest == manifest_stamp {
                let db_stamp = probe.db_path.as_deref().and_then(stamp_of);
                if probe.db == db_stamp {
                    let stale_ready = matches!(
                        &probe.outcome,
                        ProbeOutcome::Ready(path) if !path.is_file()
                    );
                    if !stale_ready {
                        return probe.outcome.clone();
                    }
                }
            }
        }

        if manifest_stamp.is_none() {
            return self.store_probe(
                probe_key,
                RunProbe {
                    manifest: None,
                    db_path: None,
                    db: None,
                    outcome: ProbeOutcome::NotReached(None),
                },
                keep_snapshot,
            );
        }

        #[cfg(test)]
        self.manifest_loads.set(self.manifest_loads.get() + 1);
        let Ok(manifest) = arc::spec::Manifest::load(dir) else {
            return self.store_probe(
                probe_key,
                RunProbe {
                    manifest: manifest_stamp,
                    db_path: None,
                    db: None,
                    outcome: ProbeOutcome::NotReached(None),
                },
                keep_snapshot,
            );
        };

        let (db_path, db_usable) = resolve_database(dir, &manifest);
        let db_stamp = db_path.as_deref().and_then(stamp_of);
        if !db_usable || db_stamp.is_none() {
            return self.store_probe(
                probe_key,
                RunProbe {
                    manifest: manifest_stamp,
                    db_path,
                    db: db_stamp,
                    outcome: ProbeOutcome::NotReached(None),
                },
                keep_snapshot,
            );
        }

        let gen_dir = match self.new_export_dir(dir) {
            Ok(dir) => dir,
            Err(err) => return ProbeOutcome::Error(err),
        };
        self.export_calls.set(self.export_calls.get() + 1);
        let outcome = match crate::node_rows::rows_from_run(
            dir,
            std::slice::from_ref(&table.to_string()),
            &gen_dir,
            confined,
        ) {
            Ok(NodeRows::Ready { tables, .. }) => {
                if let Some((_, path)) = tables.first().filter(|(_, p)| p.is_file()) {
                    ProbeOutcome::Ready(path.clone())
                } else {
                    let _ = std::fs::remove_dir_all(&gen_dir);
                    ProbeOutcome::NotReached(None)
                }
            }
            Ok(NodeRows::NotReached { reasons, .. }) => {
                let _ = std::fs::remove_dir_all(&gen_dir);
                ProbeOutcome::NotReached(reasons.into_values().next())
            }
            Err(err) => {
                let _ = std::fs::remove_dir_all(&gen_dir);
                ProbeOutcome::Error(err)
            }
        };

        self.store_probe(
            probe_key,
            RunProbe {
                manifest: manifest_stamp,
                db_path,
                db: db_stamp,
                outcome,
            },
            keep_snapshot,
        )
    }

    fn new_export_dir(&self, dir: &Path) -> Result<PathBuf, String> {
        let mut root_slot = self.snapshot_root.borrow_mut();
        let root = match root_slot.as_ref() {
            Some(path) => path.clone(),
            None => {
                let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "{}{}-{id}",
                    crate::node_rows::TABLE_SESSIONS_FOLDER,
                    std::process::id()
                ));
                *root_slot = Some(path.clone());
                path
            }
        };
        drop(root_slot);
        let resolved = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let mut hasher = DefaultHasher::new();
        resolved.hash(&mut hasher);
        let gen_id = NEXT_GEN_ID.fetch_add(1, Ordering::Relaxed);
        let folder = root
            .join(format!("{:016x}", hasher.finish()))
            .join(format!("gen-{gen_id}"));
        std::fs::create_dir_all(&folder)
            .map_err(|e| format!("could not make {}: {e}", folder.display()))?;
        Ok(folder)
    }

    fn clear_temp_snapshots(&mut self) {
        if let Some(root) = self.snapshot_root.borrow_mut().take() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

fn prune_dir_except(dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        if keep.starts_with(&path) && path.is_dir() {
            prune_dir_except(&path, keep);
        } else if path.is_dir() {
            let _ = std::fs::remove_dir_all(path);
        } else {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn stamp_of(path: &Path) -> Option<FileStamp> {
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.modified().ok(), meta.len()))
}

fn same_snapshot_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    ca == cb
}

fn resolve_database(dir: &Path, manifest: &arc::spec::Manifest) -> (Option<PathBuf>, bool) {
    if let Some(named) = manifest.db.as_deref() {
        if let Some(existing) = crate::protocol_panels::shipped_database(dir, manifest) {
            return (Some(existing), true);
        }
        let path = Path::new(named);
        if !path.is_absolute()
            && !path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return (Some(dir.join(path)), false);
        }
        return (None, false);
    }
    match manifest.db_path(dir) {
        Ok(path) => (Some(path), true),
        Err(_) => (None, false),
    }
}

fn build_entry(
    key: &ProfileKey,
    snapshot: &Path,
    type_source: &Option<TypeSourceSpec>,
    extension_directory: &Option<PathBuf>,
    catalogue: Option<&SchemaCatalogue>,
) -> Result<SessionEntry, String> {
    let options = OpenOptions {
        type_source: type_source.clone(),
        extension_directory: extension_directory.clone(),
        ..OpenOptions::default()
    };
    let profiles = columns_of(snapshot, &options)?;
    let mut dashboard = dashboard_for(snapshot, &profiles)?;
    if dashboard.has_point_map() {
        if let Some(countries) = options.countries.resolve() {
            dashboard = dashboard.with_countries(countries);
        }
    }
    let spec = dashboard.to_spec();
    let mut columns = facts(&profiles, &dashboard);
    let mut tiles = tiles_in_plot_order(&profiles, &dashboard);
    if let Some(catalogue) = catalogue {
        for fact in columns.iter_mut().chain(tiles.iter_mut()) {
            if let Some(label) = fact.label.as_deref() {
                fact.title = catalogue.title(label).map(str::to_string);
                fact.icon = catalogue.icon(label).map(str::to_string);
            }
        }
    }
    let (live, composed) = load_live_dashboard(
        snapshot,
        &spec,
        &profiles,
        &columns,
        dashboard.tiles().len(),
    )?;
    let authored = dashboard.sole_tile().map(|tile| Authored {
        kind: tile.kind(),
        fields: vec![tile.field().clone()],
        block: tile.block().to_string(),
    });
    let stacked_tiles = dashboard
        .hero_index()
        .map(|_| dashboard.column_tiles().len());
    Ok(SessionEntry {
        key: key.clone(),
        spec,
        snapshot: snapshot.to_path_buf(),
        profiles,
        columns,
        tiles,
        authored,
        stacked_tiles,
        composed: Some(composed),
        live: Some(live),
        active_selections: Vec::new(),
    })
}

fn load_live_dashboard(
    snapshot: &Path,
    spec: &str,
    profiles: &[ColumnProfile],
    columns: &[ColumnFacts],
    plots: usize,
) -> Result<(LiveDashboard, Composed), String> {
    // Loaded unsampled, so the count that decides a sample reads the copy below and not the file.
    let mut loaded = LiveDashboard::load_str_unsampled(spec, None)
        .map_err(|e| format!("{}: {e}", snapshot.display()))?;
    let bytes = std::fs::metadata(snapshot)
        .map(|meta| meta.len())
        .unwrap_or(u64::MAX);
    if bytes <= crate::data_file::MATERIALISE_UNDER_BYTES {
        let _ = loaded.materialise_source(SOURCE, MATERIALISE_BUDGET_BYTES);
    }
    let mut live = loaded.sampled();
    live.set_region_columns(
        profiles
            .iter()
            .filter_map(|profile| {
                let fact = columns.iter().find(|f| f.column == profile.name)?;
                Some(crate::regions::KnownColumn {
                    profile: profile.clone(),
                    representation: fact.representation.clone(),
                })
            })
            .collect(),
    );
    let _ = live.set_plot_placements(Some(crate::pipeline::opening_placements(plots)));
    let composed = live
        .present()
        .map_err(|e| format!("{}: {e}", snapshot.display()))?;
    Ok((live, composed))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use brightfield_engine::semantic::{OpenTypeSource, TypeSourceSpec};
    use brightfield_engine::PreviewOp;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(1);
            let dir = std::env::temp_dir().join(format!(
                "bf-table-session-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).expect("temp dir created");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_key(table: &str, snapshot: &Path) -> ProfileKey {
        ProfileKey {
            table: table.to_string(),
            content_hash: None,
            chain: (table.to_string(), Vec::<(String, PreviewOp)>::new()),
            data: snapshot.to_path_buf(),
            files: Vec::new(),
            extensions: Vec::new(),
            protocol_trusted: false,
            edition: crate::edition::current(),
        }
    }

    fn write_housing(path: &Path) {
        std::fs::write(
            path,
            include_bytes!("../tests/data/california_housing.parquet"),
        )
        .expect("housing snapshot written");
    }

    #[derive(Debug)]
    struct FixedEmailOpenSource;

    impl OpenTypeSource for FixedEmailOpenSource {
        fn open(
            &self,
            _conn: &duckdb::Connection,
        ) -> Result<Box<dyn brightfield_engine::semantic::TypeSource>, String> {
            Ok(Box::new(FixedEmailTypeSource))
        }
    }

    #[derive(Debug)]
    struct FixedEmailTypeSource;

    impl brightfield_engine::semantic::TypeSource for FixedEmailTypeSource {
        fn name(&self) -> &'static str {
            "test-email"
        }

        fn typing_expr(&self, column: &str, _duckdb_type: &str) -> Result<String, String> {
            if column == "reply_to" {
                Ok("any_value('identity.person.email')".to_string())
            } else {
                Ok("CAST(NULL AS VARCHAR)".to_string())
            }
        }

        fn read_and_check(
            &self,
            _conn: &duckdb::Connection,
            _view: &str,
            _column: &str,
            cell: &dyn duckdb::arrow::array::Array,
            row: usize,
        ) -> brightfield_engine::SemanticType {
            use duckdb::arrow::array::Array as _;
            let label = cell
                .as_any()
                .downcast_ref::<duckdb::arrow::array::StringArray>()
                .filter(|a| !a.is_null(row))
                .map(|a| a.value(row).to_string());
            match label {
                None => brightfield_engine::SemanticType::Unlabelled,
                Some(label) => brightfield_engine::SemanticType::Labelled {
                    label,
                    confidence: 1.0,
                    check: brightfield_engine::semantic::ValueCheck::NoConstraint,
                },
            }
        }
    }

    /// **A move to a ran step's table composes its hero alone on its first
    /// page**, as opening a data file does: the session's first `present`
    /// already skips the column tiles, so no frame after the move draws or
    /// queries them.
    #[test]
    fn a_checked_out_tables_first_page_composes_its_hero_alone() {
        let tmp = TempDir::new("first-page");
        let snapshot = tmp.path().join("housing.parquet");
        write_housing(&snapshot);
        let mut sessions = TableSessions::new();
        let cold = tmp.path().join("cold_ext");
        std::fs::create_dir_all(&cold).unwrap();
        sessions.set_type_source(None, Some(cold));

        let out = sessions
            .checkout_for(&test_key("step_0", &snapshot), &snapshot)
            .expect("the table checks out");
        assert!(
            out.composed.plots.len() > 1,
            "the table earned one plot, so skipping the rest says nothing"
        );
        let composed = out
            .composed
            .plots
            .iter()
            .filter(|plot| plot.rect.width > 0.0 && plot.rect.height > 0.0)
            .count();
        assert_eq!(composed, 1, "the first page composed its column tiles");
    }

    #[test]
    fn cache_hits_reuse_the_same_session_and_evict_past_max_sessions() {
        let tmp = TempDir::new("cache");
        let snapshot = tmp.path().join("housing.parquet");
        write_housing(&snapshot);

        let mut sessions = TableSessions::new();
        let cold = tmp.path().join("cold_ext");
        std::fs::create_dir_all(&cold).unwrap();
        sessions.set_type_source(None, Some(cold));

        let k0 = test_key("step_0", &snapshot);
        {
            let first = sessions.session_for(&k0, &snapshot).expect("first load");
            assert!(!first.spec().data.is_empty());
        }
        assert_eq!(sessions.entries_len(), 1);

        // Cache hit under identical key does not add a second entry.
        sessions.session_for(&k0, &snapshot).expect("cache hit");
        assert_eq!(sessions.entries_len(), 1);

        for i in 1..MAX_SESSIONS {
            let k = test_key(&format!("step_{i}"), &snapshot);
            sessions
                .session_for(&k, &snapshot)
                .expect("load within cap");
        }
        assert_eq!(sessions.entries_len(), MAX_SESSIONS);

        // Touch k0 so k1 becomes oldest before inserting step_8.
        sessions.session_for(&k0, &snapshot).expect("refresh k0");
        let k_extra = test_key("step_extra", &snapshot);
        sessions
            .session_for(&k_extra, &snapshot)
            .expect("evict oldest");
        assert_eq!(sessions.entries_len(), MAX_SESSIONS);
        assert!(sessions.entries.iter().any(|e| e.key == k0));
        assert!(!sessions
            .entries
            .iter()
            .any(|e| e.key == test_key("step_1", &snapshot)));
    }

    #[test]
    fn drop_all_clears_entries_and_temp_snapshots() {
        let tmp = TempDir::new("drop-all");
        let protocol = tmp.path().join("proto");
        std::fs::create_dir_all(&protocol).unwrap();
        let conn = duckdb::Connection::open(protocol.join("local.duckdb")).unwrap();
        conn.execute_batch(
            "CREATE TABLE out_tbl AS SELECT * FROM (VALUES (1, 10), (2, 20), (3, 30)) AS t(a, b)",
        )
        .unwrap();
        drop(conn);
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: []\n",
        )
        .unwrap();

        let mut sessions = TableSessions::new();
        let cold = tmp.path().join("cold_ext");
        std::fs::create_dir_all(&cold).unwrap();
        sessions.set_type_source(None, Some(cold));

        assert!(sessions.has_run_table(&protocol, "out_tbl", false, false, None));
        assert!(!protocol.join(".grid").exists());

        let snapshot_dir = sessions
            .snapshot_root
            .borrow()
            .clone()
            .expect("temp root created");
        assert!(snapshot_dir.exists());

        let NodeRows::Ready { tables, .. } = sessions
            .snapshot_for(&protocol, "out_tbl", false, None)
            .unwrap()
        else {
            panic!("expected cached Ready snapshot");
        };
        let snap = tables[0].1.clone();
        assert!(snap.is_file());
        let key = test_key("out_tbl", &snap);
        sessions.session_for(&key, &snap).expect("load snapshot");
        assert_eq!(sessions.entries_len(), 1);

        sessions.drop_all();
        assert_eq!(sessions.entries_len(), 0);
        assert!(!snapshot_dir.exists());
    }

    #[test]
    fn session_for_carries_the_type_source_into_snapshot_columns() {
        let tmp = TempDir::new("typesource");
        let snapshot = tmp.path().join("emails.parquet");
        let conn = duckdb::Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!(
            "COPY (SELECT id, reply_to FROM (VALUES (4, 'a@example.com'), (9, 'b@example.com'), (27, 'c@example.com')) AS t(id, reply_to)) TO '{}' (FORMAT parquet);",
            snapshot.to_string_lossy().replace('\'', "''")
        ))
        .unwrap();

        let mut sessions = TableSessions::new();
        let cold = tmp.path().join("cold_ext");
        std::fs::create_dir_all(&cold).unwrap();
        sessions.set_type_source(
            Some(TypeSourceSpec::Other(Arc::new(FixedEmailOpenSource))),
            Some(cold),
        );

        let key = test_key("emails_out", &snapshot);
        let checked = sessions.checkout_for(&key, &snapshot).expect("checked out");
        let reply = checked
            .columns
            .iter()
            .find(|c| c.column == "reply_to")
            .expect("reply_to facts");
        assert_eq!(reply.label.as_deref(), Some("identity.person.email"));
        assert_eq!(reply.leaf, "email");
        assert_eq!(reply.storage, "VARCHAR");
    }

    #[test]
    fn steady_frames_and_errors_hit_run_probe_cache_without_reloading_manifest() {
        let tmp = TempDir::new("probe-cache");
        let protocol = tmp.path().join("proto");
        std::fs::create_dir_all(&protocol).unwrap();
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: []\n",
        )
        .unwrap();

        let sessions = TableSessions::new();

        // Missing DB still caches after one manifest parse.
        assert!(!sessions.has_run_table(&protocol, "missing", false, false, None));
        assert_eq!(sessions.manifest_loads.get(), 1);
        assert_eq!(sessions.export_calls.get(), 0);
        assert!(!sessions.has_run_table(&protocol, "missing", false, false, None));
        assert_eq!(sessions.manifest_loads.get(), 1);
        assert_eq!(sessions.export_calls.get(), 0);

        // Creating a corrupt DB caches the resulting Err against (manifest, db) stamps.
        std::fs::write(protocol.join("local.duckdb"), b"not a duckdb database").unwrap();
        assert!(sessions
            .snapshot_for(&protocol, "broken", false, None)
            .is_err());
        assert_eq!(sessions.manifest_loads.get(), 2);
        assert_eq!(sessions.export_calls.get(), 1);
        assert!(sessions
            .snapshot_for(&protocol, "broken", false, None)
            .is_err());
        assert_eq!(sessions.manifest_loads.get(), 2);
        assert_eq!(sessions.export_calls.get(), 1);

        // A valid DB with a broken view caches NotReached + its reason on one export call.
        std::fs::remove_file(protocol.join("local.duckdb")).unwrap();
        let conn = duckdb::Connection::open(protocol.join("local.duckdb")).unwrap();
        conn.execute_batch(
            "CREATE TABLE base AS SELECT 1 AS x; \
             CREATE VIEW uncopyable AS SELECT * FROM base; \
             DROP TABLE base;",
        )
        .unwrap();
        drop(conn);

        let first = sessions
            .snapshot_for(&protocol, "uncopyable", false, None)
            .expect("not reached cleanly");
        let NodeRows::NotReached { reasons, .. } = &first else {
            panic!("expected NotReached, got {first:?}");
        };
        assert!(reasons.contains_key("uncopyable"), "{reasons:?}");
        assert_eq!(sessions.export_calls.get(), 2);

        let second = sessions
            .snapshot_for(&protocol, "uncopyable", false, None)
            .expect("cached not reached");
        assert_eq!(second, first);
        assert_eq!(sessions.manifest_loads.get(), 3);
        assert_eq!(sessions.export_calls.get(), 2);
    }

    #[test]
    fn has_run_table_skips_probing_while_a_run_is_in_flight() {
        let tmp = TempDir::new("run-in-flight");
        let protocol = tmp.path().join("proto");
        std::fs::create_dir_all(&protocol).unwrap();
        let conn = duckdb::Connection::open(protocol.join("local.duckdb")).unwrap();
        conn.execute_batch("CREATE TABLE out_tbl AS SELECT 1 AS a, 2 AS b;")
            .unwrap();
        drop(conn);
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: []\n",
        )
        .unwrap();

        let sessions = TableSessions::new();
        assert!(!sessions.has_run_table(&protocol, "out_tbl", false, true, None));
        assert_eq!(sessions.manifest_loads.get(), 0);
        assert_eq!(sessions.export_calls.get(), 0);

        assert!(sessions.has_run_table(&protocol, "out_tbl", false, false, None));
        assert_eq!(sessions.export_calls.get(), 1);
        assert!(sessions.has_run_table(&protocol, "out_tbl", false, true, None));
        assert_eq!(sessions.export_calls.get(), 1);
    }

    #[test]
    fn drop_except_preserves_referenced_snapshot_and_fresh_generation_dirs_do_not_overwrite() {
        let tmp = TempDir::new("drop-except");
        let protocol = tmp.path().join("proto");
        std::fs::create_dir_all(&protocol).unwrap();
        let conn = duckdb::Connection::open(protocol.join("local.duckdb")).unwrap();
        conn.execute_batch(
            "CREATE TABLE out_a AS SELECT * FROM (VALUES (1, 10), (2, 20)) AS t(a, b); \
             CREATE TABLE out_b AS SELECT * FROM (VALUES (3, 30), (4, 40)) AS t(a, b);",
        )
        .unwrap();
        drop(conn);
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: []\n",
        )
        .unwrap();

        let mut sessions = TableSessions::new();
        let NodeRows::Ready { tables: t_a, .. } = sessions
            .snapshot_for(&protocol, "out_a", false, None)
            .unwrap()
        else {
            panic!("expected out_a Ready");
        };
        let snap_a_gen1 = t_a[0].1.clone();
        let NodeRows::Ready { tables: t_b, .. } = sessions
            .snapshot_for(&protocol, "out_b", false, None)
            .unwrap()
        else {
            panic!("expected out_b Ready");
        };
        let snap_b = t_b[0].1.clone();

        // Landing a run drops cached entries and unreferenced snapshots while keeping `snap_a_gen1`.
        sessions.drop_except(Some(&snap_a_gen1));
        assert!(
            snap_a_gen1.is_file(),
            "held chart snapshot must survive drop_except"
        );
        assert!(!snap_b.exists(), "unreferenced snapshot should be deleted");

        // Next export writes to a fresh generation path rather than overwriting `snap_a_gen1`.
        let NodeRows::Ready { tables: t_a2, .. } = sessions
            .snapshot_for(&protocol, "out_a", false, None)
            .unwrap()
        else {
            panic!("expected second out_a Ready");
        };
        let snap_a_gen2 = t_a2[0].1.clone();
        assert_ne!(snap_a_gen2, snap_a_gen1);
        assert!(snap_a_gen1.is_file());
        assert!(snap_a_gen2.is_file());
    }

    #[test]
    fn reprobing_after_stamp_change_removes_superseded_generation_folders() {
        let tmp = TempDir::new("reprobe-prune");
        let protocol = tmp.path().join("proto");
        std::fs::create_dir_all(&protocol).unwrap();
        let conn = duckdb::Connection::open(protocol.join("local.duckdb")).unwrap();
        conn.execute_batch(
            "CREATE TABLE out_tbl AS SELECT * FROM (VALUES (1, 10), (2, 20), (3, 30)) AS t(a, b);",
        )
        .unwrap();
        drop(conn);
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: []\n",
        )
        .unwrap();

        let mut sessions = TableSessions::new();
        let cold = tmp.path().join("cold_ext");
        std::fs::create_dir_all(&cold).unwrap();
        sessions.set_type_source(None, Some(cold));

        let NodeRows::Ready { tables: first, .. } = sessions
            .snapshot_for(&protocol, "out_tbl", false, None)
            .unwrap()
        else {
            panic!("expected Ready gen1");
        };
        let gen1 = first[0].1.clone();
        let gen1_dir = gen1.parent().unwrap().to_path_buf();
        let cache_dir = gen1_dir.parent().unwrap().to_path_buf();
        assert!(gen1.is_file());

        // Change manifest size so stamp changes without a run landing; repeated re-probes prune old `gen-*`.
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: [] # edited\n",
        )
        .unwrap();
        let NodeRows::Ready { tables: second, .. } = sessions
            .snapshot_for(&protocol, "out_tbl", false, None)
            .unwrap()
        else {
            panic!("expected Ready gen2");
        };
        let gen2 = second[0].1.clone();
        assert_ne!(gen2, gen1);
        assert!(gen2.is_file());
        assert!(
            !gen1_dir.exists(),
            "superseded unreferenced generation folder {} was not pruned",
            gen1_dir.display()
        );
        let dirs: Vec<_> = std::fs::read_dir(&cache_dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(dirs, vec![gen2.parent().unwrap().to_path_buf()]);

        // A snapshot still passed as `keep_snapshot` stays on disk across stamp change.
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: [] # kept\n",
        )
        .unwrap();
        assert!(sessions.has_run_table(&protocol, "out_tbl", false, false, Some(&gen2)));
        assert!(gen2.is_file(), "kept snapshot must remain on disk");
        let NodeRows::Ready { tables: third, .. } = sessions
            .snapshot_for(&protocol, "out_tbl", false, Some(&gen2))
            .unwrap()
        else {
            panic!("expected cached Ready gen3");
        };
        let gen3 = third[0].1.clone();
        assert!(gen3.is_file());

        // A snapshot referenced by a cached `SessionEntry` also stays on disk across stamp change.
        let key_gen3 = test_key("out_tbl", &gen3);
        sessions.session_for(&key_gen3, &gen3).expect("cache gen3");
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: [] # cached\n",
        )
        .unwrap();
        let NodeRows::Ready { tables: fourth, .. } = sessions
            .snapshot_for(&protocol, "out_tbl", false, None)
            .unwrap()
        else {
            panic!("expected Ready gen4");
        };
        let gen4 = fourth[0].1.clone();
        assert!(
            gen3.is_file(),
            "snapshot referenced by cached SessionEntry must stay on disk"
        );
        // Once cached entries are cleared and the table is dropped, the active Ready
        // snapshot (`gen4`) is removed when replaced by `NotReached`.
        sessions.entries.clear();
        let conn = duckdb::Connection::open(protocol.join("local.duckdb")).unwrap();
        conn.execute_batch("DROP TABLE out_tbl;").unwrap();
        drop(conn);
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: [] # dropped\n",
        )
        .unwrap();
        let after_drop = sessions
            .snapshot_for(&protocol, "out_tbl", false, None)
            .unwrap();
        assert!(matches!(after_drop, NodeRows::NotReached { .. }));
        assert!(
            !gen4.exists(),
            "old Ready snapshot should be cleaned up once table is no longer Ready"
        );
    }

    #[test]
    fn park_live_promotes_to_mru_before_checkout_evicts() {
        let tmp = TempDir::new("park-mru");
        let snapshot = tmp.path().join("housing.parquet");
        write_housing(&snapshot);

        let mut sessions = TableSessions::new();
        let cold = tmp.path().join("cold_ext");
        std::fs::create_dir_all(&cold).unwrap();
        sessions.set_type_source(None, Some(cold));

        let k0 = test_key("step_0", &snapshot);
        let active = sessions.checkout_for(&k0, &snapshot).expect("checkout k0");

        // Fill remaining cache slots while `k0` stays checked out so `k0` sits at index 0.
        for i in 1..MAX_SESSIONS {
            let k = test_key(&format!("step_{i}"), &snapshot);
            let checked = sessions.checkout_for(&k, &snapshot).unwrap();
            sessions.park_live(&k, checked.live, Some(checked.composed), Vec::new());
        }
        assert_eq!(sessions.entries_len(), MAX_SESSIONS);
        assert_eq!(sessions.entries[0].key, k0);

        // Parking `k0` before checking out a new entry promotes `k0` so `step_1` is evicted instead.
        sessions.park_live(&k0, active.live, Some(active.composed), Vec::new());
        let k_extra = test_key("step_extra", &snapshot);
        let _extra = sessions
            .checkout_for(&k_extra, &snapshot)
            .expect("checkout extra");
        assert!(
            sessions.entries.iter().any(|e| e.key == k0),
            "parking must promote outgoing entry so checkout does not evict it"
        );
        assert!(!sessions
            .entries
            .iter()
            .any(|e| e.key == test_key("step_1", &snapshot)));
    }

    #[test]
    fn checkout_for_rebuilds_and_prunes_when_key_matches_a_newer_snapshot() {
        let tmp = TempDir::new("checkout-newer-snapshot");
        let protocol = tmp.path().join("proto");
        std::fs::create_dir_all(&protocol).unwrap();
        let db_path = protocol.join("local.duckdb");
        let conn = duckdb::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE out_tbl AS SELECT * FROM (VALUES (1, 10), (2, 20)) AS t(a, b);",
        )
        .unwrap();
        drop(conn);
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: []\n",
        )
        .unwrap();

        let mut sessions = TableSessions::new();
        let cold = tmp.path().join("cold_ext");
        std::fs::create_dir_all(&cold).unwrap();
        sessions.set_type_source(None, Some(cold));

        // Simulate a typed-source ProfileKey that does not include the run database or snapshot path.
        let stable_key = ProfileKey {
            table: "out_tbl".into(),
            content_hash: None,
            chain: ("out_tbl".into(), Vec::new()),
            data: protocol.join("input.csv"),
            files: Vec::new(),
            extensions: Vec::new(),
            protocol_trusted: false,
            edition: crate::edition::current(),
        };

        let NodeRows::Ready { tables: first, .. } = sessions
            .snapshot_for(&protocol, "out_tbl", false, None)
            .unwrap()
        else {
            panic!("expected Ready gen1");
        };
        let gen1 = first[0].1.clone();
        let gen1_dir = gen1.parent().unwrap().to_path_buf();
        let checked1 = sessions
            .checkout_for(&stable_key, &gen1)
            .expect("checkout gen1");
        assert_eq!(checked1.profiles[0].non_null, 2);
        assert_eq!(checked1.profiles[0].max.as_deref(), Some("2"));
        sessions.park_live(
            &stable_key,
            checked1.live,
            Some(checked1.composed),
            Vec::new(),
        );

        // External run updates the database with different rows; manifest comment guarantees a new stamp.
        let conn = duckdb::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE OR REPLACE TABLE out_tbl AS
             SELECT * FROM (VALUES (10, 100), (20, 200), (30, 300), (40, 400)) AS t(a, b);",
        )
        .unwrap();
        drop(conn);
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: [] # rerun\n",
        )
        .unwrap();

        let NodeRows::Ready { tables: second, .. } = sessions
            .snapshot_for(&protocol, "out_tbl", false, None)
            .unwrap()
        else {
            panic!("expected Ready gen2");
        };
        let gen2 = second[0].1.clone();
        assert_ne!(gen2, gen1);
        assert!(
            gen1.is_file(),
            "old snapshot stays on disk while cached entry still points at it"
        );

        let checked2 = sessions
            .checkout_for(&stable_key, &gen2)
            .expect("checkout gen2");
        assert_eq!(sessions.entries_len(), 1);
        assert_eq!(checked2.profiles[0].non_null, 4);
        assert_eq!(checked2.profiles[0].max.as_deref(), Some("40"));
        assert!(
            !gen1_dir.exists(),
            "superseded generation folder {} should be pruned after replacement",
            gen1_dir.display()
        );
    }

    #[test]
    fn dropping_table_sessions_joins_parked_region_worker_before_deleting_snapshots() {
        let dir = TempDir::new("parked_regions_drop");
        let protocol = dir.path().join("proto");
        std::fs::create_dir_all(&protocol).unwrap();
        std::fs::write(
            protocol.join("arcform.yaml"),
            "name: proto\ndb: local.duckdb\nsteps: []\n",
        )
        .unwrap();
        let housing_file = dir.path().join("housing.parquet");
        write_housing(&housing_file);
        let db_path = protocol.join("local.duckdb");
        let conn = duckdb::Connection::open(&db_path).unwrap();
        conn.execute(
            &format!(
                "CREATE TABLE housing AS SELECT * FROM read_parquet('{}')",
                housing_file.display()
            ),
            [],
        )
        .unwrap();
        drop(conn);

        let mut sessions = TableSessions::new();
        let NodeRows::Ready { tables, .. } = sessions
            .snapshot_for(&protocol, "housing", false, None)
            .expect("snapshot exports")
        else {
            panic!("expected Ready snapshot");
        };
        let snapshot = tables[0].1.clone();
        let snapshot_dir = snapshot.parent().unwrap().to_path_buf();
        assert!(snapshot.is_file(), "snapshot exists before drop");

        let key = test_key("housing", &snapshot);
        let mut checked = sessions
            .checkout_for(&key, &snapshot)
            .expect("checkout housing");
        let probe = Arc::new(());
        let wake_probe = Arc::clone(&probe);
        // Records whether `snapshot_dir` still existed when the last `wake`
        // clone was released (after `RegionsWorker::drop` joined the worker
        // thread and dropped `self.wake`). Removing `self.entries.clear()`
        // from `TableSessions::drop` deletes `snapshot_dir` first and fails
        // the assertion below.
        struct SnapshotOrderGuard {
            dir: PathBuf,
            existed_on_worker_drop: Arc<std::sync::atomic::AtomicBool>,
            _probe: Arc<()>,
        }
        impl Drop for SnapshotOrderGuard {
            fn drop(&mut self) {
                self.existed_on_worker_drop
                    .store(self.dir.exists(), Ordering::Release);
            }
        }
        let snapshot_existed_on_worker_drop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let guard = SnapshotOrderGuard {
            dir: snapshot_dir.clone(),
            existed_on_worker_drop: Arc::clone(&snapshot_existed_on_worker_drop),
            _probe: wake_probe,
        };
        checked.live.regions_mut().set_wake(move || {
            let _keep = &guard;
        });
        checked.live.request_regions(&checked.composed.plots);
        assert!(
            checked.live.regions().started() >= 1,
            "housing point map started a region run"
        );
        sessions.park_live(&key, checked.live, Some(checked.composed), Vec::new());

        // `stop_regions` signals parked workers without waiting.
        sessions.stop_regions();
        assert!(
            !sessions
                .entries
                .iter()
                .filter_map(|e| e.live.as_ref())
                .any(|live| live.regions().pending()),
            "stop_regions cleared in-flight region runs on parked sessions"
        );

        // Start a fresh region run on the parked session, then drop
        // `TableSessions` directly: dropping entries joins the worker thread
        // before the temp snapshot directory is deleted.
        let mut checked = sessions
            .checkout_for(&key, &snapshot)
            .expect("re-checkout housing");
        checked.live.request_regions(&checked.composed.plots);
        assert!(checked.live.regions().pending());
        sessions.park_live(&key, checked.live, Some(checked.composed), Vec::new());

        drop(sessions);
        assert_eq!(
            Arc::strong_count(&probe),
            1,
            "parked region worker thread exited and was joined on TableSessions drop"
        );
        assert!(
            snapshot_existed_on_worker_drop.load(Ordering::Acquire),
            "parked region worker was joined and dropped before temp snapshot directory was deleted"
        );
        assert!(
            !snapshot_dir.exists(),
            "temp snapshot directory was removed after parked workers were joined"
        );
    }
}

//! In-memory table sessions for step tables of a Protocol run.
//!
//! When a canvas grid opens any table produced by a Protocol run, the rows and
//! tiles come from the same [`LiveDashboard`] and [`Dashboard`] machinery as the
//! opening data file. Rather than writing specs, charts or snapshots inside the
//! Protocol folder or re-profiling the same step on every click back and forth,
//! [`TableSessions`] profiles each snapshotted table once into an 8-entry
//! in-memory cache keyed by [`ProfileKey`] and keeps its temporary Parquet
//! snapshots inside a per-process scratch directory outside every Protocol folder.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use brightfield_engine::semantic::TypeSourceSpec;
use brightfield_engine::{ColumnProfile, LoadOptions};

use crate::app::Authored;
use crate::column_profiles::ProfileKey;
use crate::data_file::{columns_of, dashboard_for, OpenOptions, MATERIALISE_BUDGET_BYTES, SOURCE};
use crate::node_rows::NodeRows;
use crate::one_step::{facts, tiles_in_plot_order, ColumnFacts};
use crate::pipeline::{Composed, LiveDashboard};
use crate::protocol_panels::parquet_name;

/// The most table sessions kept in memory at once. Matches the 8-profile
/// ceiling on [`crate::column_profiles::ColumnProfiles`] so switching between
/// steps reuses already-profiled tables without growing unboundedly.
pub const MAX_SESSIONS: usize = 8;

static NEXT_DIR_ID: AtomicUsize = AtomicUsize::new(1);

type FileStamp = (Option<SystemTime>, u64);

/// Cached result of checking whether a Protocol's last run produced a table.
#[derive(Clone, Debug)]
struct RunProbe {
    manifest: Option<FileStamp>,
    db: Option<FileStamp>,
    snapshot: Option<PathBuf>,
}

/// One cached table session: its live engine dashboard, first composition,
/// chosen per-column tiles and column metadata.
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
}

/// Everything the window checks out when moving the canvas onto a ran step's
/// table.
pub(crate) struct CheckedOutSession {
    pub(crate) live: LiveDashboard,
    pub(crate) composed: Composed,
    pub(crate) profiles: Vec<ColumnProfile>,
    pub(crate) columns: Vec<ColumnFacts>,
    pub(crate) tiles: Vec<ColumnFacts>,
    pub(crate) authored: Option<Authored>,
    pub(crate) stacked_tiles: Option<usize>,
}

/// Cached [`LiveDashboard`] sessions for ran step tables, plus the temporary
/// directory holding their exported Parquet snapshots outside every Protocol
/// folder.
pub struct TableSessions {
    entries: Vec<SessionEntry>,
    type_source: Option<TypeSourceSpec>,
    extension_directory: Option<PathBuf>,
    snapshot_root: RefCell<Option<PathBuf>>,
    run_probes: RefCell<BTreeMap<(PathBuf, String, bool), RunProbe>>,
}

impl Default for TableSessions {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TableSessions {
    fn drop(&mut self) {
        self.clear_temp_snapshots();
    }
}

impl TableSessions {
    /// An empty cache seeded with the packaged build's type source when present.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            type_source: LoadOptions::packaged().type_source,
            extension_directory: None,
            snapshot_root: RefCell::new(None),
            run_probes: RefCell::new(BTreeMap::new()),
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
        self.entries.clear();
        self.run_probes.borrow_mut().clear();
        self.clear_temp_snapshots();
    }

    /// Update the type source and DuckDB extension directory inherited from the
    /// currently open file.
    pub(crate) fn set_type_source(
        &mut self,
        type_source: Option<TypeSourceSpec>,
        extension_directory: Option<PathBuf>,
    ) {
        self.type_source = type_source;
        self.extension_directory = extension_directory;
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
            )?,
        };
        Ok(CheckedOutSession {
            live,
            composed,
            profiles: entry.profiles.clone(),
            columns: entry.columns.clone(),
            tiles: entry.tiles.clone(),
            authored: entry.authored.clone(),
            stacked_tiles: entry.stacked_tiles,
        })
    }

    /// Return a checked-out [`LiveDashboard`] to the cache entry matching `key`
    /// if that entry has not been evicted.
    pub(crate) fn park_live(
        &mut self,
        key: &ProfileKey,
        live: LiveDashboard,
        composed: Option<Composed>,
    ) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == *key) {
            entry.live = Some(live);
            entry.composed = composed;
        }
    }

    /// Whether the Protocol's last run produced `table` in its database.
    ///
    /// Cached per `(dir, table, confined)` against the manifest and run database
    /// metadata so per-frame preview checks do not reopen DuckDB unless the
    /// Protocol or its database changed or [`Self::drop_all`] cleared the cache.
    pub(crate) fn has_run_table(&self, dir: &Path, table: &str, confined: bool) -> bool {
        matches!(self.probe_run_table(dir, table, confined), Ok(Some(_)))
    }

    /// Export `table` from the Protocol's last run in `dir` into the temp
    /// snapshot folder, reusing an up-to-date snapshot when one was already
    /// taken by an earlier probe of the same run database.
    pub(crate) fn snapshot_for(
        &self,
        dir: &Path,
        table: &str,
        confined: bool,
    ) -> Result<NodeRows, String> {
        if let Some(cached) = self.probe_run_table(dir, table, confined)? {
            return Ok(NodeRows::Ready {
                tables: vec![(table.to_string(), cached)],
                sample: false,
            });
        }
        let into = self.temp_dir_for(dir)?;
        let _ = std::fs::remove_file(into.join(parquet_name(&table.to_lowercase())));
        let rows = crate::node_rows::rows_from_run(
            dir,
            std::slice::from_ref(&table.to_string()),
            &into,
            confined,
        )?;
        self.record_probe(dir, table, confined, &rows);
        Ok(rows)
    }

    #[cfg(test)]
    pub(crate) fn entries_len(&self) -> usize {
        self.entries.len()
    }

    fn ensure_entry(&mut self, key: &ProfileKey, snapshot: &Path) -> Result<usize, String> {
        if let Some(pos) = self.entries.iter().position(|entry| entry.key == *key) {
            let last = self.entries.len() - 1;
            if pos != last {
                let entry = self.entries.remove(pos);
                self.entries.push(entry);
            }
            return Ok(last);
        }
        let built = build_entry(key, snapshot, &self.type_source, &self.extension_directory)?;
        if self.entries.len() >= MAX_SESSIONS {
            self.entries.remove(0);
        }
        self.entries.push(built);
        Ok(self.entries.len() - 1)
    }

    fn probe_run_table(
        &self,
        dir: &Path,
        table: &str,
        confined: bool,
    ) -> Result<Option<PathBuf>, String> {
        let lower = table.to_lowercase();
        let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
        let manifest_stamp = stamp_of(&manifest_path);
        if manifest_stamp.is_none() {
            return Ok(None);
        }
        let Ok(manifest) = arc::spec::Manifest::load(dir) else {
            return Ok(None);
        };
        let db_path = run_database_path(dir, &manifest);
        let db_stamp = db_path.as_deref().and_then(stamp_of);
        if db_stamp.is_none() {
            return Ok(None);
        }

        let probe_key = (dir.to_path_buf(), lower.clone(), confined);
        if let Some(probe) = self.run_probes.borrow().get(&probe_key) {
            if probe.manifest == manifest_stamp
                && probe.db == db_stamp
                && probe.snapshot.as_ref().is_none_or(|path| path.is_file())
            {
                return Ok(probe.snapshot.clone());
            }
        }

        let into = self.temp_dir_for(dir)?;
        let _ = std::fs::remove_file(into.join(parquet_name(&lower)));
        let rows = crate::node_rows::rows_from_run(
            dir,
            std::slice::from_ref(&table.to_string()),
            &into,
            confined,
        )?;
        let snapshot = match &rows {
            NodeRows::Ready { tables, .. } => tables.first().map(|(_, path)| path.clone()),
            NodeRows::NotReached { .. } => None,
        };
        self.run_probes.borrow_mut().insert(
            probe_key,
            RunProbe {
                manifest: manifest_stamp,
                db: db_stamp,
                snapshot: snapshot.clone(),
            },
        );
        Ok(snapshot)
    }

    fn record_probe(&self, dir: &Path, table: &str, confined: bool, rows: &NodeRows) {
        let Ok(manifest) = arc::spec::Manifest::load(dir) else {
            return;
        };
        let manifest_stamp = stamp_of(&dir.join(arc::spec::MANIFEST_FILENAME));
        let db_stamp = run_database_path(dir, &manifest)
            .as_deref()
            .and_then(stamp_of);
        let snapshot = match rows {
            NodeRows::Ready { tables, .. } => tables.first().map(|(_, path)| path.clone()),
            NodeRows::NotReached { .. } => None,
        };
        self.run_probes.borrow_mut().insert(
            (dir.to_path_buf(), table.to_lowercase(), confined),
            RunProbe {
                manifest: manifest_stamp,
                db: db_stamp,
                snapshot,
            },
        );
    }

    fn temp_dir_for(&self, dir: &Path) -> Result<PathBuf, String> {
        let mut root_slot = self.snapshot_root.borrow_mut();
        let root = match root_slot.as_ref() {
            Some(path) => path.clone(),
            None => {
                let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "brightfield-table-sessions-{}-{id}",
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
        let folder = root.join(format!("{:016x}", hasher.finish()));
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

fn stamp_of(path: &Path) -> Option<FileStamp> {
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.modified().ok(), meta.len()))
}

fn run_database_path(dir: &Path, manifest: &arc::spec::Manifest) -> Option<PathBuf> {
    if manifest.db.is_some() {
        return crate::protocol_panels::shipped_database(dir, manifest);
    }
    manifest.db_path(dir).ok().filter(|db| db.is_file())
}

fn build_entry(
    key: &ProfileKey,
    snapshot: &Path,
    type_source: &Option<TypeSourceSpec>,
    extension_directory: &Option<PathBuf>,
) -> Result<SessionEntry, String> {
    let options = OpenOptions {
        type_source: type_source.clone(),
        extension_directory: extension_directory.clone(),
        ..OpenOptions::default()
    };
    let profiles = columns_of(snapshot, &options)?;
    let dashboard = dashboard_for(snapshot, &profiles)?;
    let spec = dashboard.to_spec();
    let mut columns = facts(&profiles, &dashboard);
    let mut tiles = tiles_in_plot_order(&profiles, &dashboard);
    if let Some(TypeSourceSpec::Bundle(dir)) = type_source {
        if let Some(catalogue) = brightfield_engine::semantic::catalogue_in(dir) {
            for fact in columns.iter_mut().chain(tiles.iter_mut()) {
                if let Some(label) = fact.label.as_deref() {
                    fact.title = catalogue.title(label).map(str::to_string);
                    fact.icon = catalogue.icon(label).map(str::to_string);
                }
            }
        }
    }
    let (live, composed) = load_live_dashboard(snapshot, &spec, &profiles, &columns)?;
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
    })
}

fn load_live_dashboard(
    snapshot: &Path,
    spec: &str,
    profiles: &[ColumnProfile],
    columns: &[ColumnFacts],
) -> Result<(LiveDashboard, Composed), String> {
    let mut live =
        LiveDashboard::load_str(spec, None).map_err(|e| format!("{}: {e}", snapshot.display()))?;
    live.set_region_columns(
        profiles
            .iter()
            .zip(columns)
            .map(|(profile, fact)| crate::regions::KnownColumn {
                profile: profile.clone(),
                representation: fact.representation.clone(),
            })
            .collect(),
    );
    let bytes = std::fs::metadata(snapshot)
        .map(|meta| meta.len())
        .unwrap_or(u64::MAX);
    if bytes <= crate::data_file::MATERIALISE_UNDER_BYTES {
        let _ = live.materialise_source(SOURCE, MATERIALISE_BUDGET_BYTES);
    }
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

        assert!(sessions.has_run_table(&protocol, "out_tbl", false));
        assert!(!protocol.join(".grid").exists());

        let snapshot_dir = sessions
            .snapshot_root
            .borrow()
            .clone()
            .expect("temp root created");
        assert!(snapshot_dir.exists());

        let snap = snapshot_dir
            .read_dir()
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path()
            .join("out_tbl.parquet");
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
            "COPY (SELECT id, reply_to FROM (VALUES (1, 'a@example.com'), (2, 'b@example.com'), (3, 'c@example.com')) AS t(id, reply_to)) TO '{}' (FORMAT parquet);",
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
}

//! Background read-only DuckDB measurement for expanded SQL CTE nodes on the
//! Protocol canvas (`DESCRIBE` schema + `EXPLAIN` estimated row counts).
//!
//! Only runs when the open Protocol is trusted (neither restricted nor
//! untrusted), has at least one SQL step with expanded CTEs, and has a DuckDB
//! file on disk. Coordinates with concurrent `arc run` writes through
//! [`ProtocolDbGate`] with a registered [`PreviewStop`] and bounded deadline so
//! a run (or an obsolete/cancelled request) interrupts in-flight read-only
//! probes promptly without stalling the UI.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Instant, SystemTime};

use brightfield_engine::{PreviewStop, ProtocolDbGate};
use brightfield_protocol::cte_measure::{
    measure_ctes_in_db_cancellable, CteMeasureOutcome, CteMeasurement, DEFAULT_CTE_MEASURE_DEADLINE,
};
use brightfield_protocol::graph::{AssetId, StepId};
use brightfield_protocol::sql_assets::{extract_statement_assets, StatementAssets};

use crate::watch::WATCH_POLL;

use super::MeridianApp;

const MAX_GLOB_MATCHES: usize = 512;
const MAX_GLOB_DIRS: usize = 256;
const MAX_GLOB_DEPTH: usize = 32;

/// Bounds enforced by [`expand_confined_glob_with_limits`].
#[derive(Clone, Copy, Debug)]
struct GlobLimits {
    max_matches: usize,
    max_dirs: usize,
    max_depth: usize,
}

const DEFAULT_GLOB_LIMITS: GlobLimits = GlobLimits {
    max_matches: MAX_GLOB_MATCHES,
    max_dirs: MAX_GLOB_DIRS,
    max_depth: MAX_GLOB_DEPTH,
};

/// Structural inputs that affect a CTE's `DESCRIBE` schema or `EXPLAIN`
/// estimate, cheap enough to compute on the UI thread without YAML parsing or
/// recursive directory walks.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CteMeasureBaseKey {
    protocol: String,
    db_path: PathBuf,
    db_stamp: Option<(SystemTime, u64)>,
    wal_stamp: Option<(SystemTime, u64)>,
    protocol_dir: Option<PathBuf>,
    expanded_sql: BTreeMap<StepId, String>,
}

/// Settled CTE measurements paired with their base key, last observed
/// confined reader-file stamps, and the timestamp of the last off-thread
/// reader stamp check.
struct CteMeasureSettled {
    base: CteMeasureBaseKey,
    reader_file_stamps: BTreeMap<PathBuf, Option<(SystemTime, u64)>>,
    measurements: BTreeMap<AssetId, CteMeasurement>,
    last_reader_check: Instant,
}

enum CteMeasureReply {
    /// A Protocol run claimed or interrupted the DB gate before measurement
    /// completed; retry on a later frame once the run finishes.
    Deferred,
    /// Off-thread reader-file stamp check matched the settled stamps; no
    /// DuckDB connection was opened and no repaint is needed.
    Unchanged(Instant),
    /// Measurement finished (or failed to open/harden the database read-only).
    Done {
        checked_at: Instant,
        reader_file_stamps: BTreeMap<PathBuf, Option<(SystemTime, u64)>>,
        result: Result<BTreeMap<AssetId, CteMeasurement>, String>,
    },
}

struct InFlight {
    base: CteMeasureBaseKey,
    stop: PreviewStop,
    rx: Receiver<CteMeasureReply>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        // Interrupt superseded or cancelled workers immediately so they release
        // `ProtocolDbGate::lock_attach()` without waiting for the 5 s deadline.
        self.stop.stop();
    }
}

/// One local reader target confined inside the Protocol folder, keeping the
/// literal base directory separate from any glob pattern segments so characters
/// such as `[` in the Protocol folder's own path are not treated as wildcards.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ReaderSpec {
    /// A non-glob file path confined within the canonical Protocol root.
    Literal(PathBuf),
    /// A glob pattern rooted at `base` (confined within the canonical Protocol
    /// root) with wildcard components in `segs` (containing no `..` segment).
    Glob { base: PathBuf, segs: Vec<String> },
}

/// Cached `arc::spec::protocol_db_path(dir)` resolution keyed on the Protocol
/// folder and its `arcform.yaml` metadata stamp so steady frames avoid
/// re-parsing YAML (`db_path_cache_reuses_manifest_resolution_until_manifest_changes`).
struct CachedDbPath {
    protocol_dir: PathBuf,
    manifest_stamp: Option<(SystemTime, u64)>,
    db_path: Option<PathBuf>,
}

/// Cached confined local reader specs parsed from `(expanded_sql, protocol_dir)`
/// so steady frames avoid re-parsing SQL on each repaint.
struct CachedReaderSpecs {
    expanded_sql: BTreeMap<StepId, String>,
    protocol_dir: Option<PathBuf>,
    canon_root: Option<PathBuf>,
    specs: Vec<ReaderSpec>,
}

/// Window-owned cache and worker slot for background CTE measurements.
#[derive(Default)]
pub(super) struct CteMeasureHost {
    settled: Option<CteMeasureSettled>,
    in_flight: Option<InFlight>,
    db_path: Option<CachedDbPath>,
    reader_specs: Option<CachedReaderSpecs>,
}

impl CteMeasureHost {
    /// Drop any in-flight measurement (signalling its [`PreviewStop`]) and
    /// clear cached measurements while retaining the manifest DB path cache so
    /// steady frames on an unrun Protocol avoid re-parsing `arcform.yaml`.
    fn clear_measurements(&mut self) {
        self.settled = None;
        self.in_flight = None;
    }

    /// Drop any in-flight measurement (signalling its [`PreviewStop`]) and
    /// clear cached results, manifest DB path, and parsed reader specs (called
    /// on document swaps and reloads).
    pub(super) fn reset(&mut self) {
        self.settled = None;
        self.in_flight = None;
        self.db_path = None;
        self.reader_specs = None;
    }

    /// Whether a background CTE measurement worker is currently running.
    pub(super) fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Resolve the Protocol's DuckDB path, caching the manifest lookup until
    /// `protocol_dir` or `arcform.yaml`'s metadata stamp changes
    /// (`db_path_cache_reuses_manifest_resolution_until_manifest_changes`).
    fn resolve_db_path(&mut self, dir: &Path) -> Option<PathBuf> {
        let manifest_stamp = file_stamp(&dir.join(arc::spec::MANIFEST_FILENAME));
        let hit = self
            .db_path
            .as_ref()
            .is_some_and(|c| c.protocol_dir == dir && c.manifest_stamp == manifest_stamp);
        if !hit {
            let db_path = arc::spec::protocol_db_path(dir).ok();
            self.db_path = Some(CachedDbPath {
                protocol_dir: dir.to_path_buf(),
                manifest_stamp,
                db_path,
            });
        }
        self.db_path.as_ref().and_then(|c| c.db_path.clone())
    }

    /// Return the canonical Protocol root and confined local reader specs for
    /// `(expanded_sql, protocol_dir)`, reusing the parsed list across steady
    /// frames.
    fn local_reader_specs(
        &mut self,
        expanded_sql: &BTreeMap<StepId, String>,
        protocol_dir: Option<&Path>,
    ) -> (Option<PathBuf>, Vec<ReaderSpec>) {
        let hit = self.reader_specs.as_ref().is_some_and(|c| {
            &c.expanded_sql == expanded_sql && c.protocol_dir.as_deref() == protocol_dir
        });
        if !hit {
            let (canon_root, specs) = extract_local_reader_specs(expanded_sql, protocol_dir);
            self.reader_specs = Some(CachedReaderSpecs {
                expanded_sql: expanded_sql.clone(),
                protocol_dir: protocol_dir.map(Path::to_path_buf),
                canon_root,
                specs,
            });
        }
        match &self.reader_specs {
            Some(c) => (c.canon_root.clone(), c.specs.clone()),
            None => (None, Vec::new()),
        }
    }
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some((modified, meta.len()))
}

fn wal_path_for(db_path: &Path) -> PathBuf {
    let mut wal = db_path.as_os_str().to_os_string();
    wal.push(".wal");
    PathBuf::from(wal)
}

fn has_glob_meta(s: &str) -> bool {
    s.contains('*') || s.contains('?') || s.contains('[')
}

/// Lexically normalise `path` (collapsing `.` and `..` without touching the
/// filesystem). Returns `None` if a relative `..` would climb past the root.
fn lexical_normalise(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    Some(out)
}

/// Check whether `candidate` stays strictly inside `canon_root` both lexically
/// and (for its nearest existing ancestor or itself) after canonicalising
/// symlinks.
fn confined_to_root(candidate: &Path, canon_root: &Path) -> Option<PathBuf> {
    let norm = lexical_normalise(candidate)?;
    if !norm.starts_with(canon_root) {
        return None;
    }
    let mut probe = norm.as_path();
    while !probe.exists() {
        probe = probe.parent()?;
    }
    let canon = std::fs::canonicalize(probe).ok()?;
    if !canon.starts_with(canon_root) {
        return None;
    }
    Some(norm)
}

/// Simple wildcard matcher supporting `*`, `?`, and `[...]` character classes
/// on a single path component.
fn glob_match_segment(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    fn inner(p: &[char], t: &[char]) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        match p[0] {
            '*' => inner(&p[1..], t) || (!t.is_empty() && inner(p, &t[1..])),
            '?' => !t.is_empty() && inner(&p[1..], &t[1..]),
            '[' => {
                if t.is_empty() {
                    return false;
                }
                let Some(close) = p[1..].iter().position(|&c| c == ']').map(|i| i + 1) else {
                    return t[0] == '[' && inner(&p[1..], &t[1..]);
                };
                let class = &p[1..close];
                let (neg, chars) = if class.first() == Some(&'!') || class.first() == Some(&'^') {
                    (true, &class[1..])
                } else {
                    (false, class)
                };
                let mut matched = false;
                let mut i = 0;
                while i < chars.len() {
                    if i + 2 < chars.len() && chars[i + 1] == '-' {
                        if t[0] >= chars[i] && t[0] <= chars[i + 2] {
                            matched = true;
                        }
                        i += 3;
                    } else {
                        if t[0] == chars[i] {
                            matched = true;
                        }
                        i += 1;
                    }
                }
                (matched != neg) && inner(&p[close + 1..], &t[1..])
            }
            ch => !t.is_empty() && t[0] == ch && inner(&p[1..], &t[1..]),
        }
    }
    inner(&p, &t)
}

/// Record a leaf candidate if it is a regular file or an in-root file symlink
/// whose canonical target stays inside `canon_root`.
fn push_confined_leaf(path: &Path, canon_root: &Path, max_matches: usize, out: &mut Vec<PathBuf>) {
    if out.len() >= max_matches {
        return;
    }
    if let Ok(canon) = std::fs::canonicalize(path) {
        if canon.starts_with(canon_root) && canon.is_file() {
            out.push(canon);
        }
    }
}

/// Deterministically expand a glob rooted at `canon_base` (already canonicalised
/// inside `canon_root`), skipping directory symlinks
/// (`glob_expansion_ignores_symlink_cycles_and_stays_bounded`) and enforcing
/// depth, visited-directory, and match-count limits
/// (`glob_expansion_enforces_depth_dir_and_match_caps`).
fn expand_confined_glob_with_limits(
    canon_base: &Path,
    segs: &[String],
    canon_root: &Path,
    limits: GlobLimits,
) -> Vec<PathBuf> {
    struct WalkState<'a> {
        canon_root: &'a Path,
        limits: GlobLimits,
        dirs_visited: usize,
        out: Vec<PathBuf>,
    }

    fn walk(dir: &Path, segs: &[String], depth: usize, state: &mut WalkState<'_>) {
        if state.out.len() >= state.limits.max_matches || depth > state.limits.max_depth {
            return;
        }
        let Some((head, tail)) = segs.split_first() else {
            if let Ok(meta) = std::fs::symlink_metadata(dir) {
                if meta.is_file() || meta.file_type().is_symlink() {
                    push_confined_leaf(
                        dir,
                        state.canon_root,
                        state.limits.max_matches,
                        &mut state.out,
                    );
                }
            }
            return;
        };
        if head == "**" {
            // Zero directories match: advance pattern without descending.
            walk(dir, tail, depth, state);
            if state.out.len() >= state.limits.max_matches
                || state.dirs_visited >= state.limits.max_dirs
                || depth >= state.limits.max_depth
            {
                return;
            }
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            // `DirEntry::file_type()` does not follow symlinks, preventing
            // infinite recursion on symlink cycles to `.` or ancestor dirs.
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|ft| ft.is_dir()))
                .map(|e| e.path())
                .collect();
            dirs.sort();
            for sub in dirs {
                if state.out.len() >= state.limits.max_matches
                    || state.dirs_visited >= state.limits.max_dirs
                {
                    return;
                }
                state.dirs_visited += 1;
                walk(&sub, segs, depth + 1, state);
            }
            return;
        }
        if !has_glob_meta(head) {
            let next = dir.join(head);
            let Ok(meta) = std::fs::symlink_metadata(&next) else {
                return;
            };
            if tail.is_empty() {
                if meta.is_file() || meta.file_type().is_symlink() {
                    push_confined_leaf(
                        &next,
                        state.canon_root,
                        state.limits.max_matches,
                        &mut state.out,
                    );
                }
            } else if meta.is_dir() && state.dirs_visited < state.limits.max_dirs {
                state.dirs_visited += 1;
                walk(&next, tail, depth + 1, state);
            }
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut children: Vec<(PathBuf, std::fs::FileType)> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let ft = e.file_type().ok()?;
                let name = e.file_name();
                glob_match_segment(head, &name.to_string_lossy()).then(|| (e.path(), ft))
            })
            .collect();
        children.sort_by(|a, b| a.0.cmp(&b.0));
        for (child, ft) in children {
            if state.out.len() >= state.limits.max_matches {
                return;
            }
            if tail.is_empty() {
                if ft.is_file() || ft.is_symlink() {
                    push_confined_leaf(
                        &child,
                        state.canon_root,
                        state.limits.max_matches,
                        &mut state.out,
                    );
                }
            } else if ft.is_dir() && state.dirs_visited < state.limits.max_dirs {
                state.dirs_visited += 1;
                walk(&child, tail, depth + 1, state);
            }
        }
    }

    let mut state = WalkState {
        canon_root,
        limits,
        dirs_visited: 0,
        out: Vec::new(),
    };
    walk(canon_base, segs, 0, &mut state);
    state.out.sort();
    state.out.dedup();
    state.out
}

fn expand_confined_glob(canon_base: &Path, segs: &[String], canon_root: &Path) -> Vec<PathBuf> {
    expand_confined_glob_with_limits(canon_base, segs, canon_root, DEFAULT_GLOB_LIMITS)
}

/// Extract local reader specs confined to `protocol_dir`, keeping the literal
/// base directory separate from raw SQL glob segments so folder names containing
/// `[`, `*`, or `?` work without scanning parent directories, and rejecting
/// literal or glob paths that escape `protocol_dir`
/// (`extract_and_stamp_confines_paths_to_protocol_dir`,
/// `bracketed_protocol_dir_name_preserves_literal_and_glob_stamps`).
fn extract_local_reader_specs(
    expanded_sql: &BTreeMap<StepId, String>,
    protocol_dir: Option<&Path>,
) -> (Option<PathBuf>, Vec<ReaderSpec>) {
    let Some(dir) = protocol_dir else {
        return (None, Vec::new());
    };
    let Ok(canon_root) = std::fs::canonicalize(dir) else {
        return (None, Vec::new());
    };
    let mut unique = BTreeSet::new();
    for sql in expanded_sql.values() {
        for stmt in extract_statement_assets(sql) {
            let StatementAssets::Parsed { consumed_files, .. } = stmt else {
                continue;
            };
            for raw in consumed_files {
                if raw.contains("://") {
                    continue;
                }
                let raw_path = Path::new(&raw);
                // Strip `canon_root`/`dir` before checking `has_glob_meta` so a
                // bracketed folder name such as `reports [2026]` on an absolute
                // literal path is kept as `ReaderSpec::Literal`
                // (`bracketed_protocol_dir_name_preserves_literal_and_glob_stamps`).
                let rel_path: &Path = if raw_path.is_absolute() {
                    if let Ok(rel) = raw_path.strip_prefix(&canon_root) {
                        rel
                    } else if let Ok(rel) = raw_path.strip_prefix(dir) {
                        rel
                    } else {
                        continue;
                    }
                } else {
                    raw_path
                };
                if !has_glob_meta(&rel_path.to_string_lossy()) {
                    let candidate = canon_root.join(rel_path);
                    if let Some(confined) = confined_to_root(&candidate, &canon_root) {
                        unique.insert(ReaderSpec::Literal(confined));
                    }
                    continue;
                }
                let mut base = canon_root.clone();
                let mut segs: Vec<String> = Vec::new();
                let mut seen_glob = false;
                let mut escaped = false;
                for comp in rel_path.components() {
                    match comp {
                        Component::CurDir => {}
                        Component::ParentDir => {
                            // Refuse `..` after a wildcard or climbing out of `canon_root`.
                            if seen_glob || !base.pop() || !base.starts_with(&canon_root) {
                                escaped = true;
                                break;
                            }
                        }
                        Component::Normal(seg) => {
                            let s = seg.to_string_lossy();
                            if !seen_glob && !has_glob_meta(&s) {
                                base.push(seg);
                            } else {
                                seen_glob = true;
                                segs.push(s.into_owned());
                            }
                        }
                        Component::Prefix(_) | Component::RootDir => {
                            escaped = true;
                            break;
                        }
                    }
                }
                if escaped {
                    continue;
                }
                if let Some(confined_base) = confined_to_root(&base, &canon_root) {
                    if segs.is_empty() {
                        unique.insert(ReaderSpec::Literal(confined_base));
                    } else {
                        unique.insert(ReaderSpec::Glob {
                            base: confined_base,
                            segs,
                        });
                    }
                }
            }
        }
    }
    (Some(canon_root), unique.into_iter().collect())
}

/// Stamp confined local files (including glob patterns) referenced by `read_*`
/// calls in expanded CTEs so adding, removing, or editing a matched file
/// without modifying the DuckDB file invalidates [`CteMeasureSettled`]
/// (`modifying_local_file_read_by_cte_invalidates_measurement_cache`,
/// `modifying_glob_files_read_by_cte_invalidates_measurement_cache`,
/// `glob_base_replaced_with_outside_symlink_is_not_traversed`).
fn stamp_reader_specs(
    canon_root: Option<&Path>,
    specs: &[ReaderSpec],
) -> BTreeMap<PathBuf, Option<(SystemTime, u64)>> {
    let Some(canon_root) = canon_root else {
        return BTreeMap::new();
    };
    let mut stamps = BTreeMap::new();
    for spec in specs {
        match spec {
            ReaderSpec::Literal(path) => {
                let stamp = if path.exists() {
                    std::fs::canonicalize(path)
                        .ok()
                        .filter(|c| c.starts_with(canon_root))
                        .and_then(|c| file_stamp(&c))
                } else {
                    None
                };
                stamps.entry(path.clone()).or_insert(stamp);
            }
            ReaderSpec::Glob { base, segs } => {
                // Re-canonicalise `base` on each stamp so a missing directory
                // later created as a symlink outside `canon_root` is never
                // traversed (`glob_base_replaced_with_outside_symlink_is_not_traversed`).
                let matched = std::fs::canonicalize(base)
                    .ok()
                    .filter(|cb| cb.starts_with(canon_root) && cb.is_dir())
                    .map(|cb| expand_confined_glob(&cb, segs, canon_root))
                    .unwrap_or_default();
                if matched.is_empty() {
                    let mut sentinel = base.clone();
                    for seg in segs {
                        sentinel.push(seg);
                    }
                    stamps.entry(sentinel).or_insert(None);
                } else {
                    for m in matched {
                        stamps.entry(m.clone()).or_insert_with(|| file_stamp(&m));
                    }
                }
            }
        }
    }
    stamps
}

impl MeridianApp {
    /// Whether a background CTE `DESCRIBE`/`EXPLAIN` measurement is currently
    /// running for the open Protocol.
    #[must_use]
    pub fn cte_measurements_in_flight(&self) -> bool {
        self.cte_measure.is_in_flight()
    }

    /// Poll any in-flight CTE measurement worker and launch a fresh read-only
    /// DuckDB measurement whenever the open trusted Protocol has expanded CTEs
    /// whose database or SQL inputs changed.
    pub(super) fn poll_cte_measurements(&mut self, ctx: &egui::Context) {
        // Never touch DuckDB on a restricted or untrusted Protocol.
        let confined = self.restricted.is_some() || self.held_untrusted().is_some();
        let expanded_sql = if confined {
            BTreeMap::new()
        } else {
            self.protocol.doc.model.expanded_cte_sql()
        };

        if expanded_sql.is_empty() {
            self.cte_measure.reset();
            if !self.protocol.doc.model.cte_measurements().is_empty() {
                self.protocol
                    .doc
                    .model
                    .set_cte_measurements(BTreeMap::new());
                ctx.request_repaint();
            }
            return;
        }

        let protocol_dir = self.open_protocol_dir().or_else(|| {
            self.protocol
                .doc
                .model
                .protocol_dir()
                .map(Path::to_path_buf)
        });
        let db_path = protocol_dir
            .as_deref()
            .and_then(|dir| self.cte_measure.resolve_db_path(dir))
            .filter(|p| p.is_file());

        let Some(db_path) = db_path else {
            self.cte_measure.clear_measurements();
            if !self.protocol.doc.model.cte_measurements().is_empty() {
                self.protocol
                    .doc
                    .model
                    .set_cte_measurements(BTreeMap::new());
                ctx.request_repaint();
            }
            return;
        };

        let base_key = CteMeasureBaseKey {
            protocol: self.protocol.doc.model.protocol.clone(),
            db_stamp: file_stamp(&db_path),
            wal_stamp: file_stamp(&wal_path_for(&db_path)),
            db_path: db_path.clone(),
            protocol_dir: protocol_dir.clone(),
            expanded_sql,
        };

        // Drain any finished worker first.
        if let Some(flight) = self.cte_measure.in_flight.take() {
            match flight.rx.try_recv() {
                Ok(CteMeasureReply::Done {
                    checked_at,
                    reader_file_stamps,
                    result,
                }) => {
                    if flight.base == base_key {
                        let measurements = result.unwrap_or_default();
                        self.cte_measure.settled = Some(CteMeasureSettled {
                            base: base_key,
                            reader_file_stamps,
                            measurements: measurements.clone(),
                            last_reader_check: checked_at,
                        });
                        self.apply_cte_measurements(measurements, ctx);
                        return;
                    }
                    // Base key moved on while the worker ran; drop stale result
                    // and fall through to spawn for the latest key.
                }
                Ok(CteMeasureReply::Unchanged(checked_at)) => {
                    if flight.base == base_key {
                        if let Some(settled) = &mut self.cte_measure.settled {
                            if settled.base == base_key {
                                settled.last_reader_check = checked_at;
                                let cached = settled.measurements.clone();
                                self.apply_cte_measurements(cached, ctx);
                                if checked_at.elapsed() < WATCH_POLL {
                                    return;
                                }
                            }
                        }
                    }
                    // Either the key moved on or the off-thread check is older
                    // than `WATCH_POLL`; fall through to schedule a fresh check.
                }
                Ok(CteMeasureReply::Deferred) | Err(TryRecvError::Disconnected) => {
                    // Deferred to a concurrent run or worker stopped; allow a
                    // fresh attempt once the gate is free.
                }
                Err(TryRecvError::Empty) => {
                    if flight.base == base_key {
                        self.cte_measure.in_flight = Some(flight);
                        return;
                    }
                    // Key changed; dropping `flight` signals its `PreviewStop`
                    // so the obsolete worker aborts and releases `attach_mu`.
                }
            }
        }

        // Re-apply settled measurements whenever an in-place reload
        // (`ProtocolDoc::open_for_reload`) rebuilt `ProtocolModel` with an
        // empty map while leaving the database and SQL unchanged
        // (`in_place_reload_with_unchanged_db_preserves_cte_measurements_and_inspector`).
        // When expanded CTEs read local files or globs, schedule an off-thread
        // stamp check at most once per `WATCH_POLL` so steady UI frames avoid
        // synchronous directory walks (`modifying_local_file_read_by_cte_invalidates_measurement_cache`,
        // `modifying_glob_files_read_by_cte_invalidates_measurement_cache`).
        let (canon_root, cached_specs) = self
            .cte_measure
            .local_reader_specs(&base_key.expanded_sql, base_key.protocol_dir.as_deref());
        let expected_stamps = if let Some(settled) = &self.cte_measure.settled {
            if settled.base == base_key {
                let cached = settled.measurements.clone();
                let watch_due =
                    !cached_specs.is_empty() && settled.last_reader_check.elapsed() >= WATCH_POLL;
                let expected = if watch_due {
                    Some(settled.reader_file_stamps.clone())
                } else {
                    None
                };
                self.apply_cte_measurements(cached, ctx);
                if !watch_due {
                    return;
                }
                expected
            } else {
                None
            }
        } else {
            None
        };

        let gate = ProtocolDbGate::for_db(&db_path);
        if gate.is_run_active() {
            return;
        }

        let (tx, rx) = mpsc::channel();
        let stop = PreviewStop::default();
        let worker_stop = stop.clone();
        let spawn_base = base_key.clone();
        let wake_ctx = ctx.clone();
        std::thread::Builder::new()
            .name("bf-cte-measure".to_string())
            .spawn(move || {
                if worker_stop.is_stopped() {
                    let _ = tx.send(CteMeasureReply::Deferred);
                    return;
                }
                let checked_at = Instant::now();
                let reader_file_stamps = stamp_reader_specs(canon_root.as_deref(), &cached_specs);
                if worker_stop.is_stopped() {
                    let _ = tx.send(CteMeasureReply::Deferred);
                    return;
                }
                if expected_stamps.as_ref() == Some(&reader_file_stamps) {
                    let _ = tx.send(CteMeasureReply::Unchanged(checked_at));
                    return;
                }
                let _stop_guard = gate.register_stop_guard(&worker_stop);
                let _attach_guard = gate.lock_attach();
                let reply = if gate.is_run_active() || worker_stop.is_stopped() {
                    CteMeasureReply::Deferred
                } else {
                    let raw_stop = worker_stop.raw_flag();
                    match measure_ctes_in_db_cancellable(
                        &spawn_base.db_path,
                        spawn_base.protocol_dir.as_deref(),
                        &spawn_base.protocol,
                        &spawn_base.expanded_sql,
                        Some(&raw_stop),
                        DEFAULT_CTE_MEASURE_DEADLINE,
                    ) {
                        Ok(CteMeasureOutcome::Completed(map)) => CteMeasureReply::Done {
                            checked_at,
                            reader_file_stamps,
                            result: Ok(map),
                        },
                        Ok(CteMeasureOutcome::Stopped) => CteMeasureReply::Deferred,
                        Ok(CteMeasureOutcome::TimedOut) => CteMeasureReply::Done {
                            checked_at,
                            reader_file_stamps,
                            result: Ok(BTreeMap::new()),
                        },
                        Err(err) => CteMeasureReply::Done {
                            checked_at,
                            reader_file_stamps,
                            result: Err(err),
                        },
                    }
                };
                if tx.send(reply).is_ok() {
                    wake_ctx.request_repaint();
                }
            })
            .ok()
            .inspect(|_| {
                self.cte_measure.in_flight = Some(InFlight {
                    base: base_key,
                    stop,
                    rx,
                });
            });
    }

    fn apply_cte_measurements(
        &mut self,
        mut measurements: BTreeMap<AssetId, CteMeasurement>,
        ctx: &egui::Context,
    ) {
        if let Some(working) = self.protocol.doc.model.folded.cte_working_graph() {
            measurements.retain(|id, _| working.nodes.contains_key(id));
        } else {
            measurements.clear();
        }
        if self.protocol.doc.model.cte_measurements() != &measurements {
            self.protocol.doc.model.set_cte_measurements(measurements);
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bf-cte-measure-unit-{}-{}-{n}",
            std::process::id(),
            label
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[cfg(unix)]
    #[test]
    fn glob_expansion_ignores_symlink_cycles_and_stays_bounded() {
        use std::os::unix::fs::symlink;

        let root = temp_dir("symlink-cycle");
        let dir = root.join("proto");
        let outside = root.join("outside");
        let sub = dir.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let file = sub.join("ok.parquet");
        let outside_file = outside.join("secret.parquet");
        std::fs::write(&file, b"ok").unwrap();
        std::fs::write(&outside_file, b"secret").unwrap();
        // Directory symlink cycles (`loop_parent`, `loop_self`) are skipped;
        // top-level file symlinks test in-root match vs outside-root rejection.
        symlink(&dir, sub.join("loop_parent")).unwrap();
        symlink(&sub, sub.join("loop_self")).unwrap();
        symlink(&file, dir.join("alias.parquet")).unwrap();
        symlink(&outside_file, dir.join("outside_link.parquet")).unwrap();

        let canon_root = std::fs::canonicalize(&dir).unwrap();
        let canon_file = std::fs::canonicalize(&file).unwrap();
        let matched = expand_confined_glob(
            &canon_root,
            &["**".to_string(), "*.parquet".to_string()],
            &canon_root,
        );
        assert_eq!(matched, vec![canon_file.clone()]);

        // Non-recursive `*.parquet` at `canon_root` cannot reach `nested/ok.parquet`
        // directly, so matching `canon_file` proves in-root file symlinks are
        // matched while `outside_link.parquet` proves outside targets are dropped.
        let top_matched =
            expand_confined_glob(&canon_root, &["*.parquet".to_string()], &canon_root);
        assert_eq!(top_matched, vec![canon_file]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn glob_expansion_enforces_depth_dir_and_match_caps() {
        let dir = temp_dir("glob-caps");
        // Depth tree: d1/d2/d3/deep.parquet and d1/shallow.parquet.
        std::fs::create_dir_all(dir.join("d1/d2/d3")).unwrap();
        std::fs::write(dir.join("d1/shallow.parquet"), b"1").unwrap();
        std::fs::write(dir.join("d1/d2/d3/deep.parquet"), b"3").unwrap();
        // Wide siblings: a/f.parquet, b/f.parquet, c/f.parquet.
        for name in ["a", "b", "c"] {
            let sub = dir.join(name);
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join("f.parquet"), b"x").unwrap();
        }
        // Multiple files in one dir for match cap.
        let many = dir.join("many");
        std::fs::create_dir_all(&many).unwrap();
        for idx in 0..5 {
            std::fs::write(many.join(format!("m{idx}.parquet")), b"m").unwrap();
        }

        let canon_root = std::fs::canonicalize(&dir).unwrap();
        let deep_file = std::fs::canonicalize(dir.join("d1/d2/d3/deep.parquet")).unwrap();
        let shallow_file = std::fs::canonicalize(dir.join("d1/shallow.parquet")).unwrap();

        // Depth cap: max_depth = 1 finds d1/shallow.parquet but not d1/d2/d3/deep.parquet.
        let depth_capped = expand_confined_glob_with_limits(
            &canon_root,
            &["**".to_string(), "*.parquet".to_string()],
            &canon_root,
            GlobLimits {
                max_matches: 100,
                max_dirs: 100,
                max_depth: 1,
            },
        );
        assert!(depth_capped.contains(&shallow_file));
        assert!(!depth_capped.contains(&deep_file));

        // Directory cap: max_dirs = 2 visits at most 2 subdirectories under root (`a`, `b`), skipping `c`.
        let dir_capped = expand_confined_glob_with_limits(
            &canon_root,
            &["*".to_string(), "f.parquet".to_string()],
            &canon_root,
            GlobLimits {
                max_matches: 100,
                max_dirs: 2,
                max_depth: 10,
            },
        );
        assert_eq!(
            dir_capped.len(),
            2,
            "max_dirs=2 caps visited dirs: {dir_capped:?}"
        );

        // Match cap: max_matches = 2 stops at 2 files in `many/`.
        let many_canon = std::fs::canonicalize(&many).unwrap();
        let match_capped = expand_confined_glob_with_limits(
            &many_canon,
            &["*.parquet".to_string()],
            &canon_root,
            GlobLimits {
                max_matches: 2,
                max_dirs: 100,
                max_depth: 10,
            },
        );
        assert_eq!(
            match_capped.len(),
            2,
            "max_matches=2 caps returned files: {match_capped:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn glob_base_replaced_with_outside_symlink_is_not_traversed() {
        use std::os::unix::fs::symlink;

        let root = temp_dir("glob-base-symlink");
        let proto = root.join("proto");
        let outside = root.join("outside");
        std::fs::create_dir_all(&proto).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let inside = proto.join("inside.parquet");
        std::fs::write(&inside, b"inside").unwrap();
        std::fs::write(outside.join("leak.parquet"), b"secret").unwrap();
        // Point a symlink inside `outside` back to `proto/inside.parquet`: if
        // `stamp_reader_specs` failed to re-canonicalise `base` and traversed
        // `outside`, `push_confined_leaf` would resolve `back.parquet` into
        // `canon_root` and stamp it, failing the assertion below.
        symlink(&inside, outside.join("back.parquet")).unwrap();

        // Extract and cache the glob spec BEFORE `proto/later` exists.
        let mut expanded_sql = BTreeMap::new();
        expanded_sql.insert(
            "s".to_string(),
            "CREATE TABLE t AS WITH c AS (SELECT * FROM read_parquet('later/*.parquet')) SELECT * FROM c;"
                .to_string(),
        );
        let (canon_root, specs) = extract_local_reader_specs(&expanded_sql, Some(&proto));
        assert_eq!(specs.len(), 1);

        // Now create `proto/later` as a symlink pointing outside `proto`.
        symlink(&outside, proto.join("later")).unwrap();

        let stamps = stamp_reader_specs(canon_root.as_deref(), &specs);
        assert!(
            stamps.values().all(Option::is_none),
            "symlinked glob base outside protocol_dir must not be traversed: {stamps:?}"
        );

        // With `proto/later -> outside` already present, a non-existent nested
        // path under `later` must also be rejected at extraction via
        // `confined_to_root`'s nearest-existing-ancestor canonicalisation.
        let mut nested_sql = BTreeMap::new();
        nested_sql.insert(
            "s".to_string(),
            "CREATE TABLE t AS WITH c AS (SELECT * FROM read_parquet('later/missing/*.parquet')) SELECT * FROM c;"
                .to_string(),
        );
        let (_, nested_specs) = extract_local_reader_specs(&nested_sql, Some(&proto));
        assert!(
            nested_specs.is_empty(),
            "missing subdirectory under an outside symlink must be rejected at extraction: {nested_specs:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extract_and_stamp_confines_paths_to_protocol_dir() {
        let root = temp_dir("confine");
        let proto = root.join("proto");
        let build = proto.join("build");
        let outside = root.join("outside");
        std::fs::create_dir_all(&build).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let inside_file = build.join("ok.parquet");
        let outside_file = outside.join("secret.parquet");
        std::fs::write(&inside_file, b"in").unwrap();
        std::fs::write(&outside_file, b"out").unwrap();

        let out_abs = outside_file.to_string_lossy().replace('\'', "''");
        let out_glob = outside
            .join("*.parquet")
            .to_string_lossy()
            .replace('\'', "''");
        let mut expanded_sql = BTreeMap::new();
        expanded_sql.insert(
            "s".to_string(),
            format!(
                "CREATE TABLE t AS \
                 WITH a AS (SELECT * FROM read_parquet('build/ok.parquet')), \
                      b AS (SELECT * FROM read_parquet('../outside/secret.parquet')), \
                      c AS (SELECT * FROM read_parquet('../outside/*.parquet')), \
                      d AS (SELECT * FROM read_parquet('{out_abs}')), \
                      e AS (SELECT * FROM read_parquet('{out_glob}')), \
                      f AS (SELECT * FROM read_parquet('build/*/../outside/secret.parquet')) \
                 SELECT * FROM a;"
            ),
        );

        let (canon_root, specs) = extract_local_reader_specs(&expanded_sql, Some(&proto));
        assert_eq!(specs.len(), 1, "only in-folder path kept: {specs:?}");
        let stamps = stamp_reader_specs(canon_root.as_deref(), &specs);
        let canon_inside = std::fs::canonicalize(&inside_file).unwrap();
        assert_eq!(stamps.len(), 1);
        assert!(stamps.get(&canon_inside).and_then(|s| *s).is_some());

        // `protocol_dir = None` extracts and stamps nothing.
        let (none_root, none_specs) = extract_local_reader_specs(&expanded_sql, None);
        assert!(none_root.is_none());
        assert!(none_specs.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bracketed_protocol_dir_name_preserves_literal_and_glob_stamps() {
        let root = temp_dir("brackets");
        let proto = root.join("reports [2026]");
        let build = proto.join("build");
        std::fs::create_dir_all(&build).unwrap();
        let items = build.join("items.parquet");
        let abs_item = build.join("abs_item.parquet");
        let part1 = build.join("part_1.parquet");
        std::fs::write(&items, b"one").unwrap();
        std::fs::write(&abs_item, b"abs").unwrap();
        std::fs::write(&part1, b"p1").unwrap();

        let abs_escaped = abs_item.to_string_lossy().replace('\'', "''");
        let mut expanded_sql = BTreeMap::new();
        expanded_sql.insert(
            "s".to_string(),
            format!(
                "CREATE TABLE t AS \
                 WITH a AS (SELECT * FROM read_parquet('build/items.parquet')), \
                      b AS (SELECT * FROM read_parquet('{abs_escaped}')), \
                      c AS (SELECT * FROM read_parquet('build/part_*.parquet')) \
                 SELECT * FROM a;"
            ),
        );

        let (canon_root, specs) = extract_local_reader_specs(&expanded_sql, Some(&proto));
        let stamps_before = stamp_reader_specs(canon_root.as_deref(), &specs);
        let canon_items = std::fs::canonicalize(&items).unwrap();
        let canon_abs = std::fs::canonicalize(&abs_item).unwrap();
        let canon_part1 = std::fs::canonicalize(&part1).unwrap();
        assert!(
            stamps_before.get(&canon_items).and_then(|s| *s).is_some(),
            "relative literal path inside bracketed dir must stamp: {stamps_before:?}"
        );
        assert!(
            stamps_before.get(&canon_abs).and_then(|s| *s).is_some(),
            "absolute literal path inside bracketed dir must stamp: {stamps_before:?}"
        );
        assert!(
            stamps_before.get(&canon_part1).and_then(|s| *s).is_some(),
            "glob path inside bracketed dir must stamp: {stamps_before:?}"
        );

        // Edit the literal file and add a second glob-matched file; stamps change.
        std::fs::write(&items, b"one-updated").unwrap();
        let part2 = build.join("part_2.parquet");
        std::fs::write(&part2, b"p2").unwrap();
        let stamps_after = stamp_reader_specs(canon_root.as_deref(), &specs);
        assert_ne!(stamps_before, stamps_after);
        let canon_part2 = std::fs::canonicalize(&part2).unwrap();
        assert!(stamps_after.get(&canon_part2).and_then(|s| *s).is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn db_path_cache_reuses_manifest_resolution_until_manifest_changes() {
        let root = temp_dir("db_cache");
        let manifest = root.join(arc::spec::MANIFEST_FILENAME);
        std::fs::write(&manifest, "name: alpha_proto\nengine: duckdb\nsteps: []\n").unwrap();

        let mut host = CteMeasureHost::default();
        let first = host
            .resolve_db_path(&root)
            .expect("initial manifest resolves db path");
        assert!(first.to_string_lossy().contains("alpha_proto"));

        // Replace the cached DB path with a sentinel while leaving `arcform.yaml`
        // untouched; a second lookup must return the sentinel, proving the cache
        // hit avoids re-parsing the manifest.
        let sentinel = root.join("cached-sentinel.duckdb");
        host.db_path
            .as_mut()
            .expect("db_path cache populated")
            .db_path = Some(sentinel.clone());
        let cached = host
            .resolve_db_path(&root)
            .expect("cached manifest returns sentinel without re-parsing");
        assert_eq!(cached, sentinel);

        // Editing `arcform.yaml` with a different protocol name and byte length
        // invalidates the cached manifest resolution immediately.
        std::fs::write(
            &manifest,
            "name: beta_proto_renamed\nengine: duckdb\nsteps: []\n",
        )
        .unwrap();
        let refreshed = host
            .resolve_db_path(&root)
            .expect("updated manifest resolves new db path");
        assert_ne!(refreshed, first);
        assert!(refreshed.to_string_lossy().contains("beta_proto_renamed"));

        let _ = std::fs::remove_dir_all(&root);
    }
}

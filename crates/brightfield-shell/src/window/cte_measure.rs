//! Background read-only DuckDB measurement for expanded SQL CTE nodes on the
//! Protocol canvas (`DESCRIBE` schema + `EXPLAIN` estimated row counts).
//!
//! Only runs when the open Protocol is trusted (neither restricted nor
//! untrusted), has at least one SQL step with expanded CTEs, and has a DuckDB
//! file on disk. Coordinates with concurrent `arc run` writes through
//! [`ProtocolDbGate`] with a registered [`PreviewStop`] and bounded deadline so
//! a run (or an obsolete/cancelled request) interrupts in-flight read-only
//! probes promptly without stalling the UI.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::SystemTime;

use brightfield_engine::{PreviewStop, ProtocolDbGate};
use brightfield_protocol::cte_measure::{
    measure_ctes_in_db_cancellable, CteMeasureOutcome, CteMeasurement, DEFAULT_CTE_MEASURE_DEADLINE,
};
use brightfield_protocol::graph::{AssetId, StepId};
use brightfield_protocol::sql_assets::{extract_statement_assets, StatementAssets};

use super::MeridianApp;

/// Inputs that affect a CTE's `DESCRIBE` schema or `EXPLAIN` estimate.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CteMeasureKey {
    protocol: String,
    db_path: PathBuf,
    db_stamp: Option<(SystemTime, u64)>,
    wal_stamp: Option<(SystemTime, u64)>,
    protocol_dir: Option<PathBuf>,
    expanded_sql: BTreeMap<StepId, String>,
    reader_file_stamps: BTreeMap<PathBuf, Option<(SystemTime, u64)>>,
}

enum CteMeasureReply {
    /// A Protocol run claimed or interrupted the DB gate before measurement
    /// completed; retry on a later frame once the run finishes.
    Deferred,
    /// Measurement finished (or failed to open/harden the database read-only).
    Done(Result<BTreeMap<AssetId, CteMeasurement>, String>),
}

struct InFlight {
    key: CteMeasureKey,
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

/// Cached local reader paths parsed from `(expanded_sql, protocol_dir)` so
/// steady frames only `stat` the resolved paths instead of re-parsing SQL on
/// every repaint.
struct CachedReaderPaths {
    expanded_sql: BTreeMap<StepId, String>,
    protocol_dir: Option<PathBuf>,
    paths: Vec<PathBuf>,
}

/// Window-owned cache and worker slot for background CTE measurements.
#[derive(Default)]
pub(super) struct CteMeasureHost {
    settled: Option<(CteMeasureKey, BTreeMap<AssetId, CteMeasurement>)>,
    in_flight: Option<InFlight>,
    reader_paths: Option<CachedReaderPaths>,
}

impl CteMeasureHost {
    /// Drop any in-flight measurement (signalling its [`PreviewStop`]) and
    /// clear cached results and parsed reader paths (called on document swaps
    /// and reloads).
    pub(super) fn reset(&mut self) {
        self.settled = None;
        self.in_flight = None;
        self.reader_paths = None;
    }

    /// Whether a background CTE measurement worker is currently running.
    pub(super) fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Return the resolved local reader paths for `(expanded_sql, protocol_dir)`,
    /// reusing the parsed list across steady frames.
    fn local_reader_paths(
        &mut self,
        expanded_sql: &BTreeMap<StepId, String>,
        protocol_dir: Option<&Path>,
    ) -> &[PathBuf] {
        let hit = self.reader_paths.as_ref().is_some_and(|c| {
            &c.expanded_sql == expanded_sql && c.protocol_dir.as_deref() == protocol_dir
        });
        if !hit {
            let paths = extract_local_reader_paths(expanded_sql, protocol_dir);
            self.reader_paths = Some(CachedReaderPaths {
                expanded_sql: expanded_sql.clone(),
                protocol_dir: protocol_dir.map(Path::to_path_buf),
                paths,
            });
        }
        self.reader_paths
            .as_ref()
            .map_or(&[], |c| c.paths.as_slice())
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
            '*' => {
                // Match zero or more characters.
                inner(&p[1..], t) || (!t.is_empty() && inner(p, &t[1..]))
            }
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

/// Deterministically expand a local filesystem path that may contain `*`, `?`,
/// `[...]`, or `**` glob components into matching file paths.
fn expand_local_glob(pattern: &Path) -> Vec<PathBuf> {
    let mut prefix = PathBuf::new();
    let mut rest: Vec<String> = Vec::new();
    let mut seen_glob = false;
    for comp in pattern.components() {
        match comp {
            Component::Prefix(p) => prefix.push(p.as_os_str()),
            Component::RootDir => prefix.push(comp.as_os_str()),
            Component::CurDir => {
                if seen_glob {
                    rest.push(".".to_string());
                } else {
                    prefix.push(".");
                }
            }
            Component::ParentDir => {
                if seen_glob {
                    rest.push("..".to_string());
                } else {
                    prefix.push("..");
                }
            }
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if !seen_glob && !has_glob_meta(&s) {
                    prefix.push(seg);
                } else {
                    seen_glob = true;
                    rest.push(s.into_owned());
                }
            }
        }
    }
    if !seen_glob {
        return vec![pattern.to_path_buf()];
    }
    let mut matches = Vec::new();
    const MAX_GLOB_MATCHES: usize = 512;
    fn walk(dir: &Path, segs: &[String], out: &mut Vec<PathBuf>) {
        if out.len() >= MAX_GLOB_MATCHES {
            return;
        }
        let Some((head, tail)) = segs.split_first() else {
            if dir.is_file() {
                out.push(dir.to_path_buf());
            }
            return;
        };
        if head == "**" {
            // Zero directories match: advance pattern without descending.
            walk(dir, tail, out);
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            for sub in dirs {
                if out.len() >= MAX_GLOB_MATCHES {
                    return;
                }
                walk(&sub, segs, out);
            }
            return;
        }
        if !has_glob_meta(head) {
            let next = dir.join(head);
            if next.exists() {
                walk(&next, tail, out);
            }
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut children: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| glob_match_segment(head, &n.to_string_lossy()))
            })
            .collect();
        children.sort();
        for child in children {
            if out.len() >= MAX_GLOB_MATCHES {
                return;
            }
            walk(&child, tail, out);
        }
    }
    let start = if prefix.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        prefix
    };
    walk(&start, &rest, &mut matches);
    matches.sort();
    matches.dedup();
    matches
}

fn extract_local_reader_paths(
    expanded_sql: &BTreeMap<StepId, String>,
    protocol_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut unique = std::collections::BTreeSet::new();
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
                let resolved = if raw_path.is_absolute() {
                    raw_path.to_path_buf()
                } else if let Some(dir) = protocol_dir {
                    dir.join(raw_path)
                } else {
                    raw_path.to_path_buf()
                };
                unique.insert(resolved);
            }
        }
    }
    unique.into_iter().collect()
}

/// Stamp local files (including glob patterns) referenced by `read_*` calls in
/// expanded CTEs so adding, removing, or editing a matched file without
/// modifying the DuckDB file invalidates [`CteMeasureKey`]
/// (`modifying_local_file_read_by_cte_invalidates_measurement_cache`,
/// `modifying_glob_files_read_by_cte_invalidates_measurement_cache`).
fn stamp_reader_paths(paths: &[PathBuf]) -> BTreeMap<PathBuf, Option<(SystemTime, u64)>> {
    let mut stamps = BTreeMap::new();
    for path in paths {
        let s = path.to_string_lossy();
        if has_glob_meta(&s) {
            let matched = expand_local_glob(path);
            if matched.is_empty() {
                stamps.entry(path.clone()).or_insert(None);
            } else {
                for m in matched {
                    stamps.entry(m.clone()).or_insert_with(|| file_stamp(&m));
                }
            }
        } else {
            stamps
                .entry(path.clone())
                .or_insert_with(|| file_stamp(path));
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
            .and_then(|dir| arc::spec::protocol_db_path(dir).ok())
            .filter(|p| p.is_file());

        let Some(db_path) = db_path else {
            self.cte_measure.reset();
            if !self.protocol.doc.model.cte_measurements().is_empty() {
                self.protocol
                    .doc
                    .model
                    .set_cte_measurements(BTreeMap::new());
                ctx.request_repaint();
            }
            return;
        };

        let cached_paths = self
            .cte_measure
            .local_reader_paths(&expanded_sql, protocol_dir.as_deref());
        let reader_file_stamps = stamp_reader_paths(cached_paths);
        let key = CteMeasureKey {
            protocol: self.protocol.doc.model.protocol.clone(),
            db_stamp: file_stamp(&db_path),
            wal_stamp: file_stamp(&wal_path_for(&db_path)),
            db_path: db_path.clone(),
            protocol_dir: protocol_dir.clone(),
            expanded_sql,
            reader_file_stamps,
        };

        // Drain any finished worker first.
        if let Some(flight) = self.cte_measure.in_flight.take() {
            match flight.rx.try_recv() {
                Ok(CteMeasureReply::Done(res)) => {
                    if flight.key == key {
                        let measurements = res.unwrap_or_default();
                        self.cte_measure.settled = Some((flight.key.clone(), measurements.clone()));
                        self.apply_cte_measurements(measurements, ctx);
                        return;
                    }
                    // Key moved on while the worker ran; drop stale result and
                    // fall through to spawn for the latest key.
                }
                Ok(CteMeasureReply::Deferred) | Err(TryRecvError::Disconnected) => {
                    // Deferred to a concurrent run or worker stopped; allow a
                    // fresh attempt once the gate is free.
                }
                Err(TryRecvError::Empty) => {
                    if flight.key == key {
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
        // empty map while leaving the database, SQL, and read files unchanged
        // (`in_place_reload_with_unchanged_db_preserves_cte_measurements_and_inspector`).
        if let Some((settled_key, cached)) = &self.cte_measure.settled {
            if settled_key == &key {
                let cached = cached.clone();
                self.apply_cte_measurements(cached, ctx);
                return;
            }
        }

        let gate = ProtocolDbGate::for_db(&db_path);
        if gate.is_run_active() {
            return;
        }

        let (tx, rx) = mpsc::channel();
        let stop = PreviewStop::default();
        let worker_stop = stop.clone();
        let spawn_key = key.clone();
        let wake_ctx = ctx.clone();
        std::thread::Builder::new()
            .name("bf-cte-measure".to_string())
            .spawn(move || {
                let _stop_guard = gate.register_stop_guard(&worker_stop);
                let _attach_guard = gate.lock_attach();
                let reply = if gate.is_run_active() || worker_stop.is_stopped() {
                    CteMeasureReply::Deferred
                } else {
                    let raw_stop = worker_stop.raw_flag();
                    match measure_ctes_in_db_cancellable(
                        &spawn_key.db_path,
                        spawn_key.protocol_dir.as_deref(),
                        &spawn_key.protocol,
                        &spawn_key.expanded_sql,
                        Some(&raw_stop),
                        DEFAULT_CTE_MEASURE_DEADLINE,
                    ) {
                        Ok(CteMeasureOutcome::Completed(map)) => CteMeasureReply::Done(Ok(map)),
                        Ok(CteMeasureOutcome::Stopped) => CteMeasureReply::Deferred,
                        Ok(CteMeasureOutcome::TimedOut) => {
                            CteMeasureReply::Done(Ok(BTreeMap::new()))
                        }
                        Err(err) => CteMeasureReply::Done(Err(err)),
                    }
                };
                if tx.send(reply).is_ok() {
                    wake_ctx.request_repaint();
                }
            })
            .ok()
            .inspect(|_| {
                self.cte_measure.in_flight = Some(InFlight { key, stop, rx });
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

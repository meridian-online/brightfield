//! Background read-only DuckDB measurement for expanded SQL CTE nodes on the
//! Protocol canvas (`DESCRIBE` schema + `EXPLAIN` estimated row counts).
//!
//! Only runs when the open Protocol is trusted (neither restricted nor
//! untrusted), has at least one SQL step with expanded CTEs, and has a DuckDB
//! file on disk. Coordinates with concurrent `arc run` writes through
//! [`ProtocolDbGate`] so read-only attaches serialise with writers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::SystemTime;

use brightfield_engine::ProtocolDbGate;
use brightfield_protocol::cte_measure::{measure_ctes_in_db, CteMeasurement};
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
    /// A Protocol run claimed the DB gate before our read-only attach ran;
    /// retry on a later frame once the run finishes.
    Deferred,
    /// Measurement finished (or failed to open the database read-only).
    Done(Result<BTreeMap<AssetId, CteMeasurement>, String>),
}

struct InFlight {
    key: CteMeasureKey,
    rx: Receiver<CteMeasureReply>,
}

/// Window-owned cache and worker slot for background CTE measurements.
#[derive(Default)]
pub(super) struct CteMeasureHost {
    settled_key: Option<CteMeasureKey>,
    in_flight: Option<InFlight>,
}

impl CteMeasureHost {
    /// Drop any in-flight measurement and cached key (called on document swaps
    /// and reloads).
    pub(super) fn reset(&mut self) {
        self.settled_key = None;
        self.in_flight = None;
    }

    /// Whether a background CTE measurement worker is currently running.
    pub(super) fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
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

/// Collect `(path, mtime, len)` stamps for local files read by `read_*` calls
/// inside `expanded_sql`, resolved against `protocol_dir` so editing a read
/// file without modifying the DuckDB file invalidates [`CteMeasureKey`]
/// (`modifying_local_file_read_by_cte_invalidates_measurement_cache`).
fn reader_file_stamps(
    expanded_sql: &BTreeMap<StepId, String>,
    protocol_dir: Option<&Path>,
) -> BTreeMap<PathBuf, Option<(SystemTime, u64)>> {
    let mut stamps = BTreeMap::new();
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
                stamps
                    .entry(resolved.clone())
                    .or_insert_with(|| file_stamp(&resolved));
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

        let reader_file_stamps = reader_file_stamps(&expanded_sql, protocol_dir.as_deref());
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
                        self.cte_measure.settled_key = Some(flight.key);
                        let measurements = res.unwrap_or_default();
                        self.protocol.doc.model.set_cte_measurements(measurements);
                        ctx.request_repaint();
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
                    // Key changed; drop the obsolete receiver and spawn for the
                    // current key.
                }
            }
        }

        if self.cte_measure.settled_key.as_ref() == Some(&key) {
            return;
        }

        let gate = ProtocolDbGate::for_db(&db_path);
        if gate.is_run_active() {
            return;
        }

        let (tx, rx) = mpsc::channel();
        let spawn_key = key.clone();
        let wake_ctx = ctx.clone();
        std::thread::Builder::new()
            .name("bf-cte-measure".to_string())
            .spawn(move || {
                let _attach_guard = gate.lock_attach();
                let reply = if gate.is_run_active() {
                    CteMeasureReply::Deferred
                } else {
                    CteMeasureReply::Done(measure_ctes_in_db(
                        &spawn_key.db_path,
                        spawn_key.protocol_dir.as_deref(),
                        &spawn_key.protocol,
                        &spawn_key.expanded_sql,
                    ))
                };
                if tx.send(reply).is_ok() {
                    wake_ctx.request_repaint();
                }
            })
            .ok()
            .inspect(|_| {
                self.cte_measure.in_flight = Some(InFlight { key, rx });
            });
    }
}

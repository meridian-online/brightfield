//! Single-slot background worker running local reference-dataset matching off
//! the UI thread, with full cache-key invalidation, DuckDB query interruption,
//! and synchronous per-Protocol draining (including a cloneable drain handle
//! for [`crate::model_pane::ModelPane`]) before writers open the database.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::SystemTime;

use super::index::ReferenceIndex;
use super::match_engine::{
    match_table_in_db_stoppable, match_table_in_parquet, MatchCancelToken, ReferenceColumnInput,
    ReferenceSuggestion,
};

/// Where the worker reads the table's local column samples from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReferenceSampleSource {
    /// A table inside a local Protocol DuckDB database.
    DuckDb {
        dir: PathBuf,
        db_path: PathBuf,
        table_name: String,
    },
    /// A materialised local Parquet file (such as an opened table snapshot).
    Parquet {
        parquet_path: PathBuf,
        table_name: String,
    },
}

/// Complete cache key covering every input that affects match suggestions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReferenceMatchCacheKey {
    pub source: ReferenceSampleSource,
    /// Column names and FineType labels `(name, finetype_label, storage_type)`.
    pub columns_sig: Vec<(String, Option<String>, String)>,
    pub file_mtime: Option<SystemTime>,
    pub file_len: Option<u64>,
    pub index_generation: u64,
    pub cache_generation: u64,
}

/// Request handed to [`ReferenceMatchWorker::ensure`].
#[derive(Debug, Clone)]
pub struct ReferenceMatchRequest {
    pub key: ReferenceMatchCacheKey,
    pub columns: Vec<ReferenceColumnInput>,
    pub index: Arc<ReferenceIndex>,
}

/// Completed result returned by [`ReferenceMatchWorker::poll`].
#[derive(Debug, Clone)]
pub struct ReferenceMatchResult {
    pub key: ReferenceMatchCacheKey,
    pub suggestions_by_column: BTreeMap<String, Vec<ReferenceSuggestion>>,
}

struct TrackedDbRead {
    dir: PathBuf,
    cancel: Arc<MatchCancelToken>,
    handle: JoinHandle<()>,
}

/// Cloneable drain handle handed to [`crate::model_pane::ModelPane`] so
/// background silver/discovery runs and full Model runs synchronously drain
/// any active read-only reference-join DuckDB scan on the same Protocol folder
/// before opening the `.duckdb` file for writing.
#[derive(Clone, Default)]
pub struct ReferenceMatchDrainHandle {
    active_reads: Arc<Mutex<Vec<TrackedDbRead>>>,
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => ca == cb,
            _ => false,
        }
}

impl ReferenceMatchDrainHandle {
    fn register(&self, dir: PathBuf, cancel: Arc<MatchCancelToken>, handle: JoinHandle<()>) {
        let mut guard = self
            .active_reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|r| !r.handle.is_finished());
        guard.push(TrackedDbRead {
            dir,
            cancel,
            handle,
        });
    }

    fn prune_finished(&self) {
        let mut guard = self
            .active_reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|r| !r.handle.is_finished());
    }

    /// Cancel and join active read-only reference scans targeting `dir`,
    /// closing their `.duckdb` read handles before a writer starts.
    pub fn drain_dir(&self, dir: &Path) {
        let matching: Vec<TrackedDbRead> = {
            let mut guard = self
                .active_reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut take = Vec::new();
            let mut keep = Vec::new();
            for read in guard.drain(..) {
                if same_dir(&read.dir, dir) {
                    read.cancel.cancel();
                    take.push(read);
                } else if !read.handle.is_finished() {
                    keep.push(read);
                }
            }
            *guard = keep;
            take
        };
        for read in matching {
            let _ = read.handle.join();
        }
    }
}

struct InFlight {
    key: ReferenceMatchCacheKey,
    cancel: Arc<MatchCancelToken>,
    rx: Receiver<ReferenceMatchResult>,
}

/// Manages one background reference-matching job and caches the latest answer
/// keyed by [`ReferenceMatchCacheKey`].
#[derive(Default)]
pub struct ReferenceMatchWorker {
    in_flight: Option<InFlight>,
    drain: ReferenceMatchDrainHandle,
    cached: Option<ReferenceMatchResult>,
}

impl ReferenceMatchWorker {
    /// Cloneable drain handle for components (such as `ModelPane`) that write
    /// to a Protocol's DuckDB file outside `MeridianApp`.
    #[must_use]
    pub fn drain_handle(&self) -> ReferenceMatchDrainHandle {
        self.drain.clone()
    }

    /// Drop any cached result and cancel any running job (called on document
    /// swaps, Protocol runs, cache clears, and index refreshes).
    pub fn clear(&mut self) {
        if let Some(job) = self.in_flight.take() {
            job.cancel.cancel();
        }
        self.cached = None;
        self.drain.prune_finished();
    }

    /// Cancel any in-flight or retiring read-only matching query targeting
    /// `dir` (interrupting DuckDB immediately) and block until its thread
    /// exits and releases the `.duckdb` file handle.
    pub fn drain_dir(&mut self, dir: &Path) {
        if self
            .in_flight
            .as_ref()
            .and_then(|j| match &j.key.source {
                ReferenceSampleSource::DuckDb { dir: d, .. } => Some(d.as_path()),
                ReferenceSampleSource::Parquet { .. } => None,
            })
            .is_some_and(|d| same_dir(d, dir))
        {
            if let Some(job) = self.in_flight.take() {
                job.cancel.cancel();
            }
        }
        if self
            .cached
            .as_ref()
            .and_then(|c| match &c.key.source {
                ReferenceSampleSource::DuckDb { dir: d, .. } => Some(d.as_path()),
                ReferenceSampleSource::Parquet { .. } => None,
            })
            .is_some_and(|d| same_dir(d, dir))
        {
            self.cached = None;
        }
        self.drain.drain_dir(dir);
    }

    /// Whether a background matching job is currently running for `key`.
    #[must_use]
    pub fn is_running_for(&self, key: &ReferenceMatchCacheKey) -> bool {
        self.in_flight.as_ref().is_some_and(|j| j.key == *key)
    }

    /// Cached suggestions for `key`, if already computed.
    #[must_use]
    pub fn cached_for(
        &self,
        key: &ReferenceMatchCacheKey,
    ) -> Option<&BTreeMap<String, Vec<ReferenceSuggestion>>> {
        self.cached
            .as_ref()
            .filter(|c| c.key == *key)
            .map(|c| &c.suggestions_by_column)
    }

    /// Ensure matching for `req` is either cached or running on a background
    /// thread, cancelling any superseded job.
    pub fn ensure(&mut self, req: ReferenceMatchRequest, wake: impl Fn() + Send + 'static) {
        self.drain.prune_finished();
        if self.cached.as_ref().is_some_and(|c| c.key == req.key) {
            return;
        }
        if self.in_flight.as_ref().is_some_and(|j| j.key == req.key) {
            return;
        }
        if let Some(old) = self.in_flight.take() {
            old.cancel.cancel();
        }
        let cancel = Arc::new(MatchCancelToken::default());
        let worker_cancel = Arc::clone(&cancel);
        let key = req.key.clone();
        let db_dir = match &req.key.source {
            ReferenceSampleSource::DuckDb { dir, .. } => Some(dir.clone()),
            ReferenceSampleSource::Parquet { .. } => None,
        };
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let suggestions_by_column = match &req.key.source {
                ReferenceSampleSource::DuckDb {
                    dir,
                    db_path,
                    table_name,
                } => match_table_in_db_stoppable(
                    Some(dir.as_path()),
                    db_path,
                    table_name,
                    &req.columns,
                    &req.index,
                    &worker_cancel,
                ),
                ReferenceSampleSource::Parquet {
                    parquet_path,
                    table_name,
                } => (!worker_cancel.is_cancelled()).then(|| {
                    match_table_in_parquet(
                        parquet_path,
                        table_name,
                        &req.columns,
                        &req.index,
                        &worker_cancel,
                    )
                }),
            };
            if let Some(suggestions_by_column) =
                suggestions_by_column.filter(|_| !worker_cancel.is_cancelled())
            {
                let _ = tx.send(ReferenceMatchResult {
                    key: req.key,
                    suggestions_by_column,
                });
                wake();
            }
        });
        if let Some(dir) = db_dir {
            self.drain.register(dir, Arc::clone(&cancel), handle);
        }
        self.in_flight = Some(InFlight { key, cancel, rx });
    }

    /// Poll for a completed background match, returning `true` when new results
    /// landed so the caller can repaint.
    pub fn poll(&mut self) -> bool {
        self.drain.prune_finished();
        let Some(job) = &self.in_flight else {
            return false;
        };
        match job.rx.try_recv() {
            Ok(result) => {
                self.cached = Some(result);
                self.in_flight = None;
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.in_flight = None;
                false
            }
        }
    }
}

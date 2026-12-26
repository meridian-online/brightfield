//! Single-slot background worker running local reference-dataset matching off
//! the UI thread, with full cache-key invalidation, DuckDB query interruption,
//! and synchronous per-Protocol draining before writers open the database.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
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

impl ReferenceSampleSource {
    fn protocol_dir(&self) -> Option<&Path> {
        match self {
            Self::DuckDb { dir, .. } => Some(dir.as_path()),
            Self::Parquet { .. } => None,
        }
    }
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

struct InFlight {
    key: ReferenceMatchCacheKey,
    cancel: Arc<MatchCancelToken>,
    rx: Receiver<ReferenceMatchResult>,
    handle: Option<JoinHandle<()>>,
}

struct DrainingJob {
    dir: PathBuf,
    cancel: Arc<MatchCancelToken>,
    handle: JoinHandle<()>,
}

/// Manages one background reference-matching job and caches the latest answer
/// keyed by [`ReferenceMatchCacheKey`].
#[derive(Default)]
pub struct ReferenceMatchWorker {
    in_flight: Option<InFlight>,
    draining: Vec<DrainingJob>,
    cached: Option<ReferenceMatchResult>,
}

impl ReferenceMatchWorker {
    fn retire_in_flight(&mut self, mut job: InFlight) {
        job.cancel.cancel();
        if let (Some(dir), Some(handle)) = (job.key.source.protocol_dir(), job.handle.take()) {
            if !handle.is_finished() {
                self.draining.push(DrainingJob {
                    dir: dir.to_path_buf(),
                    cancel: job.cancel,
                    handle,
                });
            }
        }
    }

    fn prune_finished_draining(&mut self) {
        self.draining.retain(|j| !j.handle.is_finished());
    }

    /// Drop any cached result and cancel any running job (called on document
    /// swaps, Protocol runs, cache clears, and index refreshes).
    pub fn clear(&mut self) {
        if let Some(job) = self.in_flight.take() {
            self.retire_in_flight(job);
        }
        self.cached = None;
        self.prune_finished_draining();
    }

    /// Cancel any in-flight or retiring read-only matching query targeting
    /// `dir` (interrupting DuckDB immediately) and block until its thread
    /// exits and releases the `.duckdb` file handle.
    pub fn drain_dir(&mut self, dir: &Path) {
        let same_dir = |a: &Path, b: &Path| {
            a == b
                || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
                    (Ok(ca), Ok(cb)) => ca == cb,
                    _ => false,
                }
        };
        if self
            .in_flight
            .as_ref()
            .and_then(|j| j.key.source.protocol_dir())
            .is_some_and(|d| same_dir(d, dir))
        {
            if let Some(mut job) = self.in_flight.take() {
                job.cancel.cancel();
                if let Some(handle) = job.handle.take() {
                    let _ = handle.join();
                }
            }
        }
        if self
            .cached
            .as_ref()
            .and_then(|c| c.key.source.protocol_dir())
            .is_some_and(|d| same_dir(d, dir))
        {
            self.cached = None;
        }
        let mut remaining = Vec::new();
        for job in self.draining.drain(..) {
            if same_dir(&job.dir, dir) {
                job.cancel.cancel();
                let _ = job.handle.join();
            } else if !job.handle.is_finished() {
                remaining.push(job);
            }
        }
        self.draining = remaining;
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
        self.prune_finished_draining();
        if self.cached.as_ref().is_some_and(|c| c.key == req.key) {
            return;
        }
        if self.in_flight.as_ref().is_some_and(|j| j.key == req.key) {
            return;
        }
        if let Some(old) = self.in_flight.take() {
            self.retire_in_flight(old);
        }
        let cancel = Arc::new(MatchCancelToken::default());
        let worker_cancel = Arc::clone(&cancel);
        let key = req.key.clone();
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
                } => match_table_in_parquet(
                    parquet_path,
                    table_name,
                    &req.columns,
                    &req.index,
                    &worker_cancel,
                ),
            };
            if !worker_cancel.is_cancelled() {
                let _ = tx.send(ReferenceMatchResult {
                    key: req.key,
                    suggestions_by_column,
                });
                wake();
            }
        });
        self.in_flight = Some(InFlight {
            key,
            cancel,
            rx,
            handle: Some(handle),
        });
    }

    /// Poll for a completed background match, returning `true` when new results
    /// landed so the caller can repaint.
    pub fn poll(&mut self) -> bool {
        self.prune_finished_draining();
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

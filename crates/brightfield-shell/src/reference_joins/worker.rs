//! Single-slot background worker running local reference-dataset matching off
//! the UI thread, with full cache-key invalidation, DuckDB query interruption,
//! retry backoff on transient read failures, teardown thread joining, and
//! synchronous per-Protocol draining (including a cloneable drain handle for
//! [`crate::model_pane::ModelPane`]) before writers open the database.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use super::index::ReferenceIndex;
use super::match_engine::{
    match_table_in_db_stoppable, match_table_in_parquet, MatchCancelToken, ReferenceColumnInput,
    ReferenceSuggestion,
};

/// Cooldown before retrying the same cache key after a non-cancelled DuckDB
/// read failure (such as an external write lock or incompatible database file),
/// preventing thread thrashing on every UI frame.
const FAILED_RETRY_COOLDOWN: Duration = Duration::from_secs(5);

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

struct TrackedWorkerThread {
    /// `Some(dir)` for Protocol `.duckdb` scans, `None` for Parquet scans.
    dir: Option<PathBuf>,
    cancel: Arc<MatchCancelToken>,
    handle: JoinHandle<()>,
}

/// Cloneable drain handle handed to [`crate::model_pane::ModelPane`] so
/// background silver/discovery runs and full Model runs synchronously drain
/// any active read-only reference-join DuckDB scan on the same Protocol folder
/// before opening the `.duckdb` file for writing.
#[derive(Clone, Default)]
pub struct ReferenceMatchDrainHandle {
    active_threads: Arc<Mutex<Vec<TrackedWorkerThread>>>,
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => ca == cb,
            _ => false,
        }
}

impl ReferenceMatchDrainHandle {
    fn register(
        &self,
        dir: Option<PathBuf>,
        cancel: Arc<MatchCancelToken>,
        handle: JoinHandle<()>,
    ) {
        let mut guard = self
            .active_threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|r| !r.handle.is_finished());
        guard.push(TrackedWorkerThread {
            dir,
            cancel,
            handle,
        });
    }

    fn prune_finished(&self) {
        let mut guard = self
            .active_threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|r| !r.handle.is_finished());
    }

    /// Cancel and join active read-only reference scans targeting `dir`,
    /// closing their `.duckdb` read handles before a writer starts.
    pub fn drain_dir(&self, dir: &Path) {
        let matching: Vec<TrackedWorkerThread> = {
            let mut guard = self
                .active_threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut take = Vec::new();
            let mut keep = Vec::new();
            for worker in guard.drain(..) {
                if worker.dir.as_deref().is_some_and(|d| same_dir(d, dir)) {
                    worker.cancel.cancel();
                    take.push(worker);
                } else if !worker.handle.is_finished() {
                    keep.push(worker);
                }
            }
            *guard = keep;
            take
        };
        for worker in matching {
            worker.cancel.cancel();
            let _ = worker.handle.join();
        }
    }

    /// Cancel and join active reference scan threads (both DuckDB and Parquet)
    /// during window teardown so background DuckDB C++ work finishes before
    /// `MeridianApp` drops.
    fn stop_all(&self) {
        let workers: Vec<TrackedWorkerThread> = {
            let mut guard = self
                .active_threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.drain(..).collect()
        };
        for worker in &workers {
            worker.cancel.cancel();
        }
        for worker in workers {
            worker.cancel.cancel();
            let _ = worker.handle.join();
        }
    }
}

struct InFlight {
    key: ReferenceMatchCacheKey,
    cancel: Arc<MatchCancelToken>,
    rx: Receiver<Option<ReferenceMatchResult>>,
}

/// Manages one background reference-matching job and caches the latest answer
/// keyed by [`ReferenceMatchCacheKey`].
#[derive(Default)]
pub struct ReferenceMatchWorker {
    in_flight: Option<InFlight>,
    drain: ReferenceMatchDrainHandle,
    cached: Option<ReferenceMatchResult>,
    failed_backoff: Option<(ReferenceMatchCacheKey, Instant)>,
}

impl Drop for ReferenceMatchWorker {
    fn drop(&mut self) {
        self.stop_all();
    }
}

impl ReferenceMatchWorker {
    /// Cloneable drain handle for components (such as `ModelPane`) that write
    /// to a Protocol's DuckDB file outside `MeridianApp`.
    #[must_use]
    pub fn drain_handle(&self) -> ReferenceMatchDrainHandle {
        self.drain.clone()
    }

    /// Drop any cached result and cancel any running job (non-blocking, called
    /// on document swaps, Protocol runs, cache clears, and index refreshes).
    pub fn clear(&mut self) {
        if let Some(job) = self.in_flight.take() {
            job.cancel.cancel();
        }
        self.cached = None;
        self.failed_backoff = None;
        self.drain.prune_finished();
    }

    /// Cancel and synchronously join active worker threads on teardown.
    pub fn stop_all(&mut self) {
        if let Some(job) = self.in_flight.take() {
            job.cancel.cancel();
        }
        self.cached = None;
        self.failed_backoff = None;
        self.drain.stop_all();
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
        if self
            .failed_backoff
            .as_ref()
            .and_then(|(k, _)| match &k.source {
                ReferenceSampleSource::DuckDb { dir: d, .. } => Some(d.as_path()),
                ReferenceSampleSource::Parquet { .. } => None,
            })
            .is_some_and(|d| same_dir(d, dir))
        {
            self.failed_backoff = None;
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
    /// thread, cancelling any superseded job. Skips respawning during the
    /// per-key cooldown after a transient DuckDB `ATTACH` failure.
    pub fn ensure(&mut self, req: ReferenceMatchRequest, wake: impl Fn() + Send + 'static) {
        self.drain.prune_finished();
        if self.cached.as_ref().is_some_and(|c| c.key == req.key) {
            return;
        }
        if self.in_flight.as_ref().is_some_and(|j| j.key == req.key) {
            return;
        }
        if let Some((failed_key, retry_at)) = &self.failed_backoff {
            if *failed_key == req.key && Instant::now() < *retry_at {
                return;
            }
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
            if !worker_cancel.is_cancelled() {
                let outcome =
                    suggestions_by_column.map(|suggestions_by_column| ReferenceMatchResult {
                        key: req.key,
                        suggestions_by_column,
                    });
                let _ = tx.send(outcome);
                wake();
            }
        });
        self.drain.register(db_dir, Arc::clone(&cancel), handle);
        self.in_flight = Some(InFlight { key, cancel, rx });
    }

    /// Poll for a completed background match, returning `true` when the job
    /// settled (either caching suggestions or clearing `"Checking…"` with
    /// retry cooldown after a transient read failure).
    pub fn poll(&mut self) -> bool {
        self.drain.prune_finished();
        let Some(job) = &self.in_flight else {
            return false;
        };
        match job.rx.try_recv() {
            Ok(Some(result)) => {
                self.failed_backoff = None;
                self.cached = Some(result);
                self.in_flight = None;
                true
            }
            Ok(None) | Err(TryRecvError::Disconnected) => {
                let failed_key = job.key.clone();
                self.in_flight = None;
                self.failed_backoff = Some((failed_key, Instant::now() + FAILED_RETRY_COOLDOWN));
                true
            }
            Err(TryRecvError::Empty) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::reference_joins::index::load_bundled_index;

    #[test]
    fn failed_attach_wakes_ui_and_backs_off_without_thrashing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bad_db = dir.path().join("corrupt.duckdb");
        std::fs::write(&bad_db, b"not a valid duckdb database").unwrap();

        let key = ReferenceMatchCacheKey {
            source: ReferenceSampleSource::DuckDb {
                dir: dir.path().to_path_buf(),
                db_path: bad_db,
                table_name: "customers".to_string(),
            },
            columns_sig: vec![(
                "postcode".to_string(),
                Some("geography.address.postal_code".to_string()),
                "VARCHAR".to_string(),
            )],
            file_mtime: None,
            file_len: Some(27),
            index_generation: 0,
            cache_generation: 0,
        };
        let req = ReferenceMatchRequest {
            key: key.clone(),
            columns: vec![ReferenceColumnInput {
                column_name: "postcode".to_string(),
                finetype_label: Some("geography.address.postal_code".to_string()),
                storage_type: "VARCHAR".to_string(),
            }],
            index: Arc::new(load_bundled_index()),
        };

        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_bg = Arc::clone(&wakes);
        let mut worker = ReferenceMatchWorker::default();
        worker.ensure(req.clone(), move || {
            wakes_bg.fetch_add(1, Ordering::SeqCst);
        });
        assert!(worker.is_running_for(&key));

        let deadline = Instant::now() + Duration::from_secs(10);
        while !worker.poll() {
            assert!(Instant::now() < deadline, "failed attach did not settle");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert!(!worker.is_running_for(&key));
        assert!(worker.cached_for(&key).is_none());

        // Repeated frames within cooldown must not spawn another worker thread.
        for _ in 0..5 {
            let wakes_again = Arc::clone(&wakes);
            worker.ensure(req.clone(), move || {
                wakes_again.fetch_add(1, Ordering::SeqCst);
            });
            assert!(
                !worker.is_running_for(&key),
                "cooldown must prevent immediate thread respawn after ATTACH failure"
            );
        }
        worker.stop_all();
    }
}

//! Single-slot background worker running local reference-dataset matching off
//! the UI thread, with full cache-key invalidation and stale-request dropping.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::SystemTime;

use super::index::ReferenceIndex;
use super::match_engine::{
    match_table_in_db, match_table_in_parquet, ReferenceColumnInput, ReferenceSuggestion,
};

/// Where the worker reads the table's local column samples from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReferenceSampleSource {
    /// A table inside a local Protocol DuckDB database.
    DuckDb {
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

struct InFlight {
    key: ReferenceMatchCacheKey,
    cancel: Arc<AtomicBool>,
    rx: Receiver<ReferenceMatchResult>,
}

/// Manages one background reference-matching job and caches the latest answer
/// keyed by [`ReferenceMatchCacheKey`].
#[derive(Default)]
pub struct ReferenceMatchWorker {
    in_flight: Option<InFlight>,
    cached: Option<ReferenceMatchResult>,
}

impl ReferenceMatchWorker {
    /// Drop any cached result and cancel any running job (called on document
    /// swaps, Protocol runs, cache clears, and index refreshes).
    pub fn clear(&mut self) {
        if let Some(job) = self.in_flight.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
        self.cached = None;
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
        if self.cached.as_ref().is_some_and(|c| c.key == req.key) {
            return;
        }
        if self.in_flight.as_ref().is_some_and(|j| j.key == req.key) {
            return;
        }
        if let Some(old) = self.in_flight.take() {
            old.cancel.store(true, Ordering::SeqCst);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let key = req.key.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let suggestions_by_column = match &req.key.source {
                ReferenceSampleSource::DuckDb {
                    db_path,
                    table_name,
                } => match_table_in_db(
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
            if !worker_cancel.load(Ordering::SeqCst) {
                let _ = tx.send(ReferenceMatchResult {
                    key: req.key,
                    suggestions_by_column,
                });
                wake();
            }
        });
        self.in_flight = Some(InFlight { key, cancel, rx });
    }

    /// Poll for a completed background match, returning `true` when new results
    /// landed so the caller can repaint.
    pub fn poll(&mut self) -> bool {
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

impl Drop for ReferenceMatchWorker {
    fn drop(&mut self) {
        if let Some(job) = self.in_flight.take() {
            job.cancel.store(true, Ordering::SeqCst);
        }
    }
}

//! Disk-backed FIFO outbox for usage events waiting to reach PostHog.
//!
//! Each record lives at `<config_dir>/telemetry/queue/<uuid_v7>.json`, written
//! atomically via `.tmp` + rename so crashes leave no half-written events and
//! concurrent Brightfield processes never collide on filenames. Delivery
//! coordinates across processes with a non-blocking OS lock (`queue.lock`).
//! Unreadable files are quietly discarded, and the queue is bounded at
//! [`MAX_QUEUE_EVENTS`] (oldest evicted first).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Maximum number of events kept on disk while offline.
pub const MAX_QUEUE_EVENTS: usize = 500;

/// Directory name of the outbox inside `<config_dir>/telemetry/`.
pub const QUEUE_DIR_NAME: &str = "queue";

/// Lock file coordinating cross-process delivery of queued events.
const DRAIN_LOCK_FILE: &str = "queue.lock";

/// Serialised event waiting in the disk outbox.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueuedEvent {
    pub event: String,
    pub uuid: Uuid,
    pub distinct_id: String,
    /// Original occurrence time as RFC 3339 UTC.
    pub timestamp: String,
    #[serde(default)]
    pub options: BTreeMap<String, Value>,
    #[serde(default)]
    pub properties: BTreeMap<String, Value>,
}

/// Exclusive cross-process lease for draining `<telemetry_dir>/queue/`.
#[derive(Debug)]
pub struct DrainLease {
    _lock: File,
}

/// Bounded FIFO file-backed queue of [`QueuedEvent`] records keyed by UUID v7.
#[derive(Debug, Clone)]
pub struct DiskQueue {
    dir: PathBuf,
    max_events: usize,
}

impl DiskQueue {
    pub fn open(dir: PathBuf) -> io::Result<Self> {
        Self::open_with_cap(dir, MAX_QUEUE_EVENTS)
    }

    pub fn open_with_cap(dir: PathBuf, max_events: usize) -> io::Result<Self> {
        let queue = Self {
            dir,
            max_events: max_events.max(1),
        };
        queue.sweep_tmp();
        queue.evict_excess();
        Ok(queue)
    }

    /// Try to acquire the exclusive cross-process drain lock without blocking.
    /// Returns `None` while another Brightfield process is actively draining.
    pub fn try_lock_drain(&self) -> Option<DrainLease> {
        let parent = self.dir.parent().unwrap_or(&self.dir);
        create_private_dir(parent).ok()?;
        let lock_path = parent.join(DRAIN_LOCK_FILE);
        let file = open_lock_file(&lock_path).ok()?;
        file.try_lock().ok()?;
        Some(DrainLease { _lock: file })
    }

    pub fn len(&self) -> usize {
        self.list_ids().len()
    }

    pub fn is_empty(&self) -> bool {
        self.list_ids().is_empty()
    }

    /// Persist `event` under `<uuid>.json`, creating the queue directory on
    /// first write and evicting the oldest records if the cap is exceeded.
    pub fn push(&self, event: &QueuedEvent) -> io::Result<Uuid> {
        create_private_dir(&self.dir)?;
        let bytes =
            serde_json::to_vec(event).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let path = self.record_path(event.uuid);
        let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
        let write_res = (|| -> io::Result<()> {
            let mut file = open_private(&tmp)?;
            file.write_all(&bytes)?;
            file.flush()?;
            drop(file);
            fs::rename(&tmp, &path)
        })();
        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        self.evict_excess();
        Ok(event.uuid)
    }

    /// Read up to `max` oldest readable records in chronological (UUID v7)
    /// order without removing them. Corrupt records are removed quietly.
    pub fn peek_batch(&self, max: usize) -> Vec<QueuedEvent> {
        let ids = self.list_ids();
        let mut out = Vec::with_capacity(max.min(ids.len()));
        for id in ids {
            if out.len() >= max {
                break;
            }
            let path = self.record_path(id);
            match fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<QueuedEvent>(&bytes).ok())
            {
                Some(ev) => out.push(ev),
                None => {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        out
    }

    /// Remove delivered or terminally rejected records by UUID.
    pub fn remove(&self, ids: &[Uuid]) {
        for &id in ids {
            let _ = fs::remove_file(self.record_path(id));
        }
    }

    /// Delete every queued event and the queue directory itself.
    pub fn clear_all(&self) -> io::Result<()> {
        if self.dir.exists() {
            fs::remove_dir_all(&self.dir)?;
        }
        Ok(())
    }

    fn record_path(&self, id: Uuid) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn sweep_tmp(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let cutoff = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(300))
            .unwrap_or(std::time::UNIX_EPOCH);
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.contains(".tmp.") || path.extension().and_then(|e| e.to_str()) == Some("tmp") {
                let stale = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .is_some_and(|mtime| mtime < cutoff);
                if stale {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }

    fn list_ids(&self) -> Vec<Uuid> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_file() {
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                Some(id) => ids.push(id),
                None => {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        ids.sort_unstable();
        ids
    }

    fn evict_excess(&self) {
        let ids = self.list_ids();
        if ids.len() > self.max_events {
            let drop_count = ids.len() - self.max_events;
            for &id in &ids[..drop_count] {
                let _ = fs::remove_file(self.record_path(id));
            }
        }
    }
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn open_private(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn open_lock_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_event(name: &str) -> QueuedEvent {
        QueuedEvent {
            event: name.to_string(),
            uuid: Uuid::now_v7(),
            distinct_id: Uuid::new_v4().to_string(),
            timestamp: "2026-12-01T03:00:00.000Z".to_string(),
            options: BTreeMap::new(),
            properties: BTreeMap::new(),
        }
    }

    #[test]
    fn fifo_persistence_across_reopen_and_clear_all() {
        let dir = tempfile::tempdir().unwrap();
        let qdir = dir.path().join(QUEUE_DIR_NAME);
        let q = DiskQueue::open(qdir.clone()).unwrap();
        let e1 = sample_event("first");
        std::thread::sleep(std::time::Duration::from_millis(2));
        let e2 = sample_event("second");
        let id1 = q.push(&e1).unwrap();
        let id2 = q.push(&e2).unwrap();
        assert_eq!(q.len(), 2);

        let reopened = DiskQueue::open(qdir.clone()).unwrap();
        let batch = reopened.peek_batch(10);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].uuid, id1);
        assert_eq!(batch[0].event, "first");
        assert_eq!(batch[1].uuid, id2);
        assert_eq!(batch[1].event, "second");

        reopened.remove(&[id1]);
        assert_eq!(reopened.len(), 1);
        reopened.clear_all().unwrap();
        assert!(reopened.is_empty());
        assert!(!qdir.exists());
    }

    #[test]
    fn evicts_oldest_above_cap_and_skips_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let qdir = dir.path().join(QUEUE_DIR_NAME);
        let q = DiskQueue::open_with_cap(qdir.clone(), 3).unwrap();
        for i in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(2));
            q.push(&sample_event(&format!("ev_{i}"))).unwrap();
        }
        assert_eq!(q.len(), 3);
        let names: Vec<String> = q.peek_batch(10).into_iter().map(|e| e.event).collect();
        assert_eq!(names, vec!["ev_2", "ev_3", "ev_4"]);

        let corrupt_id = Uuid::nil();
        let corrupt_path = qdir.join(format!("{corrupt_id}.json"));
        fs::write(&corrupt_path, b"{corrupt").unwrap();
        let reopened = DiskQueue::open_with_cap(qdir.clone(), 10).unwrap();
        let names_after: Vec<String> = reopened
            .peek_batch(10)
            .into_iter()
            .map(|e| e.event)
            .collect();
        assert_eq!(names_after, vec!["ev_2", "ev_3", "ev_4"]);
        assert!(!corrupt_path.exists());
    }

    #[test]
    fn drain_lease_is_exclusive_across_handles() {
        let dir = tempfile::tempdir().unwrap();
        let qdir = dir.path().join(QUEUE_DIR_NAME);
        let q1 = DiskQueue::open(qdir.clone()).unwrap();
        let q2 = DiskQueue::open(qdir).unwrap();
        let lease = q1.try_lock_drain().expect("first lease");
        assert!(q2.try_lock_drain().is_none(), "second lease blocked");
        drop(lease);
        assert!(q2.try_lock_drain().is_some(), "released lease acquired");
    }
}

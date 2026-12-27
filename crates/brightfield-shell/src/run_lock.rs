//! One run of a Protocol folder at a time, across every Brightfield process on the machine.
//!
//! A run writes the Protocol's DuckDB database, and DuckDB refuses a second process that opens
//! it for writing. Within one window, the window's own latches keep a second run from starting;
//! they say nothing to another Brightfield process over the same folder, which is how two
//! processes opening one never-run shipped start came to run it at once.
//!
//! So a run holds an OS lock on `LOCK_FILE` in the Protocol's folder for as long as it lasts.
//! The lock and not the file is what says a run is under way: the file stays after the run, and
//! the system lets the lock go when its process ends, however it ends, so no crash leaves a
//! folder that cannot run. A sync service that copies the file copies no lock.
//!
//! The file sits under `build/.arcform/`, which arc's ignore list keeps out of git and the
//! window leaves out of a sample's copy.
//!
//! What it does not cover: `arc run` in a terminal takes no such lock, and neither does an `arc`
//! child that outlives a Brightfield process killed during its run. In a Protocol of the analyst's
//! own files, Reload data and the dropping of tables a model leaves out write the database without
//! it (`docs/opening-a-protocol.md`).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The file a run locks, in the folder arc keeps its own records in.
const LOCK_FILE: &str = "brightfield-run.lock";

/// The right to run the Protocol in one folder, or to remove its database, until it drops.
///
/// It holds no file when the folder could not carry one: no manifest in it, a folder that cannot
/// be written, or a file system with no locks. The run goes ahead then as it would without this
/// module, since refusing it would stop a run that nothing contends with.
#[must_use = "the folder is only this run's while the lock is held"]
pub struct RunLock {
    _file: Option<File>,
}

/// Where the lock file of the Protocol in `dir` is.
fn lock_path(dir: &Path) -> PathBuf {
    dir.join("build").join(".arcform").join(LOCK_FILE)
}

/// The lock file of the Protocol in `dir`, opened, and made when it is not there. `None` for a
/// folder that holds no Protocol, which is left as it is, and for one that cannot be written.
fn open(dir: &Path) -> Option<File> {
    if !dir.join(arc::spec::MANIFEST_FILENAME).is_file() {
        return None;
    }
    let path = lock_path(dir);
    std::fs::create_dir_all(path.parent()?).ok()?;
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .ok()
}

/// Take the lock of the Protocol in `dir` if no run holds it, without waiting: `None` while one
/// does, in this process or another.
pub fn try_take(dir: &Path) -> Option<RunLock> {
    let Some(file) = open(dir) else {
        return Some(RunLock { _file: None });
    };
    match file.try_lock() {
        Ok(()) => Some(RunLock { _file: Some(file) }),
        Err(TryLockError::WouldBlock) => None,
        Err(TryLockError::Error(e)) => Some(unlocked(dir, &e)),
    }
}

/// Take the lock of the Protocol in `dir`, waiting for the run that holds it to finish. For a
/// worker thread: a run can take minutes.
pub fn wait(dir: &Path) -> RunLock {
    if let Some(lock) = try_take(dir) {
        return lock;
    }
    eprintln!(
        "waiting for another run of {} to finish before running it",
        dir.display()
    );
    let Some(file) = open(dir) else {
        return RunLock { _file: None };
    };
    match file.lock() {
        Ok(()) => RunLock { _file: Some(file) },
        Err(e) => unlocked(dir, &e),
    }
}

/// [`wait`], returning `None` if `cancelled` is raised before the lock becomes
/// available.
pub(crate) fn wait_unless_cancelled(dir: &Path, cancelled: &AtomicBool) -> Option<RunLock> {
    let mut logged = false;
    loop {
        if cancelled.load(Ordering::Acquire) {
            return None;
        }
        if let Some(lock) = try_take(dir) {
            return Some(lock);
        }
        if !logged {
            eprintln!(
                "waiting for another run of {} to finish before running it",
                dir.display()
            );
            logged = true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Going ahead with no lock, on a file system that would not give one.
fn unlocked(dir: &Path, e: &std::io::Error) -> RunLock {
    eprintln!("could not lock {} for a run: {e}", dir.display());
    RunLock { _file: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Set on the child of `a_lock_another_process_holds_is_refused_until_that_process_ends`, to
    /// the folder it locks.
    const HOLDER_ENV: &str = "BRIGHTFIELD_TEST_RUN_LOCK_HOLDER";

    fn protocol() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a scratch folder");
        std::fs::write(dir.path().join("arcform.yaml"), "name: p\nsteps: []\n").unwrap();
        dir
    }

    /// The lock holds between processes, and a holder that is killed leaves the folder free.
    #[test]
    fn a_lock_another_process_holds_is_refused_until_that_process_ends() {
        if let Some(dir) = std::env::var_os(HOLDER_ENV) {
            let dir = PathBuf::from(dir);
            let _lock = try_take(&dir).expect("the child takes the lock");
            std::fs::write(dir.join("held"), "").unwrap();
            std::thread::sleep(Duration::from_secs(120));
            return;
        }
        let dir = protocol();
        let mut child = Command::new(std::env::current_exe().expect("this test binary's path"))
            .args([
                "--exact",
                "run_lock::tests::a_lock_another_process_holds_is_refused_until_that_process_ends",
            ])
            .env(HOLDER_ENV, dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the test binary starts");
        let deadline = Instant::now() + Duration::from_secs(60);
        while !dir.path().join("held").is_file() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let held = dir.path().join("held").is_file();
        let refused = try_take(dir.path()).is_none();
        child.kill().expect("the child is killed");
        child.wait().expect("the child is reaped");
        assert!(held, "the child never took the lock");
        assert!(refused, "the lock was given while another process held it");
        assert!(
            try_take(dir.path()).is_some(),
            "a killed holder left the folder locked"
        );
    }

    /// A folder that holds no Protocol is left as it is.
    #[test]
    fn a_folder_with_no_manifest_is_given_no_lock_file() {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let _lock = wait(dir.path());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

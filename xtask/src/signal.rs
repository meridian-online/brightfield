//! Signal handling and process-group teardown for `cargo xtask gate`.
//!
//! A pull-request gate run spawns the tree's `cargo xtask ci` in its own
//! process group (`process_group(0)`), so every child and grandchild (`cargo`,
//! `rustc`, `cargo-nextest`, C/C++ compilers) shares that group. While the run
//! is under way, [`StopGuard`] catches `SIGTERM`, `SIGINT`, `SIGHUP` and
//! `SIGQUIT` (unless the caller ignored the signal), so the gate signals the
//! whole group (first `SIGTERM`, then `SIGKILL` after a grace period if a
//! process in the group still lives) and reaps its child before cleaning up,
//! posting a failure status and releasing its lane. A [`GroupWatchdog`] in its
//! own process group holds the read end of a pipe whose write end the gate
//! holds, so an uncatchable `SIGKILL` to the gate or its process group closes
//! the pipe and stops the child's process group
//! (`sigkill_to_gate_process_group_stops_child_group`).
//!
//! `cargo xtask nightly` does not use this module: it runs under `launchd`
//! through two shell stages in `scripts/nightly/run.sh`, and keeping its child
//! in the inherited process group lets `launchd`'s own process-group teardown
//! stop the build tree when the job is unloaded.

use std::fmt;
use std::time::Duration;

/// How long to wait after sending `SIGTERM` to the child's process group
/// before escalating to `SIGKILL`. Gives `cargo`, compilers and `cargo-nextest`
/// time to tear down cleanly (including nextest's per-test child groups) while
/// bounding how long a stubborn process can hold the lane.
pub const STOP_GRACE: Duration = Duration::from_secs(5);

/// Which stop signal the gate received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopSignal {
    Term,
    Int,
    Hup,
    Quit,
}

impl fmt::Display for StopSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StopSignal::Term => f.write_str("SIGTERM"),
            StopSignal::Int => f.write_str("SIGINT"),
            StopSignal::Hup => f.write_str("SIGHUP"),
            StopSignal::Quit => f.write_str("SIGQUIT"),
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use super::StopSignal;

    /// The first stop signal received while a [`StopGuard`] is active, or `0`.
    static RECEIVED: AtomicI32 = AtomicI32::new(0);

    /// Serialises handler installation and restoration in-process (production
    /// runs one gate per process; tests in one binary do not clash).
    static GUARD_LOCK: Mutex<()> = Mutex::new(());

    extern "C" fn handle_stop_signal(sig: libc::c_int) {
        // Async-signal-safe: lock-free atomic CAS on a 32-bit integer.
        let _ = RECEIVED.compare_exchange(0, sig, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// Put `command` in a new process group led by its own PID (`pgid == pid`).
    pub fn isolate_process_group(command: &mut Command) {
        command.process_group(0);
    }

    /// The signals that used to reach both the gate and its child through a
    /// shared process group and can be caught: terminal hangup (`SIGHUP`),
    /// interrupt (`SIGINT`), quit (`SIGQUIT`) and termination (`SIGTERM`).
    const STOP_SIGNALS: [(libc::c_int, &str); 4] = [
        (libc::SIGTERM, "SIGTERM"),
        (libc::SIGINT, "SIGINT"),
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGQUIT, "SIGQUIT"),
    ];

    /// Installed handlers for the subset of [`STOP_SIGNALS`] that were not
    /// already ignored (`SIG_IGN`) by the caller, recording caught signals in
    /// [`RECEIVED`] and restoring those prior dispositions on drop.
    pub struct StopGuard {
        _lock: MutexGuard<'static, ()>,
        installed: Vec<(libc::c_int, libc::sigaction)>,
    }

    impl StopGuard {
        pub fn install() -> Result<Self, String> {
            let lock = GUARD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            RECEIVED.store(0, Ordering::SeqCst);

            // SAFETY: `sigaction` is a C struct that is valid when zeroed and
            // populated with `sigemptyset` and our async-signal-safe `extern "C"`
            // handler function pointer.
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            action.sa_sigaction = handle_stop_signal as *const () as usize;
            action.sa_flags = 0;
            // SAFETY: `action.sa_mask` is a valid aligned `sigset_t`.
            unsafe {
                libc::sigemptyset(&mut action.sa_mask);
            }

            let mut installed = Vec::with_capacity(STOP_SIGNALS.len());

            for &(sig, name) in &STOP_SIGNALS {
                // Read the current disposition first so signals the caller
                // deliberately ignored (such as `SIGHUP` under `nohup`) stay
                // ignored.
                // SAFETY: `current` is an out-parameter populated by `sigaction`.
                let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
                if unsafe { libc::sigaction(sig, std::ptr::null(), &mut current) } != 0 {
                    let err = std::io::Error::last_os_error();
                    restore(&installed);
                    return Err(format!("could not read {name} disposition: {err}"));
                }
                if current.sa_sigaction == libc::SIG_IGN {
                    continue;
                }

                // SAFETY: `prev` is an out-parameter populated by `sigaction`.
                let mut prev: libc::sigaction = unsafe { std::mem::zeroed() };
                if unsafe { libc::sigaction(sig, &action, &mut prev) } != 0 {
                    let err = std::io::Error::last_os_error();
                    restore(&installed);
                    return Err(format!("could not install {name} handler: {err}"));
                }
                installed.push((sig, prev));
            }

            Ok(Self {
                _lock: lock,
                installed,
            })
        }
    }

    fn restore(installed: &[(libc::c_int, libc::sigaction)]) {
        for &(sig, ref prev) in installed {
            // SAFETY: `prev` was obtained from `sigaction` in `install` and
            // restores the disposition active beforehand.
            unsafe {
                libc::sigaction(sig, prev, std::ptr::null_mut());
            }
        }
    }

    impl Drop for StopGuard {
        fn drop(&mut self) {
            restore(&self.installed);
            RECEIVED.store(0, Ordering::SeqCst);
        }
    }

    /// The stop signal caught since [`StopGuard::install`], if any.
    pub fn received() -> Option<StopSignal> {
        match RECEIVED.load(Ordering::SeqCst) {
            libc::SIGTERM => Some(StopSignal::Term),
            libc::SIGINT => Some(StopSignal::Int),
            libc::SIGHUP => Some(StopSignal::Hup),
            libc::SIGQUIT => Some(StopSignal::Quit),
            _ => None,
        }
    }

    /// Send `sig` to every process in process group `pgid`. Returns `false` if
    /// `pgid` is non-positive or no process exists in the group (`ESRCH`).
    fn signal_group(pgid: u32, sig: libc::c_int) -> bool {
        let Ok(pgid) = libc::pid_t::try_from(pgid) else {
            return false;
        };
        if pgid <= 0 {
            // Guard against `kill(0, ...)` (own process group) or `kill(-1, ...)`
            // (all user processes).
            return false;
        }
        // SAFETY: `pgid > 0`, so `-pgid < 0` addresses process group `pgid`.
        if unsafe { libc::kill(-pgid, sig) } == 0 {
            return true;
        }
        let err = std::io::Error::last_os_error().raw_os_error();
        err != Some(libc::ESRCH)
    }

    /// True while at least one process (including a zombie) exists in process
    /// group `pgid`, checked with `kill(-pgid, 0)`.
    pub fn group_alive(pgid: u32) -> bool {
        let Ok(pgid) = libc::pid_t::try_from(pgid) else {
            return false;
        };
        if pgid <= 0 {
            return false;
        }
        // SAFETY: `pgid > 0`, so `-pgid < 0` addresses process group `pgid`
        // with signal 0 (existence check only).
        if unsafe { libc::kill(-pgid, 0) } == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    /// Stop the process group `pgid` and reap `child` (if not already reaped):
    /// send `SIGTERM` to `-pgid`, wait up to `grace` for `child` to be reaped
    /// and the group to vanish (`terminate_group_stops_child_and_grandchild_on_sigterm`),
    /// then escalate to `SIGKILL` on `-pgid` if a process in the group still
    /// lives (`terminate_group_escalates_to_sigkill_when_sigterm_is_ignored`).
    pub fn terminate_group(mut child: Option<&mut Child>, pgid: u32, grace: Duration) {
        let _ = signal_group(pgid, libc::SIGTERM);
        let deadline = Instant::now() + grace;
        let mut reaped = child.is_none();
        loop {
            if !reaped {
                if let Some(c) = &mut child {
                    if matches!(c.try_wait(), Ok(Some(_)) | Err(_)) {
                        reaped = true;
                    }
                }
            }
            if reaped && !group_alive(pgid) {
                return;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        let _ = signal_group(pgid, libc::SIGKILL);
        if !reaped {
            if let Some(c) = child {
                let _ = c.wait();
            }
        }
        // Wait briefly for the kernel to finish tearing down reparented
        // grandchildren so no process in the group outlives this call.
        let kill_deadline = Instant::now() + Duration::from_secs(2);
        while group_alive(pgid) && Instant::now() < kill_deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    /// A lightweight watchdog in its own process group that watches the read
    /// end of a pipe whose write end the gate holds
    /// (`sigkill_to_gate_process_group_stops_child_group`). If the gate (or its
    /// whole process group) is killed with uncatchable `SIGKILL`, the kernel
    /// closes the write end with EOF and the watchdog tears down `-pgid`
    /// (`SIGTERM`, grace period, then `SIGKILL`). On normal exit or caught-signal
    /// stop, [`GroupWatchdog::dismiss`] writes `"ok\n"`, closes the pipe and
    /// reaps the watchdog cleanly.
    pub struct GroupWatchdog {
        child: Child,
        writer: Option<std::io::PipeWriter>,
    }

    impl GroupWatchdog {
        pub fn spawn(pgid: u32, grace: Duration) -> Option<Self> {
            use std::process::Stdio;
            if libc::pid_t::try_from(pgid).is_err() || pgid == 0 {
                return None;
            }
            let (reader, writer) = std::io::pipe().ok()?;
            let ticks = (grace.as_millis() / 250).max(1);
            let mut cmd = Command::new("/bin/sh");
            cmd.args([
                "-c",
                "if read -r _ok; then exit 0; fi\n\
                 kill -TERM -\"$1\" 2>/dev/null || exit 0\n\
                 i=0\n\
                 while [ \"$i\" -lt \"$2\" ] && kill -0 -\"$1\" 2>/dev/null; do\n\
                   sleep 0.25\n\
                   i=$((i + 1))\n\
                 done\n\
                 kill -KILL -\"$1\" 2>/dev/null || true",
                "--",
                &pgid.to_string(),
                &ticks.to_string(),
            ])
            .stdin(Stdio::from(reader))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
            isolate_process_group(&mut cmd);
            let child = cmd.spawn().ok()?;
            Some(Self {
                child,
                writer: Some(writer),
            })
        }

        pub fn dismiss(mut self) {
            use std::io::Write;
            if let Some(mut writer) = self.writer.take() {
                let _ = writer.write_all(b"ok\n");
            }
            let _ = self.child.wait();
        }
    }

    impl Drop for GroupWatchdog {
        fn drop(&mut self) {
            use std::io::Write;
            if let Some(mut writer) = self.writer.take() {
                let _ = writer.write_all(b"ok\n");
                drop(writer);
                let _ = self.child.wait();
            }
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use std::process::{Child, Command};
    use std::time::Duration;

    use super::StopSignal;

    pub fn isolate_process_group(_command: &mut Command) {}

    pub struct StopGuard;

    impl StopGuard {
        pub fn install() -> Result<Self, String> {
            Ok(Self)
        }
    }

    pub fn received() -> Option<StopSignal> {
        None
    }

    pub fn terminate_group(child: Option<&mut Child>, _pgid: u32, _grace: Duration) {
        if let Some(child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub struct GroupWatchdog;

    impl GroupWatchdog {
        pub fn spawn(_pgid: u32, _grace: Duration) -> Option<Self> {
            Some(Self)
        }

        pub fn dismiss(self) {}
    }
}

pub use imp::{isolate_process_group, received, terminate_group, GroupWatchdog, StopGuard};

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("xtask-signal-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_for_file(path: &std::path::Path) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(text) = fs::read_to_string(path) {
                if text.ends_with('\n') {
                    return text;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {}", path.display());
    }

    #[test]
    fn terminate_group_stops_child_and_grandchild_on_sigterm() {
        let dir = scratch("term");
        let ready = dir.join("ready");
        let mut command = Command::new("sh");
        command
            .args([
                "-c",
                &format!(
                    "sleep 60 & child=$!; printf '%s %s\\n' \"$$\" \"$child\" > '{}'; wait",
                    ready.display()
                ),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        isolate_process_group(&mut command);

        let mut child = command.spawn().unwrap();
        let pgid = child.id();
        let text = wait_for_file(&ready);
        let pids: Vec<u32> = text
            .split_whitespace()
            .map(|p| p.parse().unwrap())
            .collect();
        assert_eq!(pids[0], pgid, "child leads its own process group");
        assert!(imp::group_alive(pgid), "group is alive before termination");

        terminate_group(Some(&mut child), pgid, Duration::from_secs(2));
        assert!(
            !imp::group_alive(pgid),
            "no process remains in group {pgid} after SIGTERM"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn terminate_group_escalates_to_sigkill_when_sigterm_is_ignored() {
        let dir = scratch("kill");
        let ready = dir.join("ready");
        let mut command = Command::new("sh");
        command
            .args([
                "-c",
                &format!(
                    "trap '' TERM; (trap '' TERM; sleep 60) & child=$!; printf '%s %s\\n' \"$$\" \"$child\" > '{}'; sleep 60",
                    ready.display()
                ),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        isolate_process_group(&mut command);

        let mut child = command.spawn().unwrap();
        let pgid = child.id();
        let _ = wait_for_file(&ready);
        assert!(imp::group_alive(pgid), "group is alive before termination");

        let started = Instant::now();
        terminate_group(Some(&mut child), pgid, Duration::from_millis(200));
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(180),
            "SIGTERM was ignored and waited for the grace period before SIGKILL (took {elapsed:?})"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "SIGKILL escalation finished promptly (took {elapsed:?})"
        );
        assert!(
            !imp::group_alive(pgid),
            "no process remains in group {pgid} after SIGKILL escalation"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}

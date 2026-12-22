//! What the pull-request gate and the nightly gate share: the lock a lane is
//! held by, a run's scratch directory and worktree, and the isolated
//! environment the tree's `cargo xtask ci` runs under, with its output teed to
//! a log.

use std::fs::{self, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::gate::{output_within, CALL_TIMEOUT};
use crate::signal::{self, GroupWatchdog, StopGuard, StopSignal, STOP_GRACE};
use crate::steps::{self, Ctx};

/// A run's temporary directory, and its worktree when it made one, removed
/// when dropped.
pub struct Scratch {
    /// The checkout the worktree was made from.
    pub root: PathBuf,
    /// The run's fresh HOME and TMPDIR, in the system's temporary directory.
    pub dir: PathBuf,
    /// The run's own worktree, from [`tree_beside_target`]. The nightly runs
    /// in the tree it was started from and has none, since that tree is not
    /// the run's to remove.
    pub tree: Option<PathBuf>,
}

/// Where a run's worktree goes: under its lane's directory, beside the lane's
/// persistent `target`, as a checkout's tree sits beside its own `target` in
/// CI. A test that spells a scratch file relative to its working directory
/// then climbs a few levels to the lane's directory, as it climbs two in CI,
/// rather than to `/`; a climb to `/` reaches the same file from anywhere
/// shallower, which `status_rail`'s relative-watch test refuses.
pub fn tree_beside_target(lane_dir: &Path, run: &str) -> PathBuf {
    lane_dir.join("trees").join(run)
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        let Some(tree) = &self.tree else {
            return;
        };
        if tree.exists() {
            let _ = Command::new("git")
                .arg("-C")
                .arg(&self.root)
                .args(["worktree", "remove", "--force"])
                .arg(tree)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = fs::remove_dir_all(tree);
        let _ = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["worktree", "prune"])
            .status();
    }
}

/// The variable that names, or turns off, the store the vendored
/// `libduckdb-sys` keeps finished DuckDB builds in: `SETTING` in
/// `vendor/libduckdb-sys/bundled_cache.rs`.
pub const DUCKDB_STORE_SETTING: &str = "BRIGHTFIELD_DUCKDB_BUILD_CACHE";

/// True for a variable the gate's run must not inherit: one that points the
/// run back into the real HOME, or picks the toolchain over the tree's own
/// file, or changes what is built (build, per-target and profile settings, and
/// the C and C++ compilers and flags the `cc` builds read, since a
/// `DUCKDB_VERSION` define in a `CXXFLAGS` here would replace the version
/// DuckDB's bundled build gives itself), or belongs to the outer nightly
/// launcher (`BRIGHTFIELD_NIGHTLY_*`), so the verdict is CI's.
/// `CARGO_BUILD_JOBS` stays, since it caps the machine's build slots and
/// changes no output, and `CARGO_TARGET_DIR` is the gate's own.
pub fn removed_from_child(key: &str) -> bool {
    matches!(
        key,
        "RUSTUP_TOOLCHAIN"
            | "CARGO"
            | "XDG_CONFIG_HOME"
            | "XDG_CACHE_HOME"
            | "XDG_DATA_HOME"
            | "XDG_STATE_HOME"
            | "RUNNER_TEMP"
            | "RUSTFLAGS"
            | "RUSTDOCFLAGS"
            | "CARGO_ENCODED_RUSTFLAGS"
            | "CARGO_ENCODED_RUSTDOCFLAGS"
            | "RUSTC_WRAPPER"
            | "RUSTC_WORKSPACE_WRAPPER"
            | "MACOSX_DEPLOYMENT_TARGET"
    ) || is_compiler_variable(key)
        || (key.starts_with("CARGO_BUILD_") && key != "CARGO_BUILD_JOBS")
        || (key.starts_with("CARGO_TARGET_") && key != "CARGO_TARGET_DIR")
        || key.starts_with("CARGO_PROFILE_")
        || key.starts_with("BRIGHTFIELD_NIGHTLY_")
}

/// The C and C++ compiler and flag variables the `cc` crate reads, in each
/// form it reads them: plain, `HOST_` or `TARGET_` prefixed, and suffixed with
/// a target triple (`CXXFLAGS_aarch64_apple_darwin`, `CC_aarch64-apple-darwin`).
fn is_compiler_variable(key: &str) -> bool {
    const BASES: [&str; 7] = [
        "CC", "CXX", "CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS", "AR",
    ];
    let bare = key
        .strip_prefix("HOST_")
        .or_else(|| key.strip_prefix("TARGET_"))
        .unwrap_or(key);
    BASES.iter().any(|base| {
        bare.strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || (bare == key && rest.starts_with('_')))
    })
}

/// Why the isolated run could not be set up.
#[derive(Debug)]
pub enum Unready {
    /// The run's fresh HOME or TMPDIR could not be made.
    Scratch(String),
    /// The DuckDB CLI the tree pins could not be found or fetched.
    DuckDb(String),
    /// The real `open-analytics` checkout could not be found.
    OpenAnalytics(String),
}

/// The tree's `cargo xtask ci`, unstarted, under the gate's isolated
/// environment: a fresh HOME and TMPDIR under `scratch_dir`, the real cargo
/// and rustup homes under `home`, the lane's persistent `target` under
/// `lane_dir`, the DuckDB CLI the tree pins, a copy of which is kept under
/// `lane_dir` too, so a gate whose branch moves the pin never replaces the
/// binary the other lane's run is testing with, and none of the variables
/// `removed_from_child` names, and incremental compilation off. With `open_analytics`, the real
/// `open-analytics` checkout found from `invoking` too, for the nightly's
/// report on it; without, the run gets no checkout, so a pull request's gate
/// cannot come to depend on another repository's main.
/// The caller adds the run's own arguments.
pub fn isolated_ci(
    invoking: &Path,
    tree: &Path,
    home: &Path,
    lane_dir: &Path,
    scratch_dir: &Path,
    open_analytics: bool,
) -> Result<Command, Unready> {
    let (child_home, child_tmp) = (scratch_dir.join("home"), scratch_dir.join("tmp"));
    for dir in [&child_home, &child_tmp] {
        fs::create_dir_all(dir)
            .map_err(|e| Unready::Scratch(format!("cannot create {}: {e}", dir.display())))?;
    }
    let invoking = Ctx {
        root: invoking.to_path_buf(),
        cargo: "cargo".into(),
        log: None,
        whole_suite: false,
    };
    let host = steps::host_triple().map_err(Unready::DuckDb)?;
    let candidate = steps::engine_path(&invoking.root, std::env::var_os("ARC_DUCKDB_BIN"));
    let engine = engine_for_tree(
        &tree.join("scripts/fetch-duckdb-cli.sh"),
        &host,
        &candidate,
        &lane_dir.join("duckdb-cli"),
    )
    .map_err(Unready::DuckDb)?;
    let open_analytics = if open_analytics {
        let dir = steps::open_analytics(&invoking)
            .and_then(|dir| {
                fs::canonicalize(&dir).map_err(|e| format!("cannot resolve {}: {e}", dir.display()))
            })
            .map_err(Unready::OpenAnalytics)?;
        Some(dir)
    } else {
        None
    };
    let real = |var: &str, under_home: &str| {
        std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map_or_else(|| home.join(under_home), PathBuf::from)
    };
    let tree_ctx = Ctx {
        root: tree.to_path_buf(),
        cargo: "cargo".into(),
        log: None,
        whole_suite: false,
    };
    let mut command = tree_ctx.command("cargo");
    command
        .arg("xtask")
        .arg("ci")
        .env("HOME", &child_home)
        .env("TMPDIR", &child_tmp)
        .env("CARGO_HOME", real("CARGO_HOME", ".cargo"))
        .env("RUSTUP_HOME", real("RUSTUP_HOME", ".rustup"))
        .env("CARGO_TARGET_DIR", lane_dir.join("target"))
        // With it on, each rebuild of a crate leaves its last build's object
        // files behind in `deps`; the tree's crates rebuild in every run
        // anyway, from a new checkout, so it saves no time. See `prune`.
        .env("CARGO_INCREMENTAL", "0")
        // The vendored libduckdb-sys links a DuckDB build some checkout on
        // this machine compiled, when its store holds one for the same
        // recipe. A run's verdict rests on what its own tree builds, so it
        // compiles its own (docs/shared-duckdb-build.md).
        .env(DUCKDB_STORE_SETTING, "off")
        .env("ARC_DUCKDB_BIN", &engine);
    match &open_analytics {
        Some(dir) => command.env("OPEN_ANALYTICS_DIR", dir),
        None => command.env_remove("OPEN_ANALYTICS_DIR"),
    };
    for (key, _) in std::env::vars_os() {
        if removed_from_child(&key.to_string_lossy()) {
            command.env_remove(&key);
        }
    }
    // Last, once nothing above can refuse the run, so a caller that retries
    // (the nightly, without open-analytics) sets the times once; and before
    // anything builds into the lane's target, so its DuckDB build is reused
    // when the tree's vendored libduckdb-sys is the one it was made from.
    match crate::duckdb_times::settle(tree, lane_dir) {
        Ok(settled) => eprintln!("cargo xtask: {}", settled.line()),
        Err(e) => eprintln!(
            "cargo xtask: could not set the times of {}, so the run may compile DuckDB: {e}",
            crate::duckdb_times::VENDORED
        ),
    }
    Ok(command)
}

/// How [`run_teed_isolated`] ended: either the child exited on its own, or
/// this process caught a stop signal (`SIGTERM`, `SIGINT`, `SIGHUP` or
/// `SIGQUIT`) and stopped the child's process group.
#[derive(Debug)]
pub enum RunOutcome {
    Exited(ExitStatus),
    Stopped(StopSignal),
}

/// Ensures a spawned child's process group is stopped and reaped if the wait
/// loop unwinds or is asked to stop, and holds a [`GroupWatchdog`] so an
/// uncatchable `SIGKILL` to the gate also stops `-pgid`.
struct GroupGuard {
    child: Option<Child>,
    pgid: u32,
    grace: Duration,
    stopped: bool,
    watchdog: Option<GroupWatchdog>,
}

impl GroupGuard {
    fn new(child: Child, grace: Duration) -> Self {
        let pgid = child.id();
        let watchdog = GroupWatchdog::spawn(pgid, grace);
        Self {
            child: Some(child),
            pgid,
            grace,
            stopped: false,
            watchdog,
        }
    }

    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        let status = child.try_wait()?;
        if status.is_some() {
            self.child = None;
        }
        Ok(status)
    }

    fn disarm(&mut self) {
        self.stopped = true;
        if let Some(watchdog) = self.watchdog.take() {
            watchdog.dismiss();
        }
    }

    fn stop_now(&mut self) {
        if !self.stopped {
            self.stopped = true;
            let mut child = self.child.take();
            signal::terminate_group(child.as_mut(), self.pgid, self.grace);
        }
        if let Some(watchdog) = self.watchdog.take() {
            watchdog.dismiss();
        }
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        self.stop_now();
    }
}

/// How long to wait for the tee thread to drain after stopping the child
/// process group, so a rogue descendant outside `-pgid` holding the pipe open
/// cannot block the gate from posting its failure status and exiting.
const STOP_TEE_DRAIN: Duration = Duration::from_secs(1);

fn join_tee_bounded(tee: std::thread::JoinHandle<()>, done: &AtomicBool, budget: Duration) {
    let deadline = Instant::now() + budget;
    while !done.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if done.load(Ordering::Acquire) {
        let _ = tee.join();
    }
}

/// Run `command` in the inherited process group with its output and errors
/// copied to the terminal and to `log`, and return how it exited. `first`
/// heads the log, a line the caller has already said on the terminal, such as
/// how many cores the run takes. Used by `cargo xtask nightly`, which runs
/// under `launchd` so `launchd`'s own job-level process-group teardown still
/// reaches the child's builds.
pub fn run_teed(mut command: Command, log: &Path, first: &str) -> Result<ExitStatus, String> {
    let mut file =
        fs::File::create(log).map_err(|e| format!("cannot create {}: {e}", log.display()))?;
    writeln!(file, "{first}").map_err(|e| format!("cannot write {}: {e}", log.display()))?;
    let (mut reader, writer) = std::io::pipe().map_err(|e| format!("cannot make a pipe: {e}"))?;
    let writer_copy = writer
        .try_clone()
        .map_err(|e| format!("cannot make a pipe: {e}"))?;
    command
        .stdin(Stdio::null())
        .stdout(writer_copy)
        .stderr(writer);
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start the tree's `cargo xtask ci`: {e}"))?;
    // The command holds the pipe's write ends; drop it so the read ends.
    drop(command);
    let mut terminal = std::io::stderr();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                let _ = terminal.write_all(&buffer[..n]);
                let _ = file.write_all(&buffer[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    child
        .wait()
        .map_err(|e| format!("lost the tree's `cargo xtask ci`: {e}"))
}

/// Run `command` in its own process group with its output and errors copied to
/// the terminal and to `log`, and return how it ended. `first` heads the log,
/// a line the caller has already said on the terminal, such as how many cores
/// the run takes. While the child runs, `SIGTERM`, `SIGINT`, `SIGHUP` and
/// `SIGQUIT` (unless ignored by the caller) stop the child's process group
/// before returning [`RunOutcome::Stopped`].
pub fn run_teed_isolated(
    mut command: Command,
    log: &Path,
    first: &str,
) -> Result<RunOutcome, String> {
    let mut file =
        fs::File::create(log).map_err(|e| format!("cannot create {}: {e}", log.display()))?;
    writeln!(file, "{first}").map_err(|e| format!("cannot write {}: {e}", log.display()))?;
    let (mut reader, writer) = std::io::pipe().map_err(|e| format!("cannot make a pipe: {e}"))?;
    let writer_copy = writer
        .try_clone()
        .map_err(|e| format!("cannot make a pipe: {e}"))?;
    command
        .stdin(Stdio::null())
        .stdout(writer_copy)
        .stderr(writer);
    signal::isolate_process_group(&mut command);

    let _signals = StopGuard::install()?;
    if let Some(sig) = signal::received() {
        return Ok(RunOutcome::Stopped(sig));
    }

    let child = command
        .spawn()
        .map_err(|e| format!("could not start the tree's `cargo xtask ci`: {e}"))?;
    // The command holds the pipe's write ends; drop it so the read ends once
    // the child and its descendants close them.
    drop(command);
    let mut guard = GroupGuard::new(child, STOP_GRACE);

    // Copy the pipe on its own thread so the main thread stays responsive to
    // stop signals even while the child is silent.
    let tee_done = Arc::new(AtomicBool::new(false));
    let tee_flag = Arc::clone(&tee_done);
    let tee = std::thread::spawn(move || {
        let mut terminal = std::io::stderr();
        let mut buffer = [0u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    let _ = terminal.write_all(&buffer[..n]);
                    let _ = file.write_all(&buffer[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        tee_flag.store(true, Ordering::Release);
    });

    let outcome = loop {
        if let Some(sig) = signal::received() {
            guard.stop_now();
            join_tee_bounded(tee, &tee_done, STOP_TEE_DRAIN);
            return Ok(RunOutcome::Stopped(sig));
        }
        match guard.try_wait() {
            Ok(Some(status)) => {
                // Wait for the tee thread to drain while still honouring stop
                // signals in case a stray descendant holds the pipe open.
                while !tee_done.load(Ordering::Acquire) {
                    if let Some(sig) = signal::received() {
                        guard.stop_now();
                        join_tee_bounded(tee, &tee_done, STOP_TEE_DRAIN);
                        return Ok(RunOutcome::Stopped(sig));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                guard.disarm();
                break RunOutcome::Exited(status);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                guard.stop_now();
                join_tee_bounded(tee, &tee_done, STOP_TEE_DRAIN);
                return Err(format!("lost the tree's `cargo xtask ci`: {e}"));
            }
        }
    };
    let _ = tee.join();
    Ok(outcome)
}

/// How long the tree's script may take to download the DuckDB CLI.
const FETCH_TIMEOUT: Duration = Duration::from_secs(600);

/// The DuckDB CLI the tree pins, judged by the tree's own
/// `fetch-duckdb-cli.sh`, since the tree's `cargo xtask ci` checks the engine
/// it is handed with that script and a pull request may move the pin. The
/// invoking checkout's engine (`candidate`) is used when the tree's script
/// accepts it; then the gate's own copy in `cache`; otherwise the tree's
/// script fetches its pinned release into `cache`, checking its hashes.
fn engine_for_tree(
    script: &Path,
    host: &str,
    candidate: &Path,
    cache: &Path,
) -> Result<PathBuf, String> {
    let accepts = |dir: &Path| {
        output_within(
            script,
            &["--check", host, &dir.to_string_lossy()],
            CALL_TIMEOUT,
        )
        .is_ok()
    };
    if candidate.file_name().is_some_and(|name| name == "duckdb") {
        if let Some(dir) = candidate.parent() {
            if accepts(dir) {
                return Ok(candidate.to_path_buf());
            }
        }
    }
    if accepts(cache) {
        return Ok(cache.join("duckdb"));
    }
    fs::create_dir_all(cache).map_err(|e| format!("cannot create {}: {e}", cache.display()))?;
    output_within(script, &[host, &cache.to_string_lossy()], FETCH_TIMEOUT)
        .map_err(|e| format!("could not fetch the DuckDB CLI the branch pins: {e}"))?;
    if accepts(cache) {
        Ok(cache.join("duckdb"))
    } else {
        Err(format!(
            "the DuckDB CLI fetched into {} is not the one the branch pins",
            cache.display()
        ))
    }
}

/// Held while a gate builds: an OS advisory lock on a file, `gate.lock` in a
/// lane's directory or `backstop.lock` in the gate's. The OS drops it when the
/// holder exits, however it exits, so a crashed gate never blocks the next one.
/// The holder writes its pid and what it is running into the file, which is
/// information only: a waiting gate reads it to say who it waits for.
#[derive(Debug)]
pub struct Lock {
    _file: fs::File,
}

impl Lock {
    /// Take `gate.lock` in `dir`, waiting as `acquire_file` does: the tests'
    /// way to hold a lane's or the old one-lane gate's lock.
    #[cfg(test)]
    pub fn acquire(dir: &Path, poll: Duration, say: impl Fn(&str)) -> Result<Lock, String> {
        Lock::acquire_by(&dir.join("gate.lock"), poll, "a gate", say)
    }

    /// Take the lock on the file at `path`, polling every `poll` while another
    /// holds it and saying once who does, and record `what` as its holder.
    pub fn acquire_file(
        path: &Path,
        poll: Duration,
        what: &str,
        say: impl Fn(&str),
    ) -> Result<Lock, String> {
        Lock::acquire_by(path, poll, what, say)
    }

    /// Take the lock on the file at `path` if nobody holds it, recording
    /// `what` as its holder; `None` when another holds it.
    pub fn try_take(path: &Path, what: &str) -> Result<Option<Lock>, String> {
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => {
                return Err(format!("cannot lock {}: {e}", path.display()));
            }
        }
        file.set_len(0)
            .and_then(|()| write!(file, "{} {what}", std::process::id()))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        Ok(Some(Lock { _file: file }))
    }

    /// Who holds the lock at `path`, from what its holder wrote: "another
    /// gate", with its pid and what it runs when the file says.
    pub fn holder(path: &Path) -> String {
        let text = fs::read_to_string(path).unwrap_or_default();
        let text = text.trim();
        let (pid, what) = text.split_once(' ').unwrap_or((text, ""));
        match (pid.parse::<u32>().ok(), what.trim()) {
            (None, _) => "another gate".to_owned(),
            (Some(pid), "") => format!("another gate (pid {pid})"),
            (Some(pid), what) => format!("{what} (pid {pid})"),
        }
    }

    fn acquire_by(
        path: &Path,
        poll: Duration,
        what: &str,
        say: impl Fn(&str),
    ) -> Result<Lock, String> {
        let mut said = false;
        loop {
            if let Some(lock) = Lock::try_take(path, what)? {
                return Ok(lock);
            }
            if !said {
                said = true;
                say(&format!("{} holds the lock; waiting", Lock::holder(path)));
            }
            std::thread::sleep(poll);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn the_log_starts_with_the_callers_line_then_the_runs_output() {
        let dir = scratch("teed");
        let log = dir.join("run.log");
        let mut command = Command::new("sh");
        command.args(["-c", "echo from the run"]);
        let status = run_teed(command, &log, "running at 18 cargo jobs and test threads").unwrap();
        assert!(status.success());
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            "running at 18 cargo jobs and test threads\nfrom the run\n"
        );
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gate-lock-{tag}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_second_gate_waits_until_the_first_lock_is_dropped() {
        let dir = scratch("wait");
        let first = Lock::acquire(&dir, Duration::from_millis(50), |_| {}).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let said = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (flag, count, wdir) = (Arc::clone(&done), Arc::clone(&said), dir.clone());
        let waiter = std::thread::spawn(move || {
            let held = Lock::acquire(&wdir, Duration::from_millis(50), |m| {
                assert!(m.contains("holds the lock"), "{m}");
                count.fetch_add(1, Ordering::SeqCst);
            });
            flag.store(true, Ordering::SeqCst);
            held
        });
        std::thread::sleep(Duration::from_secs(1));
        assert!(
            !done.load(Ordering::SeqCst),
            "acquired while the first was held"
        );
        drop(first);
        let second = waiter.join().unwrap().unwrap();
        assert_eq!(said.load(Ordering::SeqCst), 1, "says who holds it once");
        drop(second);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_lock_file_nobody_holds_is_acquired_whatever_it_says() {
        for (tag, text) in [
            ("garbage", "not a pid"),
            ("empty", ""),
            ("dead", "999999"),
            ("zero", "0"),
        ] {
            let dir = scratch(tag);
            fs::write(dir.join("gate.lock"), text).unwrap();
            let held = Lock::acquire(&dir, Duration::from_millis(50), |_| {}).unwrap();
            drop(held);
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// A stand-in for the tree's `fetch-duckdb-cli.sh` whose pin is `pin`:
    /// `--check` accepts a directory whose `duckdb` holds that text, and a
    /// fetch writes it, logging each fetch.
    fn fetch_script(dir: &Path, pin: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("fetch-duckdb-cli.sh");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nif [ \"$1\" = --check ]; then [ \"$(cat \"$3/duckdb\" 2>/dev/null)\" = {pin} ]; exit $?; fi\necho fetched >> '{}'\nprintf {pin} > \"$2/duckdb\"\necho \"$2/duckdb\"\n",
                dir.join("fetches").display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[test]
    fn the_engine_is_judged_by_the_trees_pin_and_fetched_once_when_it_moves() {
        let dir = scratch("engine");
        let invoking = dir.join("invoking");
        fs::create_dir_all(&invoking).unwrap();
        fs::write(invoking.join("duckdb"), "v1").unwrap();
        let cache = dir.join("cache");

        // The branch keeps main's pin: the invoking checkout's engine serves.
        let same = fetch_script(&dir, "v1");
        let engine = engine_for_tree(&same, "host", &invoking.join("duckdb"), &cache).unwrap();
        assert_eq!(engine, invoking.join("duckdb"));
        assert!(!dir.join("fetches").exists());

        // The branch moves the pin: the tree's script fetches into the cache,
        // once, and a second gate on the same pin reuses that copy.
        let moved = fetch_script(&dir, "v2");
        for _ in 0..2 {
            let engine = engine_for_tree(&moved, "host", &invoking.join("duckdb"), &cache).unwrap();
            assert_eq!(engine, cache.join("duckdb"));
        }
        let fetches = fs::read_to_string(dir.join("fetches")).unwrap();
        assert_eq!(fetches.lines().count(), 1, "{fetches}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_tree_sits_beside_the_gate_target_so_relative_climbs_stay_short() {
        let lane_dir = Path::new("/home/someone/.cache/meridian/gate/lanes/2");
        let tree = tree_beside_target(lane_dir, "brightfield-gate-1-2");
        let cwd = tree.join("crates/brightfield-shell");
        let scratch = lane_dir.join("target/tmp/some-test");
        let shared = cwd
            .components()
            .zip(scratch.components())
            .take_while(|(a, b)| a == b)
            .count();
        // The climb from a test's working directory to its scratch file stops
        // at the lane's directory, never at the filesystem root.
        assert_eq!(shared, lane_dir.components().count());
        assert_eq!(cwd.components().count() - shared, 4);
    }

    #[test]
    fn a_scratch_without_a_tree_leaves_the_tree_it_ran_in() {
        let dir = scratch("no-tree");
        let tree = dir.join("tree");
        let run_dir = dir.join("run");
        fs::create_dir_all(&tree).unwrap();
        fs::create_dir_all(&run_dir).unwrap();
        drop(Scratch {
            root: tree.clone(),
            dir: run_dir.clone(),
            tree: None,
        });
        assert!(tree.is_dir(), "the tree the run was started from is kept");
        assert!(!run_dir.exists(), "the run's own directory is removed");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_child_loses_build_flags_and_keeps_the_job_cap() {
        for key in [
            "RUSTFLAGS",
            "RUSTDOCFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "RUSTC_WRAPPER",
            "CARGO_BUILD_TARGET",
            "CARGO_BUILD_RUSTFLAGS",
            "RUSTUP_TOOLCHAIN",
            "XDG_CONFIG_HOME",
            "CXXFLAGS",
            "CC",
            "MACOSX_DEPLOYMENT_TARGET",
            "HOST_CXXFLAGS",
            "TARGET_CC",
            "CXXFLAGS_aarch64_apple_darwin",
            "CC_aarch64-apple-darwin",
        ] {
            assert!(removed_from_child(key), "{key} should not reach the run");
        }
        for key in [
            "CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS",
            "CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER",
            "CARGO_PROFILE_DEV_OPT_LEVEL",
            "CARGO_PROFILE_RELEASE_LTO",
            "BRIGHTFIELD_NIGHTLY_REF",
            "BRIGHTFIELD_NIGHTLY_STAGE_FILE",
        ] {
            assert!(removed_from_child(key), "{key} should not reach the run");
        }
        for key in [
            "PATH",
            "CARGO_BUILD_JOBS",
            "RUST_TEST_THREADS",
            "HOME",
            "CARGO_TARGET_DIR",
            "ARC_DUCKDB_BIN",
            "CCACHE_DIR",
        ] {
            assert!(!removed_from_child(key), "{key} should reach the run");
        }
    }
}

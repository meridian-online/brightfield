//! The steps, in the order a full run takes them, and what each one runs.
//!
//! The order puts what answers fastest first: the script gates, which need
//! no build; then the lint gates; then the licence and advisory checks; then
//! the suite and the two steps that read it; then the packaging self-tests.
//! Each step runs what one step of a pull request's checks ran before this
//! command existed, with the same arguments, and the workflow files now call
//! the step by name.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::runner::{wall, with_failing_tests, Step};
use crate::{duckdb_stamp, screen_lock, shard, workflows};

/// What every step runs against: the repository root and the cargo that
/// started this command.
pub struct Ctx {
    pub root: PathBuf,
    pub cargo: OsString,
    /// When set, the test runs of the step this context is handed to write
    /// their output to this file instead of the terminal.
    pub log: Option<PathBuf>,
    /// True when the test steps run the whole suite, as the nightly and a
    /// hosted run do. A pull request's gate leaves it false, and its test steps
    /// leave out the targets only `brightfield-shell` has, which the nightly
    /// runs (`shard`'s module comment says why).
    pub whole_suite: bool,
}

impl Ctx {
    /// A command run from the repository root. The variables cargo sets for
    /// the package it runs (this one) are removed, so a script or a nested
    /// cargo sees the environment CI's step would have given it.
    pub(crate) fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command.current_dir(&self.root);
        for (key, _) in std::env::vars_os() {
            let key_text = key.to_string_lossy();
            let set_for_this_package = key_text.starts_with("CARGO_PKG_")
                || matches!(
                    key_text.as_ref(),
                    "CARGO_MANIFEST_DIR"
                        | "CARGO_MANIFEST_PATH"
                        | "CARGO_CRATE_NAME"
                        | "CARGO_BIN_NAME"
                        | "CARGO_PRIMARY_PACKAGE"
                );
            if set_for_this_package {
                command.env_remove(&key);
            }
        }
        command
    }

    fn cargo(&self, args: &[&str]) -> Command {
        let mut command = self.command(&self.cargo);
        command.args(args);
        command
    }

    /// Run a cargo command, inheriting the terminal.
    fn run_cargo(&self, args: &[&str]) -> Result<(), String> {
        run(self.cargo(args), &format!("cargo {}", args.join(" ")))
    }

    /// Run a script from `scripts/`, by path, as the workflow step did.
    fn script(&self, path: &str, args: &[&str]) -> Result<(), String> {
        let mut command = self.command(self.root.join(path));
        command.args(args);
        let shown = std::iter::once(format!("./{path}"))
            .chain(args.iter().map(|a| (*a).to_owned()))
            .collect::<Vec<_>>()
            .join(" ");
        run(command, &shown)
    }

    /// A script whose interpreter is `python3`, which has to be on the path.
    fn python_script(&self, path: &str, args: &[&str]) -> Result<(), String> {
        let found = Command::new("python3")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !found {
            return Err(
                "python3 is not on the path: install Python 3 (python.org, or `brew install python`) and run again"
                    .to_owned(),
            );
        }
        self.script(path, args)
    }

    /// A scratch directory under `target/`, for files a step writes.
    pub fn scratch(&self) -> Result<PathBuf, String> {
        let dir = std::env::var_os("RUNNER_TEMP")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root.join("target/xtask"));
        fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        Ok(dir)
    }
}

/// How long a single `cargo test` invocation in `xtask` may run before it is
/// stopped. The nightly `test-one-thread` step runs in about 16 to 25 minutes;
/// an hour leaves room for load while preventing a hung test from holding a
/// build slot overnight.
const CARGO_TEST_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// Whole-step wall-clock backstop for `cargo nextest run`.
///
/// Individual hung tests are already terminated by `.config/nextest.toml`'s
/// `slow-timeout` (12 to 20 minutes) and a locked Mac screen is stopped by the
/// 2-minute watchdog below. This outer backstop stays above a healthy loaded
/// nightly. `nextest_step_timeout_scales_with_suite_and_threads` checks it:
/// - PR gate (`!whole_suite`, leaving out shell-only targets): 60 minutes.
/// - Full suite (`whole_suite`) at > 8 threads or default core count: 120 minutes.
/// - Full suite (`whole_suite`) at <= 8 threads (session share under load): 360 minutes.
///
/// A whole-suite run carries on past failing tests, so these cover every test.
/// On 2027-01-01 `test-default` at 6 threads ran 4,835 of its 5,716 tests in 239
/// minutes, a pace that needs about 290 for them all. The `gpu` suite, which
/// runs at 1 thread, took 101 minutes beside it.
fn nextest_step_timeout(whole_suite: bool, threads: Option<usize>) -> Duration {
    if !whole_suite {
        Duration::from_secs(60 * 60)
    } else if threads.is_some_and(|n| n <= 8) {
        Duration::from_secs(360 * 60)
    } else {
        Duration::from_secs(120 * 60)
    }
}

/// How long the Mac's screen may remain continuously locked while a test step
/// is already running before `xtask` stops the step and its descendants so it
/// does not hang holding a build slot until unlock.
const LOCKED_SCREEN_GRACE: Duration = Duration::from_secs(120);

/// How often `run_monitored` checks whether the child exited.
const MONITOR_POLL: Duration = Duration::from_millis(200);

/// How often `run_monitored` probes the macOS screen lock while a test runs.
const LOCK_POLL: Duration = Duration::from_secs(5);

/// Run `command` with the terminal inherited; a non-zero exit is the error.
fn run(mut command: Command, shown: &str) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|e| format!("could not start `{shown}`: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("`{shown}` exited with {status}"))
    }
}

/// Parse `ps -eo pid=,ppid=` output and return the descendants of `root` in
/// leaves-first order (deepest children first, excluding `root` itself), as
/// `descendants_of_walks_the_process_tree_leaves_first` checks.
#[cfg(unix)]
fn descendants_of(root: u32, ps_output: &str) -> Vec<u32> {
    use std::collections::{BTreeMap, BTreeSet, VecDeque};

    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for line in ps_output.lines() {
        let mut cols = line.split_whitespace();
        let (Some(pid), Some(ppid)) = (cols.next(), cols.next()) else {
            continue;
        };
        if let (Ok(pid), Ok(ppid)) = (pid.parse::<u32>(), ppid.parse::<u32>()) {
            children.entry(ppid).or_default().push(pid);
        }
    }
    let mut visited = BTreeSet::from([root]);
    let mut queue = VecDeque::from([root]);
    let mut order = Vec::new();
    while let Some(parent) = queue.pop_front() {
        if let Some(kids) = children.get(&parent) {
            for &kid in kids {
                if visited.insert(kid) {
                    order.push(kid);
                    queue.push_back(kid);
                }
            }
        }
    }
    order.reverse();
    order
}

/// Descendant PIDs currently rooted under `root`, from `ps -eo pid=,ppid=`.
#[cfg(unix)]
fn current_descendants(root: u32) -> Vec<u32> {
    Command::new("ps")
        .args(["-eo", "pid=,ppid="])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| descendants_of(root, &String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default()
}

/// Send `signal` (such as `"-TERM"` or `"-KILL"`) to `pids` if non-empty.
#[cfg(unix)]
fn send_signal(signal: &str, pids: &[u32]) {
    if pids.is_empty() {
        return;
    }
    let mut cmd = Command::new("kill");
    cmd.arg(signal);
    for pid in pids {
        cmd.arg(pid.to_string());
    }
    let _ = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Stop `child` and its descendant processes (`SIGTERM`, then `SIGKILL` after
/// two seconds) so a hung test binary spawned by `cargo test` cannot survive
/// as an orphan after a timeout or screen-lock stop.
///
/// Children stay in `xtask`'s own process group (rather than calling
/// `process_group(0)`), so an interactive `Ctrl+C` (`SIGINT`) still reaches
/// `cargo` and its test binaries directly.
fn terminate_process_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let root = child.id();
        let initial = current_descendants(root);
        let mut targets = initial.clone();
        targets.push(root);
        send_signal("-TERM", &targets);
        let grace = Instant::now() + Duration::from_secs(2);
        let mut child_exited = false;
        while Instant::now() < grace {
            if !child_exited && matches!(child.try_wait(), Ok(Some(_))) {
                child_exited = true;
            }
            if child_exited && !initial.iter().any(|&pid| process_alive(pid)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut survivors = current_descendants(root);
        for pid in initial {
            if process_alive(pid) && !survivors.contains(&pid) {
                survivors.push(pid);
            }
        }
        send_signal("-KILL", &survivors);
        if child_exited {
            return;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Maximum bytes kept in memory when teeing a monitored test command's output
/// to inspect its failure blocks on a non-zero exit.
const CAPTURE_TAIL_BYTES: usize = 2 * 1024 * 1024;

/// Maximum time to wait for a teed command's output pipe to reach EOF after the
/// command exits. Bounding this wait prevents an orphaned grandchild that
/// inherited fd 1 or 2 from hanging the step indefinitely
/// (`monitored_command_does_not_hang_on_orphaned_pipe_holder`).
const TEE_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// How a monitored command's output is observed for screen-lock classification.
#[derive(Clone, Copy)]
enum OutputCapture<'a> {
    /// Tee child output live to stdout while retaining its tail in memory.
    Tee,
    /// The caller redirected child output to this log file; inspect the bytes
    /// appended by this command
    /// (`monitored_command_classifies_only_appended_bytes_from_log_file`).
    LogFile(&'a Path),
}

/// Handle to a background thread teeing a monitored child's output to stdout
/// while keeping a rolling tail in memory.
struct TeeCapture {
    tail: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl TeeCapture {
    fn attach(command: &mut Command, shown: &str) -> Result<Self, String> {
        let (mut reader, writer) =
            std::io::pipe().map_err(|e| format!("cannot make output pipe for `{shown}`: {e}"))?;
        let writer_err = writer
            .try_clone()
            .map_err(|e| format!("cannot clone output pipe for `{shown}`: {e}"))?;
        if std::io::stdout().is_terminal() && std::env::var_os("CARGO_TERM_COLOR").is_none() {
            command.env("CARGO_TERM_COLOR", "always");
        }
        command.stdout(writer).stderr(writer_err);
        let tail = Arc::new(Mutex::new(Vec::new()));
        let tail_bg = Arc::clone(&tail);
        let (tx, done) = mpsc::channel();
        std::thread::spawn(move || {
            let mut out = std::io::stdout();
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let _ = out.write_all(&buf[..n]);
                        let _ = out.flush();
                        if let Ok(mut guard) = tail_bg.lock() {
                            guard.extend_from_slice(&buf[..n]);
                            if guard.len() > CAPTURE_TAIL_BYTES {
                                let drop_n = guard.len() - CAPTURE_TAIL_BYTES;
                                guard.drain(..drop_n);
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = tx.send(());
        });
        Ok(Self { tail, done })
    }

    /// Wait up to `timeout` for EOF, then return whatever tail bytes arrived
    /// without blocking on an orphaned pipe holder.
    fn finish(self, timeout: Duration) -> String {
        let _ = self.done.recv_timeout(timeout);
        self.so_far()
    }

    /// The tail bytes that have arrived, without their colours.
    fn so_far(&self) -> String {
        let bytes = self
            .tail
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        without_colour(&String::from_utf8_lossy(&bytes))
    }
}

/// `text` without its terminal colour codes (`ESC [`, parameters, a letter).
/// cargo and nextest colour their status words in a terminal and on GitHub's
/// runners, and the readers of a test log match the plain words.
fn without_colour(text: &str) -> String {
    let mut parts = text.split("\u{1b}[");
    let mut plain = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let code = part.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';');
        plain.push_str(
            code.strip_prefix(|c: char| c.is_ascii_alphabetic())
                .unwrap_or(code),
        );
    }
    plain
}

/// Read the bytes appended to `path` starting at `offset` (lossily decoded),
/// without their colours.
fn read_from_offset(path: &Path, offset: u64) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(without_colour(&String::from_utf8_lossy(&bytes)))
}

/// True when `log` shows at least one failed test and each failed test block
/// carries [`screen_lock::LOCKED_MARKER`], covering both `cargo-nextest` and
/// `libtest` output (`output_failed_only_by_screen_lock_classifies_nextest_and_libtest`).
///
/// Build errors, aborts with no test failure block, and mixed runs containing
/// any non-screen-lock failure return `false`, so real regressions are never
/// downgraded. Nor is a run with a test binary that crashed, which leaves no
/// block and no count of its own
/// (`a_crashed_binary_is_not_put_down_to_a_later_screen_lock`).
fn output_failed_only_by_screen_lock(log: &str) -> bool {
    if failed_tests(log).iter().any(|test| !test.screen_locked) {
        return false;
    }
    let lines: Vec<&str> = log.lines().collect();
    // Nextest format: inspect runs whose Summary line is followed by at least
    // one failed-status summary row, mirroring `nextest_excerpt`.
    if let Some(summary) = lines
        .iter()
        .rposition(|line| nextest_status(line) == Some("Summary"))
    {
        let failed_summary_rows = lines[summary + 1..]
            .iter()
            .filter(|line| nextest_status(line).is_some_and(nextest_failed))
            .count();
        if failed_summary_rows > 0 {
            let mut blocks: Vec<String> = Vec::new();
            let mut current: Option<String> = None;
            for line in &lines[..summary] {
                match nextest_status(line) {
                    Some(word) => {
                        if let Some(done) = current.take() {
                            blocks.push(done);
                        }
                        if nextest_failed(word) {
                            current = Some((*line).to_owned());
                        }
                    }
                    None if line.starts_with("    ")
                        || line.starts_with("  std")
                        || line.is_empty() =>
                    {
                        if let Some(buf) = current.as_mut() {
                            buf.push('\n');
                            buf.push_str(line);
                        }
                    }
                    None => {
                        if let Some(done) = current.take() {
                            blocks.push(done);
                        }
                    }
                }
            }
            if let Some(done) = current.take() {
                blocks.push(done);
            }
            return blocks.len() == failed_summary_rows
                && blocks
                    .iter()
                    .all(|block| screen_lock::reason_is_screen_locked(block));
        }
    }

    // Libtest format: collect each `---- <test> stdout ----` block and verify
    // it accounts for the reported `N failed;` total with the lock marker in
    // every block.
    let mut blocks: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    let mut reported_failed = 0usize;
    for line in &lines {
        let trimmed = line.trim();
        if trimmed.starts_with("----") && trimmed.ends_with("stdout ----") {
            if let Some(done) = current.take() {
                blocks.push(done);
            }
            current = Some((*line).to_owned());
        } else if trimmed == "failures:" || line.starts_with("test result:") {
            if let Some(done) = current.take() {
                blocks.push(done);
            }
            if line.starts_with("test result:") {
                let words: Vec<&str> = line.split_whitespace().collect();
                reported_failed += words
                    .windows(2)
                    .filter(|pair| pair[1] == "failed;")
                    .filter_map(|pair| pair[0].parse::<usize>().ok())
                    .sum::<usize>();
            }
        } else if let Some(buf) = current.as_mut() {
            buf.push('\n');
            buf.push_str(line);
        }
    }
    if let Some(done) = current.take() {
        blocks.push(done);
    }
    !blocks.is_empty()
        && reported_failed > 0
        && blocks.len() == reported_failed
        && blocks
            .iter()
            .all(|block| screen_lock::reason_is_screen_locked(block))
}

/// Run `command` in the caller's process group, stopping it and its
/// descendants if it exceeds `timeout` or if `is_locked` stays true
/// continuously for `locked_grace`.
///
/// Output handling follows `capture`: [`OutputCapture::Tee`] tees live to
/// stdout with a bounded post-exit drain so an orphaned pipe holder cannot hang
/// the step, and [`OutputCapture::LogFile`] reads the bytes appended during
/// this command.
#[allow(clippy::too_many_arguments)]
fn run_monitored_with(
    mut command: Command,
    shown: &str,
    capture: OutputCapture<'_>,
    timeout: Duration,
    locked_grace: Duration,
    poll: Duration,
    lock_poll: Duration,
    tee_drain_timeout: Duration,
    mut is_locked: impl FnMut() -> bool,
) -> Result<(), String> {
    let tee = match capture {
        OutputCapture::Tee => Some(TeeCapture::attach(&mut command, shown)?),
        OutputCapture::LogFile(_) => None,
    };
    let log_info = match capture {
        OutputCapture::LogFile(path) => {
            let start = fs::metadata(path).map_or(0, |m| m.len());
            Some((path, start))
        }
        OutputCapture::Tee => None,
    };
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start `{shown}`: {e}"))?;
    // Drop the parent's copy of the pipe write ends so the tee reader reaches
    // EOF once the child exits.
    drop(command);
    let deadline = Instant::now() + timeout;
    let mut last_lock_check: Option<Instant> = None;
    let mut locked_since: Option<Instant> = None;
    // Whether any poll saw the screen locked. A run that carries on past the
    // tests a short lock fails can end with the screen unlocked again.
    let mut lock_seen = false;
    // The tests that had failed when the screen was last seen unlocked.
    let mut failed_unlocked: Vec<FailedTest> = Vec::new();
    let logged = || {
        log_info
            .and_then(|(path, start)| read_from_offset(path, start).ok())
            .unwrap_or_default()
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let captured = match tee {
                    Some(tee) => tee.finish(tee_drain_timeout),
                    None => logged(),
                };
                return if status.success() {
                    Ok(())
                } else if (lock_seen || is_locked()) && output_failed_only_by_screen_lock(&captured)
                {
                    Err(format!(
                        "`{shown}` exited with {status} after window tests stopped on a locked Mac screen ({})",
                        screen_lock::LOCKED_MARKER
                    ))
                } else {
                    Err(with_failing_tests(
                        format!("`{shown}` exited with {status}"),
                        &names_of(&failed_tests(&captured)),
                    ))
                };
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    // Read before the stop, which fails the tests it kills.
                    let failed = failed_tests(&tee.as_ref().map_or_else(logged, |t| t.so_far()));
                    terminate_process_tree(&mut child);
                    if let Some(tee) = tee {
                        let _ = tee.finish(tee_drain_timeout.min(Duration::from_millis(200)));
                    }
                    return Err(with_failing_tests(
                        format!(
                            "`{shown}` timed out after {} and was stopped",
                            wall(timeout)
                        ),
                        &names_of(&failed),
                    ));
                }
                if last_lock_check.is_none_or(|t| t.elapsed() >= lock_poll) {
                    last_lock_check = Some(Instant::now());
                    // Read first, so these all failed before the answer.
                    let failed_so_far =
                        failed_tests(&tee.as_ref().map_or_else(logged, |t| t.so_far()));
                    if is_locked() {
                        lock_seen = true;
                        let since = *locked_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= locked_grace {
                            terminate_process_tree(&mut child);
                            if let Some(tee) = tee {
                                let _ =
                                    tee.finish(tee_drain_timeout.min(Duration::from_millis(200)));
                            }
                            // A test that failed for another reason, before
                            // the lock or since, is a real failure, so the
                            // reason leaves out the marker that would put the
                            // whole step down to the lock.
                            let real = failed_for_real(failed_so_far, &failed_unlocked);
                            if !real.is_empty() {
                                return Err(with_failing_tests(
                                    format!(
                                        "`{shown}` had failed tests, then was stopped after \
                                         the Mac's screen stayed locked for {}",
                                        wall(locked_grace)
                                    ),
                                    &real,
                                ));
                            }
                            return Err(format!(
                                "`{shown}` was stopped after the Mac's screen stayed locked \
                                 ({}) for {}",
                                screen_lock::LOCKED_MARKER,
                                wall(locked_grace)
                            ));
                        }
                    } else {
                        locked_since = None;
                        failed_unlocked = failed_so_far;
                    }
                }
                std::thread::sleep(poll);
            }
            Err(e) => {
                terminate_process_tree(&mut child);
                if let Some(tee) = tee {
                    let _ = tee.finish(tee_drain_timeout.min(Duration::from_millis(200)));
                }
                return Err(format!("lost `{shown}`: {e}"));
            }
        }
    }
}

/// Run a test `command` with the step's wall-clock limit and mid-run macOS
/// screen-lock watchdog.
fn run_monitored(
    command: Command,
    shown: &str,
    log_path: Option<&Path>,
    timeout: Duration,
) -> Result<(), String> {
    let capture = match log_path {
        Some(path) => OutputCapture::LogFile(path),
        None => OutputCapture::Tee,
    };
    run_monitored_with(
        command,
        shown,
        capture,
        timeout,
        LOCKED_SCREEN_GRACE,
        MONITOR_POLL,
        LOCK_POLL,
        TEE_DRAIN_TIMEOUT,
        screen_lock::is_locked,
    )
}

/// Run a non-windowed test `command` with the step's wall-clock limit only
/// (no screen-lock watchdog), reading its output for the tests that failed.
fn run_with_timeout(command: Command, shown: &str, timeout: Duration) -> Result<(), String> {
    run_monitored_with(
        command,
        shown,
        OutputCapture::Tee,
        timeout,
        LOCKED_SCREEN_GRACE,
        MONITOR_POLL,
        LOCK_POLL,
        TEE_DRAIN_TIMEOUT,
        || false,
    )
}

/// Print `message` as an error, as a GitHub annotation when running in CI.
fn report_error(title: &str, message: &str) {
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        println!("::error title={title}::{message}");
    } else {
        eprintln!("error: {title}: {message}");
    }
}

/// The steps, in order.
pub static STEPS: &[Step] = &[
    Step {
        name: "workflow-coverage",
        runs: "the command's own reading of .github/workflows: every step invoked, no unknown step, no gate called around it, no macOS job off a release tag",
        only_in_ci: None,
        only_at_night: None,
        run: workflow_coverage,
    },
    Step {
        name: "shell-test-suites",
        runs: "the command's own reading of brightfield-shell's tests: every file in tests/ is in exactly one suite, so none is left uncompiled",
        only_in_ci: None,
        only_at_night: None,
        run: shell_test_suites,
    },
    Step {
        name: "borrowed-benchmarks-selftest",
        runs: "./scripts/check-borrowed-benchmarks-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-borrowed-benchmarks-selftest.sh", &[]),
    },
    Step {
        name: "borrowed-benchmarks",
        runs: "./scripts/check-borrowed-benchmarks.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-borrowed-benchmarks.sh", &[]),
    },
    Step {
        name: "scale-claims-selftest",
        runs: "./scripts/check-scale-claims.py --self-test",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-scale-claims.py", &["--self-test"]),
    },
    Step {
        name: "scale-claims",
        runs: "./scripts/check-scale-claims.py",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-scale-claims.py", &[]),
    },
    Step {
        name: "measured-figures-selftest",
        runs: "./scripts/check-measured-figures.py --self-test",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-measured-figures.py", &["--self-test"]),
    },
    Step {
        name: "measured-figures",
        runs: "./scripts/check-measured-figures.py",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-measured-figures.py", &[]),
    },
    Step {
        name: "package-version-guard-selftest",
        runs: "./scripts/package-version-guard-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/package-version-guard-selftest.sh", &[]),
    },
    Step {
        name: "bundled-extension-selftest",
        runs: "./scripts/check-bundled-extension-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-bundled-extension-selftest.sh", &[]),
    },
    Step {
        name: "finetype-pin-selftest",
        runs: "./scripts/check-finetype-pin-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-finetype-pin-selftest.sh", &[]),
    },
    Step {
        name: "finetype-pin",
        runs: "./scripts/check-finetype-pin.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-finetype-pin.sh", &[]),
    },
    Step {
        name: "release-readback-selftest",
        runs: "./scripts/check-release-readback.py --self-test",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-release-readback.py", &["--self-test"]),
    },
    Step {
        name: "release-readback",
        runs: "./scripts/check-release-readback.py",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-release-readback.py", &[]),
    },
    Step {
        name: "changelog-selftest",
        runs: "./scripts/changelog.py self-test",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/changelog.py", &["self-test"]),
    },
    Step {
        name: "changelog-entries",
        runs: "./scripts/changelog.py check",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/changelog.py", &["check"]),
    },
    Step {
        name: "release-tag-selftest",
        runs: "./scripts/check-release-tag.py --self-test",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-release-tag.py", &["--self-test"]),
    },
    Step {
        name: "release-tag-wiring",
        runs: "./scripts/check-release-tag.py --wiring",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-release-tag.py", &["--wiring"]),
    },
    Step {
        name: "release-tag-rehearsal",
        runs: "./scripts/check-release-tag.py --release-rehearsal",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-release-tag.py", &["--release-rehearsal"]),
    },
    Step {
        name: "fetch-finetype-bundle-selftest",
        runs: "./scripts/fetch-finetype-bundle-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/fetch-finetype-bundle-selftest.sh", &[]),
    },
    Step {
        name: "package-finetype-selftest",
        runs: "./scripts/package-finetype-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/package-finetype-selftest.sh", &[]),
    },
    Step {
        name: "cask-layout-selftest",
        runs: "./scripts/check-cask-layout-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-cask-layout-selftest.sh", &[]),
    },
    Step {
        name: "require-notarised-selftest",
        runs: "./scripts/require-notarised-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/require-notarised-selftest.sh", &[]),
    },
    Step {
        name: "cask-asset-selftest",
        runs: "./scripts/check-cask-asset-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-cask-asset-selftest.sh", &[]),
    },
    Step {
        name: "brew-install-selftest",
        runs: "./scripts/check-brew-install-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-brew-install-selftest.sh", &[]),
    },
    Step {
        name: "drop-fetch-steps-selftest",
        runs: "./scripts/drop-fetch-steps-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/drop-fetch-steps-selftest.sh", &[]),
    },
    Step {
        name: "duckdb-parity-selftest",
        runs: "./scripts/check-duckdb-parity-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-duckdb-parity-selftest.sh", &[]),
    },
    Step {
        name: "airgap-jail-selftest",
        runs: "./scripts/airgap-jail-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/airgap-jail-selftest.sh", &[]),
    },
    Step {
        name: "fmt",
        runs: "cargo fmt --all --check",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.run_cargo(&["fmt", "--all", "--check"]),
    },
    Step {
        name: "clippy",
        runs: "cargo clippy --workspace --all-targets -- -D warnings",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.run_cargo(&["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"]),
    },
    Step {
        name: "check-release",
        runs: "cargo check --release --workspace",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.run_cargo(&["check", "--release", "--workspace"]),
    },
    Step {
        name: "doc",
        runs: "cargo doc --workspace --no-deps, under RUSTDOCFLAGS=-D warnings, with --document-private-items too under --nightly or on GitHub's runners",
        only_in_ci: None,
        only_at_night: None,
        run: doc,
    },
    Step {
        name: "comment-citations",
        runs: "./scripts/check-comment-citations.py, over the diff against origin/main",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-comment-citations.py", &[]),
    },
    Step {
        name: "comment-citations-selftest",
        runs: "./scripts/check-comment-citations.py --self-test",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-comment-citations.py", &["--self-test"]),
    },
    Step {
        name: "telemetry-docs",
        runs: "./scripts/check-telemetry.py lint",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/check-telemetry.py", &["lint"]),
    },
    Step {
        name: "telemetry-docs-selftest",
        runs: "./scripts/test_check_telemetry.py",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.python_script("scripts/test_check_telemetry.py", &[]),
    },
    Step {
        name: "nightly-launcher-selftest",
        runs: "./scripts/nightly/launcher-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/nightly/launcher-selftest.sh", &[]),
    },
    Step {
        name: "deny-licenses",
        runs: "cargo deny --all-features check licenses",
        only_in_ci: None,
        only_at_night: None,
        run: |c| cargo_deny(c, "licenses"),
    },
    Step {
        name: "deny-advisories",
        runs: "cargo deny --all-features check advisories",
        only_in_ci: None,
        only_at_night: None,
        run: |c| cargo_deny(c, "advisories"),
    },
    Step {
        name: "warm-cache",
        runs: "cargo test --locked --workspace --no-run over the test steps' targets (on a hosted runner, --lib --bins: the dependencies the cache keeps); the conformance build, and at night the managed-edition build",
        only_in_ci: None,
        only_at_night: None,
        run: warm_cache,
    },
    Step {
        name: "test-one-thread",
        runs: "cargo test --locked --workspace over the one-thread group's unit tests and plain targets, -- --test-threads=1, then cargo nextest run --test-threads 1 over its suites; brightfield-shell's own targets only at night",
        only_in_ci: None,
        only_at_night: None,
        run: test_one_thread,
    },
    Step {
        name: "test-default",
        runs: "cargo nextest run --locked --workspace over every other target, then cargo test --doc; brightfield-shell's own targets only at night",
        only_in_ci: None,
        only_at_night: None,
        run: test_default,
    },
    Step {
        name: "conformance",
        runs: "cargo run --locked --bin conformance -- --layers 1,2,3,4 --corpus curated, then --layers 1,3,4 --corpus observed, with --with-extensions at night",
        only_in_ci: None,
        only_at_night: None,
        run: conformance,
    },
    Step {
        name: "vendored-libduckdb-sys",
        runs: "./scripts/check-vendored-libduckdb-sys.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-vendored-libduckdb-sys.sh", &[]),
    },
    Step {
        name: "vendored-winit",
        runs: "./scripts/check-vendored-winit.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-vendored-winit.sh", &[]),
    },
    Step {
        name: "artifact-type-source-selftest",
        runs: "./scripts/check-artifact-type-source-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/check-artifact-type-source-selftest.sh", &[]),
    },
    Step {
        name: "package-artifact-staging-selftest",
        runs: "./scripts/package-artifact-staging-selftest.sh",
        only_in_ci: None,
        only_at_night: None,
        run: |c| c.script("scripts/package-artifact-staging-selftest.sh", &[]),
    },
    Step {
        name: "managed-edition",
        runs: "cargo nextest run --locked -p brightfield-shell --features managed-edition --test managed, then cargo test --test managed -- --ignored grants::, at least 1 executed",
        only_in_ci: None,
        only_at_night: Some(
            "it runs brightfield-shell's integration tests, which a pull request's gate \
             leaves to the nightly; the nightly runs it, and --step runs it here",
        ),
        run: managed_edition,
    },
    Step {
        name: "sibling-manifests",
        runs: "cargo test --locked -p brightfield-protocol --test sibling_manifests -- --ignored, at least 2 executed: a report of the open-analytics Protocols the pinned arc refuses",
        only_in_ci: None,
        only_at_night: Some(
            "it reads open-analytics' main, whose Protocols may use operators newer than the \
             arc this repo pins; the nightly runs it as a report on its own status, outside \
             the gate's verdict, and --step runs it here",
        ),
        run: sibling_manifests,
    },
    Step {
        name: "nightly-network",
        runs: "./scripts/nightly-network.sh",
        only_in_ci: None,
        only_at_night: Some(
            "it reads published data over the network, so a red says the data or the host \
             moved as often as the commit did; the nightly runs it, and --step runs it here",
        ),
        run: |c| c.script("scripts/nightly-network.sh", &[]),
    },
    Step {
        name: "nightly-drift",
        runs: "./scripts/nightly-network.sh drift",
        only_in_ci: None,
        only_at_night: Some(
            "it compares committed copies and sizing with the published data, so a red says \
             the data moved, not the commit; the nightly runs it as a report on its own \
             status, and --step runs it here",
        ),
        run: |c| c.script("scripts/nightly-network.sh", &["drift"]),
    },
    Step {
        name: "duckdb-managed",
        runs: "./scripts/build-duckdb.sh unless its inputs are unchanged since the last build, then ./scripts/build-duckdb-selftest.sh",
        only_in_ci: None,
        only_at_night: Some(
            "it builds DuckDB and nine extensions from source, 30 to 90 minutes cold; the \
             nightly runs it, as does a run whose Cargo.lock moves arc, and --step runs it here",
        ),
        run: duckdb_managed,
    },
    Step {
        name: "managed-duckdb-test",
        runs: "cargo test --locked --features managed-duckdb, -p brightfield-engine --test managed_duckdb --test built_in_extensions and cargo nextest run -p brightfield-shell --test managed over managed_duckdb_link's tests, at least 1 run",
        only_in_ci: None,
        only_at_night: Some(
            "it links the library the duckdb-managed step builds; the nightly runs it \
             after that step, and --step runs it here once the library is built",
        ),
        run: managed_duckdb_test,
    },
    Step {
        name: "duckdb-parity",
        runs: "./scripts/check-duckdb-parity.sh",
        only_in_ci: None,
        only_at_night: Some(
            "it runs the shipped Protocols on the library the duckdb-managed step builds and \
             builds arc to run its engine tests there, 20 to 30 minutes cold; the nightly runs \
             it after that step, as does a run whose Cargo.lock moves arc, and --step runs it \
             here once the library is built",
        ),
        run: |c| c.script("scripts/check-duckdb-parity.sh", &[]),
    },
    Step {
        name: "package-store-selftest",
        runs: "./scripts/package-store-selftest.sh: the Mac App Store package, built ad-hoc by ./scripts/package-store.sh unless BRIGHTFIELD_STORE_APP names one, has exactly its entitlements, its helpers, the pinned DuckDB, no private window server import and a valid signature",
        only_in_ci: None,
        only_at_night: Some(
            "it makes a release build of the managed edition on the library the duckdb-managed \
             step builds, 30 to 60 minutes cold; the nightly runs it after that step, and \
             --step runs it here once the library is built",
        ),
        run: |c| c.script("scripts/package-store-selftest.sh", &[]),
    },
];

/// Where the managed DuckDB build is kept: `BRIGHTFIELD_DUCKDB_MANAGED_DIR`
/// when set, which `scripts/build-duckdb.sh` reads too, else
/// `target/duckdb-managed` under `root`.
fn managed_duckdb_dir(root: &Path, var: Option<OsString>) -> PathBuf {
    match var {
        Some(dir) if !dir.is_empty() => root.join(dir),
        _ => root.join("target/duckdb-managed"),
    }
}

/// The variable that names a managed DuckDB build another run keeps, which
/// `duckdb-managed` copies when it was made from this tree's inputs. A pull
/// request's gate names the nightly's.
pub const KEPT_MANAGED_DUCKDB: &str = "BRIGHTFIELD_DUCKDB_MANAGED_KEPT";

/// Build the managed edition's DuckDB unless the build on disk was made from
/// the current inputs, or the one [`KEPT_MANAGED_DUCKDB`] names was and can be
/// copied, then check it. The stamp is removed before a rebuild
/// starts and written after it succeeds, so a build that stopped half way is
/// rebuilt rather than trusted. The self-test runs either way.
fn duckdb_managed(ctx: &Ctx) -> Result<(), String> {
    let dir = managed_duckdb_dir(
        &ctx.root,
        std::env::var_os("BRIGHTFIELD_DUCKDB_MANAGED_DIR"),
    );
    let hash = duckdb_stamp::inputs_hash(&ctx.root)?;
    if duckdb_stamp::build_is_current(&dir, &hash) {
        println!("the managed DuckDB build matches its inputs; not rebuilding");
    } else if copied_kept_build(&dir, &hash) {
        println!("copied the kept managed DuckDB build, which matches the inputs; not rebuilding");
    } else {
        duckdb_stamp::forget_build(&dir)?;
        ctx.script("scripts/build-duckdb.sh", &[])?;
        duckdb_stamp::record_build(&dir, &hash)?;
    }
    ctx.script("scripts/build-duckdb-selftest.sh", &[])
}

/// Copy the build [`KEPT_MANAGED_DUCKDB`] names into `dir` when it was made
/// from the inputs `hash` stands for. A copy that fails is said and the step
/// builds its own.
fn copied_kept_build(dir: &Path, hash: &str) -> bool {
    let Some(kept) = std::env::var_os(KEPT_MANAGED_DUCKDB).filter(|kept| !kept.is_empty()) else {
        return false;
    };
    duckdb_stamp::copy_build(Path::new(&kept), dir, hash).unwrap_or_else(|e| {
        println!("could not copy the kept managed DuckDB build, so building one: {e}");
        false
    })
}

/// The arguments of `managed-duckdb-test`'s two commands: the engine's tests
/// under cargo test, then the shell's under cargo-nextest, since it fails when
/// the filter matches no test. Those tests are compiled only with this feature
/// and run only here, and `cargo test` with a filter that matched nothing,
/// after the file was renamed, would pass.
fn managed_duckdb_args(whole_suite: bool) -> [Vec<&'static str>; 2] {
    let mut engine = vec!["test", "--locked"];
    engine.extend(past_failures(whole_suite));
    engine.extend([
        "-p",
        "brightfield-engine",
        "--features",
        "managed-duckdb",
        "--test",
        "managed_duckdb",
        "--test",
        "built_in_extensions",
    ]);
    let mut shell = vec!["nextest", "run", "--locked"];
    shell.extend(past_failures(whole_suite));
    shell.extend([
        "--no-tests",
        "fail",
        "-p",
        "brightfield-shell",
        "--features",
        "managed-duckdb",
        "--test",
        "managed",
        "-E",
        "test(/^managed_duckdb_link::/)",
    ]);
    [engine, shell]
}

/// The tests that link the managed DuckDB library. None opens a window or a
/// GPU device, so they keep the wall-clock limit without the screen-lock guard.
fn managed_duckdb_test(ctx: &Ctx) -> Result<(), String> {
    let [engine, shell] = managed_duckdb_args(ctx.whole_suite);
    let run = |args: &[&str]| {
        run_with_timeout(
            ctx.cargo(args),
            &format!("cargo {}", args.join(" ")),
            CARGO_TEST_TIMEOUT,
        )
    };
    both_halves(
        ctx.whole_suite,
        || run(&engine),
        || {
            require_nextest(ctx)?;
            run(&shell)
        },
    )
}

/// Compile what the test shards compile, so the job ahead of them can save
/// it under the lockfile's cache key and each shard restores an exact match.
/// Three builds, because the two steps after the suite each resolve their
/// own feature set: `--bin conformance` and the managed edition's
/// `-p brightfield-shell --features managed-edition` each select a different
/// graph from `--workspace`, and cargo builds `libduckdb-sys` again for each
/// graph that differs. The report on open-analytics builds its own at night.
/// A full
/// local run uses it too, as the row that builds every test binary before the
/// two test steps start together. A pull request's gate builds only the
/// targets its test steps run, and not the managed edition's, whose step runs
/// only at night.
///
/// On a hosted runner the step is the `warm-cache` job, and what it builds
/// is only worth what the cache keeps: the dependencies, since the cache
/// drops the workspace's own crates. There it builds each crate's unit tests
/// and binaries ([`WARM_DEPENDENCIES`]), which compile every dependency the
/// shards' test targets do without linking those targets. Run 47935247850
/// linked all of them, with brightfield-shell's 307 integration tests each
/// linking the whole app, and was cancelled at its 80-minute ceiling still
/// linking, 57 minutes after its last dependency compiled.
fn warm_cache(ctx: &Ctx) -> Result<(), String> {
    if hosted() {
        ctx.run_cargo(WARM_DEPENDENCIES)?;
    } else if ctx.whole_suite {
        build_tests(ctx)?;
    } else {
        let mut args = vec!["test", "--locked", "--workspace", "--no-run"];
        let targets = selection(ctx)?.build_args();
        args.extend(targets.iter().map(String::as_str));
        ctx.run_cargo(&args)?;
    }
    ctx.run_cargo(&["build", "--locked", "--bin", "conformance"])?;
    if !ctx.whole_suite {
        return Ok(());
    }
    ctx.run_cargo(&[
        "test",
        "--locked",
        "-p",
        "brightfield-shell",
        "--features",
        "managed-edition",
        "--test",
        "managed",
        "--no-run",
    ])
}

/// The build a hosted `warm-cache` job runs: every crate's unit tests and
/// binaries, without the integration tests. A unit test target takes its
/// package's dev-dependencies as an integration test does, so cargo resolves
/// and compiles the same dependency graph as the shards' builds.
const WARM_DEPENDENCIES: &[&str] = &[
    "test",
    "--locked",
    "--workspace",
    "--no-run",
    "--lib",
    "--bins",
];

/// Compile every test target in the workspace without running any, so the
/// test steps that follow find their binaries built.
pub fn build_tests(ctx: &Ctx) -> Result<(), String> {
    ctx.run_cargo(&["test", "--locked", "--workspace", "--no-run"])
}

fn workflow_coverage(ctx: &Ctx) -> Result<(), String> {
    let files = workflows::read_all(&ctx.root)?;
    let names: Vec<&str> = STEPS.iter().map(|s| s.name).collect();
    let problems = workflows::coverage(&names, &files);
    for problem in &problems {
        report_error("the command and the workflows disagree", problem);
    }
    if problems.is_empty() {
        println!(
            "{} step(s), each invoked by a workflow; no workflow invokes an unknown step, calls a gate around the command, or starts a macOS job on its own off a release tag",
            names.len()
        );
        Ok(())
    } else {
        Err(format!(
            "{} disagreement(s) between the command and the workflow files, listed above",
            problems.len()
        ))
    }
}

fn shell_test_suites(ctx: &Ctx) -> Result<(), String> {
    match crate::suites::check(&ctx.root.join("crates").join(SUITE_PACKAGE)) {
        Ok(counted) => {
            println!("{counted}");
            Ok(())
        }
        Err(problems) => {
            for problem in &problems {
                report_error("a test file is not in one suite", problem);
            }
            Err(format!(
                "{} problem(s) with brightfield-shell's test suites, listed above",
                problems.len()
            ))
        }
    }
}

/// The `doc` step's cargo arguments. A pull request's gate checks the links in
/// public items' docs; the whole suite documents private items too, which also
/// checks the links written inside those and takes longer.
fn doc_args(whole_suite: bool) -> Vec<&'static str> {
    let mut args = vec!["doc", "--workspace", "--no-deps"];
    if whole_suite {
        args.push("--document-private-items");
    }
    args
}

fn doc(ctx: &Ctx) -> Result<(), String> {
    let args = doc_args(ctx.whole_suite);
    let mut command = ctx.cargo(&args);
    command.env("RUSTDOCFLAGS", "-D warnings");
    run(
        command,
        &format!("RUSTDOCFLAGS='-D warnings' cargo {}", args.join(" ")),
    )
}

fn cargo_deny(ctx: &Ctx, check: &str) -> Result<(), String> {
    let installed = ctx
        .cargo(&["deny", "--version"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !installed {
        return Err(
            "cargo-deny is not installed: run `cargo install --locked cargo-deny`, then run again"
                .to_owned(),
        );
    }
    ctx.run_cargo(&[
        "deny",
        "--manifest-path",
        "./Cargo.toml",
        "--log-level",
        "warn",
        "--all-features",
        "check",
        check,
    ])
}

/// The package whose test targets are suites: each one executable, its root
/// file listing its test files as modules.
pub(crate) const SUITE_PACKAGE: &str = "brightfield-shell";

/// [`SUITE_PACKAGE`]'s suites, each with the files its root's `mod` lines name.
fn shell_suites(metadata: &str) -> Result<Vec<shard::Suite>, String> {
    shard::test_roots(metadata, SUITE_PACKAGE)?
        .into_iter()
        .map(|(target, root)| {
            let text = fs::read_to_string(&root).map_err(|e| format!("cannot read {root}: {e}"))?;
            Ok(shard::Suite {
                target,
                files: shard::suite_files(&text),
            })
        })
        .collect()
}

/// This run's test selection, read from `test.yml`, `cargo metadata`, the
/// suites' root files and the shard environment.
fn selection(ctx: &Ctx) -> Result<shard::Selection, String> {
    let test_yml_path = ctx.root.join(".github/workflows/test.yml");
    let test_yml = fs::read_to_string(&test_yml_path)
        .map_err(|e| format!("cannot read {}: {e}", test_yml_path.display()))?;
    let (serial, seconds) = shard::read_lists(&test_yml)?;
    let output = ctx
        .cargo(&["metadata", "--locked", "--no-deps", "--format-version", "1"])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("could not start cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "`cargo metadata --locked --no-deps` exited with {}",
            output.status
        ));
    }
    let metadata = String::from_utf8_lossy(&output.stdout);
    let targets = shard::test_targets(&metadata)?;
    let suites = shell_suites(&metadata)?;
    let shard = shard::shard_from_env(|var| std::env::var(var).ok())?;
    let whole = shard::select(&serial, &seconds, &targets, &suites, shard.as_ref())?;
    if ctx.whole_suite {
        return Ok(whole);
    }
    let shell = shard::targets_only_in(&metadata, SUITE_PACKAGE)?;
    Ok(whole.without(
        &shell,
        "brightfield-shell's own, which the nightly runs; `--step <name> --nightly` runs them here",
    ))
}

/// Where the DuckDB CLI is: `set`, ARC_DUCKDB_BIN's value, read against
/// `root` when relative, or `target/duckdb-cli/duckdb` under `root` when it is
/// unset or empty. Always absolute when `root` is.
pub(crate) fn engine_path(root: &Path, set: Option<OsString>) -> PathBuf {
    match set {
        Some(path) if !path.is_empty() => root.join(path),
        _ => root.join("target/duckdb-cli/duckdb"),
    }
}

/// The pinned DuckDB CLI the run tests hand to arc: ARC_DUCKDB_BIN when it is
/// set, `target/duckdb-cli/duckdb` when it is not, and either way accepted by
/// `scripts/fetch-duckdb-cli.sh --check` before a test runs.
pub(crate) fn pinned_duckdb(ctx: &Ctx) -> Result<PathBuf, String> {
    let host = host_triple()?;
    let engine = engine_path(&ctx.root, std::env::var_os("ARC_DUCKDB_BIN"));
    let dir = engine.parent().unwrap_or(Path::new("."));
    let accepted = engine.file_name().is_some_and(|name| name == "duckdb")
        && ctx
            .command(ctx.root.join("scripts/fetch-duckdb-cli.sh"))
            .arg("--check")
            .arg(&host)
            .arg(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
    if accepted {
        Ok(engine)
    } else {
        Err(format!(
            "the pinned DuckDB CLI is not at {}: run `scripts/fetch-duckdb-cli.sh {host} target/duckdb-cli` to fetch it there, or set ARC_DUCKDB_BIN to a duckdb that `scripts/fetch-duckdb-cli.sh --check {host} <its directory>` accepts",
            engine.display()
        ))
    }
}

pub(crate) fn host_triple() -> Result<String, String> {
    let output = Command::new("rustc")
        .arg("-vV")
        .output()
        .map_err(|e| format!("could not start rustc: {e}"))?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_owned)
        .ok_or_else(|| "rustc -vV printed no host line".to_owned())
}

/// True on a hosted runner, where `warm-cache` builds only what the build
/// cache keeps.
fn hosted() -> bool {
    std::env::var_os("GITHUB_ACTIONS").is_some()
}

/// The flag that has a whole-suite run, the nightly's or a hosted one, run
/// every test and report every failure. A pull request's gate goes without it
/// and stops at its first failure, as
/// `only_the_whole_suite_runs_past_a_failing_test` checks.
fn past_failures(whole_suite: bool) -> Option<&'static str> {
    whole_suite.then_some("--no-fail-fast")
}

/// The arguments of a `cargo test` run over `args`.
fn cargo_test_args(whole_suite: bool, args: &[String], threads_one: bool) -> Vec<&str> {
    let mut all: Vec<&str> = vec!["test", "--locked", "--workspace"];
    all.extend(past_failures(whole_suite));
    all.extend(args.iter().map(String::as_str));
    if threads_one {
        all.extend(["--", "--test-threads=1"]);
    }
    all
}

fn cargo_test(ctx: &Ctx, engine: &Path, args: &[String], threads_one: bool) -> Result<(), String> {
    let all = cargo_test_args(ctx.whole_suite, args, threads_one);
    run_tests(ctx, engine, &all, CARGO_TEST_TIMEOUT)
}

/// Run the two halves of a test step. A pull request's gate stops after a
/// first half that failed; a whole-suite run goes on to the second and reports
/// both failures, as `a_whole_suite_step_runs_its_second_half_after_a_failure`
/// checks.
fn both_halves(
    whole_suite: bool,
    first: impl FnOnce() -> Result<(), String>,
    second: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    match first() {
        Ok(()) => second(),
        Err(error) if !whole_suite => Err(error),
        Err(error) => Err(match second() {
            Ok(()) => error,
            Err(other) => both_reasons(&error, &other),
        }),
    }
}

/// Two halves' failure reasons as one. A locked screen marks the whole step's
/// reason only when it stopped both halves: beside a real failure the marker is
/// taken out, or the nightly would put the step down to the lock.
fn both_reasons(first: &str, second: &str) -> String {
    let both = format!("{first}\n      and {second}");
    if screen_lock::reason_is_screen_locked(first) == screen_lock::reason_is_screen_locked(second) {
        both
    } else {
        both.replace(screen_lock::LOCKED_MARKER, "locked screen")
    }
}

/// The cargo-nextest the step's failure excerpt was written against.
const NEXTEST_VERSION: &str = "0.9.152";

/// A warning when `cargo nextest --version` printed another release than
/// [`NEXTEST_VERSION`], whose output the failure excerpt may not read.
fn nextest_version_warning(printed: &str) -> Option<String> {
    let found = printed
        .split_whitespace()
        .nth(1)
        .unwrap_or("an unknown version");
    (found != NEXTEST_VERSION).then(|| {
        format!(
            "warning: cargo-nextest {found} is installed and the step expects {NEXTEST_VERSION}; a failure's excerpt may leave out its output. Run `cargo install --locked cargo-nextest --version {NEXTEST_VERSION}` to match"
        )
    })
}

/// The run's share of test threads, `RUST_TEST_THREADS`, as its text and its
/// number. cargo-nextest does not read the variable, so a step that runs it
/// passes the share as `--test-threads`.
fn test_threads() -> Option<(String, usize)> {
    std::env::var("RUST_TEST_THREADS").ok().and_then(|value| {
        value
            .parse::<usize>()
            .ok()
            .filter(|&n| n > 0)
            .map(|n| (value, n))
    })
}

/// Stop with the command that installs cargo-nextest when it is absent, and
/// warn when another release than the step expects is installed.
fn require_nextest(ctx: &Ctx) -> Result<(), String> {
    let version = ctx
        .cargo(&["nextest", "--version"])
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
    let Some(version) = version else {
        return Err(format!(
            "cargo-nextest is not installed: run `cargo install --locked cargo-nextest --version {NEXTEST_VERSION}`, then run again"
        ));
    };
    if let Some(warning) = nextest_version_warning(&version) {
        println!("{warning}");
    }
    Ok(())
}

/// The arguments of a `cargo nextest run` over `args`.
fn nextest_args<'a>(
    whole_suite: bool,
    args: &'a [String],
    filter: Option<&'a str>,
    threads: Option<&'a str>,
) -> Vec<&'a str> {
    let mut all: Vec<&str> = vec!["nextest", "run", "--locked", "--workspace"];
    all.extend(past_failures(whole_suite));
    all.extend(args.iter().map(String::as_str));
    if let Some(filter) = filter {
        all.extend(["-E", filter]);
    }
    if let Some(threads) = threads {
        all.extend(["--test-threads", threads]);
    }
    all
}

/// Run `cargo nextest run` over `args`, at the run's test threads: those
/// `RUST_TEST_THREADS` names when it is set, as cargo test reads it. nextest
/// takes its count from `--test-threads` or `NEXTEST_TEST_THREADS`.
///
/// `filter` is a filter expression that narrows the targets `args` names, for
/// a shard holding part of a suite. `one_at_a_time` runs one test at a time
/// whatever the run's test threads, for the tests that share the GPU.
fn cargo_nextest(
    ctx: &Ctx,
    engine: &Path,
    args: &[String],
    filter: Option<&str>,
    one_at_a_time: bool,
) -> Result<(), String> {
    require_nextest(ctx)?;
    let threads = if one_at_a_time {
        Some(("1".to_owned(), 1))
    } else {
        test_threads()
    };
    let shown = threads.as_ref().map(|(text, _)| text.as_str());
    let all = nextest_args(ctx.whole_suite, args, filter, shown);
    let timeout = nextest_step_timeout(ctx.whole_suite, threads.as_ref().map(|(_, n)| *n));
    run_tests(ctx, engine, &all, timeout)
}

/// Run a cargo test command with the pinned DuckDB CLI and a temporary
/// folder of its own, writing to the step's log when it has one, under the
/// step's timeout and screen-lock watchdog.
fn run_tests(ctx: &Ctx, engine: &Path, all: &[&str], timeout: Duration) -> Result<(), String> {
    let mut command = ctx.cargo(all);
    command.env("ARC_DUCKDB_BIN", engine);
    let tmp = RunTmp::make()?;
    command.env("TMPDIR", &tmp.dir);
    let shown = format!("cargo {}", all.join(" "));
    if let Some(path) = &ctx.log {
        let open = || {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| format!("cannot open {}: {e}", path.display()))
        };
        command.stdout(open()?).stderr(open()?);
    }
    run_monitored(command, &shown, ctx.log.as_deref(), timeout)
}

/// The prefix of a test run's temporary folder, in the system's.
const RUN_TMP_PREFIX: &str = "brightfield-tests-";

/// A test run's own temporary folder, `brightfield-tests-<pid>-<n>` in the
/// system's, removed when the run ends. Many test files keep a scratch folder
/// named for the test process under `std::env::temp_dir()`, and under
/// cargo-nextest every test is a process, so without this a session's
/// temporary folder would keep thousands of them per run. Folders a killed
/// run left, whose process is gone, are removed when the next run starts.
struct RunTmp {
    dir: PathBuf,
}

impl RunTmp {
    fn make() -> Result<Self, String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let system = std::env::temp_dir();
        sweep_run_tmps(&system);
        let pid = std::process::id();
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = system.join(format!("{RUN_TMP_PREFIX}{pid}-{n}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        Ok(Self { dir })
    }
}

impl Drop for RunTmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Remove the test-run folders in `system` whose process has ended.
fn sweep_run_tmps(system: &Path) {
    let Ok(entries) = fs::read_dir(system) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = run_tmp_pid(&name.to_string_lossy()) else {
            continue;
        };
        if pid != std::process::id() && !process_alive(pid) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// The process id in a test-run folder's name, `brightfield-tests-<pid>-<n>`.
fn run_tmp_pid(name: &str) -> Option<u32> {
    let (pid, n) = name.strip_prefix(RUN_TMP_PREFIX)?.split_once('-')?;
    n.parse::<usize>().ok()?;
    pid.parse().ok()
}

/// True when a process with this id is running, as `kill -0` answers.
fn process_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// What to show of a test log after a failure. When cargo-nextest's run
/// failed, each failed test's block and the run's summary; otherwise libtest's
/// excerpt, from the last detailed `failures:` block onward, or the last 60
/// lines when the log has none. libtest prints that block, with a
/// `---- <test> stdout ----` section per failed test, and then a second
/// `failures:` block that lists only names; the detailed one is the block
/// whose first non-blank line is such a header.
pub fn failure_excerpt(log: &str) -> String {
    nextest_excerpt(log).unwrap_or_else(|| libtest_excerpt(log))
}

/// nextest's status word at the head of a line, as in `FAIL [   0.4s] ...`,
/// or `Summary` on its summary line. Two statuses are longer than a word,
/// `FAIL + LEAK` and `ABORT SIG <n>`, and give their first.
fn nextest_status(line: &str) -> Option<&str> {
    let (word, rest) = line.trim_start().split_once(' ')?;
    let is_word = word == "Summary"
        || (!word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-'));
    let rest = rest.trim_start();
    let rest = match word {
        "FAIL" => rest.strip_prefix("+ LEAK").unwrap_or(rest),
        "ABORT" => rest.strip_prefix("SIG ").map_or(rest, |number| {
            number.trim_start_matches(|c: char| c.is_ascii_digit())
        }),
        _ => rest,
    };
    (is_word && rest.trim_start().starts_with('[')).then_some(word)
}

/// True for a status nextest gives a test that did not pass.
fn nextest_failed(word: &str) -> bool {
    matches!(word, "FAIL" | "XFAIL" | "TIMEOUT" | "ABORT" | "LEAK-FAIL") || word.starts_with("SIG")
}

/// A test a cargo test or cargo-nextest log says failed.
#[derive(Debug, PartialEq)]
struct FailedTest {
    name: String,
    /// True when the test's own output carries [`screen_lock::LOCKED_MARKER`].
    screen_locked: bool,
    /// False while the log holds only libtest's `test <name> ... FAILED`,
    /// which comes before the output that says why.
    cause_shown: bool,
}

fn names_of(tests: &[FailedTest]) -> Vec<String> {
    tests.iter().map(|test| test.name.clone()).collect()
}

/// The test a libtest line reports on and what follows its name, as in
/// `test a::b ... FAILED`. With one test thread the name is printed before the
/// test runs, so what follows can be the test's own output, with the result on
/// a line of its own. A doctest or a `should_panic` test has a mode after its
/// name, which the closing list leaves out.
fn libtest_line(line: &str) -> Option<(&str, &str)> {
    let (name, rest) = line.strip_prefix("test ")?.split_once(" ... ")?;
    let modes = [" - should panic", " - compile fail", " - compile"];
    let name = modes
        .iter()
        .find_map(|mode| name.strip_suffix(mode))
        .unwrap_or(name);
    Some((name, rest))
}

/// The arguments cargo says rerun a failed test binary, and what stands before
/// its message on the line: the start of a libtest line when the binary died
/// while a test ran.
fn rerun_arguments(line: &str) -> Option<(&str, &str)> {
    let (before, target) = line.split_once("test failed, to rerun pass `")?;
    let before = before.strip_suffix("doc").unwrap_or(before);
    Some((
        before.strip_suffix("error: ")?,
        target.trim_end_matches('`'),
    ))
}

/// Every failed test `log` names, once each, in the order first seen. Both
/// runners print a line as a test fails, so a run stopped part way names its
/// failures too. A nextest line names the test's binary; a libtest name is
/// given the arguments cargo says rerun its binary, printed as that binary
/// ends, since two crates can have a test of one name. A binary that ended
/// before listing its failures crashed, and is named by those arguments.
fn failed_tests(log: &str) -> Vec<FailedTest> {
    // Where `name` is in `found` from `from` on, added when it is not there.
    fn note(found: &mut Vec<FailedTest>, from: usize, name: &str) -> usize {
        if let Some(at) = found[from..].iter().position(|test| test.name == name) {
            return from + at;
        }
        found.push(FailedTest {
            name: name.to_owned(),
            screen_locked: false,
            cause_shown: false,
        });
        found.len() - 1
    }
    let mut found: Vec<FailedTest> = Vec::new();
    // Where the failures of the libtest binary being read begin.
    let mut binary = 0;
    // The failed test whose output the lines belong to.
    let mut inside: Option<usize> = None;
    // Inside libtest's closing list of names.
    let mut listing = false;
    // Whether the libtest binary being read has begun to list its failures.
    let mut listed = false;
    // The libtest test that has started and whose result is not printed yet.
    let mut running: Option<&str> = None;
    for line in log.lines() {
        // Once a libtest binary has a failure or a test under way, a line of
        // this shape is some test's own output, such as a `WARN [...]`.
        let in_libtest = listed || running.is_some() || found.len() > binary;
        if let Some(word) = nextest_status(line).filter(|_| !in_libtest) {
            inside = nextest_failed(word)
                .then(|| nextest_name(line))
                .flatten()
                .map(|name| note(&mut found, 0, name));
            if let Some(at) = inside {
                found[at].cause_shown = true;
            }
            binary = found.len();
        } else if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|rest| rest.strip_suffix(" stdout ----"))
        {
            let at = note(&mut found, binary, name);
            found[at].cause_shown = true;
            inside = Some(at);
            (listing, listed) = (false, true);
        } else if line == "failures:" {
            (inside, running) = (None, None);
            (listing, listed) = (true, true);
        } else if let Some((before, target)) = rerun_arguments(line).filter(|(before, _)| {
            before.is_empty() || running.is_some() || libtest_line(before).is_some()
        }) {
            // A binary that died while a test ran: that test is a failure too.
            let died_in = libtest_line(before).map(|(name, _)| name).or(running);
            if let Some(name) = died_in.filter(|_| !listed) {
                note(&mut found, binary, name);
            }
            for test in &mut found[binary..] {
                test.name = format!("{} ({target})", test.name);
                test.cause_shown = true;
            }
            if !listed {
                let crashed = format!("a test binary that crashed ({target})");
                let at = note(&mut found, binary, &crashed);
                found[at].cause_shown = true;
            }
            binary = found.len();
            (inside, listing, listed, running) = (None, false, false, None);
        } else if listing && line.starts_with("    ") {
            // A test in the closing list with no output of its own says
            // nothing of a locked screen, so its cause is as shown as it gets.
            let at = note(&mut found, binary, line.trim());
            found[at].cause_shown = true;
        } else if listing && !line.is_empty() {
            listing = false;
        } else if let Some(at) = inside {
            found[at].screen_locked |= line.contains(screen_lock::LOCKED_MARKER);
        } else if let Some((name, rest)) = libtest_line(line) {
            running = None;
            if rest == "FAILED" {
                note(&mut found, binary, name);
            } else if rest != "ok" && !rest.starts_with("ignored") {
                running = Some(name);
            }
        } else if line == "FAILED" {
            if let Some(name) = running.take() {
                note(&mut found, binary, name);
            }
        } else if line == "ok" || line.starts_with("test result:") {
            running = None;
        }
    }
    found
}

/// The tests in `now`, read while the screen is locked, that failed for another
/// reason than the lock. One whose cause is not printed yet counts
/// when it was already in `unlocked`, read while the screen was last seen
/// unlocked: the lock can come a few seconds before it is seen.
fn failed_for_real(now: Vec<FailedTest>, unlocked: &[FailedTest]) -> Vec<String> {
    now.into_iter()
        .filter(|test| {
            if test.cause_shown {
                !test.screen_locked
            } else {
                unlocked.iter().any(|before| before.name == test.name)
            }
        })
        .map(|test| test.name)
        .collect()
}

/// The binary and test a nextest status line names, as in
/// `FAIL [   0.4s] ( 87/613) crate::suite file::test`.
fn nextest_name(line: &str) -> Option<&str> {
    let rest = line.split_once(']')?.1.trim_start();
    let name = match rest.strip_prefix('(') {
        Some(counted) => counted.split_once(')')?.1.trim_start(),
        None => rest,
    };
    (!name.is_empty()).then_some(name)
}

/// Each failed test's block from a failed nextest run, then its summary
/// onward; `None` when the log holds no nextest summary after a failure.
fn nextest_excerpt(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().collect();
    let summary = lines
        .iter()
        .rposition(|line| nextest_status(line) == Some("Summary"))?;
    let failed_after = lines[summary + 1..]
        .iter()
        .any(|line| nextest_status(line).is_some_and(nextest_failed));
    if !failed_after {
        return None;
    }
    let mut excerpt: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in &lines[..summary] {
        match nextest_status(line) {
            Some(word) => inside = nextest_failed(word),
            None if line.starts_with("    ") || line.starts_with("  std") || line.is_empty() => {}
            None => inside = false,
        }
        if inside {
            excerpt.push(line);
        }
    }
    excerpt.extend(&lines[summary..]);
    Some(excerpt.join("\n"))
}

fn libtest_excerpt(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let blocks: Vec<usize> = (0..lines.len())
        .filter(|&at| lines[at].trim() == "failures:")
        .collect();
    let detailed = blocks.iter().rev().copied().find(|&at| {
        lines[at + 1..]
            .iter()
            .map(|line| line.trim())
            .find(|line| !line.is_empty())
            .is_some_and(|line| line.starts_with("----") && line.ends_with("stdout ----"))
    });
    let from = detailed
        .or(blocks.last().copied())
        .unwrap_or_else(|| lines.len().saturating_sub(60));
    lines[from..].join("\n")
}

fn test_one_thread(ctx: &Ctx) -> Result<(), String> {
    let Some(part) = selection(ctx)?.one_thread else {
        println!(
            "this shard runs the default-threads group; test-one-thread has nothing to run on it"
        );
        return Ok(());
    };
    for line in &part.report {
        println!("{line}");
    }
    // The unit tests and any one-thread target that is not a suite run as
    // threads of one process each, one thread at a time. A suite's files were
    // written as executables of their own, so cargo-nextest runs the suite,
    // each test in a process of its own, one at a time.
    let plain = part.only(false).cargo_args();
    let suites = part.only(true);
    let suite_args = suites.cargo_args();
    if plain.is_empty() && suite_args.is_empty() {
        println!("no target was planned for this shard");
        return Ok(());
    }
    screen_lock::check_unlocked("test-one-thread")?;
    let engine = pinned_duckdb(ctx)?;
    both_halves(
        ctx.whole_suite,
        || {
            if plain.is_empty() {
                return Ok(());
            }
            cargo_test(ctx, &engine, &plain, true)
        },
        || {
            if suite_args.is_empty() {
                return Ok(());
            }
            let filter = suites.filter();
            cargo_nextest(ctx, &engine, &suite_args, filter.as_deref(), true)
        },
    )
}

fn test_default(ctx: &Ctx) -> Result<(), String> {
    if let Some(path) = &ctx.log {
        // Start the log afresh; each cargo run below appends to it.
        File::create(path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    }
    let Some(part) = selection(ctx)?.default else {
        println!("this shard runs the one-thread group; test-default has nothing to run on it");
        return Ok(());
    };
    for line in &part.report {
        println!("{line}");
    }
    let args = part.cargo_args();
    if args.is_empty() && !part.doc() {
        println!("no target was planned for this shard");
        return Ok(());
    }
    screen_lock::check_unlocked("test-default")?;
    let engine = pinned_duckdb(ctx)?;
    // With no target flag `cargo nextest run --workspace` runs every target,
    // so an empty list runs nothing rather than that. nextest does not run
    // doctests, so cargo test runs them.
    both_halves(
        ctx.whole_suite,
        || {
            if args.is_empty() {
                return Ok(());
            }
            let filter = part.filter();
            cargo_nextest(ctx, &engine, &args, filter.as_deref(), false)
        },
        || {
            if !part.doc() {
                return Ok(());
            }
            cargo_test(ctx, &engine, &["--doc".to_owned()], false)
        },
    )
}

/// The sibling open-analytics checkout: OPEN_ANALYTICS_DIR when set, else the
/// checkout beside this one, or beside the main checkout when this is a
/// worktree.
pub(crate) fn open_analytics(ctx: &Ctx) -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("OPEN_ANALYTICS_DIR").filter(|d| !d.is_empty()) {
        let dir = PathBuf::from(dir);
        return if dir.is_dir() {
            Ok(dir)
        } else {
            Err(format!(
                "OPEN_ANALYTICS_DIR names {}, which is not a directory: clone https://github.com/meridian-online/open-analytics there, or point the variable at a clone",
                dir.display()
            ))
        };
    }
    let mut candidates = vec![ctx.root.join("../open-analytics")];
    if let Ok(output) = ctx
        .command("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
    {
        let common = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        if let Some(main_checkout) = common.parent() {
            candidates.push(main_checkout.join("../open-analytics"));
        }
    }
    candidates
        .iter()
        .find(|dir| dir.is_dir())
        .cloned()
        .ok_or_else(|| {
            format!(
                "the sibling open-analytics checkout is missing: clone https://github.com/meridian-online/open-analytics to {}, or set OPEN_ANALYTICS_DIR to a clone",
                candidates[0].display()
            )
        })
}

/// libtest's executed count: the sum of the numbers before `passed;` on lines
/// that begin `test result:`.
pub fn executed_count(log: &str) -> usize {
    log.lines()
        .filter(|line| line.starts_with("test result:"))
        .map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            words
                .windows(2)
                .filter(|pair| pair[1] == "passed;")
                .filter_map(|pair| pair[0].parse::<usize>().ok())
                .sum::<usize>()
        })
        .sum()
}

/// The commit a git checkout at `dir` has out, shortened, or `unknown`.
fn short_head(ctx: &Ctx, dir: &Path) -> String {
    ctx.command("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|sha| !sha.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// The arcform revision `Cargo.lock` resolves `arc` to, shortened, read from
/// the `#<sha>` its git source ends with.
pub fn pinned_arc(lock: &str) -> Option<String> {
    arc_revision(lock).map(|sha| sha.chars().take(7).collect())
}

/// The arcform revision `Cargo.lock` resolves `arc` to, in full.
fn arc_revision(lock: &str) -> Option<&str> {
    let mut in_arcform = false;
    for line in lock.lines() {
        if line == "[[package]]" {
            in_arcform = false;
        } else if line == "name = \"arcform\"" {
            in_arcform = true;
        } else if in_arcform {
            if let Some(source) = line.strip_prefix("source = \"git+") {
                return source.trim_end_matches('"').rsplit('#').next();
            }
        }
    }
    None
}

/// The arc revisions the tree at `root` moves between, `main`'s and its own,
/// shortened; `None` when both pin one revision, whatever else `Cargo.lock`
/// changes. `main`'s is read at the commit the tree and `origin/main` share,
/// which for a gate's merged tree is the `main` it merged, even if another run
/// has fetched a newer one since, and for a branch behind `main` is where it
/// left, so a move of arc on `main` alone is not the branch's.
pub fn arc_move(root: &Path) -> Result<Option<(String, String)>, String> {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("could not start git: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!(
                "`git {}` exited with {}: {}",
                args.join(" "),
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    };
    let base = git(&["merge-base", "HEAD", "origin/main"])?;
    let theirs = git(&["show", &format!("{}:Cargo.lock", base.trim())])?;
    let path = root.join("Cargo.lock");
    let ours = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let from = arc_revision(&theirs).ok_or("main's Cargo.lock pins no arcform revision")?;
    let to = arc_revision(&ours).ok_or("the tree's Cargo.lock pins no arcform revision")?;
    let short = |sha: &str| sha.chars().take(7).collect::<String>();
    Ok((from != to).then(|| (short(from), short(to))))
}

/// What the report's tests found, from their output: the lines that begin
/// `open-analytics: `, which each test prints once with its finding. On one
/// thread with `--nocapture`, libtest prints `test <name> ... ` before a test
/// runs and no line break, so a test's first line follows that prefix; a
/// marker is read there too, and nowhere else in a line.
fn findings(log: &str) -> Vec<&str> {
    const MARKER: &str = "open-analytics: ";
    log.lines()
        .filter_map(|line| {
            let line = match line.strip_prefix("test ") {
                Some(rest) => rest.split_once(" ... ").map_or(line, |(_, after)| after),
                None => line,
            };
            line.strip_prefix(MARKER)
        })
        .map(str::trim)
        .collect()
}

/// The report on open-analytics: which of the Protocols on its main the arc
/// this repo pins refuses, and which parse but draw no lineage. A Protocol
/// refused is reported, not failed, since open-analytics' operators may run
/// ahead of the pin. The step fails only when it could not report: no
/// checkout, a checkout under the floors the test holds it to, or fewer
/// tests run than it has, since a report over nothing reads as full coverage.
fn sibling_manifests(ctx: &Ctx) -> Result<(), String> {
    if !selection(ctx)?.protocols {
        println!(
            "the report on open-analytics runs on the last default-threads shard, not this one"
        );
        return Ok(());
    }
    let dir = open_analytics(ctx)?;
    // The number of `#[ignore]`d tests in the target, stated once so a reader
    // and the log both see what this step expects to have run.
    let floor = 2;
    let log_path = ctx.scratch()?.join("sibling-manifests.log");
    let disk = |when: &str| {
        println!("--- disk {when} the sibling-manifest step:");
        let _ = ctx.command("df").args(["-h", "/"]).status();
    };
    disk("before");
    let log = File::create(&log_path)
        .map_err(|e| format!("cannot create {}: {e}", log_path.display()))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("cannot reopen {}: {e}", log_path.display()))?;
    let status = ctx
        .cargo(&[
            "test",
            "--locked",
            "-p",
            "brightfield-protocol",
            "--test",
            "sibling_manifests",
            "--",
            "--ignored",
            "--test-threads=1",
            "--nocapture",
        ])
        .env("OPEN_ANALYTICS_DIR", &dir)
        .stdout(log)
        .stderr(log_err)
        .status()
        .map_err(|e| format!("could not start cargo test: {e}"))?;
    let text = fs::read_to_string(&log_path)
        .map_err(|e| format!("cannot read {}: {e}", log_path.display()))?;
    print!("{text}");
    disk("after");
    let ran = executed_count(&text);
    println!(
        "--- sibling_manifests: cargo exited {status}, {ran} test(s) executed (floor {floor})"
    );
    let mut failures = Vec::new();
    if !status.success() {
        let message = format!("cargo test exited {status}: the panic above says why. A Protocol the pinned arc refuses does not fail this step, so the cause is the checkout (missing, or under its floors) or the test itself");
        report_error("the report on open-analytics could not run", &message);
        failures.push("the report on open-analytics could not run".to_owned());
    }
    if ran < floor {
        let message = format!("expected at least {floor} ignored test(s) to execute in sibling_manifests, {ran} executed: the filter matched nothing, or a covered test was renamed, deleted or un-ignored. A report here would cover nothing");
        report_error("executed too few tests", &message);
        failures.push(format!(
            "{ran} of at least {floor} sibling-manifest tests executed"
        ));
    }
    if !failures.is_empty() {
        return Err(failures.join("; "));
    }
    let lock = fs::read_to_string(ctx.root.join("Cargo.lock"))
        .map_err(|e| format!("cannot read Cargo.lock: {e}"))?;
    let arc = pinned_arc(&lock).unwrap_or_else(|| "unknown".to_owned());
    // What the pin refuses leads, since GitHub cuts a status at 140
    // characters and the nightly posts this line as one.
    let mut found = findings(&text);
    found.sort_by_key(|finding| !finding.contains("pinned arc"));
    let found = if found.is_empty() {
        "the tests printed no finding".to_owned()
    } else {
        found.join("; ")
    };
    println!(
        "open-analytics report: arc {arc} against open-analytics {}: {found}",
        short_head(ctx, &dir)
    );
    Ok(())
}

fn conformance(ctx: &Ctx) -> Result<(), String> {
    if !selection(ctx)?.protocols {
        println!("the conformance scoreboard runs on the last default-threads shard, not this one");
        return Ok(());
    }
    // Layer 2 compares with SQL fixtures only the curated examples have.
    // A pull request's gate leaves out the examples that download a DuckDB
    // extension, so its verdict is the same with a network and without.
    for (layers, corpus) in [("1,2,3,4", "curated"), ("1,3,4", "observed")] {
        let mut args = vec![
            "run",
            "--locked",
            "--bin",
            "conformance",
            "--",
            "--layers",
            layers,
            "--corpus",
            corpus,
        ];
        if ctx.whole_suite && corpus == "observed" {
            args.push("--with-extensions");
        }
        ctx.run_cargo(&args)?;
    }
    Ok(())
}

/// The managed edition's own tests, in a build with its feature on: the
/// workspace suite builds the full edition only, so nothing else compiles or
/// runs them. It runs on the last default-threads shard beside the two steps
/// before it, since its build of the shell crate is a second one.
///
/// The second command runs the grant store's ignored test, which attaches a
/// disk image to unmount a granted folder's drive. Its executed count is held
/// to a floor, because `-- --ignored` that matches nothing exits 0.
fn managed_edition(ctx: &Ctx) -> Result<(), String> {
    if !selection(ctx)?.protocols {
        println!("the managed edition's tests run on the last default-threads shard, not this one");
        return Ok(());
    }
    screen_lock::check_unlocked("managed-edition")?;
    require_nextest(ctx)?;
    // The managed edition's build of the `managed` suite, whose files are the
    // ones the feature changes. cargo-nextest runs it, each test in a process
    // of its own, as each file's tests had when a file was an executable.
    let feature = [
        "--locked",
        "-p",
        "brightfield-shell",
        "--features",
        "managed-edition",
        "--test",
        "managed",
    ];
    let threads = test_threads();
    let mut suite: Vec<&str> = ["nextest", "run"].into_iter().chain(feature).collect();
    suite.extend(past_failures(ctx.whole_suite));
    if let Some((text, _)) = &threads {
        suite.extend(["--test-threads", text]);
    }
    both_halves(
        ctx.whole_suite,
        || {
            run_monitored(
                ctx.cargo(&suite),
                &format!("cargo {}", suite.join(" ")),
                None,
                CARGO_TEST_TIMEOUT,
            )
        },
        || disk_image_test(ctx, &feature),
    )
}

/// The second command of [`managed_edition`], over the targets `feature` names.
fn disk_image_test(ctx: &Ctx, feature: &[&str]) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        println!("the grant store's disk-image test attaches a disk image with hdiutil, so it is built and run on macOS only");
        return Ok(());
    }
    let floor = 1;
    let log_path = ctx.scratch()?.join("managed-edition-ignored.log");
    let log = File::create(&log_path)
        .map_err(|e| format!("cannot create {}: {e}", log_path.display()))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("cannot reopen {}: {e}", log_path.display()))?;
    // `grants::` is every ignored test of `tests/grants.rs`. libtest matches
    // it anywhere in a name, so an ignored test of `child_grants` would run
    // here too; it has none.
    let ignored: Vec<&str> = ["test"]
        .into_iter()
        .chain(feature.iter().copied())
        .chain(["--", "--ignored", "--test-threads=1", "grants::"])
        .collect();
    let mut ignored_cmd = ctx.cargo(&ignored);
    ignored_cmd.stdout(log).stderr(log_err);
    let shown = format!("cargo {}", ignored.join(" "));
    let outcome = run_monitored(ignored_cmd, &shown, Some(&log_path), CARGO_TEST_TIMEOUT);
    let text = fs::read_to_string(&log_path)
        .map_err(|e| format!("cannot read {}: {e}", log_path.display()))?;
    print!("{text}");
    outcome?;
    let ran = executed_count(&text);
    if ran < floor {
        let message = format!("expected at least {floor} ignored test(s) to execute in the grant store's tests, {ran} executed: a covered test was renamed, deleted or un-ignored");
        report_error("executed too few tests", &message);
        return Err(format!(
            "{ran} of at least {floor} disk-image tests executed"
        ));
    }
    println!("{ran} ignored grant-store test(s) executed and passed (floor {floor})");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_duckdb_path_is_read_from_the_checkout_root() {
        let root = Path::new("/checkout");
        assert_eq!(
            engine_path(root, Some("target/duckdb-cli/duckdb".into())),
            PathBuf::from("/checkout/target/duckdb-cli/duckdb")
        );
        assert_eq!(
            engine_path(root, Some("/opt/duckdb/duckdb".into())),
            PathBuf::from("/opt/duckdb/duckdb")
        );
        assert_eq!(
            engine_path(root, Some("".into())),
            PathBuf::from("/checkout/target/duckdb-cli/duckdb")
        );
        assert_eq!(
            engine_path(root, None),
            PathBuf::from("/checkout/target/duckdb-cli/duckdb")
        );
    }

    #[test]
    fn the_managed_build_lives_where_the_script_puts_it() {
        let root = Path::new("/checkout");
        assert_eq!(
            managed_duckdb_dir(root, None),
            PathBuf::from("/checkout/target/duckdb-managed")
        );
        assert_eq!(
            managed_duckdb_dir(root, Some("/cache/duckdb".into())),
            PathBuf::from("/cache/duckdb")
        );
    }

    #[test]
    fn only_the_whole_suite_runs_past_a_failing_test() {
        let args = ["--lib".to_owned()];
        let flag = "--no-fail-fast";
        assert!(cargo_test_args(true, &args, true).contains(&flag));
        assert!(nextest_args(true, &args, None, Some("1")).contains(&flag));
        assert_eq!(
            cargo_test_args(false, &args, true),
            [
                "test",
                "--locked",
                "--workspace",
                "--lib",
                "--",
                "--test-threads=1"
            ]
        );
        assert_eq!(
            nextest_args(false, &args, Some("test(a)"), Some("6")),
            [
                "nextest",
                "run",
                "--locked",
                "--workspace",
                "--lib",
                "-E",
                "test(a)",
                "--test-threads",
                "6"
            ]
        );
        // The flag is cargo's, so it comes before the test binary's own.
        let all = cargo_test_args(true, &args, true);
        let at = |word: &str| all.iter().position(|arg| *arg == word);
        assert!(at(flag) < at("--"));
    }

    #[test]
    fn a_whole_suite_step_runs_its_second_half_after_a_failure() {
        let run = |whole_suite: bool, first: Result<(), String>, second: Result<(), String>| {
            let mut ran = false;
            let result = both_halves(
                whole_suite,
                || first,
                || {
                    ran = true;
                    second
                },
            );
            (result, ran)
        };
        let bad = |text: &str| Err(text.to_owned());
        assert_eq!(run(false, bad("one"), Ok(())), (bad("one"), false));
        assert_eq!(run(true, bad("one"), Ok(())), (bad("one"), true));
        assert_eq!(run(false, Ok(()), bad("two")), (bad("two"), true));
        let (both, _) = run(true, bad("one"), bad("two"));
        let both = both.unwrap_err();
        assert!(both.contains("one") && both.contains("two"), "{both}");
    }

    #[test]
    fn a_locked_half_does_not_hide_the_other_halfs_failure() {
        let locked = format!("stopped ({})", screen_lock::LOCKED_MARKER);
        for reason in [both_reasons("real", &locked), both_reasons(&locked, "real")] {
            assert!(!screen_lock::reason_is_screen_locked(&reason), "{reason}");
        }
        assert!(screen_lock::reason_is_screen_locked(&both_reasons(
            &locked, &locked
        )));
    }

    #[test]
    fn every_failed_test_is_named_once() {
        let nextest = "\
        PASS [   0.1s] (1/4) app::gpu a::fine
        FAIL [  10.1s] ( 2/4) app::gpu a::broken
  stdout ---
    failed
     SIGABRT [   0.2s] ( 3/4) app::gpu b::crashed
     TIMEOUT [ 720.0s] ( 4/4) app::shell c::hung
     Summary [ 731.0s] 4 tests run: 1 passed, 2 failed, 1 timed out, 0 skipped
        FAIL [  10.1s] ( 2/4) app::gpu a::broken
error: test run failed
";
        assert_eq!(
            names_of(&failed_tests(nextest)),
            [
                "app::gpu a::broken",
                "app::gpu b::crashed",
                "app::shell c::hung"
            ]
        );
        let libtest = "\
failures:

---- one::loud stdout ----
    indented output

failures:
    one::loud
    one::silent

test result: FAILED. 0 passed; 2 failed; 0 ignored

error: test failed, to rerun pass `-p one --lib`
error: test failed, to rerun pass `-p two --lib`

failures:

---- src/lib.rs - three (line 4) stdout ----
x

failures:
    src/lib.rs - three (line 4)

error: doctest failed, to rerun pass `-p three --doc`
";
        assert_eq!(
            names_of(&failed_tests(libtest)),
            [
                "one::loud (-p one --lib)",
                "one::silent (-p one --lib)",
                "a test binary that crashed (-p two --lib)",
                "src/lib.rs - three (line 4) (-p three --doc)"
            ]
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_coloured_run_names_its_failed_tests() {
        let red = "\\033[31;1m";
        let off = "\\033[0m";
        let script = format!(
            "printf '        {red}FAIL{off} [   0.1s] (1/9) {red}app::gpu{off} a::{red}broken{off}\\n'; \
             printf 'test one::two ... FAILED\\n\\nfailures:\\n    one::two\\n\\n'; \
             printf '{red}error{off}{red}:{off} test failed, to rerun pass `-p one --lib`\\n'; exit 1"
        );
        let mut command = Command::new("sh");
        command.args(["-c", &script]);
        let reason = run_with_timeout(command, "tests", Duration::from_secs(20)).unwrap_err();
        assert_eq!(
            crate::runner::failing_tests(&reason),
            ["app::gpu a::broken", "one::two (-p one --lib)"]
        );
    }

    #[test]
    fn a_test_name_two_crates_share_is_two_failures() {
        let binary = |package: &str, why: &str| {
            format!(
                "test tests::same - should panic ... FAILED\n\nfailures:\n\n\
                 ---- tests::same stdout ----\n{why}\n\n\nfailures:\n    tests::same\n\n\
                 test result: FAILED. 0 passed; 1 failed; 0 ignored\n\n\
                 error: test failed, to rerun pass `-p {package} --lib`\n"
            )
        };
        let log = binary("one", screen_lock::LOCKED_MARKER) + &binary("two", "assertion failed");
        let failed = failed_tests(&log);
        assert_eq!(
            names_of(&failed),
            ["tests::same (-p one --lib)", "tests::same (-p two --lib)"]
        );
        assert_eq!(failed_for_real(failed, &[]), ["tests::same (-p two --lib)"]);
    }

    #[test]
    fn a_result_printed_after_a_tests_own_output_is_read() {
        let log = "test a::b ... wgpu default adapter: \"x\"\nFAILED\n\
                   test a::c ... wgpu default adapter: \"x\"\nok\nFAILED\n\
                   test a::d ... still going\n";
        assert_eq!(names_of(&failed_tests(log)), ["a::b"]);
    }

    #[test]
    fn a_binary_that_dies_while_a_test_runs_is_named_with_that_test() {
        let next = format!(
            "test a::w ... FAILED\n\nfailures:\n\n---- a::w stdout ----\n{}\n\n\
             failures:\n    a::w\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n\n\
             error: test failed, to rerun pass `-p two --lib`\n",
            screen_lock::LOCKED_MARKER
        );
        assert!(output_failed_only_by_screen_lock(&next));
        // The message can land on the test's own line, or after its output.
        for died in [
            "test a::b ... error: ",
            "test a::b ... loud\nhalf a line error: ",
        ] {
            let log = format!("{died}test failed, to rerun pass `-p one --lib`\n{next}");
            assert_eq!(
                names_of(&failed_tests(&log)),
                [
                    "a::b (-p one --lib)",
                    "a test binary that crashed (-p one --lib)",
                    "a::w (-p two --lib)"
                ],
                "{died}"
            );
            assert!(!output_failed_only_by_screen_lock(&log), "{died}");
        }
    }

    #[test]
    fn a_failed_tests_own_output_does_not_split_it() {
        let log = format!(
            "test a::b ... FAILED\n  FAIL [   0.1s] (1/9) not::nextest\n\nfailures:\n\n\
             ---- a::b stdout ----\nWARN [gpu] slow\n{}\n\nfailures:\n    a::b\n\n\
             error: test failed, to rerun pass `-p one --lib`\n",
            screen_lock::LOCKED_MARKER
        );
        let failed = failed_tests(&log);
        assert_eq!(names_of(&failed), ["a::b (-p one --lib)"]);
        assert!(failed_for_real(failed, &[]).is_empty());
    }

    #[test]
    fn a_binary_that_crashes_after_a_failure_is_named_beside_it() {
        let log = "test a::b ... FAILED\nerror: test failed, to rerun pass `-p one --lib`\n";
        assert_eq!(
            names_of(&failed_tests(log)),
            [
                "a::b (-p one --lib)",
                "a test binary that crashed (-p one --lib)"
            ]
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_crashed_binary_is_not_put_down_to_a_later_screen_lock() {
        let locked = format!(
            "failures:\n\n---- a::window stdout ----\n{}\n\nfailures:\n    a::window\n\n\
             test result: FAILED. 0 passed; 1 failed; 0 ignored\n\n\
             error: test failed, to rerun pass `-p two --lib`\n",
            screen_lock::LOCKED_MARKER
        );
        let crashed = "error: test failed, to rerun pass `-p one --lib`\n";
        let exited = |log: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", "printf '%s' \"$1\"; exit 101", "sh", log]);
            run_monitored_with(
                command,
                "tests",
                OutputCapture::Tee,
                Duration::from_secs(20),
                Duration::from_secs(20),
                Duration::from_millis(10),
                Duration::from_millis(500),
                Duration::from_millis(200),
                || true,
            )
            .unwrap_err()
        };
        let only_locked = exited(&locked);
        assert!(
            screen_lock::reason_is_screen_locked(&only_locked),
            "{only_locked}"
        );
        let both = exited(&format!("{crashed}{locked}"));
        assert!(!screen_lock::reason_is_screen_locked(&both), "{both}");
        assert!(both.contains("crashed (-p one --lib)"), "{both}");
    }

    #[test]
    fn a_failure_first_seen_with_the_lock_counts_once_its_cause_is_known() {
        let early = failed_tests("test a::b ... FAILED\n");
        let both = || failed_tests("test a::b ... FAILED\ntest a::c ... FAILED\n");
        assert_eq!(failed_for_real(both(), &early), ["a::b"]);
        assert!(failed_for_real(both(), &[]).is_empty());
    }

    #[test]
    fn every_failing_status_nextest_prints_names_its_test() {
        let marker = screen_lock::LOCKED_MARKER;
        for status in [
            "FAIL + LEAK",
            "XFAIL",
            "ABORT SIG 9",
            "LEAK-FAIL",
            "SIGKILL",
        ] {
            let log = format!(
                "        FAIL [   0.1s] (1/2) app::gpu a::window\n    {marker}\n {status} [   0.2s] (2/2) app::gpu a::b\n    assertion\n────────────\n     Summary [   1.0s] 2 tests run: 0 passed, 2 failed, 0 skipped\n        FAIL [   0.1s] (1/2) app::gpu a::window\n {status} [   0.2s] (2/2) app::gpu a::b\n"
            );
            let names = names_of(&failed_tests(&log));
            assert_eq!(names, ["app::gpu a::window", "app::gpu a::b"], "{status}");
            assert!(!output_failed_only_by_screen_lock(&log), "{status}");
        }
        for status in ["PASS", "LEAK", "SLOW", "TIMEOUT-PASS"] {
            let log = format!("        {status} [   0.2s] (1/1) app::gpu a::b\n");
            assert!(failed_tests(&log).is_empty(), "{status}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn failures_from_a_lock_that_ended_before_the_run_did_are_put_down_to_it() {
        let run = |cause: &str| {
            let mut command = Command::new("sh");
            let failed = "        FAIL [   0.1s] (1/2) app::gpu a::window\\n";
            let summary = "     Summary [   1.0s] 2 tests run: 1 passed, 1 failed, 0 skipped\\n";
            let line = format!("{failed}    {cause}\\n{summary}{failed}");
            command.args([
                "-c",
                &format!("printf '%b' \"{line}\"; sleep 0.5; exit 100"),
            ]);
            let mut polls = 0;
            run_monitored_with(
                command,
                "tests",
                OutputCapture::Tee,
                Duration::from_secs(20),
                Duration::from_secs(10),
                Duration::from_millis(10),
                Duration::from_millis(50),
                Duration::from_millis(200),
                || {
                    polls += 1;
                    polls == 2
                },
            )
            .unwrap_err()
        };
        let lock = run(screen_lock::LOCKED_MARKER);
        assert!(screen_lock::reason_is_screen_locked(&lock), "{lock}");
        let real = run("assertion");
        assert!(!screen_lock::reason_is_screen_locked(&real), "{real}");
        assert!(real.contains("app::gpu a::window"), "{real}");
    }

    #[test]
    fn the_managed_duckdb_tests_run_past_a_failure_at_night_only() {
        for args in managed_duckdb_args(true) {
            assert!(args.contains(&"--no-fail-fast"), "{args:?}");
        }
        for args in managed_duckdb_args(false) {
            assert!(!args.contains(&"--no-fail-fast"), "{args:?}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_test_that_failed_before_the_screen_locked_keeps_the_step_a_real_failure() {
        let marker = screen_lock::LOCKED_MARKER;
        let stopped = |line: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", &format!("printf '%b' \"{line}\"; sleep 30")]);
            let mut polls = 0;
            run_monitored_with(
                command,
                "tests",
                OutputCapture::Tee,
                Duration::from_secs(20),
                Duration::from_millis(900),
                Duration::from_millis(10),
                Duration::from_millis(500),
                Duration::from_millis(200),
                || {
                    polls += 1;
                    polls > 2
                },
            )
            .unwrap_err()
        };
        let real = stopped("        FAIL [   0.1s] (1/9) app::gpu a::broken\\n    assertion\\n");
        assert!(!screen_lock::reason_is_screen_locked(&real), "{real}");
        assert!(real.contains("app::gpu a::broken"), "{real}");
        // libtest's own line comes before the output that says why.
        let running = stopped("test a::early ... FAILED\\n");
        assert!(!screen_lock::reason_is_screen_locked(&running), "{running}");
        assert!(running.contains("a::early"), "{running}");
        // So does one that fails while the lock's grace runs.
        let later = stopped(
            "\"; sleep 1.2; printf '%b' \"        FAIL [   0.1s] (1/9) app::gpu a::later\\n    assertion\\n",
        );
        assert!(!screen_lock::reason_is_screen_locked(&later), "{later}");
        assert!(later.contains("app::gpu a::later"), "{later}");
        let lock = stopped(&format!(
            "        FAIL [   0.1s] (1/9) app::gpu a::window\\n    {}\\n",
            marker
        ));
        assert!(screen_lock::reason_is_screen_locked(&lock), "{lock}");
    }

    #[test]
    fn only_the_whole_suite_documents_private_items() {
        assert_eq!(doc_args(false), ["doc", "--workspace", "--no-deps"]);
        assert_eq!(
            doc_args(true),
            [
                "doc",
                "--workspace",
                "--no-deps",
                "--document-private-items"
            ]
        );
    }

    #[test]
    fn the_nightly_only_steps_come_last() {
        let night: Vec<&str> = STEPS
            .iter()
            .filter(|s| s.only_at_night.is_some())
            .map(|s| s.name)
            .collect();
        assert_eq!(
            night,
            [
                "managed-edition",
                "sibling-manifests",
                "nightly-network",
                "nightly-drift",
                "duckdb-managed",
                "managed-duckdb-test",
                "duckdb-parity",
                "package-store-selftest"
            ]
        );
        assert!(STEPS[STEPS.len() - night.len()..]
            .iter()
            .all(|s| s.only_at_night.is_some()));
    }

    fn lock_pinning(arc: &str, serde: &str) -> String {
        format!(
            "[[package]]\nname = \"arcform\"\nversion = \"0.3.0\"\nsource = \"git+https://github.com/meridian-online/arcform?rev={arc}#{arc}\"\n\n[[package]]\nname = \"serde\"\nversion = \"{serde}\"\n"
        )
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=test", "-c", "user.email=test@localhost"])
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    /// A repository whose `origin/main` holds `main` as its Cargo.lock and
    /// whose checked-out branch commits `branch` over it.
    fn repo_moving_lock(tag: &str, main: &str, branch: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("arc-move-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(dir.join("Cargo.lock"), main).unwrap();
        git(&dir, &["add", "Cargo.lock"]);
        git(&dir, &["commit", "--quiet", "-m", "main"]);
        git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&dir, &["checkout", "--quiet", "-b", "branch"]);
        std::fs::write(dir.join("Cargo.lock"), branch).unwrap();
        git(
            &dir,
            &["commit", "--quiet", "--allow-empty", "-am", "branch"],
        );
        dir
    }

    /// The nightly-only steps a pull request's gate starts on the tree at
    /// `root`, through the real step table with every step passing.
    fn nightly_steps_gated(root: &Path) -> Vec<&'static str> {
        let mode = crate::runner::RunMode {
            arc_moved: crate::parity_is_due(root),
            ..Default::default()
        };
        crate::runner::run_in_order(STEPS, mode, |_| Ok(()))
            .into_iter()
            .filter(|row| matches!(row.outcome, crate::runner::Outcome::Passed(_)))
            .map(|row| row.name)
            .filter(|name| {
                STEPS
                    .iter()
                    .any(|s| s.name == *name && s.only_at_night.is_some())
            })
            .collect()
    }

    const ARC_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ARC_B: &str = "aaaaaaabbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn a_gate_runs_the_parity_check_when_arc_differs_from_mains() {
        // The two revisions share their first seven characters, so the whole
        // revision has to be what is compared.
        let dir = repo_moving_lock(
            "moved",
            &lock_pinning(ARC_A, "1"),
            &lock_pinning(ARC_B, "1"),
        );
        assert!(matches!(arc_move(&dir), Ok(Some(_))));
        assert_eq!(
            nightly_steps_gated(&dir),
            ["duckdb-managed", "duckdb-parity"]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_gate_leaves_the_parity_check_out_when_cargo_lock_changes_for_another_reason() {
        let dir = repo_moving_lock(
            "serde",
            &lock_pinning(ARC_A, "1"),
            &lock_pinning(ARC_A, "2"),
        );
        assert_eq!(arc_move(&dir), Ok(None));
        assert!(nightly_steps_gated(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn arc_moving_on_main_alone_is_not_the_branchs_move() {
        let dir = repo_moving_lock(
            "behind",
            &lock_pinning(ARC_A, "1"),
            &lock_pinning(ARC_A, "2"),
        );
        git(&dir, &["checkout", "--quiet", "main"]);
        std::fs::write(dir.join("Cargo.lock"), lock_pinning(ARC_B, "1")).unwrap();
        git(&dir, &["commit", "--quiet", "-am", "main moves arc"]);
        git(&dir, &["update-ref", "refs/remotes/origin/main", "main"]);
        git(&dir, &["checkout", "--quiet", "branch"]);
        assert_eq!(arc_move(&dir), Ok(None));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_gate_that_cannot_read_mains_arc_runs_the_parity_check() {
        let dir = repo_moving_lock(
            "unread",
            &lock_pinning(ARC_A, "1"),
            &lock_pinning(ARC_A, "1"),
        );
        git(&dir, &["update-ref", "-d", "refs/remotes/origin/main"]);
        assert!(arc_move(&dir).is_err());
        assert_eq!(
            nightly_steps_gated(&dir),
            ["duckdb-managed", "duckdb-parity"]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn warm_cache_runs_locally_before_the_suite() {
        let at = |name: &str| STEPS.iter().position(|s| s.name == name).expect(name);
        assert!(STEPS[at("warm-cache")].only_in_ci.is_none());
        assert!(at("warm-cache") < at("test-one-thread"));
    }

    #[test]
    fn the_failures_section_is_taken_from_the_log() {
        let with = "running 2 tests\ntest a ... ok\ntest b ... FAILED\n\nfailures:\n\n---- b stdout ----\nthread 'b' panicked at src/lib.rs:3:5:\nassertion failed: the panic message\n\n\nfailures:\n    b\n\ntest result: FAILED. 1 passed; 1 failed\n";
        let excerpt = failure_excerpt(with);
        assert!(excerpt.starts_with("failures:\n\n---- b stdout ----"));
        assert!(excerpt.contains("assertion failed: the panic message"));
        assert!(excerpt.ends_with("test result: FAILED. 1 passed; 1 failed"));
        let without: String = (1..=100).map(|n| format!("line {n}\n")).collect();
        let tail = failure_excerpt(&without);
        assert_eq!(tail.lines().count(), 60);
        assert!(tail.starts_with("line 41\n") && tail.ends_with("line 100"));
    }

    #[test]
    fn a_failed_nextest_run_shows_each_failed_test_and_the_summary() {
        let log = "   Compiling a v0.1.0\n        PASS [   1.0s] (1/3) a::t one\n        FAIL [   0.4s] (2/3) a::t two\n  stdout ───\n\n    running 1 test\n    test two ... FAILED\n\n  stderr ───\n\n    thread 'two' panicked at t.rs:3:5:\n    the message\n\n        PASS [   2.0s] (3/3) a::t three\n     SIGSEGV [   7.3s] (4/4) a::t four\n  stdout ───\n    test four ... ok\n    (test aborted with signal 11: SIGSEGV)\n\n────────────\n     Summary [  10.0s] 4 tests run: 2 passed, 2 failed, 0 skipped\n        FAIL [   0.4s] (2/3) a::t two\n     SIGSEGV [   7.3s] (4/4) a::t four\nerror: test run failed\n";
        let excerpt = failure_excerpt(log);
        assert!(
            excerpt.starts_with("        FAIL [   0.4s] (2/3) a::t two"),
            "{excerpt}"
        );
        assert!(excerpt.contains("the message"));
        assert!(excerpt.contains("(test aborted with signal 11: SIGSEGV)"));
        assert!(!excerpt.contains("a::t one") && !excerpt.contains("a::t three"));
        assert!(!excerpt.contains("────────────"));
        assert!(excerpt.ends_with("error: test run failed"));
    }

    #[test]
    fn a_passed_nextest_run_leaves_a_doctest_failure_to_libtest() {
        let log = "        PASS [   1.0s] (1/1) a::t one\n     Summary [   1.0s] 1 test run: 1 passed, 0 skipped\n   Doc-tests a\nfailures:\n\n---- src/lib.rs - f (line 3) stdout ----\nboom\n\nfailures:\n    src/lib.rs - f (line 3)\n\ntest result: FAILED. 0 passed; 1 failed\n";
        let excerpt = failure_excerpt(log);
        assert!(excerpt.starts_with("failures:\n\n---- src/lib.rs - f (line 3) stdout ----"));
    }

    #[test]
    fn another_nextest_release_is_warned_about() {
        assert_eq!(
            nextest_version_warning(&format!("cargo-nextest {NEXTEST_VERSION} (26ebeda79 2026-11-13)\nrelease: {NEXTEST_VERSION}\n")),
            None
        );
        let warning = nextest_version_warning("cargo-nextest 0.9.200 (abc 2027-01-01)\n").unwrap();
        assert!(warning.contains("0.9.200") && warning.contains(NEXTEST_VERSION));
    }

    #[test]
    fn a_test_run_folder_is_swept_once_its_process_has_ended() {
        let system = std::env::temp_dir().join(format!("xtask-sweep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&system);
        fs::create_dir_all(&system).unwrap();
        let mut ended = Command::new("true").spawn().unwrap();
        let ended_pid = ended.id();
        ended.wait().unwrap();
        let mut live = Command::new("sleep").arg("30").spawn().unwrap();
        let names = [
            format!("{RUN_TMP_PREFIX}{ended_pid}-0"),
            format!("{RUN_TMP_PREFIX}{}-3", live.id()),
            format!("{RUN_TMP_PREFIX}{}-1", std::process::id()),
            format!("{RUN_TMP_PREFIX}{ended_pid}"),
            "bf-scenes-1".to_owned(),
        ];
        for name in &names {
            fs::create_dir_all(system.join(name)).unwrap();
        }
        sweep_run_tmps(&system);
        let kept: Vec<bool> = names.iter().map(|n| system.join(n).exists()).collect();
        let _ = live.kill();
        let _ = live.wait();
        let _ = fs::remove_dir_all(&system);
        assert_eq!(kept, [false, true, true, true, true], "{names:?}");
    }

    #[test]
    fn a_test_run_folder_is_removed_when_the_run_ends() {
        let tmp = RunTmp::make().unwrap();
        let dir = tmp.dir.clone();
        assert!(dir.is_dir());
        assert_eq!(
            run_tmp_pid(&dir.file_name().unwrap().to_string_lossy()),
            Some(std::process::id())
        );
        drop(tmp);
        assert!(!dir.exists());
    }

    #[test]
    fn step_names_are_unique() {
        let mut names: Vec<&str> = STEPS.iter().map(|s| s.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "two steps share a name");
    }

    #[test]
    fn the_executed_count_reads_libtest_summaries_and_nothing_else() {
        let log = "running 7 tests\n\
                   test a ... ok\n\
                   a line that says 9 passed; inside a test's own output\n\
                   test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.10s\n\
                   test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n";
        assert_eq!(executed_count(log), 3);
        assert_eq!(executed_count("test result: ok. 0 passed; 0 failed;\n"), 0);
    }

    #[test]
    fn the_pinned_arc_is_read_from_the_lockfile_and_this_one_has_it() {
        let lock = "[[package]]\nname = \"arc-other\"\nsource = \"git+https://x?rev=aaa#1111111111\"\n\n\
                    [[package]]\nname = \"arcform\"\nversion = \"0.2.0\"\n\
                    source = \"git+https://github.com/meridian-online/arcform?rev=f5f3f07#f5f3f071bd10c04a\"\n";
        assert_eq!(pinned_arc(lock).as_deref(), Some("f5f3f07"));
        assert_eq!(pinned_arc("[[package]]\nname = \"arcform\"\n"), None);
        let ours = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock"))
            .unwrap();
        assert!(pinned_arc(&ours).is_some_and(|sha| sha.len() == 7));
    }

    #[test]
    fn the_findings_are_the_lines_the_tests_mark() {
        let log = "test a ... ok\nopen-analytics: the pinned arc refuses 1 of 25 Protocols\n\
                   a line naming open-analytics: in passing\n\
                   open-analytics: all 24 that parse draw lineage\n";
        assert_eq!(
            findings(log),
            [
                "the pinned arc refuses 1 of 25 Protocols",
                "all 24 that parse draw lineage"
            ]
        );
        // The shape a one-thread `--nocapture` run prints: each test's first
        // line follows libtest's `test <name> ... ` on the same line.
        let real = "test reports_the_shipped_protocols_that_draw_no_lineage ... open-analytics: all 38 that parse draw lineage\n\
                    ok\n\
                    test reports_the_shipped_protocols_the_pinned_arc_refuses ... refused by the pinned arc: datasets/x/arcform.yaml: unknown operator 'dlt'\n\
                    open-analytics: the pinned arc refuses 1 of 39 Protocol(s): datasets/x/arcform.yaml\n\
                    ok\n\
                    test a_name ... a line naming open-analytics: in passing\n";
        assert_eq!(
            findings(real),
            [
                "all 38 that parse draw lineage",
                "the pinned arc refuses 1 of 39 Protocol(s): datasets/x/arcform.yaml"
            ]
        );
    }

    #[test]
    fn output_failed_only_by_screen_lock_classifies_nextest_and_libtest() {
        let nextest_locked = "        FAIL [   0.1s] (1/2) shell::one_window t1\n  stdout ───\n    MeridianApp::headless: the Mac's screen is locked (CGSSessionScreenIsLocked = Yes)\n────────────\n     Summary [   0.2s] 1 test run: 0 passed, 1 failed, 0 skipped\n        FAIL [   0.1s] (1/2) shell::one_window t1\n";
        assert!(output_failed_only_by_screen_lock(nextest_locked));

        let nextest_mixed = "        FAIL [   0.1s] (1/2) shell::one_window t1\n  stdout ───\n    MeridianApp::headless: the Mac's screen is locked (CGSSessionScreenIsLocked = Yes)\n        FAIL [   0.1s] (2/2) engine::sql t2\n  stdout ───\n    assertion failed: left == right\n────────────\n     Summary [   0.2s] 2 tests run: 0 passed, 2 failed, 0 skipped\n        FAIL [   0.1s] (1/2) shell::one_window t1\n        FAIL [   0.1s] (2/2) engine::sql t2\n";
        assert!(!output_failed_only_by_screen_lock(nextest_mixed));

        let libtest_locked = "running 1 test\ntest t1 ... FAILED\n\nfailures:\n\n---- t1 stdout ----\nMeridianApp::headless: the Mac's screen is locked (CGSSessionScreenIsLocked = Yes)\n\nfailures:\n    t1\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;\n";
        assert!(output_failed_only_by_screen_lock(libtest_locked));

        let libtest_mixed = "running 2 tests\ntest t1 ... FAILED\ntest t2 ... FAILED\n\nfailures:\n\n---- t1 stdout ----\nMeridianApp::headless: the Mac's screen is locked (CGSSessionScreenIsLocked = Yes)\n\n---- t2 stdout ----\nassertion failed\n\nfailures:\n    t1\n    t2\n\ntest result: FAILED. 0 passed; 2 failed; 0 ignored;\n";
        assert!(!output_failed_only_by_screen_lock(libtest_mixed));

        assert!(!output_failed_only_by_screen_lock(
            "error[E0425]: cannot find value `x`\n"
        ));
    }

    #[test]
    fn monitored_command_passes_and_reports_nonzero_exit() {
        let ok = run_monitored_with(
            Command::new("true"),
            "true",
            OutputCapture::Tee,
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(20),
            Duration::from_millis(50),
            Duration::from_secs(2),
            || false,
        );
        assert_eq!(ok, Ok(()));

        let err = run_monitored_with(
            Command::new("false"),
            "false",
            OutputCapture::Tee,
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(20),
            Duration::from_millis(50),
            Duration::from_secs(2),
            || false,
        )
        .unwrap_err();
        assert!(err.contains("exited with"), "{err}");
        assert!(!screen_lock::reason_is_screen_locked(&err), "{err}");

        let not_tagged = run_monitored_with(
            Command::new("false"),
            "false",
            OutputCapture::Tee,
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(20),
            Duration::from_millis(50),
            Duration::from_secs(2),
            || true,
        )
        .unwrap_err();
        assert!(not_tagged.contains("exited with"), "{not_tagged}");
        assert!(
            !screen_lock::reason_is_screen_locked(&not_tagged),
            "an immediate non-zero exit without a screen-lock panic must not be downgraded: {not_tagged}"
        );

        let mut lock_panic = Command::new("sh");
        lock_panic.args([
            "-c",
            "printf 'failures:\\n---- t1 stdout ----\\nMeridianApp::headless: the Mac screen is locked (CGSSessionScreenIsLocked = Yes)\\nfailures:\\n    t1\\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;\\n'; exit 101",
        ]);
        let tagged = run_monitored_with(
            lock_panic,
            "locked-test",
            OutputCapture::Tee,
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(20),
            Duration::from_millis(50),
            Duration::from_secs(2),
            || true,
        )
        .unwrap_err();
        assert!(
            screen_lock::reason_is_screen_locked(&tagged),
            "expected screen-lock panic exit while locked to be tagged: {tagged}"
        );

        let mut lock_panic_unlocked = Command::new("sh");
        lock_panic_unlocked.args([
            "-c",
            "printf 'failures:\\n---- t1 stdout ----\\nMeridianApp::headless: the Mac screen is locked (CGSSessionScreenIsLocked = Yes)\\nfailures:\\n    t1\\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;\\n'; exit 101",
        ]);
        let untagged_when_unlocked = run_monitored_with(
            lock_panic_unlocked,
            "locked-test-unlocked",
            OutputCapture::Tee,
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(20),
            Duration::from_millis(50),
            Duration::from_secs(2),
            || false,
        )
        .unwrap_err();
        assert!(
            !screen_lock::reason_is_screen_locked(&untagged_when_unlocked),
            "must not tag when the screen is unlocked: {untagged_when_unlocked}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn monitored_command_does_not_hang_on_orphaned_pipe_holder() {
        let pid_file =
            std::env::temp_dir().join(format!("xtask-orphan-pipe-{}.pid", std::process::id()));
        let _ = fs::remove_file(&pid_file);
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("sleep 60 >&1 & echo $! > \"$1\"; exit 1")
            .arg("sh")
            .arg(&pid_file);
        let started = Instant::now();
        let err = run_monitored_with(
            cmd,
            "orphan-pipe",
            OutputCapture::Tee,
            Duration::from_secs(10),
            Duration::from_secs(10),
            Duration::from_millis(20),
            Duration::from_secs(10),
            Duration::from_millis(200),
            || false,
        )
        .unwrap_err();
        let elapsed = started.elapsed();
        if let Ok(text) = fs::read_to_string(&pid_file) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        let _ = fs::remove_file(&pid_file);
        assert!(err.contains("exited with"), "{err}");
        assert!(
            elapsed < Duration::from_secs(3),
            "orphaned pipe holder delayed return by {elapsed:?}"
        );
    }

    #[test]
    fn monitored_command_classifies_only_appended_bytes_from_log_file() {
        let log_path =
            std::env::temp_dir().join(format!("xtask-log-offset-test-{}.log", std::process::id()));
        let _ = fs::remove_file(&log_path);

        // Case 1: earlier passing output followed by a lock-only failure -> tagged.
        fs::write(&log_path, "test prior ... ok\n").unwrap();
        let open_append = || {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
                .unwrap()
        };
        let mut lock_cmd = Command::new("sh");
        lock_cmd
            .args([
                "-c",
                "printf 'failures:\\n---- t1 stdout ----\\nMeridianApp::headless: locked (CGSSessionScreenIsLocked = Yes)\\nfailures:\\n    t1\\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;\\n'; exit 101",
            ])
            .stdout(open_append())
            .stderr(open_append());
        let tagged = run_monitored_with(
            lock_cmd,
            "log-locked",
            OutputCapture::LogFile(&log_path),
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(20),
            Duration::from_millis(50),
            Duration::from_secs(2),
            || true,
        )
        .unwrap_err();
        assert!(
            screen_lock::reason_is_screen_locked(&tagged),
            "expected log-file lock panic to be tagged: {tagged}"
        );

        // Case 2: earlier log already holds a lock-marked block, but THIS command
        // fails with an ordinary assertion -> must NOT be tagged.
        let mut ordinary_cmd = Command::new("sh");
        ordinary_cmd
            .args([
                "-c",
                "printf 'failures:\\n---- t2 stdout ----\\nassertion failed\\nfailures:\\n    t2\\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;\\n'; exit 101",
            ])
            .stdout(open_append())
            .stderr(open_append());
        let untagged = run_monitored_with(
            ordinary_cmd,
            "log-ordinary",
            OutputCapture::LogFile(&log_path),
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_millis(20),
            Duration::from_millis(50),
            Duration::from_secs(2),
            || true,
        )
        .unwrap_err();
        let _ = fs::remove_file(&log_path);
        assert!(
            !screen_lock::reason_is_screen_locked(&untagged),
            "earlier lock block in the same log file must not tag a later ordinary failure: {untagged}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn descendants_of_walks_the_process_tree_leaves_first() {
        let ps = "  100    1\n  200  100\n  201  100\n  300  200\n  400  999\n";
        assert_eq!(descendants_of(100, ps), vec![300, 201, 200]);
        assert!(descendants_of(400, ps).is_empty());
    }

    #[test]
    fn nextest_step_timeout_scales_with_suite_and_threads() {
        assert_eq!(
            nextest_step_timeout(false, Some(6)),
            Duration::from_secs(60 * 60)
        );
        assert_eq!(
            nextest_step_timeout(true, Some(18)),
            Duration::from_secs(120 * 60)
        );
        assert_eq!(
            nextest_step_timeout(true, None),
            Duration::from_secs(120 * 60)
        );
        assert_eq!(
            nextest_step_timeout(true, Some(6)),
            Duration::from_secs(360 * 60)
        );
    }

    #[cfg(unix)]
    #[test]
    fn monitored_command_times_out_and_kills_its_descendants() {
        let pid_file =
            std::env::temp_dir().join(format!("xtask-tree-test-{}.pid", std::process::id()));
        let _ = fs::remove_file(&pid_file);
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("sleep 60 & echo $! > \"$1\"; wait")
            .arg("sh")
            .arg(&pid_file);
        let err = run_monitored_with(
            cmd,
            "sleep-tree",
            OutputCapture::Tee,
            Duration::from_millis(400),
            Duration::from_secs(60),
            Duration::from_millis(20),
            Duration::from_secs(60),
            Duration::from_millis(200),
            || false,
        )
        .unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        let grandchild: u32 = fs::read_to_string(&pid_file)
            .expect("shell wrote grandchild pid before timeout")
            .trim()
            .parse()
            .expect("grandchild pid is numeric");
        let _ = fs::remove_file(&pid_file);
        // Give the kernel a brief moment to reap the killed grandchild.
        let deadline = Instant::now() + Duration::from_secs(2);
        while process_alive(grandchild) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            !process_alive(grandchild),
            "grandchild {grandchild} survived process-tree termination"
        );
    }

    #[cfg(unix)]
    #[test]
    fn monitored_command_stops_after_sustained_screen_lock() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let started = Instant::now();
        let err = run_monitored_with(
            cmd,
            "sleep 30",
            OutputCapture::Tee,
            Duration::from_secs(30),
            Duration::from_millis(150),
            Duration::from_millis(20),
            Duration::from_millis(25),
            Duration::from_millis(200),
            || true,
        )
        .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "expected fast screen-lock stop, took {:?}",
            started.elapsed()
        );
        assert!(err.contains("CGSSessionScreenIsLocked = Yes"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn monitored_command_ignores_transient_screen_lock() {
        let mut cmd = Command::new("sleep");
        cmd.arg("0.25");
        let mut polls = 0usize;
        let res = run_monitored_with(
            cmd,
            "sleep 0.25",
            OutputCapture::Tee,
            Duration::from_secs(10),
            Duration::from_millis(400),
            Duration::from_millis(20),
            Duration::from_millis(30),
            Duration::from_millis(200),
            || {
                polls += 1;
                polls <= 2
            },
        );
        assert_eq!(res, Ok(()));
    }
}

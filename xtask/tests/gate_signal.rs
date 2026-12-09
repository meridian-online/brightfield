//! End-to-end tests that stopping `cargo xtask gate` with `SIGTERM`,
//! `SIGINT`, `SIGHUP` or `SIGQUIT` terminates its child `cargo xtask ci` and
//! the child's process group, leaves the lane lock free and the DuckDB build
//! record unfinished, cleans up the worktree, and posts a `failure` status on
//! the pull request's head.

#![cfg(unix)]

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const HEAD_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const MAIN_SHA: &str = "fedcba9876543210fedcba9876543210fedcba98";

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("xtask-gate-signal-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn read_stderr(gate: &mut std::process::Child) -> String {
    let mut text = String::new();
    if let Some(mut stderr) = gate.stderr.take() {
        let _ = stderr.read_to_string(&mut text);
    }
    text
}

/// Wait for the stand-in child to publish its PID/PGID line, failing
/// immediately with the gate's stderr if the spawned gate exits early (for
/// example when the Mac's screen is locked and `screen_lock::check_unlocked`
/// refuses to start, preserving `CGSSessionScreenIsLocked = Yes` in the panic
/// message for screen-lock classification).
fn wait_for_ready(cleanup: &mut ProcessCleanup, path: &Path, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path) {
            if text.ends_with('\n') {
                return text;
            }
        }
        if let Some(gate) = cleanup.gate.as_mut() {
            if let Ok(Some(status)) = gate.try_wait() {
                let stderr = read_stderr(gate);
                cleanup.gate = None;
                panic!(
                    "xtask gate exited early ({status}) before writing {}:\n{stderr}",
                    path.display()
                );
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let stderr = if let Some(mut gate) = cleanup.gate.take() {
        let _ = gate.kill();
        let _ = gate.wait();
        read_stderr(&mut gate)
    } else {
        String::new()
    };
    panic!(
        "timed out waiting for {}; xtask gate stderr:\n{stderr}",
        path.display()
    );
}

fn pgid_of(pid: u32) -> u32 {
    let output = Command::new("ps")
        .args(["-o", "pgid=", "-p", &pid.to_string()])
        .output()
        .expect("ps runs");
    assert!(output.status.success(), "ps failed for pid {pid}");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("pgid is a number")
}

fn process_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn group_alive(pgid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &format!("-{pgid}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Build an isolated shim `PATH` and lane directory so the real `xtask gate`
/// binary runs through lane acquisition, backstop, worktree setup, DuckDB
/// settling, `pending` status post, and `run_teed` with a sleeping stand-in
/// child (plus a sleeping grandchild) without touching the real repository,
/// network or user cache.
struct GateHarness {
    dir: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
    lanes: PathBuf,
    slots: PathBuf,
    bin: PathBuf,
    gh_calls: PathBuf,
    ready: PathBuf,
    duckdb: PathBuf,
}

impl GateHarness {
    fn new(tag: &str) -> Self {
        let dir = scratch(tag);
        let home = dir.join("home");
        let tmp = dir.join("tmp");
        let lanes = dir.join("lanes");
        let slots = dir.join("slots");
        let bin = dir.join("bin");
        for path in [&home, &tmp, &lanes, &slots, &bin] {
            fs::create_dir_all(path).unwrap();
        }
        let gh_calls = dir.join("gh.calls");
        let ready = dir.join("child.ready");
        let duckdb = bin.join("duckdb");
        write_executable(&duckdb, "#!/bin/sh\nexit 0\n");

        write_executable(
            &bin.join("gh"),
            &format!(
                r#"#!/bin/sh
echo "$*" >> '{gh_calls}'
if [ "$1" = "pr" ] && [ "$2" = "view" ]; then
    printf '{{"headRefName":"test-branch","headRefOid":"{HEAD_SHA}","headRepository":{{"name":"brightfield"}},"headRepositoryOwner":{{"login":"meridian-online"}}}}\n'
    exit 0
fi
if [ "$1" = "api" ] && [ "$2" = "graphql" ]; then
    printf '{{"data":{{"repository":{{"ref":{{"target":{{"history":{{"nodes":[{{"oid":"{MAIN_SHA}","status":{{"contexts":[{{"context":"nightly-gate","state":"SUCCESS","description":"passed","createdAt":"2099-01-01T00:00:00Z"}}]}}}}]}}}}}}}}}}}}\n'
    exit 0
fi
exit 0
"#,
                gh_calls = gh_calls.display(),
            ),
        );

        write_executable(
            &bin.join("kata"),
            "#!/bin/sh\nprintf '{\"issues\":[]}\\n'\nexit 0\n",
        );

        write_executable(
            &bin.join("rustc"),
            "#!/bin/sh\nprintf 'rustc 1.95.0\\nhost: aarch64-apple-darwin\\n'\nexit 0\n",
        );

        write_executable(
            &bin.join("git"),
            &format!(
                r#"#!/bin/sh
# Skip leading `-C <dir>` and `-c <k=v>` options to find the subcommand.
while [ "$#" -gt 0 ]; do
    case "$1" in
        -C|-c) shift 2 ;;
        *) break ;;
    esac
done
case "$1" in
    fetch|merge|diff|status)
        exit 0
        ;;
    rev-parse)
        case "$2" in
            HEAD:vendor/libduckdb-sys) printf '1111111111111111111111111111111111111111\n' ;;
            *) printf '{MAIN_SHA}\n' ;;
        esac
        exit 0
        ;;
    worktree)
        case "$2" in
            add)
                # `git worktree add --quiet --detach <tree> <head>`
                tree="$5"
                mkdir -p "$tree/scripts" "$tree/vendor/libduckdb-sys"
                printf 'vendored\n' > "$tree/vendor/libduckdb-sys/marker"
                cat > "$tree/scripts/fetch-duckdb-cli.sh" <<'EOF'
#!/bin/sh
if [ "$1" = "--check" ]; then
    exit 0
fi
exit 1
EOF
                chmod 755 "$tree/scripts/fetch-duckdb-cli.sh"
                exit 0
                ;;
            remove)
                # `git worktree remove --force <tree>`
                rm -rf "$4"
                exit 0
                ;;
            prune)
                exit 0
                ;;
        esac
        ;;
esac
exit 0
"#
            ),
        );

        // Stand-in `cargo` for the tree's `cargo xtask ci`: spawns a sleeping
        // grandchild in the same process group, publishes both PIDs and their
        // PGIDs to `ready`, and sleeps until signalled.
        write_executable(
            &bin.join("cargo"),
            &format!(
                r#"#!/bin/sh
sleep 60 &
grandchild=$!
my_pgid=$(ps -o pgid= -p "$$" | tr -d ' ')
gc_pgid=$(ps -o pgid= -p "$grandchild" | tr -d ' ')
printf '%s %s %s %s\n' "$$" "$my_pgid" "$grandchild" "$gc_pgid" > '{ready}.tmp'
mv '{ready}.tmp' '{ready}'
wait "$grandchild"
"#,
                ready = ready.display(),
            ),
        );

        Self {
            dir,
            home,
            tmp,
            lanes,
            slots,
            bin,
            gh_calls,
            ready,
            duckdb,
        }
    }

    fn spawn_gate(&self) -> std::process::Child {
        let base_path = std::env::var("PATH").unwrap_or_default();
        let path = format!("{}:{base_path}", self.bin.display());
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["gate", "99999"])
            .env("HOME", &self.home)
            .env("TMPDIR", &self.tmp)
            .env("MERIDIAN_GATE_LANES_DIR", &self.lanes)
            .env("MERIDIAN_GATE_LANES", "1")
            .env("MERIDIAN_BUILD_SLOTS_DIR", &self.slots)
            .env("ARC_DUCKDB_BIN", &self.duckdb)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("xtask gate spawns")
    }
}

impl Drop for GateHarness {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Ensures neither the spawned gate nor any sleeping stand-in child process
/// group leaks if a test assertion panics before shutdown completes.
struct ProcessCleanup {
    gate: Option<std::process::Child>,
    child_pgid: Option<u32>,
}

impl Drop for ProcessCleanup {
    fn drop(&mut self) {
        if let Some(mut gate) = self.gate.take() {
            let _ = gate.kill();
            let _ = gate.wait();
        }
        if let Some(pgid) = self.child_pgid {
            let _ = Command::new("kill")
                .args(["-KILL", &format!("-{pgid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn assert_signal_stops_gate_and_child_group(tag: &str, signal_flag: &str) {
    let harness = GateHarness::new(tag);
    let mut cleanup = ProcessCleanup {
        gate: Some(harness.spawn_gate()),
        child_pgid: None,
    };
    let gate_pid = cleanup.gate.as_ref().unwrap().id();
    let gate_pgid = pgid_of(gate_pid);

    let line = wait_for_ready(&mut cleanup, &harness.ready, Duration::from_secs(15));
    let nums: Vec<u32> = line
        .split_whitespace()
        .map(|part| part.parse().expect("numeric pid/pgid"))
        .collect();
    assert_eq!(nums.len(), 4, "expected child/pgid/grandchild/pgid: {line}");
    let (child_pid, child_pgid, grandchild_pid, grandchild_pgid) =
        (nums[0], nums[1], nums[2], nums[3]);
    cleanup.child_pgid = Some(child_pgid);

    assert_eq!(
        child_pgid, child_pid,
        "child leads its own process group (pid {child_pid}, pgid {child_pgid})"
    );
    assert_eq!(
        grandchild_pgid, child_pgid,
        "grandchild inherits the child's process group"
    );
    assert_ne!(
        child_pgid, gate_pgid,
        "child process group is separate from the gate's own process group"
    );
    assert!(group_alive(child_pgid), "child group is running");

    let before_signal = fs::read_to_string(&harness.gh_calls).unwrap_or_default();
    assert!(
        before_signal.contains("state=pending"),
        "gate posted pending before running child: {before_signal}"
    );

    let sent = Command::new("kill")
        .args([signal_flag, &gate_pid.to_string()])
        .status()
        .expect("kill sends signal");
    assert!(sent.success(), "kill {signal_flag} {gate_pid} succeeded");

    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = cleanup
            .gate
            .as_mut()
            .unwrap()
            .try_wait()
            .expect("try_wait on gate")
        {
            cleanup.gate = None;
            break status;
        }
        if Instant::now() >= deadline {
            panic!("xtask gate did not exit promptly after {signal_flag}");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    assert!(
        !status.success(),
        "stopped gate exits non-zero (got {status})"
    );

    assert!(
        !group_alive(child_pgid),
        "no process remains in child process group {child_pgid} after {signal_flag}"
    );
    assert!(
        !process_alive(child_pid),
        "child {child_pid} is no longer running"
    );
    assert!(
        !process_alive(grandchild_pid),
        "grandchild {grandchild_pid} is no longer running"
    );

    let gh_log = fs::read_to_string(&harness.gh_calls).unwrap_or_default();
    assert!(
        gh_log.contains("state=failure")
            && gh_log.contains("description=the gate was stopped before its run finished"),
        "gate posted failure status on head after {signal_flag}:\n{gh_log}"
    );

    // The lane's lock is free once the stopped gate exits.
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(harness.lanes.join("1/gate.lock"))
        .expect("lane gate.lock exists");
    lock_file
        .try_lock()
        .expect("lane gate.lock is free after the gate stops");
    drop(lock_file);

    // The DuckDB times record was settled before the run and has NO end
    // timestamp (only `id start owner`), so the next run will not trust a
    // half-built DuckDB.
    let times = fs::read_to_string(harness.lanes.join("1/libduckdb-sys.times"))
        .expect("libduckdb-sys.times was written before the run");
    assert_eq!(
        times.split_whitespace().count(),
        3,
        "stopped gate did not stamp an end time in libduckdb-sys.times: {times:?}"
    );

    // The worktree created for this run was removed on exit.
    let trees_dir = harness.lanes.join("1/trees");
    if trees_dir.exists() {
        let remaining: Vec<_> = fs::read_dir(&trees_dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(
            remaining.is_empty(),
            "worktree was cleaned up after {signal_flag}, found: {remaining:?}"
        );
    }
}

#[test]
fn sigterm_to_gate_stops_child_group_and_posts_failure() {
    assert_signal_stops_gate_and_child_group("sigterm", "-TERM");
}

#[test]
fn sigint_to_gate_stops_child_group_and_posts_failure() {
    assert_signal_stops_gate_and_child_group("sigint", "-INT");
}

#[test]
fn sighup_to_gate_stops_child_group_and_posts_failure() {
    assert_signal_stops_gate_and_child_group("sighup", "-HUP");
}

#[test]
fn sigquit_to_gate_stops_child_group_and_posts_failure() {
    assert_signal_stops_gate_and_child_group("sigquit", "-QUIT");
}

#[test]
fn ignored_sighup_is_preserved_while_sigterm_still_stops_the_group() {
    let harness = GateHarness::new("nohup");
    let base_path = std::env::var("PATH").unwrap_or_default();
    let path = format!("{}:{base_path}", harness.bin.display());
    // Start the gate with SIGHUP set to SIG_IGN (as `nohup` does).
    let gate = Command::new("sh")
        .args(["-c", "trap '' HUP; exec \"$1\" gate 99999", "--"])
        .arg(env!("CARGO_BIN_EXE_xtask"))
        .env("HOME", &harness.home)
        .env("TMPDIR", &harness.tmp)
        .env("MERIDIAN_GATE_LANES_DIR", &harness.lanes)
        .env("MERIDIAN_GATE_LANES", "1")
        .env("MERIDIAN_BUILD_SLOTS_DIR", &harness.slots)
        .env("ARC_DUCKDB_BIN", &harness.duckdb)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("xtask gate spawns with SIGHUP ignored");
    let mut cleanup = ProcessCleanup {
        gate: Some(gate),
        child_pgid: None,
    };
    let gate_pid = cleanup.gate.as_ref().unwrap().id();

    let line = wait_for_ready(&mut cleanup, &harness.ready, Duration::from_secs(15));
    let nums: Vec<u32> = line
        .split_whitespace()
        .map(|part| part.parse().expect("numeric pid/pgid"))
        .collect();
    let child_pgid = nums[1];
    cleanup.child_pgid = Some(child_pgid);

    // Send SIGHUP: because the caller ignored SIGHUP, the gate and its child
    // must keep running and post no failure.
    let sent = Command::new("kill")
        .args(["-HUP", &gate_pid.to_string()])
        .status()
        .expect("kill sends SIGHUP");
    assert!(sent.success());
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        cleanup
            .gate
            .as_mut()
            .unwrap()
            .try_wait()
            .expect("try_wait")
            .is_none(),
        "gate kept running after ignored SIGHUP"
    );
    assert!(
        group_alive(child_pgid),
        "child process group kept running after ignored SIGHUP"
    );
    let gh_after_hup = fs::read_to_string(&harness.gh_calls).unwrap_or_default();
    assert!(
        !gh_after_hup.contains("state=failure"),
        "no failure posted after ignored SIGHUP:\n{gh_after_hup}"
    );

    // SIGTERM was not ignored and must still stop the gate and child group.
    let sent = Command::new("kill")
        .args(["-TERM", &gate_pid.to_string()])
        .status()
        .expect("kill sends SIGTERM");
    assert!(sent.success());
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = cleanup
            .gate
            .as_mut()
            .unwrap()
            .try_wait()
            .expect("try_wait on gate")
        {
            cleanup.gate = None;
            break status;
        }
        if Instant::now() >= deadline {
            panic!("xtask gate did not exit promptly after SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    assert!(!status.success());
    assert!(
        !group_alive(child_pgid),
        "no process remains in child group {child_pgid} after SIGTERM"
    );
    let gh_log = fs::read_to_string(&harness.gh_calls).unwrap_or_default();
    assert!(
        gh_log.contains("state=failure")
            && gh_log.contains("description=the gate was stopped before its run finished"),
        "gate posted failure after SIGTERM:\n{gh_log}"
    );
}

#[test]
fn sigkill_to_gate_process_group_stops_child_group() {
    let harness = GateHarness::new("sigkill");
    let base_path = std::env::var("PATH").unwrap_or_default();
    let path = format!("{}:{base_path}", harness.bin.display());
    // Put the gate in its own process group, as a supervisor using setsid does.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xtask"));
    cmd.args(["gate", "99999"])
        .env("HOME", &harness.home)
        .env("TMPDIR", &harness.tmp)
        .env("MERIDIAN_GATE_LANES_DIR", &harness.lanes)
        .env("MERIDIAN_GATE_LANES", "1")
        .env("MERIDIAN_BUILD_SLOTS_DIR", &harness.slots)
        .env("ARC_DUCKDB_BIN", &harness.duckdb)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut cleanup = ProcessCleanup {
        gate: Some(cmd.spawn().expect("xtask gate spawns in its own group")),
        child_pgid: None,
    };
    let gate_pid = cleanup.gate.as_ref().unwrap().id();
    let gate_pgid = pgid_of(gate_pid);
    assert_eq!(gate_pgid, gate_pid, "gate leads its own process group");

    let line = wait_for_ready(&mut cleanup, &harness.ready, Duration::from_secs(15));
    let nums: Vec<u32> = line
        .split_whitespace()
        .map(|part| part.parse().expect("numeric pid/pgid"))
        .collect();
    let (child_pid, child_pgid, grandchild_pid) = (nums[0], nums[1], nums[2]);
    cleanup.child_pgid = Some(child_pgid);
    assert_ne!(child_pgid, gate_pgid);
    assert!(group_alive(child_pgid));

    // Kill the gate's entire process group with uncatchable SIGKILL.
    let sent = Command::new("kill")
        .args(["-KILL", &format!("-{gate_pgid}")])
        .status()
        .expect("kill -KILL sends signal");
    assert!(sent.success());
    let _ = cleanup.gate.as_mut().unwrap().wait();
    cleanup.gate = None;

    // The pipe-EOF watchdog must tear down the child's process group promptly.
    let deadline = Instant::now() + Duration::from_secs(10);
    while group_alive(child_pgid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        !group_alive(child_pgid),
        "no process remains in child group {child_pgid} after SIGKILL to gate group"
    );
    assert!(
        !process_alive(child_pid),
        "child {child_pid} is no longer running"
    );
    assert!(
        !process_alive(grandchild_pid),
        "grandchild {grandchild_pid} is no longer running"
    );

    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(harness.lanes.join("1/gate.lock"))
        .expect("lane gate.lock exists");
    lock_file
        .try_lock()
        .expect("lane gate.lock is free after SIGKILL");
    drop(lock_file);

    let times = fs::read_to_string(harness.lanes.join("1/libduckdb-sys.times"))
        .expect("libduckdb-sys.times was written before the run");
    assert_eq!(
        times.split_whitespace().count(),
        3,
        "SIGKILLed gate left no end time in libduckdb-sys.times: {times:?}"
    );
}

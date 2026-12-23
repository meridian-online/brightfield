//! The `arc` child is pointed at the `finetype` helper an app bundle carries,
//! and at the FineType model a packaged build's bundle carries.
//!
//! arc runs FineType's command line from `$FINETYPE_BIN`, or `finetype` on the
//! search path when that is unset. The sandboxed Store build cannot reach a
//! `finetype` the analyst installed, so it carries one at
//! `Contents/Helpers/finetype`, beside the DuckDB CLI, and Brightfield names it
//! in the child's environment. Each test lays out a fake bundle whose
//! `Contents/MacOS/brightfield` is a shell script that prints what it was
//! handed, and starts it the way Brightfield starts arc.
//!
//! The model goes by `FINETYPE_MODEL_DIR`, which the FineType extension reads
//! in the DuckDB CLI arc starts: a Protocol that installs the community
//! extension then classifies with the model the bundle holds instead of
//! downloading the same one again.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use brightfield_shell::run::{arc_with_args, Runner, FINETYPE_ENV, MODEL_ENV};

/// The program inside a fake `Brightfield Studio.app` under `root`: a script that
/// prints the `FINETYPE_BIN` it was started with, or `unset`.
fn fake_app(root: &Path) -> PathBuf {
    let contents = root.join("Brightfield Studio.app/Contents");
    std::fs::create_dir_all(contents.join("MacOS")).unwrap();
    let program = contents.join("MacOS/brightfield");
    executable(
        &program,
        "#!/bin/sh\nprintf '%s' \"${FINETYPE_BIN-unset}\"\n",
    );
    program
}

fn executable(path: &Path, script: &str) {
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn arc_is_pointed_at_the_bundled_finetype() {
    let root = tempfile::tempdir().unwrap();
    let program = fake_app(root.path());
    let helpers = root.path().join("Brightfield Studio.app/Contents/Helpers");
    std::fs::create_dir_all(&helpers).unwrap();
    executable(
        &helpers.join("finetype"),
        "#!/bin/sh\necho finetype 0.0.0\n",
    );

    let out = arc_with_args(&Runner::at(&program), root.path(), &["--version"]);

    assert!(out.succeeded, "{out:?}");
    assert_eq!(FINETYPE_ENV, "FINETYPE_BIN");
    let named = PathBuf::from(&out.stdout);
    assert_eq!(
        named.canonicalize().unwrap(),
        helpers.join("finetype").canonicalize().unwrap(),
        "the child was handed {}",
        out.stdout
    );
}

/// Watched redden with `is_file` replaced by `exists`: a directory where the
/// helper would be was then handed to arc as the binary.
#[test]
fn without_a_bundled_finetype_the_child_keeps_what_it_inherits() {
    let root = tempfile::tempdir().unwrap();
    let program = fake_app(root.path());
    // A directory by the helper's name is not a helper.
    std::fs::create_dir_all(
        root.path()
            .join("Brightfield Studio.app/Contents/Helpers/finetype"),
    )
    .unwrap();

    let out = arc_with_args(&Runner::at(&program), root.path(), &["--version"]);

    assert!(out.succeeded, "{out:?}");
    let inherited = std::env::var(FINETYPE_ENV).unwrap_or_else(|_| "unset".to_string());
    assert_eq!(out.stdout, inherited);
}

/// A program at `program` that prints the `FINETYPE_MODEL_DIR` it was started
/// with, or `unset`.
fn prints_model_dir(program: &Path) {
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    executable(
        program,
        "#!/bin/sh\nprintf '%s' \"${FINETYPE_MODEL_DIR-unset}\"\n",
    );
}

/// A FineType bundle at `dir`: the extension in both its shapes, so the bundle
/// is found whichever way this build loads FineType, and a model whose weights
/// are `weights` when given.
fn bundle(dir: &Path, weights: bool) {
    let model = dir.join("model");
    std::fs::create_dir_all(&model).unwrap();
    for file in [
        "finetype.duckdb_extension",
        "finetype.dylib",
        "finetype.duckdb_extension.trailer",
        "taxonomy-schemas.json",
    ] {
        std::fs::write(dir.join(file), b"").unwrap();
    }
    std::fs::write(model.join("label_map.json"), b"[]").unwrap();
    if weights {
        std::fs::write(model.join("model.safetensors"), b"").unwrap();
    }
}

/// The sha256 of an empty file.
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn same_dir(named: &str, expected: &Path) {
    assert_eq!(
        PathBuf::from(named).canonicalize().unwrap(),
        expected.canonicalize().unwrap(),
        "the child was handed {named}"
    );
}

#[test]
fn arc_is_pointed_at_the_model_the_app_bundle_carries() {
    let root = tempfile::tempdir().unwrap();
    let contents = root.path().join("Brightfield Studio.app/Contents");
    let program = contents.join("MacOS/brightfield");
    prints_model_dir(&program);
    bundle(&contents.join("Resources/finetype"), true);

    let out = arc_with_args(&Runner::at(&program), root.path(), &["--version"]);

    assert!(out.succeeded, "{out:?}");
    assert_eq!(MODEL_ENV, "FINETYPE_MODEL_DIR");
    same_dir(&out.stdout, &contents.join("Resources/finetype/model"));
}

/// The Store's helper copy sits in `Contents/Helpers/`, at the depth of
/// `Contents/MacOS/`, and finds the same model.
#[test]
fn the_store_helper_is_pointed_at_the_same_model() {
    let root = tempfile::tempdir().unwrap();
    let contents = root.path().join("Brightfield Studio.app/Contents");
    let helper = contents.join("Helpers/brightfield-helper");
    prints_model_dir(&helper);
    bundle(&contents.join("Resources/finetype"), true);

    let out = arc_with_args(&Runner::at(&helper), root.path(), &["--version"]);

    assert!(out.succeeded, "{out:?}");
    same_dir(&out.stdout, &contents.join("Resources/finetype/model"));
}

#[test]
fn arc_is_pointed_at_the_model_beside_a_tarball_binary() {
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("brightfield/brightfield");
    prints_model_dir(&program);
    bundle(&root.path().join("brightfield/finetype"), true);

    let out = arc_with_args(&Runner::at(&program), root.path(), &["--version"]);

    assert!(out.succeeded, "{out:?}");
    same_dir(&out.stdout, &root.path().join("brightfield/finetype/model"));
}

/// A packaged bundle's manifest records each model file's hash, and a model
/// whose weights it contradicts is not handed on.
#[test]
fn a_model_the_manifest_contradicts_is_not_handed_on() {
    let root = tempfile::tempdir().unwrap();
    let contents = root.path().join("Brightfield Studio.app/Contents");
    let program = contents.join("MacOS/brightfield");
    prints_model_dir(&program);
    let dir = contents.join("Resources/finetype");
    bundle(&dir, true);
    // Truncated weights: not the empty file the manifest recorded.
    std::fs::write(dir.join("model/model.safetensors"), b"partial").unwrap();
    std::fs::write(
        dir.join("bundle-manifest.sha256"),
        format!("{EMPTY_SHA256}  model/model.safetensors\n"),
    )
    .unwrap();

    let out = arc_with_args(&Runner::at(&program), root.path(), &["--version"]);

    assert!(out.succeeded, "{out:?}");
    let inherited = std::env::var(MODEL_ENV).unwrap_or_else(|_| "unset".to_string());
    assert_eq!(out.stdout, inherited, "a damaged model was handed on");
}

/// The same bundle with a manifest its files agree with is handed on.
#[test]
fn a_model_the_manifest_agrees_with_is_handed_on() {
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("brightfield/brightfield");
    prints_model_dir(&program);
    let dir = root.path().join("brightfield/finetype");
    bundle(&dir, true);
    std::fs::write(
        dir.join("bundle-manifest.sha256"),
        format!("{EMPTY_SHA256}  model/model.safetensors\n{EMPTY_SHA256}  finetype.dylib\n"),
    )
    .unwrap();

    let out = arc_with_args(&Runner::at(&program), root.path(), &["--version"]);

    assert!(out.succeeded, "{out:?}");
    same_dir(&out.stdout, &dir.join("model"));
}

/// Watched redden with the weights check removed: a model directory with no
/// weights in it was then handed to the extension in place of the one it
/// would otherwise fetch.
#[test]
fn without_a_bundled_model_the_child_keeps_what_it_inherits() {
    let root = tempfile::tempdir().unwrap();
    let contents = root.path().join("Brightfield Studio.app/Contents");
    let program = contents.join("MacOS/brightfield");
    prints_model_dir(&program);
    bundle(&contents.join("Resources/finetype"), false);

    let out = arc_with_args(&Runner::at(&program), root.path(), &["--version"]);

    assert!(out.succeeded, "{out:?}");
    let inherited = std::env::var(MODEL_ENV).unwrap_or_else(|_| "unset".to_string());
    assert_eq!(out.stdout, inherited);
}

/// Dropping [`brightfield_shell::operation::Descriptions`] while a worker is
/// held inside `verified_model_dir` (blocked reading a FIFO named in the bundle
/// manifest) returns promptly without deadlocking, and dropping while a child
/// process is running kills the child instead of leaving an orphan behind.
#[test]
fn descriptions_drop_cancels_children_and_does_not_block_on_held_model_check() {
    use brightfield_shell::operation::{DescriptionState, Descriptions};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    // Part 1: worker held inside `verified_model_dir` on a FIFO entry in the manifest.
    let root = tempfile::tempdir().unwrap();
    let contents = root.path().join("Brightfield Studio.app/Contents");
    let program = contents.join("MacOS/brightfield");
    prints_model_dir(&program);
    let dir = contents.join("Resources/finetype");
    bundle(&dir, true);

    let fifo = dir.join("model/hold.fifo");
    let mkfifo = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(mkfifo.success(), "mkfifo failed: {mkfifo}");

    std::fs::write(
        dir.join("bundle-manifest.sha256"),
        format!("{EMPTY_SHA256}  model/hold.fifo\n{EMPTY_SHA256}  model/model.safetensors\n"),
    )
    .unwrap();

    // Opening a FIFO for writing blocks until the reader (`verified_model_dir`)
    // opens it for reading, proving the description worker actually reached the
    // model manifest hash before `Descriptions` is dropped.
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let entered_w = Arc::clone(&entered);
    let release_w = Arc::clone(&release);
    let fifo_w = fifo.clone();
    let writer = std::thread::spawn(move || {
        let Ok(_pipe) = std::fs::OpenOptions::new().write(true).open(&fifo_w) else {
            return;
        };
        entered_w.store(true, Ordering::SeqCst);
        while !release_w.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(10));
        }
    });

    let mut cache = Descriptions::default();
    assert_eq!(
        cache.get(&Runner::at(&program), "sort-rows"),
        DescriptionState::Pending
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    while !entered.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "description worker never entered verified_model_dir"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let drop_start = Instant::now();
    drop(cache);
    assert!(
        drop_start.elapsed() < Duration::from_secs(5),
        "Descriptions::drop stalled on a worker held in verified_model_dir ({:?})",
        drop_start.elapsed()
    );

    release.store(true, Ordering::SeqCst);
    let _ = writer.join();

    // Part 2: dropping while a slow child process is running kills the child promptly.
    let slow_root = tempfile::tempdir().unwrap();
    let started_flag = slow_root.path().join("started");
    let pid_file = slow_root.path().join("child.pid");
    let slow_runner = slow_root.path().join("slow-arc");
    executable(
        &slow_runner,
        &format!(
            "#!/bin/sh\necho $$ > \"{}\"\ntouch \"{}\"\nexec sleep 30\n",
            pid_file.display(),
            started_flag.display()
        ),
    );

    let mut slow_cache = Descriptions::default();
    assert_eq!(
        slow_cache.get(&Runner::at(&slow_runner), "filter-rows"),
        DescriptionState::Pending
    );
    let wait_start = Instant::now() + Duration::from_secs(10);
    while !started_flag.is_file() {
        assert!(Instant::now() < wait_start, "slow runner never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let child_pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("pid file written")
        .trim()
        .parse()
        .expect("valid pid");

    let kill_start = Instant::now();
    drop(slow_cache);
    assert!(
        kill_start.elapsed() < Duration::from_secs(5),
        "Descriptions::drop waited for the sleeping child instead of killing it ({:?})",
        kill_start.elapsed()
    );

    // Wait briefly for the OS to reap the killed child, then confirm it is gone.
    let gone_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let alive = std::process::Command::new("kill")
            .args(["-0", &child_pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !alive {
            break;
        }
        assert!(
            Instant::now() < gone_deadline,
            "child pid {child_pid} survived Descriptions::drop"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A single slow or hanging describe ask in [`Descriptions`] does not block a
/// subsequent ask while the worker pool is below its concurrency limit.
#[test]
fn a_slow_describe_does_not_stall_a_later_ask_in_the_pool() {
    use brightfield_shell::operation::{DescriptionState, Descriptions};
    use std::time::{Duration, Instant};

    let root = tempfile::tempdir().unwrap();
    let started_slow = root.path().join("slow.started");
    let slow_runner = root.path().join("slow-arc");
    executable(
        &slow_runner,
        &format!(
            "#!/bin/sh\ntouch \"{}\"\nexec sleep 30\n",
            started_slow.display()
        ),
    );
    let fast_runner = root.path().join("fast-arc");
    executable(
        &fast_runner,
        "#!/bin/sh\necho 'error: fast refusal' >&2\nexit 1\n",
    );

    let mut cache = Descriptions::default();
    // Ask 1: occupies worker 1 and hangs inside `sleep 30`.
    assert_eq!(
        cache.get(&Runner::at(&slow_runner), "filter-rows"),
        DescriptionState::Pending
    );
    let wait_slow = Instant::now() + Duration::from_secs(10);
    while !started_slow.is_file() {
        assert!(Instant::now() < wait_slow, "slow runner never started");
        std::thread::sleep(Duration::from_millis(10));
    }

    // Ask 2: arrives while worker 1 is busy and the queue is empty. The pool
    // must spawn a second worker rather than queuing behind the hung ask.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match cache.get(&Runner::at(&fast_runner), "sort-rows") {
            DescriptionState::Failed(msg) => {
                assert_eq!(msg, "fast refusal");
                break;
            }
            DescriptionState::Pending => {
                assert!(
                    Instant::now() < deadline,
                    "second ask stayed Pending behind the busy first worker"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            DescriptionState::Ready(d) => panic!("unexpected Ready: {d:?}"),
        }
    }
    // Ask 1 is still pending while ask 2 settled.
    assert_eq!(
        cache.get(&Runner::at(&slow_runner), "filter-rows"),
        DescriptionState::Pending
    );
    drop(cache);
}

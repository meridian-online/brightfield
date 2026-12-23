//! End-to-end exit-safety regression tests for `--exit-after-first-frame`.
//!
//! Launches the real `brightfield-shell` executable inside a synthetic
//! `Brightfield Studio.app` bundle whose FineType manifest includes a FIFO under
//! `model/` held open by the test process. That holds the first-frame
//! description worker inside `bundled_model_beside` -> `verified_model_dir`
//! across process exit, proving `--exit-after-first-frame` writes its startup
//! trace and exits 0 without SIGSEGV or hanging.

#![cfg(unix)]

use std::fs::OpenOptions;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use brightfield_shell::startup::CONFIG_DIR_VAR;
use brightfield_shell::startup_trace::{StartupTraceRecord, STARTUP_TRACE_ENV};

/// The sha256 of an empty file.
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn stage_bundle_binary(src: &Path, dst: &Path) {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).expect("create MacOS dir");
    }
    if std::fs::hard_link(src, dst).is_err() {
        std::fs::copy(src, dst).expect("copy brightfield-shell into synthetic bundle");
    }
    std::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o755))
        .expect("set executable permissions");
}

#[test]
fn exits_zero_while_description_worker_is_held_in_model_check() {
    brightfield_render::screen_lock::require_unlocked(
        "exit_after_first_frame::exits_zero_while_description_worker_is_held_in_model_check",
    );

    let root = tempfile::tempdir().expect("tempdir");
    let contents = root.path().join("Brightfield Studio.app/Contents");
    let program = contents.join("MacOS/brightfield");
    stage_bundle_binary(Path::new(env!("CARGO_BIN_EXE_brightfield-shell")), &program);

    let finetype_dir = contents.join("Resources/finetype");
    let model_dir = finetype_dir.join("model");
    std::fs::create_dir_all(&model_dir).expect("create model dir");
    for file in [
        "finetype.duckdb_extension",
        "finetype.dylib",
        "finetype.duckdb_extension.trailer",
        "taxonomy-schemas.json",
    ] {
        std::fs::write(finetype_dir.join(file), b"").expect("write marker file");
    }
    std::fs::write(model_dir.join("label_map.json"), b"[]").expect("write label_map");
    std::fs::write(model_dir.join("model.safetensors"), b"").expect("write weights");

    let fifo = model_dir.join("hold.fifo");
    let mkfifo = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(mkfifo.success(), "mkfifo failed: {mkfifo}");

    std::fs::write(
        finetype_dir.join("bundle-manifest.sha256"),
        format!("{EMPTY_SHA256}  model/hold.fifo\n{EMPTY_SHA256}  model/model.safetensors\n"),
    )
    .expect("write manifest");

    let config_dir = root.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("create config dir");
    std::fs::write(
        config_dir.join("preferences.json"),
        "{\"default_app_asked\": \"declined\"}\n",
    )
    .expect("write preferences");

    let sample_csv = root.path().join("sample.csv");
    std::fs::write(&sample_csv, "id,value\n1,10\n2,20\n3,30\n").expect("write sample.csv");

    let trace_path = root.path().join("startup-trace.json");

    // Hold the FIFO write end open across the entire child lifecycle. On Unix,
    // `open(O_WRONLY)` blocks until a reader opens the FIFO — so `entered`
    // flipping true proves a first-frame description worker actually entered
    // `verified_model_dir` and remained blocked inside it while the process exited.
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let entered_w = Arc::clone(&entered);
    let release_w = Arc::clone(&release);
    let fifo_w = fifo.clone();
    let writer = std::thread::spawn(move || {
        let Ok(_pipe) = OpenOptions::new().write(true).open(&fifo_w) else {
            return;
        };
        entered_w.store(true, Ordering::SeqCst);
        while !release_w.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(10));
        }
    });

    let mut child = Command::new(&program)
        .arg(&sample_csv)
        .arg("--exit-after-first-frame")
        .env(CONFIG_DIR_VAR, &config_dir)
        .env(STARTUP_TRACE_ENV, &trace_path)
        .env_remove("BRIGHTFIELD_PROTOCOL_OFFLINE")
        .env_remove(brightfield_shell::run::RUNNER_ENV)
        .env_remove(brightfield_shell::discovery::DOVETAIL_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn brightfield");

    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        match child.try_wait().expect("poll child") {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    release.store(true, Ordering::SeqCst);
                    // Unblock the writer if the child never opened the FIFO.
                    let _ = OpenOptions::new().read(true).open(&fifo);
                    let _ = writer.join();
                    panic!("brightfield --exit-after-first-frame timed out after 30 s");
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };

    let worker_was_held = entered.load(Ordering::Acquire);
    release.store(true, Ordering::SeqCst);
    if !worker_was_held {
        // Unblock the writer thread cleanly before asserting failure below.
        let _ = OpenOptions::new().read(true).open(&fifo);
    }
    let _ = writer.join();

    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        use std::io::Read as _;
        let _ = pipe.read_to_string(&mut stderr);
    }

    assert!(
        status.success(),
        "expected exit 0 while description worker was held in verified_model_dir, got {status}; stderr:\n{stderr}"
    );
    assert!(
        worker_was_held,
        "test was vacuous: description worker never opened model/hold.fifo inside verified_model_dir"
    );

    let raw = std::fs::read_to_string(&trace_path).expect("startup trace json written");
    let record: StartupTraceRecord = serde_json::from_str(&raw).expect("startup trace json parses");
    assert!(
        record.first_frame_end_ms.is_some(),
        "startup trace missing first_frame_end_ms: {record:?}"
    );
    assert!(
        !record.timed_out,
        "startup trace reported timed_out=true: {record:?}"
    );
}

#[test]
fn ordinary_window_close_exits_zero_with_bundled_model_and_open_csv() {
    brightfield_render::screen_lock::require_unlocked(
        "exit_after_first_frame::ordinary_window_close_exits_zero_with_bundled_model_and_open_csv",
    );

    let root = tempfile::tempdir().expect("tempdir");
    let contents = root.path().join("Brightfield Studio.app/Contents");
    let program = contents.join("MacOS/brightfield");
    stage_bundle_binary(Path::new(env!("CARGO_BIN_EXE_brightfield-shell")), &program);

    let finetype_dir = contents.join("Resources/finetype");
    let model_dir = finetype_dir.join("model");
    std::fs::create_dir_all(&model_dir).expect("create model dir");
    for file in [
        "finetype.duckdb_extension",
        "finetype.dylib",
        "finetype.duckdb_extension.trailer",
        "taxonomy-schemas.json",
    ] {
        std::fs::write(finetype_dir.join(file), b"").expect("write marker file");
    }
    std::fs::write(model_dir.join("label_map.json"), b"[]").expect("write label_map");
    std::fs::write(model_dir.join("model.safetensors"), b"").expect("write weights");
    std::fs::write(
        finetype_dir.join("bundle-manifest.sha256"),
        format!("{EMPTY_SHA256}  model/model.safetensors\n"),
    )
    .expect("write manifest");

    let config_dir = root.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("create config dir");
    std::fs::write(
        config_dir.join("preferences.json"),
        "{\"default_app_asked\": \"declined\"}\n",
    )
    .expect("write preferences");

    let sample_csv = root.path().join("sample.csv");
    std::fs::write(&sample_csv, "id,value\n1,10\n2,20\n3,30\n").expect("write sample.csv");
    let shot_out = root.path().join("close.png");
    let tmp = root.path().join("tmp");
    std::fs::create_dir(&tmp).expect("create the child's temporary folder");

    // `--shot-after 5` closes the window through `ViewportCommand::Close`
    // (the ordinary close path, without `--exit-after-first-frame`) while
    // frame-1 description and DuckDB workers are active.
    let mut child = Command::new(&program)
        .arg(&sample_csv)
        .args(["--shot-after", "5", "--shot-out"])
        .arg(&shot_out)
        .env(CONFIG_DIR_VAR, &config_dir)
        .env("TMPDIR", &tmp)
        .env_remove("BRIGHTFIELD_PROTOCOL_OFFLINE")
        .env_remove(brightfield_shell::run::RUNNER_ENV)
        .env_remove(brightfield_shell::discovery::DOVETAIL_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn brightfield --shot-after 5");

    let generated = tmp.join(format!("brightfield-generated-{}", child.id()));
    let mut generated_seen = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        generated_seen |= generated.is_dir();
        match child.try_wait().expect("poll child") {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("brightfield --shot-after 5 timed out after 30 s");
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };

    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        use std::io::Read as _;
        let _ = pipe.read_to_string(&mut stderr);
    }

    assert!(
        status.success(),
        "ordinary window close exited non-zero ({status}); stderr:\n{stderr}"
    );
    assert!(
        shot_out.is_file(),
        "expected screenshot at {}",
        shot_out.display()
    );
    assert!(
        generated_seen,
        "the window wrote no generated spec to {}",
        generated.display()
    );
    assert!(
        !generated.exists(),
        "the window left {} behind",
        generated.display()
    );
}

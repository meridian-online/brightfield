//! Integration tests for the opt-in startup timing probe (`startup_trace`).

use std::time::Duration;

use brightfield_shell::startup_trace::{
    StartupExitDecision, StartupTrace, STARTUP_TRACE_ENV, STARTUP_TRACE_TIMEOUT_MS_ENV,
};
use serde_json::Value;

#[test]
fn startup_trace_is_noop_when_env_unset() {
    std::env::remove_var(STARTUP_TRACE_ENV);
    std::env::remove_var(STARTUP_TRACE_TIMEOUT_MS_ENV);

    assert!(
        StartupTrace::from_env().is_none(),
        "StartupTrace::from_env must return None when {STARTUP_TRACE_ENV} is unset"
    );

    // An empty value is treated the same as unset.
    std::env::set_var(STARTUP_TRACE_ENV, "");
    assert!(
        StartupTrace::from_env().is_none(),
        "StartupTrace::from_env must return None when {STARTUP_TRACE_ENV} is empty"
    );

    // Setting a real path activates the probe without creating the file before finish_and_write.
    let dir = tempfile::tempdir().expect("temp dir");
    let expected_path = dir.path().join("not-written-yet.json");
    std::env::set_var(STARTUP_TRACE_ENV, &expected_path);
    let active = StartupTrace::from_env();
    std::env::remove_var(STARTUP_TRACE_ENV);
    assert!(
        active.is_some(),
        "StartupTrace::from_env must activate when {STARTUP_TRACE_ENV} names a path"
    );
    assert!(
        !expected_path.exists(),
        "activating StartupTrace::from_env must not create the trace file before finish_and_write"
    );
}

#[test]
fn startup_trace_records_monotonic_milestones_and_content_ready() {
    let dir = tempfile::tempdir().expect("temp dir");
    let trace_path = dir.path().join("trace-file.json");

    let mut trace = StartupTrace::with_timeout(trace_path.clone(), Duration::from_secs(30));
    trace.set_launch_mode("file");
    trace.mark_layout_loaded();
    trace.mark_boot_resolved();
    trace.mark_window_created();
    trace.mark_wgpu_ready();
    trace.mark_engine_ready();
    trace.mark_first_frame_begin();
    trace.mark_first_frame_end();
    trace.mark_content_ready();
    trace
        .finish_and_write(false)
        .expect("finish_and_write should succeed for writable path");

    let raw = std::fs::read_to_string(&trace_path).expect("trace JSON written");
    let json: Value = serde_json::from_str(&raw).expect("valid JSON");

    let ms = |key: &str| -> f64 {
        json.get(key)
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("expected numeric milestone {key} in {json}"))
    };

    let main_enter = ms("main_enter_ms");
    let layout_loaded = ms("layout_loaded_ms");
    let boot_resolved = ms("boot_resolved_ms");
    let window_created = ms("window_created_ms");
    let wgpu_ready = ms("wgpu_ready_ms");
    let engine_ready = ms("engine_ready_ms");
    let first_frame_begin = ms("first_frame_begin_ms");
    let first_frame_end = ms("first_frame_end_ms");
    let content_ready = ms("content_ready_ms");

    assert_eq!(main_enter, 0.0);
    let ordered = [
        main_enter,
        layout_loaded,
        boot_resolved,
        window_created,
        wgpu_ready,
        engine_ready,
        first_frame_begin,
        first_frame_end,
        content_ready,
    ];
    for pair in ordered.windows(2) {
        assert!(
            pair[0] <= pair[1],
            "milestones must be monotonic non-decreasing: {ordered:?}"
        );
    }

    let edition = json
        .get("edition")
        .and_then(Value::as_str)
        .expect("edition string");
    assert!(
        matches!(edition, "full" | "store"),
        "unexpected edition {edition}"
    );
    assert_eq!(
        json.get("launch_mode").and_then(Value::as_str),
        Some("file")
    );
    assert!(
        json.get("rss_mib").is_some(),
        "rss_mib field must be present in trace JSON"
    );
    let commit = json
        .get("commit")
        .and_then(Value::as_str)
        .expect("commit string");
    assert!(!commit.is_empty(), "commit must be non-empty");
    assert_eq!(
        json.get("pid").and_then(Value::as_u64),
        Some(u64::from(std::process::id()))
    );
    assert_eq!(json.get("timed_out").and_then(Value::as_bool), Some(false));

    // Welcome mode leaves engine_ready_ms null and aligns content_ready_ms with first_frame_end_ms.
    let welcome_path = dir.path().join("trace-welcome.json");
    let mut welcome = StartupTrace::with_timeout(welcome_path.clone(), Duration::from_secs(30));
    welcome.set_launch_mode("welcome");
    welcome.mark_layout_loaded();
    welcome.mark_boot_resolved();
    welcome.mark_window_created();
    welcome.mark_wgpu_ready();
    welcome.mark_first_frame_begin();
    welcome.mark_first_frame_end();
    assert!(matches!(
        welcome.poll_frame_exit(true),
        StartupExitDecision::Exit(Ok(()))
    ));
    assert!(
        matches!(
            welcome.poll_frame_exit(true),
            StartupExitDecision::AlreadyFinished
        ),
        "subsequent frames after trace completion must return AlreadyFinished, not Continue"
    );
    let welcome_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&welcome_path).expect("welcome JSON"))
            .expect("valid welcome JSON");
    assert!(welcome_json
        .get("engine_ready_ms")
        .is_some_and(Value::is_null));
    assert_eq!(
        welcome_json.get("content_ready_ms"),
        welcome_json.get("first_frame_end_ms")
    );
    assert_eq!(
        welcome_json.get("timed_out").and_then(Value::as_bool),
        Some(false)
    );
}

#[test]
fn startup_trace_timeout_writes_partial_json_with_timed_out_true() {
    let dir = tempfile::tempdir().expect("temp dir");
    let trace_path = dir.path().join("trace-timeout.json");

    std::env::set_var(STARTUP_TRACE_ENV, &trace_path);
    std::env::set_var(STARTUP_TRACE_TIMEOUT_MS_ENV, "20");
    let mut trace = StartupTrace::from_env().expect("from_env active when env var set");
    std::env::remove_var(STARTUP_TRACE_ENV);
    std::env::remove_var(STARTUP_TRACE_TIMEOUT_MS_ENV);

    trace.set_launch_mode("start");
    trace.mark_layout_loaded();
    trace.mark_boot_resolved();
    trace.mark_window_created();
    trace.mark_wgpu_ready();
    trace.mark_first_frame_begin();
    trace.mark_first_frame_end();

    // With a generous timeout, pending content keeps the exit path waiting and writes nothing.
    let waiting_path = dir.path().join("trace-waiting.json");
    let mut waiting = StartupTrace::with_timeout(waiting_path.clone(), Duration::from_secs(5));
    waiting.set_launch_mode("start");
    waiting.mark_first_frame_begin();
    waiting.mark_first_frame_end();
    assert!(
        matches!(
            waiting.poll_frame_exit(false),
            StartupExitDecision::Continue
        ),
        "pending content before timeout must keep waiting"
    );
    assert!(
        !waiting_path.exists(),
        "trace file must not be written while still waiting"
    );

    std::thread::sleep(Duration::from_millis(35));
    assert!(
        trace.has_timed_out(),
        "has_timed_out must fire once the configured timeout elapses"
    );
    let decision = trace.poll_frame_exit(false);
    assert!(
        matches!(decision, StartupExitDecision::Exit(Ok(()))),
        "timeout must flush partial JSON and request exit, got {decision:?}"
    );

    let raw = std::fs::read_to_string(&trace_path).expect("partial trace JSON written on timeout");
    let json: Value = serde_json::from_str(&raw).expect("valid JSON");
    assert_eq!(json.get("timed_out").and_then(Value::as_bool), Some(true));
    assert!(
        json.get("content_ready_ms").is_some_and(Value::is_null),
        "timed-out trace must leave content_ready_ms null"
    );
    assert!(
        json.get("first_frame_end_ms")
            .and_then(Value::as_f64)
            .is_some(),
        "timed-out trace must preserve milestones recorded before timeout"
    );
    assert!(
        json.get("layout_loaded_ms")
            .and_then(Value::as_f64)
            .is_some(),
        "timed-out trace must preserve layout_loaded_ms"
    );
}

#[test]
fn startup_trace_unwritable_path_returns_explicit_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    // A regular file where a parent directory is required fails deterministically
    // across users and platforms (matching unwritable container / EPERM failure modes).
    let blocker = dir.path().join("not-a-directory");
    std::fs::write(&blocker, b"blocker").expect("create blocker file");
    let unwritable = blocker.join("trace.json");

    let mut trace = StartupTrace::with_timeout(unwritable.clone(), Duration::from_secs(30));
    trace.mark_layout_loaded();
    let err = trace
        .finish_and_write(false)
        .expect_err("unwritable trace path must return Err, not succeed silently");
    assert!(
        err.contains("trace.json"),
        "error should name the failed trace path, got: {err}"
    );
}

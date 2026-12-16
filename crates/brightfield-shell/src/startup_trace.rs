//! Opt-in, zero-overhead-when-disabled startup timing probe.
//!
//! Activated when [`STARTUP_TRACE_ENV`] (`BRIGHTFIELD_STARTUP_TRACE`) is set to a
//! non-empty file path. When unset or empty, [`StartupTrace::from_env`] returns `None`
//! (`startup_trace_is_noop_when_env_unset` in `tests/startup_trace.rs`).
//!
//! Used by `brightfield-bench --suite cold-launch` to measure monotonic startup milestones
//! across both Full and Mac App Store `.app` bundles.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Environment variable that enables startup tracing and names the output JSON path.
pub const STARTUP_TRACE_ENV: &str = "BRIGHTFIELD_STARTUP_TRACE";

/// Optional environment variable overriding the safety timeout in milliseconds (default 30 000 ms).
pub const STARTUP_TRACE_TIMEOUT_MS_ENV: &str = "BRIGHTFIELD_STARTUP_TRACE_TIMEOUT_MS";

/// Default safety timeout before `--exit-after-first-frame` flushes partial milestones and exits.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Serialised JSON payload written by [`StartupTrace::finish_and_write`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupTraceRecord {
    /// Entry into `main()` (always `0.0`).
    pub main_enter_ms: f64,
    /// Elapsed ms after [`crate::startup::boot_layout`].
    pub layout_loaded_ms: Option<f64>,
    /// Elapsed ms after [`crate::startup::opening_boot`].
    pub boot_resolved_ms: Option<f64>,
    /// Elapsed ms when the OS window handle is created and handed to eframe's creator closure.
    pub window_created_ms: Option<f64>,
    /// Elapsed ms when the shared wgpu device/surface and Vello renderer are ready.
    pub wgpu_ready_ms: Option<f64>,
    /// Elapsed ms when the first DuckDB session / semantic type init completed, or `null` when
    /// deferred (such as on the Welcome door).
    pub engine_ready_ms: Option<f64>,
    /// Elapsed ms at the start of the first painted frame.
    pub first_frame_begin_ms: Option<f64>,
    /// Elapsed ms at the end of the first painted frame.
    pub first_frame_end_ms: Option<f64>,
    /// Elapsed ms when target launch content has painted (`first_frame_end_ms` for `welcome`, or
    /// the first frame after an opened CSV or Protocol finishes loading and renders).
    pub content_ready_ms: Option<f64>,
    /// Edition label (`"full"` or `"store"`).
    pub edition: String,
    /// Launch mode (`"welcome"`, `"file"`, `"protocol"`, or `"start"`).
    pub launch_mode: String,
    /// Process resident set size in MiB sampled after milestones finish, or `null` when unavailable.
    pub rss_mib: Option<f64>,
    /// Short git commit embedded at compile time (or `"unknown"`).
    pub commit: String,
    /// Process identifier of the traced launch.
    pub pid: u32,
    /// Whether the safety timeout expired before `content_ready_ms` was reached.
    pub timed_out: bool,
}

/// Action returned by [`StartupTrace::poll_frame_exit`] at the end of each frame.
#[derive(Debug)]
pub enum StartupExitDecision {
    /// Keep rendering until content is ready or the safety timeout fires.
    Continue,
    /// Trace has just been finalised (either on content ready or timeout); exit if requested.
    Exit(Result<(), String>),
    /// Trace was already finalised on an earlier frame; do not write again or request repaints.
    AlreadyFinished,
}

/// Monotonic startup milestone recorder for a single process launch.
#[derive(Debug)]
pub struct StartupTrace {
    path: PathBuf,
    start: Instant,
    timeout: Duration,
    launch_mode: String,
    layout_loaded_ms: Option<f64>,
    boot_resolved_ms: Option<f64>,
    window_created_ms: Option<f64>,
    wgpu_ready_ms: Option<f64>,
    engine_ready_ms: Option<f64>,
    first_frame_begin_ms: Option<f64>,
    first_frame_end_ms: Option<f64>,
    content_ready_ms: Option<f64>,
    finished: bool,
}

impl StartupTrace {
    /// Read [`STARTUP_TRACE_ENV`] (and optional [`STARTUP_TRACE_TIMEOUT_MS_ENV`]).
    ///
    /// Returns `None` with zero filesystem I/O when [`STARTUP_TRACE_ENV`] is unset or empty.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let raw_path = std::env::var_os(STARTUP_TRACE_ENV)?;
        if raw_path.is_empty() {
            return None;
        }
        let timeout = std::env::var(STARTUP_TRACE_TIMEOUT_MS_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(DEFAULT_TIMEOUT, Duration::from_millis);
        Some(Self::with_timeout(PathBuf::from(raw_path), timeout))
    }

    /// Construct a trace writing to `path` with an explicit safety `timeout`.
    #[must_use]
    pub fn with_timeout(path: PathBuf, timeout: Duration) -> Self {
        Self {
            path,
            start: Instant::now(),
            timeout,
            launch_mode: "welcome".to_string(),
            layout_loaded_ms: None,
            boot_resolved_ms: None,
            window_created_ms: None,
            wgpu_ready_ms: None,
            engine_ready_ms: None,
            first_frame_begin_ms: None,
            first_frame_end_ms: None,
            content_ready_ms: None,
            finished: false,
        }
    }

    /// Configured safety timeout.
    #[must_use]
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Whether the safety timeout has elapsed since `main()` entry.
    #[must_use]
    pub fn has_timed_out(&self) -> bool {
        self.start.elapsed() >= self.timeout
    }

    /// Whether [`Self::finish_and_write`] has already been called.
    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Current launch mode label (`"welcome"`, `"file"`, `"protocol"`, or `"start"`).
    #[must_use]
    pub fn launch_mode(&self) -> &str {
        &self.launch_mode
    }

    /// Set the launch mode label recorded in the JSON output.
    pub fn set_launch_mode(&mut self, mode: impl Into<String>) {
        self.launch_mode = mode.into();
    }

    /// Whether `engine_ready_ms` has already been recorded.
    #[must_use]
    pub const fn has_engine_ready(&self) -> bool {
        self.engine_ready_ms.is_some()
    }

    /// Record completion of [`crate::startup::boot_layout`].
    pub fn mark_layout_loaded(&mut self) {
        if self.layout_loaded_ms.is_none() {
            self.layout_loaded_ms = Some(self.elapsed_ms());
        }
    }

    /// Record completion of [`crate::startup::opening_boot`].
    pub fn mark_boot_resolved(&mut self) {
        if self.boot_resolved_ms.is_none() {
            self.boot_resolved_ms = Some(self.elapsed_ms());
        }
    }

    /// Record creation of the OS window handle.
    pub fn mark_window_created(&mut self) {
        if self.window_created_ms.is_none() {
            self.window_created_ms = Some(self.elapsed_ms());
        }
    }

    /// Record initialisation of the wgpu device/surface and Vello renderer.
    pub fn mark_wgpu_ready(&mut self) {
        if self.wgpu_ready_ms.is_none() {
            self.wgpu_ready_ms = Some(self.elapsed_ms());
        }
    }

    /// Record completion of the first DuckDB session / semantic type source init.
    pub fn mark_engine_ready(&mut self) {
        if self.engine_ready_ms.is_none() {
            self.engine_ready_ms = Some(self.elapsed_ms());
        }
    }

    /// Record the start of the first painted frame.
    pub fn mark_first_frame_begin(&mut self) {
        if self.first_frame_begin_ms.is_none() {
            self.first_frame_begin_ms = Some(self.elapsed_ms());
        }
    }

    /// Record the end of the first painted frame.
    pub fn mark_first_frame_end(&mut self) {
        if self.first_frame_end_ms.is_none() {
            self.first_frame_end_ms = Some(self.elapsed_ms());
        }
    }

    /// Record the end of the first frame whose target content painted.
    pub fn mark_content_ready(&mut self) {
        if self.content_ready_ms.is_none() {
            let now = self.elapsed_ms();
            let floor = self.first_frame_end_ms.unwrap_or(0.0);
            self.content_ready_ms = Some(now.max(floor));
        }
    }

    /// Evaluate the end-of-frame completion / timeout check used by `--exit-after-first-frame`.
    ///
    /// - When `content_ready` is `true`, marks `content_ready_ms` (matching `first_frame_end_ms`
    ///   verbatim on `"welcome"`) and flushes JSON with `timed_out: false`.
    /// - Otherwise, when [`Self::has_timed_out`] fires, flushes partial milestones with
    ///   `timed_out: true` so automated launch loops exit cleanly
    ///   (`startup_trace_timeout_writes_partial_json_with_timed_out_true` in
    ///   `tests/startup_trace.rs`).
    pub fn poll_frame_exit(&mut self, content_ready: bool) -> StartupExitDecision {
        if self.finished {
            return StartupExitDecision::AlreadyFinished;
        }
        if content_ready {
            if self.launch_mode == "welcome" {
                self.content_ready_ms = self.first_frame_end_ms.or_else(|| Some(self.elapsed_ms()));
            } else {
                self.mark_content_ready();
            }
            return StartupExitDecision::Exit(self.finish_and_write(false));
        }
        if self.has_timed_out() {
            return StartupExitDecision::Exit(self.finish_and_write(true));
        }
        StartupExitDecision::Continue
    }

    /// Finalise the trace record and write pretty-printed JSON to the configured path.
    ///
    /// # Errors
    ///
    /// Returns an explicit error naming the destination path if the parent directory cannot be
    /// created or the file cannot be written (for example on sandbox `EPERM`).
    pub fn finish_and_write(&mut self, timed_out: bool) -> Result<(), String> {
        self.finished = true;
        let record = StartupTraceRecord {
            main_enter_ms: 0.0,
            layout_loaded_ms: self.layout_loaded_ms,
            boot_resolved_ms: self.boot_resolved_ms,
            window_created_ms: self.window_created_ms,
            wgpu_ready_ms: self.wgpu_ready_ms,
            engine_ready_ms: self.engine_ready_ms,
            first_frame_begin_ms: self.first_frame_begin_ms,
            first_frame_end_ms: self.first_frame_end_ms,
            content_ready_ms: self.content_ready_ms,
            edition: edition_label().to_string(),
            launch_mode: self.launch_mode.clone(),
            rss_mib: current_rss_mib(),
            commit: build_commit().to_string(),
            pid: std::process::id(),
            timed_out,
        };
        write_record(&self.path, &record)
    }

    fn elapsed_ms(&self) -> f64 {
        round3(self.start.elapsed().as_secs_f64() * 1000.0)
    }
}

/// Edition string recorded in startup traces (`"full"` or `"store"`).
#[must_use]
pub fn edition_label() -> &'static str {
    match crate::edition::current() {
        crate::edition::Edition::Full => "full",
        crate::edition::Edition::Managed => "store",
    }
}

/// Short git commit embedded by `build.rs`, or `"unknown"`.
#[must_use]
pub fn build_commit() -> &'static str {
    option_env!("BRIGHTFIELD_GIT_COMMIT").unwrap_or("unknown")
}

fn write_record(path: &Path, record: &StartupTraceRecord) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create startup trace dir {}: {e}", path.display()))?;
    }
    let json = serde_json::to_string_pretty(record)
        .map_err(|e| format!("serialise startup trace {}: {e}", path.display()))?;
    std::fs::write(path, format!("{json}\n"))
        .map_err(|e| format!("write startup trace {}: {e}", path.display()))
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Best-effort resident set size of the current process in MiB, sampled only after milestones
/// finish so it adds zero overhead to startup timings.
fn current_rss_mib() -> Option<f64> {
    let bytes = rss_bytes()?;
    Some((bytes as f64 / (1024.0 * 1024.0) * 100.0).round() / 100.0)
}

fn rss_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        parse_status_vmrss_kib(&text).map(|kib| kib * 1024)
    }
    #[cfg(target_os = "macos")]
    {
        let pid = std::process::id().to_string();
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &pid])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8(out.stdout).ok()?;
        parse_ps_rss_kib(&text).map(|kib| kib * 1024)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_status_vmrss_kib(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_ps_rss_kib(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse::<u64>().ok()
}

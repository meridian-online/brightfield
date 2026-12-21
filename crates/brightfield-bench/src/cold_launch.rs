//! Cold `.app` launch benchmark suite (`brightfield-bench/cold-launch/1`).
//!
//! Invokes a packaged Full or Mac App Store `.app` bundle's `Contents/MacOS/<exec>` directly
//! with `BRIGHTFIELD_STARTUP_TRACE` and `--exit-after-first-frame` across `welcome`, `file`,
//! and `start` modes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use brightfield_shell::startup_trace::{
    StartupTraceRecord, STARTUP_TRACE_ENV, STARTUP_TRACE_TIMEOUT_MS_ENV,
};
use serde::Serialize;

use crate::data;
use crate::machine::MachineProfile;
use crate::stats::Stats;

/// Schema identifier for cold-launch records.
pub const COLD_LAUNCH_SCHEMA: &str = "brightfield-bench/cold-launch/1";

/// Subdirectory under `--out-dir` where cold-launch records are written.
const COLD_LAUNCH_SUBDIR: &str = "cold-launch";

/// Default number of launches per mode (`--quick` uses [`QUICK_REPEATS`]).
pub const DEFAULT_REPEATS: usize = 10;

/// Quick-mode launches per mode (run 1 plus runs 2..3).
pub const QUICK_REPEATS: usize = 3;

/// Outer watchdog timeout per subprocess launch (in addition to the shell's 30 s trace timeout)
/// so an uninstrumented binary that ignores `--exit-after-first-frame` cannot hang the runner.
const OUTER_LAUNCH_TIMEOUT: Duration = Duration::from_secs(45);

/// Mac App Store bundle identifier (see `packaging/Info.plist` and `scripts/package-store.sh`).
const STORE_BUNDLE_ID: &str = "online.meridian.brightfield";

/// Parsed bundle identity and sandbox detection result for an `.app` bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleInfo {
    pub app_path: PathBuf,
    pub executable_path: PathBuf,
    pub bundle_name: String,
    pub bundle_id: String,
    pub sandboxed: bool,
    pub edition: &'static str,
}

/// Staged config, trace directory, and input fixtures prepared for a cold-launch run.
#[derive(Debug, Clone)]
pub struct StagingLayout {
    pub root: PathBuf,
    pub config_dir: PathBuf,
    pub traces_dir: PathBuf,
    pub sample_csv: PathBuf,
    pub start_dir: PathBuf,
}

impl StagingLayout {
    /// Path to the staged pre-run `usgs-earthquakes-2025/arcform.yaml` manifest.
    #[must_use]
    pub fn start_manifest(&self) -> PathBuf {
        self.start_dir.join("arcform.yaml")
    }
}

/// Configuration for [`run_with_options`].
pub struct ColdLaunchOptions<'a> {
    pub app_path: &'a Path,
    pub repeats: usize,
    pub out_dir: &'a Path,
    pub repo_root: &'a Path,
    pub machine: MachineProfile,
    pub label: Option<&'a str>,
    pub home_dir: Option<&'a Path>,
    pub temp_root: &'a Path,
}

/// Summary milestone statistics over warm OS page-cache repeats (runs 2..N).
#[derive(Debug, Clone, Serialize)]
pub struct WarmMilestoneStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout_loaded_ms: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boot_resolved_ms: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_created_ms: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wgpu_ready_ms: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_ready_ms: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_frame_begin_ms: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_frame_end_ms: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_ready_ms: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rss_mib: Option<Stats>,
}

/// Measured launches for a single launch mode (`welcome`, `file`, or `start`).
#[derive(Debug, Clone, Serialize)]
pub struct ModeResult {
    pub launch_mode: String,
    pub edition: String,
    pub timed_out: bool,
    pub run_1: StartupTraceRecord,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs_2_to_n: Option<WarmMilestoneStats>,
    pub all_runs: Vec<StartupTraceRecord>,
}

/// Top-level `brightfield-bench/cold-launch/1` JSON record.
#[derive(Debug, Clone, Serialize)]
pub struct ColdLaunchRecord {
    pub schema: &'static str,
    pub suite: &'static str,
    pub machine: MachineProfile,
    pub bundle_name: String,
    pub bundle_id: String,
    pub edition: String,
    pub sandboxed: bool,
    pub repeats: usize,
    pub methodology: Vec<String>,
    pub modes: Vec<ModeResult>,
}

/// Inspect `<app_path>/Contents/Info.plist` (and code-signature entitlements on macOS) to
/// resolve the bundle's executable, identifier, and whether it runs under App Sandbox.
///
/// # Errors
///
/// Returns an error if `Info.plist` or the bundle executable cannot be read or if
/// `CFBundleIdentifier` is absent.
pub fn detect_bundle_info(app_path: &Path) -> Result<BundleInfo, String> {
    let plist_path = app_path.join("Contents/Info.plist");
    let plist_text = std::fs::read_to_string(&plist_path)
        .map_err(|e| format!("read {}: {e}", plist_path.display()))?;
    let bundle_id = plist_string_value(&plist_text, "CFBundleIdentifier")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("CFBundleIdentifier missing in {}", plist_path.display()))?;
    let executable = plist_string_value(&plist_text, "CFBundleExecutable")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "brightfield".to_string());
    let executable_path = app_path.join("Contents/MacOS").join(&executable);
    if !executable_path.is_file() {
        return Err(format!(
            "bundle executable missing at {}",
            executable_path.display()
        ));
    }
    let sandboxed = bundle_id == STORE_BUNDLE_ID || has_app_sandbox_entitlement(app_path);
    let edition = if sandboxed { "store" } else { "full" };
    let bundle_name = app_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Brightfield.app".to_string());
    Ok(BundleInfo {
        app_path: app_path.to_path_buf(),
        executable_path,
        bundle_name,
        bundle_id,
        sandboxed,
        edition,
    })
}

/// Stage config (`preferences.json` with default-app offer pre-dismissed), trace directory,
/// deterministic CSV fixture, and a pre-run copy of `examples/starts/usgs-earthquakes-2025`.
///
/// For sandboxed Store bundles, everything lands under
/// `~/Library/Containers/<bundle-id>/Data/tmp/perf-bench/`; for unsandboxed Full bundles,
/// staging lands under `temp_root`.
///
/// # Errors
///
/// Returns an error if the container/staging directories, CSV fixture, or pre-run start database
/// cannot be prepared.
pub fn prepare_staging(
    bundle: &BundleInfo,
    repo_root: &Path,
    home_dir: Option<&Path>,
    temp_root: &Path,
) -> Result<StagingLayout, String> {
    let base_root = if bundle.sandboxed {
        let home = home_dir.ok_or_else(|| {
            "HOME is required to stage sandboxed Store bundle files inside ~/Library/Containers"
                .to_string()
        })?;
        let container_data = home
            .join("Library/Containers")
            .join(&bundle.bundle_id)
            .join("Data");
        if cfg!(target_os = "macos") && !container_data.is_dir() {
            // Mirror `scripts/sandbox-measure.sh`: a quick `--version` launch materialises the
            // App Sandbox container directory on a fresh machine before staging writes into it.
            let _ = Command::new(&bundle.executable_path)
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        container_data.join("tmp/perf-bench")
    } else {
        temp_root.to_path_buf()
    };

    let root = base_root.join(format!("brightfield-cold-launch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let config_dir = root.join("config");
    let traces_dir = root.join("traces");
    let fixtures_dir = root.join("fixtures");
    let start_dir = root.join("starts/usgs-earthquakes-2025");

    for dir in [&config_dir, &traces_dir, &fixtures_dir] {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("create staging dir {}: {e}", dir.display()))?;
    }

    // Pre-dismiss the first-launch default-app offer so macOS never pops an interactive dialog.
    let prefs_path = config_dir.join("preferences.json");
    std::fs::write(&prefs_path, "{\"default_app_asked\": \"declined\"}\n")
        .map_err(|e| format!("write {}: {e}", prefs_path.display()))?;

    let sample_csv = fixtures_dir.join("sample.csv");
    write_sample_csv(&sample_csv)?;

    let source_start = repo_root.join("examples/starts/usgs-earthquakes-2025");
    if !source_start.is_dir() {
        return Err(format!(
            "bundled start directory missing at {}",
            source_start.display()
        ));
    }
    copy_dir_recursive(&source_start, &start_dir)?;
    let _ = pre_run_staged_start(&start_dir)?;

    Ok(StagingLayout {
        root,
        config_dir,
        traces_dir,
        sample_csv,
        start_dir,
    })
}

/// Run the cold-launch suite against `app_path` with `repeats` launches per mode (`welcome`,
/// `file`, `start`), writing `brightfield-bench/cold-launch/1` JSON and Markdown under
/// `<out_dir>/cold-launch/`.
///
/// # Errors
///
/// Returns an error if the bundle is invalid, staging fails, or any launch fails to emit a valid
/// startup trace JSON file.
#[cfg_attr(not(test), allow(dead_code))]
pub fn run(app_path: &Path, repeats: usize, out_dir: &Path) -> Result<ColdLaunchRecord, String> {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crate lives two levels under repo root")
        .to_path_buf();
    let gen_conn = duckdb::Connection::open_in_memory().map_err(|e| format!("duckdb: {e}"))?;
    let machine = MachineProfile::collect(data::duckdb_version(&gen_conn));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let temp_root = std::env::temp_dir();
    let (record, _) = run_with_options(ColdLaunchOptions {
        app_path,
        repeats,
        out_dir,
        repo_root: &repo_root,
        machine,
        label: None,
        home_dir: home.as_deref(),
        temp_root: &temp_root,
    })?;
    Ok(record)
}

/// Full entry point allowing callers and tests to supply `repo_root`, `machine`, `label`, and
/// staging roots explicitly.
///
/// # Errors
///
/// Returns an error if `repeats == 0`, bundle inspection or staging fails, or any launch fails
/// (including failing fast on launch 1 if no trace file is written).
pub fn run_with_options(
    opts: ColdLaunchOptions<'_>,
) -> Result<(ColdLaunchRecord, Vec<PathBuf>), String> {
    if opts.repeats == 0 {
        return Err("cold-launch repeats must be at least 1".to_string());
    }
    let bundle = detect_bundle_info(opts.app_path)?;
    let staging = prepare_staging(&bundle, opts.repo_root, opts.home_dir, opts.temp_root)?;
    let start_manifest = staging.start_manifest();

    let run_result = (|| -> Result<Vec<ModeResult>, String> {
        let mode_specs: [(&str, Option<&Path>); 3] = [
            ("welcome", None),
            ("file", Some(staging.sample_csv.as_path())),
            ("start", Some(start_manifest.as_path())),
        ];
        let mut modes = Vec::with_capacity(mode_specs.len());
        for (mode_name, positional_arg) in mode_specs {
            eprintln!(
                "cold-launch [{} / {}] {} x{} ...",
                bundle.edition, bundle.bundle_id, mode_name, opts.repeats
            );
            let mode_result = run_mode(
                &bundle,
                &staging,
                mode_name,
                positional_arg,
                opts.repeats,
                OUTER_LAUNCH_TIMEOUT,
            )?;
            modes.push(mode_result);
        }
        Ok(modes)
    })();

    // Clean up our run-specific staging directory regardless of success or failure.
    let _ = std::fs::remove_dir_all(&staging.root);

    let modes = run_result?;
    let record = ColdLaunchRecord {
        schema: COLD_LAUNCH_SCHEMA,
        suite: "cold-launch",
        machine: opts.machine,
        bundle_name: bundle.bundle_name,
        bundle_id: bundle.bundle_id,
        edition: bundle.edition.to_string(),
        sandboxed: bundle.sandboxed,
        repeats: opts.repeats,
        methodology: cold_launch_methodology(),
        modes,
    };

    let written = write_outputs(&record, opts.out_dir, opts.label)?;
    Ok((record, written))
}

fn run_mode(
    bundle: &BundleInfo,
    staging: &StagingLayout,
    mode_name: &str,
    positional_arg: Option<&Path>,
    repeats: usize,
    watchdog: Duration,
) -> Result<ModeResult, String> {
    let mut runs = Vec::with_capacity(repeats);
    for run_idx in 1..=repeats {
        // Clear saved layout before each launch so run k never restores state written by run k-1,
        // while keeping `preferences.json` (default_app_asked = declined) intact.
        let _ = std::fs::remove_file(staging.config_dir.join("workspace-layout.json"));

        let trace_path = staging
            .traces_dir
            .join(format!("{mode_name}-run-{run_idx}.json"));
        let stderr_path = staging
            .traces_dir
            .join(format!("{mode_name}-run-{run_idx}.stderr"));
        let _ = std::fs::remove_file(&trace_path);
        let _ = std::fs::remove_file(&stderr_path);
        let stderr_file = std::fs::File::create(&stderr_path)
            .map_err(|e| format!("create {}: {e}", stderr_path.display()))?;

        let mut cmd = Command::new(&bundle.executable_path);
        if let Some(arg) = positional_arg {
            cmd.arg(arg);
        }
        cmd.arg("--exit-after-first-frame")
            .env(
                brightfield_shell::startup::CONFIG_DIR_VAR,
                &staging.config_dir,
            )
            .env(STARTUP_TRACE_ENV, &trace_path)
            .env_remove("BRIGHTFIELD_PROTOCOL_OFFLINE")
            .env_remove(brightfield_shell::run::RUNNER_ENV)
            .env_remove(brightfield_shell::discovery::DOVETAIL_ENV)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_file));

        let status = run_child_with_timeout(cmd, watchdog, bundle).map_err(|e| {
            format!(
                "cold-launch {mode_name} launch {run_idx} failed ({}): {e}",
                bundle.executable_path.display()
            )
        })?;
        let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();

        if !trace_path.is_file() {
            let detail = stderr.trim();
            return Err(format!(
                "cold-launch {mode_name} launch {run_idx} exited ({status}) without writing trace \
                 file {} (check that the bundle carries the startup trace probe and can write to \
                 the trace path){}",
                trace_path.display(),
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        }

        let raw = std::fs::read_to_string(&trace_path)
            .map_err(|e| format!("read trace {}: {e}", trace_path.display()))?;
        let parsed: StartupTraceRecord = serde_json::from_str(&raw)
            .map_err(|e| format!("parse trace {}: {e}", trace_path.display()))?;

        if !status.success() && !parsed.timed_out {
            let detail = stderr.trim();
            return Err(format!(
                "cold-launch {mode_name} launch {run_idx} exited non-zero ({status}){}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        }
        runs.push(parsed);
    }

    let timed_out = runs.iter().any(|r| r.timed_out);
    let run_1 = runs[0].clone();
    let runs_2_to_n = (runs.len() > 1).then(|| summarise_warm(&runs[1..]));
    Ok(ModeResult {
        launch_mode: mode_name.to_string(),
        edition: bundle.edition.to_string(),
        timed_out,
        run_1,
        runs_2_to_n,
        all_runs: runs,
    })
}

fn run_child_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    bundle: &BundleInfo,
) -> Result<std::process::ExitStatus, String> {
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let diagnosis = sample_hung_child(child.id()).and_then(|sample| {
                        diagnose_hung_launch_sample(&sample, &bundle.bundle_id, bundle.sandboxed)
                    });
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(match diagnosis {
                        Some(detail) => format!(
                            "process exceeded outer watchdog timeout of {} s: {detail}",
                            timeout.as_secs()
                        ),
                        None => format!(
                            "process exceeded outer watchdog timeout of {} s without exiting",
                            timeout.as_secs()
                        ),
                    });
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("wait failed: {e}"));
            }
        }
    }
}

/// Capture a brief stack sample of a hung launch process on macOS before
/// killing it, so the suite can name a system modal (such as AppKit's
/// saved-state restore alert) instead of reporting a bare watchdog timeout.
#[cfg(target_os = "macos")]
fn sample_hung_child(pid: u32) -> Option<String> {
    let mut child = Command::new("/usr/bin/sample")
        .args([pid.to_string(), "1".to_string(), "-mayDie".to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let bytes = reader.join().ok()?;
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn sample_hung_child(_pid: u32) -> Option<String> {
    None
}

/// Saved-state directory macOS AppKit reads crash-history restore counters from
/// for `bundle_id`.
fn saved_state_hint_path(bundle_id: &str, sandboxed: bool) -> String {
    if sandboxed {
        format!(
            "~/Library/Containers/{bundle_id}/Data/Library/Saved Application State/{bundle_id}.savedState"
        )
    } else {
        format!("~/Library/Saved Application State/{bundle_id}.savedState")
    }
}

/// Inspect a `sample` stack dump of a timed-out launch for macOS's "quit
/// unexpectedly while reopening windows" restore alert or another modal
/// `NSAlert`, returning a human-readable diagnosis naming the alert.
fn diagnose_hung_launch_sample(sample: &str, bundle_id: &str, sandboxed: bool) -> Option<String> {
    let has_restore_prompt = sample.contains("promptToIgnorePersistentStateWithCrashHistory")
        || (sample.contains("NSPersistentUIRestorer")
            && (sample.contains("NSAlert") || sample.contains("runModal")));
    if has_restore_prompt {
        let saved_state = saved_state_hint_path(bundle_id, sandboxed);
        return Some(format!(
            "blocked on macOS saved-state restore alert \
             (\"quit unexpectedly while reopening windows\", \
             NSPersistentUIRestorer / NSAlert); remove {saved_state} or launch \
             with ApplePersistenceIgnoreState enabled"
        ));
    }
    if sample.contains("NSAlert") && sample.contains("runModal") {
        return Some("blocked on a modal macOS NSAlert (-[NSAlert runModal])".to_string());
    }
    None
}

fn summarise_warm(runs: &[StartupTraceRecord]) -> WarmMilestoneStats {
    let collect = |f: fn(&StartupTraceRecord) -> Option<f64>| -> Option<Stats> {
        let vals: Vec<f64> = runs.iter().filter_map(f).collect();
        Stats::from_ms(vals)
    };
    WarmMilestoneStats {
        layout_loaded_ms: collect(|r| r.layout_loaded_ms),
        boot_resolved_ms: collect(|r| r.boot_resolved_ms),
        window_created_ms: collect(|r| r.window_created_ms),
        wgpu_ready_ms: collect(|r| r.wgpu_ready_ms),
        engine_ready_ms: collect(|r| r.engine_ready_ms),
        first_frame_begin_ms: collect(|r| r.first_frame_begin_ms),
        first_frame_end_ms: collect(|r| r.first_frame_end_ms),
        content_ready_ms: collect(|r| r.content_ready_ms),
        rss_mib: collect(|r| r.rss_mib),
    }
}

fn write_outputs(
    record: &ColdLaunchRecord,
    out_dir: &Path,
    label: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let dir = out_dir.join(COLD_LAUNCH_SUBDIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;

    let date = record
        .machine
        .captured_at
        .split('T')
        .next()
        .unwrap_or("undated");
    let stem = match label {
        Some(custom) => format!("{date}-{custom}"),
        None => format!(
            "{date}-{}-{}",
            crate::slugify(&record.machine.cpu),
            record.edition
        ),
    };
    let base = dir.join(stem);
    let json_path = base.with_extension("json");
    let md_path = base.with_extension("md");

    let json = serde_json::to_string_pretty(record).map_err(|e| format!("serialise: {e}"))?;
    std::fs::write(&json_path, format!("{json}\n"))
        .map_err(|e| format!("write {}: {e}", json_path.display()))?;
    std::fs::write(&md_path, render_markdown(record))
        .map_err(|e| format!("write {}: {e}", md_path.display()))?;

    Ok(vec![json_path, md_path])
}

fn render_markdown(record: &ColdLaunchRecord) -> String {
    let mut md = String::new();
    let _ = writeln!(
        md,
        "# Brightfield cold-launch baseline ({})\n",
        record.edition
    );
    let _ = writeln!(md, "- **Schema:** `{}`", record.schema);
    let _ = writeln!(
        md,
        "- **Bundle:** `{}` (`{}`, sandboxed: `{}`)",
        record.bundle_name, record.bundle_id, record.sandboxed
    );
    let _ = writeln!(
        md,
        "- **Machine:** {} | {} | {} | load_1m={}",
        record.machine.cpu,
        record.machine.os,
        record.machine.gpu_adapter,
        record.machine.load_average
    );
    let _ = writeln!(
        md,
        "- **Build:** `{}` ({}) | repeats: {}",
        record.machine.commit, record.machine.build_profile, record.repeats
    );
    let _ = writeln!(md, "- **Captured:** {}\n", record.machine.captured_at);

    let _ = writeln!(
        md,
        "| Mode | Run 1 first_frame (ms) | Run 1 content_ready (ms) | Warm p50 first_frame (ms) | Warm p95 first_frame (ms) | Warm max first_frame (ms) | Warm p50 content_ready (ms) | Warm p95 content_ready (ms) | Timed out |"
    );
    let _ = writeln!(
        md,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |"
    );
    for mode in &record.modes {
        let fmt_opt = |v: Option<f64>| v.map_or_else(|| "-".to_string(), |n| format!("{n:.1}"));
        let warm_ff = mode
            .runs_2_to_n
            .as_ref()
            .and_then(|w| w.first_frame_end_ms.as_ref());
        let warm_cr = mode
            .runs_2_to_n
            .as_ref()
            .and_then(|w| w.content_ready_ms.as_ref());
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            mode.launch_mode,
            fmt_opt(mode.run_1.first_frame_end_ms),
            fmt_opt(mode.run_1.content_ready_ms),
            fmt_opt(warm_ff.map(|s| s.p50_ms)),
            fmt_opt(warm_ff.map(|s| s.p95_ms)),
            fmt_opt(warm_ff.map(|s| s.max_ms)),
            fmt_opt(warm_cr.map(|s| s.p50_ms)),
            fmt_opt(warm_cr.map(|s| s.p95_ms)),
            if mode.timed_out { "yes" } else { "no" },
        );
    }

    let _ = writeln!(md, "\n## Methodology\n");
    for line in &record.methodology {
        let _ = writeln!(md, "- {line}");
    }
    md
}

fn cold_launch_methodology() -> Vec<String> {
    vec![
        format!(
            "Each launch invokes the bundle's Contents/MacOS executable directly with \
             {STARTUP_TRACE_ENV} and --exit-after-first-frame (30 s safety timeout, \
             overridable via {STARTUP_TRACE_TIMEOUT_MS_ENV})."
        ),
        "Preferences pre-seed default_app_asked = declined so macOS never opens a default-app \
         prompt, and workspace-layout.json is cleared between repeats so prior launches cannot \
         bleed restored state into subsequent runs."
            .to_string(),
        "Sandboxed Mac App Store bundles stage config, traces, CSV fixtures, and the pre-run \
         usgs-earthquakes-2025 copy inside ~/Library/Containers/<bundle-id>/Data/tmp/perf-bench/; \
         unsandboxed Full bundles stage in a clean temporary directory."
            .to_string(),
        "Run 1 (coldest process start) is reported separately from runs 2..N (warm OS page \
         cache). On macOS the OS file page cache stays warm across repeats unless the host is \
         rebooted."
            .to_string(),
        "No benchmark-only --start flag exists: start mode passes the staged pre-run \
         usgs-earthquakes-2025/arcform.yaml as a normal positional path."
            .to_string(),
    ]
}

fn plist_string_value(xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let after_key = xml.split_once(&needle)?.1;
    let start_tag = after_key.find("<string>")?;
    let rest = &after_key[start_tag + "<string>".len()..];
    let end_tag = rest.find("</string>")?;
    Some(rest[..end_tag].trim().to_string())
}

fn has_app_sandbox_entitlement(app_path: &Path) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let Ok(out) = Command::new("codesign")
        .args(["-d", "--entitlements", ":-"])
        .arg(app_path)
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let Some((_, after)) = combined.split_once("<key>com.apple.security.app-sandbox</key>") else {
        return false;
    };
    after.trim_start().starts_with("<true/>")
}

fn write_sample_csv(path: &Path) -> Result<(), String> {
    let mut out = String::from("id,region,category,recorded_date,amount,score\n");
    let regions = ["North", "South", "East", "West"];
    let categories = ["Alpha", "Beta", "Gamma", "Delta", "Epsilon"];
    for i in 1..=200u32 {
        let region = regions[(i as usize) % regions.len()];
        let category = categories[(i as usize) % categories.len()];
        let day = ((i - 1) % 28) + 1;
        let month = (((i - 1) / 28) % 12) + 1;
        let amount = f64::from(i) * 12.75;
        let score = f64::from((i * 17) % 100) / 10.0;
        let _ = writeln!(
            out,
            "{i},{region},{category},2026-{month:02}-{day:02},{amount:.2},{score:.1}"
        );
    }
    std::fs::write(path, out).map_err(|e| format!("write {}: {e}", path.display()))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    for entry in std::fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("dir entry in {}: {e}", src.display()))?;
        let ty = entry
            .file_type()
            .map_err(|e| format!("file type {}: {e}", entry.path().display()))?;
        let dest_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dest_path)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), &dest_path).map_err(|e| {
                format!(
                    "copy {} -> {}: {e}",
                    entry.path().display(),
                    dest_path.display()
                )
            })?;
        }
    }
    Ok(())
}

/// Pin a self-contained local DuckDB database (`db: build/usgs_earthquakes_2025.duckdb`) inside
/// the staged start copy and execute its SQL models so timed launches open a pre-run dashboard
/// identically under both Full and sandboxed Store bundles.
fn pre_run_staged_start(start_dir: &Path) -> Result<PathBuf, String> {
    let manifest_path = start_dir.join("arcform.yaml");
    let mut manifest = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
    let rel_db = "build/usgs_earthquakes_2025.duckdb";
    if !manifest
        .lines()
        .any(|line| line.trim_start().starts_with("db:"))
    {
        if !manifest.ends_with('\n') {
            manifest.push('\n');
        }
        let _ = writeln!(manifest, "db: {rel_db}");
        std::fs::write(&manifest_path, manifest)
            .map_err(|e| format!("update {}: {e}", manifest_path.display()))?;
    }

    let db_path = start_dir.join(rel_db);
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let _ = std::fs::remove_file(&db_path);

    let models_dir = start_dir.join("models");
    let mut sql_files: Vec<PathBuf> = std::fs::read_dir(&models_dir)
        .map_err(|e| format!("read {}: {e}", models_dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "sql"))
        .collect();
    sql_files.sort();
    if sql_files.is_empty() {
        return Err(format!(
            "no SQL models found under {}",
            models_dir.display()
        ));
    }

    let conn = duckdb::Connection::open(&db_path)
        .map_err(|e| format!("open {}: {e}", db_path.display()))?;
    let escaped_dir = start_dir.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("SET file_search_path = '{escaped_dir}';"))
        .map_err(|e| format!("set file_search_path for {}: {e}", start_dir.display()))?;
    for sql_file in sql_files {
        let sql = std::fs::read_to_string(&sql_file)
            .map_err(|e| format!("read {}: {e}", sql_file.display()))?;
        conn.execute_batch(&sql)
            .map_err(|e| format!("pre-run {}: {e}", sql_file.display()))?;
    }
    drop(conn);

    if !db_path.is_file() {
        return Err(format!(
            "pre-run did not produce DuckDB database at {}",
            db_path.display()
        ));
    }
    Ok(manifest_path)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "bf-cold-launch-test-{}-{tag}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("repo root")
            .to_path_buf()
    }

    fn make_synthetic_app(parent: &Path, bundle_id: &str, script_body: &str) -> PathBuf {
        let app = parent.join("Brightfield.app");
        let macos = app.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).expect("create Contents/MacOS");
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key>
  <string>{bundle_id}</string>
  <key>CFBundleExecutable</key>
  <string>brightfield</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
</dict></plist>
"#
        );
        std::fs::write(app.join("Contents/Info.plist"), plist).expect("write Info.plist");
        let exec = macos.join("brightfield");
        std::fs::write(&exec, script_body).expect("write stub executable");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755))
                .expect("chmod +x");
        }
        app
    }

    fn dummy_machine() -> MachineProfile {
        MachineProfile {
            cpu: "Test CPU".to_string(),
            logical_cpus: "8".to_string(),
            memory_gib: "32".to_string(),
            os: "macOS 15".to_string(),
            gpu_adapter: "Test GPU".to_string(),
            rustc: "rustc 1.95.0".to_string(),
            build_profile: "release".to_string(),
            commit: "abc1234".to_string(),
            load_average: "1.00".to_string(),
            captured_at: "2026-12-17T01:00:00+10:00".to_string(),
            duckdb: "v1.2.0".to_string(),
        }
    }

    #[test]
    fn store_bundle_stages_inside_app_container() {
        let tmp = TestDir::new("store-stage");
        let fake_home = tmp.path().join("home");
        let scratch = tmp.path().join("scratch");
        std::fs::create_dir_all(&fake_home).expect("fake home");
        std::fs::create_dir_all(&scratch).expect("scratch");

        let store_app = make_synthetic_app(
            &scratch.join("store"),
            "online.meridian.brightfield",
            "#!/bin/sh\nexit 0\n",
        );
        let bundle = detect_bundle_info(&store_app).expect("detect Store bundle");
        assert!(
            bundle.sandboxed,
            "Store bundle must be detected as sandboxed"
        );
        assert_eq!(bundle.edition, "store");
        assert_eq!(bundle.bundle_id, "online.meridian.brightfield");

        let staging =
            prepare_staging(&bundle, &repo_root(), Some(&fake_home), &scratch).expect("stage");
        let expected_container =
            fake_home.join("Library/Containers/online.meridian.brightfield/Data/tmp/perf-bench");
        assert!(
            staging.root.starts_with(&expected_container),
            "Store staging must sit inside {}, got {}",
            expected_container.display(),
            staging.root.display()
        );
        assert!(staging.config_dir.starts_with(&expected_container));
        assert!(staging.traces_dir.starts_with(&expected_container));
        assert!(staging.sample_csv.starts_with(&expected_container));
        assert!(staging.start_dir.starts_with(&expected_container));

        let prefs: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(staging.config_dir.join("preferences.json"))
                .expect("preferences.json seeded"),
        )
        .expect("valid preferences JSON");
        assert_eq!(
            prefs.get("default_app_asked").and_then(|v| v.as_str()),
            Some("declined"),
            "default-app offer must be pre-dismissed"
        );
        assert!(staging.sample_csv.is_file(), "sample CSV staged");
        assert!(
            staging.start_manifest().is_file(),
            "staged start manifest exists"
        );
        assert!(
            staging
                .start_dir
                .join("build/usgs_earthquakes_2025.duckdb")
                .is_file(),
            "staged start must be pre-run into its local DuckDB database"
        );
        // Verify the real shell boot path opens the staged pre-run manifest directly into the
        // dashboard panels without requiring BRIGHTFIELD_PROTOCOL_OFFLINE.
        std::env::remove_var("BRIGHTFIELD_PROTOCOL_OFFLINE");
        let manifest_str = staging.start_manifest().to_string_lossy().into_owned();
        let booted = brightfield_shell::window::Boot::open_sampled(
            &manifest_str,
            brightfield_protocol::layout::Flow::Vertical,
            None,
            None,
        )
        .expect("Boot::open_sampled must open staged pre-run usgs-earthquakes-2025");
        assert!(
            booted.panels_problem.is_none(),
            "staged pre-run start must boot without panel problems: {:?}",
            booted.panels_problem
        );
        let panels = booted
            .panels
            .as_ref()
            .expect("Boot::open_sampled must load pre-run dashboard panels");
        assert!(
            !panels.tiles.is_empty(),
            "staged start should produce at least one dashboard panel tile"
        );

        let full_app = make_synthetic_app(
            &scratch.join("full"),
            "online.meridian.brightfield.direct",
            "#!/bin/sh\nexit 0\n",
        );
        let full_bundle = detect_bundle_info(&full_app).expect("detect Full bundle");
        assert!(!full_bundle.sandboxed, "Full bundle must not be sandboxed");
        assert_eq!(full_bundle.edition, "full");
        let full_staging = prepare_staging(&full_bundle, &repo_root(), Some(&fake_home), &scratch)
            .expect("stage full");
        assert!(
            full_staging.root.starts_with(&scratch),
            "Full staging must use temp dir, got {}",
            full_staging.root.display()
        );
    }

    #[test]
    fn run_1_separated_from_warm_runs_and_no_start_flag_used() {
        let tmp = TestDir::new("run-separation");
        let args_log = tmp.path().join("invocations.log");
        let counter_dir = tmp.path().join("counters");
        std::fs::create_dir_all(&counter_dir).expect("counters");

        let script = format!(
            r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "{args_log}"
trace="$BRIGHTFIELD_STARTUP_TRACE"
base="$(basename "$trace")"
mode="${{base%%-run-*}}"
count_file="{counter_dir}/$mode"
n=0
if [ -f "$count_file" ]; then n="$(cat "$count_file")"; fi
n=$((n + 1))
printf '%s' "$n" > "$count_file"
if [ "$n" -eq 1 ]; then
  ff=420.0
  cr=450.0
else
  ff=$((100 + n * 10)).0
  cr=$((110 + n * 10)).0
fi
if [ "$mode" = "welcome" ]; then
  cr="$ff"
  eng="null"
else
  eng="80.0"
fi
cat > "$trace" <<JSON
{{
  "main_enter_ms": 0.0,
  "layout_loaded_ms": 5.0,
  "boot_resolved_ms": 15.0,
  "window_created_ms": 40.0,
  "wgpu_ready_ms": 70.0,
  "engine_ready_ms": $eng,
  "first_frame_begin_ms": 95.0,
  "first_frame_end_ms": $ff,
  "content_ready_ms": $cr,
  "edition": "full",
  "launch_mode": "$mode",
  "rss_mib": 128.5,
  "commit": "abc1234",
  "pid": $$,
  "timed_out": false
}}
JSON
"#,
            args_log = args_log.display(),
            counter_dir = counter_dir.display()
        );
        let app = make_synthetic_app(
            &tmp.path().join("bundle"),
            "online.meridian.brightfield.direct",
            &script,
        );
        let out_dir = tmp.path().join("results");
        let root_dir = repo_root();
        let stage_dir = tmp.path().join("stage");
        let (record, paths) = run_with_options(ColdLaunchOptions {
            app_path: &app,
            repeats: 4,
            out_dir: &out_dir,
            repo_root: &root_dir,
            machine: dummy_machine(),
            label: Some("test-host"),
            home_dir: None,
            temp_root: &stage_dir,
        })
        .expect("cold launch suite should succeed");

        assert_eq!(record.schema, COLD_LAUNCH_SCHEMA);
        assert_eq!(record.suite, "cold-launch");
        assert_eq!(record.modes.len(), 3);
        assert_eq!(paths.len(), 2, "must write both JSON and Markdown");
        for p in &paths {
            assert!(p.is_file(), "expected output file {}", p.display());
            assert!(
                p.parent().is_some_and(|d| d.ends_with("cold-launch")),
                "outputs must land under cold-launch/, got {}",
                p.display()
            );
        }

        let logged = std::fs::read_to_string(&args_log).expect("invocations logged");
        assert!(
            !logged.contains("--start"),
            "cold-launch must never pass a --start flag: {logged}"
        );
        assert!(
            logged.contains("usgs-earthquakes-2025"),
            "start mode must pass positional staged usgs-earthquakes-2025 path: {logged}"
        );

        let welcome = record
            .modes
            .iter()
            .find(|m| m.launch_mode == "welcome")
            .expect("welcome mode");
        assert_eq!(welcome.run_1.first_frame_end_ms, Some(420.0));
        let warm = welcome
            .runs_2_to_n
            .as_ref()
            .expect("warm stats for runs 2..4");
        let warm_ff = warm
            .first_frame_end_ms
            .as_ref()
            .expect("warm first_frame_end_ms stats");
        assert_eq!(warm_ff.n, 3, "warm stats must cover runs 2..N only");
        assert_eq!(warm_ff.min_ms, 120.0);
        assert_eq!(warm_ff.p50_ms, 130.0);
        assert_eq!(warm_ff.max_ms, 140.0);

        // Also exercise the public `run(app_path, repeats, out_dir)` entry point.
        let direct = run(&app, 2, &tmp.path().join("direct-results"))
            .expect("cold_launch::run should succeed");
        assert_eq!(direct.schema, COLD_LAUNCH_SCHEMA);
        assert_eq!(direct.repeats, 2);
    }

    #[test]
    fn missing_trace_file_on_launch_1_fails_fast() {
        let tmp = TestDir::new("missing-trace");
        let count_file = tmp.path().join("launches.count");
        let script = format!(
            r#"#!/bin/sh
n=0
if [ -f "{cf}" ]; then n="$(cat "{cf}")"; fi
n=$((n + 1))
printf '%s' "$n" > "{cf}"
exit 0
"#,
            cf = count_file.display()
        );
        let app = make_synthetic_app(
            &tmp.path().join("bundle"),
            "online.meridian.brightfield.direct",
            &script,
        );
        let root_dir = repo_root();
        let results_dir = tmp.path().join("results");
        let stage_dir = tmp.path().join("stage");
        let err = run_with_options(ColdLaunchOptions {
            app_path: &app,
            repeats: 5,
            out_dir: &results_dir,
            repo_root: &root_dir,
            machine: dummy_machine(),
            label: None,
            home_dir: None,
            temp_root: &stage_dir,
        })
        .expect_err("missing trace on launch 1 must fail fast");
        assert!(
            err.contains("trace") || err.contains("launch 1"),
            "error should explain missing trace on launch 1, got: {err}"
        );
        let count: usize = std::fs::read_to_string(&count_file)
            .expect("counter written")
            .trim()
            .parse()
            .expect("integer count");
        assert_eq!(
            count, 1,
            "harness must abort immediately after launch 1 instead of repeating N launches"
        );
    }

    #[test]
    fn diagnoses_macos_persistent_ui_restore_alert_from_sample() {
        let sample = "\
Call graph:
    1000 Thread_12345   DispatchQueue_1: com.apple.main-thread  (serial)
      1000 -[NSPersistentUIRestorer promptToIgnorePersistentStateWithCrashHistory:]
        1000 -[NSAlert runModal]
";
        let full = diagnose_hung_launch_sample(sample, "online.meridian.brightfield.direct", false)
            .expect("restore alert must be diagnosed");
        assert!(full.contains("saved-state restore alert"), "{full}");
        assert!(full.contains("NSPersistentUIRestorer"), "{full}");
        assert!(
            full.contains(
                "~/Library/Saved Application State/online.meridian.brightfield.direct.savedState"
            ),
            "{full}"
        );

        let store = diagnose_hung_launch_sample(sample, "online.meridian.brightfield", true)
            .expect("sandboxed restore alert must be diagnosed");
        assert!(
            store.contains(
                "~/Library/Containers/online.meridian.brightfield/Data/Library/Saved Application State/online.meridian.brightfield.savedState"
            ),
            "{store}"
        );

        let ordinary = "Thread_12345\n  1000 main\n    1000 mach_msg2_trap\n";
        assert_eq!(
            diagnose_hung_launch_sample(ordinary, "online.meridian.brightfield.direct", false),
            None
        );
    }
}
